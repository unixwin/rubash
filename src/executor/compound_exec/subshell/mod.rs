mod background_stdio;

use super::control_flow::compound_command_has_redirects;
use crate::executor::*;

/// The subshell command node with genuinely NUMBERED (fd > 2) stdio
/// mirror fields stripped. Compound redirections on fd 0-2 keep their
/// stdio mirror fields; only a numbered redirect is stripped, because
/// those propagate exclusively through the ordered `redirects` list
/// (the mirror fields are fd-blind — a `3>&1` can land in
/// `redirect_out`). Treating the explicit fd digit of `2>`/`1>&2` as
/// "numbered" stripped fd-1/fd-2 redirections too, defeating both the
/// entry preparation and `cd`'s redirected-io binding: a subshell
/// `( cd /no_such ) 2>e` leaked the diagnostic to the real stderr
/// (rubash#699 R1.4). Building this node deep-clones the command
/// (body subtree included), so callers build it only on paths that
/// consume it (rubash#2246).
fn subshell_stdio_redirect_cmd(redirect_cmd: &CommandNode) -> CommandNode {
    let mut stdio_redirect_cmd = redirect_cmd.clone();
    let is_numbered = |redirect: &Redirect| {
        let fd = redirect.fd.unwrap_or_else(|| {
            redirect
                .operator
                .chars()
                .take_while(|ch| ch.is_ascii_digit())
                .collect::<String>()
                .parse()
                .unwrap_or(0)
        });
        fd > 2
    };
    if stdio_redirect_cmd
        .redirect_in
        .as_deref()
        .is_some_and(is_numbered)
    {
        stdio_redirect_cmd.redirect_in = None;
    }
    if stdio_redirect_cmd
        .redirect_out
        .as_deref()
        .is_some_and(is_numbered)
    {
        stdio_redirect_cmd.redirect_out = None;
    }
    if stdio_redirect_cmd
        .append
        .as_deref()
        .is_some_and(is_numbered)
    {
        stdio_redirect_cmd.append = None;
    }
    if stdio_redirect_cmd
        .redirect_err
        .as_deref()
        .is_some_and(is_numbered)
    {
        stdio_redirect_cmd.redirect_err = None;
    }
    if stdio_redirect_cmd
        .redirect_err_append
        .as_deref()
        .is_some_and(is_numbered)
    {
        stdio_redirect_cmd.redirect_err_append = None;
    }
    stdio_redirect_cmd
}

