//! How much disk a server can take.
//!
//! A server with a limit gets a disk of its own: one file, data/disks/<id>.img, with an ordinary
//! ext4 file system in it, that Linux shows as the folder data/disks/<id>. The server's files and its
//! backups are both in there, so Linux itself holds the limit, whoever writes: the game, an upload,
//! an unpacked zip or a backup. The file only takes the space that's really used. It works on every
//! disk the computer has, because nothing has to be switched on for that disk first.
//!
//! Some computers can't do this, like a container without extra rights. There the panel measures the
//! folders instead, and stops a server that's over its limit. That isn't strict: a server can go
//! over for a short while.
//!
//! Nothing is ever deleted to stay under a limit.

use crate::error::{ApiResult, AppError};
use crate::runtime::Status;
use crate::store::ServerConfig;
use crate::AppState;
use serde::Serialize;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::Duration;

const MB: u64 = 1024 * 1024;
/// The smallest disk that makes sense, and the biggest one.
pub const LEAST_MB: u32 = 200;
pub const MOST_MB: u32 = 100 * 1024 * 1024;
/// With less than this, a server doesn't start: it would break its world files.
const TIGHT: u64 = 16 * MB;
/// With less than this free on the computer itself, servers with a disk of their own don't start.
const COMPUTER_TIGHT: u64 = 512 * MB;

/// Can this computer give servers a disk of their own? Found out by making a small one.
static STRICT: OnceLock<Result<(), String>> = OnceLock::new();

pub fn strict() -> bool {
    matches!(STRICT.get(), Some(Ok(())))
}

/// Why it can't, for the admin.
pub fn why_not() -> Option<String> {
    STRICT.get().and_then(|r| r.as_ref().err().cloned())
}

// ---------- one at a time ----------

type Lock = Arc<tokio::sync::RwLock<()>>;
static LOCKS: LazyLock<Mutex<HashMap<String, Lock>>> = LazyLock::new(Default::default);

fn lock_of(id: &str) -> Lock {
    LOCKS.lock().unwrap().entry(id.to_string()).or_default().clone()
}

/// Held by everything that works on a server's files, so they aren't moved to another disk meanwhile.
pub async fn hold(id: &str) -> tokio::sync::OwnedRwLockReadGuard<()> {
    lock_of(id).read_owned().await
}

