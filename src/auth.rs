//! Sign-in, sessions and user management.

use crate::error::{ApiResult, AppError};
use crate::store::{Role, User};
use crate::AppState;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::header::{COOKIE, SET_COOKIE};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue};
use axum::response::IntoResponse;
use axum::Json;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const COOKIE_NAME: &str = "rpp_session";
const SESSION_LIFETIME: Duration = Duration::from_secs(7 * 24 * 3600);

#[derive(Default)]
pub struct Sessions {
    map: Mutex<HashMap<String, (String, Instant)>>,
}

impl Sessions {
    pub fn create(&self, user_id: &str) -> String {
        let mut bytes = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut bytes);
        let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let mut map = self.map.lock().unwrap();
        map.retain(|_, (_, exp)| *exp > Instant::now());
        map.insert(token.clone(), (user_id.to_string(), Instant::now() + SESSION_LIFETIME));
        token
    }
    pub fn user_for(&self, token: &str) -> Option<String> {
        let map = self.map.lock().unwrap();
        map.get(token).filter(|(_, exp)| *exp > Instant::now()).map(|(u, _)| u.clone())
    }
    pub fn remove(&self, token: &str) {
        if let Some((user, _)) = self.map.lock().unwrap().remove(token) {
            crate::guard::left(&user);
        }
    }
    pub fn remove_user(&self, user_id: &str) {
        self.map.lock().unwrap().retain(|_, (u, _)| u != user_id);
    }
}

pub fn hash_password(pw: &str) -> ApiResult<String> {
    let salt = SaltString::generate(&mut argon2::password_hash::rand_core::OsRng);
    Ok(Argon2::default().hash_password(pw.as_bytes(), &salt).map_err(|e| e.to_string())?.to_string())
}

pub fn verify_password(pw: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .map(|h| Argon2::default().verify_password(pw.as_bytes(), &h).is_ok())
        .unwrap_or(false)
}

fn token_from(headers: &HeaderMap) -> Option<String> {
    headers.get_all(COOKIE).iter().filter_map(|v| v.to_str().ok()).find_map(|c| {
        c.split(';').map(str::trim).find_map(|kv| kv.strip_prefix(&format!("{COOKIE_NAME}=")).map(String::from))
    })
}

/// The name of whoever made this request, if signed in.
pub fn username_for(st: &AppState, headers: &HeaderMap) -> Option<String> {
    if let Some(key) = bearer(headers) {
        let h = sha256_hex(&key);
        return st.store.read(|d| d.users.iter().find(|u| u.api_keys.iter().any(|k| k.hash == h)).map(|u| format!("{} (API key)", u.username)));
    }
    let uid = st.sessions.user_for(&token_from(headers)?)?;
    st.store.read(|d| d.users.iter().find(|u| u.id == uid).map(|u| u.username.clone()))
}

/// The signed-in user; a handler that takes it is only reachable when signed in.
/// The second field is true when the request came with an API key instead of a sign-in.
pub struct AuthUser(pub User, pub bool);

impl AuthUser {
    pub fn is_admin(&self) -> bool {
        self.0.role == Role::Admin
    }
    pub fn require_admin(&self) -> ApiResult<()> {
        if self.is_admin() { Ok(()) } else { Err(AppError::forbidden()) }
    }
    pub fn can_access(&self, server_id: &str) -> bool {
        self.is_admin() || self.0.servers.iter().any(|s| s == server_id) || crate::STATE.get().is_some_and(|st| st.store.read(|d| d.servers.iter().any(|s| s.id == server_id && s.owner == self.0.id)))
    }
    pub fn require_server(&self, server_id: &str) -> ApiResult<()> {
        if self.can_access(server_id) { Ok(()) } else { Err(AppError::forbidden()) }
    }
    pub fn has_permission(&self, perm: &str) -> bool {
        self.is_admin() || self.0.permissions.iter().any(|p| p == perm)
    }
    /// Passwords, two-factor and API keys can only be changed from a real sign-in.
    pub fn require_session(&self) -> ApiResult<()> {
        if self.1 { Err(AppError::new(axum::http::StatusCode::FORBIDDEN, "API keys can't change passwords, two-factor sign-in or API keys")) } else { Ok(()) }
    }
}

/// This user still has to turn on two-factor sign-in, because the panel asks it of everyone.
pub fn must_2fa(d: &crate::store::Data, u: &User) -> bool {
    d.settings.require_2fa && u.totp_secret.is_none()
}

/// What somebody can do before that: see who they are, accept the disclaimer and turn it on.
fn before_2fa(path: &str) -> bool {
    matches!(path.trim_start_matches("/api"), "/me" | "/me/disclaimer" | "/me/password" | "/me/2fa/start" | "/me/2fa/confirm")
}

