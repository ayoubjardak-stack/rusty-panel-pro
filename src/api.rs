//! Server list, creation, power actions, console, players, properties and settings.

use crate::auth::AuthUser;
use crate::error::{ApiResult, AppError};
use crate::runtime::{read_properties, set_properties, Status};
use crate::store::{CatalogEntry, Edition, ServerConfig, Settings};
use crate::{install, AppState};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::response::Response;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

fn server_json(st: &AppState, cfg: &ServerConfig) -> Value {
    let rt = st.manager.get(cfg);
    let status = rt.status();
    let (cpu, mem) = *rt.usage.lock().unwrap();
    let players: Vec<String> = rt.players.lock().unwrap().iter().cloned().collect();
    let started_at = *rt.started_at.lock().unwrap();
    let max_players = crate::runtime::max_players(st, cfg);
    let game = if cfg.edition == Edition::Game { crate::games::get(&cfg.flavor) } else { None };
    let label = match cfg.edition {
        Edition::Game => game.as_ref().map(|g| g.name.clone()).unwrap_or_else(|| cfg.flavor.clone()),
        _ => crate::flavors::get(&cfg.flavor).or_else(|| crate::flavors::get_bedrock(&cfg.flavor)).or_else(|| crate::bots::get(&cfg.flavor)).map(|f| f.label).unwrap_or(if cfg.edition == Edition::Bedrock { "Bedrock" } else { "Custom" }).to_string(),
    };
    let mut v = json!({
        "bot_main": cfg.bot_main,
        "cpu_limit": cfg.cpu, "disk_limit": cfg.disk_mb, "disk": crate::disks::usage(st, cfg), "more_ports": cfg.more_ports, "ports": cfg.ports,
        "game": game.as_ref().map(|g| crate::games::public(g)), "game_missing": cfg.edition == Edition::Game && game.is_none(),
        "discord": cfg.discord,
        "id": cfg.id, "name": cfg.name, "edition": cfg.edition, "flavor": cfg.flavor, "version": cfg.version,
        "port": cfg.port, "memory_mb": cfg.memory_mb, "java_args": cfg.java_args, "auto_start": cfg.auto_start,
        "created": cfg.created, "status": status, "cpu": cpu, "memory_used": mem, "players": players,
        "max_players": max_players, "started_at": started_at,
        "exec_command": cfg.exec_command, "default_command": crate::runtime::launch_line(&ServerConfig { exec_command: String::new(), ..cfg.clone() }, &st.server_dir(&cfg.id)),
        "stop_command": cfg.stop_command, "autostart_delay": cfg.autostart_delay, "shutdown_timeout": cfg.shutdown_timeout,
        "ignored_exit_codes": cfg.ignored_exit_codes, "log_days": cfg.log_days, "crash_detection": cfg.crash_detection,
        "idle_stopped": rt.idle_stopped.load(std::sync::atomic::Ordering::Relaxed) && status == Status::Stopped,
        "count_players": cfg.count_players, "show_on_status": cfg.show_on_status,
        "addons": crate::flavors::addons(&cfg.flavor),
        "public_ip": cfg.public_ip,
        "bedrock_port": cfg.bedrock_port,
        "proxy_servers": cfg.proxy_servers,
        "proxy_everyone_server": cfg.proxy_everyone_server,
        "proxy_server_players": cfg.proxy_server_players,
        "behind_proxy": behind_proxy(st, &cfg.id),
        "backup_exclude": cfg.backup_exclude, "backup_compress": cfg.backup_compress, "backup_before_update": cfg.backup_before_update,
        "java_version": cfg.java_version, "java_auto": crate::java::auto(cfg),
        "flavor_label": label,
    });
    let who = st.store.read(|d| crate::limits::describe(d, cfg));
    if let (Some(v), Some(who)) = (v.as_object_mut(), who.as_object()) {
        v.extend(who.clone());
    }
    v
}

pub async fn list_servers(State(st): State<AppState>, user: AuthUser) -> Json<Vec<Value>> {
    let servers = st.store.read(|d| d.servers.clone());
    Json(servers.iter().filter(|s| crate::auth::may_open(&user.0, s)).map(|s| server_json(&st, s)).collect())
}

pub async fn get_server(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    Ok(Json(server_json(&st, &cfg)))
}

#[derive(Deserialize)]
pub struct NewServer {
    name: String,
    edition: Edition,
    flavor: String,
    #[serde(default)]
    version: String,
    port: Option<u16>,
    memory_mb: Option<u32>,
    /// 100 is one core.
    cpu: Option<u32>,
    disk_mb: Option<u32>,
    /// Admins: the user it's for. Empty keeps it for the admins.
    #[serde(default)]
    owner: String,
    #[serde(default)]
    accept_eula: bool,
    bedrock_port: Option<u16>,
    /// Bots: start with a small working example.
    #[serde(default)]
    example: bool,
    /// Games: their settings.
    #[serde(default)]
    values: std::collections::BTreeMap<String, String>,
}

/// Write down that the owner accepted Minecraft's EULA for this server. Runs as the server's user.
pub fn accept_eula(dir: &std::path::Path) -> std::io::Result<()> {
    crate::jail::write(dir.join("eula.txt"), "# Accepted in Rusty Panel Pro (https://aka.ms/MinecraftEULA)\neula=true\n")
}

pub const MAX_MEMORY: u32 = 1_048_576;

/// Who a new server belongs to, and whether this user may make one at all.
pub fn owner_for(st: &AppState, user: &AuthUser, asked: &str) -> ApiResult<String> {
    if !user.is_admin() {
        if !st.store.read(|d| d.settings.user_create) {
            return Err(AppError::new(axum::http::StatusCode::FORBIDDEN, "Only admins can make servers on this panel"));
        }
        return Ok(user.0.id.clone());
    }
    if asked.is_empty() || st.store.read(|d| d.user(asked).is_some()) { Ok(asked.to_string()) } else { Err(AppError::bad("Pick a user from the list")) }
}

/// Save a new server and make its folder. The limits and ports are checked again here, with the
/// store locked, so nothing slips through when two servers are made at the same moment.
pub fn register(st: &AppState, cfg: &mut ServerConfig) -> ApiResult<()> {
    let now = chrono::Utc::now().timestamp();
    st.store.write(|d| -> ApiResult<()> {
        crate::limits::fits(d, cfg).map_err(AppError::bad)?;
        let mine = crate::ports::of(cfg);
        if d.servers.iter().any(|s| crate::ports::of(s).iter().any(|p| mine.contains(p))) {
            return Err(AppError::conflict("Another server just took that port. Try again."));
        }
        cfg.uid = d.new_uid();
        cfg.expires_at = None;
        crate::limits::set_expiry(d, cfg, None, now);
        d.servers.push(cfg.clone());
        Ok(())
    })??;
    if let Err(e) = crate::jail::make_dir(&st.server_dir(&cfg.id), cfg.uid) {
        let _ = st.store.write(|d| d.servers.retain(|s| s.id != cfg.id));
        return Err(AppError::from(format!("The server's folder couldn't be made: {e}")));
    }
    Ok(())
}

/// How much disk a new server gets when nobody said: what a user has left, up to a normal amount.
pub fn normal_disk(st: &AppState, cfg: &ServerConfig, asked: Option<u32>) -> ApiResult<u32> {
    let mb = asked.unwrap_or_else(|| {
        st.store.read(|d| match crate::limits::limited_owner(d, cfg).map(|u| (crate::limits::allowed(d, u).disk_mb, crate::limits::used(d, &u.id, Some(&cfg.id)).disk_mb)) {
            Some((max, used)) if max > 0 => max.saturating_sub(used).clamp(crate::disks::LEAST_MB, crate::games::normal_disk(&cfg.flavor)),
            _ => 0,
        })
    });
    check_disk(mb)?;
    Ok(mb)
}

fn check_disk(mb: u32) -> ApiResult<()> {
    if mb != 0 && !(crate::disks::LEAST_MB..=crate::disks::MOST_MB).contains(&mb) {
        return Err(AppError::bad(format!("A disk limit is {} MB or more", crate::disks::LEAST_MB)));
    }
    Ok(())
}

/// Do something with a new server's files. When it fails, the server is taken away again.
pub async fn fill<T: Send + 'static>(st: &AppState, cfg: &ServerConfig, f: impl FnOnce(&std::path::Path) -> ApiResult<T> + Send + 'static) -> ApiResult<T> {
    let rt = st.manager.get(cfg);
    if let Err(e) = crate::disks::ready(st, cfg, move |l| rt.push(l)).await {
        let _ = erase(st, cfg, true).await;
        return Err(AppError::from(format!("The server's disk couldn't be made: {e}")));
    }
    match st.jail(cfg).sync(f).await {
        Ok(Ok(v)) => Ok(v),
        other => {
            let _ = erase(st, cfg, true).await;
            other?
        }
    }
}

/// Is this type of server switched on for this panel?
pub fn type_allowed(st: &AppState, edition: Edition, flavor: &str) -> ApiResult<()> {
    let (hidden, bots) = st.store.read(|d| (d.settings.hidden_types.iter().any(|t| t == flavor), d.settings.bots_enabled));
    if hidden || (edition == Edition::Bot && !bots) {
        return Err(AppError::bad("This type isn't available on this panel"));
    }
    Ok(())
}

fn check_name(name: &str) -> ApiResult<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 60 || name.chars().any(|c| c.is_control()) {
        return Err(AppError::bad("Give the server a name of up to 60 characters"));
    }
    Ok(name.to_string())
}

/// Give a new Minecraft server its ports: the ones asked for, or free ones.
fn pick_ports(st: &AppState, cfg: &mut ServerConfig, port: Option<u16>, bedrock_port: Option<u16>, admin: bool) -> ApiResult<()> {
    let (usual, count) = crate::ports::usual(cfg.edition, &cfg.flavor);
    cfg.port = match port {
        Some(p) => p,
        None => crate::ports::free(st, usual, count, admin, &[])?,
    };
    for p in cfg.port..cfg.port.saturating_add(count) {
        crate::ports::check(st, p, None, &[], admin)?;
    }
    // Java + Bedrock servers also get a Bedrock port.
    if crate::flavors::takes_bedrock(&cfg.flavor) {
        let p = match bedrock_port {
            Some(p) => p,
            None => crate::ports::free(st, 19132, 1, admin, &[cfg.port])?,
        };
        crate::ports::check(st, p, None, &[], admin)?;
        if p == cfg.port {
            return Err(AppError::bad("The Java and Bedrock ports must be different"));
        }
        cfg.bedrock_port = p;
    }
    Ok(())
}

pub async fn create_server(State(st): State<AppState>, user: AuthUser, Json(n): Json<NewServer>) -> ApiResult<Json<Value>> {
    let owner = owner_for(&st, &user, &n.owner)?;
    let admin = user.is_admin();
    let name = check_name(&n.name)?;
    let flavor = n.flavor.to_lowercase();
    type_allowed(&st, n.edition, &flavor)?;
    let game = if n.edition == Edition::Game { Some(crate::games::get(&flavor).ok_or_else(|| AppError::bad("Pick a game from the list"))?) } else { None };
    let ok = match n.edition {
        Edition::Bot => crate::bots::get(&flavor).is_some(),
        Edition::Java => crate::flavors::get(&flavor).is_some(),
        Edition::Bedrock => crate::flavors::get_bedrock(&flavor).is_some(),
        Edition::Game => true,
    };
    if !ok {
        return Err(AppError::bad("Pick a server type from the list"));
    }
    if n.edition == Edition::Bedrock && !crate::flavors::runs_on(&flavor, crate::docker::ARCH) {
        return Err(AppError::bad("This server has no version for ARM processors, like the one in this computer. Mojang's Bedrock server, WaterdogPE, Pumpkin, Paper and the other Java types work."));
    }
    if game.as_ref().is_some_and(|g| !g.runs_here()) {
        return Err(AppError::bad(format!("This game has no server for this computer's processor ({})", crate::docker::ARCH)));
    }
    // WaterdogPE runs on Java, but players join it like a Bedrock server.
    let edition = if flavor == "waterdogpe" { Edition::Java } else { n.edition };
    if matches!(edition, Edition::Java | Edition::Bedrock) && needs_eula(&flavor) && !n.accept_eula {
        return Err(AppError::bad("You need to accept the Minecraft EULA to run this server, because it runs Mojang's server software"));
    }
    let (least, normal) = match (&game, edition) {
        (Some(g), _) => (g.memory.min_mb, g.memory.recommended_mb),
        (None, Edition::Bot) => (64, 512),
        _ => (512, st.store.read(|d| d.settings.default_memory_mb)),
    };
    let memory = n.memory_mb.unwrap_or(normal);
    if !(least..=MAX_MEMORY).contains(&memory) {
        return Err(AppError::bad(format!("This server needs at least {least} MB of memory")));
    }
    let version = if n.version.trim().is_empty() { "latest".to_string() } else { n.version.trim().chars().take(60).collect() };
    let mut cfg = ServerConfig::new(name, edition, flavor.clone(), version, 0, memory);
    cfg.owner = owner;
    cfg.cpu = n.cpu.unwrap_or(0).min(100_000);
    cfg.disk_mb = normal_disk(&st, &cfg, n.disk_mb)?;
    if let Some(g) = &game {
        cfg.port = match n.port {
            Some(p) => p,
            None => crate::ports::free(&st, g.ports[0].port, 1, admin, &[])?,
        };
        crate::ports::check(&st, cfg.port, None, &[], admin)?;
        for p in g.ports.iter().skip(1).filter(|p| !p.private) {
            let taken = crate::ports::of(&cfg);
            cfg.ports.insert(p.id.clone(), crate::ports::free(&st, p.port, 1, admin, &taken)?);
        }
        cfg.bot_env = crate::games::values(g, &[], &n.values).map_err(AppError::bad)?;
        cfg.stop_command = g.stop.clone();
        cfg.shutdown_timeout = g.stop_seconds;
    } else if edition != Edition::Bot {
        pick_ports(&st, &mut cfg, n.port, n.bedrock_port, admin)?;
    }
    if flavor == "waterdogpe" {
        // WaterdogPE shuts down with "end".
        cfg.stop_command = "end".into();
    }
    let files = if edition == Edition::Bot { crate::bots::first_files(&mut cfg, n.example) } else { &[] };
    register(&st, &mut cfg)?;
    let c = cfg.clone();
    fill(&st, &cfg, move |dir| {
        for (path, text) in files {
            let p = dir.join(path);
            std::fs::create_dir_all(p.parent().unwrap_or(dir))?;
            crate::jail::write(p, text.replace("\r\n", "\n"))?;
        }
        if c.edition == Edition::Java && !matches!(c.flavor.as_str(), "pumpkin" | "velocity" | "waterdogpe") {
            accept_eula(dir)?;
            set_properties(&dir.join("server.properties"), &[("server-port", c.port.to_string())])?;
        }
        Ok(())
    })
    .await?;
    let rt = st.manager.get(&cfg);
    match edition {
        Edition::Bot if files.is_empty() => rt.push("[Panel] Upload your bot's files in Files (a .zip in Setup is easiest), then press Start."),
        Edition::Bot => crate::bots::start_setup(&st, cfg.clone(), false),
        _ if flavor == "custom" => rt.push("[Panel] Upload your server jar as server.jar in Files, then press Start."),
        _ => start_install(&st, cfg.clone(), cfg.version.clone()),
    }
    Ok(Json(server_json(&st, &cfg)))
}

