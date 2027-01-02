//! Append, stdio/alias output, diagnostic fd2, and endpoint write helpers for `Executor`.

mod write_redirect;

use super::*;

impl Executor {
    pub(in crate::executor) fn open_output_fd_append(
        &self,
        target: &str,
    ) -> io::Result<crate::fd::RedirectFile> {
        let fd = redirect_target_fd(target)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "bad file descriptor"))?;
        if self.fd_table.is_closed(fd) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "bad file descriptor",
            ));
        }
        let endpoint = self
            .fd_table
            .output_endpoint(fd)
            .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "fd is not writable"))?;
        // Handle-backed endpoints duplicate the real kernel object, keeping
        // the shared file offset (POSIX open file description) instead of
        // reopening the path at offset 0.
        if let FdWriteEndpoint::File(file_fd) = endpoint {
            return file_fd.duplicate_redirect_file();
        }
        let path = match endpoint {
            FdWriteEndpoint::ProcessSubstitution { path, .. } => path,
            FdWriteEndpoint::Stdout | FdWriteEndpoint::Stderr => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "stdio file descriptor",
                ));
            }
            FdWriteEndpoint::CoprocStdin { .. } => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "coprocess file descriptor",
                ));
            }
            FdWriteEndpoint::FullDevice => {
                // rubash#1898: an append-dup of a /dev/full binding —
                // GNU's open succeeds and its writes fail ENOSPC.
                // rubash#3985: where the platform has the device, a
                // fresh append open of it reproduces that exactly
                // (the device keeps no offset or state); the
                // absorbed sink remains only where no device backs
                // the spelling (the bound write faces themselves
                // carry the exact ENOSPC shape there).
                return Self::full_device_open(true, false).map(crate::fd::RedirectFile::from);
            }
            FdWriteEndpoint::ProcContentWrite => {
                // rubash#2042: an append-dup of a 0644-class synthetic
                // /proc binding — same deep edge, same absorbed sink;
                // the bound write faces carry the exact EINVAL shape.
                return Self::synthetic_proc_write_sink(true).map(crate::fd::RedirectFile::from);
            }
            FdWriteEndpoint::PipeChannel(_) => {
                // rubash#2385: an append-dup of a complementary
                // channel end — no handle reproduces the in-memory
                // queue, so the append lands on the absorbed sink (a
                // deep edge; the bound write faces themselves append
                // to the queue exactly).
                return Self::synthetic_proc_write_sink(true).map(crate::fd::RedirectFile::from);
            }
            FdWriteEndpoint::File(_) => unreachable!("handled above"),
        };
        if is_null_device(&path.to_string_lossy()) {
            return OpenOptions::new()
                .write(true)
                .open(shell_path_to_windows(
                    "/dev/null",
                    &self.shell_state.env_vars,
                ))
                .map(crate::fd::RedirectFile::from);
        }
        crate::executor::execution_misc::open_redirect_append(&path)
            .map(crate::fd::RedirectFile::from)
    }

    /// The one append opener every face asks (rubash#1964). GNU
    /// redir.c r_appending_to performs ONE open of the word
    /// (redir.c:702 redir_open, O_WRONLY|O_CREAT|O_APPEND) — for a
    /// /dev/tcp word that open IS the connection, for /dev/fd/N it
    /// resolves through the descriptor, for a synthetic /proc entry
    /// it is the entry's write-class open. The append faces used to
    /// raw-open the mapped literal path instead, so a net target was
    /// unreachable through them (the mapped name is not a file) and
    /// an append probe could fail shapes the real open serves — up
    /// to preempting an external command whose own redirect handling
    /// would have connected. Classify first; only plain filesystem
    /// spellings reach the mapped append open. Errors are raw:
    /// callers apply posix_errors::path_error.
    pub(in crate::executor) fn open_append_target(
        &self,
        target: &str,
    ) -> io::Result<crate::fd::RedirectFile> {
        self.open_append_target_for(None, target)
    }

    /// [`Self::open_append_target`] with the redirect node: the
    /// filesystem spelling resolves through the node's own recorded
    /// transport spelling, never a string-keyed record another redirect
    /// folded to the same string may own — the create funnel's rule
    /// (`create_redirect_output_for`, rubash#3218) on the append face
    /// (rubash#3372).
    pub(in crate::executor) fn open_append_target_for(
        &self,
        redirect: Option<&crate::parser::Redirect>,
        target: &str,
    ) -> io::Result<crate::fd::RedirectFile> {
        use crate::special_paths::SpecialPathClass;
        let fs_path = |target: &str| match redirect {
            Some(redirect) => self.redirect_target_filesystem_path_for(redirect, target),
            None => self.redirect_target_filesystem_path_for_write(target),
        };
        match crate::special_paths::classify_special_path(target) {
            SpecialPathClass::NetRedirect => self.open_net_redirect_raw(target),
            SpecialPathClass::NullDevice => OpenOptions::new()
                .write(true)
                .open(shell_path_to_windows(
                    "/dev/null",
                    &self.shell_state.env_vars,
                ))
                .map(crate::fd::RedirectFile::from),
            // rubash#1898: /dev/zero appends discard like the null
            // device; /dev/full appends open the device itself
            // where the platform has it (rubash#3985 — the open
            // succeeds, GNU fails only the write; the direct
            // builtin faces own that shape via OutputTarget).
            SpecialPathClass::ZeroDevice => OpenOptions::new()
                .write(true)
                .open(shell_path_to_windows(
                    "/dev/null",
                    &self.shell_state.env_vars,
                ))
                .map(crate::fd::RedirectFile::from),
            // niubash#758: entropy-device appends discard like the
            // null device — the write side of every random face.
            SpecialPathClass::RandomDevice => OpenOptions::new()
                .write(true)
                .open(shell_path_to_windows(
                    "/dev/null",
                    &self.shell_state.env_vars,
                ))
                .map(crate::fd::RedirectFile::from),
            SpecialPathClass::FullDevice => {
                Self::full_device_open(true, false).map(crate::fd::RedirectFile::from)
            }
            SpecialPathClass::FdAlias(fd) => {
                if !super::super::redirection::dup_source_fd_open(
                    &self.fd_table,
                    fd,
                    &std::collections::HashMap::new(),
                ) {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        "No such file or directory",
                    ));
                }
                // The descriptor is open: the append open resolves
                // through its endpoint. Endpoint shapes that cannot
                // take an append dup (the process stdio family) fall
                // back to the mapped device open, which is the shape
                // those spellings have always taken.
                match self.open_output_fd_append(target) {
                    Ok(file) => Ok(file),
                    Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                        crate::executor::execution_misc::open_redirect_append(
                            &self.session_path(fs_path(target)),
                        )
                        .map(crate::fd::RedirectFile::from)
                    }
                    Err(error) => Err(error),
                }
            }
            SpecialPathClass::SyntheticProc => {
                match crate::special_paths::synthetic_proc_write_allowed(target) {
                    Some(false) => Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "Permission denied",
                    )),
                    Some(true) => {
                        Self::synthetic_proc_write_sink(true).map(crate::fd::RedirectFile::from)
                    }
                    None => crate::executor::execution_misc::open_redirect_append(
                        &self.session_path(fs_path(target)),
                    )
                    .map(crate::fd::RedirectFile::from),
                }
            }
            SpecialPathClass::SyntheticLink => {
                let res = {
                    let (cwd_forms, root_forms) = self.proc_link_forms();
                    crate::special_paths::synthetic_link_target(
                        target,
                        Some(&cwd_forms),
                        Some(&root_forms),
                    )
                };
                match res {
                    Some(link) => crate::executor::execution_misc::open_redirect_append(
                        &std::path::PathBuf::from(&link.native),
                    )
                    .map(crate::fd::RedirectFile::from),
                    None => Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        "No such file or directory",
                    )),
                }
            }
            // rubash#4470: `>> /dev/tty` — no controlling terminal fails
            // ENXIO like the create face's gate above (GNU
            // open("/dev/tty") with no ctty); with one, the CON device
            // takes the plain write open the niubash#519 adaptation gives
            // every stream device (O_APPEND is a no-op there), which is
            // exactly what the filesystem tail below does for the mapped
            // spelling.
            SpecialPathClass::ControllingTerminal => {
                if crate::fd::controlling_terminal_missing() {
                    // Raw, like every arm of this face — the callers
                    // apply posix_errors::path_error once.
                    Err(enxio_error())
                } else {
                    crate::executor::execution_misc::open_redirect_append(
                        &self.session_path(fs_path(target)),
                    )
                    .map(crate::fd::RedirectFile::from)
                }
            }
            SpecialPathClass::Filesystem => {
                // rubash#3268/#3286: the append open is a shell-process
                // redirect open — same anchor rule as the input and
                // create faces for a relative operand. This is the BIND
                // open (see the create face above): an existing FIFO
                // takes the anchor O_WRONLY|O_APPEND openat here and
                // blocks for the reader like GNU's open; the probe
                // faces classify FIFOs by faccessat instead.
                #[cfg(unix)]
                {
                    let fs_operand = fs_path(target);
                    if fs_operand.is_relative() {
                        if let Some(result) = self.open_via_cwd_anchor(
                            &fs_operand,
                            libc::O_WRONLY | libc::O_CREAT | libc::O_APPEND,
                            0o666,
                        ) {
                            return result.map(crate::fd::RedirectFile::from);
                        }
                    }
                }
                crate::executor::execution_misc::open_redirect_append(
                    &self.session_path(fs_path(target)),
                )
                .map(crate::fd::RedirectFile::from)
            }
        }
    }
}
