//! Helpers: a program from Docker's library that an extension runs next to a server, like a tunnel
//! that lets players in without opening the router.
//!
//! Each server gets a helper container of its own, locked down like the server's. It shares that
//! one server's network, so 127.0.0.1 is the server and never the computer itself, and it can reach
//! exactly what the server can. It gets none of the server's files. It runs only while the server
//! runs.
//!
//! The extension says what it wants with `panel.helpers`. One loop here compares that with what
//! Docker has, and starts or removes containers until they match.

use super::{allowed, folder, granted, package, package_dir};
use crate::docker::{self, Helper};
use crate::store::{Edition, ServerConfig};
use crate::AppState;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

const MAX_SECRET: usize = 4096;
const DAY: Duration = Duration::from_secs(24 * 3600);

/// What the extension wants next to one server.
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
struct Wish {
    on: bool,
    #[serde(default)]
    secrets: BTreeMap<String, String>,
}

type Wishes = BTreeMap<String, Wish>;
type Key = (String, String);

/// How it's going with one helper.
#[derive(Clone, Default)]
struct Track {
    getting: bool,
    running: bool,
    error: String,
    /// Its last lines, from before its container was removed.
    last: Vec<String>,
    failures: u32,
    started: Option<Instant>,
    retry: Option<Instant>,
}

#[derive(Clone)]
enum Image {
    Coming,
    /// When it was looked up in Docker's library, and what went wrong.
    Looked(Instant, Option<String>),
}

static WISHES: LazyLock<Mutex<HashMap<String, Wishes>>> = LazyLock::new(Default::default);
static TRACK: LazyLock<Mutex<HashMap<Key, Track>>> = LazyLock::new(Default::default);
static IMAGES: LazyLock<Mutex<HashMap<String, Image>>> = LazyLock::new(Default::default);
static WAKE: LazyLock<Notify> = LazyLock::new(Notify::new);

fn file(st: &AppState, ext: &str) -> PathBuf {
    folder(st, ext).join("helpers.json")
}

fn secrets_dir(st: &AppState, ext: &str, server: &str) -> PathBuf {
    folder(st, ext).join("helper-secrets").join(server)
}

fn with<T>(st: &AppState, ext: &str, f: impl FnOnce(&mut Wishes) -> T) -> T {
    let mut all = WISHES.lock().unwrap();
    let w = all.entry(ext.into()).or_insert_with(|| std::fs::read_to_string(file(st, ext)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default());
    f(w)
}

fn save(st: &AppState, ext: &str, w: &Wishes) -> Result<(), String> {
    let (to, tmp) = (file(st, ext), file(st, ext).with_extension("json.tmp"));
    private(&tmp, serde_json::to_string(w).map_err(|e| e.to_string())?.as_bytes(), 0).and_then(|_| std::fs::rename(&tmp, &to)).map_err(|e| format!("It couldn't be saved: {e}"))
}

/// Write a file that only its owner can read.
fn private(path: &std::path::Path, data: &[u8], uid: u32) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{chown, OpenOptionsExt};
    let _ = std::fs::remove_file(path);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    f.write_all(data)?;
    f.sync_all()?;
    if uid > 0 && crate::jail::is_root() {
        chown(path, Some(uid), Some(uid))?;
    }
    Ok(())
}

/// Look at the helpers now, instead of in a moment.
pub fn look() {
    WAKE.notify_one();
}

// ---- What the extension asks ----

