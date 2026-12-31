//! Bots: programs in Python, Node.js, Rust, Go or Java, or any other program, that run next to the
//! game servers with the same console, files, backups and schedules.
//!
//! Before a bot starts, `prepare` installs the libraries in its list, and builds it if the language
//! needs that. Setup and the bot itself both run in the bot's own container, with its own limits.

use crate::auth::AuthUser;
use crate::error::{ApiResult, AppError};
use crate::flavors::{Addons, Flavor};
use crate::install::CANCELLED;
use crate::runtime::{split_command, Runtime, Status};
use crate::store::{anyhow_lite::Result, Edition, EnvVar, ServerConfig};
use crate::AppState;
use axum::extract::{Path as AxPath, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const LANGUAGES: &[Flavor] = &[
    Flavor { id: "python", label: "Python", group: "Languages", addons: Addons::None, note: "Runs main.py or bot.py. Libraries listed in requirements.txt are installed for you." },
    Flavor { id: "node", label: "Node.js (JavaScript or TypeScript)", group: "Languages", addons: Addons::None, note: "Runs the start script or main file in package.json, or index.js. Libraries in package.json are installed for you, and a build script is run if there is one." },
    Flavor { id: "rust", label: "Rust", group: "Languages", addons: Addons::None, note: "Builds your Cargo project before it starts. The first build takes a few minutes. You can also upload a program that's already built for Linux." },
    Flavor { id: "go", label: "Go", group: "Languages", addons: Addons::None, note: "Builds your Go project before it starts. You can also upload a program that's already built for Linux." },
    Flavor { id: "jar", label: "Java (.jar)", group: "Languages", addons: Addons::None, note: "Runs a bot packed as a .jar, like a JDA bot. Upload the .jar with its libraries inside." },
    Flavor { id: "program", label: "Other program", group: "Other", addons: Addons::None, note: "Runs a Linux program or a .sh script that you upload." },
];

pub fn get(id: &str) -> Option<&'static Flavor> {
    LANGUAGES.iter().find(|f| f.id == id)
}

/// Folders that are made again by setup, so backups, copies and uploads leave them out.
pub const REBUILT: &[&str] = &[".venv", "node_modules", "target", ".cache", ".tmp"];

/// The example bot for a language: (path, text).
fn starter(lang: &str) -> &'static [(&'static str, &'static str)] {
    match lang {
        "python" => &[("main.py", include_str!("starters/python/main.py")), ("requirements.txt", include_str!("starters/python/requirements.txt"))],
        "node" => &[("index.js", include_str!("starters/node/index.js")), ("package.json", include_str!("starters/node/package.json"))],
        "rust" => &[("src/main.rs", include_str!("starters/rust/src/main.rs")), ("Cargo.toml", include_str!("starters/rust/Cargo.toml.txt"))],
        "go" => &[("main.go", include_str!("starters/go/main.go.txt")), ("go.mod", include_str!("starters/go/go.mod.txt"))],
        _ => &[],
    }
}

pub fn has_starter(lang: &str) -> bool {
    !starter(lang).is_empty()
}

// ---------- finding what to run ----------

/// A regular file in the bot's folder that isn't too big to read. Links are not followed.
fn read_small(dir: &Path, name: &str) -> Option<String> {
    let p = dir.join(name);
    let md = std::fs::symlink_metadata(&p).ok()?;
    if !md.is_file() || md.len() > 4_000_000 {
        return None;
    }
    crate::jail::read_to_string(p).ok()
}

fn is_file(dir: &Path, name: &str) -> bool {
    std::fs::symlink_metadata(dir.join(name)).map(|m| m.is_file()).unwrap_or(false)
}

/// The first of `names` that exists, or the only file at the top with one of the endings.
pub fn find_main(dir: &Path, names: &[&str], endings: &[&str]) -> Option<String> {
    if let Some(n) = names.iter().find(|n| is_file(dir, n)) {
        return Some(n.to_string());
    }
    let found: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| endings.iter().any(|x| n.ends_with(x)))
        .collect();
    if found.len() == 1 { found.into_iter().next() } else { None }
}

/// The only Linux program (ELF file) at the top of the folder.
fn find_program(dir: &Path) -> Option<String> {
    let is_elf = |p: &Path| {
        let mut head = [0u8; 4];
        std::fs::File::open(p).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head)).is_ok() && &head == b"\x7fELF"
    };
    let found: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false) && is_elf(&e.path()))
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    if found.len() == 1 { found.into_iter().next() } else { None }
}