/// Download or update the server software in the background, showing progress in the console.
pub fn start_install(st: &AppState, cfg: ServerConfig, version: String) {
    start_install_with(st, cfg, version, vec![], false);
}

/// The same, then get plugins from Modrinth, and start the server if asked.
pub fn start_install_with(st: &AppState, cfg: ServerConfig, version: String, plugins: Vec<&'static str>, start: bool) {
    let rt = st.manager.get(&cfg);
    rt.set_cancel(false);
    rt.set_status(Status::Installing);
    let st = st.clone();
    tokio::spawn(async move {
        let say = rt.clone();
        if let Err(e) = crate::disks::ready(&st, &cfg, move |l| say.push(l)).await {
            rt.push(format!("[Panel] Install stopped: {e}"));
            rt.set_status(Status::Stopped);
            return;
        }
        let dir = st.server_dir(&cfg.id);
        let installed_before = (cfg.edition == Edition::Game && cfg.version != "latest") || dir.join("server.jar").exists() || dir.join("bedrock_server").exists() || dir.join("libraries").exists() || dir.join("pumpkin").exists();
        if cfg.backup_before_update && installed_before {
            rt.push("[Panel] Making a backup before the update...");
            if let Err(e) = crate::backups::make_backup(&st, &cfg).await {
                rt.push(format!("[Panel] The backup failed ({e}), so the update was stopped. Turn off \"Back up before updates\" in Config to update anyway."));
                rt.set_status(Status::Stopped);
                return;
            }
        }
        let result = if cfg.edition == Edition::Game { crate::games::install(&st, &cfg, &rt).await } else { download(&st, &cfg, &version, plugins, &rt).await };
        match result {
            Ok(exact) => {
                let _ = st.store.write(|d| {
                    if let Some(s) = d.servers.iter_mut().find(|s| s.id == cfg.id) {
                        s.version = exact.clone();
                    }
                });
                let what = if cfg.edition == Edition::Game { "The game is installed".to_string() } else { format!("Installed version {exact}") };
                rt.push(format!("[Panel] {what}.{}", if start { "" } else { " Press Start when you're ready." }));
                rt.emit("install", format!("{what}."));
                if start {
                    rt.set_status(Status::Stopped);
                    if let Ok(cfg) = st.server(&cfg.id) {
                        let _ = st.manager.start(&cfg).await;
                    }
                    return;
                }
            }
            Err(e) if e.to_string() == crate::install::CANCELLED => {
                rt.push("[Panel] Install cancelled. You can start it again in Update Center.");
            }
            Err(e) => {
                rt.push(format!("[Panel] Install failed: {e}"));
                if cfg.edition == Edition::Game {
                    rt.push("[Panel] You can try again in Update Center.");
                    rt.set_status(Status::Stopped);
                    return;
                }
                let where_ = if cfg.edition == Edition::Bedrock { "the Bedrock server zip (Ubuntu version) from minecraft.net" } else { "a server jar" };
                rt.push(format!("[Panel] You can try again in Update Center, or upload {where_} there yourself."));
            }
        }
        rt.set_status(Status::Stopped);
    });
}

/// Get a Minecraft server's software and plugins, as the server's own user.
async fn download(st: &AppState, cfg: &ServerConfig, version: &str, plugins: Vec<&'static str>, rt: &std::sync::Arc<crate::runtime::Runtime>) -> crate::store::anyhow_lite::Result<String> {
    if cfg.edition == Edition::Bedrock && crate::flavors::emulated(&cfg.flavor, crate::docker::ARCH) {
        // A new Minecraft can need a new Box64, so they're updated together.
        match crate::docker::ensure_image(&crate::flavors::box64_image(), true, rt).await {
            Err(e) if e.to_string() == install::CANCELLED => return Err(e),
            Err(e) => rt.push(format!("[Panel] Couldn't get Box64, which runs this server on ARM: {e}. The panel tries again when the server starts.")),
            Ok(()) => {}
        }
    }
    let (c, version, rt) = (cfg.clone(), version.to_string(), rt.clone());
    st.jail(cfg)
        .run(move |dir| async move {
            // Its own web client: open connections belong to the thread that made them.
            let http = install::client();
            let exact = match c.edition {
                Edition::Bot | Edition::Game => return Err("This type is set up another way".into()),
                Edition::Java => install::install_java(&http, &c, &version, &dir, &rt).await?,
                Edition::Bedrock if c.flavor == "betteraltay" => crate::flavors::install_betteraltay(&http, &dir, c.port, &rt).await?,
                Edition::Bedrock if c.flavor == "pocketmine" => crate::flavors::install_pocketmine(&http, &dir, c.port, &rt).await?,
                Edition::Bedrock => install::install_bedrock(&http, &dir, c.port, &rt).await?,
            };
            let minecraft = (c.flavor != "velocity").then_some(exact.as_str());
            let loaders = crate::flavors::modrinth_loaders(&c.flavor);
            for slug in plugins {
                if let Err(e) = crate::flavors::install_modrinth(&http, slug, loaders, minecraft, &dir.join("plugins"), &rt).await {
                    if e.to_string() == install::CANCELLED {
                        return Err(e);
                    }
                    rt.push(format!("[Panel] Couldn't get the plugin {e}. The server works without it. You can add it later in the Add-on store."));
                }
            }
            Ok(exact)
        })
        .await?
}

#[derive(Deserialize)]
pub struct ServerUpdate {
    /// Admins: the user it belongs to. Empty is the admins themselves.
    owner: Option<String>,
    cpu_limit: Option<u32>,
    disk_limit: Option<u32>,
    more_ports: Option<Vec<u16>>,
    name: Option<String>,
    port: Option<u16>,
    memory_mb: Option<u32>,
    java_args: Option<String>,
    auto_start: Option<bool>,
    exec_command: Option<String>,
    stop_command: Option<String>,
    autostart_delay: Option<u32>,
    shutdown_timeout: Option<u32>,
    ignored_exit_codes: Option<String>,
    log_days: Option<u32>,
    crash_detection: Option<bool>,
    count_players: Option<bool>,
    show_on_status: Option<bool>,
    java_version: Option<String>,
    backup_exclude: Option<Vec<String>>,
    backup_compress: Option<bool>,
    backup_before_update: Option<bool>,
    public_ip: Option<String>,
    bedrock_port: Option<u16>,
    proxy_servers: Option<Vec<String>>,
    proxy_everyone_server: Option<bool>,
    proxy_server_players: Option<Vec<String>>,
    bot_main: Option<String>,
}

