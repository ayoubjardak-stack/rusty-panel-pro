//! Who is using the panel right now, and Auto ban: internet addresses that try too many passwords
//! or make too many accounts can't do that for a while.
//!
//! Only the address is blocked, never an account, so nobody can lock a customer or an admin out by
//! typing wrong passwords for them. People who are signed in already stay signed in. An address that
//! several customers or an admin use isn't blocked, because it stands for a whole office or a
//! web server in front of the panel.

use crate::error::{ApiResult, AppError};
use crate::store::{Block, User};
use crate::AppState;
use axum::http::StatusCode;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

// ---------- who is here ----------

/// An open page asks the panel something at least every 45 seconds.
const ONLINE: i64 = 120;
/// When, and false once they signed out.
static HERE: LazyLock<Mutex<HashMap<String, (i64, bool)>>> = LazyLock::new(Default::default);

/// This user has the panel open.
pub fn here(user: &str) {
    HERE.lock().unwrap().insert(user.to_string(), (now(), true));
}

/// They signed out, or were banned. Another open page of theirs says "here" again.
pub fn left(user: &str) {
    if let Some(h) = HERE.lock().unwrap().get_mut(user) {
        h.1 = false;
    }
}

/// When a user last had the panel open, and whether that's now.
pub fn last_seen(u: &User) -> (i64, bool) {
    let (t, open) = HERE.lock().unwrap().get(&u.id).copied().unwrap_or_default();
    (t.max(u.last_seen), open && t > now() - ONLINE)
}

/// Keep it for after a restart. All at once every few minutes, because each write saves everything.
pub async fn write_down(st: AppState) {
    let mut tick = tokio::time::interval(Duration::from_secs(300));
    loop {
        tick.tick().await;
        save_seen(&st);
    }
}

/// Also when the panel stops, so an update doesn't forget who was here.
pub fn save_seen(st: &AppState) {
    let seen = HERE.lock().unwrap().clone();
    if st.store.read(|d| d.users.iter().any(|u| seen.get(&u.id).is_some_and(|(t, _)| *t > u.last_seen))) {
        let _ = st.store.write(|d| {
            for u in d.users.iter_mut() {
                u.last_seen = seen.get(&u.id).map_or(0, |(t, _)| *t).max(u.last_seen);
            }
        });
    }
    // Who is gone for an hour doesn't have to stay in memory.
    HERE.lock().unwrap().retain(|_, (t, _)| *t > now() - 3600);
}

// ---------- addresses ----------

const WINDOW: Duration = Duration::from_secs(600);
const DAY: Duration = Duration::from_secs(86400);
/// This many different people signing in from one address makes it a shared one.
const SHARED: usize = 3;
/// Refused new accounts from one address in an hour before it counts as an attack.
const ACCOUNTS: usize = 10;

#[derive(Default)]
struct Seen {
    wrong: HashMap<String, Vec<Instant>>,
    accounts: HashMap<String, Vec<Instant>>,
    /// Who signed in from an address, when, and whether it was an admin.
    good: HashMap<String, HashMap<String, (Instant, bool)>>,
}
static SEEN: LazyLock<Mutex<Seen>> = LazyLock::new(Default::default);

/// Count one more, and say how many there were in this time.
fn count(m: &mut HashMap<String, Vec<Instant>>, from: &str, within: Duration) -> usize {
    if m.len() > 5000 {
        m.retain(|_, v| v.iter().any(|t| t.elapsed() < within));
    }
    let v = m.entry(from.to_string()).or_default();
    v.retain(|t| t.elapsed() < within);
    v.push(Instant::now());
    v.len()
}

impl Seen {
    fn shared(&self, from: &str) -> bool {
        self.good.get(from).is_some_and(|g| {
            let now: Vec<_> = g.values().filter(|(t, _)| t.elapsed() < DAY).collect();
            now.len() >= SHARED || now.iter().any(|(_, admin)| *admin)
        })
    }
}

/// An address that stands for one place. This computer itself never does: that's a web server in
/// front of the panel which doesn't say who is asking.
fn one_place(from: &str) -> bool {
    !from.is_empty() && from.parse::<std::net::IpAddr>().is_ok_and(|ip| match ip {
            std::net::IpAddr::V4(v) => !v.is_loopback(),
            // Of an IPv6 address only the network is kept, so ::1 reads as :: here, and every
            // computer on the local cable as fe80::.
            std::net::IpAddr::V6(v) => !v.is_loopback() && !v.is_unspecified() && v.segments()[0] & 0xffc0 != 0xfe80,
        })
}

