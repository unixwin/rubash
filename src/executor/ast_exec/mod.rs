use super::*;

mod body;
mod shape_checks;

impl Executor {
    /// rubash#1240: is the list currently executing a DISCARD boundary —
    /// the reader's top list, or an eval'd string's own top list
    /// (evalstring.c installs a local top_level catch, so the discard
    /// ends that string's list and no more)? GNU's jump_to_top_level
    /// (DISCARD) unwinds every frame in between: brace-group bodies,
    /// &&/|| element lists, loop bodies and function bodies are the
    /// SAME list as their enclosing line for this purpose.
    pub(in crate::executor) fn at_discard_boundary(&self) -> bool {
        self.evalerror_exec_depth.get() <= 1
            || self.eval_list_depth.get() == Some(self.evalerror_exec_depth.get())
    }

    /// Mark the list a following execute_ast call will run as a DISCARD
    /// boundary list, returning the saved marker for restoration.
    /// evalstring.c's parse_and_execute is the execution unit for reader
    /// input, eval strings AND sourced files (evalfile.c source_file):
    /// each installs its own top_level catch, so a DISCARD ends only
    /// that unit's list. execute_eval_source_inner marks this inline for
    /// eval; the source driver (builtins::source) uses this pair around
    /// its per-group runs (rubash#753 case 17).
    pub(crate) fn enter_discard_boundary_list(&self) -> Option<usize> {
        self.eval_list_depth
            .replace(Some(self.evalerror_exec_depth.get() + 1))
    }

    pub(crate) fn leave_discard_boundary_list(&self, saved: Option<usize>) {
        self.eval_list_depth.set(saved);
    }