/// May this user open this server: it's theirs, or an admin shared it with them.
pub fn may_open(u: &User, s: &crate::store::ServerConfig) -> bool {
    u.role == Role::Admin || s.owner == u.id || u.servers.contains(&s.id)
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    let v = headers.get(axum::http::header::AUTHORIZATION)?.to_str().ok()?;
    let t = v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer "))?.trim();
    t.starts_with("rpp_").then(|| t.to_string())
}

/// Find the user an API key belongs to, and note when it was used.
fn user_for_key(st: &AppState, key: &str) -> Option<User> {
    let h = sha256_hex(key);
    let now = chrono::Utc::now().timestamp();
    st.store
        .write(|d| {
            let u = d.users.iter_mut().find(|u| u.api_keys.iter().any(|k| k.hash == h))?;
            if let Some(k) = u.api_keys.iter_mut().find(|k| k.hash == h) {
                if now - k.last_used > 60 {
                    k.last_used = now;
                }
            }
            Some(u.clone())
        })
        .ok()
        .flatten()
}

/// Which permission a server API call needs, by its path and method.
pub fn permission_for(method: &str, path: &str) -> Option<&'static str> {
    let p = path.trim_start_matches("/api");
    let parts: Vec<&str> = p.trim_start_matches('/').split('/').collect();
    if parts.first() != Some(&"servers") || parts.len() < 2 {
        return None;
    }
    let write = method != "GET";
    Some(match (parts.get(2).copied(), write) {
        (None, true) if method == "PUT" => "config",
        (Some("power"), _) => "power",
        (Some("command"), _) => "commands",
        (Some("files"), _) => "files",
        (Some("backups"), _) => "backups",
        (Some("schedules" | "idle"), true) => "schedule",
        (Some("properties" | "beta-apis" | "waterdog"), true) => "config",
        (Some("variables"), _) => "config",
        (Some("game"), _) => "config",
        (Some("waterdog"), false) if parts.get(3) == Some(&"config") => "config",
        (Some("players"), true) => "players",
        (Some("addons"), true) => "addons",
        (Some("reinstall" | "install-upload" | "cancel"), _) => "update",
        _ => return None,
    })
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let (user, by_key) = if let Some(key) = bearer(&parts.headers) {
            (user_for_key(state, &key).ok_or_else(|| AppError::new(axum::http::StatusCode::UNAUTHORIZED, "That API key isn't valid"))?, true)
        } else {
            let token = token_from(&parts.headers).ok_or_else(AppError::unauthorized)?;
            let uid = state.sessions.user_for(&token).ok_or_else(AppError::unauthorized)?;
            (state.store.read(|d| d.users.iter().find(|u| u.id == uid).cloned()).ok_or_else(AppError::unauthorized)?, false)
        };
        if user.waiting {
            return Err(AppError::unauthorized());
        }
        let now = chrono::Utc::now().timestamp();
        if user.banned(now) {
            return Err(if by_key { AppError::new(axum::http::StatusCode::FORBIDDEN, crate::hosting::ban_text(user.ban.as_ref().unwrap())) } else { AppError::unauthorized() });
        }
        if !by_key {
            crate::guard::here(&user.id);
        }
        if !before_2fa(parts.uri.path()) && state.store.read(|d| must_2fa(d, &user)) {
            return Err(AppError::new(axum::http::StatusCode::FORBIDDEN, "This panel needs two-factor sign-in. Sign in and turn it on first."));
        }
        // Normal users need the right permission for each part of a server.
        if user.role != Role::Admin {
            if let Some(perm) = permission_for(parts.method.as_str(), parts.uri.path()) {
                if !user.permissions.iter().any(|p| p == perm) {
                    let name = crate::store::PERMISSIONS.iter().find(|(k, _)| *k == perm).map(|(_, n)| n.to_lowercase()).unwrap_or_default();
                    return Err(AppError::new(axum::http::StatusCode::FORBIDDEN, format!("You aren't allowed to {name} on this panel. Ask an admin.")));
                }
            }
        }
        Ok(AuthUser(user, by_key))
    }
}

#[derive(Serialize)]
pub struct PublicUser {
    id: String,
    username: String,
    /// Only admins and the user themselves ever get this.
    email: String,
    waiting: bool,
    role: Role,
    servers: Vec<String>,
    created: i64,
    permissions: Vec<String>,
    two_factor: bool,
    api_keys: usize,
    /// True when this user still has to read and accept the disclaimer.
    disclaimer_needed: bool,
    /// True when they have to turn on two-factor sign-in before anything else.
    must_2fa: bool,
    /// Their plan, and the one they asked for.
    plan: String,
    plan_request: Option<crate::store::PlanRequest>,
    /// Only for admins.
    #[serde(skip_serializing_if = "Option::is_none")]
    admin: Option<serde_json::Value>,
    /// This user's own limits. Empty ones follow the panel's settings.
    limits: Limits,
    /// What applies, and what their servers take of it. Only for users with limits.
    #[serde(skip_serializing_if = "Option::is_none")]
    max: Option<crate::limits::Amount>,
    #[serde(skip_serializing_if = "Option::is_none")]
    used: Option<crate::limits::Amount>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Default, Debug)]
