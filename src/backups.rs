//! Zip backups of a server folder.

use crate::auth::AuthUser;
use crate::error::{ApiResult, AppError};
use crate::runtime::Status;
use crate::store::Edition;
use crate::AppState;
use axum::extract::{Path as AxPath, State};
use axum::response::Response;
use axum::Json;
use serde::Serialize;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Serialize)]
pub struct Backup {
    name: String,
    size: u64,
    created: i64,
}

fn valid_name(name: &str) -> ApiResult<()> {
    if name.ends_with(".zip") && !name.starts_with('.') && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) {
        Ok(())
    } else {
        Err(AppError::bad("That isn't a backup name"))
    }
}

/// Is this path (like "logs/latest.log") left out by one of the patterns?
/// A pattern is a folder or file path ("logs", "plugins/dynmap/web"), or "*.ext" for a file type.
pub fn excluded(rel: &str, patterns: &[String]) -> bool {
    patterns.iter().map(|p| p.trim().trim_matches('/').replace('\\', "/")).filter(|p| !p.is_empty()).any(|p| {
        if let Some(ext) = p.strip_prefix("*.") {
            rel.rsplit('/').next().map(|f| f.to_lowercase().ends_with(&format!(".{}", ext.to_lowercase()))).unwrap_or(false)
        } else {
            rel == p || rel.starts_with(&format!("{p}/"))
        }
    })
}

/// A file that can't get bigger than this, for servers whose disk Linux doesn't guard itself.
struct UpTo {
    file: std::fs::File,
    room: u64,
}

impl Write for UpTo {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        // Going back to fill in a size counts twice, which is only a few bytes for each file.
        let n = self.file.write(b)?;
        self.room = self.room.checked_sub(n as u64).ok_or_else(|| std::io::Error::from_raw_os_error(libc::ENOSPC))?;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

impl std::io::Seek for UpTo {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        self.file.seek(to)
    }
}

/// The real reason behind an error of the zip library, which only says "i/o error" itself.
fn why(e: crate::store::anyhow_lite::Error) -> String {
    let mut deepest: &dyn std::error::Error = e.as_ref();
    while let Some(s) = deepest.source() {
        deepest = s;
    }
    deepest.to_string()
}

fn is_full(e: &str) -> bool {
    e.contains("os error 28") || e.contains("os error 122")
}

/// Zip a folder into an open file. The panel opens the file, and this runs as the server's user, who
/// can't reach the backups folder itself.
pub fn zip_dir(src: &Path, dest: std::fs::File, exclude: &[String], compress: bool, room: u64) -> crate::store::anyhow_lite::Result<()> {
    let mut zip = zip::ZipWriter::new(std::io::BufWriter::with_capacity(1024 * 1024, UpTo { file: dest, room }));
    let method = if compress { zip::CompressionMethod::Deflated } else { zip::CompressionMethod::Stored };
    let opts = zip::write::SimpleFileOptions::default().compression_method(method).large_file(true);
    let mut walk = walkdir::WalkDir::new(src).follow_links(false).into_iter();
    while let Some(entry) = walk.next() {
        let entry = entry?;
        let rel = entry.path().strip_prefix(src)?;
        if rel.as_os_str().is_empty() || entry.file_type().is_symlink() {
            continue;
        }
        let name = rel.to_string_lossy().replace('\\', "/");
        if excluded(&name, exclude) {
            if entry.file_type().is_dir() {
                walk.skip_current_dir();
            }
            continue;
        }
        if !entry.file_type().is_dir() && !entry.file_type().is_file() {
            continue; // a pipe or socket
        }
        if entry.file_type().is_dir() {
            zip.add_directory(format!("{name}/"), opts)?;
        } else {
            zip.start_file(name, opts)?;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(entry.path())?;
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                zip.write_all(&buf[..n])?;
            }
        }
    }
    zip.finish()?.flush()?;
    Ok(())
}