/// Turn a server's helper on or off. Secrets that are left out stay as they are.
pub fn set(st: &AppState, ext: &str, server: &str, h: &package::Helper, a: &Value) -> Result<Option<&'static str>, String> {
    let on = a["on"].as_bool().unwrap_or(true);
    let mut secrets = BTreeMap::new();
    for (k, v) in a["secrets"].as_object().into_iter().flatten() {
        if !h.secrets.contains(k) {
            return Err(format!("extension.json has no helper secret \"{k}\""));
        }
        let v = v.as_str().filter(|v| !v.is_empty() && v.len() <= MAX_SECRET && !v.chars().any(|c| c.is_control())).ok_or_else(|| format!("The value of {k} must be one line of text"))?;
        secrets.insert(k.clone(), v.to_string());
    }
    let did = with(st, ext, |w| {
        let old = w.get(server).cloned();
        let mut new = old.clone().unwrap_or_default();
        new.on = on;
        new.secrets.extend(secrets);
        new.secrets.retain(|k, _| h.secrets.contains(k));
        if let Some(k) = h.secrets.iter().find(|k| on && !new.secrets.contains_key(*k)) {
            return Err(format!("{k} isn't filled in yet"));
        }
        if old.as_ref() == Some(&new) {
            return Ok(None);
        }
        w.insert(server.into(), new);
        save(st, ext, w)?;
        Ok(Some(match old {
            Some(o) if o.on && on => "Changed a helper program",
            _ if on => "Turned on a helper program",
            _ => "Turned off a helper program",
        }))
    })?;
    // A new try, also after many that failed.
    TRACK.lock().unwrap().remove(&(ext.to_string(), server.to_string()));
    look();
    Ok(did)
}

/// Stop a server's helper and forget its secrets.
pub fn remove(st: &AppState, ext: &str, server: &str) -> Result<Option<&'static str>, String> {
    let had = with(st, ext, |w| if w.remove(server).is_some() { save(st, ext, w).map(|_| true) } else { Ok(false) })?;
    TRACK.lock().unwrap().remove(&(ext.to_string(), server.to_string()));
    look();
    Ok(had.then_some("Removed a helper program"))
}

/// The extension gets back what it saved.
pub fn secrets(st: &AppState, ext: &str, server: &str) -> BTreeMap<String, String> {
    with(st, ext, |w| w.get(server).map(|w| w.secrets.clone()).unwrap_or_default())
}

pub fn about(st: &AppState, ext: &str, cfg: &ServerConfig) -> Value {
    let wish = with(st, ext, |w| w.get(&cfg.id).cloned());
    let t = TRACK.lock().unwrap().get(&(ext.to_string(), cfg.id.clone())).cloned().unwrap_or_default();
    let on = wish.as_ref().is_some_and(|w| w.on);
    let status = match () {
        _ if !on => "off",
        _ if t.running => "running",
        _ if t.getting => "getting",
        _ if st.manager.get(cfg).container().is_none() => "waiting",
        _ if !t.error.is_empty() => "failed",
        _ => "starting",
    };
    json!({ "server": cfg.id, "on": on, "status": status, "error": t.error, "secrets": wish.map(|w| w.secrets.into_keys().collect::<Vec<_>>()).unwrap_or_default() })
}

pub async fn log(ext: &str, server: &str, lines: usize) -> Vec<String> {
    if let Some(l) = docker::helper_log(&docker::helper_name(server, ext), lines).await {
        return l;
    }
    let last = TRACK.lock().unwrap().get(&(ext.to_string(), server.to_string())).map(|t| t.last.clone()).unwrap_or_default();
    last[last.len().saturating_sub(lines)..].to_vec()
}

/// An extension was removed, with everything it saved.
pub fn forget(ext: &str) {
    WISHES.lock().unwrap().remove(ext);
    TRACK.lock().unwrap().retain(|k, _| k.0 != ext);
    look();
}

// ---- Keeping them running ----

/// Start, restart and remove helpers for as long as the panel runs.
pub async fn keep(st: AppState) {
    // The first look is always a real one: helpers can be left from before the panel restarted.
    let mut any = true;
    loop {
        match round(&st, any).await {
            Ok(a) => any = a,
            Err(e) => tracing::debug!("helpers: {e}"),
        }
        tokio::select! { _ = WAKE.notified() => any = true, _ = tokio::time::sleep(Duration::from_secs(2)) => {} }
    }
}

struct Wanted {
    helper: Helper,
    secrets: BTreeMap<String, String>,
}

