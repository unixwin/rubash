use super::*;

impl Executor {
    pub(in crate::executor) fn execute_if_command_with_redirects(
        &mut self,
        cmd: &CommandNode,
        if_command: &IfCommand,
    ) -> Result<(), ExecuteError> {
        // RESTRICTED_SHELL (#804): the compound's redirects apply before
        // the body runs, so the refusal must land before any clone, splice
        // or target creation — GNU leaves no file behind and never runs
        // the body.
        if compound_command_has_redirects(cmd) {
            if let Some(message) = self.restricted_compound_redirect_error(cmd)? {
                self.write_default_stderr(&message)?;
                self.exit_code = 1;
                return Ok(());
            }
        }
        if self.if_command_needs_alias_scan(if_command) {
            let flat = flatten_if_command_for_alias_scan(cmd, if_command);
            crate::builtins::source::execute_simple_if(self, &flat, 0)?;
            return Ok(());
        }

        // rubash#619: GNU execute_cmd.c execute_if_command walks the stored
        // condition/branch tree by POINTER and applies redirections only when
        // the statement carries them. With no redirect/procsub fields on `cmd`
        // the clone of the ~40-field CommandNode plus the deep clone of
        // if_command (condition/then/elif/else CommandNode trees) and the
        // guaranteed no-op redirect application are pure per-execution
        // overhead (measured: `if :; then :; fi` +10.9us/op vs GNU 1.3us/op).
        if !compound_command_has_redirects(cmd) {
            return self.execute_if_command(if_command);
        }

        // rubash#3454: `if ... fi > $nope` under `set -u` — GNU's
        // do_redirections (execute_cmd.c:854) fails the target expansion
        // with `name: unbound variable` and aborts the script; the
        // prologue arms expand with no nounset gate, so report before
        // any procsub materialization or create side effect and unwind
        // as ExitCode(1), the same fatal the brace gate returns.
        if self.compound_redirect_nounset_fatal(cmd)? {
            return Err(ExecuteError::ExitCode(1));
        }

        // rubash#2246: GNU walks the stored tree by pointer and binds
        // the redirects once at entry (execute_cmd.c:854-883). The
        // deep clones this wrapper used to take — cmd.clone() plus
        // if_command.clone() — existed only to feed mutations: the
        // procsub materialization (gated on a `>(` mirror target, the
        // compound_redirect_needs_procsub_rewrite whitelist) and the
        // per-leaf splice, which prepare_compound_output_redirects now
        // replaces with the entry side effects alone (the fd-table
        // binding in with_command_input_redirects does the rest).
        // Without a `>(` target both clones are skipped and the
        // original tree executes as-is.
        let mut redirect_owned;
        let group_outputs;
        let redirect_cmd: &CommandNode =
            if crate::executor::pipeline_exec::compound_redirect_needs_procsub_rewrite(cmd) {
                redirect_owned = cmd.clone();
                group_outputs =
                    self.materialize_compound_output_process_substitutions(&mut redirect_owned)?;
                &redirect_owned
            } else {
                group_outputs = Vec::new();
                cmd
            };
        // rubash#846 (GNU execute_cmd.c:854-883): a prepare-stage
        // IoError is the if's OWN redirect failure — mark it for the
        // `!` flip sites. Body-stage errors flow through unmarked and
        // flip normally.
        let result = match self.prepare_compound_output_redirects(redirect_cmd) {
            Err(error) => {
                if matches!(error, ExecuteError::IoError(_)) {
                    self.note_compound_redirect_failure();
                }
                Err(error)
            }
            // rubash#1867: numbered heredoc/herestring staging wraps
            // every compound executor (GNU do_redirections binds them
            // for the compound's lifetime) — the loop wrap is the
            // template; if/case/for/select carried no staging at all.
            Ok(()) => self.with_loop_fd_heredocs(cmd, |executor| {
                executor.with_command_input_redirects(cmd, |executor| {
                    executor.execute_if_command(if_command)
                })
            }),
        };
        let status = self.exit_code;
        let finish_result = self.finish_compound_output_process_substitutions(group_outputs);
        self.exit_code = status;
        result?;
        finish_result?;
        self.exit_code = status;
        Ok(())
    }

