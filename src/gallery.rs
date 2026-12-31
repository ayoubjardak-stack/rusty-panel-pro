//! Extensions from GitHub: games, and add-ons for the panel itself.
//!
//! A repo offers extensions with a `store/index.json` that lists .zip files next to it. The panel
//! reads Rusty Panel Pro's own repo, and any other repo an admin adds. A download must match the
//! size and SHA-256 in the list, and then pass the same checks as a .zip that's uploaded by hand.
//! Games' scripts only ever run inside a server's container, never on the computer itself.

use crate::auth::AuthUser;
use crate::error::{ApiResult, AppError};
use crate::AppState;
use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const REPO: &str = "ayoubjardak-stack/rusty-panel-pro";
const MAX_FILE: usize = 20 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Item {
    /// "game" or "panel"
    pub kind: String,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub note: String,
    /// Games: the processors it runs on.
    #[serde(default)]
    pub arch: Vec<String>,
    pub file: String,
    pub sha256: String,
    pub size: u64,
}

fn plain(s: &str, more: &str) -> bool {
    !s.is_empty() && s.len() <= 80 && !s.starts_with('.') && s.chars().all(|c| c.is_ascii_alphanumeric() || more.contains(c))
}

fn item_ok(i: &Item) -> bool {
    (i.kind == "game" || i.kind == "panel") && plain(&i.id, "-_") && plain(&i.file, "-_.") && i.file.ends_with(".zip") && i.size as usize <= MAX_FILE && i.sha256.len() == 64 && i.name.len() <= 100 && i.description.len() <= 1000 && i.note.len() <= 1000
}

/// "owner/repo", also from a pasted https://github.com/owner/repo address.
pub fn repo_name(text: &str) -> Option<String> {
    let t = text.trim().trim_end_matches('/').trim_start_matches("https://").trim_start_matches("github.com/").trim_end_matches(".git");
    let (a, b) = t.split_once('/')?;
    (plain(a, "-") && plain(b, "-_.")).then(|| format!("{a}/{b}"))
}

fn address(repo: &str, file: &str) -> String {
    let base = std::env::var("RPP_STORE_URL").unwrap_or_else(|_| "https://raw.githubusercontent.com".into());
    format!("{base}/{repo}/HEAD/store/{file}")
}

/// Read a file from a repo's store folder. Rusty Panel Pro's own files can also be on this computer,
/// when it was installed from a copy of the repo and not over the internet.
async fn get(st: &AppState, repo: &str, file: &str, max: usize) -> Result<Vec<u8>, String> {
    let online = async {
        let mut r = st.http.get(address(repo, file)).timeout(Duration::from_secs(60)).send().await.map_err(|_| "GitHub couldn't be reached".to_string())?;
        if r.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(format!("{repo} has no store/{file}, or the repo is private"));
        }
        if !r.status().is_success() {
            return Err(format!("GitHub answered {}", r.status()));
        }
        let mut b = Vec::new();
        while let Some(c) = r.chunk().await.map_err(|_| "The download from GitHub broke off".to_string())? {
            b.extend_from_slice(&c);
            if b.len() > max {
                return Err("That file is bigger than it should be".into());
            }
        }
        Ok(b)
    };
    match online.await {
        Ok(b) => Ok(b),
        Err(e) => {
            let here = std::env::var("RPP_STORE_DIR").unwrap_or_else(|_| "/usr/local/share/rusty-panel-pro/store".into());
            if repo == REPO { std::fs::read(std::path::Path::new(&here).join(file)).map_err(|_| e) } else { Err(e) }
        }
    }
}

async fn index(st: &AppState, repo: &str) -> Result<Vec<Item>, String> {
    let b = get(st, repo, "index.json", 1_000_000).await?;
    let v: Value = serde_json::from_slice(&b).map_err(|_| format!("{repo}'s store/index.json has a mistake in it"))?;
    Ok(v["extensions"].as_array().map(|a| a.iter().filter_map(|x| serde_json::from_value::<Item>(x.clone()).ok()).filter(item_ok).take(500).collect()).unwrap_or_default())
}

type Seen = Vec<(String, Result<Vec<Item>, String>)>;
static SEEN: Mutex<Option<(Instant, Seen)>> = Mutex::new(None);

fn repos(st: &AppState) -> Vec<String> {
    let mut v = vec![REPO.to_string()];
    v.extend(st.store.read(|d| d.settings.stores.clone()));
    v
}

async fn all(st: &AppState, fresh: bool) -> Seen {
    let repos = repos(st);
    if let Some((at, s)) = SEEN.lock().unwrap().as_ref() {
        if !fresh && at.elapsed() < Duration::from_secs(600) && s.iter().map(|x| &x.0).eq(repos.iter()) {
            return s.clone();
        }
    }
    let got = futures_util::future::join_all(repos.into_iter().map(|r| async move { (r.clone(), index(st, &r).await) })).await;
    *SEEN.lock().unwrap() = Some((Instant::now(), got.clone()));
    got
}

#[derive(Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    fresh: bool,
}

pub async fn list(State(st): State<AppState>, user: AuthUser, axum::extract::Query(q): axum::extract::Query<ListQuery>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let sources: Vec<Value> = all(&st, q.fresh)
        .await
        .into_iter()
        .map(|(repo, r)| {
            let (items, error) = match r {
                Ok(i) => (i, None),
                Err(e) => (vec![], Some(e)),
            };
            let items: Vec<Value> = items
                .iter()
                .map(|i| {
                    let have = if i.kind == "game" { crate::games::get(&i.id).map(|p| p.version.clone()) } else { crate::extensions::version_of(&st, &i.id) };
                    let mut v = json!(i);
                    v["installed"] = json!(have);
                    v["update"] = json!(have.as_ref().is_some_and(|h| *h != i.version));
                    v["runs_here"] = json!(i.kind == "panel" || i.arch.iter().any(|a| a == crate::docker::ARCH));
                    v
                })
                .collect();
            json!({ "repo": repo, "own": repo == REPO, "error": error, "extensions": items })
        })
        .collect();
    Ok(Json(json!({ "sources": sources })))
}