    pub fn execute_ast(&mut self, ast: &Ast) -> Result<(), ExecuteError> {
        if EXECUTION_LOCK_DEPTH.with(|depth| depth.get() > 0) {
            // rubash#4205: a nested run still attributes its session-env
            // writes to THIS executor's view — a no-op push for the same
            // executor or a fork copy sharing its handle, the correct
            // owner for a different session driven from inside another
            // session's run on this thread.
            let _session_env_guard = push_session_env(&self.session_env);
            return self.execute_ast_inner(&ast.commands);
        }

        // A fresh reader-level run: an evalerror abort still pending from a
        // finished run is stale and must not discard commands here.
        self.evalerror_pending.set(false);
        self.nounset_force_eof.set(false);
        self.evalerror_subscript_pending.set(false);
        self.evalerror_failglob_pending.set(false);
        self.evalerror_arith_pending.set(false);
        self.evalerror_exit_toomany_pending.set(false);
        self.evalerror_line.set(None);
        self.reader_command_line.set(None);
        // rubash#4159: the arithmetic expansion-error latches are the same
        // staleness class — they are one command's expansion verdict,
        // consumed by that command's own abort_on_expansion_errors funnel.
        // A finished run can leave them latched (the redirect-gate scan
        // latches them after the owning command's funnel has passed), and
        // a later unit's first command must not inherit the verdict (the
        // command-substitution child state copy zeroes them for the same
        // reason, command_substitution.rs).
        self.shell_state.arithmetic_expansion_error.set(false);
        self.shell_state.arithmetic_fatal_error.set(false);
        self.shell_state.arithmetic_nounset_error.set(false);
        // A fresh reader-level run is a GNU observation point for
        // deferred background-job completions (job_builtins.rs
        // refresh_background_jobs): the reap visibility mark advances.
        self.execute_generation
            .set(self.execute_generation.get() + 1);
        // rubash#353: this run's unit (file / -c string) was upfront-lexed
        // under the CURRENT locale; words carrying that lex locale are
        // eligible for the read-time re-derivation (words lexed later, e.g.
        // inside eval, already decoded under their own read-time locale).
        self.unit_lex_locale
            .replace(Some(crate::locale::locale_name()));
        self.line_lex_locales.borrow_mut().clear();
        self.line_lex_extquotes.borrow_mut().clear();

        // G-01: EXECUTION_LOCK is no longer held for the whole run.
        // EXECUTION_LOCK_DEPTH is now only the run-nesting marker (it
        // still gates the latch resets above); the lock itself lives
        // at the process-global touch points — see
        // local_helpers::acquire_process_state.
        EXECUTION_LOCK_DEPTH.with(|depth| depth.set(1));
        // G-03 / rubash#4205: attribute this run's session-env writes
        // (and its free-function readers) to this executor's view (nested
        // runs on the same executor share the push; fork copies share the
        // handle itself — see session_env::push_session_env).
        let _session_env_guard = push_session_env(&self.session_env);
        let result = self.execute_ast_inner(&ast.commands);
        EXECUTION_LOCK_DEPTH.with(|depth| depth.set(0));
        // rubash#1639: a marked SIGINT discard whose foreground command
        // was the LAST of this unit has no next command boundary to
        // convert it — flush it here so the mark can never leak into
        // the next input unit (whose first line must run normally,
        // seeing only the recorded $?=130).
        //
        // rubash#1997: the take must be unconditional, not Ok-gated.
        // When this unit itself ends in Err — the common case being
        // the post-command boundary poll adjudicating the shell's
        // own unconsumed SIGINT delivery into ExitCode(130) AFTER
        // the wait already set the mark — an Ok-only flush left the
        // mark standing, and the next input unit's first boundary
        // converted it, silently discarding that unit's first line
        // and leaving $? at 130 for the line after. GNU's
        // ADDINTERRUPT throw is consumed by the list that was
        // executing when the interrupt landed (eval.c:111 reader
        // DISCARD); it can never legitimately reach a later line.
        // On the Err path the unit already ends with the
        // interrupt's own verdict, so dropping the mark loses
        // nothing; on the Ok path it converts as before.
        let fg_sigint_unwind = std::mem::take(&mut self.fg_sigint_unwind);
        let result = match result {
            Ok(()) if fg_sigint_unwind => Err(ExecuteError::SigintUnwind),
            // rubash#2810: a cancel that landed during this unit's LAST
            // command (or inside a blocking wait that abandoned early)
            // left no boundary behind to trip — convert the still-set
            // token here. A clone/child unit ending Ok swallows nothing:
            // its parent's next boundary sees the same token.
            Ok(()) if self.host_cancel_requested() => Err(ExecuteError::HostCancelled),
            other => other,
        };
        // rubash#423: GNU has no per-run cwd undo. `cd` runs chdir(2) in the
        // shell process itself (builtins/cd.def cd_builtin -> chdir), and the
        // process cwd IS the session state every later command inherits —
        // the reader never restores it. The restore this port paid per
        // execute_ast call (ced287c4 "isolate executor cwd during runs")
        // modeled an embedding-host boundary, but every real driver —
        // rubash.exe's own script/interactive readers AND the winuxsh $0
        // shim — drives whole shell sessions through this entry, so the
        // undo fired per interactive LINE and every child spawned by the
        // NEXT line (external ls, sed, ...) saw the stale startup cwd while
        // the shell's own PWD already moved (`cd dir && ls` on one line was
        // correct, two lines were not).
        //
        // G-02 (multi-session stopbleed): the #423 invariant survives, but
        // its carrier changes. The session cwd is now the ShellState.cwd
        // FIELD: `cd` moves only the field (never the process cwd), every
        // spawn is stamped current_dir(field), and every relative open
        // anchors at the field — so the cwd stays live across execute_ast
        // calls exactly like GNU, while two sessions hosted in one process
        // no longer share one process cwd. The process cwd is no longer a
        // session-semantics source at all.
        super::exec_profile::print_summary();
        result
    }

    /// Execute a borrowed command slice. GNU executes every compound body by
    /// POINTER: execute_cmd.c:624 execute_command_internal dispatches on the
    /// COMMAND tag of the node make_cmd.c allocated once at parse, and no
    /// compound executor (execute_while_or_until execute_cmd.c:3801,
    /// execute_for_command, execute_case_command, execute_function
    /// execute_cmd.c:5200) copies its body — `while`/`for` iterations and
    /// nested `{ { ...; } }` groups re-walk the same commands. The Vec
    /// wrapper this port used forced a deep `Vec<CommandNode>` clone per
    /// compound execution (per `for` ITERATION, and O(depth^2) for nested
    /// brace groups); this entry takes the borrowed slice so those sites can
    /// match GNU's zero-copy walk.
    pub(in crate::executor) fn execute_ast_inner(
        &mut self,
        commands: &[CommandNode],
    ) -> Result<(), ExecuteError> {
        // rubash#1801: every nested command list (compound bodies, function
        // bodies, loop bodies, pipeline stages) funnels through here, so
        // this is the executor's recursion hub — grow the host thread's
        // stack on demand instead of overflowing it (src/stack_growth.rs).
        //
        // rubash#3325: the timed-dispatch deferral (timed_dispatch_depth,
        // rubash#1611) belongs to the timed command ITSELF — GNU
        // execute_cmd.c time_command hands the timed command to
        // execute_command_internal and adjudicates only that command's
        // status; every command inside its body is an ordinary command
        // there, whose own failure reaches run_error_trap
        // (execute_cmd.c:854-883 compound redirect failure, :993-1010
        // simple command) without knowing it is timed. A nested list is
        // exactly that boundary, so the depth is masked for the walk and
        // restored on return (the walk's `?` exits all land here).
        let saved_timed_dispatch_depth = self.timed_dispatch_depth.replace(0);
        let result = crate::stack_growth::ensure_stack(|| self.execute_ast_inner_walk(commands));
        self.timed_dispatch_depth.set(saved_timed_dispatch_depth);
        result
    }