    pub(in crate::executor) fn execute_loop_command_with_redirects(
        &mut self,
        cmd: &CommandNode,
        loop_command: &LoopCommand,
    ) -> Result<(), ExecuteError> {
        // RESTRICTED_SHELL (#804): refuse before any splice or creation.
        if compound_command_has_redirects(cmd) {
            if let Some(message) = self.restricted_compound_redirect_error(cmd)? {
                self.write_default_stderr(&message)?;
                self.exit_code = 1;
                return Ok(());
            }
        }
        // rubash#3454: same `set -u` unbound-target gate as `if` —
        // `while/until ... done > $nope` aborts in GNU's compound
        // do_redirections before any expansion side effect.
        if self.compound_redirect_nounset_fatal(cmd)? {
            return Err(ExecuteError::ExitCode(1));
        }
        // rubash#2246: same borrow conversion as the if wrapper —
        // cmd.clone() + loop_command.clone() existed only for the
        // procsub materialization (gated on a `>(` mirror target) and
        // the per-leaf splice (replaced by
        // prepare_compound_output_redirects + the entry fd binding).
        let mut redirect_owned;
        let group_outputs;
        let redirect_cmd: &CommandNode =
            if crate::executor::pipeline_exec::compound_redirect_needs_procsub_rewrite(cmd) {
                redirect_owned = cmd.clone();
                group_outputs =
                    self.materialize_compound_output_process_substitutions(&mut redirect_owned)?;
                &redirect_owned
            } else {
                group_outputs = Vec::new();
                cmd
            };
        // rubash#846 (GNU execute_cmd.c:854-883): a prepare-stage
        // IoError is the loop's OWN redirect failure — mark it for the
        // `!` flip sites. Body-stage errors flow through unmarked and
        // flip normally.
        let result = match self.prepare_compound_output_redirects(redirect_cmd) {
            Err(error) => {
                if matches!(error, ExecuteError::IoError(_)) {
                    self.note_compound_redirect_failure();
                }
                Err(error)
            }
            Ok(()) => self.with_loop_fd_heredocs(cmd, |executor| {
                executor.with_command_input_redirects(cmd, |executor| {
                    executor.execute_loop_command(loop_command)
                })
            }),
        };
        let status = self.exit_code;
        let finish_result = self.finish_compound_output_process_substitutions(group_outputs);
        self.exit_code = status;
        result?;
        finish_result?;
        self.exit_code = status;
        Ok(())
    }

    fn execute_loop_command(&mut self, loop_command: &LoopCommand) -> Result<(), ExecuteError> {
        let mut ran_body = false;
        let mut last_body_status = 0;
        // rubash#395: a break consumed by THIS loop ends it with the break
        // builtin's own status (GNU break.def: EXECUTION_FAILURE for an
        // out-of-range count); the tail normalization below must not
        // clobber it with last_body_status.
        let mut ended_by_break = false;
        // GNU execute_while_or_until (execute_cmd.c:3801+) walks BOTH the
        // condition and the body by POINTER — the COMMAND lists make_cmd.c
        // allocated once at parse are re-walked per iteration, never copied.
        // The clones this port paid once per loop (condition Vec clone plus
        // the body's normalize rewrite) reduce to: no clone for the
        // condition, and a body copy only when normalize_inline_compound_
        // commands would actually rewrite something. Its ONLY rewrite arm
        // (inline_arithmetic_for_command, builtins/source/flow.rs) requires a
        // command whose first word is literally `for`; a body with no such
        // word normalizes to itself, so the stored slice executes as-is.
        let body_needs_normalize = loop_command
            .body
            .iter()
            .any(|command| command.words.first().map(String::as_str) == Some("for"));
        let body_owned = body_needs_normalize.then(|| {
            crate::builtins::source::normalize_inline_compound_commands(loop_command.body.clone())
        });
        let body: &[CommandNode] = body_owned.as_deref().unwrap_or(&loop_command.body);

        // Canonical-counter fast forward (rubash#3232): for a provably
        // deterministic `while` counter loop, advance the counter directly
        // to its final successful test. The ordinary loop below then runs
        // that final body and the failing test unchanged, preserving the
        // exact visible end-state while skipping only iterations no user
        // code could observe. Doubt leaves the state untouched.
        self.try_fast_forward_while_counter(loop_command, body);

        loop {
            // GNU execute_cmd.c:3801 (execute_while_or_until) increments
            // loop_level before the first test evaluation, so `break` /
            // `continue` anywhere in the loop CONDITION are in-loop
            // (modernish bin/modernish:866 `while case $# in (0) break;;`).
            self.shell_state.loop_depth += 1;
            let condition_result = self.with_errexit_suppressed(|executor| {
                executor.execute_ast_inner(&loop_command.condition)
            });
            self.shell_state.loop_depth -= 1;
            match condition_result {
                Ok(()) => {}
                // GNU break-in-test: execute_cmd.c:635 makes the body a
                // no-op (returns last status, which `break` set to 0), then
                // the post-body `if (breaking) { breaking--; break; }` at
                // execute_cmd.c:3840 exits this loop. A level > 1 break
                // propagates one level outward.
                Err(ExecuteError::Break(level)) if level <= 1 => {
                    self.exit_code = self.take_break_failure_status().unwrap_or(0);
                    ended_by_break = true;
                    break;
                }
                Err(ExecuteError::Break(level)) => return Err(ExecuteError::Break(level - 1)),
                // GNU continue-in-test: post-body check at
                // execute_cmd.c:3846 decrements `continuing`; with 1 left
                // over it does not break, so the loop skips the body for
                // this iteration and re-evaluates the test.
                Err(ExecuteError::Continue(level)) if level <= 1 => {
                    self.exit_code = 0;
                    continue;
                }
                Err(ExecuteError::Continue(level)) => {
                    return Err(ExecuteError::Continue(level - 1));
                }
                Err(error) => {
                    // rubash#2969: frame abandoned; drop banked flags.
                    self.clear_pending_loop_control();
                    return Err(error);
                }
            }
            self.run_pending_signal_traps()?;
            let condition_matched = self.exit_code == 0;
            if condition_matched == loop_command.until {
                // rubash#2969: GNU execute_cmd.c:3819-3831 — the
                // test-side exit also decrements each pending DEBUG-trap
                // flag once, so a level banked against this loop (the
                // test's own trap action set it) does not leak into the
                // enclosing list.
                self.drain_pending_loop_control();
                // rubash#2838: GNU execute_cmd.c:3819-3831
                // execute_while_or_until — a stop in the test set
                // `breaking`; the test-side exit consumes one level so
                // the count does not leak to an enclosing loop.
                self.consume_stopped_loop_breaking();
                break;
            }

            ran_body = true;
            self.shell_state.loop_depth += 1;
            let result = self.execute_ast_inner(body);
            self.shell_state.loop_depth -= 1;
            // GNU execute_cmd.c:3838 REAP() (execute_while_or_until):
            // dead jobs — and, via cleanup_dead_jobs -> coproc_reap,
            // dead coprocs (rubash#2053) — are silently reaped after
            // every while/until body in a non-interactive or
            // non-job-control shell. The alias-reparse path had this
            // call (alias_loops.rs); the AST path missed it, so a
            // coproc that died during a while loop kept its variables
            // for the whole loop.
            self.reap_dead_jobs_after_loop_body();
            self.run_pending_signal_traps()?;
            match result {
                Ok(()) => {
                    last_body_status = self.exit_code;
                }
                Err(ExecuteError::Break(level)) if level <= 1 => {
                    self.exit_code = self.take_break_failure_status().unwrap_or(0);
                    ended_by_break = true;
                    break;
                }
                Err(ExecuteError::Break(level)) => return Err(ExecuteError::Break(level - 1)),
                Err(ExecuteError::Continue(level)) if level <= 1 => {
                    self.exit_code = 0;
                    continue;
                }
                Err(ExecuteError::Continue(level)) => {
                    return Err(ExecuteError::Continue(level - 1));
                }
                Err(error) => {
                    // rubash#2969: frame abandoned; drop banked flags.
                    self.clear_pending_loop_control();
                    return Err(error);
                }
            }
            // rubash#2969: GNU execute_cmd.c:3840-3850 — consume one
            // pending DEBUG-trap flag level after the body: a break
            // ends the loop (ended_by_break keeps the status the
            // consumer settled, like the Break arm above); a continue
            // re-tests, or — with levels remaining — ends this loop
            // with the flag standing for the outer driver.
            match self.consume_pending_loop_control() {
                LoopControlFlow::BreakLoop => {
                    ended_by_break = true;
                    break;
                }
                LoopControlFlow::NextIteration => continue,
                LoopControlFlow::None => {}
            }
            // rubash#2838: GNU execute_cmd.c:3840-3843
            // execute_while_or_until — a SIGTSTP stop in the body set
            // `breaking`; consume one level and abandon the loop. The
            // tail below keeps last_body_status (148 for the stopped
            // job): GNU returns the body status.
            if self.consume_stopped_loop_breaking() {
                break;
            }
        }

        if !ran_body {
            self.exit_code = 0;
        } else if !ended_by_break {
            // GNU execute_cmd.c execute_while_or_until returns body_status
            // unconditionally — the loop's status is the last body command's,
            // not the final condition test's (rubash#1358: `until` exiting
            // on a true condition must still report the body's status).
            self.exit_code = last_body_status;
        }
        Ok(())
    }

