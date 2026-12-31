//! File manager for a server's folder.

use crate::auth::AuthUser;
use crate::error::{ApiResult, AppError};
use crate::AppState;
use axum::body::Body;
use axum::extract::{Multipart, Path as AxPath, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};
use tokio::io::AsyncWriteExt;

/// Join a user-given relative path onto `root`, refusing anything that would leave it.
pub fn safe_join(root: &Path, rel: &str) -> ApiResult<PathBuf> {
    let rel = rel.replace('\\', "/");
    let mut out = root.to_path_buf();
    for c in Path::new(rel.trim_start_matches('/')).components() {
        match c {
            Component::Normal(p) => out.push(p),
            Component::CurDir => {}
            _ => return Err(AppError::bad("That path isn't allowed")),
        }
    }
    // Follow symlinks for whatever part already exists and make sure it stays inside.
    let root_c = root.canonicalize().map_err(|_| AppError::not_found("The server folder is missing"))?;
    let mut probe = out.clone();
    while !probe.exists() {
        // A link to a file that isn't there yet would be followed when it's written.
        if probe.is_symlink() {
            return Err(AppError::bad("That path isn't allowed"));
        }
        if !probe.pop() {
            break;
        }
    }
    if let Ok(pc) = probe.canonicalize() {
        if !pc.starts_with(&root_c) {
            return Err(AppError::bad("That path isn't allowed"));
        }
    }
    Ok(out)
}

#[derive(Deserialize)]
pub struct PathQuery {
    #[serde(default)]
    pub path: String,
}

#[derive(Serialize)]
pub struct Entry {
    name: String,
    is_dir: bool,
    size: u64,
    modified: i64,
}

/// Everything here is done as the server's own user (see jail.rs).
fn open(st: &AppState, user: &AuthUser, id: &str) -> ApiResult<crate::jail::Jail> {
    user.require_server(id)?;
    Ok(st.jail(&st.server(id)?))
}

fn age(md: &std::fs::Metadata) -> i64 {
    md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub async fn list(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>, Query(q): Query<PathQuery>) -> ApiResult<Json<Vec<Entry>>> {
    open(&st, &user, &id)?
        .sync(move |root| {
            let dir = safe_join(root, &q.path)?;
            if !dir.is_dir() {
                return Err(AppError::not_found("That folder doesn't exist"));
            }
            let mut out = Vec::new();
            for e in std::fs::read_dir(&dir)? {
                let e = e?;
                // It can be gone again by now, while the server runs.
                let Ok(md) = e.metadata() else { continue };
                out.push(Entry { name: e.file_name().to_string_lossy().into(), is_dir: md.is_dir(), size: if md.is_dir() { 0 } else { md.len() }, modified: age(&md) });
            }
            out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
            Ok(Json(out))
        })
        .await?
}

const MAX_EDIT: u64 = 4 * 1024 * 1024;

pub async fn read(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>, Query(q): Query<PathQuery>) -> ApiResult<Json<serde_json::Value>> {
    open(&st, &user, &id)?
        .sync(move |root| {
            let p = safe_join(root, &q.path)?;
            let md = std::fs::metadata(&p).map_err(|_| AppError::not_found("That file doesn't exist"))?;
            if !md.is_file() || md.len() > MAX_EDIT {
                return Err(AppError::bad("That file is too big or not a text file. Download it instead."));
            }
            let text = String::from_utf8(crate::jail::read(&p)?).map_err(|_| AppError::bad("That file isn't text. Download it instead."))?;
            Ok(Json(serde_json::json!({ "content": text })))
        })
        .await?
}

#[derive(Deserialize)]
pub struct WriteBody {
    path: String,
    content: String,
}

pub async fn write(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>, Json(b): Json<WriteBody>) -> ApiResult<Json<serde_json::Value>> {
    let jail = open(&st, &user, &id)?;
    crate::disks::room(&st, &st.server(&id)?)?;
    jail
        .sync(move |root| {
            let p = safe_join(root, &b.path)?;
            if p == root {
                return Err(AppError::bad("Pick a file name"));
            }
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent)?;
            }
            crate::jail::write(&p, b.content)?;
            Ok(Json(serde_json::json!({ "ok": true })))
        })
        .await?
}

pub async fn download(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>, Query(q): Query<PathQuery>) -> ApiResult<Response> {
    // Opened as the server's user; the open file is then read by the panel itself.
    let (file, name) = open(&st, &user, &id)?
        .sync(move |root| {
            use std::os::unix::fs::OpenOptionsExt;
            let p = safe_join(root, &q.path)?;
            let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(&p).map_err(|_| AppError::not_found("That file doesn't exist"))?;
            if !f.metadata()?.is_file() {
                return Err(AppError::not_found("That file doesn't exist"));
            }
            Ok((f, p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()))
        })
        .await??;
    send_file(tokio::fs::File::from_std(file), &name).await
}

pub async fn stream_file(p: &Path) -> ApiResult<Response> {
    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "download".into());
    send_file(tokio::fs::File::open(p).await?, &name).await
}

