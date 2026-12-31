use super::*;

impl Executor {
    /// GNU execute_cmd.c execute_pipeline + redir.c do_redirection_internal:
    /// inside each pipeline element's subshell the pipe is bound to fd 1
    /// first and the element's own redirections run after it — `cmd >f |
    /// next` sends the element's bytes to f and hands next an empty pipe,
    /// `cmd 1>&2 | next` sends them to stderr, `cmd 2>&1 | next` merges
    /// stderr into the pipe. Sequential stages capture their raw fd-1/fd-2
    /// streams; this resolves the element's output redirects (fd 1 seeded
    /// as the pipe) and routes the captures to the same targets. Compound
    /// stages applied their redirections internally and skip this.
    /// Returns true when the stage carried output redirects to resolve.
    pub(in crate::executor) fn route_pipeline_stage_streams(
        &mut self,
        cmd: &CommandNode,
        stdout: &mut String,
        stderr: &mut String,
        status: &mut i32,
    ) -> Result<bool, ExecuteError> {
        // rubash#3875: routing opens the element's pending-channel
        // generation — the admission probes below park under it, and
        // the previous element's leftovers retire at this element's
        // reject gate.
        self.advance_preopened_generation();
        // rubash#2613: GNU runs ONE do_redirections walk per pipeline
        // element (execute_cmd.c:2620 execute_pipeline -> redir.c:237
        // do_redirections) and the `{var}` entries allocate their
        // descriptor inside that same walk (redir.c:1470
        // redir_varassign), so a later entry may reference the
        // allocated descriptor by number (`{v}>&9 1>&10`). This
        // routing walk replays the list AFTER the stage executor
        // undid its own applier run, so without re-binding, the
        // allocated slot is absent from the seeded state, the
        // reference resolves as a bad fd, and the stage's payload is
        // dropped with its status forced to 1. Re-run the SAME
        // applier the plain-command funnel runs ahead of its walks,
        // judge the walk in the bound descriptor space, then undo:
        // one applier, one descriptor space, no stage dialect. The
        // plain faces need no bracket — their routing-equivalent
        // walks run while the funnel's applier bindings still stand.
        // A failed re-apply falls back to the unbound walk (the stage
        // was already adjudicated during execution; routing must not
        // newly fail the pipeline).
        if !command_has_dynamic_fd_var_redirects(cmd) {
            return self.route_pipeline_stage_streams_inner(cmd, stdout, stderr, status);
        }
        // rubash#2629: when an earlier applier run for this same
        // list already produced the binds (the stage executor's own
        // apply, or a gate bracket's), rebind from that record
        // instead of running the applier again — a second run
        // re-expands the `{var}` target words, and the stage body's
        // intervening execute_command entries have cleared the
        // target memo by now, so a side-effect target (`$((i+=1))`
        // in the filename) would evaluate twice for one element,
        // where GNU's single do_redirections pass evaluates it
        // once. The replay falls back to the real applier when no
        // matching record exists.
        let fd_var_walk_undoable = self.fd_var_walk_undoable(cmd);
        let applied = self.replay_dynamic_fd_var_snapshot(cmd, true)
            || matches!(
                self.apply_dynamic_fd_var_redirects(cmd, true, fd_var_walk_undoable),
                Ok(false)
            );
        let result = self.route_pipeline_stage_streams_inner(cmd, stdout, stderr, status);
        if applied {
            self.undo_child_fd_var_redirects();
        }
        result
    }

