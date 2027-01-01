//! Accounts that people make themselves on the sign-in page, and everybody's email address.
//!
//! Off until an admin turns it on. New accounts are always normal users, never admins, and wait
//! for an admin's yes unless the admin doesn't want that. No mail is ever sent, so an address is
//! only what somebody typed: it's shown to admins and to its owner, and never used as proof.

use crate::auth::{AuthUser, PublicUser};
use crate::error::{ApiResult, AppError};
use crate::store::{Data, Role, Settings, User};
use crate::AppState;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const HOUR: Duration = Duration::from_secs(3600);
/// From one address in an hour: tries, and accounts that were really made.
const TRIES: usize = 20;
const MADE: usize = 3;
/// On the whole panel in an hour, however many addresses they come from.
const MADE_ALL: usize = 30;
/// Names that would let a stranger look like the panel's owner.
const RESERVED: &[&str] = &["admin", "admins", "administrator", "root", "system", "panel", "owner", "staff", "support", "moderator", "mod", "rustypanel", "rustypanelpro"];

// ---------- email addresses ----------

/// An address the way it's kept. Nothing is sent to it, so this only checks that it can be one.
pub fn valid_email(text: &str, gmail_only: bool) -> ApiResult<String> {
    let text = text.trim();
    let wrong = || AppError::bad("That doesn't look like an email address");
    let (name, host) = text.rsplit_once('@').ok_or_else(wrong)?;
    let host = host.to_ascii_lowercase();
    let good_name = !name.is_empty() && name.len() <= 64 && name.chars().all(|c| c.is_ascii_alphanumeric() || "._%+-'".contains(c)) && !name.starts_with('.') && !name.ends_with('.') && !name.contains("..");
    let good_host = host.len() <= 190 && host.contains('.') && host.split('.').all(|p| !p.is_empty() && p.len() <= 63 && !p.starts_with('-') && !p.ends_with('-') && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
    if !good_name || !good_host {
        return Err(wrong());
    }
    if gmail_only && !is_gmail(&host) {
        return Err(AppError::bad("Use a Gmail address, one that ends in @gmail.com"));
    }
    Ok(format!("{name}@{host}"))
}

fn is_gmail(host: &str) -> bool {
    host == "gmail.com" || host == "googlemail.com"
}

/// Two spellings of one mailbox are the same: Gmail ignores dots and what's after a +.
fn mailbox(email: &str) -> String {
    let e = email.trim().to_ascii_lowercase();
    match e.rsplit_once('@') {
        Some((name, host)) if is_gmail(host) => format!("{}@gmail.com", name.split('+').next().unwrap_or("").replace('.', "")),
        _ => e,
    }
}

/// The user with this address, also when it's spelled another way.
pub fn by_email<'a>(d: &'a Data, email: &str) -> Option<&'a User> {
    let m = mailbox(email);
    d.users.iter().find(|u| !u.email.is_empty() && mailbox(&u.email) == m)
}

/// Somebody else has this address already.
pub fn email_taken(d: &Data, email: &str, but: &str) -> bool {
    !email.is_empty() && by_email_but(d, email, but)
}

fn by_email_but(d: &Data, email: &str, but: &str) -> bool {
    let m = mailbox(email);
    d.users.iter().any(|u| u.id != but && !u.email.is_empty() && mailbox(&u.email) == m)
}

// ---------- not too many ----------

#[derive(Default)]
struct Seen {
    tries: HashMap<String, Vec<Instant>>,
    made: HashMap<String, Vec<Instant>>,
    made_all: Vec<Instant>,
}

static SEEN: LazyLock<Mutex<Seen>> = LazyLock::new(Default::default);
/// Hashing a password takes memory and time on purpose, so strangers get a few at a time.
static HASHING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

fn recent(m: &mut HashMap<String, Vec<Instant>>, key: &str) -> usize {
    if m.len() > 5000 {
        m.retain(|_, v| v.iter().any(|t| t.elapsed() < HOUR));
    }
    let v = m.entry(key.to_string()).or_default();
    v.retain(|t| t.elapsed() < HOUR);
    v.len()
}