    pub(in crate::executor) fn with_loop_fd_heredocs<T, F>(
        &mut self,
        cmd: &CommandNode,
        f: F,
    ) -> Result<T, ExecuteError>
    where
        F: FnOnce(&mut Executor) -> Result<T, ExecuteError>,
    {
        let saved_fd_inputs = self.bind_numbered_heredoc_redirects(cmd, true)?;
        let result = f(self);
        self.restore_numbered_heredoc_redirects(saved_fd_inputs);
        result
    }

    /// The binding half of with_loop_fd_heredocs, split out so a caller
    /// whose body is not a single closure — the in-process script child
    /// (execute_direct_shell_script), whose run spans its whole
    /// save/swap/restore bracket — can bind the same set and restore it
    /// at its own boundary. Returns the shadowed fd-table entries for
    /// restore_numbered_heredoc_redirects. `include_stdin` false skips
    /// an explicit fd-0 heredoc: that face's fd 0 is served by its
    /// command-input scope, exactly like open_compound_numbered_input_
    /// redirects leaves fd-0 file inputs to the fd-0 binder.
    pub(in crate::executor) fn bind_numbered_heredoc_redirects(
        &mut self,
        cmd: &CommandNode,
        include_stdin: bool,
    ) -> Result<Vec<(u32, Option<crate::executor::fd_table::FdEntry>)>, ExecuteError> {
        let mut saved_fd_inputs = Vec::new();
        for redirect in &cmd.heredoc_redirects {
            let Some(fd) = redirect.fd else {
                continue;
            };
            if fd == 0 && !include_stdin {
                continue;
            }
            if redirect.body.is_none() && redirect.body_carrier.is_none() {
                continue;
            }
            // One canonical expansion for every staged numbered
            // heredoc/herestring (expand_heredoc_redirect_text): the
            // typed carrier wins (a Preexpanded body was already
            // expanded at the do_redirections point and must not expand
            // again), a here-string's storage word decodes/expands and
            // gains its trailing newline. Feeding the raw stored body
            // to the heredoc expansion leaked the storage prefix into
            // the stream and lost the last line (rubash#1867).
            let body = self.expand_heredoc_redirect_text(redirect);
            // rubash#3706: the saved entry duplicates the displaced
            // descriptor (FdTable::saved_entry) — a plain clone shares
            // the descriptor the heredoc bind's open_input retires, so
            // the restore would replay a dead entry. A dup failure
            // unwinds the heredocs this call already bound (GNU
            // undo_partial_redirects, execute_cmd.c:855) before the
            // error propagates — the caller never sees a half-bound
            // list.
            let saved = match self.fd_table.saved_entry(fd) {
                Ok(saved) => saved,
                Err(error) => {
                    self.restore_numbered_heredoc_redirects(std::mem::take(&mut saved_fd_inputs));
                    return Err(ExecuteError::IoError(error));
                }
            };
            saved_fd_inputs.push((fd, saved));
            self.fd_table
                .open_input(fd, FdReadEndpoint::text(&body), true);
        }
        Ok(saved_fd_inputs)
    }