pub struct Limits {
    pub max_servers: Option<u32>,
    pub max_memory_mb: Option<u32>,
    pub max_cpu: Option<u32>,
    #[serde(default)]
    pub max_disk_mb: Option<u32>,
    pub renew_days: Option<u32>,
}

impl Limits {
    pub fn check(&self) -> ApiResult<()> {
        let over = |v: Option<u32>, max: u32| v.map(|n| n > max).unwrap_or(false);
        if over(self.max_servers, 10_000) || over(self.max_memory_mb, crate::api::MAX_MEMORY) || over(self.max_cpu, 100_000) || over(self.max_disk_mb, crate::disks::MOST_MB) || over(self.renew_days, 3650) {
            return Err(AppError::bad("That limit is too big"));
        }
        Ok(())
    }
    fn put(self, u: &mut User) -> ApiResult<()> {
        self.check()?;
        u.max_servers = self.max_servers;
        u.max_memory_mb = self.max_memory_mb;
        u.max_cpu = self.max_cpu;
        u.max_disk_mb = self.max_disk_mb;
        u.renew_days = self.renew_days;
        Ok(())
    }
}

/// A user as they see themselves.
pub fn myself(st: &AppState, u: &User) -> PublicUser {
    PublicUser { must_2fa: st.store.read(|d| must_2fa(d, u)), ..PublicUser::from(u) }
}

/// A user as the browser sees them, with what they use of their limits.
fn with_limits(d: &crate::store::Data, u: &User) -> PublicUser {
    let mut p = PublicUser::from(u);
    let (seen, online) = crate::guard::last_seen(u);
    let now = chrono::Utc::now().timestamp();
    p.admin = Some(serde_json::json!({ "note": u.note, "ban": u.ban.as_ref().filter(|_| u.banned(now)), "last_seen": seen, "online": online, "servers": d.servers.iter().filter(|s| s.owner == u.id).count() }));
    if u.role != Role::Admin {
        p.max = Some(crate::limits::allowed(d, u));
        p.used = Some(crate::limits::used(d, &u.id, None));
    }
    p
}

/// Raise this when the disclaimer's text changes, so everyone sees it again.
pub const DISCLAIMER_VERSION: u32 = 2;

impl From<&User> for PublicUser {
    fn from(u: &User) -> Self {
        PublicUser {
            id: u.id.clone(),
            username: u.username.clone(),
            email: u.email.clone(),
            waiting: u.waiting,
            role: u.role,
            servers: u.servers.clone(),
            created: u.created,
            permissions: if u.role == Role::Admin { crate::store::all_permissions() } else { u.permissions.clone() },
            two_factor: u.totp_secret.is_some(),
            api_keys: u.api_keys.len(),
            disclaimer_needed: u.disclaimer < DISCLAIMER_VERSION,
            must_2fa: false,
            plan: u.plan.clone(),
            plan_request: u.plan_request.clone(),
            admin: None,
            limits: Limits { max_servers: u.max_servers, max_memory_mb: u.max_memory_mb, max_cpu: u.max_cpu, max_disk_mb: u.max_disk_mb, renew_days: u.renew_days },
            max: None,
            used: None,
        }
    }
}

#[derive(Deserialize)]
pub struct Credentials {
    username: String,
    password: String,
    /// The 6-digit code from the authenticator app, or a recovery code.
    #[serde(default)]
    code: Option<String>,
}

/// Failed sign-ins per username, to slow down guessing.
static FAILS: std::sync::LazyLock<Mutex<HashMap<String, Vec<Instant>>>> = std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));
const MAX_FAILS: usize = 10;
const FAIL_WINDOW: Duration = Duration::from_secs(600);

fn too_many_fails(name: &str) -> bool {
    let mut m = FAILS.lock().unwrap();
    if m.len() > 5000 {
        m.retain(|_, v| v.iter().any(|t| t.elapsed() < FAIL_WINDOW));
    }
    let v = m.entry(name.to_lowercase()).or_default();
    v.retain(|t| t.elapsed() < FAIL_WINDOW);
    v.len() >= MAX_FAILS
}

fn note_fail(name: &str) {
    FAILS.lock().unwrap().entry(name.to_lowercase()).or_default().push(Instant::now());
}