#[derive(Deserialize)]
pub struct Pick {
    repo: String,
    id: String,
    kind: String,
}

/// Download an extension and check it. A game is ready to use then. A panel add-on comes back as
/// the list of what it asks for, and only starts when the admin has said yes to that.
pub async fn install(State(st): State<AppState>, user: AuthUser, Json(p): Json<Pick>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    if !repos(&st).contains(&p.repo) {
        return Err(AppError::bad("That repo isn't in the list"));
    }
    let item = all(&st, false).await.into_iter().find(|(r, _)| *r == p.repo).and_then(|(_, i)| i.ok()).and_then(|i| i.into_iter().find(|i| i.id == p.id && i.kind == p.kind)).ok_or_else(|| AppError::not_found("That extension isn't in the list any more. Refresh the page."))?;
    let bytes = get(&st, &p.repo, &item.file, MAX_FILE).await.map_err(AppError::bad)?;
    check(&item, &bytes).map_err(AppError::bad)?;
    if item.kind == "game" {
        let g = crate::games::read_zip(&bytes).map_err(AppError::bad)?.ok_or_else(|| AppError::bad("That file isn't a game"))?;
        let g = crate::games::save(&st, &g, Some(&item.id)).map_err(AppError::bad)?;
        crate::events::audit(&st, &user.0.username, "Added a game from GitHub", "", &format!("{} {} from {}", g.name, g.version, p.repo));
        return Ok(Json(json!({ "game": crate::games::public(&g) })));
    }
    crate::events::audit(&st, &user.0.username, "Downloaded a panel add-on from GitHub", "", &format!("{} {} from {}", item.name, item.version, p.repo));
    crate::extensions::http::review_bytes(&st, &user, bytes).await
}

fn check(item: &Item, bytes: &[u8]) -> Result<(), String> {
    use sha2::Digest;
    let sum: String = sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
    if bytes.len() as u64 != item.size || sum != item.sha256.to_lowercase() {
        return Err(format!("The download of {} isn't the file that its list describes, so it wasn't installed. Refresh the page and try again.", item.name));
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct Repos {
    repos: Vec<String>,
}

/// Other people's repos to read extensions from.
pub async fn save_repos(State(st): State<AppState>, user: AuthUser, Json(b): Json<Repos>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let mut out: Vec<String> = Vec::new();
    for r in b.repos.iter().filter(|r| !r.trim().is_empty()) {
        let n = repo_name(r).ok_or_else(|| AppError::bad(format!("\"{}\" isn't a GitHub repo. Write it like owner/repo.", r.trim())))?;
        if n != REPO && !out.contains(&n) {
            out.push(n);
        }
    }
    if out.len() > 20 {
        return Err(AppError::bad("That's too many repos"));
    }
    st.store.write(|d| d.settings.stores = out.clone())?;
    Ok(Json(json!({ "repos": out })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repos_and_files() {
        assert_eq!(repo_name("https://github.com/me/my.games/").as_deref(), Some("me/my.games"));
        assert_eq!(repo_name("me/games.git").as_deref(), Some("me/games"));
        for bad in ["", "me", "me/../x", "https://evil.example/a/b", "a b/c", "me/games/tree"] {
            assert_eq!(repo_name(bad), None, "{bad}");
        }
        let i = Item { kind: "game".into(), id: "x".into(), name: "X".into(), version: "1".into(), author: "".into(), description: "".into(), note: "".into(), arch: vec![], file: "x-1.zip".into(), sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(), size: 3 };
        assert!(item_ok(&i) && check(&i, b"abc").is_ok());
        assert!(check(&i, b"abd").is_err() && check(&i, b"abcd").is_err());
        assert!(!item_ok(&Item { file: "../x.zip".into(), ..i.clone() }) && !item_ok(&Item { kind: "other".into(), ..i }));
    }

    /// The list in this repo describes the files that are in it, made from the sources in it.
    #[test]
    fn our_own_store_is_right() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("store");
        let v: Value = serde_json::from_slice(&std::fs::read(dir.join("index.json")).unwrap()).unwrap();
        let items: Vec<Item> = v["extensions"].as_array().unwrap().iter().map(|x| serde_json::from_value(x.clone()).unwrap()).collect();
        assert!(items.iter().any(|i| i.id == "rust-game") && items.iter().any(|i| i.id == "palworld"));
        for i in items {
            assert!(item_ok(&i), "{}", i.id);
            let b = std::fs::read(dir.join(&i.file)).unwrap();
            check(&i, &b).unwrap();
            if i.kind == "game" {
                let files = crate::games::read_zip(&b).unwrap().unwrap();
                let g = crate::games::Pack::parse(std::str::from_utf8(&files["game.json"]).unwrap()).unwrap();
                assert_eq!((&g.id, &g.version, &g.arch), (&i.id, &i.version, &i.arch));
                for (n, b) in files {
                    assert_eq!(b, std::fs::read(dir.join("..").join("games").join(&i.id).join(&n)).unwrap(), "run scripts/pack-store.py");
                }
            }
        }
    }
}
