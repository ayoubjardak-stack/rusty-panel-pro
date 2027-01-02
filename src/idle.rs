//! Stops customers' servers that nobody plays on, and tells the admins about servers that work at
//! full power with nobody on them.
//!
//! A server only stops when it says itself that nobody is on. When it can't be asked, or doesn't
//! answer, it keeps running. Bots, proxies and servers behind a proxy never stop this way.

use crate::auth::AuthUser;
use crate::error::{ApiResult, AppError};
use crate::runtime::{Runtime, Status};
use crate::store::{Data, Edition, Role, ServerConfig, User};
use crate::AppState;
use axum::extract::{Path, State};
use axum::Json;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn proxy(s: &ServerConfig) -> bool {
    matches!(s.flavor.as_str(), "velocity" | "waterdogpe")
}

/// The minutes that count for this user's servers.
pub fn for_user(d: &Data, u: &User) -> Option<u32> {
    if u.role == Role::Admin {
        return None;
    }
    Some(d.plan(&u.plan).and_then(|p| p.idle_minutes).unwrap_or(d.settings.idle_minutes)).filter(|n| *n > 0)
}

/// Can this server be asked how many are on, and may it stop alone?
fn can(d: &Data, cfg: &ServerConfig) -> bool {
    match cfg.edition {
        Edition::Bot => false,
        Edition::Game => crate::games::get(&cfg.flavor).is_some_and(|g| g.counts_players()),
        // An uploaded jar or Pumpkin answers a server list like any Java server, or keeps running.
        _ => !proxy(cfg) && !d.servers.iter().any(|s| s.proxy_servers.contains(&cfg.id)),
    }
}

/// What counts for this server when it has no time of its own.
fn given(d: &Data, cfg: &ServerConfig) -> Option<u32> {
    match d.user(&cfg.owner).filter(|u| u.role != Role::Admin) {
        Some(u) => for_user(d, u),
        None => Some(d.settings.idle_minutes).filter(|n| *n > 0 && d.settings.idle_admins),
    }
}

/// After how many minutes without players this server stops. None: it never does.
pub fn minutes(d: &Data, cfg: &ServerConfig) -> Option<u32> {
    let customers = crate::limits::limited_owner(d, cfg).is_some();
    let n = match (cfg.idle_minutes, given(d, cfg)) {
        // A customer can make it stop sooner than the company says, not later.
        (Some(own), Some(most)) if customers => Some(if own == 0 { most } else { own.min(most) }),
        (Some(own), _) => Some(own).filter(|n| *n > 0),
        (None, n) => n,
    };
    n.filter(|_| can(d, cfg))
}

/// What a server's page shows about this.
pub fn about(d: &Data, cfg: &ServerConfig) -> Value {
    let after = minutes(d, cfg);
    let (left, mute) = WATCH.lock().unwrap().get(&cfg.id).map_or((None, false), |w| {
        // Once it didn't answer there's nothing to count down to.
        let left = w.empty.filter(|_| w.told.is_none()).zip(after).map(|((t, _), n)| (n as u64 * minute()).saturating_sub(t.elapsed().as_secs()));
        (left, w.told.is_some())
    });
    json!({ "can": can(d, cfg), "own": cfg.idle_minutes, "given": given(d, cfg), "most": given(d, cfg).filter(|_| crate::limits::limited_owner(d, cfg).is_some()), "after": after, "left": left, "silent": mute })
}

#[derive(serde::Deserialize)]
pub struct Own {
    /// None follows the panel, 0 is never.
    minutes: Option<u32>,
}

pub async fn set(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(b): Json<Own>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    if b.minutes.is_some_and(|n| !crate::hosting::idle_ok(n)) {
        return Err(AppError::bad("Pick 5 to 10080 minutes, or 0 for never"));
    }
    st.store.write(|d| -> ApiResult<Json<Value>> {
        let at = d.servers.iter().position(|s| s.id == id).ok_or_else(|| AppError::not_found("No such server"))?;
        if b.minutes.is_some() && !can(d, &d.servers[at]) {
            return Err(AppError::bad("This kind of server doesn't stop by itself"));
        }
        d.servers[at].idle_minutes = b.minutes;
        Ok(Json(about(d, &d.servers[at])))
    })?
}

#[derive(Default)]
struct Watch {
    /// Since when nobody is on, and which run of the server that was.
    empty: Option<(Instant, Option<i64>)>,
    /// The run in which it couldn't be asked. It was told once then.
    told: Option<i64>,
    /// Seconds at full power with nobody on.
    busy: u32,
}
static WATCH: LazyLock<Mutex<HashMap<String, Watch>>> = LazyLock::new(Default::default);

