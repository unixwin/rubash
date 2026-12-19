use super::super::external_inner::CpRoot;
use super::options_diag::*;
use super::*;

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

impl CpNode {
    pub(in crate::executor) fn at_root(root: CpRoot) -> CpNode {
        let (rel, display) = match &root {
            CpRoot::Plain(path) => (std::path::PathBuf::new(), path.clone()),
            #[cfg(unix)]
            CpRoot::At { rel, spelling, .. } => (rel.clone(), spelling.clone()),
        };
        CpNode { root, rel, display }
    }

    pub(in crate::executor) fn child(&self, name: &std::ffi::OsStr) -> CpNode {
        CpNode {
            root: self.root.clone(),
            rel: self.rel.join(name),
            display: self.display.join(name),
        }
    }

    pub(in crate::executor) fn display_path(&self) -> &std::path::Path {
        &self.display
    }

    /// The joined path of a Plain node (root path + descent). Only
    /// Plain arms call it; for an At node it returns the diagnostic
    /// spelling, which no caller opens. The root itself returns its
    /// path unjoined — joining an empty descent would append a
    /// trailing slash, which stats a regular file as ENOTDIR.
    pub(super) fn eff_path(&self) -> std::path::PathBuf {
        match &self.root {
            CpRoot::Plain(path) => {
                if self.rel.as_os_str().is_empty() {
                    path.clone()
                } else {
                    path.join(&self.rel)
                }
            }
            #[cfg(unix)]
            CpRoot::At { .. } => self.display.clone(),
        }
    }

    /// The anchor-relative path of an At node; an empty rel names
    /// the anchor directory itself.
    #[cfg(unix)]
    pub(super) fn at_rel(&self) -> std::path::PathBuf {
        if self.rel.as_os_str().is_empty() {
            std::path::PathBuf::from(".")
        } else {
            self.rel.clone()
        }
    }

    pub(super) fn is_plain(&self) -> bool {
        matches!(self.root, CpRoot::Plain(_))
    }

    pub(in crate::executor) fn stat(&self) -> io::Result<CpStat> {
        self.stat_follow(true)
    }

    pub(in crate::executor) fn symlink_stat(&self) -> io::Result<CpStat> {
        self.stat_follow(false)
    }