    fn route_pipeline_stage_streams_inner(
        &mut self,
        cmd: &CommandNode,
        stdout: &mut String,
        stderr: &mut String,
        status: &mut i32,
    ) -> Result<bool, ExecuteError> {
        // rubash#2293: take the stage spawner's dup-carrier stash
        // up front — the first routing pass after a stage owns its
        // payloads, and a pass that declines or fails must not leak
        // them into a later stage's routing.
        let dup_payloads = std::mem::take(&mut *self.stage_dup_channel_payloads.borrow_mut());
        // rubash#3324: same take-up-front rule for the stage's
        // ordered output chunks — a pass that declines or fails must
        // not leak them into a later stage's routing.
        let ordered_chunks = std::mem::take(&mut *self.pipeline_stage_ordered_chunks.borrow_mut());
        if cmd.redirect_out.is_none()
            && cmd.append.is_none()
            && cmd.redirect_err.is_none()
            && cmd.redirect_err_append.is_none()
            && !cmd
                .redirects
                .iter()
                .any(|redirect| redirect.writes_output())
        {
            return Ok(false);
        }
        let mut state = self.command_output_fd_state();
        // The element's fd 1 starts bound to the pipe/output channel
        // regardless of the ambient fd 1 binding; fd 2 stays ambient.
        state.fds.insert(1, OutputTarget::Stdout);
        state.defer_stdout_writes = true;
        // rubash#3991: a pipeline element's walk is the fork child's
        // RX_ACTIVE walk — no undo saves exist in it.
        state.undoable_walk = false;
        // The stage already ran with its numbered bindings realized
        // by its own setup; this walk resolves them, never re-opens
        // them (see OutputFdState::resolve_only_numbered, rubash#2255).
        state.resolve_only_numbered = true;
        if !self.apply_ordered_output_redirects(cmd, &mut state)? {
            return Ok(false);
        }
        let deferred_stdout = std::mem::take(&mut *state.deferred_stdout.borrow_mut());
        if state.redirect_failed {
            stdout.clear();
            stderr.clear();
            stdout.push_str(&String::from_utf8_lossy(&deferred_stdout));
            *status = 1;
            return Ok(true);
        }
        // `cmd 2>&1 >f` resolves fd 2 to the pipe while `cmd >f 2>&1`
        // resolves it to the file, so fd 1's stream routes first and an
        // fd2-to-Stdout merge lands in the post-redirect pipe content.
        let stdout_target = state.fds.get(&1).cloned().unwrap_or(OutputTarget::Stdout);
        let stderr_target = state.fds.get(&2).cloned().unwrap_or(OutputTarget::Stderr);
        // rubash#3453: GNU printf.def:819 aborts at the end of the
        // pass whose fd-1 write failed — same-pass diagnostics still
        // print, later passes' renderings die. The stage's captured
        // streams only learn the verdict here, at delivery: when
        // fd 1's resolved target is a write that fails outright,
        // rebuild the stderr leg from the pass-tagged ordered log so
        // only chunks at-or-before the first fd-1 pass survive.
        // Path targets can still fail at write time; those rides are
        // left to write_stage_stream_to_target.
        if !stdout.is_empty()
            && matches!(
                stdout_target,
                OutputTarget::Closed | OutputTarget::FullDevice | OutputTarget::ProcContentWrite
            )
            && !builtin_output_write_is_unchecked(cmd)
        {
            if let Some(chunks) = &ordered_chunks {
                if let Some(fail_pass) = chunks
                    .iter()
                    .find(|(fd, _, _)| *fd == 1)
                    .map(|(_, _, pass)| *pass)
                {
                    *stderr = chunks
                        .iter()
                        .filter(|(fd, _, pass)| *fd == 2 && *pass <= fail_pass)
                        .map(|(_, text, _)| text.clone())
                        .collect();
                }
            }
        }
        // rubash#3324: when both streams resolve to the SAME sink
        // (`2>&1`, `1>&2`, `>f 2>&1`), the split pair cannot express
        // the production order — GNU forks the element
        // (execute_cmd.c:2620) and the element's own do_redirections
        // binds the descriptors, so the merged stream IS the
        // element's write order. Rebuild it from the stage's ordered
        // log and route it once through the shared sink; the other
        // leg is empty, so its arm below is a no-op. When the
        // targets differ, or the stage recorded no log, the pair
        // routes exactly as before.
        //
        // The same sink wears two variants: `1>&2` dups fd 1 onto
        // the ambient fd 2, which the walk records as the
        // ProcessStderr snapshot (#279), while fd 2 itself stays
        // the Stderr default — both are the shell's stderr, so
        // they merge (the symmetric case is the same sink reached
        // from the other side). The merged text rides the Stderr
        // leg when fd 2 IS Stderr, so it stays in the driver's
        // string channel instead of the raw channel; otherwise it
        // rides the stdout leg.
        let same_sink = stdout_target == stderr_target
            || (stdout_target == OutputTarget::ProcessStderr
                && stderr_target == OutputTarget::Stderr)
            || (stdout_target == OutputTarget::Stderr
                && stderr_target == OutputTarget::ProcessStderr);
        if same_sink {
            if let Some(chunks) = ordered_chunks {
                let mut merged = String::new();
                for (_, text, _) in &chunks {
                    merged.push_str(text);
                }
                if stderr_target == OutputTarget::Stderr {
                    *stderr = merged;
                    stdout.clear();
                } else {
                    *stdout = merged;
                    stderr.clear();
                }
            }
        }
        match &stdout_target {
            OutputTarget::Stdout => {}
            OutputTarget::Stderr => {
                let taken = std::mem::take(stdout);
                stderr.push_str(&taken);
            }
            OutputTarget::ProcessStderr => {
                // dup2 snapshot of the original stderr (rubash#279): route
                // straight to the raw channel, not the (possibly rebound)
                // fd 2 staging.
                let taken = std::mem::take(stdout);
                let bytes = crate::executor::substitution_metadata::shell_text_to_raw_bytes(&taken);
                crate::executor::shell_options::write_stderr_bytes(&bytes)?;
            }
            target => {
                let target = target.clone();
                let taken = std::mem::take(stdout);
                self.write_stage_stream_to_target(cmd, &state, 1, &target, &taken, stderr, status)?;
            }
        }
        match &stderr_target {
            OutputTarget::Stderr => {}
            OutputTarget::Stdout => {
                let taken = std::mem::take(stderr);
                stdout.push_str(&taken);
            }
            OutputTarget::ProcessStderr => {
                let taken = std::mem::take(stderr);
                let bytes = crate::executor::substitution_metadata::shell_text_to_raw_bytes(&taken);
                crate::executor::shell_options::write_stderr_bytes(&bytes)?;
            }
            target => {
                let target = target.clone();
                let taken = std::mem::take(stderr);
                self.write_stage_stream_to_target(cmd, &state, 2, &target, &taken, stdout, status)?;
            }
        }
        // rubash#2293: the stage's numbered output dups that copied
        // a stdio slot before a later entry rebound it (`3>&1
        // 1>f.txt`) wrote into their own carrier pipes — the walk
        // above resolved each dup's fd at its own list position
        // (fd 3 holds fd 1's at-position binding, the stage pipe,
        // not the file fd 1 ends on), so place each drained payload
        // at that resolved target exactly like a captured stream.
        for (fd, payload) in dup_payloads {
            if payload.is_empty() {
                continue;
            }
            let target = state.fds.get(&fd).cloned().unwrap_or(OutputTarget::Stdout);
            match &target {
                OutputTarget::Stdout => stdout.push_str(&payload),
                OutputTarget::Stderr => stderr.push_str(&payload),
                target => {
                    let target = target.clone();
                    self.write_stage_stream_to_target(
                        cmd, &state, fd, &target, &payload, stderr, status,
                    )?;
                }
            }
        }
        Ok(true)
    }

