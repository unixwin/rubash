use super::super::*;

impl Executor {
    /// rubash#395: the status a failed loop-control builtin (break 0 /
    /// continue 0 / break -1) parked for the innermost Break consumer; a
    /// normal `break n` unwinds with None (status 0).
    pub(in crate::executor) fn take_break_failure_status(&self) -> Option<i32> {
        self.break_failure_status.take()
    }

    /// rubash#2838: consume one level of the SIGTSTP loop-break count
    /// (GNU execute_cmd.c:3108/3277/3609/3840 post-body `if (breaking)
    /// { breaking--; break; }`). True when a level was consumed.
    pub(in crate::executor) fn consume_stopped_loop_breaking(&mut self) -> bool {
        if self.stopped_loop_breaking > 0 {
            self.stopped_loop_breaking -= 1;
            true
        } else {
            false
        }
    }

    /// rubash#2969: record a break/continue executed inside a DEBUG trap
    /// action as GNU's pending flag instead of unwinding (builtins/
    /// break.def:88 `breaking = newbreak`, :133 `continuing =
    /// newcont`). Assignment, not accumulation — a later action
    /// overwrites an earlier one, as in C.
    pub(in crate::executor) fn defer_loop_control(&mut self, kind: LoopControlKind, level: usize) {
        match kind {
            LoopControlKind::Break => self.shell_state.loop_breaking = level,
            LoopControlKind::Continue => self.shell_state.loop_continuing = level,
        }
    }

    /// rubash#2969: the execute_cmd.c:635-636 command-entry gate — while
    /// either pending flag stands, every command entered is skipped
    /// whole (it does not run, and the DEBUG trap does not fire for it).
    pub(in crate::executor) fn loop_control_pending(&self) -> bool {
        self.shell_state.loop_breaking > 0 || self.shell_state.loop_continuing > 0
    }

    /// rubash#2969: one loop driver consuming the pending flags after a
    /// body (GNU execute_cmd.c:3108-3118). A parked break failure status
    /// (a `break 0` in the trap action) becomes the loop's status, like
    /// the ExecuteError::Break consumer arms; a plain flag leaves the
    /// completed body's status standing, as GNU's
    /// last_command_exit_value does.
    pub(in crate::executor) fn consume_pending_loop_control(&mut self) -> LoopControlFlow {
        if self.shell_state.loop_breaking > 0 {
            self.shell_state.loop_breaking -= 1;
            if let Some(status) = self.take_break_failure_status() {
                self.exit_code = status;
            }
            return LoopControlFlow::BreakLoop;
        }
        if self.shell_state.loop_continuing > 0 {
            self.shell_state.loop_continuing -= 1;
            return if self.shell_state.loop_continuing > 0 {
                LoopControlFlow::BreakLoop
            } else {
                LoopControlFlow::NextIteration
            };
        }
        LoopControlFlow::None
    }

    /// rubash#2969: GNU execute_cmd.c:3819-3831 — a while/until whose
    /// test fails while a flag stands decrements each flag once, so the
    /// level banked against this loop does not leak into the enclosing
    /// list (no driver would ever consume it there; the command-entry
    /// gate would skip the next command forever).
    pub(in crate::executor) fn drain_pending_loop_control(&mut self) {
        if self.shell_state.loop_breaking > 0 {
            self.shell_state.loop_breaking -= 1;
        }
        if self.shell_state.loop_continuing > 0 {
            self.shell_state.loop_continuing -= 1;
        }
    }

    /// rubash#2969: a non-loop-control unwind crossing a loop frame
    /// abandons every frame it crosses (GNU's jump targets discard the
    /// whole construct), so flags banked against those frames must not
    /// survive into the enclosing list.
    pub(in crate::executor) fn clear_pending_loop_control(&mut self) {
        self.shell_state.loop_breaking = 0;
        self.shell_state.loop_continuing = 0;
    }

