use super::super::*;
use super::is_expansion_inert_literal_word;

impl Executor {
    /// True when the command carrying a failing heredoc would dispatch to
    /// a builtin or function (main-shell redirects, execute_cmd.c:5606)
    /// rather than a forked external child (execute_cmd.c:5884+).
    pub(in crate::executor) fn heredoc_error_command_runs_in_main_shell(
        &mut self,
        cmd: &CommandNode,
    ) -> bool {
        // rubash#3429: a compound command's redirections run in the main
        // shell (GNU execute_cmd.c:854 compound prologue,
        // RX_ACTIVE|RX_UNDOABLE — cm_arith/cm_cond/cm_case/cm_while/
        // cm_until/cm_if/cm_for/cm_group share it, :479-495) — but the
        // node's synthetic words name no builtin (`((` for an arithmetic
        // command; no words at all for a brace group), so the word-based
        // classification below reads them as a forked-child (external)
        // target and contains the fatal jump: the walker has already
        // reported the diagnostic and set status 1, yet the script keeps
        // running (`set -u; (( x = 1 )) > $nope` prints the line and
        // continues). A backgrounded (`&`) or pipelined stage still
        // forks first (execute_cmd.c:2837 / the pipeline children), so
        // those keep the child containment; `!` does not exempt it
        // (GNU aborts). A command inside a subshell keeps the main-shell
        // reading: the Err unwinds to the subshell boundary, which folds
        // it into the subshell's status (compound_exec.rs, the
        // body_result match) — the parent continues, as GNU does.
        if command_is_shell_control_structure(cmd)
            && cmd.function_command.is_none()
            && cmd.subshell_command.is_none()
            && !cmd.background
            && cmd.background_command.is_none()
            && cmd.pipe.is_none()
            && cmd.pipeline_command.is_none()
        {
            return true;
        }
        // A NULL command (`> $nope`, no words) applies its redirections in
        // the main shell (execute_cmd.c execute_null_command runs
        // do_redirections directly) — the fatal jump is not contained
        // (rubash#535: GNU `set -u; > $nope` ends the script) — unless a
        // redirect forces the null command's fork (fd-0 target or a
        // {fd} varassign; see null_command_redirects_force_fork).
        let Some(first) = cmd.words.first() else {
            return !Self::null_command_redirects_force_fork(cmd);
        };
        // Expansion of the first word can run substitutions with side
        // effects; only classify the literal-word forms where expansion is
        // inert.
        if first.contains('$') || first.contains('`') {
            return false;
        }
        // rubash#2681: classification follows the EFFECTIVE command
        // word — `command cat` forks (its heredoc error is contained,
        // the script continues) while `command :` and `command -v cat`
        // run the `command` builtin itself in the shell. Only the
        // effective word is expanded, and only when it is inert, for
        // the same reason as the first word above.
        let Some(effective) = Self::effective_command_word(&cmd.words) else {
            return !Self::null_command_redirects_force_fork(cmd);
        };
        if effective.contains('$') || effective.contains('`') {
            return false;
        }
        // Redir fast lane: this classifier runs twice per redirected
        // simple command (fd_var_walk_undoable in the funnel and in
        // execute_materialized_command), and the full expand_word of the
        // command word cost ~3.4k instructions per call for `:` (callgrind,
        // master 335bd269), ~6.8k per command. A word made
        // only of characters that no expansion stage touches (no quote,
        // escape, tilde, brace, glob, extglob, parameter, command or
        // arithmetic syntax, and none of the executor's in-band carrier
        // bytes, which are all control characters or non-ASCII) expands
        // to itself — GNU's expand_word_internal copies such characters
        // through unchanged (subst.c:11949 default arm; a literal IFS
        // character there is CTLESC-quoted, never split) and no later
        // stage (brace, tilde, split, glob, quote removal) matches them.
        let expanded = if is_expansion_inert_literal_word(effective) {
            debug_assert_eq!(
                self.expand_word(effective),
                effective,
                "expansion-inert literal word must expand to itself"
            );
            effective.to_string()
        } else {
            self.expand_word(effective)
        };
        // routes_as_builtin already covers the pure builtin table on both
        // platforms (lookup_paths.rs) — testing is_shell_builtin_name
        // separately is a subsumed disjunct (#813 item 4). The shared
        // resolver additionally honors `enable -n` (a disabled builtin
        // dispatches to disk, so its failure is contained).
        self.command_word_runs_in_current_shell(&expanded)
    }

