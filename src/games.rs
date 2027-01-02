//! Games besides Minecraft. Each game is an extension: a .zip with
//!
//! - `game.json`: its name, image, ports, settings and how its console works,
//! - `install.sh`: gets the server's files, `start.sh`: starts it,
//! - `icon.png` if it has one.
//!
//! The scripts run only inside the server's own container, as the server's own user. The panel
//! itself never runs anything from a game extension. docs/GAMES.md is the guide for making one.

use crate::auth::AuthUser;
use crate::error::{ApiResult, AppError};
use crate::runtime::{PlayerChange, Runtime};
use crate::store::{anyhow_lite::Result, Edition, EnvVar, ServerConfig};
use crate::AppState;
use axum::extract::{Multipart, Path as AxPath, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Pack {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    /// Something to know before making a server, like how big the download is.
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub website: String,
    /// The Docker image its scripts and server run in.
    pub image: String,
    /// Processors the game has a server for: "x64", "arm64".
    #[serde(default = "x64")]
    pub arch: Vec<String>,
    #[serde(default)]
    pub memory: Memory,
    pub ports: Vec<PackPort>,
    #[serde(default)]
    pub settings: Vec<Setting>,
    /// Text in the console that means players can join.
    #[serde(default)]
    pub ready: String,
    /// Typed in the console to stop, or "^C" for a signal.
    #[serde(default = "signal")]
    pub stop: String,
    #[serde(default = "minute")]
    pub stop_seconds: u32,
    #[serde(default)]
    pub console: Console,
    #[serde(default)]
    pub players: Option<Players>,
}

fn x64() -> Vec<String> {
    vec!["x64".into()]
}
fn signal() -> String {
    crate::bots::STOP_SIGNAL.into()
}
fn minute() -> u32 {
    60
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Memory {
    pub min_mb: u32,
    pub recommended_mb: u32,
}
impl Default for Memory {
    fn default() -> Self {
        Memory { min_mb: 1024, recommended_mb: 2048 }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PackPort {
    pub id: String,
    pub name: String,
    /// "udp", "tcp" or "both"
    #[serde(default = "both")]
    pub protocol: String,
    /// The usual number.
    pub port: u16,
    /// Only the panel uses it, so it isn't opened to anyone else.
    #[serde(default)]
    pub private: bool,
}
fn both() -> String {
    "both".into()
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    /// The environment variable that the scripts read.
    pub name: String,
    pub label: String,
    #[serde(default)]
    pub help: String,
    /// "text", "number", "switch", "choice" or "secret"
    #[serde(default = "text")]
    pub kind: String,
    #[serde(default)]
    pub default: String,
    #[serde(default)]
    pub choices: Vec<String>,
    #[serde(default)]
    pub min: Option<i64>,
    #[serde(default)]
    pub max: Option<i64>,
    #[serde(default)]
    pub required: bool,
    /// Secrets: filled in with a random password when left empty.
    #[serde(default)]
    pub random: bool,
}
fn text() -> String {
    "text".into()
}

/// How commands reach the server.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Console {
    /// Typed, like in a terminal.
    #[default]
    Typed,
    /// It takes no commands.
    None,
    /// Valve's remote console.
    Rcon { port: String, password: String },
    /// Rust's remote console over a WebSocket.
    Webrcon { port: String, password: String },
    /// A small web API. Each command is one request.
    Http {
        port: String,
        #[serde(default)]
        user: String,
        password: String,
        commands: Vec<HttpCommand>,
        #[serde(default)]
        players: Option<HttpPlayers>,
    },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct HttpCommand {
    pub name: String,
    pub path: String,
    #[serde(default = "post")]
    pub method: String,
    /// Names of the values it sends. The last one takes the rest of the line. "seconds:number" is sent as a number.
    #[serde(default)]
    pub values: Vec<String>,
    #[serde(default)]
    pub help: String,
}
fn post() -> String {
    "POST".into()
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct HttpPlayers {
    pub path: String,
    /// Where the list is in the answer, and which field is a player's name.
    pub list: String,
    pub name: String,
}

/// Patterns that find a player's name, as (?P<name>...), in console lines.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Players {
    pub joined: String,
    pub left: String,
}

fn name_ok(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn one_line(s: &str, max: usize) -> bool {
    s.chars().count() <= max && !s.chars().any(|c| c.is_control())
}

fn pattern(p: &str) -> std::result::Result<regex::Regex, String> {
    let r = regex::RegexBuilder::new(p).size_limit(200_000).build().map_err(|e| format!("a player pattern has a mistake in it: {e}"))?;
    if r.capture_names().flatten().any(|n| n == "name") { Ok(r) } else { Err("player patterns need a (?P<name>...) part".into()) }
}

impl Pack {
    pub fn parse(text: &str) -> std::result::Result<Pack, String> {
        let p: Pack = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("game.json has a mistake in it: {e}"))?;
        p.check()?;
        Ok(p)
    }

    /// Everything the panel relies on later.
    fn check(&self) -> std::result::Result<(), String> {
        let err = |t: String| Err(t);
        if !name_ok(&self.id, 40) || self.id != self.id.to_lowercase() {
            return err("The id needs 1 to 40 small letters, numbers, - or _".into());
        }
        if crate::flavors::get(&self.id).is_some() || crate::flavors::get_bedrock(&self.id).is_some() || crate::bots::LANGUAGES.iter().any(|l| l.id == self.id) {
            return err(format!("The id {} belongs to a built-in type. Pick another one.", self.id));
        }
        if self.name.trim().is_empty() || !one_line(&self.name, 60) || !one_line(&self.version, 30) || !one_line(&self.author, 60) || self.description.len() > 1000 || self.note.len() > 1000 {
            return err("The name needs 1 to 60 characters, and the other texts must be short".into());
        }
        if !self.website.is_empty() && !self.website.starts_with("https://") {
            return err("The website must start with https://".into());
        }
        if !crate::docker::image_ok(&self.image) {
            return err("The image must be the name of a Docker image, like debian:trixie-slim".into());
        }
        if self.arch.is_empty() || self.arch.iter().any(|a| a != "x64" && a != "arm64") {
            return err("Processors are x64 and arm64".into());
        }
        if self.memory.min_mb < 64 || self.memory.recommended_mb < self.memory.min_mb || self.memory.recommended_mb > 1_048_576 {
            return err("The recommended memory can't be less than the minimum, and the minimum is 64 MB".into());
        }
        if self.ports.is_empty() || self.ports.len() > 10 || self.ports[0].private {
            return err("A game needs 1 to 10 ports. The first one is the port players join on.".into());
        }
        let mut names: Vec<&str> = Vec::new();
        for p in &self.ports {
            if !name_ok(&p.id, 20) || names.contains(&p.id.as_str()) || !one_line(&p.name, 60) || p.port < 1024 || !["udp", "tcp", "both"].contains(&p.protocol.as_str()) {
                return err(format!("The port \"{}\" needs its own short id, a name, a number from 1024 up, and udp, tcp or both", p.id));
            }
            names.push(&p.id);
        }
        if self.settings.len() > 60 {
            return err("That's too many settings".into());
        }
        let mut names: Vec<&str> = Vec::new();
        for s in &self.settings {
            let ok = !s.name.is_empty() && s.name.len() <= 60 && s.name.starts_with(|c: char| c.is_ascii_uppercase()) && s.name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
            if !ok || names.contains(&s.name.as_str()) || OURS.contains(&s.name.as_str()) || s.name.starts_with("PORT") || s.name.starts_with("LD_") {
                return err(format!("The setting \"{}\" needs a name of its own in capitals, like SERVER_NAME", s.name));
            }
            if s.label.trim().is_empty() || !one_line(&s.label, 60) || s.help.len() > 400 || !["text", "number", "switch", "choice", "secret"].contains(&s.kind.as_str()) {
                return err(format!("The setting {} needs a label, and its kind is text, number, switch, choice or secret", s.name));
            }
            if s.kind == "choice" && (s.choices.is_empty() || !s.choices.contains(&s.default)) {
                return err(format!("The setting {} needs choices, and its default must be one of them", s.name));
            }
            if !s.default.is_empty() {
                check_value(s, &s.default)?;
            }
            names.push(&s.name);
        }
        if !one_line(&self.ready, 200) || !one_line(&self.stop, 200) || self.stop.trim().is_empty() || !(5..=3600).contains(&self.stop_seconds) {
            return err("Write how to stop the server (a command, or ^C), and give it 5 to 3600 seconds".into());
        }
        if let Some(p) = &self.players {
            pattern(&p.joined)?;
            pattern(&p.left)?;
        }
        if let Console::Rcon { port, password } | Console::Webrcon { port, password } | Console::Http { port, password, .. } = &self.console {
            if !self.ports.iter().any(|p| &p.id == port) || !self.settings.iter().any(|s| &s.name == password) {
                return err("The console needs the id of one of the ports, and the name of the setting that holds its password".into());
            }
        }
        if let Console::Http { commands, players, .. } = &self.console {
            let paths = commands.iter().map(|c| &c.path).chain(players.iter().map(|p| &p.path));
            if commands.iter().any(|c| !name_ok(&c.name, 30) || !["GET", "POST"].contains(&c.method.as_str())) || paths.into_iter().any(|p| !p.starts_with('/') || !one_line(p, 200) || p.contains(' ')) {
                return err("Each web command needs a name, GET or POST, and a path that starts with /".into());
            }
        }
        Ok(())
    }

    /// Can this game's server be asked how many players are on?
    pub fn counts_players(&self) -> bool {
        matches!(&self.console, Console::Webrcon { .. } | Console::Http { players: Some(_), .. })
    }
    pub fn runs_here(&self) -> bool {
        self.arch.iter().any(|a| a == crate::docker::ARCH)
    }
}

/// Set by the panel itself.
const OURS: &[&str] = &["PATH", "HOME", "USER", "LANG", "TERM", "TZ", "MEMORY_MB", "CPU_CORES"];

fn check_value(s: &Setting, v: &str) -> std::result::Result<(), String> {
    if !one_line(v, 500) {
        return Err(format!("{} must be one line", s.label));
    }
    match s.kind.as_str() {
        "number" if !v.is_empty() => {
            let n: i64 = v.parse().map_err(|_| format!("{} must be a whole number", s.label))?;
            if s.min.map(|m| n < m).unwrap_or(false) || s.max.map(|m| n > m).unwrap_or(false) {
                return Err(match (s.min, s.max) {
                    (Some(a), Some(b)) => format!("{} must be from {a} to {b}", s.label),
                    (Some(a), None) => format!("{} must be {a} or more", s.label),
                    (_, b) => format!("{} must be {} or less", s.label, b.unwrap_or(0)),
                });
            }
        }
        "switch" if v != "true" && v != "false" => return Err(format!("{} is on or off", s.label)),
        "choice" if !s.choices.iter().any(|c| c == v) => return Err(format!("Pick one of the choices for {}", s.label)),
        _ => {}
    }
    if s.required && v.trim().is_empty() { Err(format!("Fill in {}", s.label)) } else { Ok(()) }
}

pub fn random_password() -> String {
    use rand::Rng;
    rand::rngs::OsRng.sample_iter(&rand::distributions::Alphanumeric).take(20).map(char::from).collect()
}

/// A server's settings after a change. Values that aren't in `new` stay as they were.
pub fn values(pack: &Pack, old: &[EnvVar], new: &BTreeMap<String, String>) -> std::result::Result<Vec<EnvVar>, String> {
    pack.settings
        .iter()
        .map(|s| {
            let secret = s.kind == "secret";
            let kept = old.iter().find(|v| v.name == s.name).map(|v| v.value.clone());
            let mut value = new.get(&s.name).map(|v| v.trim().to_string()).filter(|v| !(secret && v.is_empty())).or(kept).unwrap_or_else(|| s.default.clone());
            if value.is_empty() && s.random {
                value = random_password();
            }
            check_value(s, &value)?;
            Ok(EnvVar { name: s.name.clone(), value, secret })
        })
        .collect()
}

// ---------- the games on this panel ----------

static PACKS: RwLock<BTreeMap<String, Arc<Pack>>> = RwLock::new(BTreeMap::new());

pub fn get(id: &str) -> Option<Arc<Pack>> {
    PACKS.read().unwrap().get(id).cloned()
}

fn folder(st: &AppState, id: &str) -> PathBuf {
    st.data_dir.join("games").join(id)
}

pub fn load(st: &AppState) {
    let mut all = BTreeMap::new();
    for e in std::fs::read_dir(st.data_dir.join("games")).into_iter().flatten().flatten() {
        let id = e.file_name().to_string_lossy().to_string();
        if id.starts_with('.') {
            continue;
        }
        match std::fs::read_to_string(e.path().join("game.json")).map_err(|e| e.to_string()).and_then(|t| Pack::parse(&t)) {
            Ok(p) if p.id == id => {
                all.insert(id, Arc::new(p));
            }
            Ok(_) => tracing::warn!("The game in {} has another id than its folder", e.path().display()),
            Err(e) => tracing::warn!("The game {id} couldn't be read: {e}"),
        }
    }
    *PACKS.write().unwrap() = all;
}

/// Put a game on the panel, or a newer one in its place. Nothing in it runs here.
/// `id` is the one it must have, when that was said before.
pub fn save(st: &AppState, files: &BTreeMap<String, Vec<u8>>, id: Option<&str>) -> std::result::Result<Arc<Pack>, String> {
    use std::os::unix::fs::PermissionsExt;
    let text = |n: &str| files.get(n).map(|b| String::from_utf8_lossy(b).to_string());
    let pack = Pack::parse(&text("game.json").ok_or("There's no game.json in it")?)?;
    if id.is_some_and(|id| id != pack.id) {
        return Err(format!("This is the game {}, not the one that was asked for", pack.id));
    }
    for n in ["install.sh", "start.sh"] {
        if text(n).map(|t| t.trim().is_empty()).unwrap_or(true) {
            return Err(format!("There's no {n} in it"));
        }
    }
    if files.get("icon.png").map(|b| !b.starts_with(b"\x89PNG") || b.len() > 1_000_000).unwrap_or(false) {
        return Err("icon.png must be a PNG picture of at most 1 MB".into());
    }
    let run = || -> std::io::Result<()> {
        let new = folder(st, &format!(".new-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&new)?;
        for (n, b) in files {
            // Windows line endings break Linux scripts.
            let b = if n.ends_with(".sh") { String::from_utf8_lossy(b).replace("\r\n", "\n").into_bytes() } else { b.clone() };
            std::fs::write(new.join(n), b)?;
            std::fs::set_permissions(new.join(n), std::fs::Permissions::from_mode(0o644))?;
        }
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))?;
        let to = folder(st, &pack.id);
        if to.exists() {
            std::fs::remove_dir_all(&to)?;
        }
        std::fs::rename(new, to)
    };
    run().map_err(|e| format!("The game couldn't be saved: {e}"))?;
    let pack = Arc::new(pack);
    PACKS.write().unwrap().insert(pack.id.clone(), pack.clone());
    Ok(pack)
}

/// Read a game's .zip: its files at the top, or all in one folder. None when there's no game.json.
pub fn read_zip(bytes: &[u8]) -> std::result::Result<Option<BTreeMap<String, Vec<u8>>>, String> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|_| "That file isn't a .zip")?;
    let names: Vec<String> = z.file_names().map(String::from).collect();
    let Some(root) = names.iter().filter(|n| *n == "game.json" || n.ends_with("/game.json") && n.matches('/').count() == 1).min_by_key(|n| n.len()).map(|n| n.trim_end_matches("game.json").to_string()) else { return Ok(None) };
    let (mut out, mut total) = (BTreeMap::new(), 0u64);
    for i in 0..z.len() {
        let mut f = z.by_index(i).map_err(|e| e.to_string())?;
        let Some(name) = f.name().strip_prefix(root.as_str()).map(String::from) else { continue };
        if f.is_dir() || name.is_empty() {
            continue;
        }
        if name.contains('/') || name.starts_with('.') || !name.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
            return Err(format!("\"{name}\" can't be in a game's .zip. Files go next to game.json, with simple names."));
        }
        let mut b = Vec::new();
        f.by_ref().take(10_000_001 - total).read_to_end(&mut b).map_err(|e| e.to_string())?;
        total += b.len() as u64;
        if total > 10_000_000 || out.len() >= 50 {
            return Err("A game's .zip can hold up to 50 files and 10 MB. Download anything bigger in install.sh.".into());
        }
        out.insert(name, b);
    }
    Ok(Some(out))
}

pub fn install_zip(st: &AppState, bytes: &[u8]) -> std::result::Result<Option<Arc<Pack>>, String> {
    read_zip(bytes)?.map(|f| save(st, &f, None)).transpose()
}

// ---------- running a game server ----------

pub struct Run {
    pub image: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub read: Vec<(PathBuf, String)>,
}

/// How much disk a new server gets at most when nobody picks a number, in MB.
pub fn normal_disk(flavor: &str) -> u32 {
    // These two are downloads of many gigabytes, and updating needs more for a moment.
    match flavor {
        "rust-game" => 30 * 1024,
        "palworld" => 20 * 1024,
        _ => 10 * 1024,
    }
}

fn port_of(cfg: &ServerConfig, pack: &Pack, p: &PackPort) -> u16 {
    if p.private {
        // Inside the container only. It moves out of the way when a public port got the same number.
        let taken: Vec<u16> = pack.ports.iter().filter(|x| !x.private).map(|x| port_of(cfg, pack, x)).chain(cfg.more_ports.iter().copied()).collect();
        let at = pack.ports.iter().filter(|x| x.private).position(|x| x.id == p.id).unwrap_or(0) as u16;
        (0..200).map(|n| p.port.saturating_add(n * 10 + at * u16::from(n > 0))).find(|n| !taken.contains(n)).unwrap_or(p.port)
    } else if p.id == pack.ports[0].id {
        cfg.port
    } else {
        cfg.ports.get(&p.id).copied().unwrap_or(p.port)
    }
}

/// The ports players and their games use: (name, protocol, number).
pub fn named_ports(cfg: &ServerConfig) -> Vec<(String, &'static str, u16)> {
    let Some(pack) = get(&cfg.flavor) else { return vec![] };
    let protocol = |p: &str| match p {
        "udp" => "udp",
        "both" => "both",
        _ => "tcp",
    };
    pack.ports.iter().filter(|p| !p.private).map(|p| (p.name.clone(), protocol(&p.protocol), port_of(cfg, &pack, p))).collect()
}

pub fn open_ports(_st: &AppState, cfg: &ServerConfig) -> Vec<crate::docker::Port> {
    let Some(pack) = get(&cfg.flavor) else { return vec![] };
    let mut out = Vec::new();
    for p in pack.ports.iter().filter(|p| !p.private) {
        let n = port_of(cfg, &pack, p);
        for udp in [false, true] {
            if p.protocol == "both" || (p.protocol == "udp") == udp {
                out.push(crate::docker::Port { host: n, inside: n, udp });
            }
        }
    }
    out
}

fn run_with(st: &AppState, cfg: &ServerConfig, script: &str) -> std::result::Result<Run, String> {
    let pack = get(&cfg.flavor).ok_or("The extension for this game isn't on the panel any more. An admin can add it again under Games.")?;
    if !pack.runs_here() {
        return Err(format!("{} has no server for this computer's processor ({})", pack.name, crate::docker::ARCH));
    }
    let mut env = vec![("MEMORY_MB".to_string(), cfg.memory_mb.to_string()), ("CPU_CORES".into(), (cfg.cpu as f32 / 100.0).to_string())];
    for (i, p) in pack.ports.iter().enumerate() {
        let n = port_of(cfg, &pack, p).to_string();
        if i == 0 {
            env.push(("PORT".into(), n.clone()));
        }
        env.push((format!("PORT_{}", p.id.to_uppercase().replace('-', "_")), n));
    }
    for s in &pack.settings {
        env.push((s.name.clone(), cfg.bot_env.iter().find(|v| v.name == s.name).map(|v| v.value.clone()).unwrap_or_else(|| s.default.clone())));
    }
    Ok(Run { image: pack.image.clone(), args: vec!["/bin/sh".into(), format!("/game/{script}")], env, read: vec![(folder(st, &pack.id), "/game".into())] })
}

pub fn prepare(st: &AppState, cfg: &ServerConfig) -> std::result::Result<Run, String> {
    run_with(st, cfg, "start.sh")
}

/// Run the game's install.sh, for a new server or an update.
pub async fn install(st: &AppState, cfg: &ServerConfig, rt: &Arc<Runtime>) -> Result<String> {
    let run = run_with(st, cfg, "install.sh")?;
    let pack = get(&cfg.flavor).ok_or("the game is gone")?;
    crate::docker::ensure_image(&run.image, true, rt).await?;
    rt.push(format!("[Panel] Getting the {} server...", pack.name));
    let spec = crate::docker::Spec { server: cfg.id.clone(), image: run.image, uid: cfg.uid, args: run.args, env: run.env, dir: st.server_dir(&cfg.id), read: run.read, memory_mb: cfg.memory_mb, cpu: cfg.cpu, ports: vec![], networks: vec![] };
    let secrets = crate::bots::secrets(cfg);
    rt.hide(secrets);
    crate::docker::step(rt, spec, false).await?;
    Ok("latest".into())
}

// ---------- talking to a running server ----------

/// How to read a game's console, and how to send it commands.
pub struct Talk {
    pub ready: Option<String>,
    joined: Option<regex::Regex>,
    left: Option<regex::Regex>,
    console: Console,
    host: String,
    password: String,
}

pub async fn talk(st: &AppState, cfg: &ServerConfig, container: &str) -> std::result::Result<Talk, String> {
    let _ = st;
    let pack = get(&cfg.flavor).ok_or("The extension for this game isn't on the panel any more")?;
    let mut t = Talk {
        ready: Some(pack.ready.clone()).filter(|r| !r.is_empty()),
        joined: pack.players.as_ref().and_then(|p| pattern(&p.joined).ok()),
        left: pack.players.as_ref().and_then(|p| pattern(&p.left).ok()),
        console: pack.console.clone(),
        host: String::new(),
        password: String::new(),
    };
    if let Console::Rcon { port, password } | Console::Webrcon { port, password } | Console::Http { port, password, .. } = &pack.console {
        let n = pack.ports.iter().find(|p| &p.id == port).map(|p| port_of(cfg, &pack, p)).unwrap_or(0);
        // Straight to the container, which only this computer can do.
        let ip = crate::docker::address(container).await.ok_or("the server's address couldn't be read")?;
        t.host = format!("{ip}:{n}");
        t.password = cfg.bot_env.iter().find(|v| &v.name == password).map(|v| v.value.clone()).unwrap_or_default();
    }
    Ok(t)
}

const ANSWER: Duration = Duration::from_secs(10);

impl Talk {
    pub fn typed(&self) -> bool {
        self.console == Console::Typed
    }

    pub fn players(&self, line: &str) -> Option<PlayerChange> {
        let name = |r: &Option<regex::Regex>| r.as_ref()?.captures(line)?.name("name").map(|m| m.as_str().trim().chars().take(64).collect::<String>()).filter(|n| !n.is_empty());
        name(&self.joined).map(PlayerChange::Joined).or_else(|| name(&self.left).map(PlayerChange::Left))
    }

    pub fn asks_for_players(&self) -> bool {
        matches!(&self.console, Console::Http { players: Some(_), .. })
    }

    fn request(&self, method: &str, path: &str, user: &str) -> reqwest::RequestBuilder {
        // Never through a web proxy: the server is on this computer.
        static HTTP: std::sync::LazyLock<reqwest::Client> = std::sync::LazyLock::new(|| reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).timeout(ANSWER).build().expect("http client"));
        let m = if method == "GET" { reqwest::Method::GET } else { reqwest::Method::POST };
        HTTP.request(m, format!("http://{}{path}", self.host)).basic_auth(user, Some(&self.password))
    }

    pub async fn who_is_on(&self) -> Option<Vec<String>> {
        let Console::Http { user, players: Some(p), .. } = &self.console else { return None };
        let r = self.request("GET", &p.path, user).send().await.ok()?.error_for_status().ok()?;
        let v: Value = serde_json::from_str(&body_text(r).await.ok()?).ok()?;
        Some(v[&p.list].as_array()?.iter().filter_map(|x| x[&p.name].as_str()).filter(|n| !n.is_empty()).map(|n| n.chars().take(64).collect()).collect())
    }

    /// How many players are on, from the server itself. None: it can't be asked, or didn't answer.
    pub async fn how_many(&self) -> Option<u32> {
        match &self.console {
            Console::Http { players: Some(_), .. } => self.who_is_on().await.map(|l| l.len() as u32),
            // Rust answers this with its numbers. Who is waiting to get in counts too.
            Console::Webrcon { .. } => {
                let v: Value = serde_json::from_str(&self.send("serverinfo").await.ok()?.join("\n")).ok()?;
                let n = |k: &str| v[k].as_u64();
                Some((n("Players")? + n("Queued").unwrap_or(0) + n("Joining").unwrap_or(0)) as u32)
            }
            _ => None,
        }
    }

    /// Send a command. Returns the lines it answered.
    pub async fn send(&self, cmd: &str) -> std::result::Result<Vec<String>, String> {
        if cmd.is_empty() {
            return Ok(vec![]);
        }
        let not_yet = "The server doesn't take commands yet. Try again when it's up.";
        let answer = match &self.console {
            Console::Typed => return Ok(vec![]),
            Console::None => return Err("This game's server takes no commands".into()),
            Console::Rcon { .. } => tokio::time::timeout(ANSWER, rcon(&self.host, &self.password, cmd)).await.map_err(|_| not_yet)?.map_err(|e| e.unwrap_or_else(|| not_yet.into()))?,
            Console::Webrcon { .. } => tokio::time::timeout(ANSWER, webrcon(&self.host, &self.password, cmd)).await.map_err(|_| not_yet)?.map_err(|_| not_yet)?,
            Console::Http { user, commands, .. } => {
                let (word, rest) = cmd.split_once(char::is_whitespace).unwrap_or((cmd, ""));
                let Some(c) = commands.iter().find(|c| c.name.eq_ignore_ascii_case(word)) else {
                    let mut l = vec![if word == "help" { "Commands:".to_string() } else { format!("There's no command \"{word}\". The commands are:") }];
                    l.extend(commands.iter().map(|c| format!("  {} {}  {}", c.name, c.values.iter().map(|v| format!("<{}>", v.split(':').next().unwrap_or(v))).collect::<Vec<_>>().join(" "), c.help)));
                    return Ok(l);
                };
                let mut req = self.request(&c.method, &c.path, user);
                if c.method == "POST" {
                    req = req.json(&http_body(&c.values, rest)?);
                }
                let r = req.send().await.map_err(|_| not_yet)?;
                let status = r.status();
                let text = body_text(r).await?;
                if !status.is_success() {
                    return Err(format!("The server answered {status} {text}"));
                }
                if text.trim().is_empty() || text.trim() == "OK" { format!("{word}: done") } else { serde_json::from_str::<Value>(&text).and_then(|v| serde_json::to_string_pretty(&v)).unwrap_or(text) }
            }
        };
        Ok(answer.lines().map(str::trim_end).filter(|l| !l.is_empty()).take(500).map(String::from).collect())
    }
}