    fn execute_ast_inner_walk(&mut self, commands: &[CommandNode]) -> Result<(), ExecuteError> {
        self.evalerror_exec_depth
            .set(self.evalerror_exec_depth.get() + 1);
        // rubash#2928: a fresh reader unit (top-level run, eval string,
        // sourced group — at_discard_boundary) is a GNU read point:
        // deaths queued since the last read print NOW, stamped with
        // this unit's first command's line (the line the reader just
        // pulled), before any of its commands runs. Nested walks
        // (function/compound/loop bodies) are pre-parsed, never fresh
        // reads, so they do not flush. A no-op on an empty queue.
        if self.at_discard_boundary() {
            if let Some(first) = commands.first() {
                if let Some(line) = first.logical_line.or(first.line) {
                    self.report_pending_signal_notices_at_line(line)?;
                }
            }
        }
        // rubash#1164: a nested list (function body, compound body) samples
        // was_error_trap per its own commands; the enclosing command's
        // sample must be intact when its adjudication runs after the
        // nested list returns.
        let saved_err_trap_sample = self.err_trap_armed_sample.get();
        // rubash#2062: the alias-select scan memo describes only the
        // list being walked; a nested walk starts empty and the
        // enclosing walk's memo is restored on return.
        let saved_alias_select_scan_memo = self.alias_select_scan_memo.borrow_mut().take();
        // rubash#1497: the -c tail exec-replacement stamp survives only
        // the final unit's own top frame (and, via the one-shot hold, an
        // and_or_list tail element's wrapper frame — GNU
        // execute_cmd.c:2886 execute_connection walks &&/|| operands in
        // the caller's frame; this port wraps each operand in its own
        // execute_ast). Every other nested list walk — function bodies,
        // trap actions, sourced/eval units, compound bodies — clears it
        // for its duration, so a spawn inside can never mistake itself
        // for the -c string's last top-level command.
        let saved_exec_replace_stamp = self.exec_replace_dispatch_stamp.get();
        let saved_exec_replace_shlvl = self.exec_replace_shlvl_snapshot.get();
        // rubash#3932: the nofork spawn stamp follows the same frame
        // discipline — kept across this walk only through the one-shot
        // hold (an and_or tail operand's wrapper), cleared for every
        // other nested walk. The pending candidate flag is consumed
        // exactly once, by the walk the body dispatch armed it for.
        let saved_nofork_spawn_stamp = self.nofork_spawn_dispatch_stamp.get();
        let saved_nofork_spawn_candidate = self
            .nofork_spawn_body_candidate
            .replace(self.nofork_spawn_body_candidate_pending.take());
        let saved_nofork_spawn_walk = self
            .nofork_spawn_body_walk
            .replace(self.nofork_spawn_body_walk_pending.take());
        if self.exec_replace_stamp_hold.replace(0) == 0
            && !(self.exec_replace_final_frame.get() && self.evalerror_exec_depth.get() == 1)
        {
            self.exec_replace_dispatch_stamp.set(0);
            self.exec_replace_shlvl_snapshot.set(None);
        }
        if self.nofork_spawn_stamp_hold.replace(0) == 0 {
            self.nofork_spawn_dispatch_stamp.set(0);
        }
        let result = self.execute_ast_inner_body(commands);
        *self.alias_select_scan_memo.borrow_mut() = saved_alias_select_scan_memo;
        self.exec_replace_dispatch_stamp
            .set(saved_exec_replace_stamp);
        self.exec_replace_shlvl_snapshot
            .set(saved_exec_replace_shlvl);
        self.nofork_spawn_dispatch_stamp
            .set(saved_nofork_spawn_stamp);
        self.nofork_spawn_body_candidate
            .set(saved_nofork_spawn_candidate);
        self.nofork_spawn_body_walk.set(saved_nofork_spawn_walk);
        self.err_trap_armed_sample.set(saved_err_trap_sample);
        self.evalerror_exec_depth
            .set(self.evalerror_exec_depth.get().saturating_sub(1));
        // A trapped list tail with no following commands never reaches the
        // in-loop abandon check (rubash#639): convert a surviving nounset
        // trap here. Only the true reader top (entered at depth 0) converts;
        // nested lists (if/loop/function/eval bodies enter above 0)
        // silent-unwind with the flags intact for their owner, which
        // abandons and converts.
        if self.evalerror_exec_depth.get() == 0 && self.nounset_force_eof.replace(false) {
            self.exit_code = self.expansion_fatal_status();
            self.evalerror_pending.set(false);
            self.evalerror_line.set(None);
        }
        // rubash#705: an exit too-many discard armed by this run's LAST
        // command never reaches the in-loop abandon check — the loop is
        // already over. Mirror the nounset tail conversion: at the true
        // reader top under `-c`, no_args' top_level_cleanup unwound every
        // parse_and_execute level and shell.c:1477 run_one_command's
        // DISCARD catch ends the shell with status 1 (`bash -c 'exit 1 2'`
        // exits 1 — probe W4). The evalerror_pending stays armed so a
        // nested driver (a sourced file's run_source_impl, which returns
        // the status to the source builtin) still abandons its caller's
        // remaining commands through the in-loop check. In script mode the
        // pending is simply stale now: the reader run is over, $? already
        // holds 2 (probe W5: a script ending in `exit 1 2` exits 2), and
        // the next execute_ast clears it at entry.
        if self.evalerror_exec_depth.get() == 0 && self.evalerror_exit_toomany_pending.get() {
            // rubash#1541: the same conversion at a command-substitution
            // body frame — the child's top frame is parse_and_execute, not
            // reader_loop, and its DISCARD catch (builtins/evalstring.c:
            // 423-426) forces EXECUTION_FAILURE and stops the body, so a
            // body ending in `exit 1 2` yields substitution status 1, not
            // the pre-set 2 (probe: `x=$(exit 1 2)` in a script file).
            // command_substitution_result_status maps the Err to the
            // substitution status exactly like the `-c` driver's exit.
            if self.shell_state.env_vars.contains_key("__RUBASH_IS_C") || self.discard_fold_frame()
            {
                return Err(ExecuteError::ExitCode(1));
            }
            self.evalerror_exit_toomany_pending.set(false);
        }
        result
    }

