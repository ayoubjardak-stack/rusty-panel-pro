//! What users may have, and renewing: a user's server stops after a few days unless they renew it.
//!
//! Servers that belong to the panel (no owner) or to an admin have no limits and never expire.

use crate::auth::AuthUser;
use crate::error::{ApiResult, AppError};
use crate::runtime::Status;
use crate::store::{Computer, Data, Role, ServerConfig, User};
use crate::AppState;
use axum::extract::{Path, Query, State};
use axum::Json;
use serde::Serialize;
use serde_json::{json, Value};
use std::time::Duration;

const DAY: i64 = 86400;

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Default)]
pub struct Amount {
    pub servers: u32,
    pub memory_mb: u32,
    pub cpu: u32,
    /// Files and backups. As a limit, 0 is no limit.
    pub disk_mb: u32,
}

/// The user a server belongs to, when that user has limits.
pub fn limited_owner<'a>(d: &'a Data, cfg: &ServerConfig) -> Option<&'a User> {
    d.user(&cfg.owner).filter(|u| u.role != Role::Admin)
}

/// The most this user may have.
pub fn allowed(d: &Data, u: &User) -> Amount {
    let (s, p) = (&d.settings, d.plan(&u.plan));
    Amount {
        servers: u.max_servers.or(p.map(|p| p.servers)).unwrap_or(s.max_servers),
        memory_mb: u.max_memory_mb.or(p.map(|p| p.memory_mb)).unwrap_or(s.max_memory_mb),
        cpu: u.max_cpu.or(p.map(|p| p.cpu)).unwrap_or(s.max_cpu),
        disk_mb: u.max_disk_mb.or(p.map(|p| p.disk_mb)).unwrap_or(s.max_disk_mb),
    }
}

/// The user's own number of days, or their plan's. None follows the panel's setting.
pub fn own_days(d: &Data, u: &User) -> Option<u32> {
    u.renew_days.or_else(|| d.plan(&u.plan)?.renew_days)
}

/// Can this user press Renew, or does the company do that?
pub fn self_renew(d: &Data, u: &User) -> bool {
    d.plan(&u.plan).is_none_or(|p| p.self_renew)
}

/// What this user's servers take together, running or not.
pub fn used(d: &Data, user: &str, except: Option<&str>) -> Amount {
    d.servers.iter().filter(|s| s.owner == user && Some(s.id.as_str()) != except).fold(Amount::default(), |a, s| Amount { servers: a.servers + 1, memory_mb: a.memory_mb.saturating_add(s.memory_mb), cpu: a.cpu.saturating_add(s.cpu), disk_mb: a.disk_mb.saturating_add(s.disk_mb) })
}

pub fn cores(cpu: u32) -> String {
    let c = cpu as f32 / 100.0;
    format!("{} {}", (c * 100.0).round() / 100.0, if cpu == 100 { "core" } else { "cores" })
}

/// Does this server, as it would be, fit in its owner's limits? Called with the store locked for
/// writing, so two requests at the same time can't both slip through.
pub fn fits(d: &Data, cfg: &ServerConfig) -> Result<(), String> {
    let Some(u) = limited_owner(d, cfg) else { return Ok(()) };
    let (max, now) = (allowed(d, u), used(d, &u.id, Some(&cfg.id)));
    if now.servers + 1 > max.servers {
        return Err(if max.servers == 0 { "This account can't have servers of its own. Ask an admin.".into() } else { format!("The limit is {} server{} for this account", max.servers, if max.servers == 1 { "" } else { "s" }) });
    }
    if now.memory_mb.saturating_add(cfg.memory_mb) > max.memory_mb {
        return Err(format!("That's too much memory. {} MB of this account's {} MB is free.", max.memory_mb.saturating_sub(now.memory_mb), max.memory_mb));
    }
    if cfg.cpu == 0 {
        return Err("Pick how much processor the server may use".into());
    }
    if now.cpu.saturating_add(cfg.cpu) > max.cpu {
        return Err(format!("That's too much processor. {} of this account's {} is free.", cores(max.cpu.saturating_sub(now.cpu)), cores(max.cpu)));
    }
    if max.disk_mb > 0 {
        if cfg.disk_mb == 0 {
            return Err("Pick how much disk the server may use".into());
        }
        if now.disk_mb.saturating_add(cfg.disk_mb) > max.disk_mb {
            return Err(format!("That's too much disk. {} of this account's {} is free.", crate::disks::size(max.disk_mb.saturating_sub(now.disk_mb)), crate::disks::size(max.disk_mb)));
        }
    }
    Ok(())
}

