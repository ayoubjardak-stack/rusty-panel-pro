//! For companies that give or sell servers to customers: plans, and bans.
//!
//! A customer is a normal user with a plan. The plan gives their limits, how often their servers
//! are renewed and who does that. The panel takes no money: the company gets paid its own way, and
//! an admin sets the plan.

use crate::auth::AuthUser;
use crate::error::{ApiResult, AppError};
use crate::limits;
use crate::store::{Ban, BannedEmail, Data, Plan, PlanRequest, Role, User};
use crate::AppState;
use axum::extract::{Path, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

const DAY: i64 = 86400;
const MOST_PLANS: usize = 50;

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Minutes without players: never, or long enough for somebody to come back.
pub fn idle_ok(n: u32) -> bool {
    n == 0 || (5..=10_080).contains(&n)
}

pub fn clean_note(t: &str) -> ApiResult<String> {
    let t = t.trim();
    if t.chars().count() > 1000 { Err(AppError::bad("A note can be 1000 characters at most")) } else { Ok(t.to_string()) }
}

// ---------- plans ----------

fn checked(mut p: Plan, d: &Data, id: &str) -> ApiResult<Plan> {
    for t in [&mut p.name, &mut p.about, &mut p.price] {
        *t = t.trim().to_string();
    }
    if p.name.is_empty() || p.name.chars().count() > 40 || p.price.chars().count() > 40 || p.about.chars().count() > 300 {
        return Err(AppError::bad("A plan needs a name of up to 40 characters. Its price can have 40, and its description 300."));
    }
    if d.plans.iter().any(|o| o.id != id && o.name.to_lowercase() == p.name.to_lowercase()) {
        return Err(AppError::conflict("There's a plan with that name already"));
    }
    if p.servers > 10_000 || p.memory_mb > crate::api::MAX_MEMORY || p.cpu > 100_000 || p.disk_mb > crate::disks::MOST_MB || p.renew_days.is_some_and(|n| n > 3650) {
        return Err(AppError::bad("That limit is too big"));
    }
    if p.disk_mb != 0 && p.disk_mb < crate::disks::LEAST_MB {
        return Err(AppError::bad(format!("A disk limit is {} MB or more, or 0 for none", crate::disks::LEAST_MB)));
    }
    if p.idle_minutes.is_some_and(|n| !idle_ok(n)) {
        return Err(AppError::bad("Pick 5 to 10080 minutes, or 0 for never"));
    }
    p.id = id.to_string();
    Ok(p)
}

/// Small ones first.
fn in_order<'a>(l: impl Iterator<Item = &'a Plan>) -> Vec<&'a Plan> {
    let mut v: Vec<&Plan> = l.collect();
    v.sort_by_key(|p| (p.memory_mb, p.servers, p.cpu));
    v
}

/// The plans a customer can ask for.
pub fn offer(d: &Data) -> Value {
    json!(in_order(d.plans.iter().filter(|p| p.visible)))
}

pub async fn list_plans(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    Ok(Json(st.store.read(|d| {
        let plans: Vec<Value> = in_order(d.plans.iter())
            .into_iter()
            .map(|p| {
                let on: Vec<&User> = d.users.iter().filter(|u| u.plan == p.id && u.role != Role::Admin).collect();
                let over = on.iter().filter(|u| over(d, u)).count();
                let mut v = json!(p);
                v["customers"] = json!(on.len());
                v["over"] = json!(over);
                v
            })
            .collect();
        json!({ "plans": plans, "default_plan": d.settings.default_plan })
    })))
}

/// Does this user have more than their limits allow, like after a plan got smaller?
fn over(d: &Data, u: &User) -> bool {
    too_much(&limits::used(d, &u.id, None), &limits::allowed(d, u))
}

fn too_much(used: &limits::Amount, max: &limits::Amount) -> bool {
    used.servers > max.servers || used.memory_mb > max.memory_mb || used.cpu > max.cpu || (max.disk_mb > 0 && used.disk_mb > max.disk_mb)
}

fn size(p: &Plan) -> limits::Amount {
    limits::Amount { servers: p.servers, memory_mb: p.memory_mb, cpu: p.cpu, disk_mb: p.disk_mb }
}

pub async fn add_plan(State(st): State<AppState>, user: AuthUser, Json(p): Json<Plan>) -> ApiResult<Json<Plan>> {
    user.require_admin()?;
    Ok(Json(st.store.write(|d| -> ApiResult<Plan> {
        if d.plans.len() >= MOST_PLANS {
            return Err(AppError::bad(format!("A panel can have {MOST_PLANS} plans at most")));
        }
        let p = checked(p, d, &uuid::Uuid::new_v4().to_string())?;
        d.plans.push(p.clone());
        Ok(p)
    })??))
}