pub async fn update_server(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(u): Json<ServerUpdate>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let old = st.server(&id)?;
    let is_bot = old.edition == Edition::Bot;
    let admin = user.is_admin();
    let had = crate::ports::of(&old);
    // A bot has no port unless it has a web page.
    if let Some(p) = u.port.filter(|p| !(is_bot && *p == 0)) {
        let count = if crate::flavors::bedrock_ports(old.edition, &old.flavor) { 2 } else { 1 };
        for q in p..p.saturating_add(count) {
            crate::ports::check(&st, q, Some(&id), &had, admin)?;
        }
    }
    if let Some(list) = &u.more_ports {
        if list.len() > 10 {
            return Err(AppError::bad("A server can have up to 10 more ports"));
        }
        for p in list {
            crate::ports::check(&st, *p, Some(&id), &had, admin)?;
        }
    }
    if let Some(mb) = u.disk_limit {
        check_disk(mb)?;
    }
    if u.owner.is_some() {
        user.require_admin()?;
    }
    if let Some(o) = u.owner.as_deref().filter(|o| !o.is_empty()) {
        st.store.read(|d| d.user(o).map(|_| ())).ok_or_else(|| AppError::bad("Pick a user from the list"))?;
    }
    // Putting a server behind a proxy gives that proxy's owner a way in, so it must be theirs too.
    for x in u.proxy_servers.iter().flatten().filter(|x| !old.proxy_servers.contains(x)) {
        user.require_server(x)?;
    }
    let bot_main = u.bot_main.as_deref().map(crate::bots::check_main).transpose().map_err(AppError::bad)?;
    if u.proxy_servers.is_some() && old.flavor == "velocity" {
        let cfg = st.server(&id)?;
        let all = st.store.read(|d| d.servers.clone());
        for x in u.proxy_servers.iter().flatten() {
            let s = all.iter().find(|s| &s.id == x).ok_or_else(|| AppError::bad("Pick servers from the list"))?;
            crate::velocity::check_backend(&cfg, s, &all).map_err(AppError::bad)?;
        }
    } else if let Some(list) = &u.proxy_servers {
        let cfg = st.server(&id)?;
        if cfg.flavor != "waterdogpe" {
            return Err(AppError::bad("Only a proxy has servers behind it"));
        }
        let bad = st.store.read(|d| list.iter().find(|x| *x == &id || !d.servers.iter().any(|s| &s.id == *x && s.edition == Edition::Bedrock)).cloned());
        if bad.is_some() {
            return Err(AppError::bad("Pick Bedrock servers from the list"));
        }
    }
    let players: Option<Vec<String>> = match &u.proxy_server_players {
        None => None,
        Some(list) => {
            let mut out: Vec<String> = Vec::new();
            for n in list.iter().map(|n| n.trim()).filter(|n| !n.is_empty()) {
                if n.chars().count() > 32 || n.chars().any(|c| c.is_control()) {
                    return Err(AppError::bad(format!("\"{n}\" isn't a player name")));
                }
                if !out.iter().any(|x| x == n) {
                    out.push(n.to_string());
                }
            }
            if out.len() > 100 {
                return Err(AppError::bad("That's too many names"));
            }
            Some(out)
        }
    };
    if let Some(p) = u.bedrock_port.filter(|p| *p > 0) {
        crate::ports::check(&st, p, Some(&id), &had, admin)?;
        if Some(p) == u.port || (u.port.is_none() && st.server(&id)?.port == p) {
            return Err(AppError::bad("The Java and Bedrock ports must be different"));
        }
    }
    if u.java_args.as_deref().map(|a| a.contains("-jar")).unwrap_or(false) {
        return Err(AppError::bad("Java arguments can't include -jar"));
    }
    for (what, v) in [("start command", &u.exec_command), ("stop command", &u.stop_command), ("ignored exit codes", &u.ignored_exit_codes)] {
        if v.as_deref().map(|x| x.contains(['\n', '\r']) || x.len() > 1000).unwrap_or(false) {
            return Err(AppError::bad(format!("The {what} must be one line")));
        }
    }
    if let Some(codes) = &u.ignored_exit_codes {
        if codes.split(',').map(str::trim).filter(|c| !c.is_empty()).any(|c| c.parse::<i32>().is_err()) {
            return Err(AppError::bad("Write ignored exit codes as numbers with commas, like 0, 130"));
        }
    }
    if let Some(j) = &u.java_version {
        let ok = j == "auto" || j.parse::<u32>().map(|m| crate::java::CHOICES.contains(&m)).unwrap_or(false);
        if !ok {
            return Err(AppError::bad("Pick Auto or a Java version from the list"));
        }
    }
    if let Some(ip) = u.public_ip.as_deref().map(str::trim).filter(|ip| !ip.is_empty()) {
        if ip.parse::<std::net::IpAddr>().is_err() {
            return Err(AppError::bad("Write the address as numbers, like 192.168.1.20"));
        }
    }
    let least = match old.edition {
        Edition::Bot => 64,
        Edition::Game => crate::games::get(&old.flavor).map(|g| g.memory.min_mb).unwrap_or(64),
        _ => 512,
    };
    let now = chrono::Utc::now().timestamp();
    let cfg = st.store.write(|d| -> ApiResult<ServerConfig> {
        let at = d.servers.iter().position(|s| s.id == id).ok_or_else(|| AppError::not_found("No such server"))?;
        // Changed on a copy first. It only counts when it still fits in the owner's limits.
        let mut copy = d.servers[at].clone();
        let s = &mut copy;
        if let Some(o) = u.owner {
            if o != s.owner {
                s.owner = o;
                s.expires_at = None;
            }
        }
        if let Some(v) = u.disk_limit {
            s.disk_mb = v;
        }
        if let Some(c) = u.cpu_limit {
            s.cpu = c.min(100_000);
        }
        if let Some(mut l) = u.more_ports {
            l.sort_unstable();
            l.dedup();
            s.more_ports = l;
        }
        if let Some(n) = u.name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()) {
            s.name = n.chars().take(60).collect();
        }
        if let Some(p) = u.port {
            s.port = p;
        }
        if let Some(m) = u.memory_mb {
            s.memory_mb = m.clamp(least, MAX_MEMORY);
        }
        if let Some(a) = u.java_args {
            s.java_args = a;
        }
        if let Some(a) = u.auto_start {
            s.auto_start = a;
        }
        if let Some(v) = bot_main {
            s.bot_main = v;
        }
        if let Some(v) = u.exec_command {
            s.exec_command = v.trim().to_string();
        }
        if let Some(v) = u.stop_command {
            s.stop_command = if !v.trim().is_empty() {
                v.trim().to_string()
            } else {
                match s.edition {
                    Edition::Bot => crate::bots::STOP_SIGNAL.into(),
                    Edition::Game => crate::games::get(&s.flavor).map(|g| g.stop.clone()).unwrap_or_else(|| crate::bots::STOP_SIGNAL.into()),
                    _ => "stop".into(),
                }
            };
        }
        if let Some(v) = u.autostart_delay {
            s.autostart_delay = v.min(3600);
        }
        if let Some(v) = u.shutdown_timeout {
            s.shutdown_timeout = v.clamp(5, 3600);
        }
        if let Some(v) = u.ignored_exit_codes {
            s.ignored_exit_codes = v.trim().to_string();
        }
        if let Some(v) = u.log_days {
            s.log_days = v.min(3650);
        }
        if let Some(v) = u.crash_detection {
            s.crash_detection = v;
        }
        if let Some(v) = u.count_players {
            s.count_players = v;
        }
        if let Some(v) = u.show_on_status {
            s.show_on_status = v;
        }
        if let Some(v) = u.java_version {
            s.java_version = v;
        }
        if let Some(v) = u.backup_exclude {
            s.backup_exclude = v.into_iter().map(|p| p.trim().to_string()).filter(|p| !p.is_empty() && p.len() < 300).take(100).collect();
        }
        if let Some(v) = u.backup_compress {
            s.backup_compress = v;
        }
        if let Some(v) = u.backup_before_update {
            s.backup_before_update = v;
        }
        if let Some(v) = u.public_ip {
            s.public_ip = v.trim().to_string();
        }
        if let Some(p) = u.bedrock_port {
            if crate::flavors::takes_bedrock(&s.flavor) && p > 0 {
                s.bedrock_port = p;
            }
        }
        if let Some(list) = &u.proxy_servers {
            let mut l: Vec<String> = Vec::new();
            for x in list {
                if !l.contains(x) {
                    l.push(x.clone());
                }
            }
            s.proxy_servers = l;
        }
        if let Some(v) = &players {
            s.proxy_server_players = v.clone();
        }
        if let Some(v) = u.proxy_everyone_server {
            s.proxy_everyone_server = v;
        }
        let before = &d.servers[at];
        // It becomes a user's, who has a limit, and nobody picked a number.
        if copy.disk_mb == 0 && before.disk_mb == 0 {
            if let Some(u) = crate::limits::limited_owner(d, &copy) {
                let (max, used) = (crate::limits::allowed(d, u).disk_mb, crate::limits::used(d, &u.id, Some(&id)).disk_mb);
                if max > 0 {
                    copy.disk_mb = max.saturating_sub(used).clamp(crate::disks::LEAST_MB, crate::games::normal_disk(&copy.flavor));
                }
            }
        }
        // Making it smaller always works, also when the owner is over a limit that was lowered.
        if copy.memory_mb > before.memory_mb || copy.cpu > before.cpu || copy.disk_mb > before.disk_mb || copy.owner != before.owner || (copy.cpu == 0 && before.cpu != 0) || (copy.disk_mb == 0 && before.disk_mb != 0) {
            crate::limits::fits(d, &copy).map_err(AppError::bad)?;
        }
        let mine = crate::ports::of(&copy);
        if d.servers.iter().any(|s| s.id != id && crate::ports::of(s).iter().any(|p| mine.contains(p))) {
            return Err(AppError::conflict("Another server uses one of those ports"));
        }
        let before = before.clone();
        crate::limits::set_expiry(d, &mut copy, Some(&before), now);
        d.servers[at] = copy.clone();
        Ok(copy)
    })??;
    // More room is there at once. Less waits for the next start.
    crate::disks::grow_now(&st, &cfg).await;
    Ok(Json(server_json(&st, &cfg)))
}

#[derive(Deserialize)]
pub struct DeleteQuery {
    #[serde(default)]
    delete_backups: bool,
}

pub async fn delete_server(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, axum::extract::Query(q): axum::extract::Query<DeleteQuery>) -> ApiResult<Json<Value>> {
    let cfg = st.server(&id)?;
    // Users can delete their own servers, not ones that are shared with them.
    if !user.is_admin() && cfg.owner != user.0.id {
        return Err(AppError::forbidden());
    }
    settle(&st, &cfg).await?;
    // A user has no other way to reach backups of a server that's gone.
    erase(&st, &cfg, q.delete_backups || !user.is_admin()).await?;
    Ok(Json(json!({ "ok": true })))
}

/// Bring a server to a stop before it's deleted, whatever it's doing.
pub async fn settle(st: &AppState, cfg: &ServerConfig) -> ApiResult<()> {
    let rt = st.manager.get(cfg);
    for _ in 0..240 {
        match rt.status() {
            Status::Stopped => return Ok(()),
            Status::Installing => rt.set_cancel(true),
            _ => st.manager.stop(cfg, Some(std::time::Duration::from_secs(20))).await.map_err(AppError::bad)?,
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    Err(AppError::conflict("The server doesn't stop. Try again in a minute."))
}

/// Take a stopped server and its files away for good.
pub async fn erase(st: &AppState, cfg: &ServerConfig, backups: bool) -> ApiResult<()> {
    let id = &cfg.id;
    st.store.write(|d| {
        d.servers.retain(|s| &s.id != id);
        for u in d.users.iter_mut() {
            u.servers.retain(|s| s != id);
        }
        for s in d.servers.iter_mut() {
            s.proxy_servers.retain(|s| s != id);
        }
    })?;
    st.manager.remove(id);
    st.metrics.lock().unwrap().remove(id);
    crate::docker::forget(id).await;
    if cfg.net > 0 {
        crate::docker::forget_network(cfg.net).await;
    }
    let (s, i) = (st.clone(), id.clone());
    tokio::task::spawn_blocking(move || crate::disks::erase(&s, &i, backups)).await??;
    let mut gone = vec![st.server_dir(id), st.notes_dir(id), st.data_dir.join("passwd").join(cfg.uid.to_string())];
    if backups {
        gone.push(st.backup_dir(id));
    }
    tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        for p in gone {
            if p.is_dir() {
                std::fs::remove_dir_all(p)?;
            } else if p.exists() {
                std::fs::remove_file(p)?;
            }
        }
        Ok(())
    })
    .await??;
    Ok(())
}

#[derive(Deserialize)]
pub struct Action {
    action: String,
}

pub async fn power(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(a): Json<Action>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    match a.action.as_str() {
        // Getting an image or setting up a bot can take minutes, so the browser doesn't wait for it.
        "start" | "restart" => {
            if a.action == "start" && st.manager.get(&cfg).status() != Status::Stopped {
                return Err(AppError::conflict("It's already running or being set up"));
            }
            crate::limits::may_start(&st, &cfg).await.map_err(AppError::bad)?;
            let (st, cfg) = (st.clone(), cfg.clone());
            tokio::spawn(async move {
                if st.manager.stop(&cfg, None).await.is_ok() {
                    let _ = st.manager.start(&cfg).await;
                }
            });
        }
        "stop" => {
            let (st, cfg) = (st.clone(), cfg.clone());
            tokio::spawn(async move { st.manager.stop(&cfg, None).await });
        }
        "kill" => st.manager.get(&cfg).kill(),
        _ => return Err(AppError::bad("Unknown action")),
    }
    // So the answer already shows what's happening.
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let what = match a.action.as_str() { "start" => "Started the server", "stop" => "Stopped the server", "restart" => "Restarted the server", _ => "Killed the server" };
    crate::events::audit(&st, &user.0.username, what, &id, "");
    Ok(Json(server_json(&st, &cfg)))
}

#[derive(Deserialize)]
pub struct CommandBody {
    command: String,
}

pub async fn command(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(c): Json<CommandBody>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    let rt = st.manager.get(&cfg);
    rt.push(format!("> {}", c.command.trim()));
    rt.send_command(&c.command).await.map_err(AppError::bad)?;
    if let Some(h) = proxy_hint(&cfg.flavor, &c.command) {
        rt.push(h);
    }
    crate::events::audit(&st, &user.0.username, "Sent a command", &id, c.command.trim());
    Ok(Json(json!({ "ok": true })))
}

/// A tip for commands that WaterdogPE's console doesn't have or can't do.
pub fn proxy_hint(flavor: &str, cmd: &str) -> Option<String> {
    if flavor != "waterdogpe" {
        return None;
    }
    let cmd = cmd.trim().trim_start_matches('/');
    let first = cmd.split_whitespace().next().unwrap_or("").to_lowercase();
    let tip = match first.as_str() {
        "op" | "deop" | "kick" | "ban" | "pardon" | "allowlist" | "whitelist" => {
            "WaterdogPE has no such command. Use the Players tab of the server behind the proxy instead. It handles names with spaces."
        }
        "list" => "WaterdogPE's command for this is wdlist.",
        "stop" => "WaterdogPE's command to stop is end, or use the Stop button.",
        "server" | "send" if cmd.contains('"') || cmd.split_whitespace().count() > 3 => {
            "WaterdogPE's console can't take a name with spaces. In the game, the player can type /server name to move themselves."
        }
        _ => return None,
    };
    Some(format!("[Panel] {tip}"))
}

/// WaterdogPE: its own settings from config.yml.
pub async fn waterdog_settings(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    if cfg.flavor != "waterdogpe" {
        return Err(AppError::bad("These are WaterdogPE settings"));
    }
    let text = st.jail(&cfg).sync(|dir| crate::jail::read_to_string(dir.join("config.yml")).ok()).await?;
    Ok(Json(json!({ "exists": text.is_some(), "settings": crate::proxy::read_settings(&text.unwrap_or_default()) })))
}

pub async fn save_waterdog_settings(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(s): Json<crate::proxy::WaterdogSettings>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    if cfg.flavor != "waterdogpe" {
        return Err(AppError::bad("These are WaterdogPE settings"));
    }
    if s.motd.chars().count() > 120 || s.sub_motd.chars().count() > 120 || s.name.chars().count() > 60 {
        return Err(AppError::bad("Keep the messages under 120 characters and the name under 60"));
    }
    if s.max_players == 0 || s.max_players > 10000 {
        return Err(AppError::bad("Max players must be from 1 to 10000"));
    }
    let backends = crate::links::backends(&st, &cfg);
    let c = cfg.clone();
    let now = st
        .jail(&cfg)
        .sync(move |dir| -> ApiResult<_> {
            let path = dir.join("config.yml");
            if !path.exists() {
                crate::proxy::prepare_waterdog(dir, c.port, &backends, c.proxy_everyone_server, &c.proxy_server_players)?;
            }
            let text = crate::jail::read_to_string(&path)?;
            crate::jail::write(&path, crate::proxy::write_settings(&text, &s))?;
            Ok(crate::proxy::read_settings(&crate::jail::read_to_string(&path)?))
        })
        .await??;
    crate::events::audit(&st, &user.0.username, "Changed WaterdogPE settings", &id, "");
    Ok(Json(json!({ "exists": true, "settings": now })))
}

fn level_dat(dir: &std::path::Path) -> std::path::PathBuf {
    crate::addons::world_dir(dir).join("level.dat")
}

/// Bedrock only: is Beta APIs on for the world?
/// WaterdogPE's config.yml without its comment lines, for the editor in Config.
pub async fn waterdog_config(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    if cfg.flavor != "waterdogpe" {
        return Err(AppError::bad("This is WaterdogPE's settings file"));
    }
    let text = st.jail(&cfg).sync(|dir| crate::jail::read_to_string(dir.join("config.yml")).ok()).await?;
    Ok(Json(json!({ "exists": text.is_some(), "text": crate::proxy::without_comments(&text.unwrap_or_default()) })))
}

#[derive(Deserialize)]
pub struct ConfigText {
    text: String,
}