impl Executor {
    pub(in crate::executor) fn execute_subshell_command_with_redirects(
        &mut self,
        cmd: &CommandNode,
        subshell_command: &SubshellCommand,
    ) -> Result<(), ExecuteError> {
        // GNU execute_cmd.c:1576 execute_in_subshell: the forked child's
        // mutable state is a whole-copy of the parent's. The in-place body
        // gets the same boundary from a ShellState clone — assignments,
        // aliases, functions, set --, IFS, env-carried traps, positional
        // params, and job bookkeeping all restore wholesale at the end.
        let saved_state = self.shell_state.save_for_in_place_child();
        // rubash#1551: the fork bracket also covers the process-global
        // hash-table mirror (see executor::path::hashed_cache_fork_guard).
        let _hashed_fork =
            crate::executor::path::hashed_cache_fork_guard(&self.shell_state.env_vars);
        // The fd table is executor state, not ShellState: a forked child's
        // descriptor table is a copy (execute_in_subshell after make_child),
        // so `( exec 3<&- )` cannot close the parent's fd 3. Rc-shared
        // entries still alias the same open file description — reads in the
        // subshell advance the shared offset, matching fork().
        // rubash#4696: promote ambient fd >= 3 Text endpoints before saving the
        // fd table so an inner process substitution or background child cannot
        // replace the live entry with a FileFd while the saved table retains
        // the stale TextInput cursor.
        self.promote_ambient_text_fds();
        let saved_fd_table = self.fd_table.saved_table();
        // rubash#4181: GNU execute_cmd.c:1713-1715 — the forked child
        // closes every coproc endpoint (coproc_closeall) before its
        // own redirects bind, so the region's live table drops them
        // here; the saved table above restores the parent's endpoints
        // at the boundary.
        self.fd_table.close_coproc_endpoints_for_subshell();
        let saved_depth = self.shell_state.subshell_depth.get();
        // GNU execute_cmd.c runs `( list )` via execute_in_subshell ->
        // make_child: the forked child owns its own cwd, so a `cd` in the
        // body never reaches the parent. The body here runs in place on
        // this executor; since G-02 the cwd is a ShellState field, so the
        // saved_state clone below carries the boundary (niubash#100).
        // rubash#439: the body's word-expansion error mark dies with the
        // forked child (GNU's DISCARD jump cannot cross the fork boundary) —
        // the parent judges the subshell only by its exit STATUS, so
        // `(x=${!bad})` still fires the parent's ERR trap.
        let saved_expansion_failed = self.command_expansion_failed.get();
        self.command_expansion_failed.set(false);
        // rubash#1012: the body runs in place on this executor, but GNU
        // forked it — an `exec` in the body replaces only the child's image
        // (setting the child's exec_replaced latch), while the parent keeps
        // its own EXIT trap. Save/restore the latch like the fd table so a
        // subshell exec cannot disarm the parent's trap.
        let saved_exec_replaced = self.exec_replaced;
        // The exit-trap latch is executor state, not ShellState: the
        // body's own EXIT trap runs below (run_exit_trap sets the
        // latch, trap_exec.rs run_exit_trap_action) and without a
        // save/restore the parent's EXIT trap would read as already
        // fired and never run at the real shell exit. GNU's forked
        // child owns a private copy of the "exit trap already ran"
        // fact (trap.c run_exit_trap runs per-process), so the latch
        // restores with the rest of the boundary state.
        let saved_exit_trap_ran = self.exit_trap_ran.get();
        crate::builtins::trap::reset_for_subshell_child(&mut self.shell_state.env_vars);
        self.shell_state.subshell_depth.set(saved_depth + 1);
        // rubash#3605: GNU execute_cmd.c:1731-1739 (execute_in_subshell)
        // ASSIGNS stdin_redir for a user subshell — `stdin_redir =
        // stdin_redirects(redirects) || pipe_in != NO_PIPE` — an assign,
        // not an OR: a nested `( )` with no fd-0 redirect CLEARS the
        // enclosing structure's flag (`{ ( cat & wait ); } <file` feeds
        // the async cat /dev/null), while the ( )'s own `< file` or its
        // being a pipe-fed element's own dispatch sets it even when the
        // parent's flag was 0. `redirects` here is the ( )'s own list —
        // the same list do_redirections is about to consume (GNU reads
        // it before the :1759-1764 consumption). element_pipe_stdin
        // carries the element child's `pipe_in != NO_PIPE` for exactly
        // this dispatch; consume it so nested ( )s don't inherit the
        // outer element's pipe.
        let element_pipe_stdin = self.shell_state.element_pipe_stdin.replace(false);
        self.shell_state
            .stdin_redir
            .set(cmd.redirects.iter().any(redirect_updates_stdin_redir) || element_pipe_stdin);
        // execute_in_subshell (execute_cmd.c:1636-1637): the region is
        // "neither login nor interactive" — record the login reset
        // alongside the depth bump; saved_state's wholesale restore
        // reverts it at the boundary (rubash#2438).
        self.shell_state.subshell_login_cleared.set(true);
        // jobs.c:5356-5366 without_job_control (via
        // execute_in_subshell): the job_control variable is erased
        // with the login state; the monitor flag letter stays in `$-`
        // and a `set -m` inside re-arms the variable through
        // flags.c:257 (rubash#2487). saved_state's wholesale restore
        // reverts it at the boundary.
        self.shell_state.job_control.set(false);
        // rubash#2897: without_job_control's other half — it also runs
        // delete_all_jobs(0) (jobs.c:5363), so the forked child starts
        // with an EMPTY job list and no claim on the parent's
        // children. This in-place region shares the executor, so set
        // the parent's child-process state aside (restored by
        // restore_flat_subshell) and clear the job table; the saved
        // state's wholesale restore reverts the table at the boundary.
        self.push_subshell_process_save(saved_depth);
        self.shell_state.job_table.clear_for_subshell();
        // rubash#1493: GNU's signal-death notice for a job killed inside
        // the parens names the WHOLE subshell command (jobs.c:4625
        // pretty_print_job on the dead job). Record the node's print_cmd
        // text for the exec-death queue site in trap_exec.rs; the entry
        // clone saved the parent's value, so the wholesale boundary
        // restore reverts this automatically.
        self.shell_state.subshell_source_text =
            Some(crate::executor::command_text::bash_command_source_text(cmd));
        // execute_cmd.c:1799-1806: a single-simple-command body runs in
        // this subshell process under CMD_NO_FORK; a multi-command body
        // forks its members, whose notices name their own text.
        self.shell_state.subshell_body_no_fork.set(
            crate::executor::command_text::subshell_body_runs_in_parens_process(
                &subshell_command.body,
            ),
        );
        // rubash#1115: the forked child reseeds RANDOM
        // (variables.c:1418-1423 get_random_number); saved_state keeps
        // the parent's sequence for the wholesale restore.
        self.shell_state.random_state.reseed_fresh();
        // rubash#2851: bank the enclosing loop depth across the
        // boundary — see the flat-region entry (ast_exec.rs) and the
        // field doc on ShellState. Accumulated AFTER the saved clone
        // above (the wholesale restore reverts it) and BEFORE the
        // compat-gated reset below; NOT compat-gated.
        self.shell_state.subshell_saved_loop_depth += self.shell_state.loop_depth + 1;
        // GNU execute_cmd.c:1641-1642 (execute_in_subshell): the
        // loop_level reset is compat-gated — `if
        // (shell_compatibility_level > 44) loop_level = 0;`. At compat44
        // and below the child inherits the depth as
        // inherited_loop_depth (the command-substitution transfer), so
        // break/continue validate against it but unwind only the
        // child's own list (audit B4-F07).
        if crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) > 44 {
            self.shell_state.loop_depth = 0;
            self.shell_state.inherited_loop_depth = 0;
        } else {
            self.shell_state.inherited_loop_depth += self.shell_state.loop_depth;
            self.shell_state.loop_depth = 0;
        }