fn clear_fails(name: &str) {
    FAILS.lock().unwrap().remove(&name.to_lowercase());
}

pub fn totp_for(secret: &str, user: &str) -> ApiResult<totp_rs::TOTP> {
    let bytes = totp_rs::Secret::Encoded(secret.to_string()).to_bytes().map_err(|_| AppError::bad("Bad two-factor secret"))?;
    totp_rs::TOTP::new(totp_rs::Algorithm::SHA1, 6, 1, 30, bytes, Some("Rusty Panel Pro".into()), user.to_string()).map_err(|e| AppError::bad(e.to_string()))
}

fn code_ok(secret: &str, user: &str, code: &str) -> bool {
    let code: String = code.chars().filter(|c| c.is_ascii_digit()).collect();
    code.len() == 6 && totp_for(secret, user).map(|t| t.check_current(&code).unwrap_or(false)).unwrap_or(false)
}

pub fn sha256_hex(s: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn valid_username(name: &str) -> ApiResult<String> {
    let name = name.trim();
    if name.is_empty() || name.len() > 32 || !name.chars().all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c)) {
        return Err(AppError::bad("Usernames are 1 to 32 letters, numbers, _ - or ."));
    }
    Ok(name.to_string())
}

pub fn valid_password(pw: &str) -> ApiResult<()> {
    if pw.chars().count() < 8 {
        return Err(AppError::bad("Passwords need at least 8 characters"));
    }
    Ok(())
}

fn session_cookie(token: &str, max_age: u64) -> HeaderValue {
    let secure = if crate::tls::enabled() { "; Secure" } else { "" };
    HeaderValue::from_str(&format!("{COOKIE_NAME}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}{secure}")).unwrap()
}

pub async fn setup_status(State(st): State<AppState>) -> Json<serde_json::Value> {
    let needs = st.store.read(|d| d.users.is_empty());
    Json(serde_json::json!({ "needs_setup": needs }))
}

/// First run only: create the first admin and sign them in.
pub async fn setup(State(st): State<AppState>, Json(c): Json<Credentials>) -> ApiResult<impl IntoResponse> {
    let username = valid_username(&c.username)?;
    valid_password(&c.password)?;
    let hash = hash_password(&c.password)?;
    let user = User {
        disclaimer: 0,
        id: uuid::Uuid::new_v4().to_string(),
        username,
        password_hash: hash,
        role: Role::Admin,
        servers: vec![],
        created: chrono::Utc::now().timestamp(),
        permissions: crate::store::all_permissions(),
        ..Default::default()
    };
    let created = st.store.write(|d| {
        if d.users.is_empty() {
            d.users.push(user.clone());
            true
        } else {
            false
        }
    })?;
    if !created {
        return Err(AppError::conflict("The panel is already set up"));
    }
    crate::events::audit(&st, &user.username, "Set up the panel", "", "");
    let token = st.sessions.create(&user.id);
    Ok(([(SET_COOKIE, session_cookie(&token, SESSION_LIFETIME.as_secs()))], Json(PublicUser::from(&user))))
}