    /// The restore half of bind_numbered_heredoc_redirects: each bound
    /// slot returns to the entry it shadowed (or to unbound) in reverse
    /// (LIFO) order so repeated heredocs on the same fd unwind cleanly back
    /// to the caller's original binding.
    pub(in crate::executor) fn restore_numbered_heredoc_redirects(
        &mut self,
        saved_fd_inputs: Vec<(u32, Option<crate::executor::fd_table::FdEntry>)>,
    ) {
        for (fd, old_entry) in saved_fd_inputs.into_iter().rev() {
            match old_entry {
                Some(entry) => {
                    self.fd_table.entries.insert(fd, entry);
                }
                None => {
                    self.fd_table.entries.remove(&fd);
                }
            }
        }
    }

    fn if_command_needs_alias_scan(&self, if_command: &IfCommand) -> bool {
        if !self.alias_expansion_enabled() {
            return false;
        }

        if self.commands_contain_alias_if_control(&if_command.then_body) {
            return true;
        }
        if if_command.elif_branches.iter().any(|branch| {
            self.commands_contain_alias_if_control(&branch.condition)
                || self.commands_contain_alias_if_control(&branch.body)
        }) {
            return true;
        }
        if let Some(body) = &if_command.else_body {
            return self.commands_contain_alias_if_control(body);
        }
        false
    }

    fn commands_contain_alias_if_control(&self, commands: &[CommandNode]) -> bool {
        // rubash#661: GNU parse.y alias_expand_token passes words through
        // untouched when the alias table is empty (and words from the
        // grouped alias-stream driver are already expanded, so executor
        // expansion is the identity there too) — the raw first word IS the
        // expanded first word. Skip the per-command words.to_vec() plus the
        // per-word table probes of expand_aliases in that case.
        if self.aliases_inactive() || self.alias_streamed() {
            return commands.iter().any(|command| {
                matches!(
                    command.words.first().map(String::as_str),
                    Some("if" | "then" | "elif" | "else" | "fi")
                )
            });
        }
        commands.iter().any(|command| {
            let words = self.expand_aliases(&command.words);
            matches!(
                words.first().map(String::as_str),
                Some("if" | "then" | "elif" | "else" | "fi")
            )
        })
    }

    fn execute_if_command(&mut self, if_command: &IfCommand) -> Result<(), ExecuteError> {
        // GNU 5.3.20 (rubash#1240/#1253): a word-expansion failure in
        // an if/elif condition abandons the whole enclosing list
        // (neither branch runs, and the commands after the `fi` on the
        // same line are discarded) — if_condition_matches propagates
        // the failure instead of selecting the else branch.
        let matched = match self.if_condition_matches(&if_command.condition)? {
            Some(matched) => matched,
            None => return Ok(()),
        };
        if matched {
            // GNU execute_if_command (execute_cmd.c:5200 family) walks the
            // branch body by POINTER; the normalize pass only rewrites
            // lexer-collapsed `for ((...))` words (first word `for`), so a
            // body without one executes the stored slice without the clone.
            return self.execute_if_branch_body(&if_command.then_body);
        }

        for branch in &if_command.elif_branches {
            let matched = match self.if_condition_matches(&branch.condition)? {
                Some(matched) => matched,
                None => return Ok(()),
            };
            if matched {
                return self.execute_if_branch_body(&branch.body);
            }
        }

        if let Some(body) = &if_command.else_body {
            return self.execute_if_branch_body(body);
        }

        self.exit_code = 0;
        Ok(())
    }

