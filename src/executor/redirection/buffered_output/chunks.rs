use super::*;

impl Executor {
    /// Chunk-ordered variant of the buffered route (rubash#2699):
    /// the chunks carry their production order across fds 1/2, so
    /// the walk writes them in log order instead of the whole
    /// stdout block before the whole stderr block. The preamble
    /// mirrors `route_builtin_buffered_output_ordered` exactly
    /// (state build, `apply_ordered_output_redirects`,
    /// `first_open_error`, `redirect_failed`, closed-fd branches —
    /// emptiness judged on the per-fd concatenated buffers).
    /// `resolve_only_numbered` / `foreign_drain` stay false at the
    /// only call site: type/command are not a post-external face.
    pub(in crate::executor) fn route_builtin_buffered_output_chunks(
        &mut self,
        cmd: &CommandNode,
        chunks: &[(u8, Vec<u8>)],
        resolve_only_numbered: bool,
    ) -> Result<bool, ExecuteError> {
        self.last_builtin_write_failed.set(false);
        let mut state = self.command_output_fd_state();
        state.persist_move_closes = true;
        state.resolve_only_numbered = resolve_only_numbered;
        state.foreign_drain = resolve_only_numbered;
        state.open_failure_via_error = true;
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        // rubash#3453: fd u8::MAX chunks are printf's pass-boundary
        // markers (printf.def:819's ferror abort is pass-granular);
        // they carry no stream payload.
        let has_pass_marks = chunks.iter().any(|(fd, _)| *fd == u8::MAX);
        for (fd, bytes) in chunks {
            match *fd {
                1 => stdout.extend_from_slice(bytes),
                u8::MAX => {}
                _ => stderr.extend_from_slice(bytes),
            }
        }
        if !self.apply_ordered_output_redirects(cmd, &mut state)? {
            if !stdout.is_empty()
                && !has_pass_marks
                && state
                    .fd_target(1)
                    .is_some_and(|target| *target == OutputTarget::Closed)
            {
                if state.foreign_drain {
                    // rubash#2378: the foreign child's write to the
                    // closed fd already failed inside the child; drop
                    // the drained bytes, route stderr on its own
                    // binding, and leave the child's status alone.
                    self.write_state_output_or_diagnostic(cmd, &state, 1, &stdout)?;
                    self.write_state_output_or_diagnostic(cmd, &state, 2, &stderr)?;
                    return Ok(true);
                }
                if builtin_output_write_is_unchecked(cmd) {
                    return Ok(true);
                }
                self.write_bad_output_fd_diagnostic(cmd, &state)?;
                self.exit_code = 1;
                self.last_builtin_write_failed.set(true);
                return Ok(true);
            }
            if !stderr.is_empty()
                && state
                    .fd_target(2)
                    .is_some_and(|target| *target == OutputTarget::Closed)
            {
                // A closed fd 2 drops diagnostics silently and leaves the
                // command's status alone (GNU builtin_error writes to fd 2;
                // with fd 2 closed the write is lost and sh_chkwrite folds
                // only stdout's ferror — rubash#699 R1.3). Route stdout
                // through the state first so it is not lost with stderr.
                self.write_state_output_or_diagnostic(cmd, &state, 1, &stdout)?;
                self.write_state_output_or_diagnostic(cmd, &state, 2, &stderr)?;
                return Ok(true);
            }
            if !stdout.is_empty()
                && matches!(state.fd_target(1), Some(OutputTarget::CoprocStdin(_)))
            {
                self.write_state_output_or_diagnostic(cmd, &state, 1, &stdout)?;
                return Ok(true);
            }
            if !stderr.is_empty()
                && matches!(state.fd_target(2), Some(OutputTarget::CoprocStdin(_)))
            {
                self.write_state_output_or_diagnostic(cmd, &state, 2, &stderr)?;
                return Ok(true);
            }
            // rubash#3324: a decline here used to mean "no output
            // redirects on this command", and the caller degraded to
            // the pair-block write (whole stdout, then whole stderr).
            // That is still right when the walk failed (redirect_failed
            // / first_open_error keep the old fallback), but a pipeline
            // stage's clone has its output redirects STRIPPED — the
            // driver applies them once to the captured streams
            // (execute_builtin_pipeline_stage, #2106) — so the walk
            // legitimately sees nothing to apply while the fd table
            // already carries the merged bindings (the #2689 pre-wire
            // bound fd 2 onto fd 1's capture for `2>&1`). Falling back
            // to the pair block there reordered the stage's merged
            // stream (stdout block before the stderr block). Fall
            // through to the chunk walk instead: the seeded state IS
            // the resolved state, and the chunks route in log order
            // through it — exactly like the direct path, where the
            // command's own redirects make the walk succeed.
            if state.redirect_failed || state.first_open_error.borrow().is_some() {
                return Ok(false);
            }
        }
        if let Some((kind, message)) = state.first_open_error.borrow_mut().take() {
            return Err(ExecuteError::IoError(std::io::Error::new(kind, message)));
        }
        if state.redirect_failed {
            // rubash#1871: see the ordered route — the walk already
            // printed the diagnostic and set exit_code; fold the
            // failure into the write-failure flag so wrappers that
            // assign the builtin's own return value afterwards
            // return 1 too.
            self.last_builtin_write_failed.set(true);
            return Ok(true);
        }

        if !stdout.is_empty()
            && !has_pass_marks
            && state
                .fd_target(1)
                .is_some_and(|target| *target == OutputTarget::Closed)
        {
            if builtin_output_write_is_unchecked(cmd) {
                return Ok(true);
            }
            if !state.foreign_drain {
                self.write_bad_output_fd_diagnostic(cmd, &state)?;
                self.exit_code = 1;
                self.last_builtin_write_failed.set(true);
                return Ok(true);
            }
            // rubash#2378 (foreign drain): fall through to the
            // ordered writes below — write_state_output_or_diagnostic
            // drops the closed stream silently and still routes the
            // other one.
        }
        // A closed fd 2 (rubash#699 R1.3) is not special-cased here:
        // the chunk walk below writes in log order, and the Closed
        // target drops the fd-2 bytes silently and leaves the status
        // untouched.
        //
        // rubash#3453 (pass-marked chunks): GNU printf.def:819 checks
        // `ferror (stdout)` once per rendering pass — an fd-1 write
        // failure aborts the builtin at the END of the failing pass,
        // so that pass's diagnostics still reach fd 2 while later
        // passes' renderings die. `fail` records the failing pass and
        // the write-error text; the diagnostic lands where GNU emits
        // it, after the failing pass's last chunk.
        let mut pass = 0u32;
        let mut fail: Option<(u32, Vec<u8>)> = None;
        let mut fail_emitted = false;
        // rubash#4445: whether the recorded failure was a broken
        // pipe — a trapped SIGPIPE dispatches once the diagnostic
        // is emitted (see the pass-boundary fold below).
        let mut fail_was_broken_pipe = false;
        // rubash#3851: the stream fds a write call actually reached.
        // This route only invokes write_to_fd for fds a chunk carried,
        // so a builtin whose log holds no fd-1/fd-2 payload (`printf ""`
        // leaves only pass-boundary marks) would never perform the
        // rubash#1868 empty-stream pairing open and a FIFO reader
        // hangs; the unwritten-fd pass below restores it.
        let mut written_fds = std::collections::HashSet::new();
        // write_to_fd swallows a Closed target with Ok — the verdict
        // must come from the resolved target itself.
        let fd1_closed = state
            .fd_target(1)
            .is_some_and(|target| *target == OutputTarget::Closed);
        for (fd, bytes) in chunks {
            if *fd == u8::MAX {
                pass += 1;
                if let Some((fail_pass, text)) = &fail {
                    if pass > *fail_pass && !fail_emitted {
                        let _ = state.write_to_fd(self, 2, text);
                        written_fds.insert(2);
                        fail_emitted = true;
                    }
                }
                continue;
            }
            if let Some((fail_pass, _)) = &fail {
                if pass > *fail_pass {
                    continue;
                }
                if *fd == 1 {
                    // Same-pass fd-1 writes after the failure: GNU's
                    // PF macro keeps feeding the dead stream while
                    // ferror stays set — nothing more is observable.
                    continue;
                }
            }
            if *fd == 1 && has_pass_marks {
                if fd1_closed {
                    // GNU's PF macro: every fd-1 write in the render
                    // loop hits EBADF — the first one arms the abort.
                    if !state.foreign_drain
                        && !builtin_output_write_is_unchecked(cmd)
                        && fail.is_none()
                    {
                        let command = cmd.words.first().map(String::as_str).unwrap_or("command");
                        let text = format!(
                            "{}{command}: write error: Bad file descriptor\n",
                            self.diagnostic_prefix()
                        )
                        .into_bytes();
                        fail = Some((pass, text));
                        self.exit_code = 1;
                        self.last_builtin_write_failed.set(true);
                    }
                    continue;
                }
                written_fds.insert(1);
                match state.write_to_fd(self, 1, bytes) {
                    Ok(()) => {}
                    Err(error)
                        if !state.foreign_drain
                            && (self.respawned_child_broken_pipe_dies()
                                || self.fork_child_broken_pipe_dies())
                            && is_broken_pipe_output_error(&error) =>
                    {
                        return Err(ExecuteError::BrokenPipe);
                    }
                    Err(error) if state.foreign_drain && is_broken_pipe_output_error(&error) => {}
                    Err(error) if is_closed_output_error(&error) => {
                        if !state.foreign_drain
                            && !builtin_output_write_is_unchecked(cmd)
                            && fail.is_none()
                        {
                            let command =
                                cmd.words.first().map(String::as_str).unwrap_or("command");
                            let text = format!(
                                "{}{command}: write error: Bad file descriptor\n",
                                self.diagnostic_prefix()
                            )
                            .into_bytes();
                            fail = Some((pass, text));
                            self.exit_code = 1;
                            self.last_builtin_write_failed.set(true);
                        }
                    }
                    Err(error) => {
                        if matches!(error, ExecuteError::BrokenPipe) {
                            // rubash#4445: a streamed broken pipe
                            // with SIGPIPE ignored — the same
                            // sh_chkwrite fold as the io-error case
                            // below, deferred to the pass boundary.
                            if !builtin_output_write_is_unchecked(cmd) && fail.is_none() {
                                let command =
                                    cmd.words.first().map(String::as_str).unwrap_or("command");
                                let text = format!(
                                    "{}{command}: write error: Broken pipe\n",
                                    self.diagnostic_prefix()
                                )
                                .into_bytes();
                                fail = Some((pass, text));
                                fail_was_broken_pipe = true;
                                self.exit_code = 1;
                                self.last_builtin_write_failed.set(true);
                            }
                            continue;
                        }
                        if let ExecuteError::IoError(io_error) = &error {
                            // rubash#1496: the non-closed sh_chkwrite
                            // arm — reported in the builtin's name at
                            // the pass boundary, never escaping as a
                            // bare io error.
                            if !builtin_output_write_is_unchecked(cmd) && fail.is_none() {
                                let command =
                                    cmd.words.first().map(String::as_str).unwrap_or("command");
                                let text = format!(
                                    "{}{command}: write error: {}\n",
                                    self.diagnostic_prefix(),
                                    crate::posix_errors::message(io_error)
                                )
                                .into_bytes();
                                fail = Some((pass, text));
                                fail_was_broken_pipe =
                                    super::shell_options::is_broken_pipe_error(io_error);
                                self.exit_code = 1;
                                self.last_builtin_write_failed.set(true);
                            }
                            continue;
                        }
                        return Err(error);
                    }
                }
                continue;
            }
            written_fds.insert(u32::from(*fd));
            self.write_state_output_or_diagnostic(cmd, &state, u32::from(*fd), bytes)?;
        }
        if let Some((_, text)) = &fail {
            if !fail_emitted {
                let _ = state.write_to_fd(self, 2, text);
                written_fds.insert(2);
            }
        }
        if fail_was_broken_pipe {
            self.run_broken_pipe_trap()?;
        }
        // rubash#3851: GNU redir.c do_redirections (redir.c:237) opens
        // every redirect entry before the builtin runs — output or not
        // (the r_output_direction / r_appending_to arm,
        // do_redirection_internal redir.c:918-919 -> redir_open
        // redir.c:725). The ordered walk access-probes FIFO and net
        // targets instead, leaving the single pairing open to the
        // flush (rubash#1868 / rubash#1967); the pair route reaches it
        // through write_state_output_or_diagnostic's unconditional
        // per-fd call, but this route only writes the fds a chunk
        // carried. A stream fd no chunk wrote still owes its pairing
        // open — `printf "" > fifo` blocks for a reader like GNU — so
        // run the empty-stream arm for each unwritten stream fd; for
        // every non-FIFO/non-net target that arm is a no-op.
        for fd in [1u32, 2] {
            if !written_fds.contains(&fd) {
                self.write_state_output_or_diagnostic(cmd, &state, fd, &[])?;
            }
        }
        Ok(true)
    }
}
