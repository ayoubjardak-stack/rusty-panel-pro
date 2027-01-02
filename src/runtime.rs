//! Running servers in their containers: start, stop, console and players.

use crate::store::{Edition, ServerConfig};
use serde::Serialize;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::sync::{broadcast, mpsc};

const CONSOLE_LINES: usize = 1000;

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Stopped,
    Installing,
    Starting,
    Running,
    Stopping,
}

pub struct Runtime {
    pub status: Mutex<Status>,
    stdin: tokio::sync::Mutex<Option<crate::docker::Input>>,
    /// The id of its container while it runs.
    container: Mutex<Option<String>>,
    /// CPU in percent of one core, and memory in bytes.
    pub usage: Mutex<(f32, u64)>,
    /// Games: how to read the console, and how to talk to servers that don't take typed commands.
    game: Mutex<Option<Arc<crate::games::Talk>>>,
    /// max-players from its settings, read again now and then.
    max_players: Mutex<(Option<std::time::Instant>, Option<u32>)>,
    console: Mutex<VecDeque<String>>,
    pub tx: broadcast::Sender<String>,
    pub players: Mutex<BTreeSet<String>>,
    pub started_at: Mutex<Option<i64>>,
    edition: Mutex<Edition>,
    /// Server id and name, for webhooks.
    who: Mutex<(String, String)>,
    /// The panel's own notes about this server, like Bedrock players' Xbox IDs.
    notes: Mutex<Option<std::path::PathBuf>>,
    /// Set when the panel asked the server to stop, so the exit isn't taken for a crash.
    stop_requested: std::sync::atomic::AtomicBool,
    /// The panel stopped it because nobody was playing. Shown until it starts again.
    pub idle_stopped: std::sync::atomic::AtomicBool,
    /// Set by the Cancel button while a server is installing.
    cancel_install: std::sync::atomic::AtomicBool,
    /// Bots: values that are hidden in the console, like tokens.
    secrets: Mutex<Vec<String>>,
}

/// Lines from a program's output. Unlike tokio's own reader it takes text that isn't UTF-8, keeps
/// only the end state of progress bars, and cuts very long lines so they can't fill the memory.
pub struct Lines<R> {
    r: BufReader<R>,
}

const MAX_LINE: usize = 16 * 1024;

impl<R: AsyncRead + Unpin> Lines<R> {
    pub fn new(r: R) -> Self {
        Lines { r: BufReader::new(r) }
    }

    pub async fn next(&mut self) -> Option<String> {
        let mut line: Vec<u8> = Vec::new();
        loop {
            let chunk = match self.r.fill_buf().await {
                Ok(c) if !c.is_empty() => c,
                _ if line.is_empty() => return None,
                _ => break,
            };
            let end = chunk.iter().position(|b| *b == b'\n');
            let take = end.unwrap_or(chunk.len()).min(MAX_LINE - line.len());
            line.extend_from_slice(&chunk[..take]);
            let whole = end == Some(take);
            self.r.consume(take + whole as usize);
            if whole || line.len() >= MAX_LINE {
                break;
            }
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end_matches('\r');
        Some(text.rsplit('\r').next().unwrap_or(text).to_string())
    }
}

impl Runtime {
    fn new(edition: Edition) -> Self {
        let (tx, _) = broadcast::channel(512);
        Runtime {
            status: Mutex::new(Status::Stopped),
            stdin: tokio::sync::Mutex::new(None),
            container: Mutex::new(None),
            usage: Mutex::new((0.0, 0)),
            game: Mutex::new(None),
            max_players: Mutex::new((None, None)),
            console: Mutex::new(VecDeque::new()),
            tx,
            players: Mutex::new(BTreeSet::new()),
            started_at: Mutex::new(None),
            edition: Mutex::new(edition),
            who: Mutex::new((String::new(), String::new())),
            notes: Mutex::new(None),
            stop_requested: std::sync::atomic::AtomicBool::new(false),
            idle_stopped: std::sync::atomic::AtomicBool::new(false),
            cancel_install: std::sync::atomic::AtomicBool::new(false),
            secrets: Mutex::new(Vec::new()),
        }
    }

    pub fn status(&self) -> Status {
        *self.status.lock().unwrap()
    }

    pub fn set_status(&self, s: Status) {
        let old = std::mem::replace(&mut *self.status.lock().unwrap(), s);
        if old == Status::Starting && s == Status::Running {
            let bot = *self.edition.lock().unwrap() == Edition::Bot;
            self.emit("start", if bot { "The bot is running." } else { "The server is up and players can join." });
        }
        if s == Status::Stopped {
            *self.usage.lock().unwrap() = (0.0, 0);
        }
        let _ = self.tx.send(format!("\u{1}status:{}", serde_json::to_value(s).unwrap().as_str().unwrap()));
    }

    /// Send an event about this server to the webhooks.
    pub fn emit(&self, kind: &'static str, text: impl Into<String>) {
        let (id, name) = self.who.lock().unwrap().clone();
        crate::events::emit(kind, &id, &name, text);
    }

    /// How to talk to this game's server, while it runs.
    pub fn game(&self) -> Option<Arc<crate::games::Talk>> {
        self.game.lock().unwrap().clone()
    }

    /// Add a line to the console, and act on what it says: joins, leaves and chat.
    pub fn push(&self, line: impl Into<String>) {
        let line = self.show(line);
        let id = self.who.lock().unwrap().0.clone();
        crate::extensions::on_console(&id, &line);
        let edition = *self.edition.lock().unwrap();
        if edition == Edition::Bedrock && line.contains("Player connected: ") {
            if let (Some((name, xuid)), Some(dir)) = (crate::ops::xuid_from_line(&line), self.notes.lock().unwrap().clone()) {
                crate::ops::remember(&dir, &name, &xuid);
            }
        }
        if edition == Edition::Game {
            let change = self.game.lock().unwrap().as_ref().and_then(|g| g.players(&line));
            if let Some(c) = change {
                self.players_changed(c);
            }
        } else if let Some((name, text)) = parse_chat_line(&line, edition) {
            self.emit("chat", crate::discord::chat_text(&name, &text));
            crate::extensions::on_chat(&id, &name, &text);
        } else if let Some(change) = parse_player_line(&line, edition) {
            self.players_changed(change);
        }
    }