    /// Writes one captured stage stream to a non-stdio resolved target.
    /// Stdout/Stderr are handled by the caller (pipe merge vs ambient
    /// channel); a Closed target reports the write error the way GNU's
    /// flushed-write check does (builtins/common.c:320 sh_chkwrite), into
    /// `diag` — the opposite stream, which the caller still routes through
    /// the resolved state afterwards.
    // wide flat parameter list mirrors the upstream bash call shape
    #[allow(clippy::too_many_arguments)]
    fn write_stage_stream_to_target(
        &mut self,
        cmd: &CommandNode,
        state: &OutputFdState,
        fd: u32,
        target: &OutputTarget,
        output: &str,
        diag: &mut String,
        status: &mut i32,
    ) -> Result<(), ExecuteError> {
        let bytes = crate::executor::substitution_metadata::shell_text_to_raw_bytes(output);
        match target {
            OutputTarget::Stdout | OutputTarget::Stderr => {}
            OutputTarget::ProcessStderr => {
                // dup2 snapshot of the original stderr object (rubash#279).
                crate::executor::shell_options::write_stderr_bytes(&bytes)?;
            }
            OutputTarget::ProcessStdout => {
                // Snapshot of the original stdout object (rubash#170): the
                // stream goes to the default stdout resolution — active
                // capture or raw process stdout — never a rebound fd 1.
                if crate::executor::shell_options::stdout_capture_active() {
                    crate::executor::shell_options::stdout_capture_write_mapped(&bytes)?;
                } else if let Some(capture) = self.stdout_capture.as_mut() {
                    use std::io::Write;
                    capture.write_all(&bytes)?;
                } else {
                    write_stdout_bytes(&bytes)?;
                }
            }
            OutputTarget::ProcessStdoutAt(record) => {
                // dup2 snapshot with the recorded binding (rubash#223,
                // rubash#4536): route to that capture generation's buffer, or
                // the REAL process stdout when bound outside any capture
                // (matching the rubash#368 rule in OutputFdState::write_bytes:
                // write_stdout_bytes would re-enter the enclosing pipeline or
                // command-substitution capture).
                match record {
                    Some(generation) => {
                        let _ = crate::executor::shell_options::write_stdout_capture_at_generation(
                            &bytes,
                            *generation,
                        );
                    }
                    None => {
                        crate::executor::shell_options::write_real_stdout_uncaptured(&bytes)?;
                    }
                }
            }
            OutputTarget::Null => {}
            OutputTarget::FullDevice | OutputTarget::ProcContentWrite => {
                // rubash#1898: GNU builtins/common.c:320-334
                // sh_chkwrite — the write to /dev/full fails ENOSPC
                // and the builtin reports it in its own name, exactly
                // the Closed arm's protocol with the device's
                // strerror. rubash#2042: the 0644-class synthetic
                // /proc content binds ride the same channel with the
                // entry's own write strerror (procfs content files
                // without a write handler answer EINVAL; measured on
                // real procfs, bash 5.3.20).
                let write_error_reason = match target {
                    OutputTarget::FullDevice => "No space left on device",
                    _ => "Invalid argument",
                };
                // rubash#3453: only fd 1's failed flush earns the
                // sh_chkwrite diagnostic — a failed fd-2 delivery is
                // lost silently, like GNU's builtin_error writing to
                // the descriptor that just failed (rubash#699 R1.3).
                if fd == 1 && !output.is_empty() && !builtin_output_write_is_unchecked(cmd) {
                    let command = cmd.words.first().map(String::as_str).unwrap_or("command");
                    diag.push_str(&format!(
                        "{}{command}: write error: {write_error_reason}\n",
                        self.diagnostic_prefix()
                    ));
                    self.exit_code = 1;
                    self.last_builtin_write_failed.set(true);
                    *status = 1;
                }
            }
            OutputTarget::Closed => {
                // rubash#3453: same fd-1-only rule — a closed fd-2
                // target drops the stream AND the diagnostic
                // silently (Shape B: `printf ... 1>&- 2>&-` must
                // stay quiet end to end).
                if fd == 1 && !output.is_empty() && !builtin_output_write_is_unchecked(cmd) {
                    let command = cmd.words.first().map(String::as_str).unwrap_or("command");
                    diag.push_str(&format!(
                        "{}{command}: write error: Bad file descriptor\n",
                        self.diagnostic_prefix()
                    ));
                    self.exit_code = 1;
                    self.last_builtin_write_failed.set(true);
                    *status = 1;
                }
            }
            OutputTarget::CoprocStdin(coproc_fd) => {
                if let Some(pipe) = self.coproc_write_file(*coproc_fd) {
                    crate::fd::write_all(pipe.handle, &bytes)?;
                }
            }
            OutputTarget::Path(path) => {
                // The flush open classifies through the registry like
                // every other append-shaped open (rubash#1964) — for a
                // plain path it is the same mapped append open as
                // before; a net target connects, a synthetic /proc
                // entry lands in its sink.
                // rubash#2121: the open goes through the walk state's
                // flush cache, so a dup-aliased pair (`> net 2>&1` as a
                // pipeline stage) shares ONE open even when this stream
                // is empty — previously this arm opened unconditionally
                // and the empty second stream connected a second time.
                let file = state.open_flush_file(self, fd, path)?;
                // GNU builtins/common.c:320-334 sh_chkwrite: a builtin's
                // failed flush is reported by the BUILTIN as
                // `<name>: write error: <strerror>` (builtin_error via
                // sh_wrerror) and fails the builtin — it must not escape
                // as a bare io error, which the command boundary renders
                // as `<script>: line N: <strerror>` with no command name
                // (rubash#1496: `echo hi > /dev/full`, `printf .. >
                // /dev/full`, and the internally-emulated /bin/echo all
                // took that bare channel). Mirror the Closed arm: diag
                // into the opposite stream, status + write-failed flag.
                if let Err(error) = crate::fd::write_redirect_for_fd(fd, &file, &bytes) {
                    if fd == 1 && !bytes.is_empty() {
                        let command = cmd.words.first().map(String::as_str).unwrap_or("command");
                        diag.push_str(&format!(
                            "{}{command}: write error: {}\n",
                            self.diagnostic_prefix(),
                            crate::posix_errors::message(&error)
                        ));
                        self.exit_code = 1;
                        self.last_builtin_write_failed.set(true);
                        *status = 1;
                    }
                }
            }
            OutputTarget::SharedFile(file) => {
                crate::fd::write_all_with_fd(Some(fd), file.handle, &bytes)?;
            }
            OutputTarget::PipeChannel(channel) => {
                // rubash#2385: a stage's drained bytes append to the
                // shared queue — this is also how an external stage's
                // complementary write lands (probe x04): the child
                // wrote into a capture pipe, the parent's routing
                // appends here.
                channel.append(&bytes);
            }
        }
        Ok(())
    }

