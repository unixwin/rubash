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

mod output_fd_state;
pub(super) use output_fd_state::{is_broken_pipe_output_error, is_closed_output_error};
mod chunks;