/// Unpack a zip, up to `most` bytes of files. A zip can hold more than it says.
pub fn unzip_into(zip_file: std::fs::File, dest: &Path, most: u64) -> crate::store::anyhow_lite::Result<()> {
    let mut left = most;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(zip_file))?;
    for i in 0..zip.len() {
        let mut e = zip.by_index(i)?;
        let Some(rel) = e.enclosed_name() else { continue };
        let out = dest.join(rel);
        if e.is_dir() {
            std::fs::create_dir_all(&out)?;
        } else {
            if let Some(p) = out.parent() {
                std::fs::create_dir_all(p)?;
            }
            let mut f = std::fs::File::create(&out)?;
            left -= std::io::copy(&mut (&mut e).take(left), &mut f)?;
            if left == 0 && e.read(&mut [0u8; 1])? > 0 {
                return Err("What's in the zip doesn't fit on this server's disk".into());
            }
            #[cfg(unix)]
            if let Some(mode) = e.unix_mode() {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&out, std::fs::Permissions::from_mode((mode & 0o777) | 0o600))?;
            }
        }
    }
    Ok(())
}

/// Delete the oldest backups so at most `keep` stay (0 keeps all). Returns what was deleted.
pub fn prune(dir: &Path, keep: usize) -> std::io::Result<Vec<String>> {
    if keep == 0 {
        return Ok(vec![]);
    }
    // Names are dates, so sorting by name sorts by age.
    let mut names: Vec<String> = std::fs::read_dir(dir)?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.ends_with(".zip") && valid_name(n).is_ok())
        .collect();
    names.sort();
    let extra = names.len().saturating_sub(keep);
    let gone: Vec<String> = names.into_iter().take(extra).collect();
    for n in &gone {
        std::fs::remove_file(dir.join(n))?;
    }
    Ok(gone)
}

fn check(st: &AppState, user: &AuthUser, id: &str) -> ApiResult<(crate::store::ServerConfig, PathBuf)> {
    user.require_server(id)?;
    let cfg = st.server(id)?;
    let dir = st.backup_dir(id);
    std::fs::create_dir_all(&dir)?;
    Ok((cfg, dir))
}

pub async fn list(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>) -> ApiResult<Json<Vec<Backup>>> {
    let (_, dir) = check(&st, &user, &id)?;
    let mut out = Vec::new();
    for e in std::fs::read_dir(&dir)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().to_string();
        if !name.ends_with(".zip") {
            continue;
        }
        let md = e.metadata()?;
        let created = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0);
        out.push(Backup { name, size: md.len(), created });
    }
    out.sort_by(|a, b| b.created.cmp(&a.created).then(b.name.cmp(&a.name)));
    Ok(Json(out))
}

pub async fn create(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>) -> ApiResult<Json<serde_json::Value>> {
    let (cfg, _) = check(&st, &user, &id)?;
    let name = to_the_end(async move { make_backup(&st, &cfg).await }).await?.map_err(AppError::from)?;
    Ok(Json(serde_json::json!({ "name": name })))
}

/// Work that must not stop halfway when the browser is closed, like when the server has been told to
/// stop saving, or its files are being swapped.
pub async fn to_the_end<T: Send + 'static>(work: impl std::future::Future<Output = T> + Send + 'static) -> ApiResult<T> {
    Ok(tokio::spawn(work).await?)
}