    /// The handle `[12]<> target` puts on an external child's output:
    /// the plain file (or null device) opened as readwrite_list_bound
    /// classifies it. None for every other class.
    pub(in crate::executor) fn readwrite_output_file(
        &self,
        redirect: &Redirect,
    ) -> io::Result<Option<crate::fd::RedirectFile>> {
        match self.readwrite_list_bound(None, redirect) {
            Ok(ListBound::Target(OutputTarget::SharedFile(file))) => {
                file.duplicate_redirect_file().map(Some)
            }
            Ok(ListBound::Target(OutputTarget::Null)) => {
                let target = self.expand_redirect_target(redirect);
                self.create_redirect_output_for(Some(redirect), &target, true)
                    .map(Some)
            }
            _ => Ok(None),
        }
    }

    /// Whether the virtual fd table still holds an OPEN entry for `fd`,
    /// even one with no write endpoint. GNU's dup2 (redir.c:1153) succeeds
    /// for any open descriptor — `exec 3< f; echo x >&3` dups fine and the
    /// write fails later at sh_chkwrite (`echo: write error: Bad file
    /// descriptor`, #551 C8) — while a closed/unopened fd fails the dup at
    /// setup (`3: Bad file descriptor`).
    /// rubash#2562: the walk-level model of the description a `<>`
    /// entry of this walk's own list binds, for the positional
    /// record (ListBound). Mirrors the reject gate's ReadWrite
    /// classification: a plain file is opened O_RDWR exactly as
    /// the gate probes it (make_cmd.c:682 O_RDWR|O_CREAT — the
    /// open is part of the redirection), so a later dup clones the
    /// shared description; the null device clones as Null; every
    /// other class (fd-alias spellings, net targets,
    /// process-substitution spans, synthetic paths, devices) keeps
    /// the write-less model — the dup still succeeds, only its
    /// write arm is unmodeled.
    pub(super) fn readwrite_list_bound(
        &self,
        index: Option<usize>,
        redirect: &Redirect,
    ) -> Result<ListBound, (String, std::io::Error)> {
        let target = self.expand_redirect_target(redirect);
        if is_closed_redirect_target(&target) {
            return Ok(ListBound::Closed);
        }
        if is_null_device(&target)
            || crate::special_paths::is_zero_device(&target)
            || crate::special_paths::is_random_device(&target)
        {
            return Ok(ListBound::Target(OutputTarget::Null));
        }
        if crate::special_paths::is_full_device(&target) {
            return Ok(ListBound::Target(OutputTarget::FullDevice));
        }
        if crate::executor::execution_misc::dev_stdio_redirect_fd(&target).is_none()
            && !crate::special_paths::is_net_redirect_target(&target)
            && !crate::executor::external_setup::redirect_target_span_is_recorded(redirect)
            && crate::special_paths::synthetic_proc_content(&target).is_none()
            && !crate::special_paths::is_synthetic_link_path(&target)
            && !crate::special_paths::is_zero_device(&target)
            && !crate::special_paths::is_full_device(&target)
            && !crate::special_paths::is_random_device(&target)
        {
            if let Some((_, file_fd, _)) = index.and_then(|pos| {
                self.pending_preopened_redirects
                    .borrow()
                    .get(&pos)
                    .filter(|(recorded, _, _)| recorded == &target)
                    .cloned()
            }) {
                return Ok(ListBound::Target(OutputTarget::SharedFile(file_fd)));
            }
            if let Some(Err(error)) = self.anchored_redirect_probe(&target, true) {
                return Err((target, error));
            }
            // Anchor like the gate's probe (rubash#2240): the
            // session cwd, never the process cwd.
            let path = if target.is_empty() {
                shell_path_to_windows(&target, &self.shell_state.env_vars)
            } else {
                self.session_path(crate::executor::path::windows_operand_file_path(
                    shell_path_to_windows(&target, &self.shell_state.env_vars),
                    &self.shell_state.env_vars,
                ))
            };
            return match FileFd::open_readwrite_pair(path) {
                Ok((_, write)) => Ok(ListBound::Target(OutputTarget::SharedFile(write))),
                Err(error) => Err((target, error)),
            };
        }
        Ok(ListBound::ReadOnly)
    }

