use super::super::*;

impl Executor {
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