/// A start script that only runs one file with node, like "node index.js". Running it directly
/// gives the bot the stop signal and shows its real memory use, instead of npm's.
pub fn plain_node_script(script: &str) -> Option<Vec<String>> {
    if script.contains(['&', '|', ';', '<', '>', '$', '`', '*', '(', '%', '\\']) {
        return None;
    }
    let words = split_command(script);
    (words.len() > 1 && words[0] == "node").then_some(words)
}

/// A file name inside the bot's folder, as typed in Config.
pub fn check_main(name: &str) -> std::result::Result<String, String> {
    let n = name.trim().replace('\\', "/");
    let n = n.trim_start_matches("./").to_string();
    let bad = n.starts_with(['/', '-']) || n.len() > 200 || n.contains(['\n', '\r', '\0']) || Path::new(&n).components().any(|c| !matches!(c, std::path::Component::Normal(_)));
    if bad { Err("Write the main file as a path inside the bot's folder, like src/main.py".into()) } else { Ok(n) }
}

fn hash(parts: &[String]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update((p.len() as u64).to_le_bytes());
        h.update(p.as_bytes());
    }
    h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect()
}

// ---------- running things in the bot's container ----------

/// Names Rusty Panel Pro sets itself.
const RESERVED: &[&str] = &["PATH", "HOME", "USER", "TMPDIR", "PWD", "LD_LIBRARY_PATH", "LD_PRELOAD"];

