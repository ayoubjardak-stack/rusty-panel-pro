//! Work on a server's files as that server's own Linux user.
//!
//! The panel runs as root, because it starts containers and gives every server a Linux user of its
//! own. A server's owner can put any file or link in its folder, so the panel never touches those
//! files as root. Instead it uses a thread that first becomes the server's user, for good, and (where
//! the kernel has Landlock) can only change that one folder. A link that points at the panel's own
//! settings or at another server is then refused by Linux itself.
//!
//! Only the thread changes user, not the panel: Linux keeps these rights for each thread, and the
//! C library's functions, which would change every thread, aren't used here.

use crate::sandbox;
use std::future::Future;
use std::path::{Path, PathBuf};

/// Whose files, and which folder.
#[derive(Clone, Debug)]
pub struct Jail {
    /// 0 when the panel isn't root (while developing): then only the folder is limited.
    pub uid: u32,
    pub dir: PathBuf,
    /// Whose files, when it's a server's own folder. They can move to another disk (see disks.rs).
    pub server: Option<String>,
}

/// System files that downloads need: name lookup, certificates and the curl program.
const NET: &[&str] = &["/usr", "/bin", "/lib", "/lib64", "/etc", "/run/systemd/resolve", "/run/resolvconf", "/run/NetworkManager", "/run/connman"];

impl Jail {
    pub fn new(uid: u32, dir: PathBuf) -> Self {
        Jail { uid, dir, server: None }
    }

    /// Run async work in a new thread that is this server's user. Nothing in it can write the
    /// panel's own files, so results come back as the return value.
    pub async fn run<T, F, Fut>(&self, f: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce(PathBuf) -> Fut + Send + 'static,
        Fut: Future<Output = T>,
    {
        let mut me = self.clone();
        // Kept until the work is done, also when nobody waits for its answer any more.
        let hold = match &self.server {
            Some(id) => Some(crate::disks::hold(id).await),
            None => None,
        };
        if let (Some(id), Some(st)) = (&self.server, crate::STATE.get()) {
            me.dir = crate::docker::full_path(&st.server_dir(id));
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        std::thread::Builder::new()
            .name("server-files".into())
            .spawn(move || {
                let out = me.enter().map_err(|e| format!("Couldn't switch to the server's own user: {e}")).and_then(|()| {
                    // Made after the switch, so the threads this runtime starts are locked in too.
                    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
                    let out = rt.block_on(f(me.dir.clone()));
                    rt.shutdown_background();
                    Ok(out)
                });
                drop(hold);
                let _ = tx.send(out);
            })
            .map_err(|e| e.to_string())?;
        rx.await.map_err(|_| "The work on the server's files stopped halfway".to_string())?
    }

    /// The same for ordinary, blocking work.
    pub async fn sync<T, F>(&self, f: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce(&Path) -> T + Send + 'static,
    {
        self.run(move |dir| async move { f(&dir) }).await
    }

    #[cfg(target_os = "linux")]
    fn enter(&self) -> std::io::Result<()> {
        sandbox::limit_thread(&sandbox::Access { write: vec![self.dir.clone()], read: NET.iter().map(PathBuf::from).collect() })?;
        if self.uid == 0 {
            // Root here would mean the folder's limits are all that is left, so it's never allowed.
            return if is_root() { Err(std::io::Error::other("this server has no user of its own")) } else { Ok(()) };
        }
        let id = self.uid as libc::c_long;
        // SAFETY: plain system calls. Called directly, they change this thread only.
        unsafe {
            for r in [libc::syscall(libc::SYS_setgroups, 0usize, std::ptr::null::<u32>()), libc::syscall(libc::SYS_setresgid, id, id, id), libc::syscall(libc::SYS_setresuid, id, id, id)] {
                if r != 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            if libc::syscall(libc::SYS_geteuid) != id || libc::syscall(libc::SYS_setresuid, 0, 0, 0) == 0 {
                return Err(std::io::Error::other("the switch didn't hold"));
            }
        }
        Ok(())
    }

    #[cfg(not(target_os = "linux"))]
    fn enter(&self) -> std::io::Result<()> {
        Err(std::io::Error::other("only Linux can"))
    }
}

pub fn is_root() -> bool {
    // SAFETY: a plain system call.
    unsafe { libc::geteuid() == 0 }
}

/// The user this process runs as, for containers when the panel isn't root.
pub fn own_uid() -> u32 {
    // SAFETY: a plain system call.
    unsafe { libc::geteuid() }
}

/// Give a file or folder, and everything in it, to a server's user. Links themselves are given,
/// never what they point at. Only for files the panel itself just made.
#[cfg(test)]
pub fn hand_over(path: &Path, uid: u32) -> std::io::Result<()> {
    if uid == 0 {
        return Ok(());
    }
    for e in walkdir::WalkDir::new(path).follow_links(false) {
        std::os::unix::fs::lchown(e.map_err(std::io::Error::other)?.path(), Some(uid), Some(uid))?;
    }
    Ok(())
}

/// Make a server's folder: its own, and closed to everyone else.
pub fn make_dir(dir: &Path, uid: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    if uid == 0 { Ok(()) } else { std::os::unix::fs::lchown(dir, Some(uid), Some(uid)) }
}

/// The most the panel reads of one file in a server's folder.
const MAX_READ: u64 = 64 * 1024 * 1024;

/// Read a server's file. A pipe or device put there to make the panel wait forever is refused.
pub fn read(path: impl AsRef<Path>) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path)?;
    let md = f.metadata()?;
    if !md.is_file() {
        return Err(std::io::Error::other("that isn't an ordinary file"));
    }
    if md.len() > MAX_READ {
        return Err(std::io::Error::other("that file is too big"));
    }
    let mut out = Vec::with_capacity(md.len() as usize);
    f.by_ref().take(MAX_READ).read_to_end(&mut out)?;
    Ok(out)
}

pub fn read_to_string(path: impl AsRef<Path>) -> std::io::Result<String> {
    String::from_utf8(read(path)?).map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "that file isn't text"))
}