    /// Report an IoError escaping a command's execution. When it is the
    /// command's own redirect OPEN failure — the `{target}: ` head names a
    /// redirect-list entry, possibly through `!`/`time`/`&` wrappers — GNU
    /// redir.c:135 redirection_error routes the message through the fd-2
    /// binding the list's earlier entries already applied
    /// (`( :; ) 2>cap.txt > /missing` lands in cap.txt, rubash#940 R1).
    /// Any other IoError (body write errors, rubash#440 closed-output)
    /// keeps the direct stderr write so the reported bytes are identical.
    pub(in crate::executor) fn report_io_error_routed(
        &mut self,
        command: &CommandNode,
        error: &std::io::Error,
    ) -> Result<(), ExecuteError> {
        // GNU: a respawned `rubash -c` child emulates a FORK (async `&`,
        // coproc, both process-substitution forms): the forked child
        // restores every signal's startup disposition
        // (execute_cmd.c:1670 -> trap.c:1480 reset_signal_handlers), so
        // SIGPIPE is SIG_DFL and a write that meets a pipe with no
        // readers is the child's SIGPIPE death — silent, status 141.
        // restore_original_signals preserves a live ignored disposition
        // (trap.c:1433-1452), so `trap '' PIPE` instead reaches the
        // report path below as EPIPE. Unwind the SIGPIPE-shaped verdict;
        // the -c/script driver maps it to the child's 141 with no
        // diagnostic.
        if super::shell_options::is_broken_pipe_error(error)
            && self.respawned_child_broken_pipe_dies()
        {
            return Err(ExecuteError::BrokenPipe);
        }
        let mut owner = command;
        loop {
            if let Some(inner) = &owner.inverted_command {
                owner = &inner.command;
            } else if let Some(inner) = &owner.time_command {
                owner = &inner.command;
            } else if let Some(inner) = &owner.background_command {
                owner = &inner.command;
            } else {
                break;
            }
        }
        // GNU execute_cmd.c:854 do_redirections runs BEFORE the switch
        // stamps the command's own line — only cm_cond / cm_arith /
        // cm_arith_for report through executing_line_number's own-line
        // special case (execute_cmd.c:412-428) — so a compound command's
        // own redirect-open failure reports the AMBIENT line (the
        // enclosing frame's pinned line), not the compound's first line
        // the funnel stamped into CURRENT_LINE (rubash#3183: a multiline
        // top-level `for' reports its `done' line; inside `( ... )' the
        // subshell's `)' line; inside a function the definition's body
        // line). The cm_arith / cm_cond owners excluded from the
        // ambient class report at their COMPLETION line instead (their
        // parser stamp lands on the closing token). Try the
        // specially-composed message first for either class; when
        // identification fails the original composition below runs
        // byte-identical, so non-redirect IoErrors and simple commands
        // are untouched.
        let report_line = if super::command_text::compound_redirect_error_is_ambient(owner) {
            self.ambient_line.get().or(owner.end_line).or(owner.line)
        } else if super::command_text::redirect_error_uses_completion_line(owner) {
            super::command_text::redirect_error_completion_line(owner)
        } else {
            None
        };
        if let Some(line) = report_line {
            let prefix = self.error_prefix_at_line(line);
            let mut ambient_stderr = Vec::new();
            writeln!(
                &mut ambient_stderr,
                "{}{}",
                prefix,
                crate::posix_errors::message(error)
            )?;
            if self
                .failing_open_redirect_index_with_prefix(owner, &ambient_stderr, &prefix)
                .is_some()
            {
                let _ = self.write_redirect_diagnostic_routed_with_prefix(
                    owner,
                    &ambient_stderr,
                    &prefix,
                );
                self.exit_code = 1;
                return Ok(());
            }
        }
        let mut stderr = Vec::new();
        // GNU redir.c:135 redirection_error (internal_error family) honors
        // gnu_errfmt (rubash#1038).
        writeln!(
            &mut stderr,
            "{}{}",
            self.error_prefix(),
            crate::posix_errors::message(error)
        )?;
        if self.failing_open_redirect_index(owner, &stderr).is_some() {
            // A routed write that itself fails (closed fd 2) is lost like
            // GNU's builtin_error — never a second diagnostic (rubash#699).
            let _ = self.write_redirect_diagnostic_routed(owner, &stderr);
        } else {
            let _ = self.write_default_stderr(&stderr);
        }
        self.exit_code = 1;
        Ok(())
    }