    /// rubash#2562: the positional model of a dup's source at the
    /// current walk position — this list's own record first, then
    /// the output graph, then the ambient table's still-open fact
    /// (a read-only ambient binding models as the write-less
    /// target, exactly as the seeding models it). None = the
    /// source is not an open descriptor here, and the dup fails
    /// EBADF (redir.c:1139-1275).
    pub(super) fn walk_dup_source_target(
        &self,
        state: &OutputFdState,
        source_fd: u32,
    ) -> Option<OutputTarget> {
        match state.list_binds.get(&source_fd) {
            Some(ListBound::Closed) => None,
            Some(ListBound::ReadOnly) => Some(OutputTarget::Closed),
            Some(ListBound::Target(target)) => Some(target.clone()),
            None => {
                let target = state.fd_target(source_fd)?;
                if *target == OutputTarget::Closed && !self.dup_source_fd_still_open(source_fd) {
                    None
                } else {
                    Some(target.clone())
                }
            }
        }
    }

    /// rubash#2562: the ListBound a DuplicateInput entry clones
    /// from its source, resolved at the entry's position.
    pub(super) fn list_dup_model(&self, state: &OutputFdState, source_fd: u32) -> ListBound {
        if let Some(bound) = state.list_binds.get(&source_fd) {
            return bound.clone();
        }
        match state.fd_target(source_fd) {
            Some(OutputTarget::Closed) | None => {
                if self.dup_source_fd_still_open(source_fd) {
                    ListBound::ReadOnly
                } else {
                    ListBound::Closed
                }
            }
            Some(target) => ListBound::Target(target.clone()),
        }
    }

    fn dup_source_fd_still_open(&self, fd: u32) -> bool {
        self.fd_table
            .entries
            .get(&fd)
            .is_some_and(|entry| !entry.closed)
    }

    pub(super) fn write_bad_output_fd_diagnostic(
        &mut self,
        cmd: &CommandNode,
        state: &OutputFdState,
    ) -> Result<(), ExecuteError> {
        let command = cmd.words.first().map(String::as_str).unwrap_or("command");
        let mut stderr = Vec::new();
        writeln!(
            &mut stderr,
            "{}{command}: write error: Bad file descriptor",
            self.diagnostic_prefix()
        )?;
        // GNU builtins/common.c:320-334 sh_chkwrite -> builtin_error: the
        // write failure is reported to fd 2 *as this command's own redirects
        // bound it* (redir.c do_redirections runs before the builtin), so
        // `echo X >&4 2>err` puts the diagnostic in err (rubash#699 R1.2).
        // A closed fd-2 target drops it silently — the other half of the
        // same rule that makes `ls /no+ 2>&-` quiet (rubash#699 R1.3).
        let _ = state.write_to_fd(self, 2, &stderr);
        Ok(())
    }
}