/// Everything a bot and its setup keep outside its own files goes in these two folders.
fn environment() -> Vec<(String, String)> {
    [
        ("HOME", "/data/.cache"),
        ("TMPDIR", "/data/.tmp"),
        ("PYTHONUNBUFFERED", "1"),
        ("PIP_DISABLE_PIP_VERSION_CHECK", "1"),
        ("NO_UPDATE_NOTIFIER", "1"),
        ("npm_config_cache", "/data/.cache/npm"),
        ("CARGO_HOME", "/data/.cache/cargo"),
        ("CARGO_TERM_COLOR", "never"),
        ("CARGO_TERM_PROGRESS_WHEN", "never"),
        ("GOPATH", "/data/.cache/go"),
        ("GOCACHE", "/data/.cache/go-build"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

struct Place<'a> {
    cfg: &'a ServerConfig,
    dir: &'a Path,
    image: String,
}

impl Place<'_> {
    /// Run one setup step and show what it prints. With `capture`, its output is returned instead.
    async fn step(&self, rt: &Arc<Runtime>, args: &[&str], capture: bool) -> Result<String> {
        let spec = crate::docker::Spec {
            server: self.cfg.id.clone(),
            image: self.image.clone(),
            uid: self.cfg.uid,
            args: args.iter().map(|a| a.to_string()).collect(),
            env: environment(),
            dir: self.dir.to_path_buf(),
            read: vec![],
            memory_mb: self.cfg.memory_mb,
            cpu: self.cfg.cpu,
            ports: vec![],
            networks: vec![],
        };
        crate::docker::step(rt, spec, capture).await
    }
}

// ---------- languages ----------

/// Versions to pick from for a language, the usual one first. Empty when there is only one.
pub fn versions(lang: &str) -> Vec<String> {
    let v: &[&str] = match lang {
        "python" => &["3.14", "3.13", "3.12", "3.11"],
        "node" => &["24", "26", "22"],
        "go" => &["1.27", "1.26"],
        _ => &[],
    };
    v.iter().map(|v| v.to_string()).collect()
}

/// The image a language runs in, and its version.
fn image(lang: &str, version: &str) -> (String, String) {
    let known = versions(lang);
    let v = known.iter().find(|v| *v == version).or(known.first()).cloned().unwrap_or_default();
    let name = match lang {
        "python" => format!("python:{v}-slim"),
        "node" => format!("node:{v}-slim"),
        "go" => format!("golang:{v}"),
        "rust" => "rust:1-slim".into(),
        _ => "debian:trixie-slim".into(),
    };
    (std::env::var(format!("RPP_{}_IMAGE", lang.to_uppercase())).unwrap_or(name), v)
}

// ---------- setup ----------

/// A bot that is ready to start.
pub struct Ready {
    pub image: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub version: String,
    pub stamp: String,
}

/// Get everything the bot needs and work out how to start it. Libraries are installed again only
/// when their list changed, or with `force`.
pub async fn prepare(st: &AppState, cfg: &ServerConfig, rt: &Arc<Runtime>, force: bool) -> Result<Ready> {
    let (image, version) = if cfg.flavor == "jar" { (crate::java::image(cfg), String::new()) } else { image(&cfg.flavor, &cfg.version) };
    crate::docker::ensure_image(&image, force, rt).await?;
    let (c, r) = (cfg.clone(), rt.clone());
    let mut ready = st.jail(cfg).run(move |dir| async move { set_up(&c, &dir, image, version, &r, force).await }).await??;
    ready.env = environment();
    for v in cfg.bot_env.iter().filter(|v| !v.value.is_empty()) {
        ready.env.push((v.name.clone(), v.value.clone()));
    }
    if cfg.port > 0 {
        ready.env.push(("PORT".into(), cfg.port.to_string()));
    }
    Ok(ready)
}

/// The part of `prepare` that works in the bot's folder, as the bot's own user.
async fn set_up(cfg: &ServerConfig, dir: &Path, image: String, version: String, rt: &Arc<Runtime>, force: bool) -> Result<Ready> {
    for d in [".tmp", ".cache"] {
        std::fs::create_dir_all(dir.join(d))?;
    }
    let place = Place { cfg, dir, image: image.clone() };
    let main = check_main(&cfg.bot_main)?;
    if !main.is_empty() && !is_file(dir, &main) {
        return Err(format!("{main} isn't in the bot's folder. Upload it in Files, or change the main file in Config.").into());
    }
    let main = Some(main).filter(|m| !m.is_empty());
    let mut ready = Ready { image, args: vec![], env: vec![], version, stamp: String::new() };
    match cfg.flavor.as_str() {
        "python" => {
            let main = main.or_else(|| find_main(dir, &["main.py", "bot.py", "app.py", "run.py", "index.py", "src/main.py", "src/bot.py"], &[".py"]));
            let (reqs, project) = (read_small(dir, "requirements.txt"), read_small(dir, "pyproject.toml"));
            ready.stamp = hash(&[ready.version.clone(), reqs.clone().unwrap_or_default(), project.clone().unwrap_or_default()]);
            if force || ready.stamp != cfg.bot_stamp || !dir.join(".venv/bin/python").is_symlink() {
                rt.push(format!("[Panel] Setting up Python {} for this bot...", ready.version));
                place.step(rt, &["python3", "-m", "venv", "--clear", ".venv"], false).await?;
                let pip = [".venv/bin/python", "-m", "pip", "install", "--no-input", "--progress-bar", "off"];
                if reqs.is_some() {
                    rt.push("[Panel] Installing the libraries in requirements.txt...");
                    place.step(rt, &[&pip[..], &["-r", "requirements.txt"]].concat(), false).await?;
                } else if project.is_some() {
                    rt.push("[Panel] Installing the project in pyproject.toml...");
                    place.step(rt, &[&pip[..], &["."]].concat(), false).await?;
                } else {
                    rt.push("[Panel] There's no requirements.txt, so no libraries were installed.");
                }
            }
            let main = main.ok_or("No main.py or bot.py was found. Upload your bot in Files, or set its main file in Config.")?;
            ready.args = vec!["./.venv/bin/python".into(), main];
        }
        "node" => {
            let text = read_small(dir, "package.json");
            let package: Value = match &text {
                Some(t) => serde_json::from_str(t).map_err(|e| format!("package.json has a mistake in it: {e}"))?,
                None => Value::Null,
            };
            let lock = read_small(dir, "package-lock.json");
            if let Some(t) = &text {
                let stamp = |lock: Option<String>| hash(&[ready.version.clone(), t.clone(), lock.unwrap_or_default()]);
                ready.stamp = stamp(lock.clone());
                if force || ready.stamp != cfg.bot_stamp || !dir.join("node_modules").exists() {
                    rt.push("[Panel] Installing the libraries in package.json...");
                    let quiet = ["--no-audit", "--no-fund", "--loglevel=error"];
                    place.step(rt, &[&["npm", if lock.is_some() { "ci" } else { "install" }][..], &quiet].concat(), false).await?;
                    std::fs::create_dir_all(dir.join("node_modules"))?;
                    // npm install writes package-lock.json.
                    ready.stamp = stamp(read_small(dir, "package-lock.json"));
                }
                if package["scripts"]["build"].is_string() {
                    rt.push("[Panel] Running the build script...");
                    place.step(rt, &["npm", "run", "build", "--silent"], false).await?;
                }
            }
            let from_package = || {
                let script = package["scripts"]["start"].as_str()?;
                Some(plain_node_script(script).unwrap_or_else(|| ["npm", "start", "--silent"].map(String::from).to_vec()))
            };
            let found = || {
                let named = package["main"].as_str().and_then(|m| check_main(m).ok()).filter(|m| is_file(dir, m));
                named.or_else(|| find_main(dir, &["index.js", "bot.js", "main.js", "index.mjs", "index.ts", "bot.ts", "main.ts", "src/index.js", "src/bot.js", "dist/index.js", "src/index.ts"], &[".js", ".mjs", ".cjs", ".ts"]))
            };
            ready.args = match main {
                Some(m) => vec!["node".into(), m],
                None => from_package().or_else(|| found().map(|m| vec!["node".into(), m])).ok_or("No index.js or start script was found. Upload your bot in Files, or set its main file in Config.")?,
            };
        }
        "rust" if is_file(dir, "Cargo.toml") => {
            rt.push("[Panel] Building the bot. Only what changed is built again...");
            let out = place.step(rt, &["cargo", "build", "--release", "--message-format=json-render-diagnostics"], true).await?;
            let built = cargo_programs(&out);
            let pick = main.as_deref().and_then(|m| m.rsplit('/').next()).map(|m| m.trim_end_matches(".rs")).and_then(|m| built.iter().find(|(n, _)| n == m)).or_else(|| built.first());
            let path = pick.map(|(_, p)| p.clone()).ok_or("The Cargo project built, but it has no program to run (no src/main.rs).")?;
            ready.args = vec![path];
        }
        "go" if is_file(dir, "go.mod") => {
            let stamp = |dir: &Path| hash(&[read_small(dir, "go.mod").unwrap_or_default(), read_small(dir, "go.sum").unwrap_or_default()]);
            if force || stamp(dir) != cfg.bot_stamp {
                rt.push("[Panel] Getting the libraries in go.mod...");
                place.step(rt, &["go", "mod", "tidy"], false).await?;
            }
            ready.stamp = stamp(dir);
            rt.push("[Panel] Building the bot. Only what changed is built again...");
            let folder = main.as_deref().and_then(|m| m.rsplit_once('/')).map(|(f, _)| format!("./{f}")).unwrap_or_else(|| ".".into());
            place.step(rt, &["go", "build", "-o", ".cache/bot", &folder], false).await?;
            ready.args = vec!["./.cache/bot".into()];
        }
        "jar" => {
            let jar = main.or_else(|| find_main(dir, &["bot.jar", "app.jar"], &[".jar"])).ok_or("No .jar was found. Upload your bot's .jar in Files. If there are several, set the main file in Config.")?;
            ready.args = vec!["java".into()];
            ready.args.extend(split_command(&cfg.java_args));
            ready.args.extend([format!("-Xmx{}M", crate::runtime::heap_mb(cfg.memory_mb)), "-XX:-UsePerfData".into(), "-jar".into(), jar]);
        }
        // Another program, or a Rust or Go bot that was uploaded already built.
        lang => {
            let start = main.or_else(|| find_program(dir)).or_else(|| if lang == "program" { find_main(dir, &["start.sh", "run.sh"], &[".sh"]) } else { None });
            let start = match (start, lang) {
                (Some(s), _) => s,
                (None, _) if !cfg.exec_command.trim().is_empty() => String::new(),
                (None, "rust") => return Err("No Cargo.toml was found. Upload your Cargo project in Files, or a program that's already built for Linux.".into()),
                (None, "go") => return Err("No go.mod was found. Upload your Go project in Files, or a program that's already built for Linux.".into()),
                _ => return Err("No program was found. Upload it in Files, and set its name as the main file in Config if there are several.".into()),
            };
            if !start.is_empty() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(dir.join(&start), std::fs::Permissions::from_mode(0o755))?;
                }
                ready.args = if start.ends_with(".sh") { vec!["sh".into(), start] } else { vec![format!("./{start}")] };
            }
        }
    }
    if !cfg.exec_command.trim().is_empty() {
        ready.args = split_command(&cfg.exec_command);
    }
    Ok(ready)
}

