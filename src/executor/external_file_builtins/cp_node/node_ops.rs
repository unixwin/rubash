use super::*;

mod io_and_meta;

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
    pub(in super::super) fn eff_path(&self) -> std::path::PathBuf {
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
    pub(in super::super) fn at_rel(&self) -> std::path::PathBuf {
        if self.rel.as_os_str().is_empty() {
            std::path::PathBuf::from(".")
        } else {
            self.rel.clone()
        }
    }

    pub(in super::super) fn is_plain(&self) -> bool {
        matches!(self.root, CpRoot::Plain(_))
    }

    pub(in crate::executor) fn stat(&self) -> io::Result<CpStat> {
        self.stat_follow(true)
    }

    pub(in crate::executor) fn symlink_stat(&self) -> io::Result<CpStat> {
        self.stat_follow(false)
    }

    pub(in super::super) fn stat_follow(&self, follow: bool) -> io::Result<CpStat> {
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

    pub(in super::super) fn classify_stat_error(&self, error: io::Error) -> io::Error {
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
}
