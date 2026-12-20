use super::*;

impl Executor {
    /// Routes one command's buffered stream pair through the command's
    /// ordered redirect state. Owner: BUILTIN buffered output (echo/printf
    /// style — rubash buffers a builtin's writes and flushes them at
    /// completion) and the closed-output external shapes (see
    /// write_external_captured_streams). GNU model: a builtin's
    /// do_redirections run in the main shell (execute_cmd.c:5606
    /// execute_builtin_or_function) and its writes go straight through the
    /// redirected descriptors, with builtins/common.c:320-334 (sh_chkwrite)
    /// folding a failed flush into `write error: ...` and the builtin's
    /// status; routing the buffered bytes through the same ordered walk
    /// reproduces the observable targets, the per-write order (each builtin
    /// command's flush happens at its own completion, in execution order),
    /// and the failure statuses.
    pub(in crate::executor) fn route_builtin_buffered_output(
        &mut self,
        cmd: &CommandNode,
        stdout: &[u8],
        stderr: &[u8],
    ) -> Result<bool, ExecuteError> {
        self.route_builtin_buffered_output_ordered(cmd, stdout, stderr, false)
    }

    /// Post-external variant of the buffered route: the child already
    /// executed with every numbered binding realized by its own spawn
    /// delivery (apply_external_fd_delivery handed it real descriptors),
    /// so this walk only routes the drained fd-1/fd-2 bytes — numbered
    /// entries resolve to their target records with NO filesystem open.
    /// Re-opening one here (the plain arm's create/truncate validation
    /// open) truncates the file the child just wrote through the
    /// descriptor and silently drops its bytes: the rubash#2368 face of
    /// the disease route_pipeline_stage_streams guards with the same
    /// flag (rubash#2255). Fds 1/2 keep full apply semantics — this
    /// walk IS their realization for the drained streams.
    pub(in crate::executor) fn route_builtin_buffered_output_resolve_only_numbered(
        &mut self,
        cmd: &CommandNode,
        stdout: &[u8],
        stderr: &[u8],
    ) -> Result<bool, ExecuteError> {
        self.route_builtin_buffered_output_ordered(cmd, stdout, stderr, true)
    }

    /// The final ordered walk writes stdout, then stderr (rubash#3324:
    /// the old stderr-first swap encoded the #1134 model — diagnostics
    /// unbuffered while output flushes at builtin exit — but GNU
    /// line-buffers stdout, shell.c:1921-1922, so diagnostics
    /// interleave with output in production order; builtins with a
    /// cross-stream order route their ordered log through
    /// route_builtin_buffered_output_chunks instead).
    pub(in crate::executor) fn route_builtin_buffered_output_ordered(
        &mut self,
        cmd: &CommandNode,
        stdout: &[u8],
        stderr: &[u8],
        resolve_only_numbered: bool,
    ) -> Result<bool, ExecuteError> {
        self.last_builtin_write_failed.set(false);
        let mut state = self.command_output_fd_state();
        // This route serves builtins executing in the current shell, so a
        // move-close whose target was closed persists past the command
        // (GNU redir.c add_undo_redirect; rubash#1235).
        state.persist_move_closes = true;
        // Post-external routing only (see
        // route_builtin_buffered_output_resolve_only_numbered): the
        // numbered bindings were the child's real descriptors, so the
        // walk resolves them without re-opening (rubash#2368). The
        // same routes drain a FOREIGN child's bytes, so a closed
        // target discards instead of reporting the builtin sh_chkwrite
        // verdict (rubash#2378; see the field's doc).
        state.resolve_only_numbered = resolve_only_numbered;
        state.foreign_drain = resolve_only_numbered;
        // rubash#3991: the post-external drain stands in for the
        // foreign child's RX_ACTIVE walk — no undo saves exist in
        // it; the in-shell builtin route keeps the undoable walk.
        state.undoable_walk = !resolve_only_numbered;
        // A failed open in THIS route keeps its historical channel:
        // the error returns as ExecuteError::IoError and the top-level
        // handler renders/routes it (rubash#1844 keeps the walk's
        // per-element report for the pipeline consumers only).
        state.open_failure_via_error = true;
        if !self.apply_ordered_output_redirects(cmd, &mut state)? {
            // A persistent `exec >&N-` closes the shell fd without adding a
            // redirect to the current command. Buffered builtins still need
            // Bash's write diagnostic instead of silently dropping output.
            if !stdout.is_empty()
                && state
                    .fd_target(1)
                    .is_some_and(|target| *target == OutputTarget::Closed)
            {
                if state.foreign_drain {
                    // rubash#2378: the foreign child's write to the
                    // closed fd already failed inside the child; drop
                    // the drained bytes, route stderr on its own
                    // binding, and leave the child's status alone.
                    self.write_state_output_or_diagnostic(cmd, &state, 1, stdout)?;
                    self.write_state_output_or_diagnostic(cmd, &state, 2, stderr)?;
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
                self.write_state_output_or_diagnostic(cmd, &state, 1, stdout)?;
                self.write_state_output_or_diagnostic(cmd, &state, 2, stderr)?;
                return Ok(true);
            }
            if !stdout.is_empty()
                && matches!(state.fd_target(1), Some(OutputTarget::CoprocStdin(_)))
            {
                self.write_state_output_or_diagnostic(cmd, &state, 1, stdout)?;
                return Ok(true);
            }
            if !stderr.is_empty()
                && matches!(state.fd_target(2), Some(OutputTarget::CoprocStdin(_)))
            {
                self.write_state_output_or_diagnostic(cmd, &state, 2, stderr)?;
                return Ok(true);
            }
            return Ok(false);
        }
        if let Some((kind, message)) = state.first_open_error.borrow_mut().take() {
            return Err(ExecuteError::IoError(std::io::Error::new(kind, message)));
        }
        if state.redirect_failed {
            // rubash#1871: a failed redirection fails the command in
            // GNU (redir.c do_redirections error → the builtin never
            // runs, status 1). The walk already printed the diagnostic
            // and set exit_code, but wrappers whose dispatch assigns
            // the builtin's own return value afterwards (printf, pwd)
            // would overwrite it with the nominal status — fold the
            // failure into the same merge flag the sh_chkwrite flush
            // failure uses (take_builtin_write_failed) so those
            // wrappers return 1 too.
            self.last_builtin_write_failed.set(true);
            return Ok(true);
        }

        if !stdout.is_empty()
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
            // rubash#2378 (foreign drain): fall through to the ordered
            // writes below — write_state_output_or_diagnostic drops the
            // closed stream silently and still routes the other one.
        }
        // A closed fd 2 (rubash#699 R1.3) is not special-cased here: the
        // ordered walk below writes stdout, then re-visits fd 2 where the
        // Closed target drops the bytes silently and leaves the status
        // untouched. GNU builtins/common.c:320 sh_chkwrite folds only
        // stdout's ferror into the builtin status; builtin_error's failed
        // fd-2 write is lost.
        self.write_state_output_or_diagnostic(cmd, &state, 1, stdout)?;
        self.write_state_output_or_diagnostic(cmd, &state, 2, stderr)?;
        Ok(true)
    }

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