/// Programs that `cargo build` made: (name, path), from its JSON lines.
pub fn cargo_programs(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["reason"] == "compiler-artifact" && v["target"]["kind"].as_array().map(|k| k.iter().any(|x| x == "bin")).unwrap_or(false))
        .filter_map(|v| Some((v["target"]["name"].as_str()?.to_string(), v["executable"].as_str()?.to_string())))
        .collect()
}

/// Values that must not show in the console. Very short ones would hide ordinary text.
pub fn secrets(cfg: &ServerConfig) -> Vec<String> {
    cfg.bot_env.iter().filter(|v| v.secret && v.value.len() >= 6).map(|v| v.value.clone()).collect()
}

/// Remember the version and the library list that a setup ended with.
pub fn save_result(st: &AppState, id: &str, ready: &Ready) {
    let _ = st.store.write(|d| {
        if let Some(s) = d.servers.iter_mut().find(|s| s.id == id) {
            s.version = ready.version.clone();
            s.bot_stamp = ready.stamp.clone();
        }
    });
}

/// Set the bot up in the background, with progress in its console.
pub fn start_setup(st: &AppState, cfg: ServerConfig, force: bool) {
    let rt = st.manager.get(&cfg);
    rt.set_cancel(false);
    rt.set_status(Status::Installing);
    let st = st.clone();
    tokio::spawn(async move {
        let say = rt.clone();
        if let Err(e) = crate::disks::ready(&st, &cfg, move |l| say.push(l)).await {
            rt.push(format!("[Panel] Setup stopped: {e}"));
            rt.set_status(Status::Stopped);
            return;
        }
        match prepare(&st, &cfg, &rt, force).await {
            Ok(ready) => {
                save_result(&st, &cfg.id, &ready);
                let empty: Vec<&str> = cfg.bot_env.iter().filter(|v| v.secret && v.value.is_empty()).map(|v| v.name.as_str()).collect();
                rt.push(if empty.is_empty() {
                    "[Panel] The bot is ready. Press Start.".to_string()
                } else {
                    format!("[Panel] The bot is ready. Fill in {} in the Variables tab, then press Start.", empty.join(" and "))
                });
                rt.emit("install", "The bot was set up.");
            }
            Err(e) if e.to_string() == CANCELLED => rt.push("[Panel] Setup cancelled. It goes on when you press Start."),
            Err(e) => rt.push(format!("[Panel] Setup stopped: {e}")),
        }
        rt.set_status(Status::Stopped);
    });
}

