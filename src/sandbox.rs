//! Landlock: a Linux feature that lets a program or thread give up its access to files.
//!
//! The threads that work on a server's files (see jail.rs) can change only that server's folder, and
//! the programs that extensions run in can't reach any file at all.

use std::path::PathBuf;

/// What a thread may touch.
pub struct Access {
    pub write: Vec<PathBuf>,
    pub read: Vec<PathBuf>,
}

#[cfg(target_os = "linux")]
const DEVICES: &[&str] = &["/dev/null", "/dev/random", "/dev/urandom"];

#[cfg(target_os = "linux")]
mod sys {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    const EXECUTE: u64 = 1;
    const WRITE_FILE: u64 = 1 << 1;
    pub const WRITE: u64 = WRITE_FILE;
    const READ_FILE: u64 = 1 << 2;
    const READ_DIR: u64 = 1 << 3;
    /// Everything in Landlock's first version: read, write, run, make and delete.
    const V1: u64 = (1 << 13) - 1;
    const REFER: u64 = 1 << 13;
    const TRUNCATE: u64 = 1 << 14;
    /// Rights that make sense on a single file.
    const ON_FILES: u64 = EXECUTE | WRITE_FILE | READ_FILE | TRUNCATE;
    pub const READ: u64 = EXECUTE | READ_FILE | READ_DIR;

    #[repr(C)]
    struct RulesetAttr {
        fs: u64,
        net: u64,
        scoped: u64,
    }
    #[repr(C, packed)]
    struct PathAttr {
        allowed: u64,
        parent: i32,
    }

    pub fn abi() -> i64 {
        static ABI: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
        // SAFETY: asks the kernel for its Landlock version; passes no memory.
        *ABI.get_or_init(|| unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, std::ptr::null::<u8>(), 0usize, 1u32) as i64 })
    }

    pub fn handled() -> u64 {
        V1 | if abi() >= 2 { REFER } else { 0 } | if abi() >= 3 { TRUNCATE } else { 0 }
    }

    pub fn create() -> std::io::Result<OwnedFd> {
        // Version 6 can also stop signals to the panel itself.
        let attr = RulesetAttr { fs: handled(), net: 0, scoped: if abi() >= 6 { 0b11 } else { 0 } };
        let size = if abi() >= 6 { 24usize } else { 8 };
        // SAFETY: attr lives through the call and size is within it.
        let fd = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, &attr as *const RulesetAttr, size, 0u32) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: a new descriptor that nothing else owns.
        Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
    }

    pub fn allow(ruleset: &OwnedFd, path: &Path, rights: u64) -> std::io::Result<()> {
        let c = CString::new(path.as_os_str().as_bytes())?;
        // SAFETY: c is a valid C string.
        let fd = unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: a new descriptor that nothing else owns.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let mut allowed = rights & handled();
        if !path.is_dir() {
            allowed &= ON_FILES;
        }
        let attr = PathAttr { allowed, parent: fd.as_raw_fd() };
        // SAFETY: attr and both descriptors live through the call. 1 is LANDLOCK_RULE_PATH_BENEATH.
        let r = unsafe { libc::syscall(libc::SYS_landlock_add_rule, ruleset.as_raw_fd(), 1u32, &attr as *const PathAttr, 0u32) };
        if r < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
    }

    /// Runs in the new process, right before the program starts. Only makes system calls.
    pub fn enter(ruleset: &OwnedFd) -> std::io::Result<()> {
        // SAFETY: plain system calls with a valid descriptor.
        unsafe {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::syscall(libc::SYS_landlock_restrict_self, ruleset.as_raw_fd(), 0u32) != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

/// Does this computer have Landlock?
pub fn available() -> bool {
    #[cfg(target_os = "linux")]
    return sys::abi() >= 1;
    #[cfg(not(target_os = "linux"))]
    false
}

/// Shut this process out of every file, for good. Used by the program extensions run in.
/// Does nothing where Landlock isn't available.
#[cfg(target_os = "linux")]
pub fn shut_out() -> std::io::Result<()> {
    if available() { sys::enter(&sys::create()?) } else { Ok(()) }
}

/// Limit this thread, and the threads and programs it starts, to `access`. For good.
/// Does nothing where Landlock isn't available; the server's own Linux user is the limit then.
#[cfg(target_os = "linux")]
pub fn limit_thread(access: &Access) -> std::io::Result<()> {
    if !available() {
        // SAFETY: a plain system call. Programs started from here can't gain rights either.
        return if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) };
    }
    let rules = sys::create()?;
    let devices = DEVICES.iter().map(|p| (PathBuf::from(p), sys::READ | sys::WRITE));
    let read = access.read.iter().map(|p| (p.clone(), sys::READ));
    let write = access.write.iter().map(|p| (p.clone(), u64::MAX));
    for (path, rights) in devices.chain(read).chain(write) {
        if path.exists() {
            sys::allow(&rules, &path, rights)?;
        }
    }
    sys::enter(&rules)
}