    pub(in crate::executor) fn execute_return(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        let args = &cmd.words[1..];
        let mut stderr = Vec::new();
        // GNU builtins/return.def: CHECK_HELPOPT (builtins/common.h:29)
        // inspects the RAW first word before get_exitstat's `--` skip:
        // `return --help` prints the long help to stdout and the builtin
        // RETURNS EX_USAGE (258 > EX_SHERRBASE) WITHOUT unwinding — a
        // function/source body continues after it in default mode, and in
        // POSIX non-interactive mode the special-builtin channel converts
        // the failure at this frame (execute_cmd.c:4886-4888,
        // :1004-1017). RC audit phase-1 finding ④ / errors10: pre-fix
        // this fell into the status-word path below and misreported
        // `--help` as a numeric-argument error (and unwound).
        if args.first().map(String::as_str) == Some("--help") {
            let mut stdout = Vec::new();
            crate::builtins::help::print_builtin_help("return", &mut stdout)?;
            self.write_buffered_builtin_output(cmd, &stdout, &[])?;
            self.exit_code = 2;
            self.special_builtin_failed.set(true);
            return Ok(());
        }
        // GNU builtins/common.c get_exitstat: ISOPTION(word, '-') skips a
        // leading `--` before the status word — `return -- N` returns N
        // (rubash#1379). Stage-2 ④ Phase 3: the status word is judged
        // through Diag::numeric_arg on the head slice (the `--` plus
        // the word), and validity is judged BEFORE the no_args
        // surplus tail (rubash#2956) — the old code checked the
        // operand count first, so `return x y` misreported
        // too-many-arguments.
        let start = usize::from(args.first().map(String::as_str) == Some("--"));
        let Some(row) = super::builtin_table::builtin_table_row("return") else {
            self.exit_code = 1;
            return Ok(());
        };
        let mut diag = super::builtin_diag::Diag::new(row, &mut stderr);
        let mut numeric_failed = false;
        let mut status_word: Option<i64> = None;
        if args.len() > start {
            // GNU get_exitstat parses via general.c:248 valid_number
            // (intmax_t): whitespace-padded numerics are legal
            // (rubash#1339); out-of-range rejected (rubash#1403).
            match diag.numeric_arg(&args[..=start], super::builtin_diag::NumericFatal::Soft) {
                Some(value) => status_word = Some(value),
                None => {
                    numeric_failed = true;
                    // GNU builtins/return.def:57-69: get_exitstat's
                    // failure is EX_USAGE (258 > EX_SHERRBASE), so the
                    // builtin's completion marks special_builtin_failed
                    // (execute_cmd.c:4886-4888). return_builtin's own
                    // posix guard hands the raw code back for the
                    // conversion when the command is not
                    // command-prefixed; rubash's gate in
                    // execute_materialized_command performs the same
                    // conversion when this Return unwind lands at the
                    // enclosing call/source frame, and the
                    // `command'-builtin wrapper clears the mark for
                    // `command return ...' (execute_cmd.c:4657-4666).
                    // RC audit phase-1 finding ④ / errors10.
                    self.special_builtin_failed.set(true);
                }
            }
        }
        // GNU return.def: more than one operand is `return: too many
        // arguments` — the no_args class (builtins/common.c), exactly
        // like `exit 1 2`: set_exit_status(EX_BADUSAGE) then
        // jump_to_top_level(DISCARD). Oracle-verified against GNU 5.3:
        // the function/source unwinds AND the rest of the current
        // command list is abandoned (the caller's same-line commands
        // never run; an `if` whose condition dies this way takes the
        // whole line with it), while the NEXT line runs with $?=2. At
        // top level it reports this message — not the can-only-`return'
        // one. Ride the same evalerror vehicle as exit-too-many
        // (rubash#705 machinery, rubash#1213). Only a VALID head
        // reaches it: an invalid head already reported above.
        if !numeric_failed && args.len() > start + 1 {
            diag.report(super::builtin_diag::DiagKind::TooManyArgs);
            diag.flush_with(|| self.diagnostic_prolog());
            self.write_buffered_builtin_output(cmd, &[], &stderr)?;
            self.exit_code = 2;
            self.raise_evalerror_abort();
            self.evalerror_exit_toomany_pending.set(true);
            return Ok(());
        }
        let status = if numeric_failed {
            2
        } else if let Some(value) = status_word {
            crate::builtins::exit::normalize_status(value)
        } else {
            // A bare return inside a running signal trap action gets the
            // pre-trap $? only when it terminates the trap action itself
            // (posix interp 1602); a return in a function called by the
            // action uses the current $? (trap9.sub: handler's return sees
            // setexit's 111, not the pre-trap status).
            let action_depth = self
                .shell_state
                .env_vars
                .get("__RUBASH_SIGNAL_TRAP_DEPTH")
                .and_then(|value| value.parse::<usize>().ok());
            let in_trap_action = action_depth == Some(self.shell_state.function_depth);
            if in_trap_action {
                self.shell_state
                    .env_vars
                    .get("__RUBASH_SIGNAL_TRAP_STATUS")
                    .and_then(|value| value.parse::<i32>().ok())
                    .unwrap_or(self.exit_code)
            } else {
                self.exit_code
            }
        };

        // The numeric diagnostic (if any) is pending in the Diag;
        // render it into the stderr buffer before any arm below
        // ships that buffer.
        diag.flush_with(|| self.diagnostic_prolog());
        let in_function = self.shell_state.function_depth > 0;
        let in_source = self
            .shell_state
            .env_vars
            .get("__RUBASH_IN_SOURCE")
            .map(String::as_str)
            == Some("1");
        if numeric_failed {
            // GNU builtins/return.def:62-65: on an invalid numeric
            // argument in a non-interactive POSIX shell (and not under
            // the `command' builtin), return_builtin RETURNS EX_USAGE
            // instead of longjmping the return_catch — "the
            // return_catch targets aren't set up to deal with
            // EXITSHELL, so we just jump_to_top_level directly". That
            // raw return precedes the return_catch check, so it fires
            // in EVERY context: inside a function/source the completion
            // machinery owns the outcome from there (below), and at the
            // top level it suppresses the can-only-`return' report
            // entirely — GNU prints only the numeric diagnostic there
            // (rubash#2127; in default mode both lines print, pinned by
            // the fall-through to the bottom arm).
            // execute_simple_command marks special_builtin_failed
            // (execute_cmd.c:4888) and the return command's own frame
            // exits the shell when the context is untested
            // (execute_cmd.c:1004-1017); in a tested context
            // (ignore_return / invert) the builtin simply fails with
            // status 2 and the body RUNS ON — no unwind at all (oracle:
            // `f(){ return abcde; echo INFUNC; }; f || echo OR' prints
            // INFUNC under -o posix). Mirror both arms here: the
            // dispatch gate cannot adjudicate this builtin, because its
            // completion is an unwind (the gate passes Return through)
            // and a function call's fast path
            // (execute_function_command_invocation) has no gate.
            // RC audit phase-1 finding ④ / errors10.
            if self.posix_mode_enabled()
                && self.command_builtin_depth == 0
                && !self.invocation_interactive()
            {
                self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                self.exit_code = 2;
                if self.errexit_is_active() {
                    return Err(ExecuteError::ExitCode(2));
                }
                return Ok(());
            }
        }
        if in_function || in_source {
            self.write_buffered_builtin_output(cmd, &[], &stderr)?;
            return Err(ExecuteError::Return(status));
        }

        diag.free(format_args!(
            "can only `return' from a function or sourced script"
        ));
        diag.flush_with(|| self.diagnostic_prolog());
        self.write_buffered_builtin_output(cmd, &[], &stderr)?;
        self.exit_code = 2;
        // GNU return.def:74 returns EX_USAGE (258 > EX_SHERRBASE=256), so
        // execute_cmd.c:4888 sets special_builtin_failed for `return` (a
        // POSIX special builtin). In POSIX non-interactive mode this causes
        // the shell to exit (execute_cmd.c:1004-1017).
        self.special_builtin_failed.set(true);
        Ok(())
    }
}