/// At most 1 MB of an answer.
async fn body_text(mut r: reqwest::Response) -> std::result::Result<String, String> {
    let mut b = Vec::new();
    while let Some(c) = r.chunk().await.map_err(|e| e.to_string())? {
        b.extend_from_slice(&c);
        if b.len() > 1_000_000 {
            return Err("The answer was too long".into());
        }
    }
    Ok(String::from_utf8_lossy(&b).to_string())
}

/// "5 Goodbye all" for ["waittime:number", "message"] is {"waittime": 5, "message": "Goodbye all"}.
fn http_body(values: &[String], rest: &str) -> std::result::Result<Value, String> {
    let mut out = Map::new();
    let mut rest = rest.trim();
    for (i, v) in values.iter().enumerate() {
        let (name, number) = v.split_once(':').map(|(n, k)| (n, k == "number")).unwrap_or((v, false));
        let word = if i + 1 == values.len() {
            std::mem::take(&mut rest)
        } else {
            let (w, r) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            rest = r.trim_start();
            w
        };
        if word.is_empty() {
            return Err(format!("This command needs: {}", values.iter().map(|v| v.split(':').next().unwrap_or(v)).collect::<Vec<_>>().join(", ")));
        }
        out.insert(name.into(), if number { json!(word.parse::<i64>().map_err(|_| format!("{name} must be a number"))?) } else { json!(word) });
    }
    Ok(Value::Object(out))
}

