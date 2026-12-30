//! Stdio/endpoint write, diagnostic fd2, and broken-pipe helpers for `Executor`.

use super::*;

impl Executor {
    pub(in crate::executor) fn output_fd_redirects_to_stderr(&self, target: &str) -> bool {
        redirect_target_fd(target).is_some_and(|fd| {
            matches!(
                self.fd_table.output_endpoint(fd),
                Some(FdWriteEndpoint::Stderr)
            )
        })
    }

    pub(in crate::executor) fn input_fd_redirects_to_process_stdin(&self, target: &str) -> bool {
        redirect_target_fd(target).is_some_and(|fd| {
            matches!(
                self.fd_table
                    .entries
                    .get(&fd)
                    .and_then(|entry| entry.read.as_ref()),
                Some(FdReadEndpoint::InheritedProcessStdin)
            )
        })
    }

    /// Whether a broken pipe met by THIS process is the respawned
    /// fork-child's SIGPIPE death. GNU restores caught signal handlers in
    /// the child but preserves ignored dispositions
    /// (trap.c:1433-1452 reset_or_restore_signal_handlers; process_substitute
    /// calls restore_original_signals at subst.c:6426): a live `trap '' PIPE`
    /// therefore makes the write fail EPIPE instead of killing the child,
    /// while the default disposition dies silently with status 141.
    pub(in crate::executor) fn respawned_child_broken_pipe_dies(&self) -> bool {
        if !crate::executor::init::RESPAWNED_CHILD.load(std::sync::atomic::Ordering::Relaxed) {
            return false;
        }
        // Die only on the default disposition: `get_trap_action`
        // returns None for an untrapped signal and for one reset on
        // the fork boundary (inherited caught traps arrive reset in
        // the transported table). An ignored disposition (Some(""))
        // and a locally installed handler (Some(non-empty)) both keep
        // the failure a per-command write error.
        crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, "SIGPIPE").is_none()
    }

    /// rubash#4445: whether a broken pipe met at an in-process fork
    /// boundary is the forked element's SIGPIPE death rather than a
    /// per-command write failure. The boundary is a fork-copy
    /// executor (`!owns_process_image`: pipeline-stage and comsub
    /// clones) or an emulated-child region on the shared executor
    /// (`emulated_child_depth`). The disposition rule matches the
    /// respawned child above and keys on `get_trap_action`: GNU
    /// resets caught handlers in the forked element, and the reset
    /// bookkeeping (reset_for_subshell_child on clone entry,
    /// mark_inherited_signal_traps_reset at the in-place stage
    /// boundary) makes an inherited caught trap read as None — the
    /// default disposition, which dies. Only dispositions the
    /// element itself holds keep the failure a per-command write
    /// error: an ignored disposition (Some(""), preserved across
    /// the fork) and a locally installed handler (Some(non-empty),
    /// which set_trap un-resets), where GNU surfaces the diagnostic
    /// plus status 1 and dispatches the trap.
    pub(in crate::executor) fn fork_child_broken_pipe_dies(&self) -> bool {
        (!self.owns_process_image || self.emulated_child_depth.get() > 0)
            && crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, "SIGPIPE")
                .is_none()
    }

    pub(in crate::executor) fn write_default_stdout(
        &mut self,
        output: &[u8],
    ) -> Result<(), ExecuteError> {
        // fd 1's bound endpoint decides the destination (dup2 snapshot
        // semantics): the Stdout arm inside write_fd_endpoint resolves to
        // the active capture or raw stdio, and a `1>&2` binding correctly
        // follows fd 2 instead.
        match self.write_fd_endpoint(1, output) {
            Ok(()) => Ok(()),
            Err(ExecuteError::IoError(error))
                if super::stdout_capture_budget_armed()
                    && super::is_broken_pipe_error(&error)
                    && (self.respawned_child_broken_pipe_dies()
                        || self.fork_child_broken_pipe_dies()) =>
            {
                // rubash#5558: a dead-pipe stage arms the capture budget
                // so a producer body whose downstream never reads fails
                // its writes with the budget's Broken pipe error once
                // the pipe capacity is spent -- the in-process
                // reconstruction of the reader closing the pipe. The
                // streamed sink maps that failure to the SIGPIPE death
                // (stdout_capture_write_mapped), but the sequential
                // buffered sink surfaced it as a plain io error, which
                // the list executor reports per command and continues
                // on: an unbounded producer loop sprayed the diagnostic
                // forever and the stage never died. Convert it here, at
                // the one sink every buffered builtin's plain-stdout
                // write funnels through, so the stage unwinds with the
                // SIGPIPE death exactly like the streamed path. The
                // budget gate leaves under-capacity writes and every
                // non-stage capture untouched; the disposition gate
                // leaves an ignored or trapped SIGPIPE a per-command
                // write error, as GNU surfaces it.
                Err(ExecuteError::BrokenPipe)
            }
            Err(error) => Err(error),
        }
    }

    pub(in crate::executor) fn write_default_stderr(
        &mut self,
        output: &[u8],
    ) -> Result<(), ExecuteError> {
        // Same: fd 2 may be bound to Stdout by `2>&1`, so the capture
        // buffers are consulted inside the endpoint arms, not first.
        self.write_fd_endpoint(2, output)?;
        Ok(())
    }

    /// GNU error.c report_error writes diagnostics to fd 2 *as currently
    /// bound by the shell's redirections* — an enclosing subshell/group
    /// redirect or `2>&1` dup2 has already moved fd 2 before the expansion
    /// runs, so `( eval 'bad ${}' ) 2>/dev/null` silences the message.
    /// Expansion diagnostics raised from `&self` deep-expansion methods
    /// cannot use write_fd_endpoint (its capture arms need &mut), so this
    /// mirrors its fd-2 dispatch with interior-immutable writes only: the
    /// fd table's endpoint decides between drop (closed), the bound file,
    /// fd 1's destination (`2>&1`), and the process stderr. Raw `eprintln!`
    /// at those call sites bypassed every enclosing redirect (rubash#167).
    pub(in crate::executor) fn write_diagnostic_fd2(&self, output: &[u8]) {
        // A concurrent-pipeline admission expansion is speculative: GNU's
        // one real element expansion happens later, so diagnostics raised
        // while classifying the stage must not print early or twice.
        if super::super::pipeline_exec::speculative_expansion_active() {
            return;
        }
        if self.fd_table.is_closed(2) {
            return;
        }
        let Some(endpoint) = self.fd_table.output_endpoint(2) else {
            return;
        };
        let result = match endpoint {
            // fd 2 bound to fd 1's object by `2>&1` carries the same dup2
            // snapshot contract as write_fd_endpoint (redir.c:1170): the
            // recorded capture generation when the dup ran inside a
            // capture, the REAL process stdout when it ran outside one
            // (rubash#368 — `exec 2>&1; v=$(${x?boom})` reports boom on
            // the real stdout, outside the substitution), and only a
            // record-less marker the live capture-first resolution.
            FdWriteEndpoint::Stdout => match self.fd_table.stdout_alias_generation.get(&2) {
                Some(Some(generation)) => write_stdout_capture_at_generation(output, *generation),
                Some(None) => write_real_stdout_uncaptured(output),
                None => write_global_stdout(output),
            },
            FdWriteEndpoint::Stderr => write_stderr_bytes(output),
            // A stderr fd bound to a coprocess input or process-substitution
            // path is not a diagnostics destination; report on the terminal
            // stream like GNU's stderr fallback.
            FdWriteEndpoint::CoprocStdin { .. } | FdWriteEndpoint::ProcessSubstitution { .. } => {
                write_stderr_bytes(output)
            }
            // rubash#1898: fd 2 bound to /dev/full — the diagnostic
            // write fails ENOSPC and is lost, exactly GNU's outcome
            // for a failing builtin_error write.
            FdWriteEndpoint::FullDevice => Ok(()),
            // rubash#2042: fd 2 bound to a 0644-class synthetic /proc
            // entry — the diagnostic write fails EINVAL and is lost,
            // the same GNU outcome for the failing stderr write.
            FdWriteEndpoint::ProcContentWrite => Ok(()),
            // rubash#2385: fd 2 dup'd onto a complementary channel
            // end — the diagnostic appends to the queue like any
            // other write through the endpoint.
            FdWriteEndpoint::PipeChannel(channel) => {
                channel.append(output);
                Ok(())
            }
            FdWriteEndpoint::File(file_fd) => {
                crate::fd::write_all_with_fd(Some(2), file_fd.handle, output)
            }
        };
        let _ = result;
    }

    pub(in crate::executor) fn has_output_fd_target(&self, target: &str) -> bool {
        redirect_target_fd(target).is_some_and(|fd| {
            !self.fd_table.is_closed(fd) && self.fd_table.output_endpoint(fd).is_some()
        })
    }

    pub(in crate::executor) fn write_fd_endpoint(
        &mut self,
        fd: u32,
        output: &[u8],
    ) -> Result<(), ExecuteError> {
        if self.fd_table.is_closed(fd) {
            return Ok(());
        }
        let Some(endpoint) = self.fd_table.output_endpoint(fd) else {
            return Ok(());
        };
        match endpoint {
            // GNU dup2 (`2>&1`) copies the open file description: a write to
            // an fd bound to Stdout must land wherever fd 1 currently goes —
            // the active stdout capture/pipe — not the raw process stdout.
            // An fd whose marker was dup'd from fd 1 earlier holds a
            // snapshot: that capture generation's buffer, or the real
            // process stdout when it was bound outside any capture — never
            // a nested capture that later owns fd 1 (rubash#223). The
            // `None` record therefore writes the REAL process stdout
            // directly: routing it through write_stdout_bytes would
            // re-resolve against the active command-substitution capture
            // and swallow bytes that GNU sends outside the substitution
            // (rubash#368: `exec 3>&1; v=$(echo x >&3)` prints x outside).
            FdWriteEndpoint::Stdout => {
                crate::fault_injection::maybe_inject_write_fault(Some(fd))?;
                // niubash#345: while a shell-side pipeline producer's capture
                // frame is active, its fd-1 writes stream into the next
                // stage's OS pipe instead of any in-memory capture. This must
                // win over the thread-local capture the compound-stage
                // boundary installs, or an unbounded `while`/`for` writer
                // would buffer forever. A broken pipe (the downstream consumer
                // exited) surfaces as a SIGPIPE-shaped termination of the
                // producing stage. Nested frames carry `None`, so an inner
                // pipeline's stage bodies keep capturing.
                if fd == 1 {
                    if let Some(stream) = active_capture_stream() {
                        return write_pipeline_stream(stream, output);
                    }
                }
                match self.fd_table.stdout_alias_generation.get(&fd) {
                    Some(Some(generation)) => {
                        let _ = crate::executor::shell_options::write_stdout_capture_at_generation(
                            output,
                            *generation,
                        );
                    }
                    Some(None) => {
                        write_real_stdout_uncaptured(output)?;
                    }
                    None => {
                        if stdout_capture_active() {
                            stdout_capture_write_mapped(output)?;
                        } else if let Some(capture) = &mut self.stdout_capture {
                            // rubash#4445: the field capture obeys the
                            // frame's dead-pipe budget like the
                            // thread-local one.
                            let take = stdout_capture_budget_take(output.len());
                            capture.extend_from_slice(&output[..take]);
                            capture_timing_note_field(&output[..take], capture.len());
                            if take < output.len() {
                                return Err(dead_pipe_error().into());
                            }
                        } else {
                            write_stdout_bytes(output)?;
                        }
                    }
                }
            }
            FdWriteEndpoint::Stderr => {
                crate::fault_injection::maybe_inject_write_fault(Some(fd))?;
                if let Some(capture) = &mut self.stderr_capture {
                    capture.write_all(output)?;
                } else {
                    write_stderr_bytes(output)?;
                }
            }
            FdWriteEndpoint::CoprocStdin { fd, .. } => {
                crate::fd::write_all(fd.handle, output).map_err(|_| {
                    io::Error::new(io::ErrorKind::BrokenPipe, "coprocess input is closed")
                })?;
            }
            FdWriteEndpoint::File(file_fd) => {
                crate::fd::write_all_with_fd(Some(fd), file_fd.handle, output)?;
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
            FdWriteEndpoint::PipeChannel(channel) => {
                // rubash#2385: append at the shared queue's tail; the
                // read cursor is the readers' business, never the
                // writer's (GNU's pipe write has no offset either).
                channel.append(output);
            }
        }
        Ok(())
    }
}