async fn send_file(file: tokio::fs::File, name: &str) -> ApiResult<Response> {
    let len = file.metadata().await?.len();
    // A log can grow while it's sent.
    let body = Body::from_stream(tokio_util::io::ReaderStream::new(tokio::io::AsyncReadExt::take(file, len)));
    let name: String = name.chars().map(|c| if c.is_control() || c == '"' || c == '\\' || !c.is_ascii() { '_' } else { c }).collect();
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (header::CONTENT_LENGTH, len.to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\"")),
        ],
        body,
    )
        .into_response())
}

/// Save every file in a multipart upload into `dir`, up to `room` bytes. Returns the saved paths.
pub async fn save_multipart(dir: &Path, mut mp: Multipart, room: u64) -> ApiResult<Vec<PathBuf>> {
    let saved = save_fields(dir, &mut mp, room).await;
    if saved.is_err() {
        // A browser only shows the reason once it has sent everything.
        while let Ok(Some(_)) = mp.next_field().await {}
    }
    saved
}

async fn save_fields(dir: &Path, mp: &mut Multipart, room: u64) -> ApiResult<Vec<PathBuf>> {
    std::fs::create_dir_all(dir)?;
    let (mut saved, mut took) = (Vec::new(), 0u64);
    while let Some(mut field) = mp.next_field().await.map_err(|e| AppError::bad(e.to_string()))? {
        let Some(name) = field.file_name().map(String::from) else { continue };
        let name = Path::new(&name.replace('\\', "/")).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if name.is_empty() || name.starts_with('.') && name.len() < 2 {
            continue;
        }
        let dest = dir.join(&name);
        if dest.is_symlink() {
            std::fs::remove_file(&dest)?;
        }
        let mut f = tokio::fs::File::create(&dest).await?;
        let work = async {
            while let Some(chunk) = field.chunk().await.map_err(|e| AppError::bad(e.to_string()))? {
                took += chunk.len() as u64;
                if took > room {
                    return Err(AppError::new(axum::http::StatusCode::INSUFFICIENT_STORAGE, "That doesn't fit on this server's disk. Delete files or backups, or get a bigger disk limit."));
                }
                f.write_all(&chunk).await?;
            }
            f.flush().await?;
            Ok(())
        };
        if let Err(e) = work.await {
            // Half a file is no use, and it takes room.
            let _ = std::fs::remove_file(&dest);
            return Err(e);
        }
        saved.push(dest);
    }
    Ok(saved)
}

pub async fn upload(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>, Query(q): Query<PathQuery>, mp: Multipart) -> ApiResult<Json<serde_json::Value>> {
    let jail = open(&st, &user, &id)?;
    let room = crate::disks::room(&st, &st.server(&id)?)?;
    jail.run(move |root| async move {
            let dir = safe_join(&root, &q.path)?;
            let saved = save_multipart(&dir, mp, room).await?;
            Ok(Json(serde_json::json!({ "saved": saved.len() })))
        })
        .await?
}

pub async fn mkdir(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>, Json(q): Json<PathQuery>) -> ApiResult<Json<serde_json::Value>> {
    open(&st, &user, &id)?
        .sync(move |root| {
            std::fs::create_dir_all(safe_join(root, &q.path)?)?;
            Ok(Json(serde_json::json!({ "ok": true })))
        })
        .await?
}

#[derive(Deserialize)]
pub struct RenameBody {
    from: String,
    to: String,
}

pub async fn rename(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>, Json(b): Json<RenameBody>) -> ApiResult<Json<serde_json::Value>> {
    open(&st, &user, &id)?
        .sync(move |root| {
            let from = safe_join(root, &b.from)?;
            let to = safe_join(root, &b.to)?;
            if from == root || to == root {
                return Err(AppError::bad("You can't rename the server folder itself"));
            }
            if to.exists() {
                return Err(AppError::conflict("Something with that name already exists"));
            }
            std::fs::rename(from, to)?;
            Ok(Json(serde_json::json!({ "ok": true })))
        })
        .await?
}

pub async fn delete(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>, Json(q): Json<PathQuery>) -> ApiResult<Json<serde_json::Value>> {
    open(&st, &user, &id)?
        .sync(move |root| {
            let p = safe_join(root, &q.path)?;
            if p == root {
                return Err(AppError::bad("You can't delete the server folder itself"));
            }
            let md = std::fs::symlink_metadata(&p).map_err(|_| AppError::not_found("That doesn't exist"))?;
            if md.is_dir() {
                std::fs::remove_dir_all(&p)?;
            } else {
                std::fs::remove_file(&p)?;
            }
            Ok(Json(serde_json::json!({ "ok": true })))
        })
        .await?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_escapes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(safe_join(root, "../etc/passwd").is_err());
        assert!(safe_join(root, "a/../../x").is_err());
        assert_eq!(safe_join(root, "/plugins/x.jar").unwrap(), root.join("plugins/x.jar"));
        assert_eq!(safe_join(root, "").unwrap(), root.to_path_buf());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc", root.join("link")).unwrap();
            assert!(safe_join(root, "link/passwd").is_err());
            std::os::unix::fs::symlink("/tmp/rusty-not-there", root.join("dangling")).unwrap();
            assert!(safe_join(root, "dangling").is_err());
        }
    }
}