/// May this address sign in or make an account now?
pub fn may_enter(st: &AppState, from: &str) -> ApiResult<()> {
    let t = now();
    let left = st.store.read(|d| d.blocks.iter().filter(|b| b.address == from && b.until > t).map(|b| b.until - t).max());
    match left {
        // Signed-in admins see why, in Admin settings.
        Some(s) => Err(AppError::new(StatusCode::TOO_MANY_REQUESTS, format!("Too many tries from your internet address. Try again in {} minutes.", (s + 59) / 60))),
        None => Ok(()),
    }
}

pub fn signed_in(from: &str, user: &str, admin: bool) {
    here(user);
    let mut s = SEEN.lock().unwrap();
    s.wrong.remove(from);
    if s.good.len() > 5000 {
        s.good.retain(|_, g| g.values().any(|(t, _)| t.elapsed() < DAY));
    }
    s.good.entry(from.to_string()).or_default().insert(user.to_string(), (Instant::now(), admin));
}

pub fn wrong_password(st: &AppState, from: &str) {
    let (on, tries) = st.store.read(|d| (d.settings.auto_ban, d.settings.auto_ban_tries as usize));
    let mut s = SEEN.lock().unwrap();
    let n = count(&mut s.wrong, from, WINDOW);
    let block = on && n >= tries && one_place(from) && !s.shared(from);
    drop(s);
    if block {
        add(st, from, format!("{n} wrong passwords in 10 minutes"));
    }
}

/// It asked for more accounts than one place gets in an hour.
pub fn too_many_accounts(st: &AppState, from: &str) {
    let on = st.store.read(|d| d.settings.auto_ban);
    let mut s = SEEN.lock().unwrap();
    let n = count(&mut s.accounts, from, Duration::from_secs(3600));
    let block = on && n >= ACCOUNTS && one_place(from) && !s.shared(from);
    drop(s);
    if block {
        add(st, from, "Kept making new accounts after the limit".into());
    }
}

fn add(st: &AppState, from: &str, why: String) {
    let t = now();
    let made = st.store.write(|d| {
        if d.blocks.iter().any(|b| b.address == from && b.until > t) {
            return false;
        }
        d.blocks.retain(|b| b.until > t && b.address != from);
        // Somebody with very many addresses can't fill the panel's own file.
        if d.blocks.len() >= 5000 {
            d.blocks.remove(0);
        }
        d.blocks.push(Block { address: from.to_string(), why: why.clone(), at: t, until: t + d.settings.auto_ban_minutes as i64 * 60 });
        true
    });
    if made.unwrap_or(false) {
        forgive(from);
        crate::events::audit(st, "Auto ban", "Blocked an address", "", &format!("{from}: {why}"));
    }
}

/// Start counting from nothing again.
pub fn forgive(from: &str) {
    let mut s = SEEN.lock().unwrap();
    s.wrong.remove(from);
    s.accounts.remove(from);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_addresses() {
        let mut s = Seen::default();
        let mut came = |a: &str, u: &str, admin: bool| {
            s.good.entry(a.into()).or_default().insert(u.into(), (Instant::now(), admin));
            s.shared(a)
        };
        assert!(!came("1.1.1.1", "sam", false) && !came("1.1.1.1", "sam", false) && !came("1.1.1.1", "eve", false));
        assert!(came("1.1.1.1", "kim", false));
        assert!(came("2.2.2.2", "boss", true));
        assert!(!s.shared("3.3.3.3"));
    }

    #[test]
    fn places() {
        assert!(one_place("8.8.8.8") && one_place("192.168.1.9") && one_place("2001:db8:1:2::"));
        assert!(!one_place("") && !one_place("127.0.0.1") && !one_place("::1") && !one_place("::") && !one_place("fe80::") && !one_place("nonsense"));
    }

    #[test]
    fn counting() {
        let mut m = HashMap::new();
        assert_eq!((0..4).map(|_| count(&mut m, "a", WINDOW)).collect::<Vec<_>>(), [1, 2, 3, 4]);
        assert_eq!(count(&mut m, "b", WINDOW), 1);
        assert_eq!(count(&mut m, "a", Duration::ZERO), 1);
    }
}