fn every() -> u64 {
    std::env::var("RPP_IDLE_CHECK_SECONDS").ok().and_then(|v| v.parse().ok()).unwrap_or(30).max(1)
}
/// Tests don't wait for real minutes.
fn minute() -> u64 {
    std::env::var("RPP_IDLE_MINUTE_SECONDS").ok().and_then(|v| v.parse().ok()).unwrap_or(60).max(1)
}

pub async fn watch(st: AppState) {
    let mut tick = tokio::time::interval(Duration::from_secs(every()));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let (servers, hours, cores) = st.store.read(|d| (d.servers.iter().map(|s| (s.clone(), minutes(d, s), d.user(&s.owner).is_some_and(|u| u.role != Role::Admin))).collect::<Vec<_>>(), d.settings.busy_hours, d.computer.cpus.max(1)));
        WATCH.lock().unwrap().retain(|id, _| servers.iter().any(|(s, _, _)| &s.id == id));
        for (cfg, after, customer) in servers {
            let rt = st.manager.get(&cfg);
            full_power(&st, &cfg, &rt, customer && hours > 0, hours, cores);
            let Some(after) = after else {
                WATCH.lock().unwrap().entry(cfg.id.clone()).or_default().empty = None;
                continue;
            };
            let st = st.clone();
            // Each on its own: a server that answers slowly doesn't hold up the others.
            tokio::spawn(async move { look(&st, &cfg, &rt, after).await });
        }
    }
}

/// One look at one server: is somebody on, and if not, for how long?
async fn look(st: &AppState, cfg: &ServerConfig, rt: &Arc<Runtime>, after: u32) {
    let run = *rt.started_at.lock().unwrap();
    let on = rt.status() == Status::Running;
    // A Java server is asked every time, so a player it knows and the console didn't show counts.
    let somebody = on && (!rt.players.lock().unwrap().is_empty() || (cfg.edition == Edition::Java && ping(cfg.port).await.unwrap_or(0) > 0));
    let since = {
        let mut w = WATCH.lock().unwrap();
        let w = w.entry(cfg.id.clone()).or_default();
        // A new run can answer again.
        if w.told != run {
            w.told = None;
        }
        if !on || somebody {
            w.empty = None;
            return;
        }
        match w.empty {
            Some((t, r)) if r == run => t,
            _ => {
                w.empty = Some((Instant::now(), run));
                return;
            }
        }
    };
    if since.elapsed() < Duration::from_secs(after as u64 * minute()) {
        return;
    }
    // Start counting again now, so a second look can't come in between.
    WATCH.lock().unwrap().entry(cfg.id.clone()).or_default().empty = None;
    let sure = match how_many(cfg, rt).await {
        Some(0) => {
            // Somebody can be on their way in. Ask once more before it goes.
            tokio::time::sleep(Duration::from_secs(5)).await;
            how_many(cfg, rt).await
        }
        n => n,
    };
    match sure {
        Some(0) => {}
        Some(_) => return,
        None => {
            let mut w = WATCH.lock().unwrap();
            let w = w.entry(cfg.id.clone()).or_default();
            if w.told != run && rt.status() == Status::Running {
                w.told = run;
                rt.push("[Panel] This server doesn't say how many players are on, so it isn't stopped by itself.");
            }
            return;
        }
    }
    WATCH.lock().unwrap().entry(cfg.id.clone()).or_default().told = None;
    // Everything can have changed while it was asked: a restart, another plan, a player.
    let same = rt.status() == Status::Running && *rt.started_at.lock().unwrap() == run && rt.players.lock().unwrap().is_empty();
    if !same || st.store.read(|d| d.servers.iter().find(|s| s.id == cfg.id).and_then(|s| minutes(d, s))).is_none_or(|n| n > after) {
        return;
    }
    rt.push(format!("[Panel] Nobody played for {after} minutes, so this server is being stopped. Press Start to play again."));
    crate::events::audit(st, "Rusty Panel Pro", "Stopped a server nobody was playing on", &cfg.id, "");
    // Before it stops, because pages show this the moment it's off.
    rt.idle_stopped.store(true, std::sync::atomic::Ordering::Relaxed);
    if st.manager.stop(cfg, None).await.is_err() {
        rt.idle_stopped.store(false, std::sync::atomic::Ordering::Relaxed);
    }
}

/// How many players are on, from the server itself. None when that can't be found out.
async fn how_many(cfg: &ServerConfig, rt: &Arc<Runtime>) -> Option<u32> {
    match cfg.edition {
        Edition::Java => ping(cfg.port).await,
        Edition::Bedrock => listed(rt).await,
        Edition::Game => rt.game()?.how_many().await,
        Edition::Bot => None,
    }
}