pub async fn login(State(st): State<AppState>, ext: axum::http::Extensions, headers: HeaderMap, Json(c): Json<Credentials>) -> ApiResult<axum::response::Response> {
    let typed = c.username.trim();
    // Usernames have no @ in them, so this can only be somebody's email.
    let user = st.store.read(|d| if typed.contains('@') { crate::register::by_email(d, typed).cloned() } else { d.users.iter().find(|u| u.username.eq_ignore_ascii_case(typed)).cloned() });
    // Wrong tries count for the account, by whichever name. An email stays out of the activity log.
    let name = match &user {
        Some(u) => u.username.clone(),
        None if typed.contains('@') => "an unknown email".to_string(),
        None => typed.chars().take(60).collect(),
    };
    // Counted for this account from this address, so a stranger's tries elsewhere never keep the
    // real user out.
    let from = crate::register::asker(&ext, &headers);
    crate::guard::may_enter(&st, &from)?;
    let key = format!("{from} {}", if user.is_none() { typed.chars().take(300).collect() } else { name.clone() });
    if too_many_fails(&key) {
        crate::guard::wrong_password(&st, &from);
        return Err(AppError::new(axum::http::StatusCode::TOO_MANY_REQUESTS, "Too many wrong tries. Wait 10 minutes and try again."));
    }
    // An unknown name takes as long as a known one, so the time doesn't tell which exist.
    let hash = user.as_ref().map(|u| u.password_hash.as_str()).unwrap_or(&NOBODY);
    let ok = verify_password(&c.password, hash) && user.is_some();
    let u = match user {
        Some(u) if ok => u,
        _ => {
            note_fail(&key);
            crate::guard::wrong_password(&st, &from);
            crate::events::audit(&st, &name, "Failed sign-in", "", "wrong username or password");
            tokio::time::sleep(Duration::from_millis(700)).await;
            return Err(AppError::new(axum::http::StatusCode::UNAUTHORIZED, "Wrong username or password"));
        }
    };
    if u.waiting {
        return Err(AppError::new(axum::http::StatusCode::FORBIDDEN, "Your account is waiting for an admin of this panel to let you in. Try again later."));
    }
    if u.banned(chrono::Utc::now().timestamp()) {
        return Err(AppError::new(axum::http::StatusCode::FORBIDDEN, crate::hosting::ban_text(u.ban.as_ref().unwrap())));
    }
    if let Some(secret) = &u.totp_secret {
        let code = c.code.as_deref().map(str::trim).unwrap_or("");
        if code.is_empty() {
            // Right password: ask for the code from the authenticator app.
            return Ok(Json(serde_json::json!({ "need_code": true })).into_response());
        }
        let by_app = code_ok(secret, &u.username, code);
        let recovery = if by_app { None } else { verify_recovery(&st, &u.id, code) };
        if !by_app && recovery.is_none() {
            note_fail(&key);
            crate::guard::wrong_password(&st, &from);
            crate::events::audit(&st, &u.username, "Failed sign-in", "", "wrong two-factor code");
            tokio::time::sleep(Duration::from_millis(700)).await;
            return Err(AppError::new(axum::http::StatusCode::UNAUTHORIZED, "That code isn't right. Check the time on your phone, or use a recovery code."));
        }
        if let Some(left) = recovery {
            crate::events::audit(&st, &u.username, "Signed in with a recovery code", "", &format!("{left} recovery codes left"));
        }
    }
    clear_fails(&key);
    crate::guard::signed_in(&from, &u.id, u.role == Role::Admin);
    crate::events::audit(&st, &u.username, "Signed in", "", "");
    Ok(signed_in(&st, &u))
}

/// Sign this user in, and tell the browser who they are.
pub fn signed_in(st: &AppState, u: &User) -> axum::response::Response {
    let token = st.sessions.create(&u.id);
    ([(SET_COOKIE, session_cookie(&token, SESSION_LIFETIME.as_secs()))], Json(myself(st, u))).into_response()
}

/// A password hash that belongs to nobody.
static NOBODY: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| hash_password("nobody has this password").unwrap_or_default());

/// Use up a recovery code. Returns how many are left, or None if the code isn't one.
fn verify_recovery(st: &AppState, uid: &str, code: &str) -> Option<usize> {
    let code: String = code.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase();
    if code.len() != 10 {
        return None;
    }
    let h = sha256_hex(&code);
    st.store
        .write(|d| {
            let u = d.users.iter_mut().find(|u| u.id == uid)?;
            let i = u.recovery_codes.iter().position(|c| *c == h)?;
            u.recovery_codes.remove(i);
            Some(u.recovery_codes.len())
        })
        .ok()
        .flatten()
}

pub async fn logout(State(st): State<AppState>, headers: HeaderMap) -> impl IntoResponse {
    if let Some(t) = token_from(&headers) {
        st.sessions.remove(&t);
    }
    ([(SET_COOKIE, session_cookie("", 0))], Json(serde_json::json!({ "ok": true })))
}

pub async fn me(State(st): State<AppState>, user: AuthUser) -> Json<PublicUser> {
    Json(myself(&st, &user.0))
}