async fn webrcon(host: &str, password: &str, cmd: &str) -> Result<String> {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let tcp = tokio::net::TcpStream::connect(host).await?;
    let (mut ws, _) = tokio_tungstenite::client_async(format!("ws://{host}/{}", urlencoding::encode(password)), tcp).await?;
    ws.send(Message::text(json!({ "Identifier": 7001, "Message": cmd, "Name": "RustyPanelPro" }).to_string())).await?;
    // Some commands get no answer of their own: what they do shows in the console.
    while let Ok(Some(m)) = tokio::time::timeout(Duration::from_secs(3), ws.next()).await {
        let Message::Text(t) = m? else { continue };
        let v: Value = serde_json::from_str(&t).unwrap_or(Value::Null);
        if v["Identifier"] == 7001 {
            let _ = ws.close(None).await;
            return Ok(v["Message"].as_str().unwrap_or("").to_string());
        }
    }
    Ok(String::new())
}

/// Valve's protocol. The error is None when the server couldn't be reached.
async fn rcon(host: &str, password: &str, cmd: &str) -> std::result::Result<String, Option<String>> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let packet = |id: i32, kind: i32, body: &str| {
        let mut p = ((body.len() + 10) as i32).to_le_bytes().to_vec();
        p.extend(id.to_le_bytes());
        p.extend(kind.to_le_bytes());
        p.extend(body.as_bytes());
        p.extend([0, 0]);
        p
    };
    async fn read(s: &mut tokio::net::TcpStream) -> std::io::Result<(i32, i32, String)> {
        let len = s.read_i32_le().await?;
        if !(10..=1_000_000).contains(&len) {
            return Err(std::io::Error::other("odd answer"));
        }
        let mut b = vec![0; len as usize];
        s.read_exact(&mut b).await?;
        let n = |i: usize| i32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        Ok((n(0), n(4), String::from_utf8_lossy(&b[8..b.len() - 2]).to_string()))
    }
    let gone = |_| None;
    let mut s = tokio::net::TcpStream::connect(host).await.map_err(gone)?;
    s.write_all(&packet(1, 3, password)).await.map_err(gone)?;
    loop {
        let (id, kind, _) = read(&mut s).await.map_err(gone)?;
        if id == -1 {
            return Err(Some("The server didn't take the panel's console password. Restart the server.".into()));
        }
        if kind == 2 {
            break;
        }
    }
    s.write_all(&packet(2, 2, cmd)).await.map_err(gone)?;
    let mut out = match tokio::time::timeout(Duration::from_secs(3), read(&mut s)).await {
        Ok(Ok((_, _, first))) => first,
        // It did the command, but has nothing to say about it.
        _ => return Ok(String::new()),
    };
    // Long answers come in parts, with no sign of which is the last.
    while let Ok(Ok((_, _, more))) = tokio::time::timeout(Duration::from_millis(300), read(&mut s)).await {
        out.push_str(&more);
        if out.len() > 1_000_000 {
            break;
        }
    }
    Ok(out)
}