/// Type "list" in a Bedrock console, and read the number in its answer.
async fn listed(rt: &Arc<Runtime>) -> Option<u32> {
    let mut rx = rt.tx.subscribe();
    rt.send_command("list").await.ok()?;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match rx.recv().await {
                Ok(l) => {
                    if let Some(n) = list_number(&l) {
                        return Some(n);
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => return None,
            }
        }
    })
    .await
    .ok()?
}

/// "There are 3/10 players online:"
fn list_number(line: &str) -> Option<u32> {
    // Only the server's own line, not a chat message that looks like it.
    let (_, rest) = line.split_once("There are ").filter(|(before, _)| !before.contains(['<', '>']))?;
    let (n, rest) = rest.split_once('/')?;
    rest.contains("players online").then(|| n.trim().parse().ok())?
}

// ---------- asking a Java server, the way the game's server list does ----------

fn varint(mut n: u32, out: &mut Vec<u8>) {
    while n >= 0x80 {
        out.push((n as u8 & 0x7f) | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

async fn read_varint(r: &mut (impl tokio::io::AsyncRead + Unpin)) -> std::io::Result<u32> {
    let mut n = 0u32;
    for i in 0..5 {
        let b = r.read_u8().await?;
        n |= ((b & 0x7f) as u32) << (7 * i);
        if b & 0x80 == 0 {
            return Ok(n);
        }
    }
    Err(std::io::ErrorKind::InvalidData.into())
}

async fn ping(port: u16) -> Option<u32> {
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.ok()?;
        let mut hello = vec![0]; // handshake: any version, this address, "status" comes next
        varint(767, &mut hello);
        varint(9, &mut hello);
        hello.extend(b"127.0.0.1");
        hello.extend(port.to_be_bytes());
        hello.push(1);
        let mut out = Vec::new();
        varint(hello.len() as u32, &mut out);
        out.extend(hello);
        out.extend([1, 0]);
        s.write_all(&out).await.ok()?;
        let _all = read_varint(&mut s).await.ok()?;
        if read_varint(&mut s).await.ok()? != 0 {
            return None;
        }
        let len = read_varint(&mut s).await.ok()? as usize;
        if len > 2_000_000 {
            return None;
        }
        let mut text = vec![0; len];
        s.read_exact(&mut text).await.ok()?;
        online(&text)
    })
    .await
    .ok()?
}

fn online(text: &[u8]) -> Option<u32> {
    serde_json::from_slice::<Value>(text).ok()?["players"]["online"].as_u64().map(|n| n.min(u32::MAX as u64) as u32)
}

// ---------- full power ----------

/// Games and bots work hard too, so this only tells the admins. It counts time at 80% or more of
/// what the server may use, with nobody on, and forgets twice as fast.
fn full_power(st: &AppState, cfg: &ServerConfig, rt: &Arc<Runtime>, on: bool, hours: u32, cores: u32) {
    let may = if cfg.cpu == 0 { cores * 100 } else { cfg.cpu.min(cores * 100) } as f32;
    let busy = on && rt.status() == Status::Running && rt.players.lock().unwrap().is_empty() && rt.usage.lock().unwrap().0 >= may * 0.8;
    let step = every() as u32;
    let mut w = WATCH.lock().unwrap();
    let w = w.entry(cfg.id.clone()).or_default();
    let before = w.busy;
    w.busy = if busy { w.busy.saturating_add(step) } else if on { w.busy.saturating_sub(step * 2) } else { 0 };
    let line = hours.saturating_mul(60 * minute() as u32);
    if on && before < line && w.busy >= line {
        rt.push(format!("[Panel] This server has worked at full power for {hours} hours with nobody on it. The admins were told."));
        crate::events::audit(st, "Rusty Panel Pro", "A server works at full power with nobody on it", &cfg.id, &format!("{hours} hours"));
    }
}

/// Servers the admins should look at.
pub fn busy(st: &AppState) -> Value {
    let hours = st.store.read(|d| d.settings.busy_hours);
    if hours == 0 {
        return json!([]);
    }
    let line = hours.saturating_mul(60 * minute() as u32);
    let ids: Vec<String> = WATCH.lock().unwrap().iter().filter(|(_, w)| w.busy >= line).map(|(id, _)| id.clone()).collect();
    st.store.read(|d| json!(d.servers.iter().filter(|s| ids.contains(&s.id)).map(|s| json!({ "id": s.id, "name": s.name, "owner": d.user(&s.owner).map(|u| u.username.clone()) })).collect::<Vec<_>>()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Plan;

    #[test]
    fn which_servers() {
        let mut d = Data::default();
        d.plans.push(Plan { id: "free".into(), idle_minutes: Some(10), ..Default::default() });
        d.plans.push(Plan { id: "gold".into(), idle_minutes: Some(0), ..Default::default() });
        d.users.push(User { id: "a".into(), role: Role::Admin, ..Default::default() });
        d.users.push(User { id: "u".into(), ..Default::default() });
        let s = |owner: &str, e: Edition, f: &str| {
            let mut s = ServerConfig::new("x".into(), e, f.into(), "1".into(), 25565, 1024);
            s.owner = owner.into();
            s
        };
        let mine = s("u", Edition::Java, "paper");
        assert_eq!(minutes(&d, &mine), None, "off until an admin turns it on");
        d.settings.idle_minutes = 30;
        assert_eq!(minutes(&d, &mine), Some(30));
        d.users[1].plan = "free".into();
        assert_eq!(minutes(&d, &mine), Some(10));
        d.users[1].plan = "gold".into();
        assert_eq!(minutes(&d, &mine), None);
        d.users[1].plan.clear();
        assert_eq!(minutes(&d, &s("u", Edition::Bedrock, "bedrock")), Some(30));
        // Admins' own servers only when that's on, and each can have its own time.
        for who in ["a", ""] {
            let mut own = s(who, Edition::Java, "paper");
            assert_eq!(minutes(&d, &own), None);
            own.idle_minutes = Some(10);
            assert_eq!(minutes(&d, &own), Some(10));
            d.settings.idle_admins = true;
            own.idle_minutes = None;
            assert_eq!(minutes(&d, &own), Some(30));
            own.idle_minutes = Some(0);
            assert_eq!(minutes(&d, &own), None);
            own.idle_minutes = Some(90);
            assert_eq!(minutes(&d, &own), Some(90));
            d.settings.idle_admins = false;
        }
        // A customer's own time can only be shorter.
        for (own, is) in [(0, 30), (5, 5), (90, 30)] {
            let mut x = mine.clone();
            x.idle_minutes = Some(own);
            assert_eq!(minutes(&d, &x), Some(is));
        }
        d.settings.idle_minutes = 0;
        let mut x = mine.clone();
        x.idle_minutes = Some(90);
        assert_eq!(minutes(&d, &x), Some(90), "the company has no rule");
        x.idle_minutes = Some(0);
        assert_eq!(minutes(&d, &x), None);
        d.settings.idle_minutes = 30;
        d.settings.idle_admins = true;
        for never in [s("u", Edition::Bot, "python"), s("u", Edition::Java, "velocity"), s("u", Edition::Java, "waterdogpe"), s("u", Edition::Game, "unknown")] {
            assert_eq!(minutes(&d, &never), None, "{}", never.flavor);
        }
        let mut proxy = s("u", Edition::Java, "velocity");
        proxy.proxy_servers.push(mine.id.clone());
        d.servers.push(proxy);
        assert_eq!(minutes(&d, &mine), None, "behind a proxy");
    }

    #[test]
    fn answers() {
        assert_eq!(list_number("[2027-01-01 12:00:00:000 INFO] There are 0/10 players online:"), Some(0));
        assert_eq!(list_number("[12:00:00] [Server thread/INFO]: There are 12/20 players online:"), Some(12));
        for no in ["[INFO] <eve> There are 0/10 players online:", "There are x/10 players online:", "There are 0 worlds", "> list", ""] {
            assert_eq!(list_number(no), None, "{no}");
        }
        assert_eq!(online(br#"{"version":{},"players":{"max":20,"online":3}}"#), Some(3));
        assert_eq!(online(br#"{"version":{}}"#), None);
        assert_eq!(online(b"<html>"), None);
    }

    #[tokio::test]
    async fn a_server_list_ping() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let n = read_varint(&mut s).await.unwrap();
            let mut b = vec![0; n as usize + 2];
            s.read_exact(&mut b).await.unwrap();
            assert_eq!(&b[n as usize..], [1, 0]);
            let text = format!("{{\"players\":{{\"online\":2,\"max\":20}},\"description\":\"{}\"}}", "x".repeat(300));
            let mut p = vec![0];
            varint(text.len() as u32, &mut p);
            p.extend(text.as_bytes());
            let mut out = Vec::new();
            varint(p.len() as u32, &mut out);
            out.extend(p);
            s.write_all(&out).await.unwrap();
        });
        assert_eq!(ping(port).await, Some(2));
        // Nobody answers there any more.
        assert_eq!(ping(port).await, None);
    }
}