/// Wait until nothing works on the files. It never stands in line, so it can't make work that has
/// already begun wait for itself.
async fn alone(id: &str) -> Result<tokio::sync::OwnedRwLockWriteGuard<()>, String> {
    for _ in 0..600 {
        if let Ok(g) = lock_of(id).try_write_owned() {
            return Ok(g);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("The server's files are in use, for example by a download or a backup. Try again when that's done.".into())
}

// ---------- the system's own programs ----------

/// The panel's service sees the disks of the computer, but what it mounts itself stays its own, and
/// Docker wouldn't see it. So these programs run where the computer's first program runs.
fn outside() -> bool {
    static OUT: OnceLock<bool> = OnceLock::new();
    *OUT.get_or_init(|| match (std::fs::read_link("/proc/self/ns/mnt"), std::fs::read_link("/proc/1/ns/mnt")) {
        (Ok(a), Ok(b)) => a != b,
        _ => false,
    })
}

fn run<S: AsRef<OsStr>>(program: &str, args: &[S], fine: &[i32]) -> Result<(), String> {
    run_in(outside(), program, args, fine)
}

fn run_in<S: AsRef<OsStr>>(outside: bool, program: &str, args: &[S], fine: &[i32]) -> Result<(), String> {
    let mut c = if outside {
        let mut c = std::process::Command::new("nsenter");
        c.args(["--mount=/proc/1/ns/mnt", "--", program]);
        c
    } else {
        std::process::Command::new(program)
    };
    let out = c.args(args).env("LC_ALL", "C").current_dir("/").stdin(std::process::Stdio::null()).output().map_err(|e| format!("{program} isn't on this computer ({e})"))?;
    if out.status.success() || out.status.code().is_some_and(|c| fine.contains(&c)) {
        return Ok(());
    }
    let text = String::from_utf8_lossy(if out.stderr.is_empty() { &out.stdout } else { &out.stderr }).to_string();
    Err(format!("{program}: {}", text.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("it failed").trim().chars().take(200).collect::<String>()))
}

struct Mount {
    device: String,
    read_only: bool,
}

/// Is something mounted on exactly this folder, as the panel sees it?
fn mounted(dir: &Path) -> Option<Mount> {
    mounted_for("self", dir)
}

/// The same, as Docker and the rest of the computer see it.
fn mounted_outside(dir: &Path) -> Option<Mount> {
    mounted_for("1", dir)
}

fn mounted_for(who: &str, dir: &Path) -> Option<Mount> {
    let dir = crate::docker::full_path(dir);
    let text = std::fs::read_to_string(format!("/proc/{}/mountinfo", if outside() { who } else { "self" })).ok()?;
    find_mount(&text, &dir.to_string_lossy())
}

fn find_mount(mountinfo: &str, dir: &str) -> Option<Mount> {
    mountinfo.lines().filter_map(|l| {
        // 36 35 7:0 / /the/folder rw,nosuid shared:1 - ext4 /dev/loop0 rw,errors=remount-ro
        let (a, b) = l.split_once(" - ")?;
        let at = a.split(' ').nth(4)?.replace("\\040", " ").replace("\\011", "\t").replace("\\134", "\\");
        let mut b = b.split(' ');
        let (_kind, device, options) = (b.next()?, b.next()?, b.next().unwrap_or(""));
        (at == dir).then(|| Mount { device: device.to_string(), read_only: options.split(',').any(|o| o == "ro") })
    }).last()
}

// ---------- making, opening and closing a disk ----------

/// How big the file is for a limit. The file system needs some of it for itself, so the server gets
/// all of its limit.
fn image_bytes(mb: u32) -> u64 {
    let b = mb as u64 * MB;
    (b + b * 35 / 1000 + 24 * MB).next_multiple_of(4 * MB)
}

fn make_image(image: &Path, mb: u32) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    let _ = std::fs::remove_file(image);
    let f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(image).map_err(|e| e.to_string())?;
    // On Btrfs a file that changes in the middle gets slow, unless it's told not to copy.
    let _ = run("chattr", &[OsStr::new("+C"), image.as_os_str()], &[]);
    f.set_len(image_bytes(mb)).map_err(|e| e.to_string())?;
    drop(f);
    // Room for many small files, like the ones of a Node.js bot.
    let opts = ["-q", "-F", "-b", "4096", "-m", "0", "-i", "8192", "-J", "size=16", "-E", "lazy_itable_init=1,lazy_journal_init=1"];
    let mut args: Vec<&OsStr> = opts.iter().map(OsStr::new).collect();
    args.push(image.as_os_str());
    run("mkfs.ext4", &args, &[])
}

/// The loop device that this file is open as, if there is one.
fn device_of(image: &Path) -> Option<String> {
    let path = crate::docker::full_path(image);
    std::fs::read_dir("/sys/block").ok()?.flatten().find_map(|e| {
        let used = std::fs::read_to_string(e.path().join("loop/backing_file")).ok()?;
        (Path::new(used.trim_end_matches('\n')) == path).then(|| format!("/dev/{}", e.file_name().to_string_lossy()))
    })
}

/// Make the disk usable. After a power cut Linux repairs what it can first.
fn open(image: &Path, dir: &Path) -> Result<(), String> {
    if let Some(m) = mounted_outside(dir) {
        // Linux closes a disk for writing after an error, like when the computer itself was full.
        if m.read_only {
            close(dir)?;
        }
    }
    if mounted_outside(dir).is_none() {
        if mounted(dir).is_some() {
            close(dir)?;
        }
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        set_mode(dir, 0o700)?;
        // Never the same file twice: another program can still have the disk open.
        let busy = device_of(image);
        // 1 is "repaired". Anything worse needs a person to look at it.
        if busy.is_none() {
            run("e2fsck", &[OsStr::new("-p"), image.as_os_str()], &[1]).map_err(|e| format!("The server's disk is damaged. An admin can repair it with: sudo e2fsck {} ({e})", image.display()))?;
        }
        let (opts, what) = match &busy {
            Some(device) => ("nosuid,nodev,noatime,discard,errors=remount-ro", OsStr::new(device)),
            None => ("loop,nosuid,nodev,noatime,discard,errors=remount-ro", image.as_os_str()),
        };
        let opts = ["-t", "ext4", "-o", opts].map(OsStr::new).into_iter().chain([what, dir.as_os_str()]).collect::<Vec<_>>();
        run("mount", &opts, &[])?;
    }
    // On most computers the panel sees it by itself now. On others it needs its own look at the same disk.
    if mounted(dir).is_none() {
        let device = mounted_outside(dir).ok_or("the disk didn't stay")?.device;
        let r = run_in(false, "mount", &[OsStr::new("-t"), OsStr::new("ext4"), OsStr::new("-o"), OsStr::new("nosuid,nodev,noatime,discard,errors=remount-ro"), OsStr::new(&device), dir.as_os_str()], &[]);
        if r.is_err() || mounted(dir).is_none() {
            let _ = close(dir);
            return Err(r.err().unwrap_or_else(|| "the panel can't see the disk it made".into()));
        }
    }
    set_mode(dir, 0o711)?;
    let _ = std::fs::remove_dir(dir.join("lost+found"));
    Ok(())
}

/// Unmount it everywhere. `lazy`: let go of it now, also when a file on it is still open.
fn unmount(dir: &Path, lazy: bool) -> Result<(), String> {
    let args: Vec<&OsStr> = lazy.then_some(OsStr::new("-l")).into_iter().chain([dir.as_os_str()]).collect();
    if mounted_outside(dir).is_some() {
        run("umount", &args, &[])?;
    }
    if mounted(dir).is_some() {
        run_in(false, "umount", &args, &[])?;
    }
    Ok(())
}

fn close(dir: &Path) -> Result<(), String> {
    for _ in 0..40 {
        if unmount(dir, false).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    unmount(dir, false)
}

fn set_mode(p: &Path, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).map_err(|e| e.to_string())
}

/// The two folders on a disk: the server's own, and one for backups that it can't reach.
fn make_folders(dir: &Path, uid: u32) -> Result<(), String> {
    crate::jail::make_dir(&dir.join("files"), uid).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir.join("backups")).map_err(|e| e.to_string())?;
    set_mode(&dir.join("backups"), 0o700)
}

