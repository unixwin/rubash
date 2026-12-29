use super::*;

impl OutputFdState {
    pub(in crate::executor::redirection) fn fd_target(&self, fd: u32) -> Option<&OutputTarget> {
        self.fds.get(&fd).or_else(|| match fd {
            1 => self.fds.get(&1),
            2 => self.fds.get(&2),
            _ => None,
        })
    }

    /// rubash#2121: resolve an fd's clone-alias chain to its root fd
    /// (the fd whose binding every alias in the chain cloned).
    fn shared_owner(&self, fd: u32) -> u32 {
        let mut owner = fd;
        for _ in 0..=self.shared_with.len() {
            match self.shared_with.get(&owner) {
                Some(&source) => owner = source,
                None => break,
            }
        }
        owner
    }

    /// rubash#2121: when `fd`'s current binding is the Path `path` and
    /// the binding is shared — `fd` aliases another fd, or another fd
    /// aliases `fd` — return the root fd that owns the one flush open.
    /// The walk clones the target VALUE into the alias, so an identical
    /// Path string at the root is the binding identity; a root since
    /// rebound to a different target ends the sharing.
    fn path_sharing_owner(&self, fd: u32, path: &str) -> Option<u32> {
        let owner = self.shared_owner(fd);
        let participates = owner != fd || self.shared_with.values().any(|&source| source == fd);
        if !participates {
            return None;
        }
        match self.fd_target(owner) {
            Some(OutputTarget::Path(owner_path)) if owner_path == path => Some(owner),
            _ => None,
        }
    }

    fn cached_shared_handle(&self, owner: u32) -> Option<std::rc::Rc<crate::fd::RedirectFile>> {
        self.path_handle_cache
            .borrow()
            .get(&owner)
            .map(|(_, file)| file.clone())
    }

    /// rubash#2121: the flush open for a Path target. A shared binding
    /// opens ONCE — GNU's dup2 aliases share one open file description,
    /// so `> /dev/tcp/... 2>&1` connects a single time no matter which
    /// alias flushes first — and the handle is cached under the root
    /// fd for every other alias. An unshared binding opens fresh, the
    /// long-standing behavior — except a FIFO binding, whose flush
    /// opens are rendezvous opens: rubash#4469 caches its one open
    /// under the fd below.
    pub(in crate::executor::redirection) fn open_flush_file(
        &self,
        executor: &mut Executor,
        fd: u32,
        path: &str,
    ) -> Result<std::rc::Rc<crate::fd::RedirectFile>, ExecuteError> {
        if let Some(owner) = self.path_sharing_owner(fd, path) {
            if let Some(handle) = self.cached_shared_handle(owner) {
                return Ok(handle);
            }
            let file = std::rc::Rc::new(executor.open_append_target(path)?);
            self.path_handle_cache
                .borrow_mut()
                .insert(owner, (path.to_string(), file.clone()));
            return Ok(file);
        }
        // rubash#4469: a FIFO binding shares ONE flush open across the
        // whole walk state. The buffered builtins flush once per output
        // chunk (printf's pass-granular log — rubash#3453 — writes
        // every rendering pass separately), and on a fifo every flush
        // open is a full rendezvous open: the first pass pairs the
        // reader, its handle drop EOFs the reader, and the second pass
        // then blocks forever on a pairing that can never arrive —
        // `printf 'a\n%.0s' 1 2 3 > fifo` hangs with one line
        // delivered where GNU streams the whole render through the
        // descriptor its single redir.c do_redirections open created.
        // The cached handle lives exactly as long as the state (one
        // command execution), the binding's own one-open scope; the
        // path re-check retires it if this fd rebinds mid-command. The
        // cache answers first so a later pass does not even spend the
        // fifo classification stat.
        if let Some((cached_path, handle)) = self.path_handle_cache.borrow().get(&fd) {
            if cached_path == path {
                return Ok(handle.clone());
            }
        }
        let resolved =
            executor.session_path(shell_path_to_windows(path, &executor.shell_state.env_vars));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut is_fifo = crate::executor::shell_options::redirect_path_is_fifo(&resolved);
        // rubash#3286: the joined-path check misses from a deleted cwd —
        // the anchor's fstatat classifies there, mirroring the
        // empty-stream pairing open's classification.
        #[cfg(unix)]
        {
            if !is_fifo {
                let fs_operand = executor.redirect_target_filesystem_path(path);
                is_fifo = fs_operand.is_relative()
                    && executor.anchor_operand_is_fifo(&fs_operand) == Some(true);
            }
        }
        if is_fifo {
            let file = std::rc::Rc::new(executor.open_append_target(path)?);
            self.path_handle_cache
                .borrow_mut()
                .insert(fd, (path.to_string(), file.clone()));
            return Ok(file);
        }
        Ok(std::rc::Rc::new(executor.open_append_target(path)?))
    }