    /// rubash#1497: the node shapes GNU's fork optimization accepts
    /// for the last command of a -c string (builtins/evalstring.c:106
    /// should_optimize_fork: a cm_simple command, not a pipeline
    /// element, carrying no redirections; parse_and_execute also
    /// refuses CMD_TIME_PIPELINE / CMD_INVERT_RETURN carriers). Prefix
    /// assignments are fine — they fold into the child's environment
    /// exactly as in the fork path. A folded &&/|| list qualifies
    /// through its last element, mirroring optimize_connection_fork
    /// (builtins/evalstring.c:148).
    ///
    /// rubash#3932: `single_command_unit` mirrors GNU's parse shape —

    pub(in crate::executor) fn execute_inverted_pipeline(
        &mut self,
        commands: &[CommandNode],
        index: usize,
    ) -> Result<Option<usize>, ExecuteError> {
        // TODO(parse.y/execute_cmd.c/execute_pipeline): Bash attaches `!` to a
        // pipeline command node and executes the whole pipeline before status
        // inversion. Rubash still flattens pipelines into simple commands, so
        // cover the small status-only cases used by upstream invert.tests.
        let Some(command) = commands.get(index) else {
            return Ok(None);
        };

        if !command.inverted || command.pipe.is_none() {
            return Ok(None);
        }

        let mut pipeline = vec![command];
        let mut end = index;
        while commands
            .get(end)
            .is_some_and(|command| command.pipe.is_some())
        {
            end += 1;
            let Some(next) = commands.get(end) else {
                return Ok(None);
            };
            pipeline.push(next);
        }

        // The parser stores the complete pipeline on the first inverted command.
        // Execute that pipeline through the normal stage executor so output,
        // PIPESTATUS, pipefail, and command failures retain their real semantics.
        if let Some(pipeline_command) = &command.pipeline_command {
            self.with_errexit_suppressed(|executor| {
                executor.execute_pipeline_command(pipeline_command)
            })?;
            // rubash#846: pipeline-level `!` always flips (GNU
            // execute_cmd.c:763 wait-side); consume any stage-set mark — the
            // pipeline owns the adjudicated status from here.
            self.take_compound_redirect_failed();
            self.exit_code = invert_exit_status(self.exit_code);
            return Ok(Some(end + 1));
        }

        // Keep the flattened fallback for parser forms that do not yet expose a
        // PipelineCommand, but do not use it when the real pipeline is available.
        for command in pipeline {
            self.execute_command(command)?;
        }
        // rubash#846: same pipeline-level always-flip rule as above.
        self.take_compound_redirect_failed();
        self.exit_code = invert_exit_status(self.exit_code);
        Ok(Some(end + 1))
    }