/// Users' servers from before there was a disk limit share what's left of it.
pub fn give_disks(d: &mut Data) -> bool {
    let all = d.clone();
    let mut changed = false;
    for s in d.servers.iter_mut().filter(|s| s.disk_mb == 0) {
        let Some(u) = limited_owner(&all, s) else { continue };
        let max = allowed(&all, u).disk_mb;
        if max > 0 {
            let without = all.servers.iter().filter(|x| x.owner == u.id && x.disk_mb == 0).count().max(1) as u32;
            s.disk_mb = (max.saturating_sub(used(&all, &u.id, None).disk_mb) / without).max(crate::disks::LEAST_MB);
            changed = true;
        }
    }
    changed
}

// ---------- Auto ----------

/// Limits that fit this computer when `users` people share it. Something stays free for the system
/// and other programs on it, like CasaOS and its apps.
pub fn auto(c: &Computer, users: u32) -> Amount {
    let users = users.max(1);
    let memory = c.memory_mb.min(crate::api::MAX_MEMORY as u64) as u32;
    let each = (memory - (memory / 5).max(1024.min(memory / 2))) / users;
    let memory_mb = if each >= 2048 { each / 512 * 512 } else { (each / 128 * 128).max(512) };
    // Servers are rarely all busy at once, so processors are handed out twice.
    let cores = c.cpus.clamp(1, 1000) * 100;
    let most = cores - (cores / 4).clamp(25, 100);
    let cpu = (most * 2 / users / 25 * 25).clamp(50, most.max(50));
    let spare = (c.disk_mb / 10).clamp(5 * 1024, 100 * 1024).min(c.disk_room_mb / 4);
    let disk = (c.disk_room_mb - spare) / users as u64;
    let disk_mb = ((disk / 1024).clamp(1, 500) * 1024) as u32;
    Amount { servers: (memory_mb / 1024).clamp(1, 5), memory_mb, cpu, disk_mb }
}

/// Fill in the Auto limits, when they're on and the computer or the number of users changed. They
/// don't move by themselves otherwise, so nobody's servers stop fitting because a disk filled up.
pub fn apply_auto(d: &mut Data) -> bool {
    let c = d.computer;
    let like = format!("{} {} {} {}", c.memory_mb / 256, c.cpus, c.disk_mb / 1024, d.settings.auto_users);
    if !d.settings.limits_auto || c.memory_mb == 0 || d.settings.auto_for == like {
        return false;
    }
    let a = auto(&c, d.settings.auto_users);
    let s = &mut d.settings;
    (s.max_servers, s.max_memory_mb, s.max_cpu, s.max_disk_mb, s.auto_for) = (a.servers, a.memory_mb, a.cpu, a.disk_mb, like);
    true
}

/// What this computer has right now.
async fn computer(st: &AppState) -> Computer {
    let (memory, cpus) = match crate::docker::host().await {
        Ok(h) if h.memory > 0 => (h.memory, h.cpus),
        _ => (st.host_stats().2, std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(1)),
    };
    let (all, free) = crate::disks::space(&st.data_dir).unwrap_or((0, 0));
    let mb = 1024 * 1024;
    Computer { memory_mb: memory / mb, cpus, disk_mb: all / mb, disk_room_mb: (free + crate::disks::taken(&st.data_dir)) / mb }
}

/// Look at the computer again and bring the Auto choices up to date.
pub async fn see_computer(st: &AppState) {
    let c = computer(st).await;
    let _ = st.store.write(|d| {
        d.computer = c;
        apply_auto(d);
        give_disks(d);
    });
}

#[derive(serde::Deserialize)]
pub struct Preview {
    users: Option<u32>,
}