    /// GNU runs if/elif/else bodies by POINTER (execute_cmd.c:5200+; no
    /// compound executor copies its body). The stored slice executes
    /// directly unless the inline-arithmetic-for normalize pass would
    /// rewrite it (its only arm needs a `for` first word — see
    /// normalize_inline_compound_commands, builtins/source/flow.rs).
    fn execute_if_branch_body(&mut self, body: &[CommandNode]) -> Result<(), ExecuteError> {
        if body
            .iter()
            .any(|command| command.words.first().map(String::as_str) == Some("for"))
        {
            let normalized =
                crate::builtins::source::normalize_inline_compound_commands(body.to_vec());
            return self.execute_ast_inner(&normalized);
        }
        self.execute_ast_inner(body)
    }

    /// Returns `Some(true)` when the condition held, `Some(false)` when
    /// it did not. A fatal word-expansion failure in the condition is
    /// NOT absorbed into a branch decision: it propagates as
    /// ExecuteError::ExpansionFailure so the enclosing list is discarded
    /// (GNU jump_to_top_level (DISCARD); rubash#1240/#1253).
    fn if_condition_matches(
        &mut self,
        condition: &[CommandNode],
    ) -> Result<Option<bool>, ExecuteError> {
        // GNU evaluates the condition list by pointer (execute_cmd.c:5200
        // execute_if_command -> execute_command on the stored COMMAND); the
        // slice entry re-walks the stored nodes without the Vec clone.
        // rubash#661: a side-effect-free condition exits 0 with no
        // expansion work, so it can neither fail (the only reader of the
        // compound-condition marking) nor trip errexit (the only reader of
        // the suppression). Run it unmarked; GNU's execute_if_command
        // (execute_cmd.c:3862) pays no equivalent state traffic for a
        // trivial condition either.
        // A shadowing function or alias makes `:`/`true` execute user code
        // that can fail (a `true()` returning nonzero under `set -e` must
        // keep the slow path's errexit suppression). Gate it here.
        let condition_word_unshadowed = matches!(condition, [command]
            if command.words.len() == 1
                && !self.shell_state.functions.contains_key(command.words[0].as_str())
                && !self.shell_state.aliases.contains_key(command.words[0].as_str()));
        let result = if condition_word_unshadowed && if_condition_is_side_effect_free(condition) {
            self.execute_ast_inner(condition)
        } else {
            let saved_condition = self.inside_compound_condition.replace(true);
            let result =
                self.with_errexit_suppressed(|executor| executor.execute_ast_inner(condition));
            self.inside_compound_condition.set(saved_condition);
            result
        };
        match result {
            Err(ExecuteError::ExpansionFailure(code)) => {
                self.exit_code = code;
                // GNU expr.c evalerror -> shell.c jump_to_top_level
                // (DISCARD): a fatal expansion failure in a condition
                // discards the whole enclosing list, not just the if
                // command (rubash#1240/#1253, GNU 5.3.20: `if [ $((1/0))
                // -eq 1 ]; then ...; fi; echo after` prints neither
                // branch and never reaches `after`). Keep the error
                // unwinding; the reader-level loop applies the discard.
                Err(ExecuteError::ExpansionFailure(code))
            }
            other => {
                other?;
                Ok(Some(self.exit_code == 0))
            }
        }
    }
}

#[cfg(test)]
mod arith_counter_fast_loop_tests {
    //! Contract for the canonical-counter fast driver
    //! (`try_enter_arith_counter_fast_loop` / `run_arith_counter_fast_loop`):
    //! whitelisted shapes must admit and evaluate exactly like the slow
    //! loop, and every doubt shape must fall through to it. The differential
    //! test below runs each script twice — once fast, once forced slow via
    //! an undelivered WINCH trap that installs an action (so the trap gate
    //! disqualifies) without changing any other semantics — and compares
    //! the full observable end-state.
    use super::for_body_is_bare_colon;
    use crate::executor::arithmetic::{arith_counter_loop_shapes, ArithCounterLoop};
    use crate::executor::Executor;

    fn for_body(script: &str) -> Vec<crate::parser::CommandNode> {
        let tokens = crate::lexer::tokenize(script);
        let ast = crate::parser::parse(&tokens);
        ast.commands
            .first()
            .and_then(|cmd| cmd.for_command.as_ref())
            .map(|for_command| for_command.body.clone())
            .unwrap_or_else(|| panic!("no for body in {script:?}"))
    }

    #[test]
    fn counter_shapes_admit_canonical() {
        assert_eq!(
            arith_counter_loop_shapes("i=0", "i<200000", "i++"),
            Some(ArithCounterLoop {
                var: "i".to_string(),
                init: 0,
                bound: 200000,
            })
        );
        // Whitespace around the tokens still parses to the same counter.
        assert_eq!(
            arith_counter_loop_shapes("i = 0", "i < 200000", "i ++"),
            Some(ArithCounterLoop {
                var: "i".to_string(),
                init: 0,
                bound: 200000,
            })
        );
    }