/// Save config.yml from the editor. The old file is kept as config.yml.bak.
pub async fn save_waterdog_config(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(b): Json<ConfigText>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    if cfg.flavor != "waterdogpe" {
        return Err(AppError::bad("This is WaterdogPE's settings file"));
    }
    let text = b.text.replace("\r\n", "\n");
    crate::proxy::check_config(&text).map_err(AppError::bad)?;
    let text = if text.ends_with('\n') { text } else { text + "\n" };
    st.jail(&cfg)
        .sync(move |dir| -> std::io::Result<()> {
            let path = dir.join("config.yml");
            if let Ok(old) = crate::jail::read(&path) {
                crate::jail::write(dir.join("config.yml.bak"), old)?;
            }
            crate::jail::write(&path, text)
        })
        .await??;
    crate::events::audit(&st, &user.0.username, "Edited WaterdogPE's config.yml", &id, &cfg.name);
    Ok(Json(json!({ "ok": true })))
}

pub async fn beta_apis(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    if cfg.edition != Edition::Bedrock {
        return Err(AppError::bad("Beta APIs is a Bedrock world setting"));
    }
    let (exists, in_world) = st
        .jail(&cfg)
        .sync(|dir| {
            let dat = level_dat(dir);
            (dat.exists(), if dat.exists() { crate::nbt::beta_apis_on(&dat).ok() } else { None })
        })
        .await?;
    Ok(Json(json!({
        "on": cfg.beta_apis || in_world == Some(true),
        "in_world": in_world == Some(true),
        "world_exists": exists,
        "pending": cfg.beta_apis && in_world != Some(true),
    })))
}

/// Bedrock only: turn Beta APIs on for the world. There is no way back.
pub async fn enable_beta_apis(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    if cfg.edition != Edition::Bedrock {
        return Err(AppError::bad("Beta APIs is a Bedrock world setting"));
    }
    if st.manager.get(&cfg).status() != Status::Stopped {
        return Err(AppError::conflict("Stop the server before turning on Beta APIs"));
    }
    let changed_now = st
        .jail(&cfg)
        .sync(|dir| -> ApiResult<bool> {
            let dat = level_dat(dir);
            if dat.exists() {
                crate::nbt::enable_beta_apis(&dat).map_err(|e| AppError::bad(format!("Couldn't change the world's level.dat: {e}")))?;
            }
            Ok(dat.exists())
        })
        .await??;
    st.store.write(|d| {
        if let Some(s) = d.servers.iter_mut().find(|s| s.id == id) {
            s.beta_apis = true;
        }
    })?;
    let rt = st.manager.get(&cfg);
    rt.push(if changed_now {
        "[Panel] Beta APIs is now on for this world. It can't be turned off.".to_string()
    } else {
        "[Panel] Beta APIs will be turned on for this world the first time it exists: start the server once, stop it, and start it again.".to_string()
    });
    crate::events::audit(&st, &user.0.username, "Turned on Beta APIs", &id, "");
    Ok(Json(json!({ "on": true, "in_world": changed_now, "world_exists": changed_now, "pending": !changed_now })))
}

#[derive(Deserialize)]
pub struct ReinstallBody {
    #[serde(default)]
    version: String,
}

pub async fn reinstall(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(b): Json<ReinstallBody>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    crate::limits::may_start(&st, &cfg).await.map_err(AppError::bad)?;
    if cfg.edition == Edition::Bot {
        if st.manager.get(&cfg).status() != Status::Stopped {
            return Err(AppError::conflict("Stop the bot before setting it up again"));
        }
        let mut cfg = cfg;
        if !b.version.trim().is_empty() {
            cfg.version = b.version.trim().to_string();
        }
        crate::bots::start_setup(&st, cfg.clone(), true);
        return Ok(Json(server_json(&st, &cfg)));
    }
    if cfg.flavor == "custom" {
        return Err(AppError::bad("Custom servers are updated by uploading a new server.jar in Files"));
    }
    if st.manager.get(&cfg).status() != Status::Stopped {
        return Err(AppError::conflict("Stop the server before updating it"));
    }
    let mut v = if b.version.trim().is_empty() { "latest".to_string() } else { b.version.trim().to_string() };
    // A Java + Bedrock server whose world is newer than what Geyser works with keeps its version:
    // Minecraft can't open a world in an older version. The update then gets the newest plugins.
    if cfg.flavor == "crossplay" && v == "latest" && !cfg.version.is_empty() && !crate::update::within(&cfg.version, &crate::update::crossplay_max(&st.http).await) {
        v = cfg.version.clone();
    }
    start_install(&st, cfg.clone(), v);
    Ok(Json(server_json(&st, &cfg)))
}

/// The Cancel button while a server is installing.
pub async fn cancel_install(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    let rt = st.manager.get(&cfg);
    if rt.status() != Status::Installing && rt.status() != Status::Starting {
        return Err(AppError::conflict("Nothing is downloading for this server"));
    }
    rt.set_cancel(true);
    rt.push("[Panel] Cancelling...");
    Ok(Json(json!({ "ok": true })))
}

/// Install server software from an uploaded file (a Bedrock server zip or a Java jar).
pub async fn install_upload(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, mp: axum::extract::Multipart) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    let rt = st.manager.get(&cfg);
    if cfg.edition == Edition::Game {
        return Err(AppError::bad("Upload files for this server in Files"));
    }
    let room = crate::disks::room(&st, &cfg)?;
    let (c, r) = (cfg.clone(), rt.clone());
    let result = st
        .jail(&cfg)
        .run(move |dir| async move {
            // Read the upload first, so the browser gets a clear answer instead of a broken connection.
            let staging = dir.join(".upload");
            let _ = std::fs::remove_dir_all(&staging);
            let work = async {
                let saved = crate::files::save_multipart(&staging, mp, room).await?;
                if r.status() != Status::Stopped {
                    return Err(AppError::conflict("Stop the server before installing new server files"));
                }
                if c.edition == Edition::Bot {
                    return crate::bots::place_upload(&saved, &dir, room).map(|n| n.to_string());
                }
                let file = saved.first().ok_or_else(|| AppError::bad("Pick a file to upload"))?;
                r.set_status(Status::Installing);
                r.push(format!("[Panel] Installing server files from {}...", file.file_name().unwrap_or_default().to_string_lossy()));
                let out = install::install_uploaded(c.edition, file, &dir, c.port);
                r.set_status(Status::Stopped);
                out.map_err(|e| {
                    r.push(format!("[Panel] Install failed: {e}"));
                    AppError::bad(e.to_string())
                })
            };
            let out = work.await;
            let _ = std::fs::remove_dir_all(&staging);
            out
        })
        .await?;
    let version = result?;
    if cfg.edition == Edition::Bot {
        rt.push(format!("[Panel] Uploaded {version} {}.", if version == "1" { "file" } else { "files" }));
        crate::limits::may_start(&st, &cfg).await.map_err(AppError::bad)?;
        crate::bots::start_setup(&st, cfg.clone(), false);
        return Ok(Json(server_json(&st, &cfg)));
    }
    if cfg.edition == Edition::Bedrock && !version.is_empty() {
        st.store.write(|d| {
            if let Some(s) = d.servers.iter_mut().find(|s| s.id == id) {
                s.version = version.clone();
            }
        })?;
    }
    rt.push("[Panel] Server files installed. Press Start when you're ready.");
    rt.emit("install", "Server files were uploaded and installed.");
    Ok(Json(server_json(&st, &st.server(&id)?)))
}

/// Live console: sends the history, then every new line; takes commands typed in the browser.
pub async fn console_ws(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, ws: WebSocketUpgrade) -> ApiResult<Response> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    let rt = st.manager.get(&cfg);
    let who = user.0.username.clone();
    let can_send = user.has_permission("commands");
    Ok(ws.on_upgrade(move |socket| async move {
        // Closed when this user may no longer be here: banned, deleted, or not on this server now.
        let (uid, sid, st2, by_key) = (user.0.id.clone(), id.clone(), st.clone(), user.1);
        let gone = async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                let now = chrono::Utc::now().timestamp();
                let ok = st2.store.read(|d| d.user(&uid).is_some_and(|u| !u.banned(now) && !u.waiting && d.servers.iter().any(|s| s.id == sid && crate::auth::may_open(u, s))));
                if !ok {
                    break;
                }
                if !by_key {
                    crate::guard::here(&uid);
                }
            }
        };
        tokio::select! {
            _ = console_loop(socket, rt, st, who, id, can_send) => {}
            _ = gone => {}
        }
    }))
}