/// The helpers that should run now, and the extensions whose files are being replaced right now.
fn wanted(st: &AppState) -> (HashMap<Key, Wanted>, HashSet<String>) {
    let (mut out, mut busy) = (HashMap::new(), HashSet::new());
    let (extensions, servers) = st.store.read(|d| (d.extensions.clone(), d.servers.clone()));
    for e in extensions.iter().filter(|e| e.enabled && allowed() && !e.helper_image.is_empty()) {
        let Ok(m) = package::manifest(&package_dir(st, &e.id)) else {
            busy.insert(e.id.clone());
            continue;
        };
        // Only the program the owner said yes to.
        let Some(h) = m.helper.as_ref().filter(|h| h.image == e.helper_image && granted(e, &m).iter().any(|p| p == "helpers")) else { continue };
        let wishes = with(st, &e.id, |w| {
            let before = w.len();
            w.retain(|id, _| servers.iter().any(|s| &s.id == id));
            if w.len() != before {
                let _ = save(st, &e.id, w);
            }
            w.clone()
        });
        for (id, w) in wishes.into_iter().filter(|(_, w)| w.on) {
            let Some(cfg) = servers.iter().find(|s| s.id == id && s.edition != Edition::Bot && (e.all_servers || e.servers.contains(&s.id))) else { continue };
            let Some(beside) = st.manager.get(cfg).container() else { continue };
            let setup = {
                use sha2::Digest;
                let all = json!([h, w.secrets, cfg.uid]).to_string();
                sha2::Sha256::digest(all.as_bytes()).iter().take(12).map(|b| format!("{b:02x}")).collect::<String>()
            };
            let helper = Helper {
                extension: e.id.clone(),
                server: id.clone(),
                beside,
                image: h.image.clone(),
                uid: cfg.uid,
                args: h.args.clone(),
                env: h.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
                secrets: vec![],
                memory_mb: h.memory_mb,
                setup,
            };
            out.insert((e.id.clone(), id), Wanted { helper, secrets: w.secrets });
        }
    }
    (out, busy)
}

/// One look. Says if there is anything to look after.
async fn round(st: &AppState, any: bool) -> Result<bool, String> {
    let (mut want, busy) = wanted(st);
    if want.is_empty() && !any {
        return Ok(false);
    }
    let seen = docker::helpers().await.map_err(|e| e.to_string())?;
    let mut left = false;
    let mut fine: HashSet<Key> = HashSet::new();
    for s in &seen {
        let key = (s.extension.clone(), s.server.clone());
        if busy.contains(&s.extension) {
            want.remove(&key);
            fine.insert(key);
            left = true;
            continue;
        }
        let right = want.get(&key).is_some_and(|w| w.helper.beside == s.beside && w.helper.setup == s.setup);
        if right && s.running {
            want.remove(&key);
            left = true;
            fine.insert(key.clone());
            let mut all = TRACK.lock().unwrap();
            let t = all.entry(key).or_default();
            (t.running, t.getting) = (true, false);
            // It's fine after a while, so an older problem doesn't count any more.
            if t.started.is_none_or(|s| s.elapsed() > Duration::from_secs(60)) {
                t.failures = 0;
                t.error.clear();
            }
            continue;
        }
        if right {
            // It ended by itself. Keep what it said, and wait a bit longer after each time.
            let lines = docker::helper_log(&s.id, 50).await.unwrap_or_default();
            let why = lines.iter().rev().find(|l| l.to_lowercase().contains("error")).or(lines.iter().rev().find(|l| !l.trim().is_empty())).cloned().unwrap_or_else(|| "It stopped without saying why".into());
            failed(&key, &why, lines);
        }
        if let Err(e) = docker::remove_helper(&s.id).await {
            tracing::warn!("couldn't remove the helper of {}: {e}", s.server);
            left = true;
        }
        if !want.contains_key(&key) {
            let _ = std::fs::remove_dir_all(secrets_dir(st, &s.extension, &s.server));
        }
    }
    for (k, t) in TRACK.lock().unwrap().iter_mut().filter(|(k, _)| !fine.contains(k)) {
        t.running = false;
        t.getting &= want.contains_key(k);
    }
    for (key, w) in want {
        left = true;
        {
            let mut all = TRACK.lock().unwrap();
            let t = all.entry(key.clone()).or_default();
            if t.retry.is_some_and(|r| r > Instant::now()) {
                continue;
            }
        }
        match ready(&w.helper.image).await {
            Ok(true) => {}
            Ok(false) => {
                TRACK.lock().unwrap().entry(key).or_default().getting = true;
                continue;
            }
            Err(e) => {
                failed(&key, &e, vec![]);
                continue;
            }
        }
        let started = async {
            let mut h = w.helper;
            let dir = secrets_dir(st, &key.0, &key.1);
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            for (name, value) in &w.secrets {
                private(&dir.join(name), value.as_bytes(), h.uid).map_err(|e| e.to_string())?;
                h.secrets.push((dir.join(name), name.clone()));
            }
            docker::start_helper(&h).await.map_err(|e| e.to_string())
        };
        match started.await {
            Ok(()) => {
                let mut all = TRACK.lock().unwrap();
                let t = all.entry(key).or_default();
                (t.running, t.getting, t.started, t.retry) = (true, false, Some(Instant::now()), None);
            }
            // The server stopped in the meantime, which isn't the helper's fault.
            Err(_) if st.server(&key.1).is_ok_and(|c| st.manager.get(&c).container().is_none()) => {}
            Err(e) => failed(&key, &e, vec![]),
        }
    }
    Ok(left)
}