/// Copy everything in a folder, with its owners and links as they are. `to` is new and empty.
fn copy(from: &Path, to: &Path) -> Result<(), String> {
    if !from.is_dir() {
        return Ok(());
    }
    run("cp", &[OsStr::new("-a"), OsStr::new("--sparse=always"), OsStr::new("--"), from.join(".").as_os_str(), to.as_os_str()], &[])
}

/// Copy a folder's files onto a server's disk, then take the folder away.
pub fn bring_in(from: &Path, to: &Path) -> Result<(), String> {
    let part = to.with_file_name("files.part");
    let _ = std::fs::remove_dir_all(&part);
    std::fs::create_dir(&part).and_then(|()| std::os::unix::fs::chown(&part, std::fs::metadata(from).map(|m| std::os::unix::fs::MetadataExt::uid(&m)).ok(), std::fs::metadata(from).map(|m| std::os::unix::fs::MetadataExt::gid(&m)).ok())).map_err(|e| e.to_string())?;
    set_mode(&part, 0o700)?;
    copy(from, &part).map_err(plain_words)?;
    std::fs::rename(&part, to).map_err(|e| e.to_string())
}

/// What a folder really takes. Links aren't followed.
pub fn measure(dir: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    let mut twice = std::collections::HashSet::new();
    walkdir::WalkDir::new(dir)
        .follow_links(false)
        .into_iter()
        .flatten()
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.nlink() < 2 || m.is_dir() || twice.insert((m.dev(), m.ino())))
        .map(|m| m.blocks() * 512)
        .sum()
}