    #[test]
    fn counter_shapes_reject_doubt() {
        // Empty sections, other operators, other updates, name mismatches,
        // signed/octal/huge bounds, dynamic names: all slow.
        for (init, test, update) in [
            ("", "i<3", "i++"),
            ("i=0", "", "i++"),
            ("i=0", "i<3", ""),
            ("i=0", "i<=3", "i++"),
            ("i=0", "i==3", "i++"),
            ("i=0", "i!=3", "i++"),
            ("i=0", "i>3", "i++"),
            ("i=0", "i<3", "i--"),
            ("i=0", "i<3", "++i"),
            ("i=0", "i<3", "i+=1"),
            ("i=0", "i<3", "i=i+1"),
            ("i=0", "i<3", "i=3"),
            ("j=0", "i<3", "i++"),
            ("i=0", "i<3", "j++"),
            ("i=0", "i<N", "i++"),
            ("i=+0", "i<3", "i++"),
            ("i=-1", "i<3", "i++"),
            ("i=00", "i<3", "i++"),
            ("i=0", "i<007", "i++"),
            ("i=0", "i<99999999999999999999999", "i++"),
            ("i=99999999999999999999999", "i<3", "i++"),
            ("RANDOM=0", "RANDOM<3", "RANDOM++"),
            ("i=0", "i<3", "RANDOM++"),
            ("i=0", "i++", "i++"),
            ("i<3", "i<3", "i++"),
        ] {
            assert!(
                arith_counter_loop_shapes(init, test, update).is_none(),
                "admitted doubt ({init:?}, {test:?}, {update:?})"
            );
        }
    }

    #[test]
    fn bare_colon_body_admission() {
        assert!(for_body_is_bare_colon(&for_body("for ((i=0;i<3;i++)); do :; done")).is_some());
        for script in [
            "for ((i=0;i<3;i++)); do : x; done",
            "for ((i=0;i<3;i++)); do :>f; done",
            "for ((i=0;i<3;i++)); do true; done",
            "for ((i=0;i<3;i++)); do :; :; done",
            "for ((i=0;i<3;i++)); do ((x++)); done",
            "for ((i=0;i<3;i++)); do ! :; done",
            "for ((i=0;i<3;i++)); do : & done",
        ] {
            assert!(
                for_body_is_bare_colon(&for_body(script)).is_none(),
                "admitted non-trivial body {script:?}"
            );
        }
    }

    /// Observable end-state compared field-for-field between the fast loop
    /// and the same loop forced slow.
    fn run_and_snapshot(script: &str) -> (i32, Vec<(String, String)>) {
        let tokens = crate::lexer::tokenize(script);
        let ast = crate::parser::parse(&tokens);
        let mut executor = Executor::new();
        executor.execute_ast(&ast).ok();
        let code = executor.last_exit_code();
        let mut watched = [
            "i",
            "_",
            "__RUBASH_CURRENT_LINE",
            "__RUBASH_CMD_START_LINE",
            "__RUBASH_LAST_COMMAND",
            "__RUBASH_CURRENT_COMMAND",
        ];
        watched.sort();
        let mut snapshot = Vec::new();
        for key in watched {
            snapshot.push((
                key.to_string(),
                executor.get_env(key).unwrap_or("<unset>").to_string(),
            ));
        }
        // The arithmetic write log must drain on both paths.
        assert!(
            crate::executor::arithmetic::arith_write_log_is_empty(),
            "write log pending after {script:?}"
        );
        (code, snapshot)
    }

    #[test]
    fn fast_and_slow_loops_agree() {
        // (script body, expected final `i`)
        for (body, expected_i) in [
            ("for ((i=0;i<0;i++)); do :; done", "0"),
            ("for ((i=0;i<1;i++)); do :; done", "1"),
            ("for ((i=0;i<50;i++)); do :; done", "50"),
            ("for ((i = 0; i < 50; i ++)); do :; done", "50"),
            ("i=999; for ((i=0;i<50;i++)); do :; done", "50"),
            ("for ((i=7;i<60;i++)); do :; done", "60"),
        ] {
            // A `: PIVOT` prefix pins `_` identically on both arms: the
            // slow-forcing `trap` command below would otherwise bind its own
            // last word (`WINCH`) and skew the comparison.
            let fast_script = format!(": PIVOT; {body}");
            let (fast_code, fast_state) = run_and_snapshot(&fast_script);
            // An installed-but-undelivered WINCH action disqualifies the
            // fast loop via the trap gate without changing any semantics.
            let slow_script = format!("trap 'true' WINCH; : PIVOT; {body}");
            let (slow_code, slow_state) = run_and_snapshot(&slow_script);
            assert_eq!(fast_code, slow_code, "exit of {body:?}");
            assert_eq!(fast_state, slow_state, "state of {body:?}");
            assert_eq!(fast_code, 0, "loop must end 0: {body:?}");
            let final_i = fast_state
                .iter()
                .find(|(key, _)| key == "i")
                .map(|(_, value)| value.as_str());
            assert_eq!(final_i, Some(expected_i), "final i of {body:?}");
        }
    }

    fn parsed_loop(script: &str) -> crate::parser::LoopCommand {
        let tokens = crate::lexer::tokenize(script);
        let ast = crate::parser::parse(&tokens);
        ast.commands
            .iter()
            .find_map(|cmd| cmd.loop_command.as_ref())
            .map(|loop_command| (**loop_command).clone())
            .unwrap_or_else(|| panic!("no while loop in {script:?}"))
    }