// ---------- HTTP handlers ----------

/// What anyone who can make a server needs to know about a game.
pub fn public(p: &Pack) -> Value {
    let commands: Vec<Value> = match &p.console {
        Console::Http { commands, .. } => commands.iter().map(|c| json!({ "name": c.name, "values": c.values.iter().map(|v| v.split(':').next().unwrap_or(v)).collect::<Vec<_>>(), "help": c.help })).collect(),
        _ => vec![],
    };
    json!({
        "id": p.id, "name": p.name, "version": p.version, "author": p.author, "description": p.description, "note": p.note, "website": p.website,
        "arch": p.arch, "runs_here": p.runs_here(), "memory": p.memory, "ports": p.ports.iter().filter(|x| !x.private).collect::<Vec<_>>(),
        "settings": p.settings, "console": p.console != Console::None, "commands": commands, "image": p.image,
    })
}

pub async fn list(State(st): State<AppState>, user: AuthUser) -> Json<Value> {
    let games: Vec<Arc<Pack>> = PACKS.read().unwrap().values().cloned().collect();
    let servers = st.store.read(|d| d.servers.iter().filter(|s| s.edition == Edition::Game).map(|s| s.flavor.clone()).collect::<Vec<_>>());
    let all: Vec<Value> = games
        .iter()
        .map(|p| {
            let mut v = public(p);
            if user.is_admin() {
                v["servers"] = json!(servers.iter().filter(|s| **s == p.id).count());
            }
            v
        })
        .collect();
    Json(json!({ "games": all, "arch": crate::docker::ARCH }))
}