async fn console_loop(mut socket: WebSocket, rt: std::sync::Arc<crate::runtime::Runtime>, st: AppState, who: String, sid: String, can_send: bool) {
    let mut rx = rt.tx.subscribe();
    let hello = json!({ "t": "history", "d": rt.history(), "status": rt.status() });
    if socket.send(Message::Text(hello.to_string().into())).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            msg = rx.recv() => {
                let frame = match msg {
                    Ok(line) => match line.strip_prefix("\u{1}status:") {
                        Some(s) => json!({ "t": "status", "d": s }),
                        None => json!({ "t": "line", "d": line }),
                    },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                };
                if socket.send(Message::Text(frame.to_string().into())).await.is_err() { break; }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Text(t))) => {
                        let cmd = t.to_string();
                        if !cmd.trim().is_empty() && !can_send {
                            let msg = json!({ "t": "line", "d": "[Panel] You aren't allowed to send console commands. Ask an admin." });
                            if socket.send(Message::Text(msg.to_string().into())).await.is_err() { break; }
                        } else if !cmd.trim().is_empty() {
                            crate::events::audit(&st, &who, "Sent a command", &sid, cmd.trim());
                            rt.push(format!("> {}", cmd.trim()));
                            if let Err(e) = rt.send_command(&cmd).await {
                                rt.push(format!("[Panel] {e}"));
                            } else if let Some(h) = st.server(&sid).ok().and_then(|c| proxy_hint(&c.flavor, &cmd)) {
                                rt.push(h);
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }
}

#[derive(Deserialize)]
pub struct PlayerAction {
    action: String,
    name: String,
}

pub async fn player_action(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(p): Json<PlayerAction>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    let name = p.name.trim();
    if name.is_empty() || name.len() > 32 || name.contains(['\n', '\r']) {
        return Err(AppError::bad("That isn't a player name"));
    }
    if matches!(cfg.edition, Edition::Bot | Edition::Game) {
        return Err(AppError::bad("Use the console for this server's players"));
    }
    let quoted = if name.contains(' ') { format!("\"{name}\"") } else { name.to_string() };
    // PocketMine and BetterAltay use the same commands as Java servers.
    let words = if crate::flavors::php_api(&cfg.flavor).is_some() { Edition::Java } else { cfg.edition };
    let cmd = match (words, p.action.as_str()) {
        (_, "kick") => format!("kick {quoted}"),
        (_, "op") => format!("op {quoted}"),
        (_, "deop") => format!("deop {quoted}"),
        (Edition::Java, "ban") => format!("ban {quoted}"),
        (Edition::Java, "pardon") => format!("pardon {quoted}"),
        (Edition::Java, "whitelist") => format!("whitelist add {quoted}"),
        (Edition::Bedrock, "whitelist") => format!("allowlist add {quoted}"),
        (Edition::Java, "unwhitelist") => format!("whitelist remove {quoted}"),
        (Edition::Bedrock, "unwhitelist") => format!("allowlist remove {quoted}"),
        _ => return Err(AppError::bad("That action isn't available for this server")),
    };
    let rt = st.manager.get(&cfg);
    if cfg.edition == Edition::Bedrock && cfg.flavor == "bedrock" && matches!(p.action.as_str(), "op" | "deop") {
        return bedrock_op(&st, &cfg, &rt, name, p.action == "op").await;
    }
    rt.push(format!("> {cmd}"));
    rt.send_command(&cmd).await.map_err(AppError::bad)?;
    if cfg.edition == Edition::Java {
        let _ = rt.send_command("list").await;
    }
    Ok(Json(json!({ "ok": true })))
}

/// Make a Bedrock Dedicated Server player op, or take it away. The `op` command only reaches
/// players who are online, so permissions.json is also changed by Xbox ID when it's known,
/// and the name is kept so the panel can op them again when they spawn.
async fn bedrock_op(st: &AppState, cfg: &ServerConfig, rt: &std::sync::Arc<crate::runtime::Runtime>, name: &str, make: bool) -> ApiResult<Json<Value>> {
    let notes = st.notes_dir(&cfg.id);
    let (shown, xuid) = match name.strip_prefix("xuid:") {
        Some(x) if !x.is_empty() && x.chars().all(|c| c.is_ascii_digit()) => (format!("Xbox ID {x}"), Some(x.to_string())),
        _ => (name.to_string(), crate::ops::xuid_of(&notes, name)),
    };
    let running = rt.status() == crate::runtime::Status::Running;
    let online = running && rt.players.lock().unwrap().iter().any(|p| p.eq_ignore_ascii_case(name));
    if let Some(x) = xuid.clone() {
        st.jail(cfg).sync(move |dir| crate::ops::set_permission(dir, &x, if make { Some("operator") } else { None })).await??;
    }
    // Kept by name too, so it sticks where Bedrock gets no Xbox ID, like behind a proxy.
    if !name.starts_with("xuid:") {
        crate::ops::set_name_op(&notes, name, make)?;
    }
    if online {
        let quoted = if name.contains(' ') { format!("\"{name}\"") } else { name.to_string() };
        let cmd = format!("{} {quoted}", if make { "op" } else { "deop" });
        rt.push(format!("> {cmd}"));
        rt.send_command(&cmd).await.map_err(AppError::bad)?;
    } else if running && xuid.is_some() {
        rt.push("> permission reload".to_string());
        let _ = rt.send_command("permission reload").await;
    }
    let note = match (online, running) {
        (true, _) => "",
        (false, true) => " It takes effect when they join.",
        (false, false) => " It takes effect when the server starts.",
    };
    Ok(Json(json!({ "ok": true, "message": format!("{shown} {}.{note}", if make { "is now an operator" } else { "is no longer an operator" }) })))
}

/// Players that have been on the server before, read from the server's own files.
pub async fn known_players(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    let notes = st.notes_dir(&id);
    let (edition, php) = (cfg.edition, crate::flavors::php_api(&cfg.flavor).is_some());
    let out = st.jail(&cfg).sync(move |dir| {
    let read_names = |file: &str, key: &str| -> Vec<String> {
        crate::jail::read_to_string(dir.join(file))
            .ok()
            .and_then(|t| serde_json::from_str::<Vec<Value>>(&t).ok())
            .unwrap_or_default()
            .iter()
            .filter_map(|e| e[key].as_str().map(String::from))
            .collect()
    };
    match edition {
        Edition::Bot | Edition::Game => json!({ "ops": [], "banned": [], "whitelist": [], "seen": [] }),
        Edition::Java => json!({
            "ops": read_names("ops.json", "name"),
            "banned": read_names("banned-players.json", "name"),
            "whitelist": read_names("whitelist.json", "name"),
            "seen": read_names("usercache.json", "name"),
        }),
        Edition::Bedrock if php => {
            // One name a line. In the ban list the date and reason follow it: "name|date|by|until|reason".
            let names = |file: &str| -> Vec<String> { crate::jail::read_to_string(dir.join(file)).unwrap_or_default().lines().map(|l| l.split('|').next().unwrap_or("").trim()).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect() };
            json!({ "ops": names("ops.txt"), "banned": names("banned-players.txt"), "whitelist": names("white-list.txt"), "seen": [] })
        }
        Edition::Bedrock => {
            let ops = crate::ops::operators(dir, &notes);
            json!({
                "ops": ops.iter().map(|(n, _)| n).collect::<Vec<_>>(),
                "op_ids": ops.iter().map(|(_, i)| i).collect::<Vec<_>>(),
                "banned": [],
                "whitelist": read_names("allowlist.json", "name"),
                "seen": crate::ops::seen(&notes).into_keys().collect::<Vec<_>>(),
            })
        }
    }
    }).await?;
    Ok(Json(out))
}

pub async fn get_properties(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let props = st.jail(&st.server(&id)?).sync(|dir| read_properties(&dir.join("server.properties"))).await?;
    Ok(Json(json!({ "properties": props })))
}

#[derive(Deserialize)]
pub struct PropsBody {
    properties: Vec<(String, String)>,
}

pub async fn put_properties(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(b): Json<PropsBody>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    if matches!(cfg.edition, Edition::Bot | Edition::Game) {
        return Err(AppError::bad("This type has no server.properties"));
    }
    let mut pairs: Vec<(String, String)> = Vec::new();
    for (k, v) in &b.properties {
        if k.is_empty() || k.contains(['=', '\n', '\r']) || v.contains(['\n', '\r']) {
            return Err(AppError::bad(format!("'{k}' isn't a valid setting")));
        }
        if k == "server-port" {
            continue; // The panel's port setting decides this.
        }
        pairs.push((k.clone(), v.clone()));
    }
    st.jail(&cfg)
        .sync(move |dir| {
            let pairs: Vec<(&str, String)> = pairs.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
            set_properties(&dir.join("server.properties"), &pairs)
        })
        .await??;
    Ok(Json(json!({ "ok": true })))
}

pub async fn flavors(State(st): State<AppState>, _user: AuthUser) -> Json<Value> {
    let (hidden, bots) = st.store.read(|d| (d.settings.hidden_types.clone(), d.settings.bots_enabled));
    let not_here: Vec<&str> = crate::flavors::BEDROCK.iter().map(|f| f.id).filter(|f| !crate::flavors::runs_on(f, crate::docker::ARCH)).collect();
    Json(json!({ "java": crate::flavors::JAVA, "bedrock": crate::flavors::BEDROCK, "bot": crate::bots::LANGUAGES, "hidden": hidden, "bots_enabled": bots, "not_here": not_here,
        "emulated": crate::flavors::BEDROCK.iter().map(|f| f.id).filter(|f| crate::flavors::emulated(f, crate::docker::ARCH)).collect::<Vec<_>>(), "big_pages": crate::flavors::big_pages().then_some(crate::flavors::BIG_PAGES),
        "bot_examples": crate::bots::LANGUAGES.iter().filter(|l| crate::bots::has_starter(l.id)).map(|l| l.id).collect::<Vec<_>>(), "behind_velocity": crate::flavors::JAVA.iter().filter(|f| crate::velocity::can_be_behind(f.id)).map(|f| f.id).collect::<Vec<_>>() }))
}

pub async fn versions(State(st): State<AppState>, _user: AuthUser, Path(flavor): Path<String>) -> ApiResult<Json<Value>> {
    let v = install::versions(&st.http, &flavor).await.map_err(|e| AppError::bad(format!("Couldn't load versions: {e}")))?;
    Ok(Json(json!({ "versions": v })))
}

pub async fn system(State(st): State<AppState>, user: AuthUser) -> Json<Value> {
    let (cpu, used, total) = st.host_stats();
    let mine: Vec<ServerConfig> = st.store.read(|d| d.servers.iter().filter(|s| crate::auth::may_open(&user.0, s)).cloned().collect());
    let running = mine.iter().filter(|s| st.manager.get(s).status() == Status::Running).count();
    let mut v = json!({ "version": env!("CARGO_PKG_VERSION"), "arch": crate::docker::ARCH, "servers": mine.len(), "running": running });
    st.store.read(|d| {
        let s = &d.settings;
        v["user_ports"] = json!([s.user_ports.0, s.user_ports.1]);
        v["may_create"] = json!(user.is_admin() || s.user_create);
        v["computer"] = json!(d.computer);
        let own = crate::limits::own_days(d, &user.0);
        v["renewals"] = json!({ "days": own.unwrap_or(s.renew_days), "sizes": (s.renew_auto && own.is_none()).then_some(s.renew_sizes), "action": s.expired_action, "delete_after_days": s.delete_after_days });
        if !user.is_admin() {
            v["limits"] = json!({ "max": crate::limits::allowed(d, &user.0), "used": crate::limits::used(d, &user.0.id, None) });
        }
    });
    // How busy the computer is and what's wrong with it is for admins.
    if user.is_admin() {
        v["cpu"] = json!(cpu);
        v["memory_used"] = json!(used);
        v["memory_total"] = json!(total);
        match crate::docker::host().await {
            Ok(h) => v["docker"] = json!(h),
            Err(e) => v["docker_error"] = json!(e.to_string()),
        }
        let given = st.store.read(|d| d.servers.iter().fold((0u64, 0u64, 0u64), |a, s| (a.0 + s.memory_mb as u64, a.1 + s.cpu as u64, a.2 + s.disk_mb as u64)));
        v["given"] = json!({ "memory_mb": given.0, "cpu": given.1, "disk_mb": given.2 });
        if let Some((all, free)) = crate::disks::space(&st.data_dir) {
            v["disk"] = json!({ "total": all, "free": free, "strict": crate::disks::strict(), "why_not": crate::disks::why_not() });
        }
        // A panel from before there were disk limits starts without one, until the owner picks it.
        v["no_disk_limit"] = json!(st.store.read(|d| d.settings.max_disk_mb == 0 && (d.settings.register_on || d.users.iter().any(|u| u.role != crate::store::Role::Admin && u.max_disk_mb.is_none()))));
        v["waiting"] = json!(st.store.read(|d| d.users.iter().filter(|u| u.waiting).count()));
        v["plan_requests"] = json!(st.store.read(|d| d.users.iter().filter(|u| !u.waiting && u.plan_request.is_some()).count()));
        v["busy"] = crate::idle::busy(&st);
    }
    Json(v)
}

/// Look of the panel; public so the sign-in page can use it too.
pub async fn appearance(State(st): State<AppState>) -> Json<Value> {
    let s = st.store.read(|d| d.settings.clone());
    let mut v = look(&s);
    if s.register_on {
        v["register"]["plans"] = st.store.read(crate::hosting::offer);
    }
    Json(v)
}

/// Themes the panel comes with. "auto" follows the visitor's own light or dark setting.
pub const THEMES: &[&str] = &["midnight", "slate", "forest", "grape", "amoled", "light", "sand", "auto"];

fn look(s: &Settings) -> Value {
    json!({
        "panel_name": s.panel_name, "theme": s.theme, "accent": s.accent, "corners": s.corners, "announcement": s.announcement,
        "login_message": s.login_message, "footer_text": s.footer_text, "custom_css": s.custom_css, "icon": s.icon, "icon_stamp": s.icon_stamp,
        "version": env!("CARGO_PKG_VERSION"), "company_name": s.company_name, "support_contact": s.support_contact, "register": crate::register::look(s),
    })
}

fn settings_json(s: &Settings) -> Value {
    json!({
        "panel_name": s.panel_name, "theme": s.theme, "accent": s.accent, "themes": THEMES,
        "corners": s.corners, "announcement": s.announcement, "login_message": s.login_message, "footer_text": s.footer_text, "custom_css": s.custom_css, "icon": s.icon,
        "user_create": s.user_create, "max_servers": s.max_servers, "max_memory_mb": s.max_memory_mb, "max_cpu": s.max_cpu, "max_disk_mb": s.max_disk_mb, "limits_auto": s.limits_auto, "auto_users": s.auto_users,
        "renew_days": s.renew_days, "renew_auto": s.renew_auto, "renew_sizes": s.renew_sizes, "expired_action": s.expired_action, "delete_after_days": s.delete_after_days, "user_ports": [s.user_ports.0, s.user_ports.1],
        "company_name": s.company_name, "support_contact": s.support_contact, "require_2fa": s.require_2fa, "email_domains": s.email_domains,
        "default_plan": s.default_plan, "idle_minutes": s.idle_minutes, "idle_admins": s.idle_admins, "auto_ban": s.auto_ban, "auto_ban_tries": s.auto_ban_tries, "auto_ban_minutes": s.auto_ban_minutes, "busy_hours": s.busy_hours,
        "register_on": s.register_on, "register_approve": s.register_approve, "register_gmail_only": s.register_gmail_only, "register_max": s.register_max,
        "bots_enabled": s.bots_enabled, "hidden_types": s.hidden_types, "stores": s.stores,
        "default_memory_mb": s.default_memory_mb, "max_backups": s.max_backups,
        "bedrock_catalog": s.bedrock_catalog,
        "curseforge_key_set": !s.curseforge_api_key.trim().is_empty() || std::env::var("CURSEFORGE_API_KEY").map(|k| !k.trim().is_empty()).unwrap_or(false),
        "curseforge_key_from_env": s.curseforge_api_key.trim().is_empty() && std::env::var("CURSEFORGE_API_KEY").map(|k| !k.trim().is_empty()).unwrap_or(false),
        "curseforge_proxy": s.curseforge_proxy, "curseforge_proxy_default": crate::store::default_cf_proxy(),
    })
}

pub async fn get_settings(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    Ok(Json(settings_json(&st.store.read(|d| d.settings.clone()))))
}

#[derive(Deserialize)]
pub struct SettingsBody {
    bedrock_catalog: Option<Vec<CatalogEntry>>,
    /// A new key; an empty string removes the saved key.
    curseforge_api_key: Option<String>,
    curseforge_proxy: Option<String>,
    panel_name: Option<String>,
    theme: Option<String>,
    accent: Option<String>,
    default_memory_mb: Option<u32>,
    max_backups: Option<u32>,
    corners: Option<String>,
    announcement: Option<String>,
    login_message: Option<String>,
    footer_text: Option<String>,
    custom_css: Option<String>,
    user_create: Option<bool>,
    max_servers: Option<u32>,
    max_memory_mb: Option<u32>,
    max_cpu: Option<u32>,
    max_disk_mb: Option<u32>,
    limits_auto: Option<bool>,
    auto_users: Option<u32>,
    renew_days: Option<u32>,
    renew_auto: Option<bool>,
    renew_sizes: Option<[u32; 3]>,
    expired_action: Option<String>,
    delete_after_days: Option<u32>,
    user_ports: Option<(u16, u16)>,
    company_name: Option<String>,
    support_contact: Option<String>,
    require_2fa: Option<bool>,
    email_domains: Option<Vec<String>>,
    default_plan: Option<String>,
    idle_minutes: Option<u32>,
    idle_admins: Option<bool>,
    auto_ban: Option<bool>,
    auto_ban_tries: Option<u32>,
    auto_ban_minutes: Option<u32>,
    busy_hours: Option<u32>,
    register_on: Option<bool>,
    register_approve: Option<bool>,
    register_gmail_only: Option<bool>,
    register_max: Option<u32>,
}

pub async fn put_settings(State(st): State<AppState>, user: AuthUser, Json(b): Json<SettingsBody>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    if let Some(k) = &b.curseforge_api_key {
        if k.len() > 200 || k.chars().any(|c| c.is_control()) {
            return Err(AppError::bad("That doesn't look like a CurseForge API key"));
        }
    }
    if let Some(p) = &b.curseforge_proxy {
        let p = p.trim();
        if !p.is_empty() && (!(p.starts_with("https://") || p.starts_with("http://")) || p.len() > 200 || p.contains(char::is_whitespace)) {
            return Err(AppError::bad("Write the proxy as a web address, like https://cfproxy.fly.dev"));
        }
    }
    if let Some(n) = &b.panel_name {
        if n.trim().is_empty() || n.chars().count() > 40 {
            return Err(AppError::bad("The panel name needs 1 to 40 characters"));
        }
    }
    if let Some(t) = &b.theme {
        if !THEMES.contains(&t.as_str()) {
            return Err(AppError::bad("Pick a theme from the list"));
        }
    }
    if let Some(a) = &b.accent {
        if !(a.len() == 7 && a.starts_with('#') && a[1..].chars().all(|c| c.is_ascii_hexdigit())) {
            return Err(AppError::bad("Pick the accent colour as #rrggbb"));
        }
    }
    if let Some(m) = b.default_memory_mb {
        if !(512..=MAX_MEMORY).contains(&m) {
            return Err(AppError::bad("Default memory is 512 MB or more"));
        }
    }
    if b.max_backups.map(|m| m > 1000).unwrap_or(false) {
        return Err(AppError::bad("Keep at most 1000 backups, or 0 to keep them all"));
    }
    if b.corners.as_deref().map(|c| !["round", "soft", "square"].contains(&c)).unwrap_or(false) {
        return Err(AppError::bad("Corners are round, soft or square"));
    }
    for (what, t, max) in [("announcement", &b.announcement, 500), ("sign-in message", &b.login_message, 1000), ("footer text", &b.footer_text, 300), ("company name", &b.company_name, 80), ("support contact", &b.support_contact, 200), ("custom CSS", &b.custom_css, 50_000)] {
        if t.as_ref().map(|t| t.chars().count() > max).unwrap_or(false) {
            return Err(AppError::bad(format!("The {what} can be {max} characters at most")));
        }
    }
    if b.expired_action.as_deref().map(|a| a != "keep" && a != "delete").unwrap_or(false) {
        return Err(AppError::bad("Servers that weren't renewed are kept or deleted"));
    }
    if b.renew_days.map(|n| n > 3650).unwrap_or(false) || b.delete_after_days.map(|n| n > 3650).unwrap_or(false) {
        return Err(AppError::bad("Pick 0 to 3650 days"));
    }
    if b.max_servers.map(|n| n > 10_000).unwrap_or(false) || b.max_memory_mb.map(|n| n > MAX_MEMORY).unwrap_or(false) || b.max_cpu.map(|n| n > 100_000).unwrap_or(false) {
        return Err(AppError::bad("That limit is too big"));
    }
    if let Some(mb) = b.max_disk_mb {
        check_disk(mb)?;
    }
    if b.auto_users.map(|n| !(1..=1000).contains(&n)).unwrap_or(false) {
        return Err(AppError::bad("Pick 1 to 1000 users"));
    }
    if b.register_max.map(|n| !(1..=10_000).contains(&n)).unwrap_or(false) {
        return Err(AppError::bad("Pick 1 to 10000 users"));
    }
    if b.renew_sizes.iter().flatten().any(|n| *n > 3650) {
        return Err(AppError::bad("Pick 0 to 3650 days"));
    }
    if b.user_ports.map(|(a, z)| a < 1024 || a >= z).unwrap_or(false) {
        return Err(AppError::bad("The port range starts at 1024 or higher, and ends higher than it starts"));
    }
    if b.default_plan.as_deref().is_some_and(|p| !p.is_empty() && st.store.read(|d| d.plan(p).is_none())) {
        return Err(AppError::bad("Pick a plan from the list"));
    }
    if b.idle_minutes.is_some_and(|n| !crate::hosting::idle_ok(n)) {
        return Err(AppError::bad("Pick 5 to 10080 minutes, or 0 for never"));
    }
    if b.auto_ban_tries.is_some_and(|n| !(3..=1000).contains(&n)) || b.auto_ban_minutes.is_some_and(|n| !(1..=43_200).contains(&n)) || b.busy_hours.is_some_and(|n| n > 720) {
        return Err(AppError::bad("Auto ban takes 3 to 1000 wrong passwords and 1 to 43200 minutes, and a warning comes after up to 720 hours"));
    }
    let email_domains = b.email_domains.as_deref().map(crate::register::clean_domains).transpose()?;
    // Whoever turns this on shows that it works first, with their own phone and this computer's clock.
    if b.require_2fa == Some(true) && !st.store.read(|d| d.settings.require_2fa) && user.0.totp_secret.is_none() {
        return Err(AppError::bad("Turn on two-factor sign-in for yourself first, in My account. Then you can ask it of everyone."));
    }
    for c in b.bedrock_catalog.iter().flatten() {
        let ok = c.repo.split('/').count() == 2 && c.repo.chars().all(|ch| ch.is_ascii_alphanumeric() || "-_./".contains(ch)) && !c.repo.contains("..");
        if !ok || c.name.trim().is_empty() {
            return Err(AppError::bad(format!("'{}' needs a name and a GitHub repo written as owner/repo", c.name)));
        }
    }
    st.store.write(|d| {
        if let Some(c) = b.bedrock_catalog {
            d.settings.bedrock_catalog = c;
        }
        if let Some(k) = b.curseforge_api_key {
            d.settings.curseforge_api_key = k.trim().to_string();
        }
        if let Some(p) = b.curseforge_proxy {
            d.settings.curseforge_proxy = p.trim().trim_end_matches('/').to_string();
        }
        if let Some(n) = b.panel_name {
            d.settings.panel_name = n.trim().to_string();
        }
        if let Some(t) = b.theme {
            d.settings.theme = t;
        }
        if let Some(a) = b.accent {
            d.settings.accent = a.to_lowercase();
        }
        if let Some(m) = b.default_memory_mb {
            d.settings.default_memory_mb = m;
        }
        if let Some(m) = b.max_backups {
            d.settings.max_backups = m;
        }
        // Without Auto ban nobody stays blocked by it.
        if b.auto_ban == Some(false) {
            d.blocks.clear();
        }
        let s = &mut d.settings;
        for (to, new) in [(&mut s.corners, b.corners), (&mut s.announcement, b.announcement), (&mut s.login_message, b.login_message), (&mut s.footer_text, b.footer_text), (&mut s.company_name, b.company_name), (&mut s.support_contact, b.support_contact), (&mut s.custom_css, b.custom_css)] {
            if let Some(v) = new {
                *to = v.trim().to_string();
            }
        }
        if b.delete_after_days.map(|n| n < s.delete_after_days).unwrap_or(false) {
            s.delete_since = chrono::Utc::now().timestamp();
        }
        for (to, new) in [(&mut s.max_servers, b.max_servers), (&mut s.max_memory_mb, b.max_memory_mb), (&mut s.max_cpu, b.max_cpu), (&mut s.max_disk_mb, b.max_disk_mb), (&mut s.auto_users, b.auto_users), (&mut s.renew_days, b.renew_days), (&mut s.delete_after_days, b.delete_after_days)] {
            if let Some(v) = new {
                *to = v;
            }
        }
        if let Some(v) = b.renew_auto {
            s.renew_auto = v;
        }
        if let Some(v) = b.renew_sizes {
            s.renew_sizes = v;
        }
        if let Some(v) = b.limits_auto {
            if v && !s.limits_auto {
                s.auto_for.clear();
            }
            s.limits_auto = v;
        }
        if let Some(v) = b.user_create {
            s.user_create = v;
        }
        for (to, new) in [(&mut s.register_on, b.register_on), (&mut s.register_approve, b.register_approve), (&mut s.register_gmail_only, b.register_gmail_only), (&mut s.require_2fa, b.require_2fa), (&mut s.auto_ban, b.auto_ban), (&mut s.idle_admins, b.idle_admins)] {
            if let Some(v) = new {
                *to = v;
            }
        }
        for (to, new) in [(&mut s.idle_minutes, b.idle_minutes), (&mut s.auto_ban_tries, b.auto_ban_tries), (&mut s.auto_ban_minutes, b.auto_ban_minutes), (&mut s.busy_hours, b.busy_hours)] {
            if let Some(v) = new {
                *to = v;
            }
        }
        if let Some(v) = b.default_plan {
            s.default_plan = v;
        }
        if let Some(v) = email_domains {
            s.email_domains = v;
        }
        if let Some(v) = b.register_max {
            s.register_max = v;
        }
        if let Some(v) = b.user_ports {
            s.user_ports = v;
        }
        if let Some(a) = b.expired_action {
            if a == "delete" && s.expired_action != "delete" {
                // Servers that stopped long ago get the full time from now on, not a surprise.
                s.delete_since = chrono::Utc::now().timestamp();
            }
            s.expired_action = a;
        }
    })?;
    // Auto limits, and disks for servers that had no limit yet.
    crate::limits::see_computer(&st).await;
    Ok(Json(settings_json(&st.store.read(|d| d.settings.clone()))))
}

// ---------- metrics ----------

#[derive(Deserialize)]
pub struct MetricsQuery {
    #[serde(default)]
    hours: Option<u32>,
}

pub async fn metrics(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, axum::extract::Query(q): axum::extract::Query<MetricsQuery>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    st.server(&id)?;
    let since = chrono::Utc::now().timestamp() - q.hours.unwrap_or(1).clamp(1, 24) as i64 * 3600;
    let samples: Vec<crate::background::Sample> = st.metrics.lock().unwrap().get(&id).map(|v| v.iter().filter(|s| s.t >= since).copied().collect()).unwrap_or_default();
    Ok(Json(json!({ "samples": samples, "every": crate::background::SAMPLE_EVERY.as_secs() })))
}

// ---------- schedules ----------

#[derive(Deserialize)]
pub struct ScheduleBody {
    name: String,
    action: String,
    #[serde(default)]
    command: String,
    every: u32,
    unit: String,
    #[serde(default = "yes")]
    enabled: bool,
    /// First run as unix time; empty means one interval from now.
    #[serde(default)]
    first_run: Option<i64>,
    #[serde(default)]
    once: bool,
    #[serde(default)]
    warn: bool,
}

fn yes() -> bool {
    true
}

fn check_schedule(b: &ScheduleBody) -> ApiResult<()> {
    if b.name.trim().is_empty() || b.name.len() > 60 {
        return Err(AppError::bad("Give the schedule a name of up to 60 characters"));
    }
    if !["start", "stop", "restart", "command", "backup"].contains(&b.action.as_str()) {
        return Err(AppError::bad("Pick what the schedule does"));
    }
    if b.action == "command" && b.command.trim().is_empty() {
        return Err(AppError::bad("Write the command to send"));
    }
    if !["minutes", "hours", "days"].contains(&b.unit.as_str()) || b.every == 0 || b.every > 10000 {
        return Err(AppError::bad("Pick how often it runs"));
    }
    if b.unit == "minutes" && b.every < 1 {
        return Err(AppError::bad("Schedules run at most once a minute"));
    }
    Ok(())
}

pub async fn list_schedules(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    Ok(Json(json!({ "schedules": st.server(&id)?.schedules })))
}

pub async fn create_schedule(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(b): Json<ScheduleBody>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    check_schedule(&b)?;
    let mut job = crate::store::Schedule {
        id: uuid::Uuid::new_v4().to_string(),
        name: b.name.trim().to_string(),
        action: b.action,
        command: b.command.trim().to_string(),
        every: b.every,
        unit: b.unit,
        enabled: b.enabled,
        next_run: 0,
        last_run: None,
        once: b.once,
        warn: b.warn,
    };
    let now = chrono::Utc::now().timestamp();
    job.next_run = b.first_run.filter(|t| *t > now).unwrap_or(now + job.interval_secs());
    let saved = job.clone();
    st.store.write(|d| -> ApiResult<()> {
        let s = d.servers.iter_mut().find(|s| s.id == id).ok_or_else(|| AppError::not_found("No such server"))?;
        if s.schedules.len() >= 50 {
            return Err(AppError::bad("A server can have up to 50 schedules"));
        }
        s.schedules.push(job);
        Ok(())
    })??;
    Ok(Json(json!(saved)))
}

pub async fn update_schedule(State(st): State<AppState>, user: AuthUser, Path((id, sid)): Path<(String, String)>, Json(b): Json<ScheduleBody>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    check_schedule(&b)?;
    let now = chrono::Utc::now().timestamp();
    let job = st.store.write(|d| -> ApiResult<crate::store::Schedule> {
        let s = d.servers.iter_mut().find(|s| s.id == id).ok_or_else(|| AppError::not_found("No such server"))?;
        let j = s.schedules.iter_mut().find(|j| j.id == sid).ok_or_else(|| AppError::not_found("No such schedule"))?;
        let timing_changed = j.every != b.every || j.unit != b.unit || (b.enabled && !j.enabled) || j.once != b.once;
        j.once = b.once;
        j.warn = b.warn;
        j.name = b.name.trim().to_string();
        j.action = b.action.clone();
        j.command = b.command.trim().to_string();
        j.every = b.every;
        j.unit = b.unit.clone();
        j.enabled = b.enabled;
        if let Some(t) = b.first_run.filter(|t| *t > now) {
            j.next_run = t;
        } else if timing_changed || j.next_run < now {
            j.next_run = now + j.interval_secs();
        }
        Ok(j.clone())
    })??;
    Ok(Json(json!(job)))
}

pub async fn delete_schedule(State(st): State<AppState>, user: AuthUser, Path((id, sid)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    st.store.write(|d| {
        if let Some(s) = d.servers.iter_mut().find(|s| s.id == id) {
            s.schedules.retain(|j| j.id != sid);
        }
    })?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn run_schedule(State(st): State<AppState>, user: AuthUser, Path((id, sid)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let job = st.server(&id)?.schedules.into_iter().find(|j| j.id == sid).ok_or_else(|| AppError::not_found("No such schedule"))?;
    let st2 = st.clone();
    tokio::spawn(async move { crate::background::run_job(&st2, &id, &job).await });
    Ok(Json(json!({ "ok": true })))
}

// ---------- public status page ----------

/// Servers marked "show on public status page". Open to anyone; shows no player names.
pub async fn public_status(State(st): State<AppState>) -> Json<Value> {
    let name = st.store.read(|d| d.settings.panel_name.clone());
    let servers: Vec<Value> = st
        .store
        .read(|d| d.servers.clone())
        .iter()
        .filter(|s| s.show_on_status)
        .map(|s| {
            let rt = st.manager.get(s);
            let max = crate::runtime::max_players(&st, s);
            json!({ "name": s.name, "edition": s.edition, "version": s.version, "status": rt.status(), "players": rt.players.lock().unwrap().len(), "max_players": max, "port": s.port })
        })
        .collect();
    Json(json!({ "panel_name": name, "servers": servers }))
}

/// HTTPS certificate: which one is used.
pub async fn get_https(user: AuthUser) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    Ok(Json(match crate::tls::get() {
        Some(t) => {
            let mut v = t.info();
            v["enabled"] = json!(true);
            v
        }
        None => json!({ "enabled": false, "wanted": crate::tls::wanted() }),
    }))
}

/// Use the admin's own certificate and key (PEM files). Used at once, no restart.
pub async fn put_https(user: AuthUser, mut mp: axum::extract::Multipart) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let tls = crate::tls::get().ok_or_else(|| AppError::bad("HTTPS is turned off (RPP_HTTPS=off)"))?;
    let (mut cert, mut key) = (None, None);
    while let Some(field) = mp.next_field().await.map_err(|e| AppError::bad(e.to_string()))? {
        let name = field.name().unwrap_or_default().to_string();
        let bytes = field.bytes().await.map_err(|e| AppError::bad(e.to_string()))?;
        if bytes.len() > 1_000_000 {
            return Err(AppError::bad("That file is too big for a certificate"));
        }
        match name.as_str() {
            "cert" => cert = Some(bytes),
            "key" => key = Some(bytes),
            _ => {}
        }
    }
    let (Some(cert), Some(key)) = (cert, key) else { return Err(AppError::bad("Pick both the certificate file and the key file")) };
    tls.install(&cert, &key).map_err(|e| AppError::bad(e.to_string()))?;
    let mut v = tls.info();
    v["enabled"] = json!(true);
    Ok(Json(v))
}

/// Go back to a new self-signed certificate.
pub async fn reset_https(user: AuthUser) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let tls = crate::tls::get().ok_or_else(|| AppError::bad("HTTPS is turned off (RPP_HTTPS=off)"))?;
    tls.reset().map_err(|e| AppError::bad(e.to_string()))?;
    let mut v = tls.info();
    v["enabled"] = json!(true);
    Ok(Json(v))
}

// ---- Webhooks ----

#[derive(Deserialize)]
pub struct WebhookBody {
    #[serde(default)]
    name: String,
    url: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    events: Vec<String>,
    #[serde(default)]
    servers: Vec<String>,
    #[serde(default = "yes_default")]
    enabled: bool,
}

fn yes_default() -> bool {
    true
}

fn check_webhook(b: &WebhookBody) -> ApiResult<crate::store::Webhook> {
    let url = b.url.trim();
    let parsed = reqwest::Url::parse(url).map_err(|_| AppError::bad("Paste the full webhook address, starting with https://"))?;
    if !matches!(parsed.scheme(), "https" | "http") || parsed.host_str().is_none() {
        return Err(AppError::bad("The webhook address must start with https:// or http://"));
    }
    let events: Vec<String> = b.events.iter().filter(|e| crate::events::KINDS.iter().any(|(k, _)| k == e)).cloned().collect();
    if events.is_empty() {
        return Err(AppError::bad("Pick at least one event"));
    }
    let kind = if b.kind == "discord" || (b.kind.is_empty() && parsed.host_str().map(|h| h.ends_with("discord.com") || h.ends_with("discordapp.com")).unwrap_or(false)) { "discord" } else { "json" };
    let name = if b.name.trim().is_empty() { parsed.host_str().unwrap_or("Webhook").to_string() } else { b.name.trim().chars().take(60).collect() };
    Ok(crate::store::Webhook { id: uuid::Uuid::new_v4().to_string(), name, url: url.to_string(), kind: kind.into(), events, servers: b.servers.clone(), enabled: b.enabled })
}

/// Webhook addresses hold a secret, so only the start of one is shown again.
fn webhook_json(h: &crate::store::Webhook) -> Value {
    let shown = match reqwest::Url::parse(&h.url) {
        Ok(u) => format!("{}://{}{}", u.scheme(), u.host_str().unwrap_or(""), if u.path().len() > 1 { "/…" } else { "" }),
        Err(_) => "…".into(),
    };
    json!({ "id": h.id, "name": h.name, "url": shown, "kind": h.kind, "events": h.events, "servers": h.servers, "enabled": h.enabled })
}

pub async fn list_webhooks(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let hooks = st.store.read(|d| d.settings.webhooks.clone());
    Ok(Json(json!({
        "webhooks": hooks.iter().map(webhook_json).collect::<Vec<_>>(),
        "events": crate::events::KINDS.iter().map(|(k, n)| json!({ "id": k, "name": n })).collect::<Vec<_>>(),
    })))
}

pub async fn add_webhook(State(st): State<AppState>, user: AuthUser, Json(b): Json<WebhookBody>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let h = check_webhook(&b)?;
    st.store.write(|d| -> ApiResult<()> {
        if d.settings.webhooks.len() >= 50 {
            return Err(AppError::bad("That's the most webhooks the panel keeps"));
        }
        d.settings.webhooks.push(h.clone());
        Ok(())
    })??;
    Ok(Json(webhook_json(&h)))
}

#[derive(Deserialize)]
pub struct WebhookPatch {
    name: Option<String>,
    url: Option<String>,
    kind: Option<String>,
    events: Option<Vec<String>>,
    servers: Option<Vec<String>>,
    enabled: Option<bool>,
}

pub async fn update_webhook(State(st): State<AppState>, user: AuthUser, Path(wid): Path<String>, Json(p): Json<WebhookPatch>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let old = st.store.read(|d| d.settings.webhooks.iter().find(|h| h.id == wid).cloned()).ok_or_else(|| AppError::not_found("No such webhook"))?;
    let body = WebhookBody {
        name: p.name.unwrap_or(old.name.clone()),
        url: p.url.filter(|u| !u.trim().is_empty()).unwrap_or(old.url.clone()),
        kind: p.kind.unwrap_or(old.kind.clone()),
        events: p.events.unwrap_or(old.events.clone()),
        servers: p.servers.unwrap_or(old.servers.clone()),
        enabled: p.enabled.unwrap_or(old.enabled),
    };
    let mut h = check_webhook(&body)?;
    h.id = wid.clone();
    st.store.write(|d| {
        if let Some(x) = d.settings.webhooks.iter_mut().find(|x| x.id == wid) {
            *x = h.clone();
        }
    })?;
    Ok(Json(webhook_json(&h)))
}

pub async fn delete_webhook(State(st): State<AppState>, user: AuthUser, Path(wid): Path<String>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    st.store.write(|d| d.settings.webhooks.retain(|h| h.id != wid))?;
    Ok(Json(json!({ "ok": true })))
}

/// Send a test message, and say what the other side answered.
pub async fn test_webhook(State(st): State<AppState>, user: AuthUser, Path(wid): Path<String>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let h = st.store.read(|d| d.settings.webhooks.iter().find(|h| h.id == wid).cloned()).ok_or_else(|| AppError::not_found("No such webhook"))?;
    let ev = crate::events::Event { kind: "start", server_id: String::new(), server_name: "Test".into(), text: "This is a test from Rusty Panel Pro. Webhooks work!".into() };
    let panel = st.store.read(|d| d.settings.panel_name.clone());
    crate::events::send(&st.http, &h, &ev, &panel).await.map_err(|e| AppError::bad(format!("The webhook didn't take it: {e}")))?;
    Ok(Json(json!({ "ok": true })))
}

// ---- Audit log ----

pub async fn audit_log(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    Ok(Json(json!({ "entries": crate::events::read_audit(&st, 500) })))
}

// ---- Import and clone ----

/// Does this folder look like a Minecraft server? Returns the edition.
fn looks_like_server(dir: &std::path::Path) -> Option<Edition> {
    if dir.join("bedrock_server").exists() || dir.join("bedrock_server.exe").exists() {
        return Some(Edition::Bedrock);
    }
    let has_jar = std::fs::read_dir(dir).ok()?.filter_map(|e| e.ok()).any(|e| e.path().extension().map(|x| x == "jar").unwrap_or(false));
    (has_jar || dir.join("server.properties").exists() || dir.join("libraries").is_dir()).then_some(Edition::Java)
}

/// Unpack an imported server's zip in its folder, and get its files ready. Runs as the server's user.
/// Returns its edition and notes for the console.
fn unpack_import(zip: std::fs::File, dir: &std::path::Path, edition: Option<Edition>, flavor: &str, most: u64) -> ApiResult<(Edition, Vec<String>)> {
    crate::backups::unzip_into(zip, dir, most).map_err(|e| AppError::bad(format!("That isn't a zip of a server folder ({e})")))?;
    // If the zip holds one folder with everything in it, use what's inside that folder.
    let top: Vec<_> = std::fs::read_dir(dir)?.filter_map(|e| e.ok()).collect();
    if top.len() == 1 && top[0].path().is_dir() && looks_like_server(dir).is_none() {
        let inner = dir.join(".import");
        std::fs::rename(top[0].path(), &inner)?;
        for e in std::fs::read_dir(&inner)?.flatten() {
            std::fs::rename(e.path(), dir.join(e.file_name()))?;
        }
        std::fs::remove_dir(&inner)?;
    }
    let edition = edition.or_else(|| looks_like_server(dir)).unwrap_or(Edition::Java);
    let mut notes = Vec::new();
    if edition == Edition::Bedrock {
        if !dir.join("bedrock_server").exists() {
            return Err(AppError::bad("That has no bedrock_server in it. Import the folder of a Bedrock Dedicated Server (Linux version)."));
        }
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join("bedrock_server"), std::fs::Permissions::from_mode(0o755))?;
    } else if flavor == "custom" && !dir.join("server.jar").exists() {
        // Use the biggest jar at the top as server.jar.
        let jar = std::fs::read_dir(dir)?.filter_map(|e| e.ok()).filter(|e| e.path().extension().map(|x| x == "jar").unwrap_or(false)).max_by_key(|e| e.metadata().map(|m| m.len()).unwrap_or(0));
        match jar {
            Some(j) => {
                std::fs::rename(j.path(), dir.join("server.jar"))?;
                notes.push(format!("Renamed {} to server.jar.", j.file_name().to_string_lossy()));
            }
            None if dir.join("libraries").is_dir() => notes.push("No server jar found. If this is a Forge or NeoForge server, import it again and pick that type.".into()),
            None => notes.push("No server jar found. Upload one as server.jar in Files.".into()),
        }
    }
    Ok((edition, notes))
}