    pub(super) fn stat_follow(&self, follow: bool) -> io::Result<CpStat> {
        match &self.root {
            CpRoot::Plain(_) => {
                let metadata = if follow {
                    fs::metadata(self.eff_path())?
                } else {
                    fs::symlink_metadata(self.eff_path())?
                };
                Ok(cp_stat_from_metadata(&metadata))
            }
            #[cfg(unix)]
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                let st = cp_fstatat(dir.as_raw_fd(), &self.at_rel(), follow)?;
                Ok(cp_stat_from_libc(&st))
            }
        }
    }

    /// `stat()` with the failure reclassified to the verdict the
    /// path walk actually reached (rubash#3416). A walk dies
    /// ENOTDIR at the first intermediate component that is not a
    /// directory and ENOENT only when every intermediate component
    /// is a directory; the kernel reports that distinction
    /// natively (std carries it as ErrorKind::NotADirectory on
    /// unix), but the Windows face answers ERROR_PATH_NOT_FOUND
    /// for both shapes, and a diagnostic that collapses the raw
    /// error into a hardcoded ENOENT — as external_cp's operand
    /// gates did — prints the wrong class for `file/child`. When
    /// the raw error is a bare NotFound, re-derive the verdict:
    /// walk the node's proper ancestors deepest-first; the first
    /// one that stats as a NON-directory is where the walk died,
    /// while an existing directory ancestor means the missing
    /// component hangs directly under a directory and the raw
    /// NotFound stands.
    pub(in crate::executor) fn stat_classified(&self) -> io::Result<CpStat> {
        match self.stat() {
            Ok(stat) => Ok(stat),
            Err(error) => Err(self.classify_stat_error(error)),
        }
    }

    pub(super) fn classify_stat_error(&self, error: io::Error) -> io::Error {
        if error.kind() != io::ErrorKind::NotFound {
            return error;
        }
        let not_a_directory = || io::Error::new(io::ErrorKind::NotADirectory, "Not a directory");
        match &self.root {
            CpRoot::Plain(_) => {
                let path = self.eff_path();
                for ancestor in path.ancestors().skip(1) {
                    match fs::metadata(ancestor) {
                        Ok(metadata) => {
                            return if metadata.is_dir() {
                                error
                            } else {
                                not_a_directory()
                            };
                        }
                        Err(_) => continue,
                    }
                }
                error
            }
            #[cfg(unix)]
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                // Proper prefixes of the anchor-relative path,
                // deepest first; running out of prefixes means no
                // existing ancestor contradicts the raw verdict
                // (the anchor itself is a directory by
                // construction), so the raw error stands.
                let mut prefix = self.at_rel();
                while prefix.pop() {
                    match cp_fstatat(dir.as_raw_fd(), &prefix, true) {
                        Ok(st) => {
                            #[allow(clippy::useless_conversion)]
                            let is_dir = u32::from(st.st_mode) & u32::from(libc::S_IFMT)
                                == u32::from(libc::S_IFDIR);
                            return if is_dir { error } else { not_a_directory() };
                        }
                        Err(_) => continue,
                    }
                }
                error
            }
        }
    }

    pub(in crate::executor) fn exists(&self) -> bool {
        self.stat().is_ok()
    }

    pub(in crate::executor) fn is_dir(&self) -> bool {
        self.stat().map(|st| st.is_dir).unwrap_or(false)
    }

    pub(in crate::executor) fn file_name(&self) -> Option<std::ffi::OsString> {
        match &self.root {
            CpRoot::Plain(_) => self.eff_path().file_name().map(|name| name.to_os_string()),
            #[cfg(unix)]
            CpRoot::At { .. } => match self.rel.components().next_back() {
                Some(std::path::Component::Normal(name)) => Some(name.to_os_string()),
                _ => None,
            },
        }
    }

    /// The node's directory entries as child nodes, in readdir
    /// order (callers sort, as the pre-face code sorted DirEntry).
    /// Entry-level read errors are skipped — the same disposition
    /// the pre-face filter_map(Result::ok) gave both call sites.
    pub(in crate::executor) fn read_dir_nodes(
        &self,
    ) -> io::Result<Vec<(std::ffi::OsString, CpNode)>> {
        match &self.root {
            CpRoot::Plain(_) => {
                let mut out = Vec::new();
                for entry in fs::read_dir(self.eff_path())? {
                    let Ok(entry) = entry else { continue };
                    let name = entry.file_name();
                    let child = self.child(&name);
                    out.push((name, child));
                }
                Ok(out)
            }
            #[cfg(unix)]
            CpRoot::At { dir, .. } => {
                use std::os::unix::ffi::OsStringExt;
                use std::os::unix::io::{AsRawFd, IntoRawFd};
                let file = cp_openat(
                    dir.as_raw_fd(),
                    &self.at_rel(),
                    libc::O_RDONLY | libc::O_DIRECTORY,
                    0,
                )?;
                let raw = file.into_raw_fd();
                // SAFETY: raw is a freshly opened directory
                // descriptor; fdopendir takes ownership of it, and
                // closedir below releases it (and the descriptor).
                let dirp = unsafe { libc::fdopendir(raw) };
                if dirp.is_null() {
                    unsafe {
                        libc::close(raw);
                    }
                    return Err(io::Error::last_os_error());
                }
                let mut out = Vec::new();
                loop {
                    // SAFETY: dirp is the live stream from the
                    // fdopendir above; each returned dirent is
                    // copied out (its name) before the next call.
                    // A NULL return ends the walk — end of stream or
                    // a read error, which the callers' skip-entry
                    // disposition treats the same (the pre-face
                    // filter_map form could not surface it either).
                    let entry = unsafe { libc::readdir(dirp) };
                    if entry.is_null() {
                        break;
                    }
                    let name_c = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) };
                    let bytes = name_c.to_bytes();
                    if bytes == b"." || bytes == b".." {
                        continue;
                    }
                    let name = std::ffi::OsString::from_vec(bytes.to_vec());
                    let child = self.child(&name);
                    out.push((name, child));
                }
                unsafe {
                    libc::closedir(dirp);
                }
                Ok(out)
            }
        }
    }
    /// Whether this node's root is the anchor-relative form
    /// (rubash#3276: rm's preserve-root guard asks it to choose
    /// between the node verdict and the pre-face string verdict).
    pub(in crate::executor) fn is_at_root(&self) -> bool {
        #[cfg(unix)]
        {
            matches!(self.root, CpRoot::At { .. })
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    /// fs::create_dir's node form (single level — mkdir without
    /// -p; rubash#3276). The At arm is one mkdirat against the
    /// anchor: a create aimed INTO the dead directory fails there
    /// with the kernel's ENOENT, exactly the verdict GNU's forked
    /// mkdir child gets from the inherited inode, while a `..`
    /// escape creates in the real parent.
    pub(in crate::executor) fn create_dir(&self) -> io::Result<()> {
        match &self.root {
            CpRoot::Plain(_) => fs::create_dir(self.eff_path()),
            #[cfg(unix)]
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                let rel = self.at_rel();
                let c_rel =
                    std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(rel.as_os_str()))
                        .map_err(|_| {
                            io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte")
                        })?;
                // SAFETY: see cp_fstatat; mkdirat takes no
                // descriptor. The mode is fs::create_dir's own
                // 0o777 (pre-umask), passed as mode_t exactly as
                // mkdirat declares it (no variadic widening here).
                let rc = unsafe {
                    libc::mkdirat(dir.as_raw_fd(), c_rel.as_ptr(), 0o777 as libc::mode_t)
                };
                if rc != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            }
        }
    }

    /// fs::remove_dir's node form (rmdir / rm -d; rubash#3276):
    /// unlinkat with AT_REMOVEDIR against the anchor.
    pub(in crate::executor) fn remove_dir(&self) -> io::Result<()> {
        match &self.root {
            CpRoot::Plain(_) => fs::remove_dir(self.eff_path()),
            #[cfg(unix)]
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                let rel = self.at_rel();
                let c_rel =
                    std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(rel.as_os_str()))
                        .map_err(|_| {
                            io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte")
                        })?;
                // SAFETY: see cp_fstatat; unlinkat takes no
                // descriptor. AT_REMOVEDIR is rmdir's flag form.
                let rc =
                    unsafe { libc::unlinkat(dir.as_raw_fd(), c_rel.as_ptr(), libc::AT_REMOVEDIR) };
                if rc != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            }
        }
    }

    /// fs::remove_dir_all's node form (rm -r; rubash#3276). The
    /// Plain arm is std's own walk; the At arm restates it on
    /// nodes: a symlink node unlinks itself (never followed), a
    /// directory's children go first, then the directory itself.
    /// Read-side entry failures propagate, as std's do; entry-level
    /// read errors keep read_dir_nodes' skip disposition (the same
    /// one the cp enumeration runs under).
    pub(in crate::executor) fn remove_dir_all(&self) -> io::Result<()> {
        match &self.root {
            CpRoot::Plain(_) => fs::remove_dir_all(self.eff_path()),
            #[cfg(unix)]
            CpRoot::At { .. } => {
                let st = self.symlink_stat()?;
                if st.is_symlink || !st.is_dir {
                    return self.remove_file();
                }
                for (_, child) in self.read_dir_nodes()? {
                    child.remove_dir_all()?;
                }
                self.remove_dir()
            }
        }
    }

    /// stamp_existing_operand's node form (touch; rubash#3276):
    /// existence is classified by the node's own following stat,
    /// then the stamp lands by utimensat — against AT_FDCWD with
    /// the joined path for a Plain node (the pre-face call itself,
    /// via stamp_existing_operand), against the anchor handle for
    /// an At node, so an operand in the dead directory's parent
    /// stamps where GNU's forked touch child stamps it.
    pub(in crate::executor) fn stamp_existing(
        &self,
        atime: Option<SystemTime>,
        mtime: Option<SystemTime>,
        make_times: &dyn Fn() -> std::fs::FileTimes,
    ) -> io::Result<()> {
        match &self.root {
            CpRoot::Plain(_) => stamp_existing_operand(&self.eff_path(), atime, mtime, make_times),
            #[cfg(unix)]
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                #[cfg(unix)]
                let _ = make_times;
                self.stat()?;
                touch_utimensat_at(dir.as_raw_fd(), &self.at_rel(), atime, mtime)
            }
        }
    }

    pub(in crate::executor) fn remove_file(&self) -> io::Result<()> {
        match &self.root {
            CpRoot::Plain(_) => fs::remove_file(self.eff_path()),
            #[cfg(unix)]
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                let rel = self.at_rel();
                let c_rel =
                    std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(rel.as_os_str()))
                        .map_err(|_| {
                            io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte")
                        })?;
                // SAFETY: see cp_fstatat; unlinkat takes no
                // descriptor. Flags 0 = unlink a non-directory.
                let rc = unsafe { libc::unlinkat(dir.as_raw_fd(), c_rel.as_ptr(), 0) };
                if rc != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            }
        }
    }

    #[cfg(unix)]
    pub(in crate::executor) fn open_read(&self) -> io::Result<File> {
        match &self.root {
            CpRoot::Plain(_) => File::open(self.eff_path()),
            #[cfg(unix)]
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                cp_openat(dir.as_raw_fd(), &self.at_rel(), libc::O_RDONLY, 0)
            }
        }
    }

    #[cfg(unix)]
    pub(super) fn open_write(&self) -> io::Result<File> {
        match &self.root {
            CpRoot::Plain(_) => File::options().write(true).open(self.eff_path()),
            #[cfg(unix)]
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                cp_openat(dir.as_raw_fd(), &self.at_rel(), libc::O_WRONLY, 0)
            }
        }
    }

    /// File::create's node form (create-or-truncate, mode 0o666
    /// before the umask).
    pub(in crate::executor) fn create_empty(&self) -> io::Result<File> {
        match &self.root {
            CpRoot::Plain(_) => File::create(self.eff_path()),
            #[cfg(unix)]
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                cp_openat(
                    dir.as_raw_fd(),
                    &self.at_rel(),
                    libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC,
                    0o666,
                )
            }
        }
    }

    /// fs::write's node form.
    pub(in crate::executor) fn write_bytes(&self, bytes: &[u8]) -> io::Result<()> {
        match &self.root {
            CpRoot::Plain(_) => fs::write(self.eff_path(), bytes),
            #[cfg(unix)]
            CpRoot::At { .. } => {
                use std::io::Write;
                let mut file = self.create_empty()?;
                file.write_all(bytes)
            }
        }
    }

    /// The (dirfd, relative path) pair a linkat call spends for
    /// this node: an At node names its anchor; a Plain node names
    /// AT_FDCWD with its joined path — absolute in every session
    /// shape that can reach a mixed pair, where AT_FDCWD ignores
    /// the descriptor and the path rules alone, exactly as
    /// fs::hard_link would resolve it.
    #[cfg(unix)]
    pub(super) fn linkat_pair(&self) -> (std::os::unix::io::RawFd, std::path::PathBuf) {
        use std::os::unix::io::AsRawFd;
        match &self.root {
            CpRoot::At { dir, .. } => (dir.as_raw_fd(), self.at_rel()),
            CpRoot::Plain(_) => (libc::AT_FDCWD, self.eff_path()),
        }
    }

    /// Make `target` a hard link to this node (the --preserve=links
    /// repeat landing). A Plain pair keeps fs::hard_link exactly;
    /// any pair involving an At root goes through linkat.
    pub(in crate::executor) fn hard_link_to(&self, target: &CpNode) -> io::Result<()> {
        if self.is_plain() && target.is_plain() {
            return fs::hard_link(self.eff_path(), target.eff_path());
        }
        self.hard_link_mixed(target)
    }

    #[cfg(unix)]
    pub(super) fn hard_link_mixed(&self, target: &CpNode) -> io::Result<()> {
        let (source_fd, source_rel) = self.linkat_pair();
        let (target_fd, target_rel) = target.linkat_pair();
        let c_source = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(
            source_rel.as_os_str(),
        ))
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte"))?;
        let c_target = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(
            target_rel.as_os_str(),
        ))
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte"))?;
        // SAFETY: both fds are open directory handles or AT_FDCWD
        // (see linkat_pair); linkat takes no ownership.
        let rc = unsafe {
            libc::linkat(
                source_fd,
                c_source.as_ptr(),
                target_fd,
                c_target.as_ptr(),
                0,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    #[cfg(not(unix))]
    pub(super) fn hard_link_mixed(&self, _target: &CpNode) -> io::Result<()> {
        unreachable!("an At root exists only on unix")
    }

    /// Copy this node's bytes onto `target`, fs::copy's contract:
    /// create-or-truncate with the source's permission bits, then
    /// leave the destination carrying those bits. A Plain pair
    /// keeps fs::copy itself; any pair involving an At root streams
    /// through the two handles.
    pub(in crate::executor) fn copy_bytes_to(&self, target: &CpNode) -> io::Result<()> {
        if self.is_plain() && target.is_plain() {
            return fs::copy(self.eff_path(), target.eff_path()).map(|_| ());
        }
        self.copy_bytes_mixed(target)
    }

    #[cfg(unix)]
    pub(super) fn copy_bytes_mixed(&self, target: &CpNode) -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let mut source = self.open_read()?;
        let source_mode = self.stat().map(|st| st.mode).unwrap_or(0o666);
        let mut created = target.create_with_mode(source_mode & 0o7777)?;
        io::copy(&mut source, &mut created)?;
        let _ = created.set_permissions(fs::Permissions::from_mode(source_mode & 0o7777));
        Ok(())
    }

    #[cfg(not(unix))]
    pub(super) fn copy_bytes_mixed(&self, _target: &CpNode) -> io::Result<()> {
        unreachable!("an At root exists only on unix")
    }

    /// Create-or-truncate for copy_bytes_mixed: std::fs::OpenOptions
    /// with the mode for a Plain node, openat for an At node.
    #[cfg(unix)]
    pub(super) fn create_with_mode(&self, mode: u32) -> io::Result<File> {
        match &self.root {
            CpRoot::Plain(_) => {
                use std::os::unix::fs::OpenOptionsExt;
                fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .mode(mode)
                    .open(self.eff_path())
            }
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                cp_openat(
                    dir.as_raw_fd(),
                    &self.at_rel(),
                    libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC,
                    mode,
                )
            }
        }
    }

    /// Follow this node one symlink hop, cp_copy_tree's canonicalize
    /// step restated on nodes: a Plain node names the canonical
    /// path; an At node reads the link text at the anchor and
    /// re-roots — an absolute text names a fresh Plain root (the
    /// kernel restarts its walk at /), a relative text resolves
    /// against the link's own directory under the same anchor, with
    /// the kernel performing the walk (the text is NOT normalized
    /// here; `..` inside it is the kernel's business, from the
    /// anchor inode). The depth cap in cp_copy_tree bounds chains
    /// and cycles exactly as the canonicalize recursion's did.
    pub(in crate::executor) fn resolve_link(&self) -> io::Result<CpNode> {
        match &self.root {
            CpRoot::Plain(_) => Ok(CpNode::at_root(CpRoot::Plain(fs::canonicalize(
                self.eff_path(),
            )?))),
            #[cfg(unix)]
            CpRoot::At { dir, .. } => {
                use std::os::unix::ffi::OsStringExt;
                use std::os::unix::io::AsRawFd;
                let rel = self.at_rel();
                let c_rel =
                    std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(rel.as_os_str()))
                        .map_err(|_| {
                            io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte")
                        })?;
                let mut buf = vec![0u8; 4096];
                let text = loop {
                    // SAFETY: dir is the anchor handle (see
                    // cp_fstatat); readlinkat writes at most buf.len()
                    // bytes and takes no descriptor.
                    let n = unsafe {
                        libc::readlinkat(
                            dir.as_raw_fd(),
                            c_rel.as_ptr(),
                            buf.as_mut_ptr() as *mut libc::c_char,
                            buf.len(),
                        )
                    };
                    if n < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    if (n as usize) < buf.len() || buf.len() >= 65536 {
                        buf.truncate(n as usize);
                        break std::ffi::OsString::from_vec(buf);
                    }
                    buf.resize(buf.len() * 2, 0);
                };
                let text = std::path::PathBuf::from(text);
                if text.is_absolute() {
                    return Ok(CpNode::at_root(CpRoot::Plain(text)));
                }
                let mut node = self.clone();
                let parent = self
                    .rel
                    .parent()
                    .map(|parent| parent.to_path_buf())
                    .unwrap_or_default();
                node.rel = parent.join(&text);
                Ok(node)
            }
        }
    }

    /// The (dev, inode) identity --preserve=links keys on: the
    /// pre-face cp_inode_key for a Plain node; the fstatat pair for
    /// an At node.
    pub(in crate::executor) fn inode_key(&self) -> Option<(u64, u64)> {
        match &self.root {
            CpRoot::Plain(_) => cp_inode_key(&self.eff_path()),
            #[cfg(unix)]
            CpRoot::At { .. } => self.stat().ok().map(|st| (st.dev, st.ino)),
        }
    }

    /// cp_apply_preserved's timestamp half through handles (the
    /// pre-face form tries a write handle, then a read one — a
    /// directory target only ever takes the second).
    #[cfg(unix)]
    pub(in crate::executor) fn set_file_times(
        &self,
        accessed: SystemTime,
        modified: SystemTime,
    ) -> io::Result<()> {
        let times = std::fs::FileTimes::new()
            .set_accessed(accessed)
            .set_modified(modified);
        if let Ok(file) = self.open_write() {
            if file.set_times(times).is_ok() {
                return Ok(());
            }
        }
        let file = self.open_read()?;
        file.set_times(times)
    }

    /// The mode half for a node whose peer is not Plain: fchmodat
    /// for an At node, std::fs::set_permissions for a Plain node in
    /// a mixed pair.
    #[cfg(unix)]
    pub(in crate::executor) fn set_mode_bits(&self, mode: u32) {
        match &self.root {
            CpRoot::Plain(_) => {
                use std::os::unix::fs::PermissionsExt;
                let _ =
                    fs::set_permissions(self.eff_path(), fs::Permissions::from_mode(mode & 0o7777));
            }
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                let rel = self.at_rel();
                if let Ok(c_rel) =
                    std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(rel.as_os_str()))
                {
                    // SAFETY: see cp_fstatat; fchmodat takes no
                    // descriptor. Flags 0 follows links, as chmod
                    // does.
                    unsafe {
                        libc::fchmodat(
                            dir.as_raw_fd(),
                            c_rel.as_ptr(),
                            (mode & 0o7777) as libc::mode_t,
                            0,
                        );
                    }
                }
            }
        }
    }

    /// rubash#3448: the fallible twin of `set_mode_bits` — chmod's
    /// apply arm needs the failure, not a swallowed one. Under a
    /// dead cwd the node's stat succeeds through the anchor while
    /// the joined string path dies ENOENT at the dead component,
    /// so the apply must go through the node (fchmodat for an At
    /// node, std::fs::set_permissions for a Plain node) and the
    /// caller renders the raw errno — the fts verdict GNU reports
    /// (coreutils 9.4 src/chmod.c:231).
    #[cfg(unix)]
    pub(in crate::executor) fn set_mode_bits_checked(&self, mode: u32) -> io::Result<()> {
        match &self.root {
            CpRoot::Plain(_) => {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(self.eff_path(), fs::Permissions::from_mode(mode & 0o7777))
            }
            CpRoot::At { dir, .. } => {
                use std::os::unix::io::AsRawFd;
                let rel = self.at_rel();
                let c_rel =
                    std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(rel.as_os_str()))
                        .map_err(|_| {
                            io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte")
                        })?;
                // SAFETY: see cp_fstatat; fchmodat takes no
                // descriptor. Flags 0 follows links, as chmod
                // does.
                let rc = unsafe {
                    libc::fchmodat(
                        dir.as_raw_fd(),
                        c_rel.as_ptr(),
                        (mode & 0o7777) as libc::mode_t,
                        0,
                    )
                };
                if rc != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            }
        }
    }
}