/// What Auto would pick, for the settings page.
pub async fn preview(State(st): State<AppState>, user: AuthUser, Query(q): Query<Preview>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let c = computer(&st).await;
    let users = q.users.unwrap_or_else(|| st.store.read(|d| d.settings.auto_users)).clamp(1, 1000);
    Ok(Json(json!({ "users": users, "computer": c, "limits": auto(&c, users), "small_below": SMALL, "middle_below": MIDDLE, "strict_disks": crate::disks::strict(), "why_not_strict": crate::disks::why_not() })))
}

/// A server's part of the computer in percent: the average of its memory, processor and disk.
const SMALL: u32 = 15;
const MIDDLE: u32 = 30;

fn share(c: &Computer, cfg: &ServerConfig) -> Option<u32> {
    if c.memory_mb == 0 || c.cpus == 0 {
        return None;
    }
    let part = |n: u64, of: u64| (n * 100 / of.max(1)).min(100) as u32;
    // Without a disk limit it counts as an ordinary one, so taking the limit away changes nothing.
    let disk = if cfg.disk_mb == 0 { crate::games::normal_disk("") } else { cfg.disk_mb };
    let parts = [part(cfg.memory_mb as u64, c.memory_mb), if cfg.cpu == 0 { 100 } else { part(cfg.cpu as u64, c.cpus as u64 * 100) }, part(disk as u64, c.disk_mb)];
    Some(parts.iter().sum::<u32>() / parts.len() as u32)
}

/// 0 is a small server, 1 a middle one, 2 a big one.
pub fn size_of(c: &Computer, cfg: &ServerConfig) -> Option<usize> {
    share(c, cfg).map(|p| if p < SMALL { 0 } else if p < MIDDLE { 1 } else { 2 })
}

// ---------- renewing ----------

/// How many days this server runs before it must be renewed. None: it doesn't have to be.
pub fn renew_days(d: &Data, cfg: &ServerConfig) -> Option<u32> {
    let u = limited_owner(d, cfg)?;
    let by_size = || size_of(&d.computer, cfg).filter(|_| d.settings.renew_auto).map(|i| d.settings.renew_sizes[i]);
    Some(own_days(d, u).or_else(by_size).unwrap_or(d.settings.renew_days)).filter(|n| *n > 0)
}

/// Put a server's end time right after a change. Call it on every change. `before` is the server as
/// it was, when the server itself changed. A change of the settings never takes time away.
pub fn set_expiry(d: &Data, cfg: &mut ServerConfig, before: Option<&ServerConfig>, now: i64) {
    let days = renew_days(d, cfg);
    cfg.expires_at = match (days, cfg.expires_at) {
        (None, _) => None,
        (Some(n), None) => Some(now + n as i64 * DAY),
        // It became bigger, or somebody else's, and now has shorter turns: no more than a full one.
        (Some(n), Some(t)) if before.is_some_and(|b| renew_days(d, b).is_none_or(|was| was > n)) => Some(t.min(now + n as i64 * DAY)),
        (Some(_), t) => t,
    };
}

pub fn expired(cfg: &ServerConfig, now: i64) -> bool {
    cfg.expires_at.map(|t| t <= now).unwrap_or(false)
}

/// When an expired server's files are deleted, if the panel's owner chose that.
pub fn deleted_at(d: &Data, cfg: &ServerConfig) -> Option<i64> {
    let end = cfg.expires_at?;
    (d.settings.expired_action == "delete").then(|| end.max(d.settings.delete_since) + d.settings.delete_after_days as i64 * DAY)
}

/// What the browser shows about a server's owner and its renewal.
pub fn describe(d: &Data, cfg: &ServerConfig) -> Value {
    json!({
        "owner": cfg.owner, "owner_name": d.user(&cfg.owner).map(|u| u.username.clone()),
        "expires_at": cfg.expires_at, "renew_days": renew_days(d, cfg), "size": size_of(&d.computer, cfg).filter(|_| d.settings.renew_auto && limited_owner(d, cfg).is_some_and(|u| own_days(d, u).is_none())).map(|i| ["small", "middle", "big"][i]), "deleted_at": deleted_at(d, cfg),
        "self_renew": limited_owner(d, cfg).is_none_or(|u| self_renew(d, u)), "owner_banned": banned_owner(d, cfg).is_some(), "idle_minutes": crate::idle::minutes(d, cfg),
    })
}