/// Set the ports in a copied or imported server's own settings.
fn write_ports(cfg: &ServerConfig, dir: &std::path::Path) -> ApiResult<()> {
    let p = dir.join("server.properties");
    match cfg.edition {
        Edition::Java if !matches!(cfg.flavor.as_str(), "velocity" | "waterdogpe" | "pumpkin") => set_properties(&p, &[("server-port", cfg.port.to_string())])?,
        Edition::Bedrock => set_properties(&p, &[("server-port", cfg.port.to_string()), ("server-portv6", (cfg.port as u32 + 1).min(65535).to_string())])?,
        _ => {}
    }
    Ok(())
}

/// Import an existing server from a zip of its folder.
pub async fn import_server(State(st): State<AppState>, user: AuthUser, mut mp: axum::extract::Multipart) -> ApiResult<Json<Value>> {
    owner_for(&st, &user, "")?;
    let (mut f, admin) = (std::collections::HashMap::new(), user.is_admin());
    // The zip can't be bigger than the disk this user has left. Zips are smaller than what's in them.
    let mut room = st.store.read(|d| if admin { u64::MAX } else { match crate::limits::allowed(d, &user.0).disk_mb { 0 => u64::MAX, max => max.saturating_sub(crate::limits::used(d, &user.0.id, None).disk_mb) as u64 * 1024 * 1024 } });
    // An open file without a name: gone by itself, whatever happens next.
    let (mut zip, mut too_big) = (None, false);
    while let Some(mut field) = mp.next_field().await.map_err(|e| AppError::bad(e.to_string()))? {
        let what = field.name().unwrap_or_default().to_string();
        if what == "file" {
            use tokio::io::{AsyncSeekExt, AsyncWriteExt};
            let path = st.data_dir.join("tmp").join(uuid::Uuid::new_v4().to_string());
            let mut out = tokio::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path).await?;
            std::fs::remove_file(&path)?;
            while let Some(chunk) = field.chunk().await.map_err(|e| AppError::bad(e.to_string()))? {
                // The rest is still read, because a browser only shows the reason once it has sent everything.
                too_big = too_big || chunk.len() as u64 > room;
                if !too_big {
                    room -= chunk.len() as u64;
                    out.write_all(&chunk).await?;
                }
            }
            if too_big {
                return Err(AppError::bad("That zip is bigger than the disk this account has left"));
            }
            out.flush().await?;
            out.rewind().await?;
            zip = Some(out.into_std().await);
        } else {
            f.insert(what, field.text().await.unwrap_or_default());
        }
    }
    let get = |k: &str| f.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
    let zip = zip.ok_or_else(|| AppError::bad("Pick a zip of the server folder"))?;
    let edition = match get("edition").as_str() {
        "bedrock" => Some(Edition::Bedrock),
        "java" => Some(Edition::Java),
        _ => None,
    };
    let flavor = Some(get("flavor")).filter(|x| crate::flavors::get(x).is_some()).unwrap_or_else(|| "custom".into());
    let memory = get("memory_mb").parse().unwrap_or_else(|_| st.store.read(|d| d.settings.default_memory_mb)).clamp(512, MAX_MEMORY);
    let mut cfg = ServerConfig::new(check_name(&get("name"))?, edition.unwrap_or(Edition::Java), if edition == Some(Edition::Bedrock) { "bedrock".into() } else { flavor }, "imported".into(), 0, memory);
    cfg.owner = owner_for(&st, &user, &get("owner"))?;
    cfg.cpu = get("cpu").parse().unwrap_or(0).min(100_000);
    cfg.disk_mb = normal_disk(&st, &cfg, get("disk_mb").parse().ok())?;
    type_allowed(&st, cfg.edition, &cfg.flavor)?;
    pick_ports(&st, &mut cfg, get("port").parse().ok(), None, admin)?;
    register(&st, &mut cfg)?;
    let c = cfg.clone();
    let (found, notes) = fill(&st, &cfg, move |dir| unpack_import(zip, dir, edition, &c.flavor, if c.disk_mb == 0 { u64::MAX } else { c.disk_mb as u64 * 1024 * 1024 })).await?;
    if found != cfg.edition {
        // It turned out to be a Bedrock server, which has other ports.
        cfg.edition = found;
        cfg.flavor = "bedrock".into();
        cfg.bedrock_port = 0;
        let ports = type_allowed(&st, found, "bedrock").and_then(|()| pick_ports(&st, &mut cfg, None, None, admin));
        if let Err(e) = ports {
            let _ = erase(&st, &cfg, true).await;
            return Err(e);
        }
        st.store.write(|d| {
            if let Some(s) = d.servers.iter_mut().find(|s| s.id == cfg.id) {
                *s = cfg.clone();
            }
        })?;
    }
    let c = cfg.clone();
    fill(&st, &cfg, move |dir| write_ports(&c, dir)).await?;
    let rt = st.manager.get(&cfg);
    rt.push(format!("[Panel] Imported the server on port {}.", cfg.port));
    for n in notes {
        rt.push(format!("[Panel] {n}"));
    }
    Ok(Json(server_json(&st, &cfg)))
}

