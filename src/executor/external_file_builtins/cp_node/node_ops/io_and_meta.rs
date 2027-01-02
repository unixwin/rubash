use super::super::*;

impl CpNode {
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
    pub(in crate::executor::external_file_builtins) fn open_write(&self) -> io::Result<File> {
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
    pub(in crate::executor::external_file_builtins) fn linkat_pair(
        &self,
    ) -> (std::os::unix::io::RawFd, std::path::PathBuf) {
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
    pub(in crate::executor::external_file_builtins) fn hard_link_mixed(
        &self,
        target: &CpNode,
    ) -> io::Result<()> {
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
    pub(in crate::executor::external_file_builtins) fn hard_link_mixed(
        &self,
        _target: &CpNode,
    ) -> io::Result<()> {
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
    pub(in crate::executor::external_file_builtins) fn copy_bytes_mixed(
        &self,
        target: &CpNode,
    ) -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let mut source = self.open_read()?;
        let source_mode = self.stat().map(|st| st.mode).unwrap_or(0o666);
        let mut created = target.create_with_mode(source_mode & 0o7777)?;
        io::copy(&mut source, &mut created)?;
        let _ = created.set_permissions(fs::Permissions::from_mode(source_mode & 0o7777));
        Ok(())
    }

    #[cfg(not(unix))]
    pub(in crate::executor::external_file_builtins) fn copy_bytes_mixed(
        &self,
        _target: &CpNode,
    ) -> io::Result<()> {
        unreachable!("an At root exists only on unix")
    }

    /// Create-or-truncate for copy_bytes_mixed: std::fs::OpenOptions
    /// with the mode for a Plain node, openat for an At node.
    #[cfg(unix)]
    pub(in crate::executor::external_file_builtins) fn create_with_mode(
        &self,
        mode: u32,
    ) -> io::Result<File> {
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