pub async fn upload(State(st): State<AppState>, user: AuthUser, mut mp: Multipart) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    while let Some(f) = mp.next_field().await.map_err(|e| AppError::bad(e.to_string()))? {
        if f.file_name().is_some() {
            let bytes = f.bytes().await.map_err(|e| AppError::bad(e.to_string()))?;
            let p = install_zip(&st, &bytes).map_err(AppError::bad)?.ok_or_else(|| AppError::bad("That .zip has no game.json in it"))?;
            return Ok(Json(public(&p)));
        }
    }
    Err(AppError::bad("Pick the game's .zip"))
}

/// A game typed in the panel's own form.
#[derive(Deserialize)]
pub struct Written {
    game: Value,
    install: String,
    start: String,
    /// The game it was opened from. Its other files, like the icon, stay.
    #[serde(default)]
    from: String,
}

pub async fn write(State(st): State<AppState>, user: AuthUser, Json(w): Json<Written>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let pack = Pack::parse(&w.game.to_string()).map_err(AppError::bad)?;
    if w.from != pack.id && get(&pack.id).is_some() {
        return Err(AppError::conflict(format!("There's already a game with the id {}", pack.id)));
    }
    let mut files = if get(&w.from).is_some() { read_files(&st, &w.from)? } else { BTreeMap::new() };
    files.insert("game.json".into(), serde_json::to_vec_pretty(&pack)?);
    files.insert("install.sh".into(), w.install.into_bytes());
    files.insert("start.sh".into(), w.start.into_bytes());
    Ok(Json(public(&*save(&st, &files, None).map_err(AppError::bad)?)))
}