// ---------- HTTP handlers ----------

/// The example's files and settings for a new bot.
pub fn first_files(cfg: &mut ServerConfig, example: bool) -> &'static [(&'static str, &'static str)] {
    cfg.stop_command = STOP_SIGNAL.into();
    cfg.shutdown_timeout = 20;
    cfg.count_players = false;
    cfg.backup_before_update = false;
    cfg.backup_exclude = REBUILT.iter().map(|s| s.to_string()).collect();
    let files = if example { starter(&cfg.flavor) } else { &[] };
    if !files.is_empty() {
        cfg.bot_env.push(EnvVar { name: "DISCORD_TOKEN".into(), value: String::new(), secret: true });
    }
    files
}

/// The stop "command" that means a Ctrl+C signal, like in a terminal.
pub const STOP_SIGNAL: &str = "^C";

fn variables_json(cfg: &ServerConfig) -> Value {
    json!({ "variables": cfg.bot_env.iter().map(|v| json!({ "name": v.name, "secret": v.secret, "set": !v.value.is_empty(), "value": if v.secret { "" } else { v.value.as_str() } })).collect::<Vec<_>>() })
}

fn bot(st: &AppState, user: &AuthUser, id: &str) -> ApiResult<ServerConfig> {
    user.require_server(id)?;
    let cfg = st.server(id)?;
    if cfg.edition == Edition::Bot { Ok(cfg) } else { Err(AppError::bad("Only bots have this")) }
}

pub async fn variables(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>) -> ApiResult<Json<Value>> {
    Ok(Json(variables_json(&bot(&st, &user, &id)?)))
}

#[derive(Deserialize)]
pub struct NewVar {
    name: String,
    /// Left out keeps the saved value.
    value: Option<String>,
    #[serde(default)]
    secret: bool,
}

#[derive(Deserialize)]
pub struct VarsBody {
    variables: Vec<NewVar>,
}