    /// rubash#720 form 2: the wait-side ERR adjudication for a closing flat
    /// `f() ( list )` region. GNU runs it in the frame that waited for the
    /// subshell fork — wait_for then run_error_trap keyed on the subshell
    /// command itself (execute_cmd.c:756-778; the site checks user_subshell,
    /// was_error_trap, ignore_return, invert and the status, with no
    /// &&/|| exemption). The forkless region has no subshell node: the
    /// opener command stands in for the gates (its invert/and_or context is
    /// the region's own parse context), the text is the region's print_cmd
    /// rendering, and the line is the opener's close-paren end_line
    /// (execute_cmd.c:696). Callers run it after restore_flat_subshell, so
    /// the trap table is the parent's — GNU's child died with its own.
    pub(super) fn close_flat_region_err_adjudication(
        &mut self,
        commands: &[CommandNode],
        closer_index: usize,
    ) -> Result<(), ExecuteError> {
        let last = commands.len().saturating_sub(1);
        let Some(open_index) = (0..=closer_index.min(last))
            .rev()
            .find(|i| commands[*i].subshell)
        else {
            return Ok(());
        };
        let opener = &commands[open_index];
        let body = &commands[open_index..=closer_index.min(last)];
        let text = crate::executor::command_text::flat_subshell_region_source_text(body);
        let line = opener.subshell_end_line.or(opener.end_line);
        self.maybe_run_error_trap_for_flat_region(opener, text, line)
    }
}

pub(in crate::executor) fn is_closed_output_io_error(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::BrokenPipe || error.raw_os_error() == Some(232)
}

/// True for a compound whose body runs IN THIS PROCESS through the same
/// walker — `if`/`elif`/`else`, `while`/`until`, `for` (word and arithmetic),
/// `case`, `select` — so the body's aggregate status passes through it.
///
/// Issue #507: the walker below is also the nested walk a body runs under,
/// and every inner command already had its own errexit/ERR adjudication
/// there. A non-exempt inner failure unwinds as `ExecuteError::ExitCode`
/// before the compound ever returns (`set -e; if true; then false; fi` exits
/// via the inner `false`), so a nonzero aggregate that survives to the
/// compound level was produced by an EXEMPT inner failure — a `&&`/`||`
/// short-circuit arm or a `!` pipeline (POSIX XCU 2.14: -e is ignored for
/// "any command of an AND-OR list other than the last" and for `!`
/// pipelines). Re-adjudicating that inherited status here killed the shell
/// after `set -e; if true; then false && true; fi` where GNU prints `R` and
/// exits 0 — GNU's execute_if_command (execute_cmd.c:5200 family) hands the
/// body's status up without an errexit check of its own: one adjudication
/// per failure, at the site that produced it.
///
/// Deliberately NOT pass-through — the aggregate is a fresh status this
/// level owns, and the errexit/ERR checks stay live for them:
/// - `subshell_command` — GNU forks it; nothing adjudicated inside the
///   child, so the parent sees the wait status fresh (`set -e; (false &&
///   true)` exits 1; execute_command's post-compound errexit check owns it).
/// - `conditional_command` (`[[ ]]`) and `arithmetic_command` (`(( ))`) —
///   these ARE the innermost failing command (`set -e; [[ 1 = 2 ]]` exits 1).
/// - a function call — the call's status belongs to the call (`f() { false
///   && true; }; f` exits 1).
/// - a compound's own failed redirection — the wrapper's failure, not an
///   inherited one (`set -e; { :; } > /nonexistent/x` exits 1).
pub(super) fn command_status_produced_by_body(command: &CommandNode) -> bool {
    command.if_command.is_some()
        || command.loop_command.is_some()
        || command.for_command.is_some()
        || command.case_command.is_some()
        || command.select_command.is_some()
}