    #[test]
    fn while_counter_shapes_admit_canonical_forms() {
        for (script, inclusive, bound) in [
            ("while (( i < 50 )); do ((i++)); done", false, 50),
            ("while (( i <= 50 )); do ((i++)); done", true, 50),
            ("while [[ $i -lt 50 ]]; do i=$((i+1)); done", false, 50),
            ("while [[ i -le 50 ]]; do i=$((i + 1)); done", true, 50),
            ("while [ $i -lt 50 ]; do :; i=$((i+1)); done", false, 50),
            ("while [ \"$i\" -lt 50 ]; do :; i=$((i+1)); done", false, 50),
            ("while [ $i -le 50 ]; do :; i=$((i+1)); done", true, 50),
            ("while test $i -lt 50; do i=$((i+1)); done", false, 50),
            ("while (( i < n )); do ((i++)); done", false, 50),
            ("while [[ $i -lt $n ]]; do i=$((i+1)); done", false, 50),
            ("while [[ i -le n ]]; do i=$((i+1)); done", true, 50),
            ("while [ $i -lt $n ]; do :; i=$((i+1)); done", false, 50),
            ("until (( i >= 50 )); do ((i++)); done", false, 50),
            ("until (( i > 50 )); do ((i++)); done", true, 50),
            ("until [[ $i -ge 50 ]]; do i=$((i+1)); done", false, 50),
            ("until [[ i -gt 50 ]]; do i=$((i + 1)); done", true, 50),
            ("until [ $i -ge 50 ]; do :; i=$((i+1)); done", false, 50),
            ("until [ \"$i\" -gt 50 ]; do :; i=$((i+1)); done", true, 50),
            ("until test $i -ge 50; do i=$((i+1)); done", false, 50),
            ("until (( i >= n )); do ((i++)); done", false, 50),
            ("until [[ $i -ge $n ]]; do i=$((i+1)); done", false, 50),
            ("until [ $i -gt $n ]; do :; i=$((i+1)); done", true, 50),
        ] {
            let loop_command = parsed_loop(script);
            let mut executor = Executor::new();
            executor.set_env("i", "0");
            executor.set_env("n", "50");
            let shape = executor
                .while_counter_fast_shape(&loop_command, &loop_command.body)
                .unwrap_or_else(|| panic!("canonical while shape rejected: {script:?}"));
            assert_eq!(shape.var, "i");
            assert_eq!(shape.initial, 0);
            assert_eq!(
                shape.final_prebody,
                bound - i64::from(!inclusive),
                "{script:?}"
            );
        }
    }

    #[test]
    fn while_counter_shapes_reject_doubt() {
        for script in [
            // Other operators, non-canonical constants and updates.
            "while (( i < 050 )); do ((i++)); done",
            "while (( i != 50 )); do ((i++)); done",
            "while (( i < n )); do ((i++)); done",
            "until (( i < 50 )); do ((i++)); done",
            "while (( i < 50 )); do ((i+=1)); done",
            "while (( i < 50 )); do ((j++)); done",
            // Anything beyond bare `:` plus exactly one counter increment.
            "while [ $i -lt 50 ]; do i=$((i+1)); i=$((i+1)); done",
            "while [ $i -lt 50 ]; do echo x; i=$((i+1)); done",
            "while [ $i -lt 50 ]; do break; i=$((i+1)); done",
            "while [ $i -lt 50 ]; do : x; i=$((i+1)); done",
            "while [ $i -lt 50 ]; do :; done",
            // Redirections/wrappers keep the full command machinery live.
            "while [ $i -lt 50 ] 2>/dev/null; do i=$((i+1)); done",
            "while [ $i -lt 50 ]; do i=$((i+1)) >/dev/null; done",
            "while ! [ $i -lt 50 ]; do i=$((i+1)); done",
        ] {
            let loop_command = parsed_loop(script);
            let mut executor = Executor::new();
            executor.set_env("i", "0");
            assert!(
                executor
                    .while_counter_fast_shape(&loop_command, &loop_command.body)
                    .is_none(),
                "admitted doubt {script:?}"
            );
        }
    }

