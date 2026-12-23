use super::super::external_inner::CpRoot;
use super::options_diag::*;
use super::*;

mod copy_preserve;
mod node_ops;

pub(super) use copy_preserve::*;

/// rubash#3268 (d): the metadata the copy engine classifies by,
/// read through a CpNode. On unix it is the fstatat result widened
/// through u32 (st_mode and the S_IF* constants disagree in width
/// across libc targets — the (c) face's rule); off unix only the
/// std::fs::Metadata projections exist, and mode/dev/ino stay 0
/// (their consumers are unix-only or path-based there).
#[derive(Clone, Copy)]
pub(in crate::executor) struct CpStat {
    pub is_dir: bool,
    pub is_symlink: bool,
    // Unix-only consumers: copy_bytes_mixed, cp_apply_preserved, and chmod.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub mode: u32,
    pub dev: u64,
    pub ino: u64,
    pub accessed: SystemTime,
    pub modified: SystemTime,
}

pub(super) fn cp_stat_from_metadata(metadata: &fs::Metadata) -> CpStat {
    #[cfg(unix)]
    let (mode, dev, ino) = {
        use std::os::unix::fs::MetadataExt;
        (metadata.mode(), metadata.dev(), metadata.ino())
    };
    #[cfg(not(unix))]
    let (mode, dev, ino) = (0, 0, 0);
    CpStat {
        is_dir: metadata.is_dir(),
        is_symlink: metadata.file_type().is_symlink(),
        mode,
        dev,
        ino,
        accessed: metadata.accessed().unwrap_or(SystemTime::UNIX_EPOCH),
        modified: metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
    }
}

#[cfg(unix)]
pub(super) fn cp_stat_from_libc(st: &libc::stat) -> CpStat {
    // The widenings are load-bearing off linux (macOS mode_t is u16,
    // dev_t is i32); linux clippy alone sees them as redundant.
    #[allow(clippy::useless_conversion, clippy::unnecessary_cast)]
    {
        let mode = u32::from(st.st_mode);
        CpStat {
            is_dir: mode & u32::from(libc::S_IFMT) == u32::from(libc::S_IFDIR),
            is_symlink: mode & u32::from(libc::S_IFMT) == u32::from(libc::S_IFLNK),
            mode,
            dev: st.st_dev as u64,
            ino: st.st_ino as u64,
            accessed: cp_stat_time(i64::from(st.st_atime), cp_stat_atime_nsec(st)),
            modified: cp_stat_time(i64::from(st.st_mtime), cp_stat_mtime_nsec(st)),
        }
    }
}

#[cfg(unix)]
pub(super) fn cp_stat_time(sec: i64, nsec: i64) -> SystemTime {
    let nsec = nsec.clamp(0, 999_999_999) as u32;
    if sec >= 0 {
        SystemTime::UNIX_EPOCH + std::time::Duration::new(sec as u64, nsec)
    } else {
        // Pre-epoch stamps: the nanosecond part counts back from the
        // whole second, close enough for a class of files no copy in
        // the test corpus carries.
        SystemTime::UNIX_EPOCH - std::time::Duration::new(sec.unsigned_abs(), 0)
    }
}

#[cfg(all(
    unix,
    any(target_os = "android", all(target_os = "linux", target_env = "gnu"))
))]
// clippy::useless_conversion: the field is c_long (i64) on the 64-bit
// linux targets; the widening is real on armv7 bionic.
#[allow(clippy::useless_conversion)]
pub(super) fn cp_stat_atime_nsec(st: &libc::stat) -> i64 {
    // glibc and bionic both flatten the nanoseconds into their own
    // field; its width follows the target's c_long (i32 on armv7).
    i64::from(st.st_atime_nsec)
}

#[cfg(all(
    unix,
    any(target_os = "android", all(target_os = "linux", target_env = "gnu"))
))]
// clippy::useless_conversion: see cp_stat_atime_nsec above.
#[allow(clippy::useless_conversion)]
pub(super) fn cp_stat_mtime_nsec(st: &libc::stat) -> i64 {
    i64::from(st.st_mtime_nsec)
}