    fn players_changed(&self, change: PlayerChange) {
        let mut p = self.players.lock().unwrap();
        match change {
            PlayerChange::Joined(n) => {
                if p.insert(n.clone()) {
                    self.emit("join", format!("{n} joined the game."));
                }
            }
            PlayerChange::Left(n) => {
                if p.remove(&n) {
                    self.emit("leave", format!("{n} left the game."));
                }
            }
            PlayerChange::List(list) => {
                *p = list.into_iter().collect();
            }
        }
    }

    /// Lines the server printed while the panel was off: shown, and used to work out who is on,
    /// without sending any events.
    fn replay(&self, lines: Vec<String>) {
        let edition = *self.edition.lock().unwrap();
        for line in lines {
            let line = self.show(line);
            let change = if edition == Edition::Game { self.game.lock().unwrap().as_ref().and_then(|g| g.players(&line)) } else { parse_player_line(&line, edition) };
            let mut p = self.players.lock().unwrap();
            match change {
                Some(PlayerChange::Joined(n)) => {
                    p.insert(n);
                }
                Some(PlayerChange::Left(n)) => {
                    p.remove(&n);
                }
                Some(PlayerChange::List(l)) => *p = l.into_iter().collect(),
                None => {}
            }
        }
    }

    /// Add a line to the console history and send it to everyone watching. Returns the line as shown.
    pub fn show(&self, line: impl Into<String>) -> String {
        let mut line = line.into();
        for s in self.secrets.lock().unwrap().iter() {
            if line.contains(s.as_str()) {
                line = line.replace(s.as_str(), "********");
            }
        }
        {
            let mut c = self.console.lock().unwrap();
            if c.len() >= CONSOLE_LINES {
                c.pop_front();
            }
            c.push_back(line.clone());
        }
        let _ = self.tx.send(line.clone());
        line
    }

    pub fn history(&self) -> Vec<String> {
        self.console.lock().unwrap().iter().cloned().collect()
    }