        // RESTRICTED_SHELL (#804): the subshell's redirects apply inside
        // the child before the body (do_redirections precedes the list), so
        // the refusal lands before any splice, anchor or target creation —
        // nothing is created and the body never runs, like GNU's child
        // dying at do_redirections with status 1.
        if compound_command_has_redirects(cmd) {
            if let Some(message) = self.restricted_compound_redirect_error(cmd)? {
                self.write_default_stderr(&message)?;
                self.exit_code = 1;
                return Ok(());
            }
        }

        // Assignment prefix (`x=1 (cmd)`, #452): GNU apply_shell_assignments
        // runs the prefix inside the forked child, so the values live only
        // for the body; the whole-state save above restores the parent
        // afterwards. Scalar assignments only — compound/array-element
        // prefixes have no GNU verdict in the audit corpus yet and never
        // reach the parser's subshell gate.
        for (name, value) in &cmd.assignments {
            let result = self.expand_assignment_value_result_with_raw(name, value, None);
            if !self.apply_shell_assignment(name, result.value, None) {
                self.exit_code = 1;
                return Err(ExecuteError::ExpansionFailure(1));
            }
        }

        // GNU executes the `( list )` body by POINTER (execute_in_subshell
        // walks the Subshell->command the parser allocated once; make_cmd.c
        // never copies). The clone below exists only to feed the one
        // remaining mutation: materialize_compound_output_process_substitutions
        // rewrites a target only when it starts with `>(` (both arms
        // require that prefix — the
        // compound_redirect_needs_procsub_rewrite gate). The per-leaf
        // splice that used to force a body copy is gone (rubash#2246):
        // prepare_compound_output_redirects performs the entry side
        // effects and with_command_input_redirects binds the fd table,
        // so the stored slice always runs as-is.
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
        // Numbered redirects are duplicated in parser stdio fields. Keep
        // only true stdio fields in the entry preparation below; numbered
        // redirects propagate exclusively through the ordered `redirects`
        // list (bound by with_command_input_redirects). Any stdio slot
        // present means the preparation has arms to run.
        let prepare_needed = cmd.redirect_out.is_some()
            || cmd.append.is_some()
            || cmd.redirect_err.is_some()
            || cmd.redirect_err_append.is_some();
        if prepare_needed {
            let stdio_redirect_cmd = subshell_stdio_redirect_cmd(redirect_cmd);
            // rubash#846 (GNU execute_cmd.c:1759-1762): the subshell's own
            // redirect failure in the forked child exits inverted — the
            // parent wait-side (:763) flips it back, netting status 1 with
            // no flip. Mark it so an enclosing `!` suppresses its flip.
            if let Err(error) = self.prepare_compound_output_redirects(&stdio_redirect_cmd, false) {
                if matches!(error, ExecuteError::IoError(_)) {
                    self.note_compound_redirect_failure();
                }
                // rubash#940: the subshell boundary owns its saved state on
                // every exit path — GNU's forked child dies with its own
                // copy and nothing leaks back (execute_cmd.c:1576). The
                // early prepare-failure return must not skip the restore
                // below and leak subshell_depth + the child trap reset into
                // the parent.
                self.restore_flat_subshell(saved_state);
                self.fd_table = saved_fd_table;
                self.command_expansion_failed.set(saved_expansion_failed);
                self.exec_replaced = saved_exec_replaced;
                return Err(error);
            }
        }
        let body: &[CommandNode] = &subshell_command.body;
        // rubash#720 form 1: GNU execute_cmd.c:1799-1806 (execute_in_subshell)
        // marks a user subshell's WHOLE body CMD_NO_FORK when it is a single
        // simple or subshell command; execute_cmd.c:662-663 runs a subshell
        // body so marked IN PLACE inside the already-forked child — no
        // second fork, no wait_for, and therefore no :769 run_error_trap in
        // that frame. With `( (false) )` the middle frame never observes the
        // status, so only the innermost `false` and the outermost waiter
        // fire ERR (GNU 5.3.0: 2 fires, not 3). The flag scopes exactly the
        // body execution of a single-subshell-command body.
        let body_fork_collapsed = body.len() == 1 && body[0].subshell_command.is_some();
        let saved_fork_collapse = if body_fork_collapsed {
            Some(self.subshell_fork_collapse.replace(true))
        } else {
            None
        };
        // GNU execute_cmd.c resolves subshell redirections in the parent
        // context before the body runs: expand and anchor relative file
        // targets now, or a `cd` in the body relocates them (niubash#118).
        // Numbered output redirects bind fd-table slots for the body's
        // duration through open_compound_output_redirects inside
        // with_command_input_redirects (redir.c do_redirection_internal).
        // GNU execute_cmd.c:696 SET_LINE_NUMBER(command->value.Subshell->line):
        // the subshell body runs under the `)` line as its ambient
        // line_number — inner while/if/group diagnostics report it, while
        // inner simple commands stamp and restore their own.
        let subshell_line = cmd.end_line.or(cmd.line);
        // The subshell's EXIT trap runs inside the scoped fd bindings: GNU's
        // execute_in_subshell forks, applies do_redirections to the child's
        // real descriptors, and runs run_exit_trap before the child exits —
        // the redirections are never undone in the child, so the trap writes
        // through the same open file descriptions as the body
        // (execute_cmd.c:1576-1763, redir.c:767-955). Re-binding `>file`
        // after the scope would re-open and truncate it, clobbering the
        // body's output.
        let mut body_status: Option<i32> = None;
        let mut signal_death = None;
        let mut trap_result: Option<Result<i32, ExecuteError>> = None;
        // rubash#2246: storage for the EXIT trap's stdio node, built
        // lazily inside the body closure (see the trap call site).
        let mut trap_stdio_redirect_cmd: Option<CommandNode> = None;
        let result = self.with_loop_fd_heredocs(cmd, |executor| {
            executor.with_ambient_line(subshell_line, |executor| {
                executor.with_command_input_redirects(cmd, |executor| {
                    // rubash#815 profiler: the flat-subshell frame (GNU
                    // execute_cmd.c:1576 execute_in_subshell). The guard
                    // spans the EXIT trap too — GNU runs it inside the
                    // forked child.
                    let _profiler_subshell = crate::executor::profiler::enter_subshell();
                    // rubash#3932: GNU marks the subshell body's
                    // qualifying command before dispatching it
                    // (execute_cmd.c:1756 optimize_subshell_command ->
                    // :1803 CMD_NO_FORK), so the body's tail plain spawn
                    // exports live-1 while earlier body nodes keep the
                    // forked face. The walk consumes the candidate
                    // one-shot and arms the spawn stamp at the tail's
                    // dispatch; the seam re-checks the trap state at
                    // spawn time (the forked child reset the parent's
                    // traps, trap.c:1480, and traps armed inside the
                    // body block the mark). Redirects block the mark:
                    // optimize_subshell_command consults
                    // should_optimize_fork with subshell==0, whose
                    // redirects==0 arm holds (evalstring.c:106-117).
                    executor.nofork_spawn_face_allows_redirects.set(false);
                    executor.nofork_spawn_body_walk_pending.set(true);
                    let timed_free = executor.timed_dispatch_depth.get() == 0;
                    executor
                        .nofork_spawn_body_candidate_pending
                        .set(timed_free && Self::nofork_spawn_body_tail_ok(body, false));
                    // rubash#4446: if the walk marked this node (sole
                    // body command or connection tail), GNU ran it in
                    // the parent frame's image — record this layer as
                    // transparent so a fork-suppressed spawn below it
                    // names the nearest real ancestor as its parent.
                    let transparent_layer = executor.nofork_spawn_tail_chain.get();
                    executor.nofork_spawn_tail_chain.set(false);
                    if transparent_layer {
                        executor
                            .shell_state
                            .nofork_transparent_depths
                            .borrow_mut()
                            .push(executor.shell_state.subshell_depth.get() as u32);
                    }
                    let body_result = executor.execute_ast_inner(body);
                    if transparent_layer {
                        executor
                            .shell_state
                            .nofork_transparent_depths
                            .borrow_mut()
                            .pop();
                    }
                    // GNU execute_cmd.c execute_in_subshell: expr.c
                    // evalerror's jump_to_top_level(DISCARD) reaches only the
                    // forked subshell's own top level — the abort dies with
                    // the subshell (status 1) and cannot discard parent
                    // commands (`( a[$bad]=v ); echo after` prints `after` —
                    // verified GNU 5.3).
                    executor.evalerror_pending.set(false);
                    executor.nounset_force_eof.set(false);
                    executor.evalerror_subscript_pending.set(false);
                    executor.evalerror_failglob_pending.set(false);
                    executor.evalerror_line.set(None);
                    // rubash#1541: a no_args DISCARD raised inside the
                    // region, when the region itself sits inside a
                    // command-substitution body, folds to 1: the forked
                    // region inherits the body's parse_and_execute frame,
                    // whose DISCARD catch forces EXECUTION_FAILURE
                    // (builtins/evalstring.c:423-426). At the main level
                    // the same region keeps the pre-set EX_BADUSAGE 2
                    // (execute_in_subshell, execute_cmd.c:1821-1825).
                    // rubash#2439: a `-c` process is the same fold class
                    // one level up — run_one_command runs the string
                    // through parse_and_execute (shell.c:1477), and GNU
                    // folds the region's status to 1 there too
                    // (`bash -c '(suspend foo); echo after rc=$?'`
                    // prints rc=1, while the identical script file
                    // prints rc=2 — verified GNU 5.3.20). Consuming the
                    // pending here also keeps it from surviving the
                    // region into execute_ast's depth-0 tail conversion,
                    // which would otherwise convert the WHOLE `-c` run
                    // to ExitCode(1) after the parent list continued.
                    if executor.evalerror_exit_toomany_pending.get()
                        && (executor.discard_fold_frame()
                            || executor.shell_state.env_vars.contains_key("__RUBASH_IS_C"))
                    {
                        executor.evalerror_exit_toomany_pending.set(false);
                        executor.exit_code = 1;
                    }
                    // Bash runs a subshell with errexit active; a failing
                    // command exits the subshell with that status but the
                    // parent script continues. Catch ExitCode errors at the
                    // subshell boundary. `return N` inside a subshell
                    // likewise only ends the subshell with status N: the
                    // forked child longjmps to its own copy of
                    // execute_function's return_catch (return.def
                    // return_builtin) and exits N, so the function continues
                    // with $? = N (func.tests: `( return 5 ); status=$?`
                    // prints 5, 5).
                    let status = match body_result {
                        Ok(()) => executor.exit_code,
                        Err(ExecuteError::ExitCode(code))
                        | Err(ExecuteError::ExpansionFailure(code))
                        | Err(ExecuteError::FatalFunctionError(code))
                        | Err(ExecuteError::Return(code)) => code,
                        // rubash#5558: catch SIGPIPE death at the subshell
                        // boundary with status 141 and still run any EXIT trap
                        // registered inside the subshell (matching GNU bash).
                        Err(ExecuteError::BrokenPipe) => 141,
                        Err(error) => return Err(error),
                    };
                    body_status = Some(status);
                    // Only an intercepted kill marks a death. An ordinary
                    // `exit 143` must retain normal EXIT semantics. Take
                    // this layer's mark before the action can run another
                    // subshell and use the same delivery slot.
                    signal_death = executor.subshell_signal_death.take_if(|(depth, signal)| {
                        *depth == saved_depth + 1 && status == 128 + *signal
                    });
                    if signal_death.is_some_and(|(_, sig)| !executor.exit_trap_catches(sig)) {
                        return Ok(());
                    }
                    // rubash#2836 slice 4 (count shape rubash#2851):
                    // the stop-unwind's subshell arm. A child stopped by
                    // SIGTSTP inside this subshell set
                    // `stopped_loop_breaking = saved + live` (the
                    // single-child and pipeline job-control waits); the
                    // body has abandoned its remaining commands, and the
                    // subshell itself has NOT exited — so its EXIT trap
                    // must not run (GNU: a stopped subshell has not
                    // exited). Consume exactly one level here — the
                    // entry banked +1 for this boundary — so the parent
                    // list is unaffected unless an enclosing loop owns
                    // the remaining levels (same-line commands run,
                    // oracle-verified; a stop inside a subshell in a
                    // loop abandons the loop, jobs.c:4341-4343).
                    if executor.consume_stopped_loop_breaking() {
                        trap_result = None;
                        return Ok(());
                    }
                    // GNU execute_cmd.c runs the subshell's own EXIT trap
                    // (trap.c run_exit_trap) while the subshell state is
                    // still live: `( trap "echo T" EXIT; echo body )` prints
                    // body then T (niubash#70). reset_for_subshell cleared
                    // the inherited traps at entry, so a pending EXIT here
                    // can only have been registered by the body itself; a
                    // trap action that calls exit N replaces an ordinary
                    // exit status (bash exit_shell semantics).
                    // rubash#2246: the stdio node is consumed only when an
                    // EXIT trap action actually runs —
                    // run_exit_trap_for_status_with_output_redirects
                    // early-outs on exec_replaced and on a missing/empty
                    // EXIT action before touching it — so build it here,
                    // behind the same two verdicts (get_trap_action peeks
                    // with take_exit_trap's reset-disposition guard),
                    // instead of deep-cloning the whole command node for
                    // every subshell execution.
                    let trap_redirect_arg = if !executor.exec_replaced
                        && crate::builtins::trap::active_trap_action_ref(
                            &executor.shell_state.env_vars,
                            "EXIT",
                        )
                        .is_some()
                    {
                        trap_stdio_redirect_cmd = Some(subshell_stdio_redirect_cmd(redirect_cmd));
                        trap_stdio_redirect_cmd.as_ref()
                    } else {
                        None
                    };
                    let trap_status = if signal_death.is_some() && trap_redirect_arg.is_some() {
                        // GNU sig.c:590 termsig_handler resets the return
                        // context before run_exit_trap. The last completed
                        // command is the successful kill (kill.def:85).
                        // restore_flat_subshell restores the parent context.
                        executor.shell_state.function_depth = 0;
                        executor.shell_state.env_vars.remove("__RUBASH_IN_SOURCE");
                        0
                    } else {
                        status
                    };
                    trap_result = Some(executor.run_exit_trap_for_status_with_output_redirects(
                        trap_status,
                        trap_redirect_arg,
                    ));
                    Ok(())
                })
            })
        });
        let status = match result {
            Ok(()) => body_status.unwrap_or(self.exit_code),
            Err(error) => {
                if let Some(saved) = saved_fork_collapse {
                    self.subshell_fork_collapse.set(saved);
                }
                self.restore_flat_subshell(saved_state.clone());
                self.fd_table = saved_fd_table.clone();
                self.command_expansion_failed.set(saved_expansion_failed);
                self.exec_replaced = saved_exec_replaced;
                self.exit_trap_ran.set(saved_exit_trap_ran);
                return Err(error);
            }
        };
        // sig.c:555,646: a second fatal delivery during cleanup
        // kills the layer immediately. Otherwise kill_shell uses the
        // original signal regardless of the EXIT action's return value.
        let signal_death = self
            .subshell_signal_death
            .take_if(|(depth, _)| *depth == saved_depth + 1)
            .or(signal_death);
        let status = match (signal_death, trap_result) {
            (
                Some((_, signal)),
                None
                | Some(Ok(_))
                | Some(Err(
                    ExecuteError::ExitCode(_)
                    | ExecuteError::Return(_)
                    | ExecuteError::ExpansionFailure(_)
                    | ExecuteError::FatalFunctionError(_),
                )),
            ) => {
                // trap.c:1059 run_exit_trap contains DISCARD too. An
                // expansion failure in the action cannot abort the parent.
                self.evalerror_pending.set(false);
                self.nounset_force_eof.set(false);
                self.evalerror_subscript_pending.set(false);
                self.evalerror_failglob_pending.set(false);
                self.evalerror_arith_pending.set(false);
                self.evalerror_exit_toomany_pending.set(false);
                self.evalerror_line.set(None);
                128 + signal
            }
            (_, Some(Ok(trap_status))) => trap_status,
            (_, Some(Err(ExecuteError::BrokenPipe))) => 141,
            (_, Some(Err(error))) => {
                if let Some(saved) = saved_fork_collapse {
                    self.subshell_fork_collapse.set(saved);
                }
                self.restore_flat_subshell(saved_state.clone());
                self.fd_table = saved_fd_table.clone();
                self.command_expansion_failed.set(saved_expansion_failed);
                self.exec_replaced = saved_exec_replaced;
                self.exit_trap_ran.set(saved_exit_trap_ran);
                return Err(error);
            }
            (_, None) => status,
        };