    /// Builtin wrappers that return their status (`Ok(status)` after a
    /// buffered write) must merge the write-failure flag the way GNU's
    /// `sh_chkwrite` folds a flush error into the builtin's return value
    /// (builtins/common.c:320-334). Returns and clears the flag.
    pub(in crate::executor) fn take_builtin_write_failed(&mut self) -> bool {
        self.last_builtin_write_failed.replace(false)
    }

    /// GNU execute_cmd.c execute_simple_command runs `expand_words`
    /// (execute_cmd.c:4617) BEFORE the command's own `do_redirections`
    /// (execute_builtin_or_function at execute_cmd.c:5606, or the forked-child
    /// path at execute_cmd.c:5522). A word-expansion diagnostic
    /// (`${x?word}`, bad substitution) therefore writes to fd 2 as bound by
    /// the *enclosing* context only — a `{ }`/`( )` compound redirect or the
    /// pipeline dup — never to the failing command's own `2>file`/`2>&1`.
    /// The fd state is seeded from the ambient fd table, which already
    /// carries those enclosing bindings.
    pub(in crate::executor) fn write_redirected_command_stderr(
        &mut self,
        cmd: &CommandNode,
        output: &[u8],
    ) -> Result<(), ExecuteError> {
        let _ = cmd;
        let state = self.command_output_fd_state();
        state.write_to_fd(self, 2, output)
    }
}

/// GNU builtins route their exit status through `sh_chkwrite`
/// (builtins/common.c:320), which reports `write error` and fails the
/// builtin when stdout is closed — but only on code paths that call it.
/// `help` with no topic operands returns `EXECUTION_SUCCESS` directly
/// (builtins/help.def:114-118: `if (list == 0) { ...; return
/// (EXECUTION_SUCCESS); }`), so `help >&-` is silent with status 0 while
/// `help topic >&-` reports the write error. Mirror that per-path split.
pub(super) fn builtin_output_write_is_unchecked(cmd: &CommandNode) -> bool {
    if cmd.words.first().map(String::as_str) != Some("help") {
        return false;
    }
    // After internal_getopt consumes `-dms` options, `list == 0' means no
    // topic operands remain (options themselves still count as args here,
    // so reject any word that is not a recognized option cluster).
    // internal_getopt stops at `--' or the first non-option word; only
    // `-dms' clusters optionally closed by a trailing `--' leave `list == 0'.
    let mut args = cmd.words[1..].iter();
    loop {
        match args.next() {
            None => return true,
            Some(word) if word == "--" => return args.next().is_none(),
            Some(word)
                if word.starts_with('-')
                    && word.len() > 1
                    && word[1..].chars().all(|ch| matches!(ch, 'd' | 'm' | 's')) =>
            {
                continue
            }
            _ => return false,
        }
    }
}

impl OutputFdState {
    pub(super) fn fd_target(&self, fd: u32) -> Option<&OutputTarget> {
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
    pub(super) fn open_flush_file(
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

    pub(super) fn write_to_fd(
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
                crate::fd::write_redirect_file_all(&file, output)?;
                Ok(())
            }
            OutputTarget::SharedFile(file) => {
                crate::fd::write_all(file.handle, output)?;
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

pub(super) fn is_broken_pipe_output_error(error: &ExecuteError) -> bool {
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
pub(super) fn is_closed_output_error(error: &ExecuteError) -> bool {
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