/// The Err a cp_copy_* site returns once its diagnostic is already
/// written to the command's stderr buffer: callers only test is_err
/// (the tree walk continues with the remaining siblings, GNU copy.c
/// copy_dir's `ok &=` shape), so the payload is never rendered
/// (rubash#3635).
pub(super) fn cp_diagnosed() -> io::Error {
    io::Error::other("cp: failure already diagnosed")
}

/// Copy one non-directory node, honoring --preserve=links: a source
/// inode already copied in this invocation links the new destination to
/// the first copy instead of duplicating the bytes (the two
/// destinations then share an inode, mode and times included —
/// exactly GNU's result). Failures are diagnosed at the node itself,
/// GNU copy.c copy_internal style, so a tree walk can continue with
/// the siblings (rubash#3635).
pub(super) fn cp_copy_file(
    source: &CpNode,
    target: &CpNode,
    preserve: CpPreserve,
    link_map: &mut CpLinkMap,
    stderr: &mut Vec<u8>,
) -> io::Result<()> {
    // copy.c copy_internal's overwrite gate: a non-directory source
    // never lands on an existing directory. The destination is
    // lstat'd — a symlink (even to a directory) is not S_ISDIR there,
    // so it falls through to the create, whose open then fails
    // against the linked directory.
    if target
        .symlink_stat()
        .map(|stat| stat.is_dir)
        .unwrap_or(false)
    {
        let _ = writeln!(
            stderr,
            "cp: cannot overwrite directory '{}' with non-directory",
            target.display_path().display()
        );
        return Err(cp_diagnosed());
    }
    if preserve.links {
        if let Some(key) = source.inode_key() {
            if let Some(first) = link_map.get(&key) {
                return first.hard_link_to(target).map_err(|error| {
                    // copy.c create_hard_link: dst named first, then
                    // the source it links to.
                    let _ = writeln!(
                        stderr,
                        "cp: cannot create hard link '{}' to '{}': {}",
                        target.display_path().display(),
                        source.display_path().display(),
                        crate::posix_errors::message(&error)
                    );
                    cp_diagnosed()
                });
            }
            let copied = source.copy_bytes_to(target).map_err(|error| {
                let _ = writeln!(
                    stderr,
                    "cp: cannot create regular file '{}': {}",
                    target.display_path().display(),
                    crate::posix_errors::message(&error)
                );
                cp_diagnosed()
            });
            if copied.is_ok() {
                link_map.insert(key, target.clone());
            }
            return copied;
        }
    }
    source.copy_bytes_to(target).map_err(|error| {
        let _ = writeln!(
            stderr,
            "cp: cannot create regular file '{}': {}",
            target.display_path().display(),
            crate::posix_errors::message(&error)
        );
        cp_diagnosed()
    })
}