        if let Some(saved) = saved_fork_collapse {
            self.subshell_fork_collapse.set(saved);
        }
        self.restore_flat_subshell(saved_state);
        self.fd_table = saved_fd_table;
        self.command_expansion_failed.set(saved_expansion_failed);
        self.exec_replaced = saved_exec_replaced;
        self.exit_trap_ran.set(saved_exit_trap_ran);
        // rubash#4181: the parent WAITS for the forked subshell child
        // (execute_cmd.c execute_in_subshell -> wait_for), and that
        // wait is a coproc disposal point (the notify_and_cleanup
        // inside wait_for, jobs.c:3494 -> coproc_reap) — a coproc
        // death recorded before the `( )` is retired before the next
        // command expands. The in-place region performs no real wait,
        // so record the emulated one, like the other whole-command
        // emulations (see note_emulated_foreground_wait).
        self.note_emulated_foreground_wait();
        // rubash#1461: report the death from the restored parent.
        if let Some((depth, signal)) = signal_death {
            let layer_pid = std::process::id().saturating_add(
                u32::try_from(depth.saturating_sub(self.bashpid_origin_depth)).unwrap_or(u32::MAX),
            );
            let text = self.signal_notice_command_text(cmd);
            self.note_child_signal_death(layer_pid, signal, text, true);
        }
        let finish_result = self.finish_compound_output_process_substitutions(group_outputs);
        // rubash#846 (GNU execute_cmd.c:1808-1833 execute_in_subshell): the
        // forked child lifts CMD_INVERT_RETURN off the direct body and flips
        // the adjudicated result — `( ! C>bad )` is 0 while a top-level
        // `! C>bad` is 1. Only the single-inverted-command body qualifies
        // (tcom is the direct body; a `!` nested in a list keeps its flag
        // into execute_command_internal and hits the :854 early return).
        // Consume the mark when flipping; otherwise leave it for an
        // enclosing `!` (`! ( C>bad )` suppresses) or the flat-loop backstop.
        let mut status = status;
        if self.compound_redirect_failed.get()
            && body.len() == 1
            && (body[0].inverted_command.is_some() || body[0].inverted)
        {
            self.take_compound_redirect_failed();
            status = invert_exit_status(status);
        } else {
            // Body-set marks die with the forked child (GNU
            // execute_in_subshell): the parent judges the region by status
            // only. (The region's OWN redirect failure returns before this
            // point, leaving the mark for an enclosing `!`.)
            self.compound_redirect_failed.set(false);
        }
        self.exit_code = status;
        finish_result?;
        self.exit_code = status;
        Ok(())
    }
}