/// All and free bytes of the disk that a folder is on.
pub fn space(dir: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: a plain system call that fills in `s`.
    unsafe {
        let mut s: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(c.as_ptr(), &mut s) == 0).then(|| (s.f_blocks as u64 * s.f_frsize as u64, s.f_bavail as u64 * s.f_frsize as u64))
    }
}

/// What all servers' own disks take of the computer's disk.
pub fn taken(data_dir: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::read_dir(data_dir.join("disks")).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".img")).filter_map(|e| e.metadata().ok()).map(|m| m.blocks() * 512).sum()
}

fn gb(bytes: u64) -> String {
    if bytes >= 1024 * MB { format!("{:.1} GB", bytes as f64 / (1024 * MB) as f64).replace(".0 ", " ") } else { format!("{} MB", bytes.div_ceil(MB)) }
}

pub fn size(mb: u32) -> String {
    gb(mb as u64 * MB)
}

// ---------- where things are ----------

fn image(st: &AppState, id: &str) -> PathBuf {
    st.data_dir.join("disks").join(format!("{id}.img"))
}
fn folder(st: &AppState, id: &str) -> PathBuf {
    st.data_dir.join("disks").join(id)
}

/// Does this server have a disk of its own? Every path to its files goes by this.
pub fn own_disk(data_dir: &Path, id: &str) -> Option<PathBuf> {
    let d = data_dir.join("disks");
    d.join(format!("{id}.img")).exists().then(|| d.join(id))
}

// ---------- how full ----------

#[derive(Serialize, Clone, Copy, Debug)]
pub struct Usage {
    pub used: u64,
    pub limit: u64,
    /// What can still be written.
    pub room: u64,
}

/// Measured folders, for servers without a disk of their own.
static MEASURED: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);

/// How full a server with a limit is. None: it has no limit, or wasn't measured yet.
pub fn usage(st: &AppState, cfg: &ServerConfig) -> Option<Usage> {
    if cfg.disk_mb == 0 {
        return None;
    }
    let limit = cfg.disk_mb as u64 * MB;
    match own_disk(&st.data_dir, &cfg.id) {
        Some(d) => {
            mounted(&d)?;
            let (all, free) = space(&d)?;
            let used = all.saturating_sub(free);
            Some(Usage { used: used.min(limit), limit, room: free.min(limit.saturating_sub(used)) })
        }
        None => {
            let used = *MEASURED.lock().unwrap().get(&cfg.id)?;
            Some(Usage { used, limit, room: limit.saturating_sub(used) })
        }
    }
}

fn measure_now(st: &AppState, id: &str) -> u64 {
    let n = measure(&st.server_dir(id)) + measure(&st.backup_dir(id));
    MEASURED.lock().unwrap().insert(id.to_string(), n);
    n
}

fn full(cfg: &ServerConfig) -> String {
    format!("This server's disk is full ({}). Delete files or backups, or ask an admin for a bigger disk limit.", size(cfg.disk_mb))
}

/// Before something is added to a server: what may still be written, at most. An error when it's full.
pub fn room(st: &AppState, cfg: &ServerConfig) -> ApiResult<u64> {
    match usage(st, cfg) {
        None => Ok(u64::MAX),
        Some(u) if u.room == 0 => Err(AppError::new(axum::http::StatusCode::INSUFFICIENT_STORAGE, full(cfg))),
        Some(u) => Ok(u.room),
    }
}

/// Linux's own words for a full disk mean little to most people.
pub fn plain_words(text: String) -> String {
    let mut out = text;
    for words in ["No space left on device (os error 28)", "Disk quota exceeded (os error 122)", "No space left on device"] {
        out = out.replace(words, "the disk is full. Delete files or backups, or get a bigger disk limit");
    }
    out
}

// ---------- getting a server's disk ready ----------

