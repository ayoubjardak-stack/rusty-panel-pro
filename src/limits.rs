//! What users may have, and renewing: a user's server stops after a few days unless they renew it.
//!
//! Servers that belong to the panel (no owner) or to an admin have no limits and never expire.

use crate::auth::AuthUser;
use crate::error::{ApiResult, AppError};
use crate::runtime::Status;
use crate::store::{Data, Role, ServerConfig, User};
use crate::AppState;
use axum::extract::{Path, State};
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
}

/// The user a server belongs to, when that user has limits.
pub fn limited_owner<'a>(d: &'a Data, cfg: &ServerConfig) -> Option<&'a User> {
    d.user(&cfg.owner).filter(|u| u.role != Role::Admin)
}

/// The most this user may have.
pub fn allowed(d: &Data, u: &User) -> Amount {
    Amount { servers: u.max_servers.unwrap_or(d.settings.max_servers), memory_mb: u.max_memory_mb.unwrap_or(d.settings.max_memory_mb), cpu: u.max_cpu.unwrap_or(d.settings.max_cpu) }
}

/// What this user's servers take together, running or not.
pub fn used(d: &Data, user: &str, except: Option<&str>) -> Amount {
    d.servers.iter().filter(|s| s.owner == user && Some(s.id.as_str()) != except).fold(Amount::default(), |a, s| Amount { servers: a.servers + 1, memory_mb: a.memory_mb.saturating_add(s.memory_mb), cpu: a.cpu.saturating_add(s.cpu) })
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
    Ok(())
}

// ---------- renewing ----------

/// How many days this server runs before it must be renewed. None: it doesn't have to be.
pub fn renew_days(d: &Data, cfg: &ServerConfig) -> Option<u32> {
    let u = limited_owner(d, cfg)?;
    Some(u.renew_days.unwrap_or(d.settings.renew_days)).filter(|n| *n > 0)
}

/// Put a server's end time right after its owner or the settings changed. Call it on every change.
pub fn set_expiry(d: &Data, cfg: &mut ServerConfig, now: i64) {
    cfg.expires_at = match (renew_days(d, cfg), cfg.expires_at) {
        (None, _) => None,
        (Some(n), None) => Some(now + n as i64 * DAY),
        // The time got shorter: nobody keeps more than a full turn.
        (Some(n), Some(t)) => Some(t.min(now + n as i64 * DAY)),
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
        "expires_at": cfg.expires_at, "renew_days": renew_days(d, cfg), "deleted_at": deleted_at(d, cfg),
    })
}

/// Everything that can keep a server from starting. This is the one place every start goes through.
pub async fn may_start(st: &AppState, cfg: &ServerConfig) -> Result<(), String> {
    let limited = st.store.read(|d| -> Result<bool, String> {
        let now = d.servers.iter().find(|s| s.id == cfg.id).ok_or("This server was deleted")?;
        if expired(now, chrono::Utc::now().timestamp()) {
            return Err("This server's time is up. Press Renew to use it again.".into());
        }
        // Limits can have been lowered since the server was made.
        fits(d, now)?;
        Ok(limited_owner(d, now).is_some())
    })?;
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
        let s = d.servers.iter_mut().find(|s| s.id == id).unwrap();
        s.expires_at = Some(now + days as i64 * DAY);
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
    loop {
        tick.tick().await;
        turn(&st, chrono::Utc::now().timestamp()).await;
    }
}

/// Tests look more often.
fn every() -> u64 {
    std::env::var("RPP_RENEW_CHECK_SECONDS").ok().and_then(|v| v.parse().ok()).unwrap_or(30).max(1)
}

const WARN_BEFORE: i64 = DAY;

async fn turn(st: &AppState, now: i64) {
    // Settings or owners may have changed how long servers run.
    let wrong = |d: &Data| d.servers.iter().any(|s| renew_days(d, s).is_some() != s.expires_at.is_some());
    if st.store.read(wrong) {
        let _ = st.store.write(|d| {
            let all = d.clone();
            for s in d.servers.iter_mut() {
                set_expiry(&all, s, now);
            }
        });
    }
    let servers: Vec<(ServerConfig, Option<i64>)> = st.store.read(|d| d.servers.iter().filter(|s| s.expires_at.is_some()).map(|s| (s.clone(), deleted_at(d, s))).collect());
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
        set_expiry(&d, &mut s, 1000);
        assert_eq!(s.expires_at, Some(1000 + 3 * DAY));
        set_expiry(&d, &mut s, 5000);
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
        set_expiry(&d, &mut s, 5000);
        assert_eq!((s.expires_at, deleted_at(&d, &s)), (None, None));
        let mut own = server("2", "a", 1024, 0);
        d.settings.renew_days = 3;
        set_expiry(&d, &mut own, 5000);
        assert_eq!(own.expires_at, None);
    }
}
