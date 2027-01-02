mod return_and_pending;

use super::*;

fn parse_fast_positive_loop_count(word: &str) -> Option<usize> {
    let bytes = word.as_bytes();
    if bytes.is_empty() || bytes.len() > 18 {
        return None;
    }
    let mut acc: usize = 0;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc.checked_mul(10)?.checked_add(usize::from(b - b'0'))?;
    }
    (acc > 0).then_some(acc)
}

impl Executor {
    pub(in crate::executor) fn execute_pwd(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        // Zero-allocation fast path for bare `pwd` in default logical mode when
        // the cached logical cwd matches the physical session cwd verbatim.
        let fast_tcwd = (!cfg!(windows)
            && cmd.words.len() == 1
            && !self.shell_state.env_vars.shell_option_enabled("physical")
            && !self.shell_state.env_vars.shell_option_enabled("posix")
            && !self
                .shell_state
                .env_vars
                .contains_key("__RUBASH_SHELL_ROOT")
            && !self.shell_state.env_vars.contains_key("RUBASH_ROOT"))
        .then_some(self.shell_state.logical_cwd.as_deref())
        .flatten()
        .filter(|t| {
            !t.is_empty()
                && !t.contains('\\')
                && !t.starts_with("//")
                && self.shell_state.cwd.to_str() == Some(*t)
        });
        if let Some(tcwd) = fast_tcwd {
            let bytes = tcwd.as_bytes();
            let mut stack_buf = [0u8; 256];
            if bytes.len() < stack_buf.len() {
                stack_buf[..bytes.len()].copy_from_slice(bytes);
                stack_buf[bytes.len()] = b'\n';
                self.write_buffered_builtin_output(cmd, &stack_buf[..bytes.len() + 1], &[])?;
            } else {
                let mut owned = Vec::with_capacity(bytes.len() + 1);
                owned.extend_from_slice(bytes);
                owned.push(b'\n');
                self.write_buffered_builtin_output(cmd, &owned, &[])?;
            }
            if self.take_builtin_write_failed() {
                return Ok(1);
            }
            return Ok(0);
        }
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let status = self.execute_pwd_with_io(&cmd.words[1..], &mut stdout, &mut stderr)?;
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        // GNU pwd.def returns sh_chkwrite(EXECUTION_SUCCESS): a failed
        // flush (closed fd) turns the builtin's status into failure.
        if self.take_builtin_write_failed() {
            return Ok(1);
        }
        Ok(status)
    }

    pub(in crate::executor) fn execute_pwd_with_io<W, E>(
        &mut self,
        args: &[String],
        stdout: &mut W,
        stderr: &mut E,
    ) -> io::Result<i32>
    where
        W: Write,
        E: Write,
    {
        // GNU builtins/cd.def pwd_builtin prints
        // the_current_working_directory — the shell's own logical cwd
        // (builtins/common.c:589) — never the raw $PWD variable: a
        // bare assignment to $PWD desynchronizes the variable and the
        // logical value stands (rubash#2143, rubash#2797). The session
        // carries that value in ShellState::logical_cwd, maintained by
        // the cd family and the startup adoption; the builtin receives
        // it here and adjudicates every mode itself (including the
        // Windows bridge state, whose cd branch maintains the same
        // field). The old $PWD-verbatim echo fast path is gone: it
        // printed the variable's non-canonical spelling, which is
        // exactly the #2797 divergence.
        let outcome = crate::builtins::pwd::execute_with_env_and_io(
            args.iter().map(String::as_str),
            &self.shell_state.env_vars,
            &self.shell_state.cwd,
            self.shell_state.logical_cwd.as_deref(),
            stdout,
            stderr,
        )?;
        if outcome.physical_resolution_failed {
            // rubash#3349: GNU builtins/cd.def:183-191 resetpwd — a
            // failed physical resolution frees
            // the_current_working_directory and leaves it NULL. The
            // session's logical cache is poisoned, not merely stale:
            // clear it so the next default / -L face re-derives
            // through the getcwd gate (and fails the same way) instead
            // of printing the stale value. The poison rides the Clone
            // fork boundary (shell/state.rs:204), so a subshell's
            // failure poisons only the clone, never the parent.
            self.shell_state.logical_cwd = None;
        }
        Ok(outcome.status)
    }