    pub async fn send_command(&self, cmd: &str) -> Result<(), String> {
        let game = self.game.lock().unwrap().clone();
        if let Some(g) = game.filter(|g| !g.typed()) {
            if self.container().is_none() {
                return Err("The server isn't running".into());
            }
            for line in g.send(cmd.trim()).await? {
                self.push(line);
            }
            return Ok(());
        }
        let mut guard = self.stdin.lock().await;
        let stdin = guard.as_mut().ok_or("The server isn't running")?;
        stdin.write_all(format!("{}\n", cmd.trim_end()).as_bytes()).await.map_err(|e| e.to_string())?;
        stdin.flush().await.map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Values that must not show in the console from now on.
    pub fn hide(&self, secrets: Vec<String>) {
        *self.secrets.lock().unwrap() = secrets;
    }

    pub fn cancel_requested(&self) -> bool {
        self.cancel_install.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn set_cancel(&self, on: bool) {
        self.cancel_install.store(on, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn container(&self) -> Option<String> {
        self.container.lock().unwrap().clone()
    }

    pub fn kill(&self) {
        self.stop_requested.store(true, std::sync::atomic::Ordering::SeqCst);
        self.signal("SIGKILL");
    }

    fn signal(&self, signal: &'static str) {
        if let Some(id) = self.container() {
            tokio::spawn(async move { crate::docker::signal(&id, signal).await.map_err(|e| e.to_string()) });
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum PlayerChange {
    Joined(String),
    Left(String),
    List(Vec<String>),
}

/// Read joins and leaves from a console line.
pub fn parse_player_line(line: &str, edition: Edition) -> Option<PlayerChange> {
    match edition {
        Edition::Bot | Edition::Game => None,
        Edition::Java => {
            // Velocity: "[12:00:00 INFO]: [connected player] Ayub (/1.2.3.4:5) has connected"
            if let Some((_, rest)) = line.split_once("]: [connected player] ") {
                let (name, what) = rest.split_once(" (")?;
                if what.contains(") has connected") {
                    return valid_name(name).map(PlayerChange::Joined);
                }
                if what.contains(") has disconnected") {
                    return valid_name(name).map(PlayerChange::Left);
                }
                return None;
            }
            let msg = line.rsplit_once("]: ").map(|(_, m)| m).unwrap_or(line).trim();
            if let Some(n) = msg.strip_suffix(" joined the game") {
                return valid_name(n).map(PlayerChange::Joined);
            }
            if let Some(n) = msg.strip_suffix(" left the game") {
                return valid_name(n).map(PlayerChange::Left);
            }
            // WaterdogPE: "[/1.2.3.4:5|Ayub] <-> Upstream has connected (...)"
            if let Some((head, _)) = line.split_once("] <-> Upstream has connected") {
                return valid_name(head.rsplit('|').next().unwrap_or("")).map(PlayerChange::Joined);
            }
            if let Some((head, _)) = line.split_once("] -> Upstream has disconnected") {
                return valid_name(head.rsplit('|').next().unwrap_or("")).map(PlayerChange::Left);
            }
            // "There are 2 of a max of 20 players online: Steve, Alex"
            if msg.starts_with("There are ") && msg.contains("players online:") {
                let list = msg.split_once("players online:").map(|(_, l)| l).unwrap_or("");
                // "list uuids" adds " (uuid)" after each name; keep the name alone.
                let names = list
                    .split(',')
                    .map(|n| {
                        let n = n.trim();
                        match n.rsplit_once(" (") {
                            Some((name, rest)) if rest.ends_with(')') => name.trim(),
                            _ => n,
                        }
                    })
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect();
                return Some(PlayerChange::List(names));
            }
            None
        }
        Edition::Bedrock => {
            // BetterAltay: "12:00:00 Server|INFO > Ayub joined the game"
            // PocketMine: "[12:00:00.123] [Server thread/INFO]: Ayub joined the game"
            let msg = php_message(line).unwrap_or(line).trim();
            // Chat, which can say anything.
            if msg.starts_with(['<', '[', '*']) && msg != line {
                return None;
            }
            if let Some(n) = msg.strip_suffix(" joined the game") {
                return valid_name(n).map(PlayerChange::Joined);
            }
            if let Some(n) = msg.strip_suffix(" left the game") {
                return valid_name(n).map(PlayerChange::Left);
            }
            if let Some((_, rest)) = line.split_once("Player connected: ") {
                return valid_name(rest.split(',').next().unwrap_or("")).map(PlayerChange::Joined);
            }
            if let Some((_, rest)) = line.split_once("Player disconnected: ") {
                return valid_name(rest.split(',').next().unwrap_or("")).map(PlayerChange::Left);
            }
            None
        }
    }
}

/// What PocketMine or BetterAltay says in a console line, after its time and level.
fn php_message(line: &str) -> Option<&str> {
    let pocketmine = line.starts_with('[').then(|| line.split_once("]: ")).flatten().filter(|(head, _)| head.contains("] ["));
    pocketmine.or_else(|| line.split_once(" > ")).map(|(_, m)| m)
}

/// Read a chat message from a console line: (player, text). Bedrock Dedicated Server doesn't
/// print chat, so it has none.
pub fn parse_chat_line(line: &str, edition: Edition) -> Option<(String, String)> {
    let msg = match edition {
        Edition::Java => line.split_once("]: ").map(|(_, m)| m)?,
        Edition::Bedrock => php_message(line)?,
        Edition::Bot | Edition::Game => return None,
    };
    let msg = msg.strip_prefix("[Not Secure] ").unwrap_or(msg);
    let (name, text) = msg.strip_prefix('<')?.split_once("> ")?;
    let text = text.trim();
    if text.is_empty() { None } else { valid_name(name).map(|n| (n, text.to_string())) }
}

fn valid_name(n: &str) -> Option<String> {
    let n = n.trim();
    if n.is_empty() || n.len() > 32 || n.contains(' ') && n.split(' ').count() > 3 {
        None
    } else {
        Some(n.to_string())
    }
}

/// A server that exited on its own: (server id, exit code).
pub type CrashEvent = (String, Option<i32>);

#[derive(Default)]
pub struct Manager {
    runtimes: Mutex<HashMap<String, Arc<Runtime>>>,
    crash_tx: Mutex<Option<mpsc::UnboundedSender<CrashEvent>>>,
}

impl Manager {
    pub fn set_crash_sender(&self, tx: mpsc::UnboundedSender<CrashEvent>) {
        *self.crash_tx.lock().unwrap() = Some(tx);
    }

    pub fn get(&self, cfg: &ServerConfig) -> Arc<Runtime> {
        let mut map = self.runtimes.lock().unwrap();
        let rt = map.entry(cfg.id.clone()).or_insert_with(|| Arc::new(Runtime::new(cfg.edition))).clone();
        *rt.edition.lock().unwrap() = cfg.edition;
        *rt.who.lock().unwrap() = (cfg.id.clone(), cfg.name.clone());
        if let Some(st) = crate::STATE.get() {
            *rt.notes.lock().unwrap() = Some(st.notes_dir(&cfg.id));
        }
        rt
    }

    pub fn existing(&self, id: &str) -> Option<Arc<Runtime>> {
        self.runtimes.lock().unwrap().get(id).cloned()
    }

    pub fn remove(&self, id: &str) {
        self.runtimes.lock().unwrap().remove(id);
    }

    pub fn all(&self) -> Vec<Arc<Runtime>> {
        self.runtimes.lock().unwrap().values().cloned().collect()
    }

    pub async fn start(&self, cfg: &ServerConfig) -> Result<(), String> {
        let st = crate::STATE.get().ok_or("The panel isn't ready")?;
        crate::limits::may_start(st, cfg).await?;
        let rt = self.get(cfg);
        {
            let mut status = rt.status.lock().unwrap();
            if *status != Status::Stopped {
                return Err(format!("The server is {:?}, not stopped", *status).to_lowercase());
            }
            *status = Status::Installing;
        }
        rt.idle_stopped.store(false, std::sync::atomic::Ordering::Relaxed);
        let _ = rt.tx.send("\u{1}status:installing".into());
        rt.stop_requested.store(false, std::sync::atomic::Ordering::SeqCst);
        rt.set_cancel(false);
        let crash_tx = self.crash_tx.lock().unwrap().clone();
        let say = rt.clone();
        // The limit as it is now, which can be newer than what the caller knew.
        let now = st.server(&cfg.id).map_err(|e| e.message);
        let ready = match &now {
            Ok(c) => crate::disks::ready(st, c, move |l| say.push(l)).await,
            Err(e) => Err(e.clone()),
        };
        let started = match ready {
            Ok(()) => launch(st, cfg, &rt, crash_tx).await,
            Err(e) => Err(e),
        };
        match started {
            Ok(()) => Ok(()),
            Err(e) => {
                let cancelled = e == crate::install::CANCELLED;
                rt.set_cancel(false);
                rt.push(if cancelled { "[Panel] Start cancelled.".to_string() } else { format!("[Panel] Could not start: {e}") });
                rt.set_status(Status::Stopped);
                Err(e)
            }
        }
    }

    /// Take over a server that kept running while the panel was off.
    pub async fn adopt(&self, cfg: &ServerConfig, a: crate::docker::Attached, started: i64, lines: Vec<String>) {
        let rt = self.get(cfg);
        *rt.secrets.lock().unwrap() = crate::bots::secrets(cfg);
        if cfg.edition == Edition::Game {
            if let Some(st) = crate::STATE.get() {
                *rt.game.lock().unwrap() = crate::games::talk(st, cfg, &a.id).await.ok().map(Arc::new);
            }
        }
        rt.replay(lines);
        let crash_tx = self.crash_tx.lock().unwrap().clone();
        *rt.status.lock().unwrap() = Status::Running;
        follow(cfg, &rt, a, started, crash_tx).await;
        rt.push("[Panel] The panel restarted. The server kept running.");
        if cfg.edition == Edition::Java && !matches!(cfg.flavor.as_str(), "velocity" | "waterdogpe" | "pumpkin") {
            let _ = rt.send_command("list").await;
        }
    }

    /// Ask the server to stop, and kill it if it hasn't stopped after the timeout.
    /// Uses the server's own stop command and shutdown timeout unless `timeout` is given.
    pub async fn stop(&self, cfg: &ServerConfig, timeout: Option<Duration>) -> Result<(), String> {
        let rt = self.get(cfg);
        match rt.status() {
            Status::Stopped => return Ok(()),
            Status::Installing => return Err("The server is still installing".into()),
            _ => {}
        }
        let timeout = timeout.unwrap_or(Duration::from_secs(cfg.shutdown_timeout.clamp(5, 3600) as u64));
        rt.stop_requested.store(true, std::sync::atomic::Ordering::SeqCst);
        rt.set_status(Status::Stopping);
        let what = if cfg.edition == Edition::Bot { "bot" } else { "server" };
        rt.push(format!("[Panel] Stopping the {what}..."));
        let stop_cmd = if cfg.stop_command.trim().is_empty() { "stop" } else { cfg.stop_command.trim() };
        let by_signal = stop_cmd == crate::bots::STOP_SIGNAL;
        if by_signal {
            rt.signal("SIGINT");
        } else if rt.send_command(stop_cmd).await.is_err() {
            rt.kill();
        }
        let started = tokio::time::Instant::now();
        let deadline = started + timeout;
        let mut asked_again = !by_signal && cfg.edition != Edition::Game;
        while rt.status() != Status::Stopped {
            if !asked_again && started.elapsed() > timeout / 2 {
                asked_again = true;
                rt.signal("SIGTERM");
            }
            if tokio::time::Instant::now() > deadline {
                rt.push(format!("[Panel] The {what} didn't stop in time, so it was killed."));
                rt.kill();
                tokio::time::sleep(Duration::from_secs(2)).await;
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Ok(())
    }
}

/// Split a command line into words, keeping "quoted parts" together.
pub fn split_command(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut has = false;
    for c in line.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                has = true;
            }
            (None, c) if c.is_whitespace() => {
                if has || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if has || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// How much of the server's memory its game world may use. Java itself needs some on top, and the
/// container's limit covers both.
pub fn heap_mb(memory_mb: u32) -> u32 {
    memory_mb.saturating_sub((memory_mb / 5).clamp(256, 2048) + 128).max(memory_mb / 2)
}

/// The program and arguments Rusty Panel Pro uses for this server type when no command is set.
pub fn default_launch(cfg: &ServerConfig, dir: &Path) -> Result<Vec<String>, String> {
    match cfg.edition {
        // Worked out by bots::prepare each time a bot starts.
        Edition::Bot => Err("Bots are started another way".into()),
        Edition::Game => Ok(vec!["/bin/sh".into(), "/game/start.sh".into()]),
        Edition::Bedrock if cfg.flavor == "betteraltay" => {
            if !dir.join("BetterAltay.phar").exists() || !dir.join("bin/php7/bin/php").exists() {
                return Err("The BetterAltay files are missing. Install them in Update Center.".into());
            }
            Ok(vec!["./bin/php7/bin/php".into(), "BetterAltay.phar".into(), "--no-wizard".into(), "--disable-ansi".into()])
        }
        Edition::Bedrock if cfg.flavor == "pocketmine" => {
            if !dir.join("PocketMine-MP.phar").exists() || !dir.join("bin/php7/bin/php").exists() {
                return Err("The PocketMine-MP files are missing. Install them in Update Center.".into());
            }
            Ok(vec!["./bin/php7/bin/php".into(), "PocketMine-MP.phar".into(), "--no-wizard".into(), "--disable-ansi".into()])
        }
        Edition::Bedrock => {
            let exe = if cfg!(windows) { "bedrock_server.exe" } else { "bedrock_server" };
            if !dir.join(exe).exists() {
                return Err("The Bedrock server files are missing. Install them in Update Center.".into());
            }
            Ok(vec![if cfg!(windows) { exe.to_string() } else { format!("./{exe}") }])
        }
        Edition::Java if cfg.flavor == "pumpkin" => {
            let exe = crate::flavors::pumpkin_exe(dir);
            if !exe.exists() {
                return Err("The Pumpkin program is missing. Install it in Update Center.".into());
            }
            Ok(vec![if cfg!(windows) { "pumpkin.exe".into() } else { "./pumpkin".into() }])
        }
        Edition::Java => {
            let mut args = vec!["java".to_string()];
            args.extend(split_command(&cfg.java_args));
            let heap = heap_mb(cfg.memory_mb);
            args.push(format!("-Xms{}M", heap.min(1024)));
            args.push(format!("-Xmx{heap}M"));
            if let Some(file) = crate::flavors::modloader_args_file(dir, &cfg.flavor) {
                if dir.join("user_jvm_args.txt").exists() {
                    args.push("@user_jvm_args.txt".into());
                }
                args.push(format!("@{file}"));
            } else {
                let jar = if cfg.flavor == "quilt" && dir.join("quilt-server-launch.jar").exists() { "quilt-server-launch.jar" } else { "server.jar" };
                if !dir.join(jar).exists() {
                    return Err("server.jar is missing. Install the server or upload a jar in Update Center.".into());
                }
                args.push("-jar".into());
                args.push(jar.into());
            }
            if cfg.flavor != "velocity" {
                args.push("nogui".into());
            }
            Ok(args)
        }
    }
}

/// The command shown in Config, as the panel would run it.
pub fn launch_line(cfg: &ServerConfig, dir: &Path) -> String {
    if !cfg.exec_command.trim().is_empty() {
        return cfg.exec_command.trim().to_string();
    }
    match default_launch(cfg, dir) {
        Ok(a) => a.iter().map(|x| if x.contains(' ') { format!("\"{x}\"") } else { x.clone() }).collect::<Vec<_>>().join(" "),
        Err(_) => String::new(),
    }
}

/// What a server's settings files need to know about the rest of the panel.
#[derive(Default)]
pub struct Facts {
    /// Proxies: names and addresses of the servers behind it, in order.
    pub backends: Vec<(String, String)>,
    pub behind_waterdog: bool,
    /// The Velocity proxy in front of this server, and its secret.
    pub velocity: Option<(String, String)>,
}

/// Keep the server's own settings in step with the panel's. Runs as the server's own user.
fn configure(cfg: &ServerConfig, dir: &Path, f: &Facts, say: &dyn Fn(String)) -> Result<(), String> {
    // Keep the port in the server's own settings in step with the panel's setting.
    match (cfg.edition, cfg.flavor.as_str()) {
        (Edition::Bot | Edition::Game, _) => {}
        (Edition::Java, "pumpkin") => {
            crate::flavors::set_toml_address(&dir.join("pumpkin.toml"), "networking.java", "address", cfg.port).map_err(|e| e.to_string())?;
            if cfg.bedrock_port > 0 {
                crate::flavors::set_pumpkin_bedrock(&dir.join("pumpkin.toml"), cfg.bedrock_port).map_err(|e| e.to_string())?;
            }
        }
        (Edition::Java, "waterdogpe") => {
            let backends = &f.backends;
            crate::proxy::prepare_waterdog(dir, cfg.port, backends, cfg.proxy_everyone_server, &cfg.proxy_server_players).map_err(|e| format!("Couldn't write WaterdogPE's config.yml: {e}"))?;
            if backends.is_empty() {
                say("[Panel] No servers are picked for this proxy yet. Pick them in Config, under Servers behind this proxy.".into());
            } else {
                say(format!("[Panel] Servers behind this proxy: {}. Players join {} first.", backends.iter().map(|b| b.0.as_str()).collect::<Vec<_>>().join(", "), backends[0].0));
            }
        }
        (Edition::Java, "velocity") => {
            let backends = &f.backends;
            crate::velocity::prepare_proxy(dir, cfg.port, backends).map_err(|e| format!("Couldn't write velocity.toml: {e}"))?;
            if backends.is_empty() {
                say("[Panel] No servers are picked for this proxy. Pick them in Config, under Servers behind this proxy, or write them in velocity.toml yourself.".into());
            } else {
                say(format!("[Panel] Servers behind this proxy: {}. Players join {} first.", backends.iter().map(|b| b.0.as_str()).collect::<Vec<_>>().join(", "), backends[0].0));
            }
        }
        _ => {
            let mut pairs = vec![("server-port", cfg.port.to_string())];
            let props = dir.join("server.properties");
            if cfg.edition == Edition::Bedrock && cfg.flavor == "bedrock" && cfg.beta_apis {
                let dat = crate::addons::world_dir(dir).join("level.dat");
                if dat.exists() {
                    match crate::nbt::enable_beta_apis(&dat) {
                        Ok(true) => say("[Panel] Turned on Beta APIs for this world.".into()),
                        Ok(false) => {}
                        Err(e) => say(format!("[Panel] Couldn't turn on Beta APIs in the world's level.dat: {e}")),
                    }
                } else {
                    say("[Panel] Beta APIs turns on for this world the next time the server starts, once Bedrock has made the world.".into());
                }
            }
            if cfg.edition == Edition::Bedrock {
                // Behind a WaterdogPE proxy, the proxy checks Xbox sign-ins and this server takes
                // players from it. Turned back on when it's no longer behind a proxy.
                let behind = f.behind_waterdog;
                let php = crate::flavors::php_api(&cfg.flavor).is_some();
                let key = if php { "xbox-auth" } else { "online-mode" };
                let (off, on) = if php { ("off", "on") } else { ("false", "true") };
                let marker = dir.join(".rusty-proxy-auth");
                if behind {
                    pairs.push((key, off.to_string()));
                    let _ = crate::jail::write(&marker, "Rusty Panel Pro turned off the Xbox sign-in check because a WaterdogPE proxy is in front of this server.\n");
                    say("[Panel] This server is behind a WaterdogPE proxy, so the proxy checks Xbox sign-ins and this server trusts it.".into());
                } else if marker.exists() {
                    pairs.push((key, on.to_string()));
                    let _ = std::fs::remove_file(&marker);
                    say("[Panel] This server isn't behind a proxy any more, so it checks Xbox sign-ins itself again.".into());
                }
            }
            if cfg.edition == Edition::Java && crate::velocity::can_be_behind(&cfg.flavor) {
                match crate::velocity::prepare_backend(dir, f.velocity.as_ref().map(|v| v.1.as_str())).map_err(|e| format!("Couldn't connect this server to its proxy: {e}"))? {
                    Some(true) => {
                        pairs.push(("online-mode", "false".into()));
                        say(format!("[Panel] This server is behind the Velocity proxy {}. The proxy checks Minecraft accounts, and players can only join through it.", f.velocity.as_ref().map(|v| v.0.as_str()).unwrap_or_default()));
                    }
                    Some(false) => {
                        pairs.push(("online-mode", "true".into()));
                        say("[Panel] This server isn't behind a proxy any more, so it checks Minecraft accounts itself again.".into());
                    }
                    None => {}
                }
            }
            if cfg.flavor == "pocketmine" {
                pairs.push(("server-portv6", (cfg.port as u32 + 1).min(65535).to_string()));
                crate::flavors::prepare_pocketmine(dir, cfg.port, cfg.public_ip.trim()).map_err(|e| format!("Couldn't set up PocketMine-MP: {e}"))?;
            }
            if cfg.edition == Edition::Bedrock && crate::flavors::php_api(&cfg.flavor).is_none() {
                pairs.push(("server-portv6", (cfg.port as u32 + 1).min(65535).to_string()));
                // Newer Bedrock servers (NetherNet) also use a UDP port setting of their own.
                if property(&props, "server-udp-ports").is_some() {
                    pairs.push(("server-udp-ports", cfg.port.to_string()));
                }
                let ip = cfg.public_ip.trim();
                if !ip.is_empty() {
                    pairs.push(("server-public-ip", ip.to_string()));
                } else if property(&props, "server-public-ip").map(|v| !v.trim().is_empty()).unwrap_or(false) {
                    pairs.push(("server-public-ip", String::new()));
                }
            }
            set_properties(&props, &pairs).map_err(|e| e.to_string())?;
            if cfg.flavor == "crossplay" && !cfg.version.is_empty() {
                let max = crate::update::crossplay_max_cached();
                if !crate::update::within(&cfg.version, &max) {
                    say(format!("[Panel] Geyser doesn't work with Minecraft {} yet (it works up to {max}), so Bedrock players can't join this server for now. Java players can. When Geyser is updated, open Update Center and press Update to get the new Geyser. Or make a new Java + Bedrock server, which uses Minecraft {max}.", cfg.version));
                }
            }
            if cfg.flavor == "crossplay" && cfg.bedrock_port > 0 {
                if dir.join("plugins/Geyser-Spigot/config.yml").exists() {
                    crate::flavors::set_geyser_config(dir, cfg.bedrock_port).map_err(|e| e.to_string())?;
                } else {
                    say(format!("[Panel] Geyser makes its settings on this first start. Restart the server once when it's up, so Bedrock players can join on port {} without a Java account.", cfg.bedrock_port));
                }
            }
        }
    }
    Ok(())
}

/// The image for servers that aren't Java: a small Ubuntu with the libraries Bedrock needs.
fn base_image() -> String {
    std::env::var("RPP_BASE_IMAGE").unwrap_or_else(|_| "eclipse-temurin:21-jre".into())
}

/// Get everything ready and start the server's container.
async fn launch(st: &crate::AppState, cfg: &ServerConfig, rt: &Arc<Runtime>, crash_tx: Option<mpsc::UnboundedSender<CrashEvent>>) -> Result<(), String> {
    let jail = st.jail(cfg);
    let dir = st.server_dir(&cfg.id);
    let mut env: Vec<(String, String)> = Vec::new();
    let mut read = Vec::new();
    let (image, args);
    let mut cfg = cfg.clone();
    match cfg.edition {
        Edition::Bot => {
            let ready = crate::bots::prepare(st, &cfg, rt, false).await.map_err(|e| e.to_string())?;
            crate::bots::save_result(st, &cfg.id, &ready);
            // The variables may have been changed while the bot was being built.
            cfg = st.server(&cfg.id).unwrap_or(cfg);
            (image, args) = (ready.image, ready.args);
            env = ready.env;
        }
        Edition::Game => {
            let run = crate::games::prepare(st, &cfg)?;
            (image, args, env, read) = (run.image, run.args, run.env, run.read);
        }
        _ => {
            image = if cfg.edition == Edition::Java && cfg.flavor != "pumpkin" {
                crate::java::image(&cfg)
            } else if cfg.edition == Edition::Bedrock && crate::flavors::emulated(&cfg.flavor, crate::docker::ARCH) {
                crate::flavors::box64_image()
            } else {
                base_image()
            };
            let own = if cfg.exec_command.trim().is_empty() { default_launch(&cfg, &dir)? } else { split_command(&cfg.exec_command) };
            if cfg.edition == Edition::Bedrock && crate::flavors::emulated(&cfg.flavor, crate::docker::ARCH) {
                args = crate::flavors::through_box64(own);
                env.extend(crate::flavors::BOX64_ENV.iter().map(|(k, v)| (k.to_string(), v.to_string())));
                rt.push("[Panel] Mojang makes this server for x64 computers, and this one is ARM. Box64 translates it while it runs, so it's slower.");
                if crate::flavors::big_pages() {
                    rt.push(format!("[Panel] {}", crate::flavors::BIG_PAGES));
                }
            } else {
                args = own;
                if cfg.edition == Edition::Bedrock {
                    env.push(("LD_LIBRARY_PATH".into(), "/data".into()));
                }
            }
        }
    }
    *rt.secrets.lock().unwrap() = crate::bots::secrets(&cfg);
    crate::docker::ensure_image(&image, false, rt).await.map_err(|e| e.to_string())?;
    if rt.cancel_requested() {
        return Err(crate::install::CANCELLED.into());
    }
    rt.set_status(Status::Starting);

    let networks = crate::links::prepare(st, &cfg).await.map_err(|e| e.to_string())?;
    let facts = crate::links::facts(st, &cfg).await?;
    let (c, r) = (cfg.clone(), rt.clone());
    jail.sync(move |dir| configure(&c, dir, &facts, &|line| r.push(line))).await??;

    let spec = crate::docker::Spec { server: cfg.id.clone(), image, uid: cfg.uid, args, env, dir, read, memory_mb: cfg.memory_mb, cpu: cfg.cpu, ports: crate::ports::container_ports(st, &cfg), networks };
    rt.players.lock().unwrap().clear();
    rt.push(format!("[Panel] Starting {} ({})", cfg.name, cfg.flavor));
    let a = crate::docker::start(&spec).await.map_err(|e| e.to_string())?;
    *rt.game.lock().unwrap() = match cfg.edition {
        Edition::Game => Some(Arc::new(crate::games::talk(st, &cfg, &a.id).await?)),
        _ => None,
    };
    follow(&cfg, rt, a, chrono::Utc::now().timestamp(), crash_tx).await;
    Ok(())
}

/// Read what the server prints until it ends.
async fn follow(cfg: &ServerConfig, rt: &Arc<Runtime>, a: crate::docker::Attached, started: i64, crash_tx: Option<mpsc::UnboundedSender<CrashEvent>>) {
    let is_bot = cfg.edition == Edition::Bot;
    let crate::docker::Attached { id, input, mut out, mut err } = a;
    *rt.container.lock().unwrap() = Some(id.clone());
    *rt.started_at.lock().unwrap() = Some(started);
    *rt.stdin.lock().await = Some(input);

    let mut ready_markers: Vec<String> = match cfg.edition {
        Edition::Java => vec!["Done (", "For help, type \"help\"", "Started server", "Server started", "Listening on", "listening on"],
        Edition::Bedrock => vec!["Server started.", "Done ("],
        Edition::Bot | Edition::Game => vec![],
    }
    .into_iter()
    .map(String::from)
    .collect();
    let game = rt.game.lock().unwrap().clone();
    ready_markers.extend(game.as_ref().and_then(|g| g.ready.clone()));
    let has_marker = !ready_markers.is_empty();
    let r1 = rt.clone();
    let ops_notes = if cfg.edition == Edition::Bedrock && cfg.flavor == "bedrock" { rt.notes.lock().unwrap().clone() } else { None };
    tokio::spawn(async move {
        while let Some(line) = out.next().await {
            if r1.status() == Status::Starting && ready_markers.iter().any(|m| line.contains(m.as_str())) {
                r1.push(line);
                r1.set_status(Status::Running);
                continue;
            }
            let reop = ops_notes.as_ref().and_then(|n| crate::ops::spawned_name(&line).map(|name| (n, name)));
            r1.push(line);
            if let Some((_, name)) = reop.filter(|(n, name)| crate::ops::name_ops(n).iter().any(|o| o.eq_ignore_ascii_case(name))) {
                let quoted = if name.contains(' ') { format!("\"{name}\"") } else { name.clone() };
                r1.push(format!("[Panel] {name} is an operator in Rusty Panel Pro, so they're made op again."));
                let _ = r1.send_command(&format!("op {quoted}")).await;
            }
        }
    });
    let r2 = rt.clone();
    tokio::spawn(async move {
        while let Some(line) = err.next().await {
            r2.push(line);
        }
    });

    // If a server never prints a line the panel knows, call it running after a while anyway.
    // A bot has no such line, so it's running when it's still there after a moment.
    let (r4, id4) = (rt.clone(), id.clone());
    let patience = if is_bot { 2 } else if cfg.edition == Edition::Game && has_marker { 1800 } else if cfg.edition == Edition::Game { 20 } else { 120 };
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(patience)).await;
        if r4.status() == Status::Starting && r4.container().as_deref() == Some(&id4) {
            r4.set_status(Status::Running);
        }
    });

    let (r5, id5) = (rt.clone(), id.clone());
    tokio::spawn(async move { crate::docker::watch(&id5, |cpu, mem| *r5.usage.lock().unwrap() = (cpu, mem)).await });

    if let Some(g) = game.filter(|g| g.asks_for_players()) {
        let (r6, id6) = (rt.clone(), id.clone());
        tokio::spawn(async move {
            while r6.container().as_deref() == Some(&id6) {
                tokio::time::sleep(Duration::from_secs(20)).await;
                if let Some(now) = g.who_is_on().await {
                    let before = r6.players.lock().unwrap().clone();
                    for n in before.iter().filter(|n| !now.contains(n)) {
                        r6.players_changed(PlayerChange::Left(n.clone()));
                    }
                    for n in now.iter().filter(|n| !before.contains(*n)) {
                        r6.players_changed(PlayerChange::Joined(n.clone()));
                    }
                }
            }
        });
    }

    let r3 = rt.clone();
    let server_id = cfg.id.clone();
    let memory = cfg.memory_mb;
    let what = if is_bot { "bot" } else { "server" };
    let name = if is_bot { "Bot" } else { "Server" };
    tokio::spawn(async move {
        let end = crate::docker::wait(&id).await;
        // Its last lines can arrive just after it ends.
        tokio::time::sleep(Duration::from_millis(300)).await;
        *r3.stdin.lock().await = None;
        *r3.container.lock().unwrap() = None;
        *r3.started_at.lock().unwrap() = None;
        r3.players.lock().unwrap().clear();
        if end.out_of_memory {
            r3.push(format!("[Panel] The {what} needed more than its {memory} MB of memory, so Linux stopped it. Give it more memory in Config."));
        }
        match end.code {
            Some(c) => r3.push(format!("[Panel] {name} stopped (exit code {c}).")),
            None => r3.push(format!("[Panel] {name} stopped.")),
        }
        let asked = r3.stop_requested.swap(false, std::sync::atomic::Ordering::SeqCst);
        r3.set_status(Status::Stopped);
        if asked {
            r3.emit("stop", format!("The {what} was stopped."));
        }
        if !asked {
            if let Some(tx) = crash_tx {
                let _ = tx.send((server_id, end.code));
            }
        }
    });
}

/// max-players from server.properties. Read at most every 20 seconds, and as the server's user.
pub fn max_players(st: &crate::AppState, cfg: &ServerConfig) -> Option<u32> {
    match cfg.edition {
        Edition::Bot => return None,
        // Games name their setting this way.
        Edition::Game => return cfg.bot_env.iter().find(|v| v.name == "MAX_PLAYERS").and_then(|v| v.value.parse().ok()),
        _ => {}
    }
    let rt = st.manager.get(cfg);
    let mut m = rt.max_players.lock().unwrap();
    if m.0.map(|t| t.elapsed() > Duration::from_secs(20)).unwrap_or(true) {
        m.0 = Some(std::time::Instant::now());
        let (jail, r) = (st.jail(cfg), rt.clone());
        tokio::spawn(async move {
            if let Ok(v) = jail.sync(|dir| property(&dir.join("server.properties"), "max-players").and_then(|v| v.trim().parse().ok())).await {
                r.max_players.lock().unwrap().1 = v;
            }
        });
    }
    m.1
}

/// Set keys in a server.properties file, keeping every other line as it was.
pub fn set_properties(path: &Path, pairs: &[(&str, String)]) -> std::io::Result<()> {
    let text = crate::jail::read_to_string(path).unwrap_or_default();
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    for (k, v) in pairs {
        let prefix = format!("{k}=");
        match lines.iter_mut().find(|l| l.trim_start().starts_with(&prefix)) {
            Some(l) => *l = format!("{k}={v}"),
            None => lines.push(format!("{k}={v}")),
        }
    }
    crate::jail::write(path, lines.join("\n") + "\n")
}

pub fn read_properties(path: &Path) -> Vec<(String, String)> {
    crate::jail::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once('=').map(|(k, v)| (k.trim().to_string(), v.to_string())))
        .collect()
}

pub fn property(path: &Path, key: &str) -> Option<String> {
    read_properties(path).into_iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(c: Option<PlayerChange>) -> (String, String) {
        match c {
            Some(PlayerChange::Joined(n)) => ("join".into(), n),
            Some(PlayerChange::Left(n)) => ("left".into(), n),
            Some(PlayerChange::List(l)) => ("list".into(), l.join(",")),
            None => ("none".into(), String::new()),
        }
    }

    #[test]
    fn java_players() {
        assert_eq!(names(parse_player_line("[12:00:01] [Server thread/INFO]: Steve joined the game", Edition::Java)), ("join".into(), "Steve".into()));
        assert_eq!(names(parse_player_line("[12:00:01] [Server thread/INFO]: Steve left the game", Edition::Java)), ("left".into(), "Steve".into()));
        assert_eq!(
            names(parse_player_line("[12:00:01] [Server thread/INFO]: There are 2 of a max of 20 players online: Steve, Alex", Edition::Java)),
            ("list".into(), "Steve,Alex".into())
        );
        assert_eq!(names(parse_player_line("[12:00:01] [Server thread/INFO]: Done (3.2s)!", Edition::Java)).0, "none");
        // "list uuids" puts each player's UUID after their name; the name alone must be kept,
        // or that player's leave isn't matched later.
        assert_eq!(
            names(parse_player_line("[12:00:01] [Server thread/INFO]: There are 2 of a max of 20 players online: Steve (069a79f4-44e9-4726-a5be-fca90e38aaf5), Alex (853c80ef-3c37-49fd-aa49-938b674adae6)", Edition::Java)),
            ("list".into(), "Steve,Alex".into())
        );
    }

    #[test]
    fn velocity_players() {
        let l = |t: &str| names(parse_player_line(t, Edition::Java));
        assert_eq!(l("[17:00:01 INFO]: [connected player] Ayub (/192.168.1.5:51234) has connected"), ("join".into(), "Ayub".into()));
        assert_eq!(l("[17:00:09 INFO]: [connected player] Ayub (/192.168.1.5:51234) has disconnected"), ("left".into(), "Ayub".into()));
        assert_eq!(l("[17:00:02 INFO]: [server connection] Ayub -> lobby has connected").0, "none");
        assert_eq!(l("[17:00:02 INFO]: [connected player] Ayub (/1.2.3.4:5) executed command /server lobby").0, "none");
    }

    #[test]
    fn chat_lines() {
        let c = |t: &str, e| parse_chat_line(t, e);
        let hi = Some(("Steve".to_string(), "hi <all>".to_string()));
        assert_eq!(c("[12:00:01 INFO]: <Steve> hi <all>", Edition::Java), hi);
        assert_eq!(c("[12:00:01] [Async Chat Thread - #0/INFO]: [Not Secure] <Steve> hi <all>", Edition::Java), hi);
        assert_eq!(c("12:00:00 Server|INFO > <Steve> hi <all>", Edition::Bedrock), hi);
        assert_eq!(c("[12:00:00.123] [Server thread/INFO]: <Steve> hi <all>", Edition::Bedrock), hi);
        assert_eq!(c("[12:00:00.123] [Server thread/INFO]: <Steve> a > <Bob> b", Edition::Bedrock), Some(("Steve".into(), "a > <Bob> b".into())));
        assert_eq!(c("[12:00:00.123] [Server thread/INFO]: Steve joined the game", Edition::Bedrock), None);
        assert_eq!(c("[12:00:01 INFO]: Steve joined the game", Edition::Java), None);
        assert_eq!(c("[12:00:01 INFO]: [Server] <not a player> x", Edition::Java), None);
    }

    #[test]
    fn pocketmine_joins() {
        let p = |t: &str| parse_player_line(t, Edition::Bedrock);
        assert_eq!(p("[12:00:00.123] [Server thread/INFO]: Ayoub Mcraft joined the game"), Some(PlayerChange::Joined("Ayoub Mcraft".into())));
        assert_eq!(p("[12:00:00.123] [Server thread/INFO]: Steve left the game"), Some(PlayerChange::Left("Steve".into())));
        // Someone who types it in chat hasn't joined.
        assert_eq!(p("[12:00:00.123] [Server thread/INFO]: <Steve> Bob joined the game"), None);
        assert_eq!(p("12:00:00 Server|INFO > <Steve> x > Bob joined the game"), None);
    }

    #[tokio::test]
    async fn odd_output() {
        let mut data = b"one\r\n10%\r50%\r100%\nbad \xff byte\n".to_vec();
        data.extend(vec![b'x'; MAX_LINE + 5]);
        data.extend(b"\nlast");
        let mut l = Lines::new(&data[..]);
        let mut got = Vec::new();
        while let Some(x) = l.next().await {
            got.push(x);
        }
        assert_eq!(got[..3], ["one".to_string(), "100%".into(), "bad \u{fffd} byte".into()]);
        assert_eq!((got[3].len(), got[4].as_str(), got[5].as_str()), (MAX_LINE, "xxxxx", "last"));
    }

    #[test]
    fn bedrock_players() {
        assert_eq!(
            names(parse_player_line("[2026-12-23 10:00:00:000 INFO] Player connected: Ayub, xuid: 2535", Edition::Bedrock)),
            ("join".into(), "Ayub".into())
        );
        assert_eq!(
            names(parse_player_line("[2026-12-23 10:00:00:000 INFO] Player disconnected: Ayub, xuid: 2535, pfid: x", Edition::Bedrock)),
            ("left".into(), "Ayub".into())
        );
    }

    #[test]
    fn command_splitting_and_launch() {
        assert_eq!(split_command(r#"java -Xmx2G -jar "my server.jar" nogui"#), vec!["java", "-Xmx2G", "-jar", "my server.jar", "nogui"]);
        assert_eq!(split_command("  ./bedrock_server  "), vec!["./bedrock_server"]);
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = ServerConfig::new("s".into(), Edition::Java, "forge".into(), "1.20.1".into(), 25565, 4096);
        assert!(default_launch(&cfg, dir.path()).is_err());
        let lib = dir.path().join("libraries/net/minecraftforge/forge/1.20.1-47.2.0");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::write(lib.join(if cfg!(windows) { "win_args.txt" } else { "unix_args.txt" }), "x").unwrap();
        std::fs::write(dir.path().join("user_jvm_args.txt"), "# x").unwrap();
        let a = default_launch(&cfg, dir.path()).unwrap();
        assert!(a.contains(&"@user_jvm_args.txt".to_string()) && a.iter().any(|x| x.starts_with("@libraries/net/minecraftforge/forge/1.20.1-47.2.0/")), "{a:?}");
        assert_eq!(a.last().unwrap(), "nogui");
        cfg.flavor = "velocity".into();
        std::fs::write(dir.path().join("server.jar"), "x").unwrap();
        let v = default_launch(&cfg, dir.path()).unwrap();
        assert_eq!(&v[v.len() - 2..], &["-jar".to_string(), "server.jar".to_string()]);
        cfg.exec_command = "java -jar other.jar".into();
        assert_eq!(launch_line(&cfg, dir.path()), "java -jar other.jar");
    }

    #[test]
    fn properties_keep_other_lines() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("server.properties");
        std::fs::write(&p, "#comment\nmotd=Hi\nserver-port=1\n").unwrap();
        set_properties(&p, &[("server-port", "25566".into()), ("level-name", "world".into())]).unwrap();
        let t = std::fs::read_to_string(&p).unwrap();
        assert_eq!(t, "#comment\nmotd=Hi\nserver-port=25566\nlevel-name=world\n");
        assert_eq!(property(&p, "motd").as_deref(), Some("Hi"));
    }
}