/// cp -r: directories are created and walked in sorted entry order so the
/// result is deterministic. Symlinks are followed, which is cp's default
/// (without -d); the depth cap turns a link cycle into an error instead of
/// a stack overflow.
///
/// Diagnostics are emitted at the failing node, GNU copy.c
/// copy_internal style — `cannot create regular file` /
/// `cannot create directory` naming THAT node — and a failed child
/// does not stop its siblings, copy_dir's `ok &=` loop shape
/// (rubash#3635). Every Err returned here has already been written
/// to `stderr`; callers test is_err only.
pub(super) fn cp_copy_tree(
    source: &CpNode,
    target: &CpNode,
    depth: usize,
    preserve: CpPreserve,
    link_map: &mut CpLinkMap,
    stderr: &mut Vec<u8>,
) -> io::Result<()> {
    if depth > 40 {
        let _ = writeln!(
            stderr,
            "cp: cannot stat '{}': Too many levels of symbolic links",
            source.display_path().display()
        );
        return Err(cp_diagnosed());
    }
    let metadata = match source.symlink_stat() {
        Ok(metadata) => metadata,
        Err(error) => {
            let _ = writeln!(
                stderr,
                "cp: cannot stat '{}': {}",
                source.display_path().display(),
                crate::posix_errors::message(&error)
            );
            return Err(cp_diagnosed());
        }
    };
    if metadata.is_symlink {
        return match source.resolve_link() {
            Ok(resolved) => cp_copy_tree(&resolved, target, depth + 1, preserve, link_map, stderr),
            Err(error) => {
                let _ = writeln!(
                    stderr,
                    "cp: cannot stat '{}': {}",
                    source.display_path().display(),
                    crate::posix_errors::message(&error)
                );
                Err(cp_diagnosed())
            }
        };
    }
    if metadata.is_dir {
        // copy.c copy_internal's overwrite gate, lstat'd like dst_sb:
        // a directory source never lands on an existing
        // non-directory — a symlink counts as non-directory even
        // when it resolves to one.
        match target.symlink_stat() {
            Ok(stat) if !stat.is_dir => {
                let _ = writeln!(
                    stderr,
                    "cp: cannot overwrite non-directory '{}' with directory '{}'",
                    target.display_path().display(),
                    source.display_path().display()
                );
                return Err(cp_diagnosed());
            }
            // An existing directory takes the contents — the
            // `new_dst || !S_ISDIR(dst)` gate skips the mkdir.
            Ok(_) => {}
            Err(_) => {
                // mkdirat is single-level (copy.c): a missing
                // intermediate component is ENOENT, not a silent
                // create_dir_all.
                if let Err(error) = target.create_dir() {
                    let _ = writeln!(
                        stderr,
                        "cp: cannot create directory '{}': {}",
                        target.display_path().display(),
                        crate::posix_errors::message(&error)
                    );
                    return Err(cp_diagnosed());
                }
            }
        }
        let mut entries = match source.read_dir_nodes() {
            Ok(entries) => entries,
            Err(error) => {
                // copy_dir's savedir failure is `cannot access`.
                let _ = writeln!(
                    stderr,
                    "cp: cannot access '{}': {}",
                    source.display_path().display(),
                    crate::posix_errors::message(&error)
                );
                return Err(cp_diagnosed());
            }
        };
        entries.sort_by_key(|(name, _)| name.clone());
        let mut ok = true;
        for (name, child) in entries {
            if cp_copy_tree(
                &child,
                &target.child(&name),
                depth + 1,
                preserve,
                link_map,
                stderr,
            )
            .is_err()
            {
                ok = false;
            }
        }
        // GNU sets a copied directory's preserved attributes only after
        // its contents land, so child writes cannot clobber them.
        if preserve.mode || preserve.times {
            cp_apply_preserved(source, target, preserve.mode, preserve.times);
        }
        cp_apply_preserved_attributes(source, target, preserve);
        return if ok { Ok(()) } else { Err(cp_diagnosed()) };
    }
    cp_copy_file(source, target, preserve, link_map, stderr)?;
    if preserve.mode || preserve.times {
        cp_apply_preserved(source, target, preserve.mode, preserve.times);
    }
    cp_apply_preserved_attributes(source, target, preserve);
    Ok(())
}