    pub(in crate::executor) fn execute_loop_control(
        &mut self,
        cmd: &CommandNode,
        kind: LoopControlKind,
    ) -> Result<(), ExecuteError> {
        // Fast path for in-loop `break`/`continue` with no argument or a plain
        // positive decimal count when no DEBUG trap action is active: skips
        // `BUILTIN_TABLE` lookup, `Diag`, and `numeric_arg` setup.
        let own_loop_depth = self.shell_state.loop_depth;
        if own_loop_depth > 0 && !self.debug_action_running {
            let fast_level = match cmd.words.len() {
                1 => Some(1usize),
                2 => parse_fast_positive_loop_count(&cmd.words[1]),
                _ => None,
            };
            if let Some(level) = fast_level {
                let level = level.min(own_loop_depth + self.shell_state.inherited_loop_depth);
                self.exit_code = 0;
                return match kind {
                    LoopControlKind::Break => Err(ExecuteError::Break(level)),
                    LoopControlKind::Continue => Err(ExecuteError::Continue(level)),
                };
            }
        }
        // GNU builtins/common.h:29-36 CHECK_HELPOPT (break.def /
        // continue.def run it first): the RAW first word `--help`
        // prints the long help to stdout and the builtin RETURNS
        // EX_USAGE (258 > EX_SHERRBASE) — before check_loop_level, so
        // there is no "only meaningful" diagnostic outside a loop, and
        // without setting `breaking`/`continuing`, so a loop body runs
        // on after it. Mirrors execute_return's --help face
        // (rubash#2128, the #1229 family's residual face).
        if cmd.words.get(1).map(String::as_str) == Some("--help") {
            let mut stdout = Vec::new();
            crate::builtins::help::print_builtin_help(kind.name(), &mut stdout)?;
            self.write_buffered_builtin_output(cmd, &stdout, &[])?;
            self.exit_code = 2;
            self.special_builtin_failed.set(true);
            return Ok(());
        }
        let mut stderr = Vec::new();
        let Some(row) = super::builtin_table::builtin_table_row(kind.name()) else {
            self.exit_code = 1;
            return Ok(());
        };
        let mut diag = super::builtin_diag::Diag::new(row, &mut stderr);
        // GNU loop_level as seen by this executor: loops executing HERE
        // (loop_depth) plus the depth a fork boundary carried in
        // (inherited_loop_depth — command substitution bodies and simple
        // pipeline/async elements inherit it, rubash#1064/#1065).
        let own_loop_depth = self.shell_state.loop_depth;
        let total_loop_depth = own_loop_depth + self.shell_state.inherited_loop_depth;
        if total_loop_depth == 0 {
            // GNU break.def check_loop_level (BREAK_COMPLAINS): the
            // out-of-loop diagnostic is suppressed in posix mode; the status
            // stays zero either way (func5.sub posix testfunc `break`).
            if !self.posix_mode_enabled() {
                diag.free(format_args!(
                    "only meaningful in a `for', `while', or `until' loop"
                ));
                diag.flush_with(|| self.diagnostic_prolog());
            }
            self.write_buffered_builtin_output(cmd, &[], &stderr)?;
            // Bash emits the diagnostic but leaves the command status at zero
            // when an out-of-loop break/continue is followed by another
            // command in the same list.
            self.exit_code = 0;
            return Ok(());
        }

        // Stage-2 ④ Phase 3: the count goes through Diag::numeric_arg
        // (builtins/common.c:488-520 get_numeric_arg (list,
        // interactive ? 2 : 1)) on the head slice — validity before
        // the no_args surplus tail (rubash#2956), and the surplus
        // before break.def's own range check (sh_erange (word,
        // "loop count"), builtins/break.def:80-91). The unwind
        // class of each failure is the caller's (the arms below),
        // so the parse is Soft and its outcome is reified here.
        enum LoopParse {
            Level(usize),
            TooMany,
            OutOfRange,
            NotNumeric,
        }
        let words = &cmd.words[1..];
        let start = usize::from(words.first().map(String::as_str) == Some("--"));
        let parsed = if words.len() > start {
            match diag.numeric_arg(&words[..=start], super::builtin_diag::NumericFatal::Soft) {
                None => LoopParse::NotNumeric,
                Some(_) if words.len() > start + 1 => {
                    diag.report(super::builtin_diag::DiagKind::TooManyArgs);
                    LoopParse::TooMany
                }
                Some(value) if value <= 0 => {
                    diag.error(super::builtin_diag::DiagKind::Erange(
                        Some(words[start].clone()),
                        "loop count".to_string(),
                    ));
                    LoopParse::OutOfRange
                }
                Some(value) => LoopParse::Level(value as usize),
            }
        } else {
            // No count word (or a bare `--`): get_numeric_arg's
            // default count, 1.
            LoopParse::Level(1)
        };
        match parsed {
            LoopParse::Level(level) => {
                let level = level.min(total_loop_depth);
                // GNU break.def/continue.def return EXECUTION_SUCCESS for an
                // in-range count — the builtin has no user-visible status of
                // its own. Establish that status before unwinding (rubash#702):
                // the loop's CONDITION status is still in self.exit_code here
                // (it ran with errexit suppressed and nothing replaced it), and
                // the dispatcher's post-command errexit / ERR-trap gate reads
                // self.exit_code — so an `until` whose condition failed would
                // otherwise attribute that failure to a body whose first
                // command is `break`/`continue` (or a group starting with one).
                // `until false; do break; done` must leave $? = 0, and
                // `until (exit 7); do break; done` must not leak the 7.
                self.exit_code = 0;
                if self.debug_action_running && own_loop_depth > 0 {
                    // rubash#2969: inside a DEBUG trap action the builtin
                    // must not unwind — the firing site is not this loop's
                    // frame (a for head's frame is not even entered when
                    // its trap fires). GNU only ASSIGNS the pending flag
                    // (builtins/break.def:88 `breaking = newbreak`,
                    // :133 `continuing = newcont`); the command-entry
                    // gate (execute_cmd.c:635-636) skips the commands
                    // still to run and the loop driver consumes one
                    // level after the body (execute_cmd.c:3108-3118).
                    // Fork-boundary executors (own depth 0) keep the
                    // ExitCode arm below: their list end IS their flag
                    // consumption, and no live frame here could receive
                    // an unwind either.
                    self.defer_loop_control(kind, level);
                    return Ok(());
                }
                if own_loop_depth == 0 {
                    // Fork-boundary child (comsub body / simple pipeline or
                    // async element): GNU's `breaking`/`continuing` unwind
                    // only the child's own parse_and_execute list — the
                    // clone has no live loop frames to receive a Break, so
                    // end this executor's command list with the builtin's
                    // success status. The boundary caller maps ExitCode to
                    // the element/substitution status and the parent shell
                    // (and its loop) carries on unaffected (rubash#1064,
                    // rubash#1065).
                    return Err(ExecuteError::ExitCode(0));
                }
                match kind {
                    LoopControlKind::Break => Err(ExecuteError::Break(level)),
                    LoopControlKind::Continue => Err(ExecuteError::Continue(level)),
                }
            }
            LoopParse::TooMany => {
                diag.flush_with(|| self.diagnostic_prolog());
                self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                // GNU builtins/break.def:73 (continue.def:118): a VALID
                // numeric count goes to get_numeric_arg, whose tail calls
                // no_args (list->next, 0) (builtins/common.c:511) for the
                // extra operands. no_args (common.c:139-155) with fatal=0
                // is NEVER the EXITPROG channel: builtin_error +
                // top_level_cleanup + set_exit_status (EX_BADUSAGE) +
                // jump_to_top_level (DISCARD) in every mode — the current
                // command list (the enclosing loop, and the whole -c/eval
                // string via the cleanup) is abandoned with status 2 and
                // the reader continues at the next list. Only the
                // NON-numeric branch (common.c:497-510, fatal=1
                // non-interactive) takes EXITPROG — see the NotNumeric
                // arm below. Ride the same evalerror vehicle as
                // exit/return too-many (rubash#705/#1213): status 2 lands
                // at the reader, whose -c catch maps the class to
                // ExitCode(1) (shell.c:1477) (rubash#1519).
                self.exit_code = 2;
                self.raise_evalerror_abort();
                self.evalerror_exit_toomany_pending.set(true);
                Ok(())
            }
            LoopParse::OutOfRange => {
                diag.flush_with(|| self.diagnostic_prolog());
                self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                // GNU break.def:80-91 / continue.def:120-131: even when the
                // count is out of range, `breaking`/`continuing` is set to
                // loop_level — the loop STILL unwinds — and the builtin
                // returns EXECUTION_FAILURE, so the loop's exit status is 1
                // (rubash#395: the Break unwind resets exit_code at every
                // loop boundary; the failure status rides the Cell to the
                // innermost consumer arm). For `continue 0`,
                // `continuing = loop_level` with a count of 0 effectively
                // breaks the loop (the rest of the body is skipped and the
                // loop does not advance to the next iteration), so both
                // cases return Break.
                self.break_failure_status.set(Some(1));
                self.exit_code = 1;
                if self.debug_action_running && own_loop_depth > 0 {
                    // rubash#2969: GNU break.def:88 still assigns
                    // `breaking = loop_level` on the range failure; the
                    // parked failure status above rides to the consuming
                    // loop driver (consume_pending_loop_control), exactly
                    // as it rides ExecuteError::Break today.
                    self.defer_loop_control(LoopControlKind::Break, total_loop_depth);
                    return Ok(());
                }
                if own_loop_depth == 0 {
                    // Fork-boundary child: `breaking = loop_level` ends the
                    // child's list with the builtin's failure status (1).
                    return Err(ExecuteError::ExitCode(1));
                }
                let level = self.shell_state.loop_depth;
                Err(ExecuteError::Break(level))
            }
            LoopParse::NotNumeric => {
                diag.flush_with(|| self.diagnostic_prolog());
                self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                // GNU break.def:76 get_numeric_arg(list, interactive ? 2 : 1)
                // (builtins/common.c:488-510): a non-numeric count reports
                // sh_neednumarg and NEVER RETURNS — non-interactive fatal=1
                // is set_exit_status(EX_BADUSAGE=2) + jump_to_top_level
                // (EXITPROG): the whole shell exits 2 (verified WSL GNU
                // 5.3.0: a script dies at the first `break 2x`, rc 2);
                // interactive fatal=2 is DISCARD — the current command list
                // is abandoned and the reader continues. The status must
                // also be PARKED: the POSIX completion channel reads
                // self.exit_code rather than the error value, so without
                // the park a POSIX-mode script (or -c string) unwound
                // correctly but exited with the stale code (rubash#2127).
                self.exit_code = 2;
                if self.invocation_interactive() {
                    return Err(ExecuteError::ExpansionFailure(2));
                }
                Err(ExecuteError::ExitCode(2))
            }
        }
    }
}