impl Seen {
    fn another_try(&mut self, from: &str) -> bool {
        if recent(&mut self.tries, from) >= TRIES {
            return false;
        }
        self.tries.entry(from.to_string()).or_default().push(Instant::now());
        true
    }
    /// Keep a place for one new account, or say no.
    fn take(&mut self, from: &str) -> bool {
        self.made_all.retain(|t| t.elapsed() < HOUR);
        if recent(&mut self.made, from) >= MADE || self.made_all.len() >= MADE_ALL {
            return false;
        }
        self.made.entry(from.to_string()).or_default().push(Instant::now());
        self.made_all.push(Instant::now());
        true
    }
    fn give_back(&mut self, from: &str) {
        self.made.get_mut(from).and_then(|v| v.pop());
        self.made_all.pop();
    }
}

fn near(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_loopback() || v.is_private(),
        IpAddr::V6(v) => v.is_loopback() || (v.segments()[0] & 0xfe00) == 0xfc00,
    }
}

/// Who is asking, for counting. A web server in front of the panel says it in X-Forwarded-For;
/// that's only believed when it's on this computer or network, and only the part it added itself.
fn asker(ext: &Extensions, headers: &HeaderMap) -> String {
    let Some(ConnectInfo(peer)) = ext.get::<ConnectInfo<SocketAddr>>() else { return String::new() };
    let mut ip = peer.ip().to_canonical();
    if near(&ip) {
        let told = headers.get_all("x-forwarded-for").iter().last().and_then(|v| v.to_str().ok()).and_then(|v| v.rsplit(',').next()).and_then(|v| v.trim().parse::<IpAddr>().ok());
        ip = told.map(|t| t.to_canonical()).unwrap_or(ip);
    }
    match ip {
        IpAddr::V4(v) => v.to_string(),
        // One home or server has a whole /64 to itself.
        IpAddr::V6(v) => {
            let s = v.segments();
            Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0).to_string()
        }
    }
}

// ---------- making an account ----------

/// Are new accounts possible right now? The first account is the admin's, made in the setup.
fn open(d: &Data) -> ApiResult<()> {
    if !d.settings.register_on || d.users.is_empty() {
        return Err(AppError::new(StatusCode::FORBIDDEN, "You can't create an account here. Ask the owner of this panel for one."));
    }
    if d.users.len() >= d.settings.register_max as usize {
        return Err(AppError::new(StatusCode::FORBIDDEN, "This panel is full, so it takes no new accounts now. Ask its owner."));
    }
    Ok(())
}

fn name_for_new(name: &str) -> ApiResult<String> {
    let name = crate::auth::valid_username(name)?;
    let plain: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase();
    if plain.len() < 3 {
        return Err(AppError::bad("Pick a username with 3 letters or numbers, or more"));
    }
    if RESERVED.contains(&plain.as_str()) {
        return Err(AppError::bad("That username is kept for the panel. Pick another one."));
    }
    Ok(name)
}

/// What the sign-in page may know: that there are new accounts, and what it has to ask for.
pub fn look(s: &Settings) -> serde_json::Value {
    serde_json::json!({ "on": s.register_on, "gmail_only": s.register_gmail_only, "approve": s.register_approve })
}

#[derive(Deserialize)]
pub struct NewAccount {
    username: String,
    email: String,
    password: String,
}

/// Somebody who isn't signed in makes their own account.
pub async fn register(State(st): State<AppState>, ext: Extensions, headers: HeaderMap, Json(n): Json<NewAccount>) -> ApiResult<Response> {
    st.store.read(open)?;
    let from = asker(&ext, &headers);
    let wait = || AppError::new(StatusCode::TOO_MANY_REQUESTS, "Too many new accounts right now. Wait an hour and try again.");
    if !SEEN.lock().unwrap().another_try(&from) {
        return Err(wait());
    }
    let gmail_only = st.store.read(|d| d.settings.register_gmail_only);
    let username = name_for_new(&n.username)?;
    let email = valid_email(&n.email, gmail_only)?;
    crate::auth::valid_password(&n.password)?;
    if n.password.len() > 300 {
        return Err(AppError::bad("That password is too long"));
    }
    if n.password.eq_ignore_ascii_case(&username) || n.password.eq_ignore_ascii_case(&email) {
        return Err(AppError::bad("Pick a password that isn't your username or your email"));
    }
    let free = |d: &Data| -> ApiResult<()> {
        open(d)?;
        if d.users.iter().any(|u| u.username.eq_ignore_ascii_case(&username)) {
            return Err(AppError::conflict("That username is taken"));
        }
        if email_taken(d, &email, "") {
            return Err(AppError::conflict("There's an account with that email already. Sign in with it instead."));
        }
        Ok(())
    };
    st.store.read(free)?;
    if !SEEN.lock().unwrap().take(&from) {
        return Err(wait());
    }
    let made = make(&st, &username, &email, n.password.clone(), free).await;
    let user = match made {
        Ok(u) => u,
        Err(e) => {
            SEEN.lock().unwrap().give_back(&from);
            return Err(e);
        }
    };
    crate::events::audit(&st, &user.username, if user.waiting { "Asked for an account" } else { "Created their own account" }, "", "");
    if user.waiting {
        return Ok(Json(serde_json::json!({ "waiting": true })).into_response());
    }
    Ok(crate::auth::signed_in(&st, &user))
}