/// One `--preserve`/`--no-preserve` attribute list (coreutils cp.c:
/// the bare --preserve means the default list
/// mode,ownership,timestamps; `all` names every attribute). Each
/// element resolves through argmatch — an element naming no
/// attribute, or an ambiguous prefix (the empty element above all),
/// is an error the caller reports with the measured diagnostic
/// (rubash#1941); nothing is silently dropped. Elements are NOT
/// trimmed (GNU's argmatch sees the space: `--preserve='mode,
/// timestamps'` fails on ' timestamps').
pub(super) fn cp_apply_preserve_list(
    list: Option<&str>,
    preserve: &mut CpPreserve,
    value: bool,
) -> Result<(), CpBadAttribute> {
    let Some(list) = list else {
        preserve.mode = value;
        preserve.times = value;
        return Ok(());
    };
    for attr in list.split(',') {
        match argmatch(attr, CP_PRESERVE_VALUES) {
            ArgMatch::Matched(name, _) => match name {
                "mode" => preserve.mode = value,
                "timestamps" => preserve.times = value,
                "links" => preserve.links = value,
                "context" => preserve.context = value,
                "xattr" => preserve.xattr = value,
                // Ownership parses; an unprivileged GNU cp cannot
                // honor it either and skips it silently.
                "ownership" => {}
                "all" => preserve.set_all(value),
                _ => unreachable!("argmatch only returns table names"),
            },
            ArgMatch::Invalid => {
                return Err(CpBadAttribute {
                    text: attr.to_string(),
                    ambiguous: false,
                });
            }
            ArgMatch::Ambiguous => {
                return Err(CpBadAttribute {
                    text: attr.to_string(),
                    ambiguous: true,
                });
            }
        }
    }
    Ok(())
}