    pub(in crate::executor::redirection) fn write_to_fd(
        &self,
        executor: &mut Executor,
        fd: u32,
        output: &[u8],
    ) -> Result<(), ExecuteError> {
        if self.diagnostics_muted {
            return Ok(());
        }
        if output.is_empty() {
            // rubash#1868: an empty stream still owes a FIFO target its
            // pairing open. GNU redir.c opens at redirection time,
            // before the builtin runs, so `printf "" > fifo` blocks
            // for a reader and hands it EOF — the open is not skipped
            // for writing nothing. The ordered walk access-probes FIFO
            // targets instead of opening them (the dropped validation
            // open would consume the rendezvous and race the reader to
            // a spurious EOF), so for an empty stream the single
            // pairing open lives here, at the flush site; a non-empty
            // stream reaches it through the Path arm below.
            if let Some(OutputTarget::Path(path)) = self.fd_target(fd).cloned() {
                // rubash#1967: net twin of the FIFO pairing below —
                // GNU's open happens even when nothing is written
                // (`: > /dev/tcp/...` is exactly this shape through
                // the no-output pass; an empty buffered stream owes
                // the peer its one connection the same way).
                // rubash#2121: a dup-aliased binding still owes only
                // ONE connection across the alias pair — if any
                // alias's flush already opened the shared handle this
                // empty stream connects nothing; otherwise this
                // pairing open IS the shared open and is cached under
                // the root fd for the other alias.
                if crate::special_paths::is_net_redirect_target(&path) {
                    if let Some(owner) = self.path_sharing_owner(fd, &path) {
                        if self.cached_shared_handle(owner).is_none() {
                            let pairing = executor.open_net_redirect(&path)?;
                            self.path_handle_cache
                                .borrow_mut()
                                .insert(owner, (path.clone(), std::rc::Rc::new(pairing)));
                        }
                        return Ok(());
                    }
                    let _pairing = executor
                        .connect_net_stream(&path)
                        .map_err(|e| crate::posix_errors::path_error(&path, e))?;
                    return Ok(());
                }
                let resolved = executor
                    .session_path(shell_path_to_windows(&path, &executor.shell_state.env_vars));
                #[cfg_attr(not(unix), allow(unused_mut))]
                let mut is_fifo = crate::executor::shell_options::redirect_path_is_fifo(&resolved);
                // rubash#3286: the joined-path check above misses from
                // a deleted cwd — the anchor's fstatat classifies
                // there, and the pairing open goes through the
                // anchor-aware append opener (a joined-path open would
                // die at the dead component).
                #[cfg(unix)]
                {
                    if !is_fifo {
                        let fs_operand = executor.redirect_target_filesystem_path(&path);
                        is_fifo = fs_operand.is_relative()
                            && executor.anchor_operand_is_fifo(&fs_operand) == Some(true);
                    }
                }
                if is_fifo {
                    // rubash#2121: the FIFO pairing obeys the same
                    // single-open rule for a dup-aliased binding.
                    if let Some(owner) = self.path_sharing_owner(fd, &path) {
                        if self.cached_shared_handle(owner).is_none() {
                            let pairing = executor.open_append_target(&path)?;
                            self.path_handle_cache
                                .borrow_mut()
                                .insert(owner, (path.clone(), std::rc::Rc::new(pairing)));
                        }
                    } else {
                        // rubash#4469: an unshared empty stream pairs
                        // through the same cached one-open rule the
                        // non-empty flush uses (open_flush_file), so an
                        // empty chunk and a later render do not open
                        // twice.
                        let _pairing = self.open_flush_file(executor, fd, &path)?;
                    }
                }
            }
            return Ok(());
        }

        match self.fd_target(fd).cloned().unwrap_or(match fd {
            2 => OutputTarget::Stderr,
            _ => OutputTarget::Stdout,
        }) {
            OutputTarget::Stdout => {
                if self.defer_stdout_writes {
                    self.deferred_stdout.borrow_mut().extend_from_slice(output);
                    Ok(())
                } else {
                    executor.write_default_stdout(output)
                }
            }
            OutputTarget::ProcessStdout => {
                // Snapshot of the original stdout object (see the variant):
                // resolve exactly like write_fd_endpoint's Stdout arm —
                // active thread capture first, then the executor's field
                // capture, then the raw process stdout — but NEVER through
                // the live fd_table[1], which `exec > f` may have rebound.
                if self.defer_stdout_writes {
                    self.deferred_stdout.borrow_mut().extend_from_slice(output);
                    Ok(())
                } else if crate::executor::shell_options::stdout_capture_active() {
                    crate::executor::shell_options::stdout_capture_write_mapped(output)?;
                    Ok(())
                } else if let Some(capture) = executor.stdout_capture.as_mut() {
                    use std::io::Write;
                    capture.write_all(output)?;
                    Ok(())
                } else {
                    write_stdout_bytes(output)?;
                    Ok(())
                }
            }
            OutputTarget::ProcessStdoutAt(record) => {
                // dup2 snapshot with the recorded binding (rubash#223):
                // route to that capture generation's buffer, or the real
                // process stdout when bound outside any capture. The `None`
                // record names the REAL stdout object the dup snapshotted
                // (redir.c:1170) — writing it through write_stdout_bytes
                // would re-resolve the active command-substitution capture
                // and capture bytes GNU sends outside the substitution
                // (rubash#368).
                match record {
                    Some(generation) => {
                        let _ = crate::executor::shell_options::write_stdout_capture_at_generation(
                            output, generation,
                        );
                    }
                    None => {
                        crate::executor::shell_options::write_real_stdout_uncaptured(output)?;
                    }
                }
                Ok(())
            }
            OutputTarget::Stderr => executor.write_default_stderr(output),
            OutputTarget::ProcessStderr => {
                // dup2 snapshot of the original stderr object (rubash#279):
                // the raw stderr channel, never the live fd_table[2]. The
                // snapshot names the stderr channel AS BOUND at dup time;
                // while an executor stderr capture is active (a pipeline
                // stage's transport for that very channel), the snapshot's
                // bytes belong to the capture — writing them raw flushes
                // them in real time while the stage's live fd-2 writes
                // wait in the capture until stage end, splitting one
                // logical stream across two flush times (rubash#1237
                // item 4: `( ... ) 1>&2 | cat` printed the fd-2 write
                // before both fd-1 writes). The capture field does not
                // follow later fd-2 rebindings, so the snapshot still
                // never tracks the live fd_table[2]; with no capture
                // active the raw channel is used exactly as before.
                if let Some(capture) = executor.stderr_capture.as_mut() {
                    use std::io::Write;
                    capture.write_all(output)?;
                } else {
                    super::shell_options::write_stderr_bytes(output)?;
                }
                Ok(())
            }
            OutputTarget::Null | OutputTarget::Closed => Ok(()),
            reason @ (OutputTarget::FullDevice | OutputTarget::ProcContentWrite) => {
                // rubash#1898: a write routed here fails ENOSPC; the
                // caller's sh_chkwrite handling (#1496 arm in
                // write_state_output_or_diagnostic) renders it in the
                // builtin's name. The error carries its strerror as
                // the payload so the rendering is exact on every
                // platform (no OS raw code means the same text on
                // Windows, whose error table has no ENOSPC entry).
                // rubash#2042: the 0644-class synthetic /proc content
                // binds ride the same channel with the entry's own
                // write strerror (procfs content without a write
                // handler answers EINVAL).
                let reason_text = match reason {
                    OutputTarget::FullDevice => "No space left on device",
                    _ => "Invalid argument",
                };
                Err(std::io::Error::other(reason_text).into())
            }
            OutputTarget::CoprocStdin(fd) => {
                if let Some(pipe) = executor.coproc_write_file(fd) {
                    crate::fd::write_all(pipe.handle, output)?;
                } else {
                    return Err(bad_file_descriptor_io_error().into());
                }
                Ok(())
            }
            OutputTarget::Path(path) => {
                // G-02: the recorded target is the raw redirect word —
                // anchor it at the session cwd, never the process cwd
                // (this append-open is where buffered builtin output
                // actually lands; the setup open in
                // open_command_output_target only creates/truncates).
                // The open classifies through the registry
                // (rubash#1964), whose filesystem arm performs exactly
                // that session-anchored mapped append.
                // rubash#2121: a dup-aliased binding routes through
                // open_flush_file so the alias pair shares one open.
                let file = self.open_flush_file(executor, fd, &path)?;
                crate::fd::write_redirect_for_fd(fd, &file, output)?;
                Ok(())
            }
            OutputTarget::SharedFile(file) => {
                crate::fd::write_all_with_fd(Some(fd), file.handle, output)?;
                Ok(())
            }
            OutputTarget::PipeChannel(channel) => {
                // rubash#2385: append at the shared queue's tail.
                channel.append(output);
                Ok(())
            }
        }
    }
}