pub async fn change_plan(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(p): Json<Plan>) -> ApiResult<Json<Plan>> {
    user.require_admin()?;
    Ok(Json(st.store.write(|d| -> ApiResult<Plan> {
        let at = d.plans.iter().position(|p| p.id == id).ok_or_else(|| AppError::not_found("No such plan"))?;
        let p = checked(p, d, &id)?;
        d.plans[at] = p.clone();
        new_times(d);
        Ok(p)
    })??))
}

/// Bring every server's end time and disk in step after plans changed. This never takes time away.
fn new_times(d: &mut Data) {
    let (all, t) = (d.clone(), now());
    for s in d.servers.iter_mut() {
        limits::set_expiry(&all, s, None, t);
    }
    limits::give_disks(d);
}

pub async fn remove_plan(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    st.store.write(|d| -> ApiResult<()> {
        if d.plan(&id).is_none() {
            return Err(AppError::not_found("No such plan"));
        }
        let on = d.users.iter().filter(|u| u.plan == id).count();
        if on > 0 {
            return Err(AppError::conflict(format!("{on} {} on this plan. Give them another one first.", if on == 1 { "customer is" } else { "customers are" })));
        }
        if d.settings.default_plan == id {
            return Err(AppError::conflict("New accounts start on this plan. Pick another one for them first."));
        }
        d.plans.retain(|p| p.id != id);
        for u in d.users.iter_mut().filter(|u| u.plan_request.as_ref().is_some_and(|r| r.plan == id)) {
            u.plan_request = None;
        }
        Ok(())
    })??;
    Ok(Json(json!({ "ok": true })))
}

// ---------- a customer's own plan ----------

pub async fn my_plan(State(st): State<AppState>, user: AuthUser) -> Json<Value> {
    Json(st.store.read(|d| {
        let u = &user.0;
        let used = limits::used(d, &u.id, None);
        let plans: Vec<Value> = in_order(d.plans.iter().filter(|p| p.visible))
            .into_iter()
            .map(|p| {
                let mut v = json!(p);
                v["fits"] = json!(!too_much(&used, &size(p)));
                v
            })
            .collect();
        let ends = d.servers.iter().filter(|s| s.owner == u.id).filter_map(|s| s.expires_at).min();
        json!({
            "plan": d.plan(&u.plan), "max": limits::allowed(d, u), "used": used, "request": u.plan_request, "plans": plans,
            "renew_days": limits::own_days(d, u).unwrap_or(d.settings.renew_days), "renew_by_size": d.settings.renew_auto && limits::own_days(d, u).is_none(),
            "self_renew": limits::self_renew(d, u), "next_renewal": ends, "expired_action": d.settings.expired_action, "delete_after_days": d.settings.delete_after_days,
            "idle_minutes": crate::idle::for_user(d, u), "support_contact": d.settings.support_contact,
        })
    }))
}

#[derive(Deserialize)]
pub struct Ask {
    plan: String,
}

pub async fn ask_plan(State(st): State<AppState>, user: AuthUser, Json(a): Json<Ask>) -> ApiResult<Json<Value>> {
    if user.is_admin() {
        return Err(AppError::bad("Admins have no limits, so they need no plan"));
    }
    st.store.write(|d| -> ApiResult<()> {
        if !d.plan(&a.plan).is_some_and(|p| p.visible) {
            return Err(AppError::bad("Pick a plan from the list"));
        }
        let u = d.users.iter_mut().find(|u| u.id == user.0.id).ok_or_else(AppError::unauthorized)?;
        if u.plan == a.plan {
            return Err(AppError::bad("You have that plan already"));
        }
        u.plan_request = Some(PlanRequest { plan: a.plan.clone(), at: now() });
        Ok(())
    })??;
    Ok(Json(json!({ "ok": true })))
}