fn failed(key: &Key, why: &str, lines: Vec<String>) {
    let mut all = TRACK.lock().unwrap();
    let t = all.entry(key.clone()).or_default();
    (t.running, t.getting) = (false, false);
    t.failures += 1;
    t.error = why.chars().take(500).collect();
    t.last = lines;
    t.retry = Some(Instant::now() + pause(t.failures));
}

/// 10 seconds after the first failure, then longer, and never more than 5 minutes.
fn pause(failures: u32) -> Duration {
    Duration::from_secs((10u64 << failures.saturating_sub(1).min(5)).min(300))
}

/// Is the image on this computer? If not, it's fetched in the background. An image that's here is
/// looked up again once a day, and the newer one is used the next time a helper starts.
async fn ready(image: &str) -> Result<bool, String> {
    let here = docker::has_image(image).await.map_err(|e| e.to_string())?;
    {
        let mut all = IMAGES.lock().unwrap();
        match all.get(image).cloned() {
            Some(Image::Coming) => return Ok(here),
            Some(Image::Looked(at, _)) if here && at.elapsed() < DAY => return Ok(true),
            Some(Image::Looked(at, Some(e))) if !here && at.elapsed() < Duration::from_secs(60) => {
                // Told once. After a pause it's tried again.
                all.remove(image);
                return Err(format!("{image} couldn't be downloaded: {e}"));
            }
            _ => {}
        }
        all.insert(image.into(), Image::Coming);
    }
    let name = image.to_string();
    tokio::spawn(async move {
        let error = docker::fetch_image(&name).await.err().map(|e| e.to_string());
        if let Some(e) = &error {
            tracing::warn!("couldn't get {name}: {e}");
        }
        IMAGES.lock().unwrap().insert(name, Image::Looked(Instant::now(), error));
        look();
    });
    Ok(here)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_waits_longer_after_each_failure() {
        assert_eq!([1, 2, 3, 6, 50].map(|n| pause(n).as_secs()), [10, 20, 40, 300, 300]);
    }

    #[test]
    fn secrets_are_only_for_their_owner() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("KEY");
        for text in ["first", "second"] {
            private(&p, text.as_bytes(), 0).unwrap();
            assert_eq!(std::fs::read_to_string(&p).unwrap(), text);
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }
}