#[derive(Deserialize)]
pub struct CloneBody {
    #[serde(default)]
    name: String,
}

/// Copy a stopped server's files to a new server. The files of one server's user can't be read by
/// another's, so one side packs them and the other unpacks them, through a pipe.
async fn copy_files(st: &AppState, from: &ServerConfig, to: &ServerConfig, skip: &'static [&'static str]) -> ApiResult<u64> {
    let (out, input) = std::os::unix::net::UnixStream::pair()?;
    let pack = st.jail(from);
    let pack = pack.sync(move |dir| -> std::io::Result<u64> {
        let mut tar = tar::Builder::new(std::io::BufWriter::new(out));
        tar.follow_symlinks(false);
        let mut n = 0;
        let keep = |e: &walkdir::DirEntry| e.depth() != 1 || !skip.contains(&e.file_name().to_string_lossy().as_ref());
        for e in walkdir::WalkDir::new(dir).min_depth(1).into_iter().filter_entry(keep) {
            let e = e.map_err(std::io::Error::other)?;
            let rel = e.path().strip_prefix(dir).map_err(std::io::Error::other)?;
            if e.file_type().is_dir() {
                tar.append_dir(rel, e.path())?;
            } else if e.file_type().is_file() {
                tar.append_path_with_name(e.path(), rel)?;
                n += 1;
            }
        }
        std::io::Write::flush(&mut tar.into_inner()?)?;
        Ok(n)
    });
    let unpack = st.jail(to);
    let unpack = unpack.sync(move |dir| -> std::io::Result<()> {
        for e in tar::Archive::new(std::io::BufReader::new(input)).entries()? {
            e?.unpack_in(dir)?;
        }
        Ok(())
    });
    let (a, b) = tokio::join!(pack, unpack);
    b??;
    Ok(a??)
}