fn read_files(st: &AppState, id: &str) -> ApiResult<BTreeMap<String, Vec<u8>>> {
    get(id).ok_or_else(|| AppError::not_found("That game isn't on this panel"))?;
    let mut out = BTreeMap::new();
    for e in std::fs::read_dir(folder(st, id))?.flatten() {
        out.insert(e.file_name().to_string_lossy().to_string(), std::fs::read(e.path())?);
    }
    Ok(out)
}

pub async fn open(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let f = read_files(&st, &id)?;
    let text = |n: &str| f.get(n).map(|b| String::from_utf8_lossy(b).to_string()).unwrap_or_default();
    Ok(Json(json!({ "game": serde_json::from_str::<Value>(&text("game.json"))?, "install": text("install.sh"), "start": text("start.sh") })))
}

pub async fn export(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>) -> ApiResult<Response> {
    user.require_admin()?;
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (n, b) in read_files(&st, &id)? {
        z.start_file(n, zip::write::SimpleFileOptions::default())?;
        z.write_all(&b)?;
    }
    let bytes = z.finish()?.into_inner();
    Ok(([(header::CONTENT_TYPE, "application/zip".to_string()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{id}.zip\""))], bytes).into_response())
}

pub async fn remove(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    get(&id).ok_or_else(|| AppError::not_found("That game isn't on this panel"))?;
    let using: Vec<String> = st.store.read(|d| d.servers.iter().filter(|s| s.edition == Edition::Game && s.flavor == id).map(|s| s.name.clone()).collect());
    if !using.is_empty() {
        return Err(AppError::conflict(format!("These servers use it: {}. Delete them first.", using.join(", "))));
    }
    PACKS.write().unwrap().remove(&id);
    std::fs::remove_dir_all(folder(&st, &id))?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn icon(State(st): State<AppState>, _user: AuthUser, AxPath(id): AxPath<String>) -> ApiResult<Response> {
    get(&id).ok_or_else(|| AppError::not_found("No icon"))?;
    let png = std::fs::read(folder(&st, &id).join("icon.png")).map_err(|_| AppError::not_found("No icon"))?;
    Ok(([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "private, max-age=600"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff")], png).into_response())
}

/// A game server's settings, without its secrets.
pub async fn settings(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    let pack = get(&cfg.flavor).filter(|_| cfg.edition == Edition::Game).ok_or_else(|| AppError::bad("Only servers of an added game have these settings"))?;
    let values: Map<String, Value> = pack.settings.iter().filter(|s| s.kind != "secret").map(|s| (s.name.clone(), json!(cfg.bot_env.iter().find(|v| v.name == s.name).map(|v| v.value.as_str()).unwrap_or(&s.default)))).collect();
    Ok(Json(json!({ "game": public(&pack), "values": values, "ports": pack.ports.iter().filter(|p| !p.private).map(|p| (p.id.clone(), json!(port_of(&cfg, &pack, p)))).collect::<Map<_, _>>() })))
}

#[derive(Deserialize)]
pub struct Change {
    #[serde(default)]
    values: BTreeMap<String, String>,
    #[serde(default)]
    ports: BTreeMap<String, u16>,
}

pub async fn save_settings(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>, Json(c): Json<Change>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    let pack = get(&cfg.flavor).filter(|_| cfg.edition == Edition::Game).ok_or_else(|| AppError::bad("Only servers of an added game have these settings"))?;
    let new = values(&pack, &cfg.bot_env, &c.values).map_err(AppError::bad)?;
    let mut ports = cfg.ports.clone();
    for p in pack.ports.iter().skip(1).filter(|p| !p.private) {
        if let Some(n) = c.ports.get(&p.id) {
            crate::ports::check(&st, *n, Some(&id), &crate::ports::of(&cfg), user.is_admin())?;
            ports.insert(p.id.clone(), *n);
        }
    }
    let mut all: Vec<u16> = ports.values().copied().chain([cfg.port]).chain(cfg.more_ports.iter().copied()).collect();
    all.sort_unstable();
    if all.windows(2).any(|w| w[0] == w[1]) {
        return Err(AppError::bad("Each port can be used once"));
    }
    st.store.write(|d| {
        if let Some(s) = d.servers.iter_mut().find(|s| s.id == id) {
            s.bot_env = new;
            s.ports = ports;
        }
    })?;
    settings(State(st), user, AxPath(id)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(change: impl FnOnce(&mut Value)) -> std::result::Result<Pack, String> {
        let mut v = json!({ "id": "demo", "name": "Demo", "image": "debian:trixie-slim", "ports": [{ "id": "game", "name": "Game", "port": 7000 }, { "id": "rcon", "name": "Console", "port": 7001, "private": true }],
            "settings": [{ "name": "SLOTS", "label": "Players", "kind": "number", "default": "10", "min": 1, "max": 50 }, { "name": "PASS", "label": "Password", "kind": "secret", "random": true }] });
        change(&mut v);
        Pack::parse(&v.to_string())
    }

    #[test]
    fn a_private_port_moves_out_of_the_way() {
        let p = pack(|_| {}).unwrap();
        let mut c = ServerConfig::new("x".into(), Edition::Game, "demo".into(), "".into(), 7000, 1024);
        assert_eq!(port_of(&c, &p, &p.ports[1]), 7001);
        c.port = 7001;
        assert_eq!((port_of(&c, &p, &p.ports[0]), port_of(&c, &p, &p.ports[1])), (7001, 7011));
    }

    #[test]
    fn big_games_get_a_big_disk() {
        assert_eq!((normal_disk("paper"), normal_disk("rust-game")), (10 * 1024, 30 * 1024));
    }

    #[test]
    fn mistakes_in_a_game_are_found() {
        assert!(pack(|_| {}).is_ok());
        for bad in [("id", json!("../x")), ("id", json!("paper")), ("image", json!("--privileged")), ("arch", json!(["mips"])), ("ports", json!([])), ("website", json!("javascript:alert(1)")), ("privileged", json!(true)), ("settings", json!([{ "name": "LD_PRELOAD", "label": "x" }])), ("players", json!({ "joined": "(", "left": "x" })), ("console", json!({ "type": "rcon", "port": "nope", "password": "PASS" }))] {
            assert!(pack(|v| v[bad.0] = bad.1.clone()).is_err(), "{} {}", bad.0, bad.1);
        }
    }

    #[test]
    fn settings_are_checked() {
        let p = pack(|_| {}).unwrap();
        let v = values(&p, &[], &BTreeMap::new()).unwrap();
        assert_eq!(v[0].value, "10");
        assert!(v[1].secret && v[1].value.len() == 20);
        let set = |k: &str, x: &str| values(&p, &v, &BTreeMap::from([(k.to_string(), x.to_string())]));
        assert!(set("SLOTS", "51").is_err() && set("SLOTS", "a").is_err() && set("SLOTS", "1\nX=2").is_err());
        assert_eq!(set("PASS", "").unwrap()[1].value, v[1].value, "an empty box keeps the secret");
        assert_eq!(set("OTHER", "x").unwrap().len(), 2);
    }

    #[test]
    fn web_commands() {
        let v = ["waittime:number".to_string(), "message".to_string()];
        assert_eq!(http_body(&v, "5 Goodbye all").unwrap(), json!({ "waittime": 5, "message": "Goodbye all" }));
        assert!(http_body(&v, "5").is_err() && http_body(&v, "x y").is_err());
        assert_eq!(http_body(&[], "").unwrap(), json!({}));
    }

    #[test]
    fn zips() {
        let make = |files: &[(&str, &str)]| {
            let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            for (n, t) in files {
                z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
                z.write_all(t.as_bytes()).unwrap();
            }
            z.finish().unwrap().into_inner()
        };
        assert_eq!(read_zip(&make(&[("demo/game.json", "{}"), ("demo/start.sh", "x")])).unwrap().unwrap().len(), 2);
        assert!(read_zip(&make(&[("extension.json", "{}")])).unwrap().is_none());
        assert!(read_zip(&make(&[("game.json", "{}"), ("../evil", "x")])).is_err());
        assert!(read_zip(&make(&[("game.json", "{}"), ("a/b.sh", "x")])).is_err());
    }

    #[tokio::test]
    async fn valve_console() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = l.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            loop {
                let (mut s, _) = l.accept().await.unwrap();
                tokio::spawn(async move {
                    while let Ok(len) = s.read_i32_le().await {
                        let mut b = vec![0; len as usize];
                        s.read_exact(&mut b).await.unwrap();
                        let text = String::from_utf8_lossy(&b[8..b.len() - 2]).to_string();
                        let (id, kind, answer) = if b[4] == 3 { (if text == "pw" { 1 } else { -1 }, 2, String::new()) } else { (2, 0, format!("you said {text}")) };
                        let mut p = ((answer.len() + 10) as i32).to_le_bytes().to_vec();
                        p.extend(i32::to_le_bytes(id));
                        p.extend(i32::to_le_bytes(kind));
                        p.extend(answer.as_bytes());
                        p.extend([0, 0]);
                        s.write_all(&p).await.unwrap();
                    }
                });
            }
        });
        assert_eq!(rcon(&host, "pw", "status").await.unwrap(), "you said status");
        assert!(rcon(&host, "no", "status").await.unwrap_err().unwrap().contains("password"));
    }
}