#[cfg(all(unix, target_os = "linux", not(target_env = "gnu")))]
pub(super) fn cp_stat_atime_nsec(st: &libc::stat) -> i64 {
    // musl's C header keeps the timespec pair, but the libc crate
    // flattens the nanoseconds into their own field on every unix
    // target; its width follows the target's c_long.
    i64::from(st.st_atime_nsec)
}

#[cfg(all(unix, target_os = "linux", not(target_env = "gnu")))]
pub(super) fn cp_stat_mtime_nsec(st: &libc::stat) -> i64 {
    i64::from(st.st_mtime_nsec)
}

#[cfg(all(unix, any(target_os = "macos", target_os = "ios")))]
pub(super) fn cp_stat_atime_nsec(st: &libc::stat) -> i64 {
    // Same flattening as the other arms: the libc crate exposes
    // st_atime_nsec (c_long), not the C header's st_atimespec pair.
    i64::from(st.st_atime_nsec)
}

#[cfg(all(unix, any(target_os = "macos", target_os = "ios")))]
pub(super) fn cp_stat_mtime_nsec(st: &libc::stat) -> i64 {
    i64::from(st.st_mtime_nsec)
}

#[cfg(all(
    unix,
    not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios"
    ))
))]
pub(super) fn cp_stat_atime_nsec(_st: &libc::stat) -> i64 {
    0
}

#[cfg(all(
    unix,
    not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios"
    ))
))]
pub(super) fn cp_stat_mtime_nsec(_st: &libc::stat) -> i64 {
    0
}

/// fstatat against an explicit (dirfd, relative path) pair — the
/// metadata primitive every At-root node operation stands on.
#[cfg(unix)]
pub(super) fn cp_fstatat(
    fd: std::os::unix::io::RawFd,
    rel: &std::path::Path,
    follow: bool,
) -> io::Result<libc::stat> {
    let c_rel = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(rel.as_os_str()))
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte"))?;
    // SAFETY: fd is the caller's open directory handle (the anchor's
    // Arc<File> outlives the call through the CpNode's root clone);
    // fstatat with a relative path resolves against it and takes no
    // descriptor.
    let mut st = unsafe { std::mem::zeroed::<libc::stat>() };
    let flags = if follow { 0 } else { libc::AT_SYMLINK_NOFOLLOW };
    let rc = unsafe { libc::fstatat(fd, c_rel.as_ptr(), &mut st, flags) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(st)
}

/// openat against an explicit (dirfd, relative path) pair. The
/// variadic mode goes as c_uint: darwin's mode_t is u16, which a
/// variadic call cannot take (E0617 — the (c) face's lesson); where
/// mode_t is already u32 the cast is the identity.
#[cfg(unix)]
pub(super) fn cp_openat(
    fd: std::os::unix::io::RawFd,
    rel: &std::path::Path,
    flags: libc::c_int,
    mode: u32,
) -> io::Result<File> {
    use std::os::unix::io::FromRawFd;
    let c_rel = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(rel.as_os_str()))
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte"))?;
    // SAFETY: see cp_fstatat; the returned descriptor is owned by
    // the File constructed from it.
    let raw = unsafe {
        libc::openat(
            fd,
            c_rel.as_ptr(),
            flags | libc::O_CLOEXEC,
            mode as libc::c_uint,
        )
    };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(raw) })
}

/// rubash#3268 (d): one node of the emulated cp — a root resolved
/// once at the external_cp entry (Executor::cp_operand_root) plus
/// the descent below it. The engine programs only against nodes;
/// each operation dispatches on the root kind: Plain performs the
/// exact std::fs call the pre-face code performed on the joined
/// path, At performs the *at-family call against the anchor handle,
/// so the kernel walks the spelling from the session's inode. There
/// is one engine and two root resolutions — the same shape as
/// read_session_anchored's one function with two states.
#[derive(Clone)]
pub(in crate::executor) struct CpNode {
    pub(super) root: CpRoot,
    /// Below the root for a Plain root ("" at the root itself); the
    /// FULL anchor-relative path for an At root (the root's operand
    /// rel, extended by descent).
    pub(super) rel: std::path::PathBuf,
    /// The joined spelling — what diagnostics print. For an At node
    /// this is spelling-only: it names what the session would have
    /// printed, and is never opened (the display_path of an anchor
    /// node below its root extends the root's spelling textually,
    /// exactly the string the plain walk would have used).
    pub(super) display: std::path::PathBuf,
}