    #[test]
    fn while_fast_and_slow_loops_agree() {
        for (body, expected_i) in [
            ("i=0; while (( i < 50 )); do ((i++)); done", "50"),
            ("i=1; while (( i <= 50 )); do ((i++)); done", "51"),
            ("i=0; while [[ $i -lt 50 ]]; do i=$((i+1)); done", "50"),
            ("i=0; while [[ $i -le 50 ]]; do :; i=$((i+1)); done", "51"),
            ("i=0; while [ $i -lt 50 ]; do :; i=$((i+1)); done", "50"),
            ("i=0; while [ \"$i\" -lt 50 ]; do :; i=$((i+1)); done", "50"),
            ("i=1; while [ $i -le 50 ]; do :; i=$((i+1)); done", "51"),
            ("i=0; while test $i -lt 50; do i=$((i+1)); done", "50"),
            ("i=0; n=50; while (( i < n )); do ((i++)); done", "50"),
            (
                "i=0; n=50; while [[ $i -lt $n ]]; do i=$((i+1)); done",
                "50",
            ),
            (
                "i=0; n=50; while [ $i -lt $n ]; do :; i=$((i+1)); done",
                "50",
            ),
            ("i=0; until (( i >= 50 )); do ((i++)); done", "50"),
            ("i=1; until (( i > 50 )); do ((i++)); done", "51"),
            ("i=0; until [[ $i -ge 50 ]]; do i=$((i+1)); done", "50"),
            ("i=0; until [[ $i -gt 50 ]]; do :; i=$((i+1)); done", "51"),
            ("i=0; until [ $i -ge 50 ]; do :; i=$((i+1)); done", "50"),
            ("i=1; until [ $i -gt 50 ]; do :; i=$((i+1)); done", "51"),
            ("i=0; until test $i -ge 50; do i=$((i+1)); done", "50"),
            ("i=0; n=50; until (( i >= n )); do ((i++)); done", "50"),
            ("i=60; until (( i >= 50 )); do ((i++)); done", "60"),
            ("i=49; until (( i >= 50 )); do ((i++)); done", "50"),
            ("i=-5; until (( i >= 5 )); do ((i++)); done", "5"),
            (
                "IFS=0; i=1; n=50; until [ \"$i\" -ge $n ]; do i=$((i+1)); done",
                "5",
            ),
            ("IFS=0; i=1; until [ $i -ge 50 ]; do i=$((i+1)); done", "51"),
            (
                "IFS=0; i=1; n=50; until [ \"$i\" -ge \"$n\" ]; do i=$((i+1)); done",
                "50",
            ),
            ("i=0; : 50; until (( i >= _ )); do i=$((i+1)); done", "1"),
            ("i=0; : 50; while (( i < _ )); do i=$((i+1)); done", "1"),
        ] {
            let fast_script = format!(": PIVOT; {body}");
            let (fast_code, fast_state) = run_and_snapshot(&fast_script);
            let slow_script = format!("trap 'true' WINCH; : PIVOT; {body}");
            let (slow_code, slow_state) = run_and_snapshot(&slow_script);
            assert_eq!(fast_code, slow_code, "exit of {body:?}");
            assert_eq!(fast_state, slow_state, "state of {body:?}");
            let final_i = fast_state
                .iter()
                .find(|(key, _)| key == "i")
                .map(|(_, value)| value.as_str());
            assert_eq!(final_i, Some(expected_i), "final i of {body:?}");
        }
    }

    #[test]
    fn while_counter_rejects_bind_hook_variables() {
        for var in [
            "BASH_COMPAT",
            "GLOBIGNORE",
            "OPTIND",
            "PATH",
            "POSIXLY_CORRECT",
        ] {
            let script = format!("until (( {var} >= 56 )); do {var}=$(({var}+1)); done");
            let loop_command = parsed_loop(&script);
            let mut executor = Executor::new();
            executor.set_env(var, "53");
            assert!(
                executor
                    .while_counter_fast_shape(&loop_command, &loop_command.body)
                    .is_none(),
                "bind-hook variable {var} must stay on the slow path"
            );
        }

        let script = "err=$({ BASH_COMPAT=53; until (( BASH_COMPAT >= 56 )); do BASH_COMPAT=$((BASH_COMPAT+1)); done; } 2>&1)";
        let tokens = crate::lexer::tokenize(script);
        let ast = crate::parser::parse(&tokens);
        let mut executor = Executor::new();
        executor.execute_ast(&ast).ok();
        let err = executor.get_env("err").unwrap_or("");
        for value in ["54", "55", "56"] {
            assert!(
                err.contains(&format!("BASH_COMPAT: {value}:")),
                "expected intermediate BASH_COMPAT diagnostic for {value}, got: {err:?}"
            );
        }
    }

    #[test]
    fn fast_loop_binds_canonical_counter() {
        let tokens = crate::lexer::tokenize("for ((i=0;i<5;i++)); do :; done");
        let ast = crate::parser::parse(&tokens);
        let mut executor = Executor::new();
        executor.execute_ast(&ast).ok();
        assert_eq!(executor.get_env("i"), Some("5"));
        assert_eq!(executor.get_env("_"), Some(":"));
        assert_eq!(executor.last_exit_code(), 0);
    }

    #[test]
    fn gates_fall_back_without_changing_semantics() {
        // Each gate-breaker forces the slow loop; results must still match
        // GNU (verified byte-for-byte against system bash during review).
        for script in [
            // DEBUG action installed: trap fires on the slow path.
            "trap 'echo -n' DEBUG; for ((i=0;i<3;i++)); do :; done; echo \"i=$i\"",
            // `:` shadowed by a function.
            ":() { echo -n FN; }; for ((i=0;i<3;i++)); do :; done; echo \"i=$i\"",
            // Non-canonical body.
            "for ((i=0;i<3;i++)); do echo -n \"B$i \"; done",
            // Non-canonical update.
            "for ((i=0;i<3;i++)); do :; done; for ((i=0;i<3;i+=1)); do :; done; echo \"i=$i\"",
        ] {
            let tokens = crate::lexer::tokenize(script);
            let ast = crate::parser::parse(&tokens);
            let mut executor = Executor::new();
            executor.execute_ast(&ast).ok();
            assert_eq!(executor.get_env("i"), Some("3"), "{script:?}");
        }
    }
}