/// Half backups from when the panel was stopped halfway. They'd take room that nobody sees.
pub fn clear_halves(dir: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().ends_with(".zip.part") {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Make a backup of a server (used by the Backups tab and by schedules). Returns its file name.
pub async fn make_backup(st: &AppState, cfg: &crate::store::ServerConfig) -> Result<String, String> {
    // Also keeps the files where they are until the backup is done.
    let _hold = crate::disks::hold(&cfg.id).await;
    let room = crate::disks::room(st, &st.server(&cfg.id).unwrap_or_else(|_| cfg.clone())).map_err(|e| e.message)?;
    let dir = st.backup_dir(&cfg.id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let rt = st.manager.get(cfg);
    let saves = !matches!(cfg.flavor.as_str(), "velocity" | "pumpkin");
    let running = rt.status() == Status::Running && saves && !matches!(cfg.edition, Edition::Bot | Edition::Game);
    // PocketMine and BetterAltay use the same commands as Java servers.
    let words = if crate::flavors::php_api(&cfg.flavor).is_some() { Edition::Java } else { cfg.edition };
    if running {
        // Ask the server to write everything to disk first.
        match words {
            Edition::Java => {
                let _ = rt.send_command("save-off").await;
                let _ = rt.send_command("save-all flush").await;
            }
            Edition::Bedrock => {
                let _ = rt.send_command("save hold").await;
            }
            Edition::Bot | Edition::Game => {}
        }
        tokio::time::sleep(Duration::from_secs(4)).await;
    }
    let name = format!("{}.zip", chrono::Local::now().format("%Y-%m-%d_%H-%M-%S"));
    rt.push(format!("[Panel] Making backup {name}..."));
    let dest = dir.join(&name);
    let part = dest.with_extension("zip.part");
    let file = std::fs::File::create(&part).map_err(|e| e.to_string())?;
    let (exclude, compress) = (cfg.backup_exclude.clone(), cfg.backup_compress);
    let result = st.jail(cfg).sync(move |src| zip_dir(src, file, &exclude, compress, room).map_err(why)).await.and_then(|r| r);
    let result = result.and_then(|()| std::fs::rename(&part, &dest).map_err(|e| e.to_string()));
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    let result = result.map_err(|e| if is_full(&e) { format!("There's no room for the backup on this server's disk. Nothing was deleted. Delete old backups or files, or get a bigger disk limit. Backups count for the limit too ({}).", crate::disks::size(cfg.disk_mb)) } else { e });
    if running {
        let _ = match words {
            Edition::Java => rt.send_command("save-on").await,
            Edition::Bedrock => rt.send_command("save resume").await,
            Edition::Bot | Edition::Game => Ok(()),
        };
    }
    result?;
    rt.push(format!("[Panel] Backup {name} is done."));
    rt.emit("backup", format!("Backup {name} is done."));
    let keep = st.store.read(|d| d.settings.max_backups) as usize;
    for old in prune(&dir, keep).map_err(|e| e.to_string())? {
        rt.push(format!("[Panel] Deleted old backup {old} (the panel keeps {keep})."));
    }
    Ok(name)
}

pub async fn download(State(st): State<AppState>, user: AuthUser, AxPath((id, name)): AxPath<(String, String)>) -> ApiResult<Response> {
    let (_, dir) = check(&st, &user, &id)?;
    valid_name(&name)?;
    let p = dir.join(&name);
    if !p.is_file() {
        return Err(AppError::not_found("That backup doesn't exist"));
    }
    crate::files::stream_file(&p).await
}

pub async fn restore(State(st): State<AppState>, user: AuthUser, AxPath((id, name)): AxPath<(String, String)>) -> ApiResult<Json<serde_json::Value>> {
    let (cfg, dir) = check(&st, &user, &id)?;
    valid_name(&name)?;
    let zip_path = dir.join(&name);
    if !zip_path.is_file() {
        return Err(AppError::not_found("That backup doesn't exist"));
    }
    let rt = st.manager.get(&cfg);
    if rt.status() != Status::Stopped {
        return Err(AppError::conflict("Stop the server before restoring a backup"));
    }
    let zip = std::fs::File::open(&zip_path)?;
    rt.push(format!("[Panel] Restoring backup {name}..."));
    // Nothing else can start or install while the files are swapped.
    rt.set_status(Status::Installing);
    to_the_end(async move {
        let r = replace_files(&st, &cfg, zip).await;
        rt.push(match &r {
            Ok(()) => format!("[Panel] Restored backup {name}."),
            Err(e) => format!("[Panel] The backup wasn't restored: {e}"),
        });
        rt.set_status(Status::Stopped);
        r
    })
    .await?
    .map_err(AppError::from)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// Put a zip's files in place of a stopped server's. They're unpacked next to the server first, so a
/// broken zip leaves the server untouched.
pub async fn replace_files(st: &AppState, cfg: &crate::store::ServerConfig, zip: std::fs::File) -> Result<(), String> {
    let text = |e: std::io::Error| e.to_string();
    let dir = st.server_dir(&cfg.id);
    let own_disk = crate::disks::own_disk(&st.data_dir, &cfg.id).is_some();
    // Files on a full disk only fit after the old ones are gone. Then they wait outside for a moment.
    let room = crate::disks::usage(st, cfg).map(|u| u.room);
    let big = zip::ZipArchive::new(std::io::BufReader::new(&zip)).ok().and_then(|z| z.decompressed_size()).unwrap_or(u128::MAX);
    let outside = own_disk && room.is_some_and(|r| big + big / 20 + 8 * 1024 * 1024 > r as u128);
    let new = if own_disk && !outside { dir.with_file_name("files.new") } else { st.data_dir.join("servers").join(format!("{}.new", cfg.id)) };
    let most = if cfg.disk_mb == 0 { u64::MAX } else { cfg.disk_mb as u64 * 1024 * 1024 };
    if new.exists() {
        std::fs::remove_dir_all(&new).map_err(text)?;
    }
    crate::jail::make_dir(&new, cfg.uid).map_err(text)?;
    let r = crate::jail::Jail::new(cfg.uid, crate::docker::full_path(&new)).sync(move |d| unzip_into(zip, d, most).map_err(why)).await.and_then(|r| r);
    let (n, d, old) = (new.clone(), dir.clone(), st.backup_dir(&cfg.id));
    let r = match r {
        Ok(()) => tokio::task::spawn_blocking(move || {
            if outside {
                // Checked before the old files go, so there's always one whole set.
                let (takes, kept) = (crate::disks::measure(&n), crate::disks::measure(&old));
                if takes + takes / 50 + kept > most {
                    return Err("What's in the zip doesn't fit on this server's disk. Delete old backups, or get a bigger disk limit.".to_string());
                }
            }
            if d.exists() {
                std::fs::remove_dir_all(&d).map_err(text)?;
            }
            if outside { crate::disks::bring_in(&n, &d) } else { std::fs::rename(&n, &d).map_err(text) }
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r),
        Err(e) => Err(e),
    };
    // After a failed copy the files outside are the only whole set, so they stay.
    if new.exists() && dir.exists() {
        let _ = std::fs::remove_dir_all(&new);
    }
    r
}

pub async fn delete(State(st): State<AppState>, user: AuthUser, AxPath((id, name)): AxPath<(String, String)>) -> ApiResult<Json<serde_json::Value>> {
    let (_, dir) = check(&st, &user, &id)?;
    valid_name(&name)?;
    std::fs::remove_file(dir.join(&name)).map_err(|_| AppError::not_found("That backup doesn't exist"))?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zip_round_trip() {
        let src = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(src.path().join("world/region")).unwrap();
        std::fs::write(src.path().join("world/region/r.0.0.mca"), vec![7u8; 100_000]).unwrap();
        std::fs::write(src.path().join("server.properties"), "a=b\n").unwrap();
        let out = tempfile::tempdir().unwrap();
        let z = out.path().join("b.zip");
        zip_dir(src.path(), std::fs::File::create(&z).unwrap(), &[], true, u64::MAX).unwrap();
        let small = zip_dir(src.path(), std::fs::File::create(out.path().join("s")).unwrap(), &[], false, 50_000).map_err(why).unwrap_err();
        assert!(is_full(&small), "{small}");
        std::fs::remove_file(out.path().join("s")).unwrap();
        let dest = tempfile::tempdir().unwrap();
        unzip_into(std::fs::File::open(&z).unwrap(), dest.path(), 100_004).unwrap();
        assert!(unzip_into(std::fs::File::open(&z).unwrap(), tempfile::tempdir().unwrap().path(), 100_003).is_err());
        assert_eq!(std::fs::read(dest.path().join("world/region/r.0.0.mca")).unwrap().len(), 100_000);
        assert_eq!(std::fs::read_to_string(dest.path().join("server.properties")).unwrap(), "a=b\n");
        assert!(valid_name("2026-12-23_10-00-00.zip").is_ok());
        assert!(valid_name("../x.zip").is_err());
        for n in ["2026-01-01_00-00-00.zip", "2026-01-02_00-00-00.zip", "2026-01-03_00-00-00.zip"] {
            std::fs::write(out.path().join(n), b"z").unwrap();
        }
        let gone = prune(out.path(), 2).unwrap();
        assert_eq!(gone, vec!["2026-01-01_00-00-00.zip", "2026-01-02_00-00-00.zip"]);
        assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 2);
    }
}