    /// Latched expansion-error flags, checked after word expansion and
    /// again after the stdin-body pre-expansion (GNU do_redirections
    /// order). A fatal word-expansion arithmetic failure in a bare command
    /// (e.g. bare `$((1/0))` with no other words) abandons the rest of the
    /// current command list (GNU Bash 5.2.37 evidence).
    pub(in crate::executor) fn abort_on_expansion_errors(&mut self) -> Result<(), ExecuteError> {
        if self.shell_state.arithmetic_expansion_error.get() {
            self.shell_state.arithmetic_expansion_error.set(false);
            let was_fatal = self.shell_state.arithmetic_fatal_error.replace(false);
            let nounset = self.shell_state.arithmetic_nounset_error.replace(false);
            if nounset {
                // GNU expr.c:1208-1216 expr_streval: interactive_shell
                // takes `jump_to_top_level (DISCARD)` — the command is
                // abandoned with status 1 and the session keeps reading;
                // the FORCE_EOF branch below is noninteractive only.
                if self.expansion_error_is_interactive_discard() {
                    self.note_unit_expansion_error_discard();
                    self.exit_code = 1;
                    // rubash#439: expansion error, not a failed command.
                    self.command_expansion_failed.set(true);
                    return Err(ExecuteError::ExpansionFailure(1));
                }
                // GNU expr.c:1190-1216 expr_streval: an unbound variable
                // under `set -u` set_exit_status(EXECUTION_FAILURE) and
                // raises FORCE_EOF, terminating the noninteractive shell.
                // This mirrors the plain-parameter nounset path
                // (command_prepare.rs), which also exits the script; other
                // arithmetic evaluation errors keep the nonfatal
                // ExpansionFailure line-skip semantics (GNU probe d2:
                // `echo $((1/0)); echo after` still prints "after").
                // The FORCE_EOF status is context-owned: 127 only at the
                // `-c` top-level catch (shell.c:1471); a `( ... )` subshell
                // child contains the jump at execute_cmd.c:1811 and exits
                // 1 (niubash#163).
                let code = self.expansion_fatal_status();
                self.exit_code = code;
                return Err(ExecuteError::ExitCode(code));
            }
            // GNU subst.c:10881-10888: an expok==0 result from $((...)) word
            // expansion is expand_wdesc_fatal when posixly_correct &&
            // !interactive_shell, which subst.c:4296 turns into
            // exp_jump_to_top_level(FORCE_EOF). shell.c:1471 run_one_command
            // maps FORCE_EOF to status 127 for `-c`; eval.c:104-109
            // (reader_loop) sets EOF_Reached so a script-mode shell exits
            // with last_command_exit_value (EXECUTION_FAILURE=1). A subshell
            // child re-arms top_level (execute_cmd.c:1811) and contains the
            // jump to 1 (niubash#163), so the status is owned by
            // expansion_fatal_status.
            if self.posix_mode_enabled() && !self.invocation_interactive() {
                let code = self.expansion_fatal_status();
                self.exit_code = code;
                return Err(ExecuteError::ExitCode(code));
            }
            if was_fatal {
                self.exit_code = 1;
                // rubash#439: expansion error, not a failed command — no
                // ERR trap.
                self.command_expansion_failed.set(true);
                // rubash#1518: the arithmetic evalerror class — the
                // reader's errexit promotion skips it (GNU expr.c
                // evalerror is a pure DISCARD jump in every context).
                self.evalerror_arith_pending.set(true);
                return Err(ExecuteError::ExpansionFailure(1));
            }
            self.exit_code = 1;
        }

        // GNU subst.c:10277-10288: a `bad substitution` raised while
        // expanding a word (including a nested `${}` inside a pattern or
        // alternate word that was actually evaluated) is an
        // expand_word_error — DISCARD for ordinary noninteractive shells,
        // FORCE_EOF when posixly_correct. shell.c:1471 maps FORCE_EOF to
        // 127 under `-c`; eval.c:104-109 ends script input so the shell
        // exits with last_command_exit_value (EXECUTION_FAILURE=1). A
        // subshell child contains the jump at execute_cmd.c:1811 and exits
        // 1 (niubash#163), so expansion_fatal_status owns the mapping.
        // subst.c:10285-10286 gates the fatal arm on the compat level:
        // `if (shell_compatibility_level <= 43) return
        // &expand_wdesc_error;` — at compat31..43 a POSIX-mode bad
        // substitution is the plain error class (command fails with 1,
        // the script continues) even in POSIX mode (audit B4-F08).
        // rubash#1109: the extract_dollar_brace_string no-closing-brace
        // verdict is DISCARD in every mode (see no_closing_brace_verdict).
        if self.no_closing_brace_failure.replace(false) {
            self.exit_code = 1;
            self.command_expansion_failed.set(true);
            return Err(ExecuteError::ExpansionFailure(1));
        }
        if self.shell_state.parameter_bad_substitution.replace(false) {
            // rubash#3499: consuming the verdict spends the print
            // budget with it, so the next command reports its own
            // failure.
            self.shell_state.bad_substitution_reported.set(false);
            // rubash#3969: the brace-product backquote class is
            // discard-only in GNU (see the marker in shell/state.rs) —
            // the FORCE_EOF arm below belongs to the `${...}` class
            // alone.
            let discard_only = self
                .shell_state
                .bad_substitution_discard_only
                .replace(false);
            if !discard_only
                && self.posix_mode_enabled()
                && !self.invocation_interactive()
                && crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) > 43
            {
                let code = self.expansion_fatal_status();
                self.exit_code = code;
                return Err(ExecuteError::ExitCode(code));
            }
            self.exit_code = 1;
            // rubash#439: expansion error, not a failed command — no ERR trap.
            self.command_expansion_failed.set(true);
            return Err(ExecuteError::ExpansionFailure(1));
        }