pub(in crate::executor::redirection) fn is_broken_pipe_output_error(error: &ExecuteError) -> bool {
    // The streaming write path reports a broken pipe as the
    // dedicated variant rather than an io error
    // (write_pipeline_stream).
    if matches!(error, ExecuteError::BrokenPipe) {
        return true;
    }
    matches!(
        error,
        ExecuteError::IoError(error)
            if error.kind() == std::io::ErrorKind::BrokenPipe
                || error.raw_os_error() == Some(232)
                || error.raw_os_error() == Some(109)
    )
}

fn bad_file_descriptor_io_error() -> std::io::Error {
    #[cfg(windows)]
    const BAD_FD: i32 = 6; // ERROR_INVALID_HANDLE
    #[cfg(not(windows))]
    const BAD_FD: i32 = libc::EBADF;
    std::io::Error::from_raw_os_error(BAD_FD)
}

/// Genuine descriptor closure/invalid-handle errors. A pipe with no readers
/// is deliberately NOT here: on POSIX it is EPIPE/SIGPIPE, never EBADF, and
/// Windows ERROR_NO_DATA (232) is its closest analogue.
pub(in crate::executor::redirection) fn is_closed_output_error(error: &ExecuteError) -> bool {
    let ExecuteError::IoError(error) = error else {
        return false;
    };
    #[cfg(windows)]
    {
        error.raw_os_error() == Some(6) // ERROR_INVALID_HANDLE
    }
    #[cfg(unix)]
    {
        error.raw_os_error() == Some(libc::EBADF)
    }
}