/// Write a server's file, unless a pipe or device is in its place.
pub fn write(path: impl AsRef<Path>, data: impl AsRef<[u8]>) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).custom_flags(libc::O_NONBLOCK).mode(0o644).open(path)?;
    if !f.metadata()?.is_file() {
        return Err(std::io::Error::other("that isn't an ordinary file"));
    }
    f.set_len(0)?;
    f.write_all(data.as_ref())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn a_servers_user_cant_reach_anything_else() {
        if !is_root() {
            eprintln!("not root, nothing to test");
            return;
        }
        let d = tempfile::tempdir().unwrap();
        std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o711)).unwrap();
        std::fs::write(d.path().join("panel.json"), "secret").unwrap();
        std::fs::set_permissions(d.path().join("panel.json"), std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::write(d.path().join("open.txt"), "everyone can read this").unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        make_dir(&a, 1_900_000_001).unwrap();
        make_dir(&b, 1_900_000_002).unwrap();
        std::fs::write(b.join("world.dat"), "x").unwrap();
        hand_over(&b, 1_900_000_002).unwrap();
        std::os::unix::fs::symlink("../panel.json", a.join("link")).unwrap();
        std::os::unix::fs::symlink("../b/world.dat", a.join("other")).unwrap();
        std::os::unix::fs::symlink("../open.txt", a.join("open")).unwrap();
        std::os::unix::fs::symlink("../b", a.join("folder")).unwrap();
        let fifo = std::ffi::CString::new(a.join("fifo").to_str().unwrap()).unwrap();
        unsafe { libc::mkfifo(fifo.as_ptr(), 0o666) };
        hand_over(&a, 1_900_000_001).unwrap();

        let jail = Jail::new(1_900_000_001, a.clone());
        let landlock = sandbox::available();
        jail.run(move |dir| async move {
            write(dir.join("mine.txt"), "hello").unwrap();
            assert_eq!(tokio::fs::read_to_string(dir.join("mine.txt")).await.unwrap(), "hello");
            assert!(read_to_string(dir.join("link")).is_err());
            assert!(read_to_string(dir.join("other")).is_err());
            assert!(tokio::fs::read(dir.join("link")).await.is_err(), "helper threads are locked in too");
            assert!(std::fs::read_dir(dir.join("folder")).is_err());
            assert!(write(dir.join("link"), "x").is_err() && write(dir.join("folder/new"), "x").is_err());
            assert!(std::fs::remove_file(dir.join("../panel.json")).is_err());
            assert!(read(dir.join("fifo")).is_err() && write(dir.join("fifo"), "x").is_err(), "a pipe doesn't hang the panel");
            if landlock {
                assert!(read_to_string(dir.join("open")).is_err());
            } else {
                eprintln!("no Landlock on this computer");
            }
        })
        .await
        .unwrap();
        // The panel itself is still root, and the new file belongs to the server.
        assert!(is_root());
        assert_eq!(std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(a.join("mine.txt")).unwrap()), 1_900_000_001);
        assert_eq!(std::fs::read_to_string(d.path().join("panel.json")).unwrap(), "secret");
        // A server without a user of its own is never handled as root.
        assert!(Jail::new(0, a).sync(|_| ()).await.is_err());
    }
}