/// The user accepted the first-time disclaimer.
pub async fn accept_disclaimer(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<PublicUser>> {
    let id = user.0.id.clone();
    st.store.write(|d| {
        if let Some(u) = d.users.iter_mut().find(|u| u.id == id) {
            u.disclaimer = DISCLAIMER_VERSION;
        }
    })?;
    crate::events::audit(&st, &user.0.username, "Accepted the disclaimer", "", "");
    let u = st.store.read(|d| d.users.iter().find(|u| u.id == id).cloned()).ok_or_else(AppError::unauthorized)?;
    Ok(Json(myself(&st, &u)))
}

#[derive(Deserialize)]
pub struct PasswordChange {
    current: String,
    new: String,
}

pub async fn change_password(State(st): State<AppState>, user: AuthUser, Json(p): Json<PasswordChange>) -> ApiResult<Json<serde_json::Value>> {
    user.require_session()?;
    if !verify_password(&p.current, &user.0.password_hash) {
        return Err(AppError::bad("Your current password is wrong"));
    }
    valid_password(&p.new)?;
    let hash = hash_password(&p.new)?;
    st.store.write(|d| {
        if let Some(u) = d.users.iter_mut().find(|u| u.id == user.0.id) {
            u.password_hash = hash;
        }
    })?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn list_users(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<Vec<PublicUser>>> {
    user.require_admin()?;
    Ok(Json(st.store.read(|d| d.users.iter().map(|u| with_limits(d, u)).collect())))
}

#[derive(Deserialize)]
pub struct NewUser {
    username: String,
    #[serde(default)]
    email: String,
    password: String,
    role: Role,
    #[serde(default)]
    servers: Vec<String>,
    #[serde(default)]
    permissions: Option<Vec<String>>,
    #[serde(default)]
    limits: Limits,
    #[serde(default)]
    plan: String,
    #[serde(default)]
    note: String,
}

fn clean_permissions(p: Vec<String>) -> Vec<String> {
    crate::store::PERMISSIONS.iter().map(|(k, _)| k.to_string()).filter(|k| p.contains(k)).collect()
}

pub async fn create_user(State(st): State<AppState>, user: AuthUser, Json(n): Json<NewUser>) -> ApiResult<Json<PublicUser>> {
    user.require_admin()?;
    let username = valid_username(&n.username)?;
    valid_password(&n.password)?;
    let email = if n.email.trim().is_empty() { String::new() } else { crate::register::valid_email(&n.email, &crate::register::Emails::Any)? };
    let mut new = User {
        plan: n.plan,
        note: crate::hosting::clean_note(&n.note)?,
        email,
        disclaimer: 0,
        id: uuid::Uuid::new_v4().to_string(),
        username: username.clone(),
        password_hash: hash_password(&n.password)?,
        role: n.role,
        servers: n.servers,
        created: chrono::Utc::now().timestamp(),
        permissions: clean_permissions(n.permissions.unwrap_or_else(crate::store::all_permissions)),
        ..Default::default()
    };
    n.limits.put(&mut new)?;
    st.store.write(|d| -> ApiResult<()> {
        if d.users.iter().any(|u| u.username.eq_ignore_ascii_case(&username)) {
            return Err(AppError::conflict("That username is taken"));
        }
        if crate::register::email_taken(d, &new.email, "") {
            return Err(AppError::conflict("Another account uses that email"));
        }
        if !new.plan.is_empty() && d.plan(&new.plan).is_none() {
            return Err(AppError::bad("Pick a plan from the list"));
        }
        d.users.push(new.clone());
        Ok(())
    })??;
    Ok(Json(st.store.read(|d| with_limits(d, &new))))
}

#[derive(Deserialize)]
pub struct UserUpdate {
    role: Option<Role>,
    /// An empty one removes it.
    email: Option<String>,
    servers: Option<Vec<String>>,
    password: Option<String>,
    permissions: Option<Vec<String>>,
    /// Turn off two-factor sign-in for a user who lost their phone.
    #[serde(default)]
    reset_2fa: bool,
    limits: Option<Limits>,
    /// An empty one takes the plan away.
    plan: Option<String>,
    note: Option<String>,
}

pub async fn update_user(
    State(st): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(u): Json<UserUpdate>,
) -> ApiResult<Json<PublicUser>> {
    user.require_admin()?;
    let hash = match &u.password {
        Some(p) if !p.is_empty() => {
            valid_password(p)?;
            Some(hash_password(p)?)
        }
        _ => None,
    };
    let email = match u.email.as_deref().map(str::trim) {
        Some("") => Some(String::new()),
        Some(e) => Some(crate::register::valid_email(e, &crate::register::Emails::Any)?),
        None => None,
    };
    let note = u.note.as_deref().map(crate::hosting::clean_note).transpose()?;
    let result = st.store.write(|d| -> ApiResult<User> {
        if u.plan.as_deref().is_some_and(|p| !p.is_empty() && d.plan(p).is_none()) {
            return Err(AppError::bad("Pick a plan from the list"));
        }
        if email.as_deref().is_some_and(|e| crate::register::email_taken(d, e, &id)) {
            return Err(AppError::conflict("Another account uses that email"));
        }
        let admins = d.users.iter().filter(|x| x.role == Role::Admin && !x.waiting && !x.banned(chrono::Utc::now().timestamp())).count();
        let target = d.users.iter_mut().find(|x| x.id == id).ok_or_else(|| AppError::not_found("No such user"))?;
        if let Some(r) = u.role {
            if target.role == Role::Admin && r != Role::Admin && admins <= 1 {
                return Err(AppError::bad("The panel needs at least one admin"));
            }
            target.role = r;
        }
        if let Some(e) = email {
            target.email = e;
        }
        if let Some(s) = u.servers {
            target.servers = s;
        }
        if let Some(h) = hash {
            target.password_hash = h;
        }
        if let Some(p) = u.permissions {
            target.permissions = clean_permissions(p);
        }
        if u.reset_2fa {
            target.totp_secret = None;
            target.totp_pending = None;
            target.recovery_codes.clear();
        }
        if let Some(l) = u.limits {
            l.put(target)?;
        }
        let mut other_plan = false;
        if let Some(p) = u.plan.filter(|p| *p != target.plan) {
            other_plan = !p.is_empty();
            target.plan = p;
            target.plan_request = None;
        }
        if let Some(n) = note {
            target.note = n;
        }
        let target = target.clone();
        // A new number of days counts from the next renewal.
        let (all, now) = (d.clone(), chrono::Utc::now().timestamp());
        for s in d.servers.iter_mut().filter(|s| s.owner == target.id) {
            crate::limits::set_expiry(&all, s, None, now);
        }
        if other_plan {
            crate::limits::start_plan(d, &target.id, now);
        }
        crate::limits::give_disks(d);
        Ok(target)
    })??;
    if u.password.as_deref().map(|p| !p.is_empty()).unwrap_or(false) && result.id != user.0.id {
        st.sessions.remove_user(&result.id);
    }
    Ok(Json(st.store.read(|d| with_limits(d, &result))))
}

#[derive(Deserialize)]
pub struct DeleteUser {
    /// Delete the user's servers too. Otherwise they become the admins'.
    #[serde(default)]
    delete_servers: bool,
}

pub async fn delete_user(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Query(q): Query<DeleteUser>) -> ApiResult<Json<serde_json::Value>> {
    user.require_admin()?;
    if id == user.0.id {
        return Err(AppError::bad("You can't delete your own account"));
    }
    // Signed out and without their API keys first, so nothing new starts meanwhile.
    let theirs = st.store.write(|d| {
        crate::hosting::keep_ban(d, &id);
        d.users.retain(|u| u.id != id);
        let theirs: Vec<_> = d.servers.iter().filter(|s| s.owner == id).cloned().collect();
        for s in d.servers.iter_mut().filter(|s| s.owner == id) {
            s.owner.clear();
            s.expires_at = None;
        }
        theirs
    })?;
    st.sessions.remove_user(&id);
    if q.delete_servers {
        for s in &theirs {
            crate::api::settle(&st, s).await?;
            crate::api::erase(&st, s, true).await?;
        }
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn password_round_trip() {
        let h = hash_password("correct horse").unwrap();
        assert!(verify_password("correct horse", &h));
        assert!(!verify_password("wrong", &h));
    }
    #[test]
    fn cookie_parsing() {
        let mut h = HeaderMap::new();
        h.insert(COOKIE, HeaderValue::from_static("a=1; rpp_session=abc123; b=2"));
        assert_eq!(token_from(&h).as_deref(), Some("abc123"));
    }
}

// ---- Two-factor sign-in ----

/// Start turning on two-factor sign-in: a new secret, shown as a QR code for the phone.
pub async fn twofa_start(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<serde_json::Value>> {
    user.require_session()?;
    if user.0.totp_secret.is_some() {
        return Err(AppError::conflict("Two-factor sign-in is already on"));
    }
    let secret = totp_rs::Secret::generate_secret().to_encoded().to_string();
    let totp = totp_for(&secret, &user.0.username)?;
    let url = totp.get_url();
    let qr = qrcode::QrCode::new(url.as_bytes()).map_err(|e| AppError::bad(e.to_string()))?;
    let svg = qr.render::<qrcode::render::svg::Color>().min_dimensions(200, 200).quiet_zone(true).build();
    st.store.write(|d| {
        if let Some(u) = d.users.iter_mut().find(|u| u.id == user.0.id) {
            u.totp_pending = Some(secret.clone());
        }
    })?;
    Ok(Json(serde_json::json!({ "secret": secret, "url": url, "qr": svg })))
}

#[derive(Deserialize)]
pub struct CodeBody {
    code: String,
}

/// Finish turning it on with the first code from the app. Gives back one-time recovery codes.
pub async fn twofa_confirm(State(st): State<AppState>, user: AuthUser, Json(b): Json<CodeBody>) -> ApiResult<Json<serde_json::Value>> {
    user.require_session()?;
    let pending = st.store.read(|d| d.users.iter().find(|u| u.id == user.0.id).and_then(|u| u.totp_pending.clone())).ok_or_else(|| AppError::bad("Start setting up two-factor sign-in first"))?;
    if !code_ok(&pending, &user.0.username, &b.code) {
        return Err(AppError::bad("That code isn't right. Type the 6 numbers your app shows now."));
    }
    let codes: Vec<String> = (0..8)
        .map(|_| {
            let mut b = [0u8; 5];
            rand::thread_rng().fill_bytes(&mut b);
            b.iter().map(|x| format!("{x:02x}")).collect::<String>()
        })
        .collect();
    let hashes: Vec<String> = codes.iter().map(|c| sha256_hex(c)).collect();
    st.store.write(|d| {
        if let Some(u) = d.users.iter_mut().find(|u| u.id == user.0.id) {
            u.totp_secret = u.totp_pending.take();
            u.recovery_codes = hashes;
        }
    })?;
    let shown: Vec<String> = codes.iter().map(|c| format!("{}-{}", &c[..5], &c[5..])).collect();
    Ok(Json(serde_json::json!({ "ok": true, "recovery_codes": shown })))
}

#[derive(Deserialize)]
pub struct PasswordBody {
    password: String,
}

pub async fn twofa_off(State(st): State<AppState>, user: AuthUser, Json(b): Json<PasswordBody>) -> ApiResult<Json<serde_json::Value>> {
    user.require_session()?;
    if st.store.read(|d| d.settings.require_2fa) {
        return Err(AppError::bad("This panel needs two-factor sign-in for everyone, so it can't be turned off"));
    }
    if !verify_password(&b.password, &user.0.password_hash) {
        return Err(AppError::bad("Your password is wrong"));
    }
    st.store.write(|d| {
        if let Some(u) = d.users.iter_mut().find(|u| u.id == user.0.id) {
            u.totp_secret = None;
            u.totp_pending = None;
            u.recovery_codes.clear();
        }
    })?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

// ---- API keys ----

pub async fn list_keys(user: AuthUser) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "keys": user.0.api_keys.iter().map(|k| serde_json::json!({ "id": k.id, "name": k.name, "prefix": k.prefix, "created": k.created, "last_used": k.last_used })).collect::<Vec<_>>() }))
}

#[derive(Deserialize)]
pub struct KeyBody {
    name: String,
}

/// Make an API key. The key is shown once; only its hash is kept.
pub async fn create_key(State(st): State<AppState>, user: AuthUser, Json(b): Json<KeyBody>) -> ApiResult<Json<serde_json::Value>> {
    user.require_session()?;
    let mut bytes = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut bytes);
    let key = format!("rpp_{}", bytes.iter().map(|b| format!("{b:02x}")).collect::<String>());
    let k = crate::store::ApiKey {
        id: uuid::Uuid::new_v4().to_string(),
        name: if b.name.trim().is_empty() { "API key".into() } else { b.name.trim().chars().take(60).collect() },
        prefix: key[..11].to_string(),
        hash: sha256_hex(&key),
        created: chrono::Utc::now().timestamp(),
        last_used: 0,
    };
    st.store.write(|d| -> ApiResult<()> {
        let u = d.users.iter_mut().find(|u| u.id == user.0.id).ok_or_else(AppError::unauthorized)?;
        if u.api_keys.len() >= 20 {
            return Err(AppError::bad("You have 20 keys already. Delete one first."));
        }
        u.api_keys.push(k.clone());
        Ok(())
    })??;
    Ok(Json(serde_json::json!({ "id": k.id, "name": k.name, "key": key })))
}

pub async fn delete_key(State(st): State<AppState>, user: AuthUser, Path(kid): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    user.require_session()?;
    st.store.write(|d| {
        if let Some(u) = d.users.iter_mut().find(|u| u.id == user.0.id) {
            u.api_keys.retain(|k| k.id != kid);
        }
    })?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// The permissions a user can be given, with names for people.
pub async fn permissions(_user: AuthUser) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "permissions": crate::store::PERMISSIONS.iter().map(|(k, n)| serde_json::json!({ "id": k, "name": n })).collect::<Vec<_>>() }))
}

#[cfg(test)]
mod perm_tests {
    use super::*;

    #[test]
    fn permissions_by_path() {
        assert_eq!(permission_for("POST", "/api/servers/a/power"), Some("power"));
        assert_eq!(permission_for("GET", "/api/servers/a/files"), Some("files"));
        assert_eq!(permission_for("GET", "/api/servers/a/players"), None);
        assert_eq!(permission_for("POST", "/api/servers/a/players/kick"), Some("players"));
        assert_eq!(permission_for("PUT", "/api/servers/a"), Some("config"));
        assert_eq!(permission_for("GET", "/api/servers/a"), None);
        assert_eq!(permission_for("POST", "/api/servers/a/reinstall"), Some("update"));
        assert_eq!(permission_for("GET", "/api/settings"), None);
    }

    #[test]
    fn totp_codes() {
        let secret = totp_rs::Secret::generate_secret().to_encoded().to_string();
        let t = totp_for(&secret, "ayub").unwrap();
        let code = t.generate_current().unwrap();
        assert!(code_ok(&secret, "ayub", &code));
        assert!(!code_ok(&secret, "ayub", "000000") || code == "000000");
    }
}