/// Work out the new list. A secret's old value is kept when no new one comes, but only as a secret.
pub fn merge_vars(old: &[EnvVar], new: Vec<NewVar>) -> std::result::Result<Vec<EnvVar>, String> {
    let mut out: Vec<EnvVar> = Vec::new();
    for n in new {
        let name = n.name.trim().to_string();
        if name.is_empty() || name.len() > 100 || name.starts_with(|c: char| c.is_ascii_digit()) || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!("\"{name}\" can't be a variable name. Use letters, numbers and _, like DISCORD_TOKEN."));
        }
        if RESERVED.contains(&name.as_str()) {
            return Err(format!("{name} is set by Rusty Panel Pro. Pick another name."));
        }
        if out.iter().any(|v| v.name == name) {
            return Err(format!("{name} is in the list twice"));
        }
        let value = match n.value {
            Some(v) if v.contains('\0') || v.len() > 20_000 => return Err(format!("The value of {name} is too long or has odd characters")),
            Some(v) => v.trim_end_matches(['\r', '\n']).to_string(),
            None => match old.iter().find(|v| v.name == name) {
                Some(v) if v.secret && !n.secret => return Err(format!("Type the value of {name} again to stop hiding it")),
                Some(v) => v.value.clone(),
                None => String::new(),
            },
        };
        out.push(EnvVar { name, value, secret: n.secret });
    }
    if out.len() > 100 { Err("That's too many variables".into()) } else { Ok(out) }
}

pub async fn save_variables(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>, Json(b): Json<VarsBody>) -> ApiResult<Json<Value>> {
    let cfg = bot(&st, &user, &id)?;
    let vars = merge_vars(&cfg.bot_env, b.variables).map_err(AppError::bad)?;
    let cfg = st.store.write(|d| {
        let s = d.servers.iter_mut().find(|s| s.id == id)?;
        s.bot_env = vars;
        Some(s.clone())
    })?;
    Ok(Json(variables_json(&cfg.ok_or_else(|| AppError::not_found("No such server"))?)))
}

/// Put uploaded files in the bot's folder: the contents of a .zip, or the files themselves.
/// Files that are already there and not in the upload stay.
pub fn place_upload(files: &[PathBuf], dir: &Path, room: u64) -> ApiResult<usize> {
    let mut n = 0;
    for f in files {
        let is_zip = f.extension().map(|x| x.eq_ignore_ascii_case("zip")).unwrap_or(false);
        if !is_zip {
            copy_in(f, dir, &f.file_name().unwrap_or_default().to_string_lossy())?;
            n += 1;
            continue;
        }
        let out = f.with_extension("unzipped");
        std::fs::File::open(f).map_err(Into::into).and_then(|z| crate::backups::unzip_into(z, &out, room)).map_err(|e| AppError::bad(format!("That .zip couldn't be opened ({e})")))?;
        // A zip often holds one folder with everything in it.
        let top: Vec<PathBuf> = std::fs::read_dir(&out).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        let root = if top.len() == 1 && top[0].is_dir() { top[0].clone() } else { out };
        let walk = walkdir::WalkDir::new(&root).into_iter().filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            e.depth() != 1 || !(REBUILT.contains(&name.as_ref()) || name == "venv" || name == "__MACOSX")
        });
        for e in walk.flatten().filter(|e| e.file_type().is_file()) {
            let rel = e.path().strip_prefix(&root).unwrap_or(e.path());
            copy_in(e.path(), dir, &rel.to_string_lossy())?;
            n += 1;
        }
    }
    if n == 0 { Err(AppError::bad("There were no files in that upload")) } else { Ok(n) }
}