/// The ban of the user this server belongs to. Their servers wait until it's over.
pub fn banned_owner<'a>(d: &'a Data, cfg: &ServerConfig) -> Option<&'a crate::store::Ban> {
    d.user(&cfg.owner).filter(|u| u.banned(chrono::Utc::now().timestamp())).and_then(|u| u.ban.as_ref())
}

/// A user got another plan: their servers get a full time of it from now, like when they start it.
/// Who has more left keeps that.
pub fn start_plan(d: &mut Data, user: &str, now: i64) {
    let all = d.clone();
    for s in d.servers.iter_mut().filter(|s| s.owner == user) {
        if let Some(days) = renew_days(&all, s) {
            s.expires_at = Some(s.expires_at.unwrap_or(0).max(now + days as i64 * DAY));
        }
    }
}

/// Everything that can keep a server from starting. This is the one place every start goes through.
pub async fn may_start(st: &AppState, cfg: &ServerConfig) -> Result<(), String> {
    if st.store.read(|d| d.servers.iter().any(|s| s.id == cfg.id && s.disk_mb == 0 && limited_owner(d, s).is_some_and(|u| allowed(d, u).disk_mb > 0))) {
        let _ = st.store.write(give_disks);
    }
    let limited = st.store.read(|d| -> Result<bool, String> {
        let now = d.servers.iter().find(|s| s.id == cfg.id).ok_or("This server was deleted")?;
        if banned_owner(d, now).is_some() {
            return Err("This server's owner is banned from this panel, so it can't start.".into());
        }
        if expired(now, chrono::Utc::now().timestamp()) {
            return Err("This server's time is up. Press Renew to use it again.".into());
        }
        // Limits can have been lowered since the server was made.
        fits(d, now)?;
        Ok(limited_owner(d, now).is_some())
    })?;
    crate::disks::may_start(st, &st.server(&cfg.id).map_err(|e| e.message)?)?;
    if limited {
        let h = crate::docker::host().await.map_err(|e| e.to_string())?;
        if !h.memory_limit || !h.cpu_limit {
            return Err("This computer can't hold servers to their limits yet, so only admins' servers can start. The admin sees how to fix it on the Servers page.".into());
        }
    }
    Ok(())
}

pub async fn renew(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let now = chrono::Utc::now().timestamp();
    let v = st.store.write(|d| -> ApiResult<Value> {
        let s = d.servers.iter().find(|s| s.id == id).ok_or_else(|| AppError::not_found("No such server"))?;
        // Someone the server is shared with can't keep it alive for its owner.
        if !user.is_admin() && s.owner != user.0.id {
            return Err(AppError::new(axum::http::StatusCode::FORBIDDEN, "Only the server's owner can renew it"));
        }
        let days = renew_days(d, s).ok_or_else(|| AppError::bad("This server doesn't need to be renewed"))?;
        // A plan that the company renews, like after a payment. Then no day of it is lost.
        let paid = limited_owner(d, s).is_some_and(|u| !self_renew(d, u));
        if paid && !user.is_admin() {
            return Err(AppError::new(axum::http::StatusCode::FORBIDDEN, "Your plan is renewed by the people who run this panel. Ask them."));
        }
        let s = d.servers.iter_mut().find(|s| s.id == id).unwrap();
        let from = if paid { s.expires_at.unwrap_or(now).max(now) } else { now };
        s.expires_at = Some(from + days as i64 * DAY);
        let s = s.clone();
        Ok(describe(d, &s))
    })??;
    crate::events::audit(&st, &user.0.username, "Renewed the server", &id, "");
    if let Ok(cfg) = st.server(&id) {
        st.manager.get(&cfg).push(format!("[Panel] {} renewed this server.", user.0.username));
    }
    Ok(Json(v))
}

/// Every half minute: warn, stop what wasn't renewed, and delete it later if the owner chose that.
pub async fn keep_time(st: AppState) {
    let mut tick = tokio::time::interval(Duration::from_secs(every()));
    let mut looked = std::time::Instant::now();
    loop {
        tick.tick().await;
        if looked.elapsed() > Duration::from_secs(3600) {
            looked = std::time::Instant::now();
            see_computer(&st).await;
        }
        turn(&st, chrono::Utc::now().timestamp()).await;
    }
}

