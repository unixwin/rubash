//! Append, stdio/alias output, diagnostic fd2, and endpoint write helpers for `Executor`.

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

    pub(in crate::executor) fn write_output_fd_redirect(
        &mut self,
        target: &str,
        output: &[u8],
    ) -> Result<bool, ExecuteError> {
        let Some(fd) = redirect_target_fd(target) else {
            return Ok(false);
        };
        if self.fd_table.is_closed(fd) {
            return Ok(false);
        }
        let Some(endpoint) = self.fd_table.output_endpoint(fd) else {
            return Ok(false);
        };
        match endpoint {
            // Same dup2 open-file-description semantics as write_fd_endpoint:
            // a write to an fd bound to Stdout/Stderr follows the recorded
            // snapshot binding (capture generation / real stdout,
            // rubash#223), or the live capture when the fd is the alias.
            // The `None` record is the REAL process stdout snapshotted at
            // dup time (redir.c:1170) — it must bypass the active capture,
            // not re-resolve through it (rubash#368).
            FdWriteEndpoint::Stdout => match self.fd_table.stdout_alias_generation.get(&fd) {
                Some(Some(generation)) => {
                    let _ = write_stdout_capture_at_generation(output, *generation);
                }
                Some(None) => {
                    write_real_stdout_uncaptured(output)?;
                }
                None => {
                    if stdout_capture_active() {
                        stdout_capture_write_mapped(output)?;
                    } else if let Some(capture) = &mut self.stdout_capture {
                        capture.write_all(output)?;
                        capture_timing_note_field(output, capture.len());
                    } else {
                        write_stdout_bytes(output)?;
                    }
                }
            },
            FdWriteEndpoint::Stderr => {
                crate::fault_injection::maybe_inject_write_fault(Some(fd))?;
                if let Some(capture) = &mut self.stderr_capture {
                    capture.write_all(output)?;
                } else {
                    write_stderr_bytes(output)?;
                }
            }
            FdWriteEndpoint::CoprocStdin { fd, .. } => {
                crate::fd::write_all(fd.handle, output)?;
            }
            FdWriteEndpoint::File(file_fd) => {
                crate::fd::write_all_with_fd(Some(fd), file_fd.handle, output)?;
            }
            FdWriteEndpoint::PipeChannel(channel) => {
                // rubash#2385: append at the shared queue's tail; the
                // read cursor is the readers' business, never the
                // writer's (GNU's pipe write has no offset either).
                channel.append(output);
            }
            FdWriteEndpoint::FullDevice => {
                // rubash#1898: every write to a /dev/full binding
                // fails ENOSPC; the payload carries the strerror so
                // the sh_chkwrite rendering is exact on every
                // platform (Windows' error table has no ENOSPC).
                return Err(io::Error::other("No space left on device").into());
            }
            FdWriteEndpoint::ProcContentWrite => {
                // rubash#2042: every write to a 0644-class synthetic
                // /proc binding fails EINVAL (procfs content without
                // a write handler), same payload contract.
                return Err(io::Error::other("Invalid argument").into());
            }
            FdWriteEndpoint::ProcessSubstitution { path, .. } => {
                let mut file = OpenOptions::new().create(true).append(true).open(path)?;
                file.write_all(output)?;
            }
        }
        Ok(true)
    }

    pub(in crate::executor) fn output_fd_redirects_to_stdout(&self, target: &str) -> bool {
        redirect_target_fd(target).is_some_and(|fd| {
            matches!(
                self.fd_table.output_endpoint(fd),
                Some(FdWriteEndpoint::Stdout)
            )
        })
    }

    /// GNU redir.c opens `/dev/std*`, `/dev/fd/N` and `/proc/self/fd/N`
    /// through the OS fd-alias layer: the kernel resolves the open() to a
    /// dup of fd N's CURRENT open file description
    /// (execution_misc::dev_stdio_redirect_fd; the input side is
    /// niubash#118) — except for a regular-file target, where the
    /// open is a fresh open of the file itself (rubash#2256; the
    /// resolver arm in the function owns that case). For a built-in
    /// writer this means: an explicit fd-table
    /// binding writes through `write_output_fd_redirect`, and an IMPLICIT
    /// std fd (no entry — the shell's own stdout/stderr) writes to that
    /// channel's default stream. Re-opening the alias as a literal Windows
    /// path instead bound the write to the CONOUT$ console device, which
    /// either bypassed the real — possibly redirected or captured — stream
    /// (output vanished under pipes) or failed outright with Permission
    /// denied (rubash#216: `u > /dev/stderr` with a heredoc `cat` body).
    /// Returns None when the target is not an fd alias (caller opens the
    /// path) or the alias refers to a closed/unbound non-std fd (caller's
    /// literal open reports the failure the way GNU's open() would).
    pub(in crate::executor) fn write_dev_stdio_redirect_output(
        &mut self,
        target: &str,
        output: &[u8],
        append: bool,
        clobber: bool,
    ) -> Option<Result<(), ExecuteError>> {
        let fd = redirect_target_fd(target)?;
        if self.fd_table.is_closed(fd) {
            return None;
        }
        // rubash#2256 (wave 2): when the alias layer resolves the
        // target to a regular file, the redirect is an open() of
        // that file — fresh, with the caller's truncate/append
        // mode — not a write through the aliased descriptor's
        // shared description (which landed the bytes at the
        // source's current offset and never truncated: the W5
        // herestring shape `cat <<<"hello" > /dev/fd/6` with
        // `6<>file` overwrote the seed in place instead of
        // replacing it).
        if let Some(path) = self.fd_alias_reopen_path(fd) {
            return Some(
                self.write_fresh_alias_file_output(&path, target, output, append, clobber),
            );
        }
        if self.fd_table.output_endpoint(fd).is_some() {
            return Some(self.write_output_fd_redirect(target, output).map(|_| ()));
        }
        // rubash#2385: a write-mode spelling open of a pipe READ end
        // attaches to the pipe's other end — the complementary
        // resolver mints the write endpoint the descriptor itself
        // lacks, and the bytes land in the read end's stream.
        if let Some(endpoint) = self.fd_alias_complementary_write_endpoint(fd) {
            return Some(match endpoint {
                FdWriteEndpoint::PipeChannel(channel) => {
                    channel.append(output);
                    Ok(())
                }
                FdWriteEndpoint::File(file_fd) => {
                    crate::fd::write_all_with_fd(Some(fd), file_fd.handle, output)
                        .map_err(ExecuteError::from)
                }
                _ => Ok(()),
            });
        }
        match fd {
            1 => Some(self.write_default_stdout(output)),
            2 => Some(self.write_default_stderr(output)),
            _ => None,
        }
    }

    /// The fresh-open write behind `write_dev_stdio_redirect_output`'s
    /// resolver arm: the alias names a regular file, so the write is
    /// an ordinary open of that file — truncate (with the noclobber
    /// O_EXCL refusal under `set -C`, unless the redirect clobbers)
    /// or append per the caller's redirect arm — and the aliased
    /// descriptor's own offset never moves. Errors carry the alias
    /// spelling, exactly as create_redirect_output shapes them.
    fn write_fresh_alias_file_output(
        &mut self,
        path: &std::path::Path,
        target: &str,
        output: &[u8],
        append: bool,
        clobber: bool,
    ) -> Result<(), ExecuteError> {
        use std::io::Write as _;
        let mut options = OpenOptions::new();
        options.write(true);
        if append {
            options.append(true);
        } else if !clobber
            && self.shell_state.env_vars.shell_option_enabled("noclobber")
            && !Self::noclobber_target_is_device_like(path)
        {
            options.create_new(true);
        } else {
            options.create(true).truncate(true);
        }
        let mut file = options.open(path).map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{target}: cannot overwrite existing file"),
                )
            } else {
                crate::posix_errors::path_error(target, e)
            }
        })?;
        file.write_all(output)
            .map_err(|e| crate::posix_errors::path_error(target, e))?;
        Ok(())
    }

    /// rubash#2285: the File-returning twin of
    /// [`Self::write_fresh_alias_file_output`]: an output redirect's
    /// alias target resolved to a regular file, so the open is an
    /// ordinary open of that file — truncate (with the noclobber
    /// O_EXCL refusal under `set -C`, unless the redirect clobbers)
    /// or append per the caller's redirect arm — and the aliased
    /// descriptor's own offset never moves. The external faces (the
    /// stdio plan, the legacy stdio arms, the numbered spawn
    /// delivery) need a live handle for the child rather than
    /// buffered bytes. The option ladder mirrors the buffered twin
    /// exactly (the append arm carries no create: the resolved path
    /// names an already-open file). Errors carry the alias spelling,
    /// exactly as create_redirect_output shapes them.
    pub(in crate::executor) fn open_fresh_alias_file(
        &self,
        path: &std::path::Path,
        target: &str,
        append: bool,
        clobber: bool,
    ) -> io::Result<crate::fd::RedirectFile> {
        if append {
            return crate::executor::execution_misc::open_redirect_append_existing(path)
                .map(crate::fd::RedirectFile::from)
                .map_err(|e| crate::posix_errors::path_error(target, e));
        }
        let mut options = OpenOptions::new();
        options.write(true);
        if !clobber
            && self.shell_state.env_vars.shell_option_enabled("noclobber")
            && !Self::noclobber_target_is_device_like(path)
        {
            options.create_new(true);
        } else {
            options.create(true).truncate(true);
        }
        options
            .open(path)
            .map(crate::fd::RedirectFile::from)
            .map_err(|e| {
                if e.kind() == io::ErrorKind::AlreadyExists {
                    io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!("{target}: cannot overwrite existing file"),
                    )
                } else {
                    crate::posix_errors::path_error(target, e)
                }
            })
    }

    /// rubash#2329: the positional form of
    /// `open_alias_spelling_fresh_output` — the file the spelling
    /// opens is the one bound AT THE SPELLING'S LIST POSITION
    /// (redir.c:237 do_redirections), so when the command's own
    /// earlier entries bound the aliased fd the in-list binding
    /// decides; the ambient resolver serves only unbound or
    /// ambient-chained aliases.
    pub(in crate::executor) fn open_alias_spelling_fresh_output_positional(
        &self,
        cmd: &CommandNode,
        position: usize,
        target: &str,
        append: bool,
        clobber: bool,
    ) -> Option<io::Result<crate::fd::RedirectFile>> {
        if redirect_target_is_dup_spelling(target) {
            return None;
        }
        let fd = redirect_target_fd(target)?;
        use crate::executor::external_setup::InListBinding;
        let path = match self.in_list_binding(cmd, position, fd) {
            InListBinding::File(path) => path,
            InListBinding::AmbientOf(source_fd) => self.fd_alias_reopen_path(source_fd)?,
            InListBinding::NotBound => self.fd_alias_reopen_path(fd)?,
            InListBinding::Other | InListBinding::Closed => return None,
        };
        Some(self.open_fresh_alias_file(&path, target, append, clobber))
    }
}