        // GNU subst.c: a failing `${var:=word}`/`${var=word}` assignment is an
        // expand_word_error; noninteractive shells jump to top level with
        // DISCARD, abandoning the current command list while the script
        // continues.
        if self.parameter_assignment_failure.replace(false) {
            let prev_status = self.parameter_assignment_failure_prev_status.take();
            // rubash#1542: the readonly diagnostic printed from inside
            // bind_variable (variables.c err_readonly -> error.c
            // report_error), and report_error exit_shells on the spot
            // when exit_immediately_on_error is live — with the status
            // from BEFORE the bind (EXECUTION_FAILURE when it was 0),
            // never reaching the EX_BADUSAGE write or the DISCARD. The
            // check reads the DYNAMIC flag: errexit-exempt positions
            // (|| / && elements, `!`, if conditions, function bodies
            // called there) do NOT clear exit_immediately_on_error, so
            // they all die (GNU 5.3.20 probes: exit = prev $? in every
            // such position). The frames that DO clear it are the
            // eval/source CMD_IGNORE_RETURN frame (execute_cmd.c:
            // 5004-5016; rubash#1563 models it as errexit_ignore_frame,
            // read through exit_immediately_on_error) and the comsub
            // child (subst.c:7356-7359, whose option table rubash clears
            // the same way, so errexit_enabled is false there unless
            // inherit_errexit).
            if self.exit_immediately_on_error() {
                let code = self.param_assign_discard_status(2, prev_status.unwrap_or(0));
                self.exit_code = code;
                // rubash#439: expansion error, not a failed command — no
                // ERR trap (report_error exits before any trap site).
                self.command_expansion_failed.set(true);
                return Err(ExecuteError::ExitCode(code));
            }
            // GNU reports expansion failures with EX_BADUSAGE (2), matching
            // `${var?msg}` / bad-substitution status, not the builtin-failure
            // status 1. The pre-set 2 travels with the DISCARD: the catch
            // that receives it (reader, `( )` region, parse_and_execute)
            // decides the final status — folding here at the raise site
            // would hide the 2 from an intervening preserving catch
            // (rubash#1563: `( : ${v:=x} )` inside a comsub body keeps 2).
            self.exit_code = 2;
            // rubash#439: expansion error, not a failed command — no ERR trap.
            self.command_expansion_failed.set(true);
            return Err(ExecuteError::ExpansionFailure(2));
        }
        Ok(())
    }
}