/// Make a copy of a stopped server, with its files, config and schedules, on a new port.
pub async fn clone_server(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(b): Json<CloneBody>) -> ApiResult<Json<Value>> {
    crate::backups::to_the_end(make_clone(st, user, id, b)).await?
}

async fn make_clone(st: AppState, user: AuthUser, id: String, b: CloneBody) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let src = st.server(&id)?;
    let admin = user.is_admin();
    type_allowed(&st, src.edition, &src.flavor)?;
    if st.manager.get(&src).status() != Status::Stopped {
        return Err(AppError::conflict("Stop the server before cloning it, so the copy has whole world files"));
    }
    let mut cfg = src.clone();
    cfg.id = uuid::Uuid::new_v4().to_string();
    // A user's copy counts for that user, also when the server was only shared with them.
    cfg.owner = owner_for(&st, &user, if admin { &src.owner } else { "" })?;
    cfg.name = if b.name.trim().is_empty() { format!("{} (copy)", src.name).chars().take(60).collect() } else { check_name(&b.name)? };
    (cfg.net, cfg.warned_for, cfg.version) = (0, 0, src.version.clone());
    cfg.net_addresses.clear();
    cfg.more_ports.clear();
    cfg.ports.clear();
    match cfg.edition {
        Edition::Bot if cfg.port > 0 => cfg.port = crate::ports::free(&st, cfg.port, 1, admin, &[])?,
        Edition::Bot => {}
        Edition::Game => {
            let g = crate::games::get(&cfg.flavor).ok_or_else(|| AppError::bad("The extension for this game isn't on the panel any more"))?;
            cfg.port = crate::ports::free(&st, g.ports[0].port, 1, admin, &[])?;
            for p in g.ports.iter().skip(1).filter(|p| !p.private) {
                let taken = crate::ports::of(&cfg);
                cfg.ports.insert(p.id.clone(), crate::ports::free(&st, p.port, 1, admin, &taken)?);
            }
        }
        _ => {
            cfg.bedrock_port = 0;
            pick_ports(&st, &mut cfg, None, None, admin)?;
        }
    }
    // Two bots with one token would answer everything twice, so the copy needs its own.
    for v in cfg.bot_env.iter_mut().filter(|v| v.secret) {
        v.value.clear();
    }
    if let Some(g) = crate::games::get(&cfg.flavor).filter(|_| cfg.edition == Edition::Game) {
        cfg.bot_env = crate::games::values(&g, &cfg.bot_env, &Default::default()).map_err(AppError::bad)?;
    }
    cfg.bot_stamp.clear();
    cfg.discord = None;
    if cfg.flavor == "velocity" {
        // A server can be behind one Velocity proxy only.
        cfg.proxy_servers.clear();
    }
    cfg.auto_start = false;
    cfg.created = chrono::Utc::now().timestamp();
    for j in cfg.schedules.iter_mut() {
        j.id = uuid::Uuid::new_v4().to_string();
    }
    register(&st, &mut cfg)?;
    let made = {
        let rt = st.manager.get(&cfg);
        crate::disks::ready(&st, &cfg, move |l| rt.push(l)).await
    };
    if let Err(e) = made {
        let _ = erase(&st, &cfg, true).await;
        return Err(AppError::from(e));
    }
    let n = match copy_files(&st, &src, &cfg, if cfg.edition == Edition::Bot { crate::bots::REBUILT } else { &[] }).await {
        Ok(n) => n,
        Err(e) => {
            let _ = erase(&st, &cfg, true).await;
            return Err(e);
        }
    };
    let c = cfg.clone();
    fill(&st, &cfg, move |dir| write_ports(&c, dir)).await?;
    let rt = st.manager.get(&cfg);
    if cfg.edition == Edition::Bot {
        rt.push(format!("[Panel] Copied {n} files from {}. Secret variables, like tokens, were left empty: fill them in, then press Start.", src.name));
    } else {
        rt.push(format!("[Panel] Copied {n} files from {} onto port {}.", src.name, cfg.port));
    }
    Ok(Json(server_json(&st, &cfg)))
}

// ---- Server types and the panel's look ----

#[derive(Deserialize)]
pub struct TypesBody {
    hidden: Option<Vec<String>>,
    bots_enabled: Option<bool>,
}

/// Take server types away, or put them back. Servers that exist already keep working.
pub async fn save_types(State(st): State<AppState>, user: AuthUser, Json(b): Json<TypesBody>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    if let Some(h) = &b.hidden {
        let known = |t: &String| crate::flavors::get(t).is_some() || crate::flavors::get_bedrock(t).is_some() || crate::bots::get(t).is_some();
        if h.len() > 200 || !h.iter().all(known) {
            return Err(AppError::bad("Pick server types from the list"));
        }
    }
    let s = st.store.write(|d| {
        if let Some(h) = b.hidden {
            d.settings.hidden_types = h;
        }
        if let Some(on) = b.bots_enabled {
            d.settings.bots_enabled = on;
        }
        d.settings.clone()
    })?;
    Ok(Json(json!({ "hidden": s.hidden_types, "bots_enabled": s.bots_enabled })))
}

/// The panel's icon: the owner's own, or the normal one.
pub async fn brand_icon(State(st): State<AppState>) -> Response {
    use axum::http::header;
    use axum::response::IntoResponse;
    let kind = st.store.read(|d| d.settings.icon.clone());
    let mime = match kind.as_str() {
        "png" => "image/png",
        "jpg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "",
    };
    let own = (!mime.is_empty()).then(|| std::fs::read(st.data_dir.join("branding").join(format!("icon.{kind}"))).ok()).flatten();
    match own {
        Some(b) => ([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "public, max-age=31536000"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff")], b).into_response(),
        None => ([(header::CONTENT_TYPE, "image/svg+xml"), (header::CACHE_CONTROL, "no-cache"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff")], include_str!("../web/logo.svg")).into_response(),
    }
}

/// What kind of picture this is, by its first bytes. SVG isn't taken: it can hold scripts.
fn picture(b: &[u8]) -> Option<&'static str> {
    match b {
        _ if b.starts_with(b"\x89PNG\r\n\x1a\n") => Some("png"),
        _ if b.starts_with(b"\xff\xd8\xff") => Some("jpg"),
        _ if b.starts_with(b"GIF8") => Some("gif"),
        _ if b.len() > 12 && b.starts_with(b"RIFF") && &b[8..12] == b"WEBP" => Some("webp"),
        _ => None,
    }
}

pub async fn upload_icon(State(st): State<AppState>, user: AuthUser, mut mp: axum::extract::Multipart) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    while let Some(f) = mp.next_field().await.map_err(|e| AppError::bad(e.to_string()))? {
        if f.file_name().is_none() {
            continue;
        }
        let b = f.bytes().await.map_err(|e| AppError::bad(e.to_string()))?;
        if b.len() > 2_000_000 {
            return Err(AppError::bad("The icon can be 2 MB at most"));
        }
        let kind = picture(&b).ok_or_else(|| AppError::bad("Pick a PNG, JPG, WebP or GIF picture"))?;
        std::fs::write(st.data_dir.join("branding").join(format!("icon.{kind}")), &b)?;
        let s = st.store.write(|d| {
            d.settings.icon = kind.into();
            d.settings.icon_stamp = chrono::Utc::now().timestamp();
            d.settings.clone()
        })?;
        return Ok(Json(look(&s)));
    }
    Err(AppError::bad("Pick a picture"))
}

pub async fn remove_icon(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let s = st.store.write(|d| {
        d.settings.icon.clear();
        d.settings.icon_stamp = 0;
        d.settings.clone()
    })?;
    Ok(Json(look(&s)))
}

/// The names of the WaterdogPE proxies that have this server behind them.
/// Server types that run Mojang's own server code, so the Minecraft EULA applies.
/// Pumpkin, BetterAltay, Velocity and WaterdogPE are written by others.
pub fn needs_eula(flavor: &str) -> bool {
    !matches!(flavor, "pumpkin" | "betteraltay" | "pocketmine" | "velocity" | "waterdogpe")
}

pub fn behind_proxy(st: &AppState, id: &str) -> Vec<String> {
    st.store.read(|d| d.servers.iter().filter(|p| matches!(p.flavor.as_str(), "waterdogpe" | "velocity") && p.proxy_servers.iter().any(|x| x == id)).map(|p| p.name.clone()).collect())
}

#[cfg(test)]
mod tests {
    use super::proxy_hint;

    #[test]
    fn proxy_hints() {
        assert!(proxy_hint("waterdogpe", "op \"Ayoub Mcraft\"").unwrap().contains("Players tab"));
        assert!(proxy_hint("waterdogpe", "list").unwrap().contains("wdlist"));
        assert!(proxy_hint("waterdogpe", "server moded-server \"Ayoub Mcraft\"").unwrap().contains("spaces"));
        assert!(proxy_hint("waterdogpe", "server moded-server Steve").is_none());
        assert!(proxy_hint("bedrock", "op Steve").is_none());
    }
}