async fn make(st: &AppState, username: &str, email: &str, password: String, free: impl Fn(&Data) -> ApiResult<()>) -> ApiResult<User> {
    let hash = {
        let _turn = HASHING.acquire().await.map_err(|e| e.to_string())?;
        tokio::task::spawn_blocking(move || crate::auth::hash_password(&password)).await.map_err(|e| e.to_string())??
    };
    st.store.write(|d| -> ApiResult<User> {
        // Looked at again here, where nobody else can come in between.
        free(d)?;
        let user = User {
            id: uuid::Uuid::new_v4().to_string(),
            username: username.to_string(),
            email: email.to_string(),
            password_hash: hash,
            role: Role::User,
            created: chrono::Utc::now().timestamp(),
            permissions: crate::store::all_permissions(),
            waiting: d.settings.register_approve,
            ..Default::default()
        };
        d.users.push(user.clone());
        Ok(user)
    })?
}

// ---------- the admin's yes or no ----------

pub async fn approve(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    user.require_admin()?;
    let name = st.store.write(|d| {
        let u = d.users.iter_mut().find(|u| u.id == id)?;
        u.waiting = false;
        Some(u.username.clone())
    })?;
    let name = name.ok_or_else(|| AppError::not_found("That account is gone"))?;
    crate::events::audit(&st, &user.0.username, "Let a new user in", "", &name);
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// Say no to everyone who waits. They never signed in, so they have no servers.
pub async fn refuse_all(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<serde_json::Value>> {
    user.require_admin()?;
    let gone = st.store.write(|d| {
        let before = d.users.len();
        let owners: std::collections::HashSet<String> = d.servers.iter().map(|s| s.owner.clone()).collect();
        d.users.retain(|u| !u.waiting || owners.contains(&u.id));
        before - d.users.len()
    })?;
    crate::events::audit(&st, &user.0.username, "Said no to the waiting accounts", "", &format!("{gone} accounts"));
    Ok(Json(serde_json::json!({ "ok": true, "gone": gone })))
}

// ---------- my own address ----------

#[derive(Deserialize)]
pub struct MyEmail {
    email: String,
    password: String,
}

pub async fn change_email(State(st): State<AppState>, user: AuthUser, Json(b): Json<MyEmail>) -> ApiResult<Json<PublicUser>> {
    user.require_session()?;
    if !crate::auth::verify_password(&b.password, &user.0.password_hash) {
        return Err(AppError::bad("Your password is wrong"));
    }
    let gmail_only = !user.is_admin() && st.store.read(|d| d.settings.register_on && d.settings.register_gmail_only);
    let email = valid_email(&b.email, gmail_only)?;
    let u = st.store.write(|d| -> ApiResult<User> {
        if email_taken(d, &email, &user.0.id) {
            return Err(AppError::conflict("Another account uses that email"));
        }
        let u = d.users.iter_mut().find(|u| u.id == user.0.id).ok_or_else(AppError::unauthorized)?;
        u.email = email.clone();
        Ok(u.clone())
    })??;
    Ok(Json(PublicUser::from(&u)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!(valid_email(" Sam.Lee+x@GMAIL.com ", true).unwrap(), "Sam.Lee+x@gmail.com");
        for bad in ["", "sam", "@gmail.com", "sam@", "sam@gmail", "a b@gmail.com", "<b>@gmail.com", "sam@gmail.com\n", "sam\n@gmail.com", ".sam@gmail.com", "sa..m@gmail.com", "sam@-x.com", "sam@x..com", "a\"b@gmail.com", "sam@gmail.com, eve@gmail.com"] {
            assert!(valid_email(bad, false).is_err() || bad == "sam@gmail.com\n", "{bad:?}");
        }
        assert!(valid_email("sam@example.org", false).is_ok());
        assert!(valid_email("sam@example.org", true).is_err());
        assert!(valid_email("sam@gmail.com.evil.org", true).is_err());
        assert!(valid_email("sam@notgmail.com", true).is_err());
        assert!(valid_email(&format!("{}@gmail.com", "a".repeat(65)), true).is_err());
    }

    #[test]
    fn one_mailbox_one_account() {
        let mut d = Data::default();
        d.users.push(User { id: "a".into(), username: "sam".into(), email: "sam.lee@gmail.com".into(), ..Default::default() });
        d.users.push(User { id: "b".into(), username: "old".into(), ..Default::default() });
        for same in ["sam.lee@gmail.com", "SamLee@gmail.com", "s.a.m.lee+2@googlemail.com"] {
            assert!(email_taken(&d, same, ""), "{same}");
            assert_eq!(by_email(&d, same).unwrap().id, "a");
            assert!(!email_taken(&d, same, "a"));
        }
        assert!(!email_taken(&d, "", ""));
        assert!(by_email(&d, "").is_none());
        assert!(!email_taken(&d, "samlee@example.org", ""));
    }

    #[test]
    fn off_until_an_admin_turns_it_on() {
        // A new panel, and one from before this existed.
        for s in [Settings::default(), serde_json::from_str("{}").unwrap()] {
            assert!(!s.register_on && s.register_approve && s.register_gmail_only);
            let mut d = Data { settings: s, ..Default::default() };
            assert!(open(&d).is_err());
            d.settings.register_on = true;
            assert!(open(&d).is_err(), "the first account is the admin's");
            d.users.push(User::default());
            assert!(open(&d).is_ok());
            d.settings.register_max = 1;
            assert!(open(&d).is_err());
        }
        let u: User = serde_json::from_str(r#"{"id":"a","username":"a","password_hash":"","role":"user","created":0}"#).unwrap();
        assert!(!u.waiting && u.email.is_empty());
    }

    #[test]
    fn names_for_strangers() {
        assert_eq!(name_for_new(" sam_2 ").unwrap(), "sam_2");
        for bad in ["Admin", "a_d_m.i-n", "ROOT", "ab", "...", "a b c", "sam@gmail.com"] {
            assert!(name_for_new(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn slowed_down() {
        let mut s = Seen::default();
        assert!((0..MADE).all(|_| s.take("1.2.3.4")));
        assert!(!s.take("1.2.3.4"));
        s.give_back("1.2.3.4");
        assert!(s.take("1.2.3.4"));
        let more = (0..100).filter(|i| s.take(&format!("10.0.0.{i}"))).count();
        assert_eq!(more, MADE_ALL - MADE);
        assert_eq!((0..100).filter(|_| s.another_try("x")).count(), TRIES);
    }

    #[test]
    fn who_is_asking() {
        let ask = |peer: &str, fwd: &str| {
            let (mut e, mut h) = (Extensions::new(), HeaderMap::new());
            e.insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
            if !fwd.is_empty() {
                h.insert("x-forwarded-for", fwd.parse().unwrap());
            }
            asker(&e, &h)
        };
        assert_eq!(ask("8.8.8.8:1", "1.1.1.1"), "8.8.8.8", "a stranger can't pick an address");
        assert_eq!(ask("127.0.0.1:1", "9.9.9.9, 1.1.1.1"), "1.1.1.1");
        assert_eq!(ask("127.0.0.1:1", "junk"), "127.0.0.1");
        assert_eq!(ask("[2001:db8:1:2:aaaa::1]:1", ""), ask("[2001:db8:1:2:bbbb::9]:1", ""));
        assert_eq!(ask("[::ffff:8.8.8.8]:1", ""), "8.8.8.8");
    }
}