/// Tests look more often.
fn every() -> u64 {
    std::env::var("RPP_RENEW_CHECK_SECONDS").ok().and_then(|v| v.parse().ok()).unwrap_or(30).max(1)
}

const WARN_BEFORE: i64 = DAY;

async fn turn(st: &AppState, now: i64) {
    crate::hosting::end_bans(st, now);
    // Settings or owners may have changed how long servers run.
    let wrong = |d: &Data| d.servers.iter().any(|s| renew_days(d, s).is_some() != s.expires_at.is_some());
    if st.store.read(wrong) {
        let _ = st.store.write(|d| {
            let all = d.clone();
            for s in d.servers.iter_mut() {
                set_expiry(&all, s, None, now);
            }
        });
    }
    let servers: Vec<(ServerConfig, Option<i64>)> = st.store.read(|d| d.servers.iter().filter(|s| s.expires_at.is_some() && banned_owner(d, s).is_none()).map(|s| (s.clone(), deleted_at(d, s))).collect());
    for (cfg, gone_at) in servers {
        let end = cfg.expires_at.unwrap_or(i64::MAX);
        let rt = st.manager.get(&cfg);
        if end > now {
            // One warning for each turn. Short turns warn when half is left.
            let turn_len = st.store.read(|d| renew_days(d, &cfg)).unwrap_or(1) as i64 * DAY;
            if end - now <= WARN_BEFORE.min(turn_len / 2) && cfg.warned_for != end {
                note_warned(st, &cfg.id, end);
                let hours = ((end - now) as f64 / 3600.0).ceil().max(1.0) as i64;
                rt.push(format!("[Panel] This server stops in about {hours} hour{} unless it's renewed. Press Renew in the panel.", if hours == 1 { "" } else { "s" }));
                rt.emit("renew", format!("The server stops in about {hours} hour{} unless it's renewed.", if hours == 1 { "" } else { "s" }));
            }
            continue;
        }
        if !matches!(rt.status(), Status::Stopped | Status::Stopping) {
            rt.push("[Panel] This server wasn't renewed in time, so it's being stopped. Its files are still here. Press Renew to use it again.");
            rt.emit("expired", "The server wasn't renewed in time, so it was stopped.");
            crate::events::audit(st, "Rusty Panel Pro", "Stopped a server that wasn't renewed", &cfg.id, "");
            if rt.status() == Status::Installing {
                rt.set_cancel(true);
            } else {
                let (st, cfg) = (st.clone(), cfg.clone());
                tokio::spawn(async move { st.manager.stop(&cfg, None).await });
            }
            continue;
        }
        if gone_at.map(|t| t <= now).unwrap_or(false) && rt.status() == Status::Stopped {
            // Look once more, right before: it can have been renewed, or the setting changed.
            let still = st.store.read(|d| d.servers.iter().find(|s| s.id == cfg.id).map(|s| expired(s, now) && deleted_at(d, s).map(|t| t <= now).unwrap_or(false)).unwrap_or(false));
            if still {
                crate::events::audit(st, "Rusty Panel Pro", "Deleted a server that wasn't renewed", &cfg.id, &cfg.name);
                rt.emit("expired", "The server wasn't renewed, so it was deleted.");
                if let Err(e) = crate::api::erase(st, &cfg, true).await {
                    tracing::warn!("Couldn't delete the expired server {}: {}", cfg.name, e.message);
                }
            }
        }
    }
}

