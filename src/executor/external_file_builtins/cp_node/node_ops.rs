use super::*;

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
    pub(in super::super) fn open_write(&self) -> io::Result<File> {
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
    pub(in super::super) fn linkat_pair(&self) -> (std::os::unix::io::RawFd, std::path::PathBuf) {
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
    pub(in super::super) fn hard_link_mixed(&self, target: &CpNode) -> io::Result<()> {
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
    pub(in super::super) fn hard_link_mixed(&self, _target: &CpNode) -> io::Result<()> {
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
    pub(in super::super) fn copy_bytes_mixed(&self, target: &CpNode) -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let mut source = self.open_read()?;
        let source_mode = self.stat().map(|st| st.mode).unwrap_or(0o666);
        let mut created = target.create_with_mode(source_mode & 0o7777)?;
        io::copy(&mut source, &mut created)?;
        let _ = created.set_permissions(fs::Permissions::from_mode(source_mode & 0o7777));
        Ok(())
    }

    #[cfg(not(unix))]
    pub(in super::super) fn copy_bytes_mixed(&self, _target: &CpNode) -> io::Result<()> {
        unreachable!("an At root exists only on unix")
    }

    /// Create-or-truncate for copy_bytes_mixed: std::fs::OpenOptions
    /// with the mode for a Plain node, openat for an At node.
    #[cfg(unix)]
    pub(in super::super) fn create_with_mode(&self, mode: u32) -> io::Result<File> {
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