/// Bring a server's disk in line with its limit. Called when it's made, before every start and
/// before every install, while the server is stopped. `say` tells the owner about slow work.
pub async fn ready(st: &AppState, cfg: &ServerConfig, say: impl Fn(String) + Send + Sync + 'static) -> Result<(), String> {
    let (img, dir) = (image(st, &cfg.id), folder(st, &cfg.id));
    if !img.exists() && (cfg.disk_mb == 0 || !strict()) {
        return Ok(());
    }
    let _alone = alone(&cfg.id).await?;
    let (st, cfg) = (st.clone(), cfg.clone());
    tokio::task::spawn_blocking(move || {
        let id = &cfg.id;
        let limit = cfg.disk_mb as u64 * MB;
        if !img.exists() {
            let used = measure_now(&st, id);
            if used > limit {
                return Err(too_much(&cfg, used));
            }
            if let Err(e) = move_to(&st, &cfg, Some(cfg.disk_mb), used, &say) {
                tracing::warn!("{} has no disk of its own yet: {e}", cfg.name);
                say(format!("[Panel] This server couldn't get a disk of its own ({e}). The panel watches how much it takes instead."));
            }
            return Ok(());
        }
        open(&img, &dir)?;
        make_folders(&dir, cfg.uid)?;
        let (all, free) = space(&dir).unwrap_or((0, 0));
        let used = all.saturating_sub(free);
        if cfg.disk_mb == 0 {
            return move_to(&st, &cfg, None, used, &say);
        }
        let (now, want) = (std::fs::metadata(&img).map_err(|e| e.to_string())?.len(), image_bytes(cfg.disk_mb));
        // The file can be big enough while the file system in it isn't yet.
        if want > now || all < limit {
            return grow(&img, &dir, want).or_else(|e| grow_closed(&img, &dir, want).map_err(|_| e));
        }
        if used > limit {
            return Err(too_much(&cfg, used));
        }
        if want < now {
            // Only to give the promised room back. The limit holds without it at the next try too.
            if let Err(e) = move_to(&st, &cfg, Some(cfg.disk_mb), used, &say) {
                return Err(format!("The server's disk couldn't be made smaller: {e}"));
            }
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn too_much(cfg: &ServerConfig, used: u64) -> String {
    format!("This server takes {} and its disk limit is {}. Nothing was deleted. Delete files or backups yourself, or ask an admin for a bigger limit.", gb(used), size(cfg.disk_mb))
}

/// Never shorter: the end of the file can hold somebody's world.
fn longer(img: &Path, want: u64) -> Result<(), String> {
    let f = std::fs::OpenOptions::new().write(true).open(img).map_err(|e| e.to_string())?;
    if f.metadata().map_err(|e| e.to_string())?.len() < want { f.set_len(want).map_err(|e| e.to_string()) } else { Ok(()) }
}

fn grow(img: &Path, dir: &Path, want: u64) -> Result<(), String> {
    let device = mounted(dir).ok_or("The server's disk isn't there")?.device;
    longer(img, want)?;
    run("losetup", &["-c", &device], &[])?;
    run("resize2fs", &[&device], &[]).map_err(|e| format!("The server's disk couldn't be made bigger: {e}"))
}

/// The same for computers that don't allow it while the disk is in use.
fn grow_closed(img: &Path, dir: &Path, want: u64) -> Result<(), String> {
    close(dir)?;
    let done = longer(img, want).and_then(|()| run("e2fsck", &[OsStr::new("-f"), OsStr::new("-p"), img.as_os_str()], &[1])).and_then(|()| run("resize2fs", &[img], &[]));
    open(img, dir).and(done)
}

/// Move a server's files and backups to a new disk of this size, or with None to ordinary folders.
/// The old ones stay until everything is copied.
fn move_to(st: &AppState, cfg: &ServerConfig, mb: Option<u32>, used: u64, say: &dyn Fn(String)) -> Result<(), String> {
    let id = &cfg.id;
    let text = |e: std::io::Error| e.to_string();
    let (img, dir) = (image(st, id), folder(st, id));
    let had = img.exists();
    let (from_files, from_backups) = (st.server_dir(id), st.backup_dir(id));
    let free = space(&st.data_dir).map(|s| s.1).unwrap_or(0);
    if used > 50 * MB && free < used + COMPUTER_TIGHT {
        return Err(format!("the computer has {} free, and moving the files needs {}", gb(free), gb(used + COMPUTER_TIGHT)));
    }
    if used > 200 * MB {
        say(format!("[Panel] Moving the server's files ({}) because its disk limit changed. This can take a while.", gb(used)));
    }
    let Some(mb) = mb else {
        let (plain, plain_b) = (st.data_dir.join("servers").join(id), st.data_dir.join("backups").join(id));
        let _ = std::fs::remove_dir_all(&plain);
        crate::jail::make_dir(&plain, cfg.uid).map_err(text)?;
        std::fs::create_dir_all(&plain_b).map_err(text)?;
        copy(&from_files, &plain).and_then(|()| copy(&from_backups, &plain_b))?;
        run::<&str>("sync", &[], &[])?;
        close(&dir)?;
        std::fs::remove_file(&img).map_err(text)?;
        let _ = std::fs::remove_dir(&dir);
        return Ok(());
    };
    let (new_img, new_dir) = (img.with_extension("img.new"), dir.with_file_name(format!("{id}.new")));
    let made = make_image(&new_img, mb).and_then(|()| open(&new_img, &new_dir)).and_then(|()| make_folders(&new_dir, cfg.uid)).and_then(|()| copy(&from_files, &new_dir.join("files"))).and_then(|()| copy(&from_backups, &new_dir.join("backups")));
    // Unmounting also writes everything to the computer's disk.
    let made = close(&new_dir).and(made);
    let _ = std::fs::remove_dir(&new_dir);
    if let Err(e) = made {
        let _ = std::fs::remove_file(&new_img);
        return Err(plain_words(e));
    }
    if had {
        close(&dir)?;
    }
    // From here on the new disk is the one that counts.
    std::fs::rename(&new_img, &img).map_err(text)?;
    open(&img, &dir)?;
    if !had {
        clear_plain(st, id);
    }
    Ok(())
}

/// Take away the ordinary folders of a server whose files are on their own disk now.
fn clear_plain(st: &AppState, id: &str) {
    for p in ["servers", "backups"].map(|d| st.data_dir.join(d).join(id)) {
        if p.is_dir() {
            if let Err(e) = std::fs::remove_dir_all(&p) {
                tracing::warn!("Couldn't clear {}: {e}", p.display());
            }
        }
    }
}

/// Make a server's disk bigger while it runs. When that can't be done, and when it gets smaller, it
/// waits for the next start.
pub async fn grow_now(st: &AppState, cfg: &ServerConfig) {
    let (img, dir) = (image(st, &cfg.id), folder(st, &cfg.id));
    let want = image_bytes(cfg.disk_mb);
    if cfg.disk_mb == 0 || !img.exists() || mounted(&dir).is_none() || space(&dir).is_none_or(|(all, _)| all >= cfg.disk_mb as u64 * MB) {
        return;
    }
    let done = tokio::task::spawn_blocking(move || grow(&img, &dir, want)).await;
    if let Ok(Err(e)) = done {
        tracing::info!("{} gets its bigger disk at the next start: {e}", cfg.name);
    }
}

/// Everything that can keep a server from starting because of its disk.
pub fn may_start(st: &AppState, cfg: &ServerConfig) -> Result<(), String> {
    if own_disk(&st.data_dir, &cfg.id).is_some() && space(&st.data_dir).is_some_and(|(_, free)| free < COMPUTER_TIGHT) {
        return Err("The computer's own disk is almost full, so a server could lose data. An admin has to free some space first.".into());
    }
    let tight = || usage(st, cfg).is_some_and(|u| u.room < TIGHT);
    if tight() {
        // Room from files that were deleted just now can take a few seconds to show.
        if let Ok(f) = own_disk(&st.data_dir, &cfg.id).map_or(Err(()), |d| std::fs::File::open(d).map_err(|_| ())) {
            // SAFETY: a plain system call on an open folder.
            unsafe { libc::syncfs(std::os::fd::AsRawFd::as_raw_fd(&f)) };
        } else {
            measure_now(st, &cfg.id);
        }
        if tight() {
            return Err(full(cfg));
        }
    }
    Ok(())
}

/// Take a deleted server's disk away. Backups that stay go to the ordinary folder first.
pub fn erase(st: &AppState, id: &str, backups: bool) -> Result<(), String> {
    MEASURED.lock().unwrap().remove(id);
    LOCKS.lock().unwrap().remove(id);
    LEVELS.lock().unwrap().remove(id);
    let (img, dir) = (image(st, id), folder(st, id));
    if !img.exists() {
        return Ok(());
    }
    if !backups {
        open(&img, &dir)?;
        let to = st.data_dir.join("backups").join(id);
        std::fs::create_dir_all(&to).map_err(|e| e.to_string())?;
        copy(&dir.join("backups"), &to)?;
    }
    if close(&dir).is_err() {
        // Someone still downloads a file from it. It goes when that's done.
        unmount(&dir, true)?;
    }
    std::fs::remove_file(&img).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir(&dir);
    Ok(())
}

// ---------- when the panel starts, and after ----------

/// Find out what this computer can do, and open every server's disk. Before any server starts.
pub fn start(st: &AppState) {
    let disks = st.data_dir.join("disks");
    let _ = std::fs::create_dir_all(&disks);
    let _ = set_mode(&disks, 0o711);
    let test = || -> Result<(), String> {
        if !crate::jail::is_root() {
            return Err("the panel doesn't run as root".into());
        }
        if std::env::var("RPP_NO_DISKS").is_ok() {
            return Err("it's switched off".into());
        }
        let (img, dir) = (disks.join(".test.img"), disks.join(".test"));
        let r = make_image(&img, 20).and_then(|()| open(&img, &dir)).and_then(|()| std::fs::write(dir.join("x"), "x").map_err(|e| e.to_string()));
        let r = r.and(close(&dir));
        let _ = std::fs::remove_file(&img);
        let _ = std::fs::remove_dir(&dir);
        r
    };
    let r = test();
    if let Err(e) = &r {
        tracing::warn!("Disk limits aren't strict on this computer: {e}");
    }
    let _ = STRICT.set(r);
    // What a power cut left halfway. The real files are still where they were.
    for e in std::fs::read_dir(&disks).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.ends_with(".img.new") {
            let _ = close(&disks.join(name.trim_end_matches(".img.new").to_string() + ".new"));
            let _ = std::fs::remove_file(e.path());
        }
    }
    let ids: Vec<(String, u32)> = st.store.read(|d| d.servers.iter().map(|s| (s.id.clone(), s.uid)).collect());
    for (id, uid) in ids {
        let (img, dir) = (image(st, &id), folder(st, &id));
        if !img.exists() {
            crate::backups::clear_halves(&st.backup_dir(&id));
            continue;
        }
        match open(&img, &dir).and_then(|()| make_folders(&dir, uid)) {
            Ok(()) => {
                crate::backups::clear_halves(&dir.join("backups"));
                clear_plain(st, &id);
            }
            Err(e) => tracing::error!("The disk of server {id} couldn't be opened: {e}"),
        }
    }
}

/// How full each server was the last time: 0 fine, 1 almost full, 2 full.
static LEVELS: LazyLock<Mutex<HashMap<String, u8>>> = LazyLock::new(Default::default);

fn level(u: &Usage) -> u8 {
    if u.room < TIGHT.max(u.limit / 200) { 2 } else if u.used >= u.limit / 10 * 9 { 1 } else { 0 }
}

/// Tell owners when a disk gets full, and hold servers without a disk of their own to their limit.
pub async fn watch(st: AppState) {
    let mut turn = 0u32;
    loop {
        let servers: Vec<ServerConfig> = st.store.read(|d| d.servers.iter().filter(|s| s.disk_mb > 0).cloned().collect());
        for cfg in servers {
            let rt = st.manager.get(&cfg);
            let own = own_disk(&st.data_dir, &cfg.id).is_some();
            if !own && (turn % 3 == 0 || MEASURED.lock().unwrap().get(&cfg.id).is_none()) {
                let (st, id) = (st.clone(), cfg.id.clone());
                let _ = tokio::task::spawn_blocking(move || measure_now(&st, &id)).await;
            }
            let Some(u) = usage(&st, &cfg) else { continue };
            let (now, before) = (level(&u), LEVELS.lock().unwrap().insert(cfg.id.clone(), level(&u)).unwrap_or(0));
            if now > before {
                let text = if now == 2 { format!("{} Nothing was deleted.", full(&cfg)) } else { format!("This server's disk is almost full: {} of {}.", gb(u.used), size(cfg.disk_mb)) };
                rt.push(format!("[Panel] {text}"));
                rt.emit("disk", text);
            }
            if !own && u.room == 0 && matches!(rt.status(), Status::Running | Status::Starting) {
                rt.push("[Panel] The server is being stopped, because it's over its disk limit. Nothing was deleted.");
                let (st, cfg) = (st.clone(), cfg.clone());
                tokio::spawn(async move { st.manager.stop(&cfg, None).await });
            }
        }
        turn = turn.wrapping_add(1);
        tokio::time::sleep(Duration::from_secs(10)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mounts_are_found() {
        let t = "36 35 7:0 / /var/lib/x/disks/ab rw,nosuid shared:1 - ext4 /dev/loop3 rw,errors=remount-ro\n37 35 7:1 / /a\\040b rw - ext4 /dev/loop4 ro\n38 35 7:1 / / rw - ext4 /dev/sda1 rw\n";
        let m = find_mount(t, "/var/lib/x/disks/ab").unwrap();
        assert_eq!((m.device.as_str(), m.read_only), ("/dev/loop3", false));
        assert!(find_mount(t, "/a b").unwrap().read_only);
        assert!(find_mount(t, "/var/lib/x/disks").is_none());
    }

    #[test]
    fn words_and_sizes() {
        assert!(plain_words("write: No space left on device (os error 28)".into()).starts_with("write: the disk is full."));
        assert_eq!((size(10240), size(1536), size(500)), ("10 GB".to_string(), "1.5 GB".to_string(), "500 MB".to_string()));
        for mb in [200, 1000, 10240, 500_000] {
            assert!(image_bytes(mb) > mb as u64 * MB && image_bytes(mb) % 4096 == 0);
        }
        let u = |used: u64| Usage { used: used * MB, limit: 1000 * MB, room: (1000 - used) * MB };
        assert_eq!([level(&u(500)), level(&u(900)), level(&u(990))], [0, 1, 2]);
    }

    /// The real thing, where the tests may do that: a full disk stops writing, and growing helps.
    #[test]
    fn a_disk_holds_its_limit() {
        if !crate::jail::is_root() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let (img, dir) = (d.path().join("a.img"), d.path().join("a"));
        make_image(&img, 200).unwrap();
        if open(&img, &dir).is_err() {
            return;
        }
        let free = space(&dir).unwrap().1;
        let f = std::fs::write(dir.join("big"), vec![1u8; 230 * MB as usize]);
        let after = space(&dir).unwrap().1;
        std::fs::remove_file(dir.join("big")).unwrap();
        let bigger = grow(&img, &dir, image_bytes(300)).or_else(|_| grow_closed(&img, &dir, image_bytes(300))).map(|()| space(&dir).unwrap().1);
        close(&dir).unwrap();
        assert!(free >= 200 * MB && free < 225 * MB, "{free}");
        assert_eq!(f.unwrap_err().raw_os_error(), Some(28));
        assert!(after < 4 * MB, "{after}");
        assert!(bigger.unwrap() >= 300 * MB);
    }
}