fn copy_in(from: &Path, dir: &Path, rel: &str) -> ApiResult<()> {
    let to = crate::files::safe_join(dir, rel)?;
    if let Some(p) = to.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::copy(from, to)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn var(name: &str, value: Option<&str>, secret: bool) -> NewVar {
        NewVar { name: name.into(), value: value.map(String::from), secret }
    }

    #[test]
    fn finds_the_main_file() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(find_main(d.path(), &["main.py"], &[".py"]), None);
        std::fs::write(d.path().join("cool.py"), "").unwrap();
        assert_eq!(find_main(d.path(), &["main.py"], &[".py"]).as_deref(), Some("cool.py"));
        std::fs::write(d.path().join("other.py"), "").unwrap();
        assert_eq!(find_main(d.path(), &["main.py"], &[".py"]), None);
        std::fs::write(d.path().join("main.py"), "").unwrap();
        assert_eq!(find_main(d.path(), &["main.py"], &[".py"]).as_deref(), Some("main.py"));
        assert_eq!(check_main("./src\\bot.py").unwrap(), "src/bot.py");
        for bad in ["../x.py", "/etc/passwd", "-c", "a/../../b"] {
            assert!(check_main(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn node_start_scripts() {
        assert_eq!(plain_node_script("node --env-file=.env src/index.js").unwrap(), ["node", "--env-file=.env", "src/index.js"]);
        assert!(plain_node_script("tsc && node dist/index.js").is_none());
        assert!(plain_node_script("nodemon index.js").is_none());
        assert!(plain_node_script("node").is_none());
    }

    #[test]
    fn images_for_languages() {
        assert_eq!(image("python", "3.12"), ("python:3.12-slim".to_string(), "3.12".to_string()));
        assert_eq!(image("python", "9; rm -rf /").0, "python:3.14-slim");
        assert_eq!(image("program", "").0, "debian:trixie-slim");
    }

    #[test]
    fn variables_keep_secrets_hidden() {
        let old = vec![EnvVar { name: "TOKEN".into(), value: "abc123456".into(), secret: true }];
        assert_eq!(merge_vars(&old, vec![var("TOKEN", None, true)]).unwrap(), old);
        assert_eq!(merge_vars(&old, vec![var("TOKEN", Some("new"), true)]).unwrap()[0].value, "new");
        // Unticking "secret" must not show the old value.
        assert!(merge_vars(&old, vec![var("TOKEN", None, false)]).is_err());
        for bad in ["", "1A", "A B", "A=B", "PATH", "LD_PRELOAD"] {
            assert!(merge_vars(&[], vec![var(bad, Some("x"), false)]).is_err(), "{bad}");
        }
        assert!(merge_vars(&[], vec![var("A", None, false), var("A", None, false)]).is_err());
        let mut cfg = ServerConfig::new("b".into(), Edition::Bot, "python".into(), String::new(), 0, 512);
        cfg.bot_env = vec![old[0].clone(), EnvVar { name: "MODE".into(), value: "test".into(), secret: false }];
        let shown = variables_json(&cfg).to_string();
        assert!(!shown.contains("abc123456") && shown.contains("\"value\":\"test\""), "{shown}");
        assert_eq!(secrets(&cfg), ["abc123456"]);
    }

    #[test]
    fn uploads_stay_inside() {
        use std::io::Write;
        let d = tempfile::tempdir().unwrap();
        let (up, bot) = (d.path().join("up"), d.path().join("bot"));
        std::fs::create_dir_all(&up).unwrap();
        std::fs::create_dir_all(&bot).unwrap();
        std::fs::write(bot.join("data.db"), "keep").unwrap();
        let z = up.join("bot.zip");
        let mut w = zip::ZipWriter::new(std::fs::File::create(&z).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        for (n, t) in [("mybot/main.py", "print(1)"), ("mybot/cogs/a.py", "x"), ("mybot/.venv/bin/python", "no"), ("mybot/node_modules/x.js", "no")] {
            w.start_file(n, o).unwrap();
            w.write_all(t.as_bytes()).unwrap();
        }
        w.finish().unwrap();
        assert_eq!(place_upload(std::slice::from_ref(&z), &bot, u64::MAX).unwrap(), 2);
        assert!(bot.join("cogs/a.py").exists() && !bot.join(".venv").exists() && bot.join("data.db").exists());
        // A link that the bot made must not lead an upload out of its folder.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(d.path().join("not-there-yet.jar"), bot.join("evil.jar")).unwrap();
            let f = up.join("evil.jar");
            std::fs::write(&f, "x").unwrap();
            assert!(place_upload(&[f], &bot, u64::MAX).is_err());
            assert!(!d.path().join("not-there-yet.jar").exists());
        }
    }

    #[test]
    fn cargo_output() {
        let out = r#"{"reason":"compiler-artifact","target":{"kind":["lib"],"name":"serde"},"executable":null}
{"reason":"compiler-artifact","target":{"kind":["bin"],"name":"my-bot"},"executable":"/x/target/release/my-bot"}
{"reason":"build-finished","success":true}"#;
        assert_eq!(cargo_programs(out), [("my-bot".to_string(), "/x/target/release/my-bot".to_string())]);
    }
}