/// The xattr/context half of --preserve (rubash#1941): on unix the
/// attributes copy through the platform xattr store; Windows has no
/// xattr namespace and no SELinux context, so the flags are accepted
/// no-ops there (there is no GNU cp for Windows to diverge from).
pub(super) fn cp_apply_preserved_attributes(
    source: &CpNode,
    target: &CpNode,
    preserve: CpPreserve,
) {
    #[cfg(unix)]
    {
        if source.is_plain() && target.is_plain() {
            if preserve.xattr {
                cp_copy_xattrs(&source.eff_path(), &target.eff_path(), false);
            }
            if preserve.context {
                cp_copy_xattrs(&source.eff_path(), &target.eff_path(), true);
            }
        } else {
            if preserve.xattr {
                cp_copy_xattrs_nodes(source, target, false);
            }
            if preserve.context {
                cp_copy_xattrs_nodes(source, target, true);
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (source, target, preserve);
    }
}

/// The fd forms of the xattr shims below, for a node pair involving
/// an At root (there is no path to name). macOS takes the extra
/// position/options arguments here too.
#[cfg(all(unix, target_os = "macos"))]
pub(super) unsafe fn xattr_list_fd(fd: libc::c_int, buf: *mut libc::c_char, size: usize) -> isize {
    unsafe { libc::flistxattr(fd, buf, size, 0) }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(super) unsafe fn xattr_list_fd(fd: libc::c_int, buf: *mut libc::c_char, size: usize) -> isize {
    unsafe { libc::flistxattr(fd, buf, size) }
}

#[cfg(all(unix, target_os = "macos"))]
pub(super) unsafe fn xattr_get_fd(
    fd: libc::c_int,
    name: *const libc::c_char,
    value: *mut libc::c_void,
    size: usize,
) -> isize {
    unsafe { libc::fgetxattr(fd, name, value, size, 0, 0) }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(super) unsafe fn xattr_get_fd(
    fd: libc::c_int,
    name: *const libc::c_char,
    value: *mut libc::c_void,
    size: usize,
) -> isize {
    unsafe { libc::fgetxattr(fd, name, value, size) }
}

#[cfg(all(unix, target_os = "macos"))]
pub(super) unsafe fn xattr_set_fd(
    fd: libc::c_int,
    name: *const libc::c_char,
    value: *const libc::c_void,
    size: usize,
) -> libc::c_int {
    unsafe { libc::fsetxattr(fd, name, value, size, 0, 0) }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(super) unsafe fn xattr_set_fd(
    fd: libc::c_int,
    name: *const libc::c_char,
    value: *const libc::c_void,
    size: usize,
) -> libc::c_int {
    unsafe { libc::fsetxattr(fd, name, value, size, 0) }
}

/// cp_copy_xattrs through the two nodes' handles — the same
/// best-effort walk, for a pair involving an At root.
#[cfg(unix)]
pub(super) fn cp_copy_xattrs_nodes(source: &CpNode, target: &CpNode, context_only: bool) {
    use std::os::unix::io::AsRawFd;
    let Ok(source_file) = source.open_read() else {
        return;
    };
    let Ok(target_file) = target.open_read() else {
        return;
    };
    let source_fd = source_file.as_raw_fd();
    let target_fd = target_file.as_raw_fd();
    let size = unsafe { xattr_list_fd(source_fd, std::ptr::null_mut(), 0) };
    if size <= 0 {
        return;
    }
    let mut names = vec![0u8; size as usize];
    let size = unsafe {
        xattr_list_fd(
            source_fd,
            names.as_mut_ptr() as *mut libc::c_char,
            names.len(),
        )
    };
    if size <= 0 {
        return;
    }
    names.truncate(size as usize);
    for name in names.split(|byte| *byte == 0) {
        if name.is_empty() || (context_only && name != b"security.selinux") {
            continue;
        }
        let Ok(name_c) = std::ffi::CString::new(name) else {
            continue;
        };
        let value_size =
            unsafe { xattr_get_fd(source_fd, name_c.as_ptr(), std::ptr::null_mut(), 0) };
        if value_size < 0 {
            continue;
        }
        let mut value = vec![0u8; value_size as usize];
        let got = unsafe {
            xattr_get_fd(
                source_fd,
                name_c.as_ptr(),
                value.as_mut_ptr() as *mut libc::c_void,
                value.len(),
            )
        };
        if got < 0 {
            continue;
        }
        value.truncate(got as usize);
        unsafe {
            xattr_set_fd(
                target_fd,
                name_c.as_ptr(),
                value.as_ptr() as *const libc::c_void,
                value.len(),
            );
        }
    }
}

/// The xattr syscalls take extra position/options arguments on
/// macOS; these shims fold them to zero so the copy walk below is
/// shared across unix flavors.
#[cfg(all(unix, target_os = "macos"))]
pub(super) unsafe fn xattr_list(
    path: *const libc::c_char,
    buf: *mut libc::c_char,
    size: usize,
) -> isize {
    unsafe { libc::listxattr(path, buf, size, 0) }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(super) unsafe fn xattr_list(
    path: *const libc::c_char,
    buf: *mut libc::c_char,
    size: usize,
) -> isize {
    unsafe { libc::listxattr(path, buf, size) }
}

#[cfg(all(unix, target_os = "macos"))]
pub(super) unsafe fn xattr_get(
    path: *const libc::c_char,
    name: *const libc::c_char,
    value: *mut libc::c_void,
    size: usize,
) -> isize {
    unsafe { libc::getxattr(path, name, value, size, 0, 0) }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(super) unsafe fn xattr_get(
    path: *const libc::c_char,
    name: *const libc::c_char,
    value: *mut libc::c_void,
    size: usize,
) -> isize {
    unsafe { libc::getxattr(path, name, value, size) }
}

#[cfg(all(unix, target_os = "macos"))]
pub(super) unsafe fn xattr_set(
    path: *const libc::c_char,
    name: *const libc::c_char,
    value: *const libc::c_void,
    size: usize,
) -> libc::c_int {
    unsafe { libc::setxattr(path, name, value, size, 0, 0) }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(super) unsafe fn xattr_set(
    path: *const libc::c_char,
    name: *const libc::c_char,
    value: *const libc::c_void,
    size: usize,
) -> libc::c_int {
    unsafe { libc::setxattr(path, name, value, size, 0) }
}

/// Best-effort xattr copy (the same stance cp_apply_preserved takes
/// for mode/times: preservation failures do not fail the copy). With
/// CONTEXT_ONLY, only the SELinux context attribute moves — that is
/// what --preserve=context amounts to (lgetfilecon/lsetfilecon);
/// otherwise every listed attribute moves, security.selinux
/// included, as gnulib's xattr_copy does.
#[cfg(unix)]
pub(super) fn cp_copy_xattrs(
    source: &std::path::Path,
    target: &std::path::Path,
    context_only: bool,
) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let Ok(source_c) = CString::new(source.as_os_str().as_bytes()) else {
        return;
    };
    let Ok(target_c) = CString::new(target.as_os_str().as_bytes()) else {
        return;
    };
    let size = unsafe { xattr_list(source_c.as_ptr(), std::ptr::null_mut(), 0) };
    if size <= 0 {
        return;
    }
    let mut names = vec![0u8; size as usize];
    let size = unsafe {
        xattr_list(
            source_c.as_ptr(),
            names.as_mut_ptr() as *mut libc::c_char,
            names.len(),
        )
    };
    if size <= 0 {
        return;
    }
    names.truncate(size as usize);
    for name in names.split(|byte| *byte == 0) {
        if name.is_empty() || (context_only && name != b"security.selinux") {
            continue;
        }
        let Ok(name_c) = CString::new(name) else {
            continue;
        };
        let value_size =
            unsafe { xattr_get(source_c.as_ptr(), name_c.as_ptr(), std::ptr::null_mut(), 0) };
        if value_size < 0 {
            continue;
        }
        let mut value = vec![0u8; value_size as usize];
        let got = unsafe {
            xattr_get(
                source_c.as_ptr(),
                name_c.as_ptr(),
                value.as_mut_ptr() as *mut libc::c_void,
                value.len(),
            )
        };
        if got < 0 {
            continue;
        }
        value.truncate(got as usize);
        unsafe {
            xattr_set(
                target_c.as_ptr(),
                name_c.as_ptr(),
                value.as_ptr() as *const libc::c_void,
                value.len(),
            );
        }
    }
}

/// niubash#533: stamp a copy destination with the source's attributes
/// for `cp -p`/`-a`/`--preserve`. Times go on before the mode so a
/// restrictive preserved mode cannot block the timestamp write on
/// handle-based platforms; failures are ignored — preservation is
/// best-effort exactly where GNU's is (unprivileged ownership).
pub(super) fn cp_apply_preserved(source: &CpNode, target: &CpNode, mode: bool, times: bool) {
    if source.is_plain() && target.is_plain() {
        cp_apply_preserved_paths(&source.eff_path(), &target.eff_path(), mode, times);
        // load-bearing on unix: the cfg(unix) metadata block below must
        // not also run for plain copies (clippy sees a needless tail
        // return on windows-only builds).
        #[allow(clippy::needless_return)]
        return;
    }
    #[cfg(unix)]
    {
        let Ok(st) = source.stat() else {
            return;
        };
        if times {
            let _ = target.set_file_times(st.accessed, st.modified);
        }
        if mode {
            target.set_mode_bits(st.mode);
        }
    }
}

pub(super) fn cp_apply_preserved_paths(
    source: &std::path::Path,
    target: &std::path::Path,
    mode: bool,
    times: bool,
) {
    let Ok(meta) = fs::metadata(source) else {
        return;
    };
    if times {
        let file_times = std::fs::FileTimes::new()
            .set_accessed(meta.accessed().unwrap_or(SystemTime::UNIX_EPOCH))
            .set_modified(meta.modified().unwrap_or(SystemTime::UNIX_EPOCH));
        // SetFileTime needs a write-attributes handle on Windows while
        // futimens accepts a read-only one on Unix; try both shapes.
        let stamped = File::options()
            .write(true)
            .open(target)
            .and_then(|file| file.set_times(file_times))
            .is_ok()
            || File::open(target)
                .and_then(|file| file.set_times(file_times))
                .is_ok();
        let _ = stamped;
    }
    if mode {
        let _ = fs::set_permissions(target, meta.permissions());
    }
}