fn note_warned(st: &AppState, id: &str, end: i64) {
    let _ = st.store.write(|d| {
        if let Some(s) = d.servers.iter_mut().find(|s| s.id == id) {
            s.warned_for = end;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Edition;

    fn data() -> Data {
        let mut d = Data::default();
        d.users.push(User { id: "a".into(), username: "admin".into(), role: Role::Admin, ..Default::default() });
        d.users.push(User { id: "u".into(), username: "sam".into(), role: Role::User, ..Default::default() });
        d.settings.max_disk_mb = 0;
        d
    }

    fn server(id: &str, owner: &str, memory: u32, cpu: u32) -> ServerConfig {
        let mut s = ServerConfig::new(id.into(), Edition::Java, "paper".into(), "1.21".into(), 26000, memory);
        s.id = id.into();
        s.owner = owner.into();
        s.cpu = cpu;
        s
    }

    #[test]
    fn users_stay_inside_their_limits() {
        // The normal limits: 2 servers, 4096 MB, 2 cores.
        let mut d = data();
        assert!(fits(&d, &server("1", "u", 4096, 200)).is_ok());
        assert!(fits(&d, &server("1", "u", 4097, 200)).is_err());
        assert!(fits(&d, &server("1", "u", 1024, 201)).is_err());
        assert!(fits(&d, &server("1", "u", 1024, 0)).is_err(), "no limit isn't a way around the limit");
        assert!(fits(&d, &server("1", "a", 60000, 0)).is_ok() && fits(&d, &server("1", "", 60000, 0)).is_ok());
        d.servers.push(server("1", "u", 3000, 100));
        assert!(fits(&d, &server("2", "u", 1096, 100)).is_ok());
        assert!(fits(&d, &server("2", "u", 1097, 100)).is_err(), "all of a user's servers count together");
        // Making a server bigger counts it once.
        assert!(fits(&d, &server("1", "u", 4096, 200)).is_ok());
        d.servers.push(server("2", "u", 512, 50));
        assert!(fits(&d, &server("3", "u", 100, 10)).is_err());
        d.users[1].max_servers = Some(3);
        assert!(fits(&d, &server("3", "u", 100, 10)).is_ok());
        assert!(fits(&d, &server("1", "u", u32::MAX, 100)).is_err());
    }

    #[test]
    fn renewal_times() {
        let mut d = data();
        let mut s = server("1", "u", 1024, 100);
        set_expiry(&d, &mut s, None, 1000);
        assert_eq!(s.expires_at, Some(1000 + 3 * DAY));
        set_expiry(&d, &mut s, None, 5000);
        assert_eq!(s.expires_at, Some(1000 + 3 * DAY), "changing something else isn't renewing");
        assert!(!expired(&s, 1000) && expired(&s, 1000 + 3 * DAY));
        // Kept unless the panel's owner chose otherwise.
        assert_eq!(deleted_at(&d, &s), None);
        d.settings.expired_action = "delete".into();
        assert_eq!(deleted_at(&d, &s), Some(1000 + 6 * DAY));
        // Turned on long after it stopped: it still gets the full time.
        d.settings.delete_since = 100 * DAY;
        assert_eq!(deleted_at(&d, &s), Some(103 * DAY));
        d.settings.renew_days = 0;
        set_expiry(&d, &mut s, None, 5000);
        assert_eq!((s.expires_at, deleted_at(&d, &s)), (None, None));
        let mut own = server("2", "a", 1024, 0);
        d.settings.renew_days = 3;
        set_expiry(&d, &mut own, None, 5000);
        assert_eq!(own.expires_at, None);
    }

    #[test]
    fn disk_limits() {
        let mut d = data();
        assert!(fits(&d, &server("1", "u", 1024, 100)).is_ok(), "no disk limit, like after an update");
        d.settings.max_disk_mb = 10_000;
        assert!(fits(&d, &server("1", "u", 1024, 100)).unwrap_err().contains("Pick how much disk"));
        d.servers.push(server("1", "u", 1024, 50));
        d.servers.push(server("2", "u", 1024, 50));
        d.servers.push(server("3", "a", 1024, 50));
        d.servers[0].disk_mb = 4000;
        assert!(give_disks(&mut d) && !give_disks(&mut d));
        assert_eq!(d.servers.iter().map(|s| s.disk_mb).collect::<Vec<_>>(), [4000, 6000, 0]);
        assert!(fits(&d, &d.servers[1]).is_ok());
        let mut more = d.servers[1].clone();
        more.disk_mb = 6001;
        assert!(fits(&d, &more).unwrap_err().contains("too much disk"));
        d.users[1].max_disk_mb = Some(0);
        assert!(fits(&d, &more).is_ok());
    }

    #[test]
    fn auto_limits_leave_room() {
        let c = |gb: u64, cpus, disk: u64| Computer { memory_mb: gb * 1024, cpus, disk_mb: disk * 1024, disk_room_mb: disk * 1024 * 8 / 10 };
        for (gb, cpus, disk) in [(1, 1, 16), (2, 2, 32), (4, 4, 64), (8, 4, 256), (16, 8, 500), (64, 32, 4000)] {
            let c = c(gb, cpus, disk);
            for users in [1, 2, 4, 10] {
                let a = auto(&c, users);
                assert!(a.servers >= 1 && a.memory_mb >= 512 && a.cpu >= 50 && a.disk_mb >= 1024, "{a:?}");
                assert!(a.cpu < cpus * 100, "one user can't take every processor: {a:?}");
                if gb >= 8 {
                    assert!((a.memory_mb * users) as u64 <= c.memory_mb * 8 / 10, "{gb} GB for {users}: {a:?}");
                    assert!((a.disk_mb * users) as u64 <= c.disk_room_mb.max(10 * 1024), "{a:?}");
                }
            }
        }
        assert_eq!(auto(&c(8, 4, 256), 4), Amount { servers: 1, memory_mb: 1536, cpu: 150, disk_mb: 44 * 1024 });
        // Filled in once, and again only when the computer or the number of users changes.
        let mut d = data();
        d.computer = c(8, 4, 256);
        assert!(!apply_auto(&mut d));
        d.settings.limits_auto = true;
        assert!(apply_auto(&mut d) && d.settings.max_memory_mb == 1536);
        d.computer.disk_room_mb = 100;
        assert!(!apply_auto(&mut d) && d.settings.max_disk_mb == 44 * 1024);
        d.settings.auto_users = 2;
        assert!(apply_auto(&mut d));
    }

    #[test]
    fn big_servers_renew_sooner() {
        let mut d = data();
        d.computer = Computer { memory_mb: 16 * 1024, cpus: 4, disk_mb: 200 * 1024, disk_room_mb: 100 * 1024 };
        d.settings.renew_auto = true;
        let days = |d: &Data, mb, cpu, disk| {
            let mut s = server("1", "u", mb, cpu);
            s.disk_mb = disk;
            renew_days(d, &s)
        };
        assert_eq!((days(&d, 1024, 100, 5000), days(&d, 4096, 200, 20000), days(&d, 8192, 300, 40000)), (Some(7), Some(3), Some(1)));
        d.settings.renew_sizes = [0, 5, 2];
        assert_eq!((days(&d, 1024, 100, 5000), days(&d, 8192, 300, 40000)), (None, Some(2)));
        // A user's own number goes first, and a computer the panel knows nothing of uses the fixed one.
        d.users[1].renew_days = Some(9);
        assert_eq!(days(&d, 8192, 300, 40000), Some(9));
        d.users[1].renew_days = None;
        d.computer = Computer::default();
        assert_eq!(days(&d, 8192, 300, 40000), Some(3));
    }

    #[test]
    fn a_setting_never_takes_time_away() {
        let mut d = data();
        d.computer = Computer { memory_mb: 16 * 1024, cpus: 4, disk_mb: 200 * 1024, disk_room_mb: 100 * 1024 };
        d.settings.renew_days = 7;
        let mut s = server("1", "u", 8192, 300);
        set_expiry(&d, &mut s, None, 0);
        assert_eq!(s.expires_at, Some(7 * DAY));
        // Auto gives this big server 1 day, from its next renewal on. Other changes don't shorten it.
        d.settings.renew_auto = true;
        set_expiry(&d, &mut s, None, 1000);
        let same = s.clone();
        set_expiry(&d, &mut s, Some(&same), 1000);
        assert_eq!(s.expires_at, Some(7 * DAY));
        // A small one that's made big right after renewing can't keep its long turn.
        let mut small = server("2", "u", 1024, 100);
        small.disk_mb = 5000;
        set_expiry(&d, &mut small, None, 0);
        assert_eq!(small.expires_at, Some(7 * DAY));
        let was = small.clone();
        (small.memory_mb, small.cpu) = (8192, 300);
        set_expiry(&d, &mut small, Some(&was), 1000);
        assert_eq!(small.expires_at, Some(1000 + DAY));
        // An admin's server that becomes a user's gets a full turn.
        let mut own = server("3", "a", 1024, 100);
        own.disk_mb = 5000;
        let was = own.clone();
        own.owner = "u".into();
        set_expiry(&d, &mut own, Some(&was), 1000);
        assert_eq!(own.expires_at, Some(1000 + 7 * DAY));
    }
}