pub async fn forget_ask(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<Value>> {
    st.store.write(|d| {
        if let Some(u) = d.users.iter_mut().find(|u| u.id == user.0.id) {
            u.plan_request = None;
        }
    })?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct Answer {
    yes: bool,
    /// The plan the admin saw, so a question that changed meanwhile isn't answered by mistake.
    plan: String,
}

/// An admin's yes or no to another plan. With a yes, the plan's own numbers count from then on.
pub async fn answer(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(a): Json<Answer>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let (who, plan) = st.store.write(|d| -> ApiResult<(String, String)> {
        let name = d.plan(&a.plan).map(|p| p.name.clone());
        let u = d.users.iter_mut().find(|u| u.id == id).ok_or_else(|| AppError::not_found("No such user"))?;
        if u.plan_request.as_ref().is_none_or(|r| r.plan != a.plan) {
            return Err(AppError::conflict("They changed their mind meanwhile. Open the page again."));
        }
        u.plan_request = None;
        let who = u.username.clone();
        if a.yes {
            let name = name.clone().ok_or_else(|| AppError::bad("That plan is gone"))?;
            (u.plan, u.max_servers, u.max_memory_mb, u.max_cpu, u.max_disk_mb, u.renew_days) = (a.plan.clone(), None, None, None, None, None);
            new_times(d);
            limits::start_plan(d, &id, now());
            return Ok((who, name));
        }
        Ok((who, name.unwrap_or_default()))
    })??;
    crate::events::audit(&st, &user.0.username, if a.yes { "Gave a customer another plan" } else { "Said no to another plan" }, "", &format!("{who}: {plan}"));
    Ok(Json(json!({ "ok": true })))
}

/// Renew everything a customer has, like after they paid.
pub async fn renew_all(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let (who, n) = st.store.write(|d| -> ApiResult<(String, usize)> {
        let who = d.user(&id).map(|u| u.username.clone()).ok_or_else(|| AppError::not_found("No such user"))?;
        let (all, t) = (d.clone(), now());
        let mut n = 0;
        for s in d.servers.iter_mut().filter(|s| s.owner == id) {
            if let Some(days) = limits::renew_days(&all, s) {
                s.expires_at = Some(s.expires_at.unwrap_or(t).max(t) + days as i64 * DAY);
                n += 1;
            }
        }
        Ok((who, n))
    })??;
    if n == 0 {
        return Err(AppError::bad("They have no servers that need to be renewed"));
    }
    crate::events::audit(&st, &user.0.username, "Renewed a customer's servers", "", &format!("{who}: {n}"));
    Ok(Json(json!({ "ok": true, "renewed": n })))
}

// ---------- bans ----------

/// What a banned user reads.
pub fn ban_text(b: &Ban) -> String {
    let until = match b.until.and_then(|t| chrono::DateTime::from_timestamp(t, 0)) {
        Some(t) => format!(" until {} UTC", t.format("%Y-%m-%d %H:%M")),
        None => String::new(),
    };
    let why = if b.reason.is_empty() { String::new() } else { format!(" Reason: {}", b.reason) };
    format!("Your account is banned from this panel{until}.{why}")
}

#[derive(Deserialize)]
pub struct NewBan {
    #[serde(default)]
    reason: String,
    /// None is for good.
    days: Option<u32>,
}

/// Close a user's way in, and stop their servers. Nothing is deleted.
pub async fn ban(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(b): Json<NewBan>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    if id == user.0.id {
        return Err(AppError::bad("You can't ban yourself"));
    }
    let reason = b.reason.trim().to_string();
    if reason.chars().count() > 300 || b.days.is_some_and(|n| !(1..=3650).contains(&n)) {
        return Err(AppError::bad("Pick 1 to 3650 days, and a reason of up to 300 characters"));
    }
    let t = now();
    let (who, servers) = st.store.write(|d| -> ApiResult<_> {
        end_ban_of(d, &id, t);
        let u = d.users.iter_mut().find(|u| u.id == id).ok_or_else(|| AppError::not_found("No such user"))?;
        if u.waiting {
            return Err(AppError::bad("This account isn't in yet. Say no to it instead."));
        }
        // A ban that's changed keeps its start, because the servers wait since then.
        let at = u.ban.as_ref().map(|b| b.at).unwrap_or(t);
        u.ban = Some(Ban { reason: reason.clone(), at, until: b.days.map(|n| t + n as i64 * DAY), by: user.0.username.clone() });
        u.plan_request = None;
        let who = u.username.clone();
        Ok((who, d.servers.iter().filter(|s| s.owner == id).cloned().collect::<Vec<_>>()))
    })??;
    st.sessions.remove_user(&id);
    crate::guard::left(&id);
    for cfg in servers {
        let rt = st.manager.get(&cfg);
        match rt.status() {
            crate::runtime::Status::Stopped => continue,
            crate::runtime::Status::Installing => rt.set_cancel(true),
            _ => {
                rt.push("[Panel] This server's owner was banned from the panel, so it's being stopped. Its files stay.");
                let st = st.clone();
                tokio::spawn(async move { st.manager.stop(&cfg, None).await });
            }
        }
    }
    let long = b.days.map(|n| format!("{n} {}", if n == 1 { "day" } else { "days" })).unwrap_or_else(|| "for good".into());
    crate::events::audit(&st, &user.0.username, "Banned a user", "", &format!("{who}, {long}. {reason}"));
    Ok(Json(json!({ "ok": true })))
}

pub async fn unban(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let who = st.store.write(|d| {
        let who = d.user(&id).filter(|u| u.ban.is_some()).map(|u| u.username.clone())?;
        lift_ban(d, &id, now());
        Some(who)
    })?;
    let who = who.ok_or_else(|| AppError::not_found("That user isn't banned"))?;
    crate::events::audit(&st, &user.0.username, "Ended a ban", "", &who);
    Ok(Json(json!({ "ok": true })))
}

/// End a ban. The renewal clock of their servers stood still, so they get that time back.
fn lift_ban(d: &mut Data, id: &str, t: i64) {
    let Some(b) = d.users.iter_mut().find(|u| u.id == id).and_then(|u| u.ban.take()) else { return };
    let waited = (b.until.unwrap_or(t).min(t) - b.at).max(0);
    for s in d.servers.iter_mut().filter(|s| s.owner == id) {
        s.expires_at = s.expires_at.map(|e| e + waited);
    }
}

/// The same, but only when the ban's own time is over.
fn end_ban_of(d: &mut Data, id: &str, t: i64) {
    if d.user(id).is_some_and(|u| u.ban.is_some() && !u.banned(t)) {
        lift_ban(d, id, t);
    }
}

/// Bans, blocked addresses and banned emails whose time is over.
pub fn end_bans(st: &AppState, t: i64) {
    let over = |d: &Data| d.users.iter().any(|u| u.ban.is_some() && !u.banned(t)) || d.blocks.iter().any(|b| b.until <= t) || d.banned_emails.iter().any(|b| b.until.is_some_and(|x| x <= t));
    if st.store.read(over) {
        let _ = st.store.write(|d| {
            let ids: Vec<String> = d.users.iter().filter(|u| u.ban.is_some() && !u.banned(t)).map(|u| u.id.clone()).collect();
            for id in ids {
                lift_ban(d, &id, t);
            }
            d.blocks.retain(|b| b.until > t);
            d.banned_emails.retain(|b| b.until.is_none_or(|x| x > t));
        });
    }
}

/// A banned account is being deleted: its email stays banned as long as the account would have been.
pub fn keep_ban(d: &mut Data, id: &str) {
    let kept = d.user(id).filter(|u| u.banned(now()) && !u.email.is_empty()).and_then(|u| u.ban.as_ref().map(|b| BannedEmail { email: u.email.clone(), reason: b.reason.clone(), at: b.at, until: b.until }));
    d.banned_emails.extend(kept);
}

pub async fn bans(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let t = now();
    Ok(Json(st.store.read(|d| json!({ "addresses": d.blocks.iter().filter(|b| b.until > t).collect::<Vec<_>>(), "emails": d.banned_emails.iter().filter(|b| b.until.is_none_or(|x| x > t)).collect::<Vec<_>>() }))))
}

#[derive(Deserialize)]
pub struct Lift {
    #[serde(default)]
    address: String,
    #[serde(default)]
    email: String,
}

pub async fn lift(State(st): State<AppState>, user: AuthUser, Json(l): Json<Lift>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    st.store.write(|d| {
        d.blocks.retain(|b| b.address != l.address);
        d.banned_emails.retain(|b| b.email != l.email);
    })?;
    if !l.address.is_empty() {
        crate::guard::forgive(&l.address);
    }
    crate::events::audit(&st, &user.0.username, if l.address.is_empty() { "Ended the ban of an email" } else { "Unblocked an address" }, "", &l.address);
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Edition, ServerConfig};

    fn plan(id: &str, mb: u32) -> Plan {
        Plan { id: id.into(), name: id.to_uppercase(), servers: 2, memory_mb: mb, cpu: 200, disk_mb: 10_240, self_renew: true, visible: true, ..Default::default() }
    }
    fn data() -> Data {
        let mut d = Data::default();
        d.plans = vec![plan("big", 8192), plan("small", 2048)];
        d.users.push(User { id: "a".into(), username: "boss".into(), role: Role::Admin, ..Default::default() });
        d.users.push(User { id: "u".into(), username: "sam".into(), ..Default::default() });
        d
    }
    fn server(d: &mut Data, mb: u32, expires: i64) {
        let mut s = ServerConfig::new("x".into(), Edition::Java, "paper".into(), "1.21".into(), 25565, mb);
        (s.owner, s.cpu, s.disk_mb, s.expires_at) = ("u".into(), 100, 1024, Some(expires));
        d.servers.push(s);
    }

    #[test]
    fn nothing_changes_without_a_plan() {
        let mut d = data();
        let before = limits::allowed(&d, &d.users[1]);
        assert_eq!((before.servers, before.memory_mb), (d.settings.max_servers, d.settings.max_memory_mb));
        // The plan's numbers come next, and the user's own win over both.
        d.users[1].plan = "small".into();
        assert_eq!(limits::allowed(&d, &d.users[1]).memory_mb, 2048);
        d.users[1].max_memory_mb = Some(3000);
        assert_eq!(limits::allowed(&d, &d.users[1]).memory_mb, 3000);
        assert_eq!(limits::allowed(&d, &d.users[1]).servers, 2);
        // A plan that's gone counts as none.
        d.users[1].plan = "gone".into();
        assert_eq!(limits::allowed(&d, &d.users[1]).servers, before.servers);
    }

    #[test]
    fn a_plans_renewal_never_takes_time() {
        let mut d = data();
        let t = now();
        server(&mut d, 1024, t + 9 * DAY);
        d.plans[1].renew_days = Some(30);
        d.users[1].plan = "small".into();
        assert_eq!(limits::renew_days(&d, &d.servers[0]), Some(30));
        new_times(&mut d);
        assert_eq!(d.servers[0].expires_at, Some(t + 9 * DAY));
        d.plans[1].renew_days = Some(1);
        new_times(&mut d);
        assert_eq!(d.servers[0].expires_at, Some(t + 9 * DAY));
        // Another plan starts with its full time.
        d.plans[1].renew_days = Some(30);
        limits::start_plan(&mut d, "u", t);
        assert_eq!(d.servers[0].expires_at, Some(t + 30 * DAY));
        d.plans[1].renew_days = Some(2);
        limits::start_plan(&mut d, "u", t);
        assert_eq!(d.servers[0].expires_at, Some(t + 30 * DAY));
        d.plans[1].renew_days = Some(0);
        new_times(&mut d);
        assert_eq!(d.servers[0].expires_at, None);
    }

    #[test]
    fn a_ban_stops_the_clock() {
        let mut d = data();
        let t = now();
        server(&mut d, 1024, t + DAY);
        d.users[1].ban = Some(Ban { reason: "spam".into(), at: t, until: Some(t + 5 * DAY), by: "boss".into() });
        assert!(d.users[1].banned(t) && !d.users[1].banned(t + 5 * DAY));
        // Found a day late: only the ban itself counts.
        end_ban_of(&mut d, "u", t + 4 * DAY);
        assert!(d.users[1].ban.is_some());
        end_ban_of(&mut d, "u", t + 6 * DAY);
        assert!(d.users[1].ban.is_none());
        assert_eq!(d.servers[0].expires_at, Some(t + 6 * DAY));
        assert!(ban_text(&Ban { reason: "spam".into(), at: 0, until: Some(1_800_000_000), by: String::new() }).contains("until 2027-01-15 08:00 UTC. Reason: spam"));
    }

    #[test]
    fn a_deleted_account_keeps_its_email_banned() {
        let mut d = data();
        d.users[1].email = "sam@gmail.com".into();
        keep_ban(&mut d, "u");
        assert!(d.banned_emails.is_empty());
        d.users[1].ban = Some(Ban { reason: String::new(), at: now(), until: None, by: String::new() });
        keep_ban(&mut d, "u");
        assert_eq!(d.banned_emails[0].email, "sam@gmail.com");
    }

    #[test]
    fn plans_are_checked() {
        let d = data();
        assert!(checked(plan("new", 100), &d, "x").is_ok());
        assert!(checked(Plan { name: " small ".into(), ..plan("x", 1) }, &d, "x").is_err());
        assert!(checked(Plan { name: " small ".into(), ..plan("x", 1) }, &d, "small").is_ok());
        for bad in [Plan { name: String::new(), ..plan("x", 1) }, Plan { disk_mb: 3, ..plan("x", 1) }, Plan { idle_minutes: Some(2), ..plan("x", 1) }, Plan { renew_days: Some(9999), ..plan("x", 1) }] {
            assert!(checked(bad, &d, "x").is_err());
        }
        assert_eq!(in_order(d.plans.iter()).iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["small", "big"]);
    }
}
