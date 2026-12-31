use super::super::*;
use super::command_status_produced_by_body;

impl Executor {
    pub(super) fn execute_ast_inner_body(
        &mut self,
        commands: &[CommandNode],
    ) -> Result<(), ExecuteError> {
        let mut index = 0;
        // rubash#2928: the physical line of the last top-level command
        // this walk flushed for — a newer line at a fresh-read
        // boundary is the next list (GNU parse.y shell_getc), a
        // same-line command is the same list and never flushes.
        let mut prev_top_line: Option<usize> = None;
        // GNU execute_cmd.c:1576 execute_in_subshell: the forked child's
        // whole mutable state is a copy of the parent's. The flat `( )`
        // region runs in place on this executor, so the boundary is the
        // saved ShellState clone — aliases, functions, scopes, positional
        // params, traps (env-carried), job bookkeeping and history all
        // restore wholesale. Since G-02 the cwd is a ShellState field, so
        // it restores with the clone too (it was a shared in-place process
        // resource before, niubash#100).
        let mut subshell_state: Option<crate::shell::ShellState> = None;
        // The fd table is executor state, outside ShellState: a forked
        // child's descriptor table is a copy, so `( exec 3<&- )` must not
        // close the parent's fd 3. Rc-shared endpoints still alias the same
        // open file description — reads in the subshell advance the shared
        // offset, matching fork().
        let mut subshell_fd_table: Option<crate::executor::fd_table::FdTable> = None;
        // rubash#1141: the FUNCTION_STDIN production schedule is executor
        // state too — saved with the region (a nested group's redirect
        // feed replaces FUNCTION_STDIN mid-region and clears it) and
        // restored at the boundary like the fd table.
        let mut subshell_timed_stdin: Option<Option<super::timed_input::SharedTimedInput>> = None;
        // rubash#720 form 1: the enclosing fork-collapse value to restore
        // when the flat region closes — Some only when the region opened
        // with a single-subshell-command body (execute_cmd.c:1799-1806 +
        // execute_cmd.c:662-663 erase this frame's :769 ERR wait).
        let mut saved_fork_collapse: Option<bool> = None;
        // GNU execute_cmd.c: `exit` and an errexit trigger unwind the shell
        // via jump_to_top_level (exit.def:152 EXITBLTIN, execute_cmd.c:1174
        // ERREXIT) — they are never a plain command status. The jump stops
        // only at a shell boundary. A flat `( )` region (f() ( list ) bodies
        // mark commands with `subshell`/`subshell_end`) is a boundary this
        // frame owns: absorb the status there, restore the parent state
        // saved at region entry, and resume past the region. Everywhere
        // else the jump keeps unwinding to the caller — an enclosing `( )`
        // command node (execute_subshell_command_with_redirects), pipeline
        // stage, command substitution, or the process top level.
        // The region-close check at the loop bottom is unreachable from the
        // ~20 early `continue` dispatch paths (background `&`, `time`,
        // `!`, alias-introduced compounds, ...), so a `subshell_end` command
        // executed through any of them left the saved parent state dropped
        // unrestored — leaking jobs, variables, aliases and every other
        // ShellState field into the parent (GNU: the forked child simply
        // exits; nothing crosses the boundary). Run the same close before
        // each early continue/return so the boundary is path-independent.
        macro_rules! close_subshell_region_if_ended {
            ($command:expr) => {
                if $command.subshell_end {
                    self.settle_discard_status();
                    self.evalerror_pending.set(false);
                    self.nounset_force_eof.set(false);
                    self.evalerror_subscript_pending.set(false);
                    self.evalerror_failglob_pending.set(false);
                    self.evalerror_arith_pending.set(false);
                    self.evalerror_exit_toomany_pending.set(false);
                    self.evalerror_line.set(None);
                    if let Some(saved_state) = subshell_state.take() {
                        self.restore_flat_subshell(saved_state);
                        // rubash#2851: the flat boundary consumes one
                        // stop-unwind level, like the node boundary
                        // (compound_exec.rs) — the entry banked +1 for
                        // this region. Without it a stop inside a
                        // function subshell body would leak its level
                        // into an enclosing loop (GNU continues there:
                        // the function frame's loop_level is 0).
                        // Saturating: a no-op when no stop is in flight.
                        self.consume_stopped_loop_breaking();
                        if let Some(saved) = subshell_fd_table.take() {
                            self.fd_table = saved;
                        }
                        if let Some(saved) = subshell_timed_stdin.take() {
                            self.timed_stdin = saved;
                        }
                        if let Some(saved) = saved_fork_collapse.take() {
                            self.subshell_fork_collapse.set(saved);
                        }
                        // rubash#720 form 2: GNU adjudicates the user
                        // subshell's completion ERR in the frame that waited
                        // (execute_cmd.c:769-778 run_error_trap after
                        // wait_for) — the forkless region closes here, so the
                        // wait-side fire belongs at every close path.
                        self.close_flat_region_err_adjudication(commands, index)?;
                        // rubash#4181: the parent's wait for the forked
                        // child is a coproc disposal point (jobs.c:3494
                        // notify_and_cleanup -> coproc_reap); the
                        // forkless region performs no real wait, so
                        // record the emulated one (see the node-form
                        // entry in compound_exec.rs).
                        self.note_emulated_foreground_wait();
                    }
                }
            };
        }
        macro_rules! handle_exit_code {
            ($code:expr, $command:expr) => {{
                let code = $code;
                if self.parse_error_occurred || subshell_state.is_none() {
                    return Err(ExecuteError::ExitCode(code));
                }
                self.exit_code = code;
                // The region is dead: fast-forward to its closing command.
                // If none exists the region is malformed — keep unwinding.
                while index + 1 < commands.len() && !commands[index + 1].subshell_end {
                    index += 1;
                }
                if index + 1 < commands.len() {
                    index += 1;
                } else if !$command.subshell_end {
                    return Err(ExecuteError::ExitCode(code));
                }
                if let Some(saved_state) = subshell_state.take() {
                    self.restore_flat_subshell(saved_state);
                    if let Some(saved) = subshell_fd_table.take() {
                        self.fd_table = saved;
                    }
                    if let Some(saved) = subshell_timed_stdin.take() {
                        self.timed_stdin = saved;
                    }
                    if let Some(saved) = saved_fork_collapse.take() {
                        self.subshell_fork_collapse.set(saved);
                    }
                    // rubash#720 form 2: the wait-side ERR fire belongs after
                    // the region restore and before the parent-side errexit
                    // adjudication — GNU's :769 run_error_trap precedes the
                    // :777 ERREXIT jump (execute_cmd.c:769-795).
                    self.close_flat_region_err_adjudication(commands, index)?;
                    // rubash#4181: the parent's wait for the forked
                    // child is a coproc disposal point (jobs.c:3494
                    // notify_and_cleanup -> coproc_reap); the forkless
                    // region performs no real wait, so record the
                    // emulated one (see close_subshell_region_if_ended).
                    self.note_emulated_foreground_wait();
                }
                // The dead subshell's status is a failing command status in
                // the parent: under `set -e` it exits the script unless the
                // command sits in a suppressing `!`/&&/|| context
                // (execute_cmd.c:1170-1175, set-e1.sub `(exit 17)`).
                if self.exit_code != 0
                    && crate::builtins::set::shell_option_enabled(
                        &self.shell_state.env_vars,
                        "errexit",
                    )
                    && self.suppress_errexit == 0
                    && !$command.inverted
                    && $command.and_or().is_none()
                {
                    // DE-06 (design 9.3; PLAN row 12): the parent
                    // frame's errexit adjudication of the dead
                    // region's status — park a selected `set -e`
                    // filter here, in the restored parent state,
                    // before the exit path runs. (The wait-side
                    // ERR fire above has already run, so the GNU
                    // trap-before-exit order holds.)
                    self.debugger_note_exception_site(
                        crate::debugger::ExceptionKind::Errexit,
                        self.exit_code,
                        None,
                    )?;
                    return Err(self.errexit_exit(self.exit_code));
                }
                // Resume past the region's closing command — the subshell
                // died at the exit, so its tail must not run.
                index += 1;
                continue;
            }};
        }

        while index < commands.len() {
            // rubash#1639: a foreground wait marked a SIGINT line
            // discard (fg_sigint_unwind): GNU wait_for throws to the
            // top-level reader, so the NEXT command of this list — at
            // any frame depth — never dispatches. Inside a flat `( )`
            // region the region first closes as a signal death
            // (fast-forward + restore, the handle_exit_code discipline)
            // because the region's saved parent state is this frame's
            // to restore; the throw then unwinds this frame too.
            if self.fg_sigint_unwind {
                self.fg_sigint_unwind = false;
                if subshell_state.is_some() {
                    while index + 1 < commands.len() && !commands[index + 1].subshell_end {
                        index += 1;
                    }
                    if let Some(saved_state) = subshell_state.take() {
                        self.restore_flat_subshell(saved_state);
                        if let Some(saved) = subshell_fd_table.take() {
                            self.fd_table = saved;
                        }
                        if let Some(saved) = subshell_timed_stdin.take() {
                            self.timed_stdin = saved;
                        }
                        if let Some(saved) = saved_fork_collapse.take() {
                            self.subshell_fork_collapse.set(saved);
                        }
                    }
                    self.exit_code = 130;
                }
                return Err(ExecuteError::SigintUnwind);
            }
            // rubash#2810: cooperative cancellation safe point — one
            // relaxed load per statement boundary, covering every
            // loop/eval/function body (they all funnel through this
            // walker). No signal path: no trap fires, no status is
            // synthesized. A flat `( )` region open in this frame is
            // closed like the SIGINT arm — the region's saved parent
            // state belongs to this frame, so the unwind restores it
            // before propagating HostCancelled (no 130; the host's
            // classification replaces any status synthesis).
            if self.host_cancel_requested() {
                if let Some(saved_state) = subshell_state.take() {
                    while index + 1 < commands.len() && !commands[index + 1].subshell_end {
                        index += 1;
                    }
                    self.restore_flat_subshell(saved_state);
                    if let Some(saved) = subshell_fd_table.take() {
                        self.fd_table = saved;
                    }
                    if let Some(saved) = subshell_timed_stdin.take() {
                        self.timed_stdin = saved;
                    }
                    if let Some(saved) = saved_fork_collapse.take() {
                        self.subshell_fork_collapse.set(saved);
                    }
                }
                return Err(ExecuteError::HostCancelled);
            }
            // rubash#2969: the same execute_cmd.c:635-636 gate for the
            // DEBUG-trap pending flags — a break/continue executed inside
            // a DEBUG trap action only SET loop_breaking/loop_continuing
            // (builtins/break.def:88/133); every command entered while a
            // flag stands is skipped whole (it neither runs nor fires
            // the trap), and the loop driver that owns this list
            // consumes one level after the body. Returning Ok abandons
            // the rest of the list, the stopped arm's shape below; the
            // flags are NOT consumed here — consumption is the driver's,
            // because GNU's flag survives the abandoned list and the
            // driver reads it after execute_command returns. A flat
            // `( )` region open in this frame closes first: the restore
            // reverts the ShellState, so a flag set inside the region
            // dies with it (the forked child's copy never reaches the
            // parent's loops), while a flag banked before the region
            // node was entered can never be standing here — this gate
            // would have abandoned the list at that node already.
            if self.loop_control_pending() {
                if let Some(saved_state) = subshell_state.take() {
                    self.restore_flat_subshell(saved_state);
                    if let Some(saved) = subshell_fd_table.take() {
                        self.fd_table = saved;
                    }
                    if let Some(saved) = subshell_timed_stdin.take() {
                        self.timed_stdin = saved;
                    }
                    if let Some(saved) = saved_fork_collapse.take() {
                        self.subshell_fork_collapse.set(saved);
                    }
                }
                return Ok(());
            }
            // rubash#2838: GNU execute_cmd.c:635 execute_command_internal —
            // while `breaking` stands, no further command executes. A
            // SIGTSTP stop in this list set the count (see the
            // job-control foreground wait); the loop driver that owns
            // this list consumes one level post-body (or the while/until
            // test-side exit) and abandons the loop. Return Ok with the
            // stopped job's 148 status already in exit_code — the driver
            // reads it as the body's status.
            //
            // rubash#2851: the count CAN be set with a flat `( )`
            // region open in this frame — the subshell job-control gate
            // requires subshell_depth > 0 (the slice-4 arm) — so the
            // early return must cross that boundary here: restore the
            // parent state the entry saved (else the region's
            // loop_depth/subshell_depth/job_control leak into the
            // parent) and consume one level for it (the entry banked
            // +1). The node-form boundary closes in its own function
            // after the nested walk returns, so this arm only fires for
            // a flat region open HERE; a stop in the region's closing
            // command instead reaches the normal/macro close below.
            // No ERR adjudication: a stopped subshell has not completed
            // (like the node boundary skipping its EXIT trap).
            if self.stopped_loop_breaking > 0 {
                if let Some(saved_state) = subshell_state.take() {
                    self.restore_flat_subshell(saved_state);
                    self.consume_stopped_loop_breaking();
                    if let Some(saved) = subshell_fd_table.take() {
                        self.fd_table = saved;
                    }
                    if let Some(saved) = subshell_timed_stdin.take() {
                        self.timed_stdin = saved;
                    }
                    if let Some(saved) = saved_fork_collapse.take() {
                        self.subshell_fork_collapse.set(saved);
                    }
                }
                return Ok(());
            }
            let command = &commands[index];
            // rubash#439: the expansion-failure mark belongs to ONE command.
            // Reset before each iteration so a previous command's expansion
            // error never suppresses the ERR trap this command earns by
            // failing (GNU run_error_trap is per execute_simple_command).
            self.command_expansion_failed.set(false);
            // rubash#2117: same one-command lifetime — a dispatch-level
            // ERR-trap fire (and POSIX rescue) belongs to one command.
            self.err_trap_fired_at_dispatch.set(false);
            self.err_trap_function_call = None;
            // rubash#1164: sample was_error_trap for THIS command before it
            // executes (execute_cmd.c:914) — adjudication below and inside
            // dispatch consults the sample, so a trap this command installs
            // (e.g. in a function body) cannot fire for the command itself.
            // rubash#349: this sample runs once per command; the borrowing
            // probe is the allocation-free form of the same verdict
            // (get_trap_action + non-empty guard) — no reset-set build, no
            // key format, no action clone on the floor path.
            self.err_trap_armed_sample.set(Some(
                crate::builtins::trap::active_trap_action_ref(&self.shell_state.env_vars, "ERR")
                    .is_some(),
            ));
            // issue #485: the comsub $? overlay (word_expansion_comsub_exit)
            // belongs to ONE command's word expansion, exactly like GNU's
            // last_command_exit_value write in subst.c command_substitute —
            // the next command commits its own status, so clear the overlay
            // here or `echo $(false) $?; true; echo $?` would still see the
            // stale substitution status.
            self.word_expansion_comsub_exit.set(None);
            // eval.c:178 + shell.c:183: current_command_number increments
            // once per reader-loop command list, BEFORE it executes; `\#`
            // in ${var@P} reads the counter (parse.y:6568-6574). This
            // depth-1 walk IS the reader's list sequence for every driver
            // (script-file lines/groups, interactive accepted lines, stdin
            // groups); nested walks (source/eval/comsub bodies — entered
            // while the execution lock was already held) run INSIDE an
            // executing list and stay frozen at the inherited value (WSL
            // GNU 5.3.0: sourced lines all print the source line's number).
            // `bash -c` never enters reader_loop (shell.c run_one_command),
            // hence the command_string_mode suppression. One source line is
            // ONE GNU list (read_command gathers `a; b` together), so the
            // counter steps only when the node's line changes.
            if self.evalerror_exec_depth.get() == 1
                && subshell_state.is_none()
                && !self.command_string_mode.get()
            {
                let node_line = command.line;
                let is_new_list = match (node_line, self.reader_last_list_line.get()) {
                    (Some(line), Some(previous)) => line != previous,
                    _ => true,
                };
                if is_new_list {
                    self.shell_state.command_number += 1;
                }
                if let Some(line) = node_line {
                    self.reader_last_list_line.set(Some(line));
                }
            }
            // GNU execute_cmd.c:652-656: `!` adds CMD_IGNORE_RETURN to the
            // command under exit_immediately_on_error, so its status never
            // satisfies errexit. The grouped drivers re-check
            // `status != 0 && errexit` per complete command without seeing
            // node flags, so record here whether the last top-level command
            // was inverted. Only depth-1 nodes outside a flat `( )` region
            // count — a `!` inside `(...)` or a nested list inverts its own
            // command, not the group's (GNU: `( ! true )` still exits).
            if self.evalerror_exec_depth.get() == 1 && subshell_state.is_none() {
                self.last_command_inverted.set(
                    (command.inverted || command.inverted_command.is_some())
                        && command.and_or().is_none(),
                );
            }
            // rubash#1497: stamp the final -c unit's last top-level
            // command dispatch (GNU builtins/evalstring.c:126
            // should_suppress_fork + execute_cmd.c:5813: the last
            // command of a -c string replaces the shell process when it
            // is a plain external command). The stamp is consumed at
            // the spawn site; nested walks clear it (execute_ast_inner),
            // so only this node's own spawn can observe it.
            // rubash#3932: a background-wrapper respawn child is GNU's
            // async fork child — execute_cmd.c:4553 marks CMD_NO_FORK
            // there unconditionally and an async command never takes
            // the exec-replacement face — so the -c tail stamp stays
            // disarmed and the async arm below governs the seam.
            if self.exec_replace_final_frame.get()
                && self.evalerror_exec_depth.get() == 1
                && !crate::signals::background_wrapper_role_armed()
            {
                let armed = index + 1 == commands.len()
                    && subshell_state.is_none()
                    && Self::exec_replace_shape_ok(command, commands.len() == 1);
                if armed {
                    let stamp = self.exec_replace_stamp_counter.get() + 1;
                    self.exec_replace_stamp_counter.set(stamp);
                    self.exec_replace_dispatch_stamp.set(stamp);
                    // rubash#1497: freeze the SHLVL the spawn-site
                    // adjustment must read (see
                    // exec_replace_shlvl_snapshot) before this command's
                    // own prefix assignments are committed.
                    self.exec_replace_shlvl_snapshot
                        .set(Some(self.current_shlvl_value()));
                } else {
                    self.exec_replace_dispatch_stamp.set(0);
                    self.exec_replace_shlvl_snapshot.set(None);
                }
            }
            // rubash#3932: arm the nofork-face spawn stamp at the walk's
            // qualifying tail — GNU marks the subshell body's command
            // before it dispatches (execute_cmd.c:1799-1806), and an
            // earlier body node's plain spawn takes the forked face
            // (live level), so the stamp disarms at every non-tail node.
            // The seam applies the trap gate at spawn time, which is
            // exactly when GNU's optimize_connection_fork re-consults
            // should_suppress_fork for a connection's second operand
            // (execute_cmd.c:2886/2956): a trap armed by an earlier body
            // command blocks the mark (a `trap 'x' EXIT` inside the body
            // keeps the live level; a parent-set trap is invisible — the
            // forked child reset it, trap.c:1480 reset_signal_handlers).
            if self.nofork_spawn_body_candidate.get() {
                let is_tail = index + 1 == commands.len();
                let allows_redirects = self.nofork_spawn_face_allows_redirects.get();
                let qualifies = if commands.len() == 1 {
                    Self::nofork_spawn_body_tail_ok(commands, allows_redirects)
                } else {
                    Self::nofork_spawn_simple_shape_ok(command, allows_redirects)
                };
                if is_tail && qualifies {
                    let stamp = self.nofork_spawn_stamp_counter.get() + 1;
                    self.nofork_spawn_stamp_counter.set(stamp);
                    self.nofork_spawn_dispatch_stamp.set(stamp);
                } else {
                    self.nofork_spawn_dispatch_stamp.set(0);
                }
            }
            // rubash#4446: in a body walk (paren/comsub/procsub), a
            // subshell node that is the body's SOLE command carries
            // GNU's whole-body fork-suppression mark
            // (optimize_subshell_command), so the layer it creates is
            // transparent for spawn parentage; the paren dispatch
            // consumes this one-shot. (Outside the candidate block:
            // the candidate flag is false precisely when the tail is
            // a subshell rather than a simple command.)
            if self.nofork_spawn_body_walk.get()
                && commands.len() == 1
                && command.subshell_command.is_some()
            {
                self.nofork_spawn_tail_chain.set(true);
            }
            // rubash#3932: the wrapper respawn child replays the face its
            // payload transported (see the spawn site's
            // BACKGROUND_WRAPPER_PAYLOAD_FACE_KEY). `simple`: GNU's
            // forked async child marks CMD_NO_FORK unconditionally
            // (execute_cmd.c:4553) — redirects ride the resolved stdio
            // and no trap gate applies. `subshell`: an absorbed
            // `( list )` body replays the subshell mark
            // (execute_cmd.c:1799-1806) — redirects block and the seam
            // re-checks the trap state at spawn (the wrapper child's own
            // trap table carries the fork reset, trap.c
            // reset_or_restore_signal_handlers). `compound`: a group /
            // for / if body GNU never marks (optimize_subshell_command
            // requires cm_simple, execute_cmd.c:1756) — the live level.
            // rubash#4046: face 4 (the async compound root's one-shot
            // RX_ACTIVE redirect verdict) must NOT qualify for the
            // nofork arm either — exactly the face-0 live level — so
            // the block below runs only for the genuine nofork faces
            // 1/2/3; admitting 4 would also clobber the body-candidate
            // stamp a nested subshell's tail just armed above.
            let payload_face = self.respawn_payload_face.get();
            if matches!(payload_face, 1..=3) {
                let is_tail = index + 1 == commands.len() && subshell_state.is_none();
                let qualifies = match payload_face {
                    // simple: the forked async child's unconditional mark
                    // (execute_cmd.c:4553) — redirects ride the resolved
                    // stdio, no trap gate.
                    1 => {
                        self.nofork_spawn_face_unconditional.set(is_tail);
                        self.nofork_spawn_face_allows_redirects.set(true);
                        is_tail && Self::nofork_spawn_async_simple_shape_ok(command)
                    }
                    // subshell: the absorbed `( list )` body replays the
                    // paren face (execute_cmd.c:1799-1806) — redirects
                    // block, the seam re-checks traps at spawn.
                    2 => {
                        self.nofork_spawn_face_unconditional.set(false);
                        self.nofork_spawn_face_allows_redirects.set(false);
                        is_tail && Self::nofork_spawn_body_tail_ok(commands, false)
                    }
                    // procsub: should_suppress_fork passes the PROCSUB
                    // bit (evalstring.c:106-117), so redirects ride.
                    3 => {
                        self.nofork_spawn_face_unconditional.set(false);
                        self.nofork_spawn_face_allows_redirects.set(true);
                        is_tail && Self::nofork_spawn_body_tail_ok(commands, true)
                    }
                    _ => false,
                };
                if is_tail && qualifies {
                    let stamp = self.nofork_spawn_stamp_counter.get() + 1;
                    self.nofork_spawn_stamp_counter.set(stamp);
                    self.nofork_spawn_dispatch_stamp.set(stamp);
                } else {
                    self.nofork_spawn_dispatch_stamp.set(0);
                }
            }
            // GNU parse.y/eval.c: a syntax error inside a command
            // substitution is a read-time failure of the enclosing command —
            // the parser recovered at the `)`, so the command itself still
            // ran (comsub-posix6.sub `$( esac ...)` prints the `*)` branch's
            // `ok 2`), but no further commands execute (`echo we should not
            // see this` is skipped and the shell exits 2). The substitution
            // already emitted its diagnostic at expansion time; the list
            // just stops here, including paths the simple-command check in
            // execute_command never reached (case patterns, compound
            // commands).
            if self.last_command_substitution_parse_error.get() {
                // A BACKTICK body's parse error is contained in the
                // substituted child (GNU subst.c parse_and_execute; issue
                // #515) — clear the latch and keep reading; the `$(`-body
                // read-time failure still stops the list.
                if self
                    .last_command_substitution_parse_error_backtick
                    .replace(false)
                {
                    self.last_command_substitution_parse_error.set(false);
                } else {
                    self.mark_parse_error();
                    // rubash#2787: the abort status is the driver's —
                    // 127 for a top-level `-c` string (shell.c:1471
                    // FORCE_EOF remap), 2 for file/stdin readers and
                    // contained children.
                    return Err(ExecuteError::ExitCode(
                        self.comsub_parse_error_abort_status(),
                    ));
                }
            }
            // GNU expr.c evalerror -> jump_to_top_level (DISCARD): while an
            // evalerror abort is pending, a nested command list unwinds
            // silently and the reader-level loop discards the rest of the
            // failing command's list — the commands sharing its source
            // line (`a[$x]=v; echo after` never prints `after`).
            if self.evalerror_pending.get() {
                // An evalerror raised INSIDE a `( )` subshell reaches only
                // that subshell's own top level: GNU forked it, so
                // jump_to_top_level(DISCARD) discards the subshell's
                // remaining commands and the parent list continues
                // (`( a[$bad]=v; echo skipped ); echo after` prints
                // `after` — verified GNU 5.3). The subshell's commands share
                // this flat list, so discard forward and let the boundary
                // marker restore the saved parent state.
                if subshell_state.is_some() {
                    if command.subshell_end {
                        self.settle_discard_status();
                        if let Some(saved_state) = subshell_state.take() {
                            self.restore_flat_subshell(saved_state);
                            if let Some(saved) = subshell_fd_table.take() {
                                self.fd_table = saved;
                            }
                            if let Some(saved) = subshell_timed_stdin.take() {
                                self.timed_stdin = saved;
                            }
                            if let Some(saved) = saved_fork_collapse.take() {
                                self.subshell_fork_collapse.set(saved);
                            }
                            // rubash#1541: a `( )` region closed by the
                            // no_args DISCARD inside a command-substitution
                            // body takes the folded status 1, not the pre-set
                            // EX_BADUSAGE 2 — the region's forked child
                            // inherits the body's parse_and_execute frame
                            // (see discard_fold_frame). At the main level
                            // the same region keeps 2 (execute_in_subshell,
                            // execute_cmd.c:1821-1825). Only the too-many
                            // class pre-sets 2; every other DISCARD class
                            // here already carries 1.
                            // rubash#2439: the `-c` process framing folds
                            // the same way (run_one_command's
                            // parse_and_execute catch, shell.c:1477):
                            // `bash -c '(suspend foo); echo rc=$?'` gives
                            // the region status 1, a script file gives 2.
                            if self.evalerror_exit_toomany_pending.get()
                                && (self.discard_fold_frame()
                                    || self.shell_state.env_vars.contains_key("__RUBASH_IS_C"))
                            {
                                self.exit_code = 1;
                            }
                            // rubash#720 form 2: the evalerror DISCARD aborts
                            // the forked subshell with status 1 and the
                            // parent's :769 wait-side ERR adjudication still
                            // runs (rubash#439: the parent judges by status).
                            self.close_flat_region_err_adjudication(commands, index)?;
                        }
                        self.evalerror_pending.set(false);
                        self.nounset_force_eof.set(false);
                        self.evalerror_subscript_pending.set(false);
                        self.evalerror_failglob_pending.set(false);
                        self.evalerror_arith_pending.set(false);
                        self.evalerror_exit_toomany_pending.set(false);
                        self.evalerror_line.set(None);
                    }
                    index += 1;
                    continue;
                }
                // The subshell-boundary error arm already tore the subshell
                // down (subshell_state is None) but left this list's closing
                // marker behind: skip the marker and end the abort — GNU's
                // jump_to_top_level(DISCARD) cannot cross the forked
                // subshell boundary, so same-line parent commands still run
                // (`( a[\" \"]=v ); echo after` prints `after`).
                if command.subshell_end {
                    self.evalerror_pending.set(false);
                    self.nounset_force_eof.set(false);
                    self.evalerror_subscript_pending.set(false);
                    self.evalerror_failglob_pending.set(false);
                    self.evalerror_arith_pending.set(false);
                    self.evalerror_exit_toomany_pending.set(false);
                    self.evalerror_line.set(None);
                    index += 1;
                    continue;
                }
                if self.evalerror_exec_depth.get() > 1
                    && (self.eval_list_depth.get() != Some(self.evalerror_exec_depth.get())
                        || self.evalerror_exit_toomany_pending.get())
                {
                    // Nested function/loop/subshell bodies unwind silently on
                    // abort — except the eval'd top list itself (rubash#637):
                    // GNU's parse_and_execute loops per line inside eval, so
                    // falling through lets the normal line-skip logic run
                    // later lines and eval return their status. The exit
                    // too-many class is the exception to that exception
                    // (rubash#705): no_args' top_level_cleanup pops every
                    // parse_and_execute level including the eval'd one, so
                    // the WHOLE eval'd string is abandoned (`eval "exit 1 2
                    // \necho IN"` never prints IN — probe V2) and the
                    // pending discard keeps unwinding to the reader.
                    self.settle_discard_status();
                    return Ok(());
                }
                if self.evalerror_line.get().is_none() {
                    self.evalerror_line.set(self.reader_command_line.get());
                    // GNU shell.c:1477 (jump catch, case DISCARD):
                    // `return last_command_exit_value = 1;` — the reader
                    // observes the unwound abort before anything else runs,
                    // so $? is 1 no matter which compound shape carried the
                    // failure (an `if` whose condition died never completes
                    // and cannot leave its own 0). A nounset subscript trap
                    // is FORCE_EOF, not DISCARD (rubash#639, shell.c:1471):
                    // recompute the context status here (127 at the `-c`
                    // top level, 1 in script mode) so no intermediate
                    // exit-code write between the trap and the abandon can
                    // downgrade it.
                    if self.nounset_force_eof.replace(false) {
                        self.exit_code = self.expansion_fatal_status();
                    } else {
                        self.exit_code = 1;
                    }
                    // rubash#705: the exit too-many class leaves 2, not the
                    // plain DISCARD 1 — no_args ran set_exit_status
                    // (EX_BADUSAGE) before its jump, and the reader keeps a
                    // non-zero value (eval.c:115-117 only rewrites a zero).
                    // Consumed here: the eval'd list already unwound whole
                    // (the nested check above), so no eval boundary owns
                    // this class.
                    // rubash#705: the exit too-many class leaves 2, not the
                    // plain DISCARD 1 — no_args ran set_exit_status
                    // (EX_BADUSAGE) before its jump, and the reader keeps a
                    // non-zero value (eval.c:115-117 only rewrites a zero).
                    // Consumed here: the eval'd list already unwound whole
                    // (the nested check above), so no eval boundary owns
                    // this class. The `-c` stop below rides THIS class
                    // only — the other discard classes keep GNU's
                    // line-contained shape under `-c` (probe G1:
                    // `bash -c 'shopt -s failglob; set -- nope*\necho
                    // after'` prints after).
                    if self.evalerror_exit_toomany_pending.replace(false) {
                        self.exit_code = 2;
                        // rubash#705: under `-c` the discard never returns to
                        // this reader — no_args' top_level_cleanup unwound
                        // every parse_and_execute level and shell.c:1477
                        // run_one_command's DISCARD catch ends the shell with
                        // status 1, dropping every remaining command of the
                        // -c string regardless of line (probe P2: `bash -c
                        // 'exit 1 2\necho AFTER'` prints nothing more).
                        // Contained inside a `( )` region — GNU's forked
                        // subshell never sees the -c catch (probe P6). The
                        // Err converts through script_driver's execute_ast
                        // arm: exit_jump_pending stops any grouped read and
                        // finish_shell runs the EXIT trap with $?=1 (probe
                        // T1).
                        if self.evalerror_exec_depth.get() == 1
                            && subshell_state.is_none()
                            && (self.shell_state.env_vars.contains_key("__RUBASH_IS_C")
                                || self.discard_fold_frame())
                        {
                            self.evalerror_pending.set(false);
                            self.evalerror_line.set(None);
                            return Err(ExecuteError::ExitCode(1));
                        }
                    }
                    // The subscript class served its purpose once the abandon
                    // fires (rubash#637) — except anywhere inside an eval
                    // string, whose boundary (not this block) owns
                    // absorption: consuming here would starve it, and the
                    // same-line skip below still runs. Functions called
                    // inside eval keep the mark for the eval boundary for
                    // the same reason; nested silent unwinds return before
                    // this block either way.
                    if self.eval_list_depth.get().is_none() {
                        self.evalerror_subscript_pending.set(false);
                    }
                }
                let boundary = self.evalerror_line.get();
                if std::env::var("RUBASH_DEBUG_EVALERR").is_ok() {
                    eprintln!(
                        "EVALERR-SKIP? cmd.line={:?} boundary={:?} reader={:?}",
                        command.line,
                        boundary,
                        self.reader_command_line.get()
                    );
                }
                // The discard boundary is the LOGICAL line (GNU abandons
                // the reader's whole current list): commands joined by
                // backslash-newline continuations share it even though
                // their physical lines differ (rubash#411).
                let command_list_line = command.logical_line.or(command.line);
                if boundary.is_some() && command_list_line == boundary {
                    index += 1;
                    continue;
                }
                self.evalerror_pending.set(false);
                self.nounset_force_eof.set(false);
                self.evalerror_subscript_pending.set(false);
                self.evalerror_failglob_pending.set(false);
                self.evalerror_arith_pending.set(false);
                self.evalerror_exit_toomany_pending.set(false);
                self.evalerror_line.set(None);
                // rubash#4159: the DISCARD is settled here — the next
                // command runs. The failing command's arithmetic
                // expansion-error latches are part of that settlement:
                // they are a per-command verdict for
                // abort_on_expansion_errors, but the redirect-gate scan
                // latches them after the owning command's funnel has
                // passed, so they are still standing. Left latched, the
                // next command's own funnel would consume them as ITS
                // failure and discard a command GNU runs (the discard
                // would eat one command past its list, contra
                // jump_to_top_level (DISCARD), eval.c:111 — only the
                // failing command's own list is abandoned).
                self.shell_state.arithmetic_expansion_error.set(false);
                self.shell_state.arithmetic_fatal_error.set(false);
                self.shell_state.arithmetic_nounset_error.set(false);
            }
            // Resolved once here and reused by the `-n` gates below (the
            // dispatch branch already needed this lookup per command).
            let noexec = self.noexec_enabled();
            if self.evalerror_exec_depth.get() == 1 {
                // rubash#1494: one tick of the notification-lag clock per
                // top-level reader command; the refresh below applies
                // deferred job-state marks once they are a full command
                // old (GNU waitchld lag).
                self.shell_state.job_table.note_reader_command();
                self.reader_command_line
                    .set(command.logical_line.or(command.line));
                // rubash#353: record the locale in effect when this SOURCE
                // LINE is first reached at reader level — the locale GNU's
                // parser would decode the line's `$'...'` backslash-u
                // escapes under (GNU reads newline-terminated lists one at
                // a time; the first command of a line fixes the read-time
                // locale for every word the reader pulls in that list).
                // rubash#353's record feeds `$'...'` re-derivation at
                // EXPANSION time; `-n` never expands (and noexec is sticky),
                // so the per-command insert is dead state there.
                if let Some(line) = command.line {
                    if !noexec {
                        self.line_lex_locales
                            .borrow_mut()
                            .entry(line)
                            .or_insert_with(crate::locale::locale_name);
                        // rubash#2772: same first-reach record for the
                        // extquote state — the state GNU's parser applies
                        // to this line's `$'...'` translation verdicts
                        // (parse.y:4053's extended_quote gate is evaluated
                        // when the line is READ, and the first command of
                        // the line fixes it for the whole list).
                        self.line_lex_extquotes
                            .borrow_mut()
                            .entry(line)
                            .or_insert_with(|| {
                                crate::builtins::shopt::option_enabled(
                                    &self.shell_state.env_vars,
                                    "extquote",
                                )
                            });
                    }
                }
                // GNU eval.c:181 (reader_loop ONLY — evalstring.c's
                // parse_and_execute does not clear it): stdin_redir is
                // cleared before each top-level command, so a redirected
                // control structure's flag never leaks into the next
                // command. A subshell clone's outermost walk also lands
                // at exec_depth 1 — but its body is a pre-parsed element
                // list, never a reader loop, and GNU's forked element
                // child keeps the flag its dispatch set (execute_cmd.c:
                // 4570 `|= pipe_in`, the :826/:1733 assigns). Skip the
                // clear on clones: subshell_depth > 0 marks them (the
                // in-place ( )/`{ }` regions run on this executor at
                // walk depth >= 2, so they never reach this line).
                if self.shell_state.subshell_depth.get() == 0 {
                    self.shell_state.stdin_redir.set(false);
                }
                // rubash#846: same per-command hygiene for the
                // compound-redirect-failure mark — a stale mark (set by a
                // previous command whose `!` consult never ran) must never
                // suppress the next command's flip. Nested scopes clear at
                // their own fork/call boundaries.
                self.compound_redirect_failed.set(false);
            }
            {
                let _t = super::exec_profile::PhaseTimer::new(&super::exec_profile::P_JOBS);
                // GNU has no "referenced by the next command" protection for
                // dead coprocs: cleanup_dead_jobs -> coproc_reap (jobs.c:
                // 1342) disposes every COPROC_DEAD entry through
                // coproc_dispose -> coproc_unsetvars (execute_cmd.c:2166,
                // :2450) — <name> and <name>_PID unbind unconditionally, so
                // `cat <&${A[0]}` for a reaped coproc reports `ambiguous
                // redirect` (rubash#1023).
                //
                // `-n`: GNU eval.c parse_command runs only
                // run_pending_traps(); notify_and_cleanup (eval.c:236-238) is
                // interactive-reader-only and reaping lives in the
                // execute_command wait paths, so the trap dispatch below
                // stays and these two do not run.
                if !noexec {
                    self.refresh_background_jobs()?;
                }
                self.run_pending_signal_traps()?;
                // rubash#2928: the signal-death notice does NOT print
                // here. GNU's notify fires when the reader pulls the
                // next LIST (parse.y:2524 shell_getc ->
                // notify_and_cleanup), never between the commands of one
                // list — eval.c:355's notify is interactive-reader-only,
                // and execute_cmd.c:2884's is gated on job control +
                // interactive, so neither covers a non-interactive
                // `-c`/script run. The print now rides the read: the
                // walk-start flush in execute_ast_inner_walk, the
                // line-change flush below, the `jobs` builtin's own
                // notify (jobs.def:141,172), and the stream-end flush.
                // The reap above stays per-command (GNU waitchld lag,
                // rubash#1494/#2529): only the PRINT moves.
            }
            // rubash#2928: the line-change flush — a top-level command
            // on a NEWER physical line at a fresh-read boundary is the
            // next list, so deaths the reap above just recorded print
            // now, stamped with this line (the line being read). A
            // `;`-joined command on the same line is the same list and
            // never flushes. `-n` runs no notify (GNU eval.c:236-238).
            // Nested walks never reach here as a fresh read (their own
            // at_discard_boundary is false); the tracker is per-walk,
            // so a nested walk's lines never move it.
            if !noexec && self.at_discard_boundary() {
                if let Some(line) = command.logical_line.or(command.line) {
                    if prev_top_line.is_some_and(|previous| line > previous) {
                        self.report_pending_signal_notices_at_line(line)?;
                    }
                    prev_top_line = Some(line);
                }
            }
            let _t_chain = super::exec_profile::PhaseTimer::new(&super::exec_profile::P_CHAIN);
            // GNU `line_number` advances only while the reader parses each
            // top-level command — the ambient line a while/if/group command
            // runs under is its own parse-end line. Inside a pre-parsed
            // body (depth > 1) the ambient stays frozen at whatever the
            // enclosing command established.
            if self.evalerror_exec_depth.get() == 1 {
                self.ambient_line.set(command.end_line.or(command.line));
            }
            self.set_current_line(command);
            if noexec {
                // GNU shell.c/parse.y: `-n` (noexec) skips execution but the
                // reader still parses each command — parse-time diagnostics
                // (heredoc EOF warnings, syntax errors, unclosed compounds)
                // fire exactly as execute_command's preamble reports them.
                // Skipping them left `bash -n` silently accepting malformed
                // scripts (unclosed `if`/`case`/`{` reported nothing, rc 0).
                self.report_command_heredoc_errors(command)?;
                if !self.command_parse_diagnostics(command)? {
                    self.exit_code = 0;
                }
                if command.subshell_end {
                    if let Some(saved_state) = subshell_state.take() {
                        self.restore_flat_subshell(saved_state);
                        if let Some(saved) = subshell_fd_table.take() {
                            self.fd_table = saved;
                        }
                        if let Some(saved) = subshell_timed_stdin.take() {
                            self.timed_stdin = saved;
                        }
                        // No ERR adjudication here: GNU -n executes nothing,
                        // so no subshell completion status can exist to
                        // adjudicate (run_error_trap gates on exec_result).
                        if let Some(saved) = saved_fork_collapse.take() {
                            self.subshell_fork_collapse.set(saved);
                        }
                    }
                }
                index += 1;
                continue;
            }

            // A `subshell`-flagged command opens this frame's flat `( )`
            // region (f() ( list ) bodies): save the parent state BEFORE any
            // dispatch runs it, so compound commands inside the region get
            // the same isolation as the simple-command path below — GNU
            // executes the whole list in the forked subshell
            // (execute_cmd.c:1576 execute_in_subshell).
            if command.subshell && subshell_state.is_none() {
                // rubash#720 form 2: GNU's fork preamble (execute_cmd.c:703-710)
                // fixes the_printed_command_except_trap to make_command_string
                // of the subshell when a user subshell forks with the ERR trap
                // armed — both parent-side fires (:769 for the region, :1000
                // for the function call returning its status) then report that
                // text as BASH_COMMAND. Stamp it BEFORE the wholesale clone so
                // the boundary restore keeps it; the body's in-process
                // mutations die with the restore the way the forked child's
                // copy died with the child.
                if crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, "ERR")
                    .is_some()
                {
                    let close_index = (index..commands.len())
                        .find(|candidate| commands[*candidate].subshell_end)
                        .unwrap_or(index);
                    let region_text =
                        crate::executor::command_text::flat_subshell_region_source_text(
                            &commands[index..=close_index],
                        );
                    self.shell_state
                        .env_vars
                        .insert("__RUBASH_LAST_COMMAND".to_string(), region_text.clone());
                    self.shell_state
                        .env_vars
                        .insert("__RUBASH_CURRENT_COMMAND".to_string(), region_text);
                }
                subshell_state = Some(self.shell_state.save_for_in_place_child());
                subshell_fd_table = Some(self.fd_table.saved_table());
                // rubash#4181: GNU execute_cmd.c:1713-1715 — the forked
                // child closes every coproc endpoint (coproc_closeall),
                // so the region's live table drops them here; the saved
                // table above restores the parent's at the boundary.
                // Same step as the node-form entry in compound_exec.rs.
                self.fd_table.close_coproc_endpoints_for_subshell();
                subshell_timed_stdin = Some(self.timed_stdin.clone());
                // rubash#2851: bank the enclosing loop depth across
                // the boundary (see the field doc on ShellState): the
                // stop-unwind count is `saved + live`, and this
                // boundary consumes one level on close, so the entry
                // banks `live + 1`. Accumulated AFTER the saved clone
                // (the restore reverts it to the enclosing frame's
                // value) and BEFORE the compat-gated reset below; NOT
                // compat-gated — the parent's wait verdict
                // (jobs.c:4341-4343) needs the depth at any compat
                // level.
                self.shell_state.subshell_saved_loop_depth += self.shell_state.loop_depth + 1;
                // GNU execute_cmd.c:1641-1642 (execute_in_subshell): the
                // loop_level reset is compat-gated — `if
                // (shell_compatibility_level > 44) loop_level = 0;`. At
                // compat44 and below the child INHERITS the loop depth:
                // break/continue there are meaningful and end only the
                // child's own list. In the split depth model the depth
                // crosses as inherited_loop_depth (the command-
                // substitution transfer), so the builtin validates
                // against it while its unwind stops at this region's
                // boundary (audit B4-F07).
                if crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) > 44 {
                    self.shell_state.loop_depth = 0;
                    self.shell_state.inherited_loop_depth = 0;
                } else {
                    self.shell_state.inherited_loop_depth += self.shell_state.loop_depth;
                    self.shell_state.loop_depth = 0;
                }
                crate::builtins::trap::reset_for_subshell_child(&mut self.shell_state.env_vars);
                let old_depth = self.shell_state.subshell_depth.get();
                self.shell_state.subshell_depth.set(old_depth + 1);
                // execute_in_subshell (execute_cmd.c:1636-1637): the
                // region is "neither login nor interactive" — record the
                // login reset alongside the depth bump so builtins that
                // consult the effective login state (logout,
                // builtins/exit.def:83) see it; the region's saved state
                // clone above reverts it at the boundary (rubash#2438).
                self.shell_state.subshell_login_cleared.set(true);
                // jobs.c:5356-5366 without_job_control (via
                // execute_in_subshell): the region also starts with
                // the job_control variable erased, while the monitor
                // flag letter stays in `$-`; a `set -m` inside the
                // region re-arms it through flags.c:257
                // (rubash#2487). The saved state clone reverts this
                // with every other boundary write above.
                self.shell_state.job_control.set(false);
                // rubash#2897: without_job_control's other half —
                // delete_all_jobs(0) (jobs.c:5363) gives the forked
                // child an EMPTY job list and no claim on the
                // parent's children. Set the parent's child-process
                // state aside (restored by restore_flat_subshell) and
                // clear the job table, like the node-form entry in
                // compound_exec.rs.
                self.push_subshell_process_save(old_depth);
                self.shell_state.job_table.clear_for_subshell();
                // rubash#1493: record the region's whole `( ... )` text
                // for the exec signal-death notice (jobs.c:4625 names
                // the whole job command) — a node-form region renders
                // its own node, a flat region renders its command span
                // the way flat_subshell_region_source_text does for the
                // ERR-trap stamp above. The region's saved state clone
                // (taken just above) holds the parent's value, so the
                // boundary restore reverts this automatically.
                self.shell_state.subshell_source_text =
                    Some(if command.subshell_command.is_some() {
                        crate::executor::command_text::bash_command_source_text(command)
                    } else {
                        let close_index = (index..commands.len())
                            .find(|candidate| commands[*candidate].subshell_end)
                            .unwrap_or(index);
                        crate::executor::command_text::flat_subshell_region_source_text(
                            &commands[index..=close_index],
                        )
                    });
                // execute_cmd.c:1799-1806: a single-simple-command body
                // runs in this subshell process under CMD_NO_FORK; a
                // multi-command body forks its members, whose notices
                // name their own text. Reverted by the boundary restore.
                let body_no_fork = match command.subshell_command.as_deref() {
                    Some(subshell) => {
                        crate::executor::command_text::subshell_body_runs_in_parens_process(
                            &subshell.body,
                        )
                    }
                    None => {
                        let close_index = (index..commands.len())
                            .find(|candidate| commands[*candidate].subshell_end)
                            .unwrap_or(index);
                        close_index == index
                            && crate::executor::command_text::subshell_body_runs_in_parens_process(
                                &commands[index..=close_index],
                            )
                    }
                };
                self.shell_state.subshell_body_no_fork.set(body_no_fork);
                // rubash#1115: the forked child reseeds RANDOM
                // (variables.c:1418-1423 get_random_number); the saved
                // parent state above keeps the parent's sequence intact.
                self.shell_state.random_state.reseed_fresh();
                // rubash#720 form 1: a single-subshell-command region body is
                // the body GNU's execute_in_subshell marks CMD_NO_FORK
                // (execute_cmd.c:1799-1806) and runs in place via
                // execute_cmd.c:662-663 — the region frame performs no wait
                // and therefore no :769 ERR adjudication for it.
                saved_fork_collapse = if command.subshell_end && command.subshell_command.is_some()
                {
                    Some(self.subshell_fork_collapse.replace(true))
                } else {
                    None
                };
                // Feed subshell group stdin redirect to all body commands;
                // FUNCTION_STDIN lives in env_vars, so the wholesale state
                // restore at the boundary reverts it.
                for c in &commands[index + 1..] {
                    if c.subshell_end {
                        if let Some(input) = self.command_input_redirect(c) {
                            self.shell_state
                                .env_vars
                                .insert(FUNCTION_STDIN.to_string(), input);
                            self.shell_state
                                .env_vars
                                .insert(FUNCTION_STDIN_OFFSET.to_string(), "0".to_string());
                            self.shell_state.env_vars.set_stdin_rebound(true);
                            // rubash#1141: the fed text is locally
                            // produced redirect input — the enclosing
                            // stream's production schedule does not
                            // describe it (restored at the boundary).
                            self.timed_stdin = None;
                            // rubash#1902: the same supersede as
                            // bind_command_fd0_input's mirror branch —
                            // the fed text is the region's own input
                            // source, not an enclosing stage pipe,
                            // unless the source is itself a pipe (the
                            // wholesale boundary restore reverts this
                            // with the rest of the state).
                            if !super::shell_options::fd0_mirror_binding_keeps_pipe_fact(c) {
                                self.shell_state.env_vars.remove(FD0_STAGE_PIPE);
                            }
                            // rubash#2131: the fed text is a staged
                            // mirror with no fd-table entry — record
                            // its source's fd-0 fact beside it, the
                            // same statement bind_command_fd0_input's
                            // mirror branch makes (reverted by the
                            // wholesale boundary restore like the rest
                            // of the fed state). A node with no fd-0
                            // winner staged the enclosing channel's
                            // remainder and leaves the key alone.
                            if let Some(fact) = self.fd0_mirror_fact_value(c) {
                                self.shell_state
                                    .env_vars
                                    .insert(FD0_MIRROR_FACT.to_string(), fact);
                            }
                            // rubash#2170: the same displacement as
                            // bind_command_fd0_input's mirror branch —
                            // the fed text is the region's fd-0 binding,
                            // so a superseded fd-table entry (an
                            // `exec 0<file` File binding) must not keep
                            // governing the region's readers. The
                            // region's cloned fd table is restored
                            // wholesale at the boundary.
                            self.fd_table.entries.remove(&0);
                        }
                        break;
                    }
                }
            }

            // Execute DEBUG trap before each command, mirroring Bash:
            //   - not before function definition commands
            //   - not before if/while/until commands themselves (Bash fires
            //     it for the conditional command inside, via execute_simple)
            //   - not before `for` commands (Bash fires it per iteration,
            //     handled inside execute_for_command)
            //   - not inside function bodies (Bash fires it once at the
            //     function entry, see execute_function_internal)
            //   - suppressed while a trap action is already running
            // A subshell compound command is not itself a DEBUG stop point.
            // Its body is evaluated at the incremented BASH_SUBSHELL depth
            // below; only functrace/extdebug make DEBUG inherit into that body.
            // The remaining compound/wrapper node kinds have no
            // run_debug_trap call site in GNU execute_command_internal either:
            // the DEBUG fires belong to their inner commands — `!` bodies run
            // through execute_ast below, pipeline elements each fire inside
            // their element subshell (execute_cmd.c:4506, stage loop below),
            // case/select fire the printed command head inside their handlers
            // (execute_cmd.c:3668/3528), and brace-group, `time`, coproc, and
            // `&` bodies dispatch to inner command lists (or subshells whose
            // children reset the trap table, execute_cmd.c:1670).
            let debug_trap_active = self.shell_state.env_vars.debug_trap_active();
            // Do not fire for commands inside the trap action itself: Bash
            // does not re-enter the DEBUG trap while an action runs, and
            // firing would let the action's commands overwrite LINENO with
            // their own (synthetic) line before run_debug_trap's guard sees
            // the flag (dbg-support2.tests `print_trap $LINENO`).
            // The DEBUG trap is inherited by functions only under functrace
            // (execute_cmd.c:5270); extdebug reaches that state solely through
            // the functrace it enables (shopt.def:621), so a later set +T
            // disables inheritance even with extdebug active.
            // rubash#186: debug_trap_in_scope() is folded into the condition
            // after debug_trap_active so the common no-trap run never pays it
            // (both are pure reads, so the reordering is behavior-neutral).
            // WP-3 (design 4.4): an attached session widens this
            // seam's admission past the trap-action test — the
            // session's scope is the attachment itself, not the
            // functrace inheritance the trap path checks.
            let session_here = self.debugger_session_here();
            // The compound-node classification below only matters when a
            // DEBUG action or debugger session can actually stop here. Keep
            // it lazy: in the common untrapped hot loop the scan of every
            // wrapper kind (including command_is_time_prefixed_compound) is
            // pure dispatch overhead.
            let debug_stop_possible =
                (debug_trap_active && self.debug_trap_in_scope()) || session_here;
            // #682: a DEBUG fire (or debugger seam arrival) runs arbitrary
            // action commands that leave their own line stamps behind —
            // run_debug_trap does not restore __RUBASH_CURRENT_LINE — so the
            // funnel's post-trap restamp is GNU's :936 SET_LINE_NUMBER after
            // the action and must not be skipped by the stamped-by-caller
            // contract below.
            let mut line_stamp_dirty = false;
            if debug_stop_possible && !self.debug_trap_running {
                let skips_debug_trap = command.function_command.is_some()
                    || command.if_command.is_some()
                    || command.loop_command.is_some()
                    || command.for_command.is_some()
                    || command.subshell_command.is_some()
                    // GNU fires the DEBUG trap once per executed simple command,
                    // never for the and/or list node itself (execute_cmd.c has no
                    // run_debug_trap call site in execute_connection_command);
                    // the folded list's members each fire through their own
                    // execute_ast below (dbg-support.tests:55/25 `[ $j -eq $n ]
                    // && j=i` fires once for `[ ...]`, twice only when `j=i` runs).
                    || command.and_or_list.is_some()
                    || command.inverted_command.is_some()
                    || command.pipeline_command.is_some()
                    || command.pipe.is_some()
                    || command.brace_group.is_some()
                    || command.case_command.is_some()
                    || command.select_command.is_some()
                    || command.time_command.is_some()
                    || command.coproc_command.is_some()
                    || command.background_command.is_some()
                    || command_is_time_prefixed_compound(command);
                // Compound nodes have no run_debug_trap call site in GNU
                // execute_command_internal; their inner commands stop instead.
                if !skips_debug_trap {
                    line_stamp_dirty = true;
                    // Bash exposes the about-to-run command's line via LINENO
                    // inside the DEBUG trap action (dbg-support2.tests).
                    self.set_current_line(command);
                    let command_text =
                        crate::executor::command_text::bash_command_source_text(command);
                    // The main seam's kind comes from the node's own
                    // fields (150-c REPORT section 5, note 8).
                    let seam = if command.conditional_command.is_some() {
                        crate::debugger::SeamKind::Conditional
                    } else if command.arithmetic_command.is_some() {
                        crate::debugger::SeamKind::Arithmetic
                    } else {
                        crate::debugger::SeamKind::SimpleCommand
                    };
                    if self.run_debug_trap(seam, &command_text)?.is_some() {
                        // execute_cmd.c:4510: execute_simple_command returns
                        // EXECUTION_SUCCESS for the skipped unit, and
                        // execute_command_internal commits that as
                        // last_command_exit_value (probe m1: after `false`, a
                        // skipped `echo hi` leaves $? = 0).
                        self.exit_code = 0;
                        index += 1;
                        close_subshell_region_if_ended!(command);
                        continue;
                    }
                }
            }

            // rubash#186: combined admission for the whole alias-introduced
            // probe family below (compound_source, inversion, time, function,
            // brace_group, subshell, for, select, case, coproc, heredoc).
            // GNU has no such probes — they exist because rubash expands
            // aliases at execution instead of in the parser stream
            // (parse.y:3013 alias_expand_token). Each probe's admission is
            // exactly: expand_aliases(words) must turn the first word into a
            // compound marker, or alias_parser_source must resolve the first
            // word through the alias table. With ZERO defined aliases,
            // expand_aliases is provably the identity (expand_alias_word:
            // aliases.get(word) miss returns the word unchanged) and
            // alias_parser_source_inner returns None at its aliases.get(word)?
            // — so every probe's outcome collapses to a raw-first-word
            // marker test. Evaluate those markers in one pass here and skip
            // the 11 per-command probe bodies (each re-scanning the shopt
            // state and the alias table) when none can fire. `for`/`select`
            // may advance past empty-word commands before their marker test,
            // so an empty-words command keeps the chain.
            let aliases_inactive = self.aliases_inactive();
            let first_word = command.words.first().map(String::as_str);
            let alias_chain_applicable = if aliases_inactive {
                matches!(
                    first_word,
                    Some(
                        "!" | "("
                            | "{"
                            | "function"
                            | "time"
                            | "case"
                            | "coproc"
                            | "select"
                            | "for"
                    )
                )
            } else {
                true
            };
            let alias_for_select_applicable =
                alias_chain_applicable || (command.words.is_empty() && index + 1 < commands.len());

            if first_word == Some("time") {
                if let Some(next_index) =
                    self.execute_time_prefixed_command_sequence(commands, index)?
                {
                    index = next_index;
                    close_subshell_region_if_ended!(command);
                    continue;
                }
            }

            if alias_chain_applicable {
                if let Some(next_index) =
                    self.execute_alias_introduced_compound_source(commands, index)?
                {
                    index = next_index;
                    close_subshell_region_if_ended!(command);
                    continue;
                }
            }

            if !aliases_inactive
                || matches!(first_word, Some("if" | "elif" | "__RUBASH_PARSE_ERROR__"))
            {
                if let Some(next_index) =
                    crate::builtins::source::execute_simple_if(self, commands, index)?
                {
                    index = next_index;
                    close_subshell_region_if_ended!(command);
                    continue;
                }
            }

            if !aliases_inactive || matches!(first_word, Some("while" | "until")) {
                if let Some(next_index) = self.execute_simple_loop(commands, index)? {
                    index = next_index;
                    close_subshell_region_if_ended!(command);
                    continue;
                }
            }

            if command.pipe.is_some() {
                if let Some(next_index) =
                    crate::builtins::source::execute_pipe_into_source(self, commands, index)?
                {
                    index = next_index;
                    close_subshell_region_if_ended!(command);
                    continue;
                }
            }

            if command.pipe.is_some() {
                if let Some(next_index) = self.execute_alias_escaped_pipe(commands, index)? {
                    index = next_index;
                    close_subshell_region_if_ended!(command);
                    continue;
                }
            }

            if alias_chain_applicable {
                if let Some(next_index) =
                    self.execute_alias_introduced_inversion(commands, index)?
                {
                    index = next_index;
                    close_subshell_region_if_ended!(command);
                    continue;
                }
            }

            if alias_chain_applicable {
                if let Some(next_index) = self.execute_alias_introduced_time(commands, index)? {
                    index = next_index;
                    close_subshell_region_if_ended!(command);
                    continue;
                }
            }

            if alias_chain_applicable {
                if let Some(next_index) = self.execute_alias_introduced_function(commands, index)? {
                    index = next_index;
                    close_subshell_region_if_ended!(command);
                    continue;
                }
            }

            if alias_chain_applicable {
                if let Some(next_index) =
                    self.execute_alias_introduced_brace_group(commands, index)?
                {
                    index = next_index;
                    close_subshell_region_if_ended!(command);
                    continue;
                }
            }

            if alias_chain_applicable {
                if let Some(next_index) = self.execute_alias_introduced_subshell(commands, index)? {
                    index = next_index;
                    close_subshell_region_if_ended!(command);
                    continue;
                }
            }

            if alias_for_select_applicable {
                if let Some(next_index) = self.execute_alias_introduced_for(commands, index)? {
                    index = next_index;
                    close_subshell_region_if_ended!(command);
                    continue;
                }
            }

            if alias_for_select_applicable {
                if let Some(next_index) = self.execute_alias_introduced_select(commands, index)? {
                    index = next_index;
                    close_subshell_region_if_ended!(command);
                    continue;
                }
            }

            if alias_chain_applicable {
                if let Some(next_index) = self.execute_alias_introduced_case(commands, index)? {
                    index = next_index;
                    close_subshell_region_if_ended!(command);
                    continue;
                }
            }

            if alias_chain_applicable {
                if let Some(next_index) = self.execute_alias_introduced_coproc(commands, index)? {
                    index = next_index;
                    close_subshell_region_if_ended!(command);
                    continue;
                }
            }

            if alias_chain_applicable {
                if let Some(next_index) = self.execute_alias_heredoc(commands, index)? {
                    index = next_index;
                    close_subshell_region_if_ended!(command);
                    continue;
                }
            }

            if command.inverted && command.pipe.is_some() {
                if let Some(next_index) = self.execute_inverted_pipeline(commands, index)? {
                    index = next_index;
                    close_subshell_region_if_ended!(command);
                    continue;
                }
            }

            if let Some(inverted_command) = &command.inverted_command {
                let execution_result = self.execute_inverted_ast_command(inverted_command);
                match execution_result {
                    Ok(()) => {}
                    Err(ExecuteError::CommandNotFound(cmd)) => {
                        eprintln!(
                            "{}{}",
                            self.diagnostic_prefix(),
                            ExecuteError::CommandNotFound(cmd)
                        );
                        self.exit_code = 127;
                    }
                    Err(ExecuteError::UnknownBuiltin(name)) => {
                        eprintln!(
                            "{}{}",
                            self.diagnostic_prefix(),
                            ExecuteError::UnknownBuiltin(name)
                        );
                        self.exit_code = 1;
                    }
                    Err(ExecuteError::ExpansionFailure(code)) => {
                        self.exit_code = code;
                    }
                    Err(ExecuteError::IoError(error)) => {
                        self.report_io_error_routed(command, &error)?;
                    }
                    Err(ExecuteError::ExitCode(code)) => {
                        handle_exit_code!(code, command)
                    }
                    Err(ExecuteError::Return(code)) if subshell_state.is_some() => {
                        // GNU: `return N` inside a `( )` subshell ends the
                        // child with status N (return.def:57-76
                        // return_builtin — the child's own return_catch), the
                        // parent observes a plain status-N completion and the
                        // function continues after the region. Absorb at the
                        // boundary (rubash#720 CR round 2).
                        handle_exit_code!(code, command)
                    }
                    Err(error) => {
                        // CR round 2 (rubash#720): an unwind crossing a flat
                        // region boundary must not leak the saved parent
                        // state — close first (a no-op outside a region),
                        // then let the unwind continue.
                        close_subshell_region_if_ended!(command);
                        return Err(error);
                    }
                }
                if let Some(next_index) = self.skip_and_or_rhs(commands, index) {
                    index = next_index;
                } else {
                    index += 1;
                }
                close_subshell_region_if_ended!(command);
                continue;
            }

            if let Some(time_command) = &command.time_command {
                // rubash#1277: queue the timing report inside
                // execute_time_ast_command; it is flushed below, after
                // the ERR trap adjudication (GNU's order).
                self.defer_list_time_report = true;
                // rubash#3325: a `!` on the timed command suppresses
                // errexit / ERR for everything it runs, exactly like the
                // untimed inverted dispatch (GNU execute_cmd.c:655-656
                // `if (exit_immediately_on_error && invert) command->flags
                // |= CMD_IGNORE_RETURN`). Body commands adjudicate
                // themselves now (nested lists mask the timed deferral),
                // so the inversion must reach them.
                let execution_result =
                    if command.and_or().is_some() || command.inverted || time_command.inverted {
                        self.with_errexit_suppressed(|executor| {
                            executor.execute_time_ast_command(time_command)
                        })
                    } else {
                        self.execute_time_ast_command(time_command)
                    };
                match execution_result {
                    Ok(()) => {}
                    Err(ExecuteError::Break(_) | ExecuteError::Continue(_))
                        if self.shell_state.loop_depth == 0 =>
                    {
                        if subshell_state.is_some()
                            || (self.shell_state.inherited_loop_depth > 0
                                && self.shell_state.subshell_depth.get() > 0)
                        {
                            // Audit B4-F07: a residual break/continue whose
                            // remaining levels target loops inherited across
                            // this flat `( )` region's fork boundary (compat
                            // level <= 44 keeps loop_level across the boundary,
                            // execute_cmd.c:1641-1642) has no live loop left
                            // inside the region — GNU's child list ends there.
                            // Absorb at the boundary like the Return arm
                            // (rubash#720), keeping the builtin's status.
                            handle_exit_code!(self.exit_code, command)
                        }
                        self.exit_code = 0;
                    }
                    Err(ExecuteError::CommandNotFound(cmd)) => {
                        eprintln!(
                            "{}{}",
                            self.diagnostic_prefix(),
                            ExecuteError::CommandNotFound(cmd)
                        );
                        self.exit_code = 127;
                    }
                    Err(ExecuteError::UnknownBuiltin(name)) => {
                        eprintln!(
                            "{}{}",
                            self.diagnostic_prefix(),
                            ExecuteError::UnknownBuiltin(name)
                        );
                        self.exit_code = 1;
                    }
                    Err(ExecuteError::ExpansionFailure(code)) => {
                        self.exit_code = code;
                    }
                    Err(ExecuteError::IoError(error)) => {
                        // rubash#440: a closed output (SIGPIPE analogue) is a
                        // write error for this command — GNU's parent shell
                        // ignores SIGPIPE, reports the failed write and keeps
                        // running; it never aborts the surrounding list.
                        self.report_io_error_routed(command, &error)?;
                    }
                    Err(ExecuteError::ExitCode(code)) => {
                        // An unwind: GNU's jump leaves execute_time_command
                        // before its print — drop the queued report.
                        self.defer_list_time_report = false;
                        self.pending_list_time_reports.clear();
                        handle_exit_code!(code, command)
                    }
                    Err(ExecuteError::Return(code)) if subshell_state.is_some() => {
                        // GNU: `return N` inside a `( )` subshell ends the
                        // child with status N (return.def:57-76
                        // return_builtin — the child's own return_catch), the
                        // parent observes a plain status-N completion and the
                        // function continues after the region. Absorb at the
                        // boundary (rubash#720 CR round 2).
                        handle_exit_code!(code, command)
                    }
                    Err(error) => {
                        // CR round 2 (rubash#720): an unwind crossing a flat
                        // region boundary must not leak the saved parent
                        // state — close first (a no-op outside a region),
                        // then let the unwind continue. The queued time
                        // report dies with the unwind, as in GNU.
                        self.defer_list_time_report = false;
                        self.pending_list_time_reports.clear();
                        close_subshell_region_if_ended!(command);
                        return Err(error);
                    }
                }
                // GNU execute_cmd.c: the ERR trap and the errexit jump run
                // for a completed `time` command exactly as for a pipeline
                // (the branch below) — this branch used to skip both, so
                // `set -e; time f` with f failing, and a pipefail-failing
                // pipeline under `time`, never exited (rubash#1277). The
                // timed command's own `!` (time_command.inverted, already
                // folded into exit_code by execute_time_ast_command)
                // exempts the command like an outer inversion.
                // rubash#3325: a statement-compound root that completed
                // without its own redirect failing already had its
                // failing inner commands fire the trap (GNU adjudicates
                // inside the command, never again at the time level).
                let body_verdict = self.timed_err_owned_by_body.take();
                if body_verdict.is_none() {
                    self.maybe_run_error_trap(command)?;
                }
                // rubash#1277: flush the queued timing report(s) AFTER the
                // ERR trap (GNU: the trap fires inside the inner
                // execute_command, execute_time_command prints after it
                // returns) and BEFORE the errexit jump below (GNU still
                // prints the report for a `set -e`-fatal timed command).
                self.defer_list_time_report = false;
                let queued_time_reports = std::mem::take(&mut self.pending_list_time_reports);
                for (started, posix_format) in queued_time_reports {
                    self.print_time_shell(posix_format, started);
                }
                // rubash#2117: a POSIX special-builtin failure inside
                // the timed command was converted by the dispatch gate
                // into a completed status (the gate's
                // posix_special_status_converted mark) so the report
                // above still prints; GNU adjudicates that exit in
                // execute_time_command's caller, after print_time_info
                // and after the ERR trap — whose own commands reset
                // special_builtin_failed at execute_cmd.c:4480, so the
                // flag is re-read here: a benign trap body rescued the
                // exit exactly as in the untimed gate, a re-armed flag
                // (or no trap) still jumps. Tested contexts exempt it
                // like the errexit jump below (the gate itself only
                // converts in an active context).
                if self.posix_special_status_converted.replace(false)
                    && self.special_builtin_failed.get()
                    && self.errexit_is_active()
                    && self.suppress_errexit == 0
                    && !command.inverted
                    && !time_command.inverted
                    && command.and_or().is_none()
                {
                    return Err(ExecuteError::ExitCode(self.exit_code));
                }
                if self.errexit_enabled()
                    && self.errexit_is_active()
                    && self.suppress_errexit == 0
                    && self.exit_code != 0
                    && !command.inverted
                    && !time_command.inverted
                    && command.and_or().is_none()
                    && body_verdict.unwrap_or(true)
                {
                    // DE-06 (design 9.3; PLAN row 12): the errexit
                    // decision for a timed command is made here —
                    // park a selected `set -e` filter before the
                    // exit path runs.
                    self.debugger_note_exception_site(
                        crate::debugger::ExceptionKind::Errexit,
                        self.exit_code,
                        None,
                    )?;
                    return Err(self.errexit_exit(self.exit_code));
                }
                if let Some(next_index) = self.skip_and_or_rhs(commands, index) {
                    index = next_index;
                } else {
                    index += 1;
                }
                close_subshell_region_if_ended!(command);
                continue;
            }

            if let Some(background_command) = &command.background_command {
                let execution_result = self.execute_background_ast_command(background_command);
                match execution_result {
                    Ok(()) => {}
                    Err(ExecuteError::CommandNotFound(cmd)) => {
                        eprintln!(
                            "{}{}",
                            self.diagnostic_prefix(),
                            ExecuteError::CommandNotFound(cmd)
                        );
                        self.exit_code = 127;
                    }
                    Err(ExecuteError::UnknownBuiltin(name)) => {
                        eprintln!(
                            "{}{}",
                            self.diagnostic_prefix(),
                            ExecuteError::UnknownBuiltin(name)
                        );
                        self.exit_code = 1;
                    }
                    Err(ExecuteError::ExpansionFailure(code)) => {
                        self.exit_code = code;
                    }
                    Err(ExecuteError::IoError(error)) => {
                        self.report_io_error_routed(command, &error)?;
                    }
                    Err(ExecuteError::ExitCode(code)) => {
                        handle_exit_code!(code, command)
                    }
                    Err(ExecuteError::Return(code)) if subshell_state.is_some() => {
                        // GNU: `return N` inside a `( )` subshell ends the
                        // child with status N (return.def:57-76
                        // return_builtin — the child's own return_catch), the
                        // parent observes a plain status-N completion and the
                        // function continues after the region. Absorb at the
                        // boundary (rubash#720 CR round 2).
                        handle_exit_code!(code, command)
                    }
                    Err(error) => {
                        // CR round 2 (rubash#720): an unwind crossing a flat
                        // region boundary must not leak the saved parent
                        // state — close first (a no-op outside a region),
                        // then let the unwind continue.
                        close_subshell_region_if_ended!(command);
                        return Err(error);
                    }
                }
                index += 1;
                close_subshell_region_if_ended!(command);
                continue;
            }

            if first_word == Some("time") && command_is_time_prefixed_compound(command) {
                let execution_result = self.execute_time_prefixed_compound_command(command);
                match execution_result {
                    Ok(()) => {}
                    Err(ExecuteError::Break(_) | ExecuteError::Continue(_))
                        if self.shell_state.loop_depth == 0 =>
                    {
                        if subshell_state.is_some()
                            || (self.shell_state.inherited_loop_depth > 0
                                && self.shell_state.subshell_depth.get() > 0)
                        {
                            // Audit B4-F07: a residual break/continue whose
                            // remaining levels target loops inherited across
                            // this flat `( )` region's fork boundary (compat
                            // level <= 44 keeps loop_level across the boundary,
                            // execute_cmd.c:1641-1642) has no live loop left
                            // inside the region — GNU's child list ends there.
                            // Absorb at the boundary like the Return arm
                            // (rubash#720), keeping the builtin's status.
                            handle_exit_code!(self.exit_code, command)
                        }
                        self.exit_code = 0;
                    }
                    Err(ExecuteError::CommandNotFound(cmd)) => {
                        eprintln!(
                            "{}{}",
                            self.diagnostic_prefix(),
                            ExecuteError::CommandNotFound(cmd)
                        );
                        self.exit_code = 127;
                    }
                    Err(ExecuteError::UnknownBuiltin(name)) => {
                        eprintln!(
                            "{}{}",
                            self.diagnostic_prefix(),
                            ExecuteError::UnknownBuiltin(name)
                        );
                        self.exit_code = 1;
                    }
                    Err(ExecuteError::ExpansionFailure(code)) => {
                        self.exit_code = code;
                    }
                    Err(ExecuteError::IoError(error)) => {
                        // rubash#440: a closed output (SIGPIPE analogue) is a
                        // write error for this command — GNU's parent shell
                        // ignores SIGPIPE, reports the failed write and keeps
                        // running; it never aborts the surrounding list.
                        self.report_io_error_routed(command, &error)?;
                    }
                    Err(ExecuteError::ExitCode(code)) => {
                        handle_exit_code!(code, command)
                    }
                    Err(ExecuteError::Return(code)) if subshell_state.is_some() => {
                        // GNU: `return N` inside a `( )` subshell ends the
                        // child with status N (return.def:57-76
                        // return_builtin — the child's own return_catch), the
                        // parent observes a plain status-N completion and the
                        // function continues after the region. Absorb at the
                        // boundary (rubash#720 CR round 2).
                        handle_exit_code!(code, command)
                    }
                    Err(error) => {
                        // CR round 2 (rubash#720): an unwind crossing a flat
                        // region boundary must not leak the saved parent
                        // state — close first (a no-op outside a region),
                        // then let the unwind continue.
                        close_subshell_region_if_ended!(command);
                        return Err(error);
                    }
                }
                if let Some(next_index) = self.skip_and_or_rhs(commands, index) {
                    index = next_index;
                } else {
                    index += 1;
                }
                close_subshell_region_if_ended!(command);
                continue;
            }

            if let Some(pipeline_command) = &command.pipeline_command {
                let execution_result = if command.inverted || command.and_or().is_some() {
                    self.with_errexit_suppressed(|executor| {
                        executor.execute_pipeline_command(pipeline_command)
                    })
                } else {
                    self.execute_pipeline_command(pipeline_command)
                };
                match execution_result {
                    Ok(()) => {}
                    Err(ExecuteError::Break(_) | ExecuteError::Continue(_))
                        if self.shell_state.loop_depth == 0 =>
                    {
                        if subshell_state.is_some()
                            || (self.shell_state.inherited_loop_depth > 0
                                && self.shell_state.subshell_depth.get() > 0)
                        {
                            // Audit B4-F07: a residual break/continue whose
                            // remaining levels target loops inherited across
                            // this flat `( )` region's fork boundary (compat
                            // level <= 44 keeps loop_level across the boundary,
                            // execute_cmd.c:1641-1642) has no live loop left
                            // inside the region — GNU's child list ends there.
                            // Absorb at the boundary like the Return arm
                            // (rubash#720), keeping the builtin's status.
                            handle_exit_code!(self.exit_code, command)
                        }
                        self.exit_code = 0;
                    }
                    Err(ExecuteError::CommandNotFound(cmd)) => {
                        // Bash treats a command-not-found in a pipeline as
                        // the last stage's exit status 127 and continues.
                        eprintln!(
                            "{}{}",
                            self.diagnostic_prefix(),
                            ExecuteError::CommandNotFound(cmd)
                        );
                        self.exit_code = 127;
                    }
                    Err(ExecuteError::UnknownBuiltin(name)) => {
                        // Bash treats an unknown-builtin error as the
                        // command's status 1 and continues.
                        eprintln!(
                            "{}{}",
                            self.diagnostic_prefix(),
                            ExecuteError::UnknownBuiltin(name)
                        );
                        self.exit_code = 1;
                    }
                    Err(ExecuteError::ExpansionFailure(code)) => {
                        // Word-expansion failure aborts only the current
                        // command; the surrounding list continues.
                        self.exit_code = code;
                    }
                    Err(ExecuteError::IoError(error)) => {
                        // rubash#440: a closed output (SIGPIPE analogue) is a
                        // write error for this command — GNU's parent shell
                        // ignores SIGPIPE, reports the failed write and keeps
                        // running; it never aborts the surrounding list.
                        self.report_io_error_routed(command, &error)?;
                    }
                    Err(ExecuteError::ExitCode(code)) => {
                        handle_exit_code!(code, command)
                    }
                    Err(ExecuteError::LastpipeExit(code)) if subshell_state.is_some() => {
                        // Issue #74 (G2): `exit N` in a lastpipe stage runs in
                        // the current shell (shopt -s lastpipe), so it must
                        // exit the current shell — not just set the pipeline's
                        // exit status. Propagate to the top level. Inside a
                        // flat `( )` region the "current shell" is the region's
                        // forked stand-in: GNU's child dies with status N and
                        // the parent observes a plain completion
                        // (execute_in_subshell), so absorb at the boundary.
                        handle_exit_code!(code, command)
                    }
                    Err(ExecuteError::LastpipeExit(code)) => {
                        self.exit_code = code;
                        return Err(ExecuteError::ExitCode(code));
                    }
                    Err(error) => {
                        // CR round 2 (rubash#720): an unwind crossing the
                        // region boundary must not leak the saved parent
                        // state — close first, then let the unwind continue.
                        close_subshell_region_if_ended!(command);
                        return Err(error);
                    }
                }
                if command.inverted {
                    // rubash#846: pipeline-level `!` always flips (GNU
                    // execute_cmd.c:763 wait-side — `! true | cat > bad` is
                    // 0). A stage's own redirect failure may have marked
                    // compound_redirect_failed; the pipeline owns the
                    // adjudicated status from here, so consume the mark.
                    self.take_compound_redirect_failed();
                    self.exit_code = invert_exit_status(self.exit_code);
                }
                // GNU order: the ERR trap for a failing pipeline
                // (run_error_trap callers, execute_cmd.c:773/874/1000/1166)
                // fires BEFORE the errexit jump in execute_command_internal
                // (execute_cmd.c:624) — `set -e; trap 'echo E' ERR; false`
                // prints E and exits 1, never dying silently (rubash#344).
                self.maybe_run_error_trap(command)?;
                if self.errexit_enabled()
                    && self.errexit_is_active()
                    && self.suppress_errexit == 0
                    && self.exit_code != 0
                    && !command.inverted
                    && command.and_or().is_none()
                {
                    // DE-06 (design 9.3; PLAN row 12): the errexit
                    // decision — park a selected `set -e` filter
                    // before the exit path runs.
                    self.debugger_note_exception_site(
                        crate::debugger::ExceptionKind::Errexit,
                        self.exit_code,
                        None,
                    )?;
                    return Err(self.errexit_exit(self.exit_code));
                }
                if let Some(next_index) = self.skip_and_or_rhs(commands, index) {
                    index = next_index;
                } else {
                    index += 1;
                }
                close_subshell_region_if_ended!(command);
                continue;
            }

            if let Some(and_or_list) = &command.and_or_list {
                let execution_result = self.execute_and_or_list_command(and_or_list);
                match execution_result {
                    Ok(()) => {}
                    Err(ExecuteError::Break(_) | ExecuteError::Continue(_))
                        if self.shell_state.loop_depth == 0 =>
                    {
                        if subshell_state.is_some()
                            || (self.shell_state.inherited_loop_depth > 0
                                && self.shell_state.subshell_depth.get() > 0)
                        {
                            // Audit B4-F07: a residual break/continue whose
                            // remaining levels target loops inherited across
                            // this flat `( )` region's fork boundary (compat
                            // level <= 44 keeps loop_level across the boundary,
                            // execute_cmd.c:1641-1642) has no live loop left
                            // inside the region — GNU's child list ends there.
                            // Absorb at the boundary like the Return arm
                            // (rubash#720), keeping the builtin's status.
                            handle_exit_code!(self.exit_code, command)
                        }
                        self.exit_code = 0;
                    }
                    Err(ExecuteError::CommandNotFound(cmd)) => {
                        eprintln!(
                            "{}{}",
                            self.diagnostic_prefix(),
                            ExecuteError::CommandNotFound(cmd)
                        );
                        self.exit_code = 127;
                    }
                    Err(ExecuteError::UnknownBuiltin(name)) => {
                        eprintln!(
                            "{}{}",
                            self.diagnostic_prefix(),
                            ExecuteError::UnknownBuiltin(name)
                        );
                        self.exit_code = 1;
                    }
                    Err(ExecuteError::ExpansionFailure(code)) => {
                        self.exit_code = code;
                        // GNU expr.c evalerror -> jump_to_top_level
                        // (DISCARD): a fatal expansion failure inside an
                        // &&/|| chain discards the rest of the current
                        // list, not just the chain (rubash#1240). In a
                        // nested list the error keeps unwinding to the
                        // discard boundary; only there is the remainder
                        // of the line skipped (mirroring the
                        // plain-command DISCARD skip below).
                        if !self.at_discard_boundary() {
                            return Err(ExecuteError::ExpansionFailure(code));
                        }
                        let failed_line = command
                            .logical_line
                            .or(command.line)
                            .filter(|line| *line != 0);
                        if failed_line.is_some() {
                            while let Some(next) = commands.get(index + 1) {
                                let next_logical = next.logical_line.or(next.line);
                                if next_logical == failed_line && !next.subshell_end {
                                    index += 1;
                                } else {
                                    break;
                                }
                            }
                        }
                        if self.evalerror_arith_pending.replace(false) {
                            self.errexit_suppressed_terminal.set(true);
                        }
                    }
                    Err(ExecuteError::IoError(error)) => {
                        // rubash#440: a closed output (SIGPIPE analogue) is a
                        // write error for this command — GNU's parent shell
                        // ignores SIGPIPE, reports the failed write and keeps
                        // running; it never aborts the surrounding list.
                        self.report_io_error_routed(command, &error)?;
                    }
                    Err(ExecuteError::ExitCode(code)) => {
                        handle_exit_code!(code, command)
                    }
                    Err(ExecuteError::Return(code)) if subshell_state.is_some() => {
                        // GNU: `return N` inside a `( )` subshell longjmps to
                        // the child's own return_catch and the child EXITS N
                        // (return.def:57-76 return_builtin; the parent sees a
                        // plain status-N completion and the function continues
                        // after the region — the node-form boundary documents
                        // the same absorption). Absorb here so the unwind
                        // neither crosses the boundary nor leaks the saved
                        // parent state (rubash#720 CR round 2, form 3 probe).
                        handle_exit_code!(code, command)
                    }
                    Err(error) => {
                        // CR round 2 (rubash#720): an unwind crossing the
                        // region boundary must not leak the saved parent
                        // state — close first, then let the unwind continue.
                        close_subshell_region_if_ended!(command);
                        return Err(error);
                    }
                }
                close_subshell_region_if_ended!(command);
                index += 1;
                continue;
            }

            if command.brace_group.is_some() {
                let brace_result = self.execute_brace_group_pipeline(command);
                match brace_result {
                    Ok(true) => {
                        if let Some(next_index) = self.skip_and_or_rhs(commands, index) {
                            index = next_index;
                        } else {
                            index += 1;
                        }
                        close_subshell_region_if_ended!(command);
                        continue;
                    }
                    Ok(false) => {}
                    Err(ExecuteError::Break(_) | ExecuteError::Continue(_))
                        if self.shell_state.loop_depth == 0 =>
                    {
                        if subshell_state.is_some()
                            || (self.shell_state.inherited_loop_depth > 0
                                && self.shell_state.subshell_depth.get() > 0)
                        {
                            // Audit B4-F07: a residual break/continue whose
                            // remaining levels target loops inherited across
                            // this flat `( )` region's fork boundary (compat
                            // level <= 44 keeps loop_level across the boundary,
                            // execute_cmd.c:1641-1642) has no live loop left
                            // inside the region — GNU's child list ends there.
                            // Absorb at the boundary like the Return arm
                            // (rubash#720), keeping the builtin's status.
                            handle_exit_code!(self.exit_code, command)
                        }
                        self.exit_code = 0;
                    }
                    Err(ExecuteError::CommandNotFound(cmd)) => {
                        eprintln!(
                            "{}{}",
                            self.diagnostic_prefix(),
                            ExecuteError::CommandNotFound(cmd)
                        );
                        self.exit_code = 127;
                    }
                    Err(ExecuteError::UnknownBuiltin(name)) => {
                        eprintln!(
                            "{}{}",
                            self.diagnostic_prefix(),
                            ExecuteError::UnknownBuiltin(name)
                        );
                        self.exit_code = 1;
                    }
                    Err(ExecuteError::ExpansionFailure(code)) => {
                        self.exit_code = code;
                        // GNU expr.c evalerror -> jump_to_top_level
                        // (DISCARD): a fatal expansion failure inside a brace
                        // group discards the rest of the current list, not
                        // just the group (rubash#1240). In a nested list the
                        // error keeps unwinding to the discard boundary; only
                        // there is the remainder of the line skipped
                        // (mirroring the plain-command DISCARD skip below).
                        if !self.at_discard_boundary() {
                            return Err(ExecuteError::ExpansionFailure(code));
                        }
                        let failed_line = command
                            .logical_line
                            .or(command.line)
                            .filter(|line| *line != 0);
                        if failed_line.is_some() {
                            while let Some(next) = commands.get(index + 1) {
                                let next_logical = next.logical_line.or(next.line);
                                if next_logical == failed_line && !next.subshell_end {
                                    index += 1;
                                } else {
                                    break;
                                }
                            }
                        }
                        // The absorb must END this command's dispatch.
                        // Falling through to the simple/execution dispatches
                        // re-runs the group through execute_command; with the
                        // DISCARD armed (rubash#1318, and the evalerror arming
                        // generally), the re-run's body list silently skips
                        // the failing line and completes with status 0,
                        // clobbering the failure status recorded above
                        // (`{ z=1; }` left $? = 0 for the next line; GNU 1).
                        // Mirror the plain-command arm's errexit promotion,
                        // then consume the command like the Ok(true) arm.
                        // The arithmetic evalerror class is exempt from the
                        // promotion there and here (rubash#1518).
                        if self.errexit_enabled()
                            && self.errexit_is_active()
                            && self.suppress_errexit == 0
                            && self.exit_code != 0
                            && !self.evalerror_arith_pending.get()
                            && !command.inverted
                            && command.and_or().is_none()
                        {
                            // DE-06 (design 9.3; PLAN row 12): the
                            // errexit decision — park a selected
                            // `set -e` filter before the exit path runs.
                            self.debugger_note_exception_site(
                                crate::debugger::ExceptionKind::Errexit,
                                self.exit_code,
                                None,
                            )?;
                            return Err(self.errexit_exit(self.exit_code));
                        }
                        if self.evalerror_arith_pending.replace(false) {
                            self.errexit_suppressed_terminal.set(true);
                        }
                        close_subshell_region_if_ended!(command);
                        index += 1;
                        continue;
                    }
                    Err(ExecuteError::IoError(error)) => {
                        // rubash#440: a closed output (SIGPIPE analogue) is this
                        // command's write failure — GNU's parent shell ignores
                        // SIGPIPE, reports the failed write with status 1 and
                        // keeps executing the list.
                        self.report_io_error_routed(command, &error)?;
                        // rubash#2659: GNU execute_cmd.c:854-883 — the
                        // group's OWN do_redirections failure is an ordinary
                        // command failure: run_error_trap runs (under
                        // was_error_trap, independent of errexit) before the
                        // ERREXIT promotion below. The compound_redirect_failed
                        // mark certifies the redirect-failure origin (the
                        // prepare pass / with_command_input_redirects); an
                        // IoError raised by the body itself carries no mark
                        // and keeps the body-produced treatment. The fire
                        // call's own gates keep inverted, and-or and
                        // suppressed contexts exempt.
                        if self.compound_redirect_failed.get() {
                            self.maybe_run_error_trap(command)?;
                        }
                        // rubash#2359: the group is fully handled here. Falling
                        // through to the simple-pipeline dispatch below
                        // re-dispatched the same group, and the re-dispatch's
                        // bookkeeping reset the recorded failure status to 0 —
                        // a brace group whose redirection open GNU refuses
                        // (redir.c do_redirections, reached from
                        // execute_cmd.c's brace-group execution) reported
                        // status 0, ran the && right-hand side, skipped the
                        // || right-hand side, and ignored set -e. Consume the
                        // command like the Ok(true) arm, with the
                        // ExpansionFailure arm's errexit promotion.
                        if self.errexit_enabled()
                            && self.errexit_is_active()
                            && self.suppress_errexit == 0
                            && self.exit_code != 0
                            && !command.inverted
                            && command.and_or().is_none()
                        {
                            self.debugger_note_exception_site(
                                crate::debugger::ExceptionKind::Errexit,
                                self.exit_code,
                                None,
                            )?;
                            return Err(self.errexit_exit(self.exit_code));
                        }
                        if let Some(next_index) = self.skip_and_or_rhs(commands, index) {
                            index = next_index;
                        } else {
                            index += 1;
                        }
                        close_subshell_region_if_ended!(command);
                        continue;
                    }
                    Err(ExecuteError::ExitCode(code)) => {
                        handle_exit_code!(code, command)
                    }
                    Err(ExecuteError::Return(code)) if subshell_state.is_some() => {
                        // GNU: `return N` inside a `( )` subshell ends the child
                        // with status N (return.def:57-76; the child's own
                        // return_catch), the parent sees a plain completion and
                        // the function continues after the region. Absorb at the
                        // boundary — see the and_or_list twin above (rubash#720
                        // CR round 2).
                        handle_exit_code!(code, command)
                    }
                    Err(error) => {
                        // CR round 2 (rubash#720): close the region before the
                        // unwind crosses it — the saved parent state must not
                        // leak (brace bodies close flat regions too:
                        // `f() ( { false; } )`).
                        close_subshell_region_if_ended!(command);
                        return Err(error);
                    }
                }
            }

            if command.pipe.is_some() {
                let simple_result = self.execute_simple_pipeline(commands, index);
                match simple_result {
                    Ok(Some(next_index)) => {
                        index = next_index;
                        close_subshell_region_if_ended!(command);
                        continue;
                    }
                    Ok(None) => {}
                    Err(ExecuteError::Break(_) | ExecuteError::Continue(_))
                        if self.shell_state.loop_depth == 0 =>
                    {
                        if subshell_state.is_some()
                            || (self.shell_state.inherited_loop_depth > 0
                                && self.shell_state.subshell_depth.get() > 0)
                        {
                            // Audit B4-F07: a residual break/continue whose
                            // remaining levels target loops inherited across
                            // this flat `( )` region's fork boundary (compat
                            // level <= 44 keeps loop_level across the boundary,
                            // execute_cmd.c:1641-1642) has no live loop left
                            // inside the region — GNU's child list ends there.
                            // Absorb at the boundary like the Return arm
                            // (rubash#720), keeping the builtin's status.
                            handle_exit_code!(self.exit_code, command)
                        }
                        self.exit_code = 0;
                    }
                    Err(ExecuteError::CommandNotFound(cmd)) => {
                        eprintln!(
                            "{}{}",
                            self.diagnostic_prefix(),
                            ExecuteError::CommandNotFound(cmd)
                        );
                        self.exit_code = 127;
                    }
                    Err(ExecuteError::UnknownBuiltin(name)) => {
                        eprintln!(
                            "{}{}",
                            self.diagnostic_prefix(),
                            ExecuteError::UnknownBuiltin(name)
                        );
                        self.exit_code = 1;
                    }
                    Err(ExecuteError::ExpansionFailure(code)) => {
                        self.exit_code = code;
                    }
                    Err(ExecuteError::IoError(error)) => {
                        // rubash#440: a closed output (SIGPIPE analogue) is this
                        // command's write failure — GNU's parent shell ignores
                        // SIGPIPE, reports the failed write with status 1 and
                        // keeps executing the list.
                        self.report_io_error_routed(command, &error)?;
                    }
                    Err(ExecuteError::ExitCode(code)) => {
                        handle_exit_code!(code, command)
                    }
                    Err(ExecuteError::Return(code)) if subshell_state.is_some() => {
                        // GNU: `return N` inside a `( )` subshell ends the child
                        // with status N (return.def:57-76 return_builtin — the
                        // child's own return_catch), the parent observes a plain
                        // status-N completion and the function continues after
                        // the region. Absorb at the boundary (rubash#720 CR
                        // round 2).
                        handle_exit_code!(code, command)
                    }
                    Err(error) => {
                        // CR round 2 (rubash#720): an unwind crossing a flat
                        // region boundary must not leak the saved parent state —
                        // close first (a no-op outside a region), then let the
                        // unwind continue.
                        close_subshell_region_if_ended!(command);
                        return Err(error);
                    }
                }
            }

            drop(_t_chain);
            // #682 stamped-by-caller contract: this loop's set_current_line
            // above already stamped the node the funnel is about to dispatch
            // (nothing between them stamped a different line unless a DEBUG
            // fire / seam ran — tracked by line_stamp_dirty), so arm the
            // funnel's skip. Consumed on entry, and suppressed while the
            // funnel's trap-scope line branch would stamp a different value.
            if !line_stamp_dirty {
                self.pre_stamped_line.set(true);
            }
            // rubash#1525: the absorbed-write marker belongs to one
            // command execution; a flag left by a command whose own
            // write site was skipped (a pipeline stage) must not
            // suppress this command's completion write.
            self.pipestatus_write_absorbed.set(false);
            let execution_result = if command.inverted || command.and_or().is_some() {
                self.with_errexit_suppressed(|executor| executor.execute_command(command))
            } else {
                self.execute_command(command)
            };
            match execution_result {
                Ok(()) => {}
                Err(ExecuteError::Break(_) | ExecuteError::Continue(_))
                    if self.shell_state.loop_depth == 0 =>
                {
                    if subshell_state.is_some()
                        || (self.shell_state.inherited_loop_depth > 0
                            && self.shell_state.subshell_depth.get() > 0)
                    {
                        // Audit B4-F07: a residual break/continue whose
                        // remaining levels target loops inherited across
                        // this flat `( )` region's fork boundary (compat
                        // level <= 44 keeps loop_level across the boundary,
                        // execute_cmd.c:1641-1642) has no live loop left
                        // inside the region — GNU's child list ends there.
                        // Absorb at the boundary like the Return arm
                        // (rubash#720), keeping the builtin's status.
                        handle_exit_code!(self.exit_code, command)
                    }
                    self.exit_code = 0;
                }
                // GNU expr.c: a fatal word-expansion error abandons the
                // current command list with status 1. Inside loops, functions
                // and compound conditions the error unwinds to the frame
                // boundary (loop_select/function_calls handle it there); at
                // script top level the remainder of the same logical line is
                // skipped and the next line runs (GNU probe 2026-09-01:
                // `echo $((1/0)); echo same-line` never prints "same-line",
                // the next line does).
                // rubash#1240: the absorption must happen only in a
                // DISCARD-boundary list — the reader top, or an eval'd
                // string's own top list (eval_list_depth). A brace-group
                // body or an &&/|| element list is the SAME flat list in
                // GNU (execute_connection / cm_group walk one LIST), so
                // absorbing there — as this arm used to — let the
                // enclosing line's remaining commands run
                // (`{ x=$((1/0)); }; echo after` printed `after`).
                // Nested lists now fall to the catch-all and unwind.
                Err(ExecuteError::ExpansionFailure(code))
                    if self.shell_state.loop_depth == 0
                        && self.shell_state.function_depth == 0
                        && subshell_state.is_none()
                        && !self.inside_compound_condition.get()
                        && self.at_discard_boundary() =>
                {
                    // rubash#1542: inside a command-substitution body the
                    // DISCARD catch of parse_and_execute (builtins/
                    // evalstring.c:423-426) folds the pre-set EX_BADUSAGE 2
                    // of a failed `${var:=word}` bind to EXECUTION_FAILURE
                    // — `x=$(echo ${v:=x})` on a readonly `v` substitutes
                    // with status 1, not 2 (see discard_fold_frame).
                    // rubash#1563: an eval/source body's catch is the same
                    // parse_and_execute catch — fold there too
                    // (in_parse_and_execute_frame), e.g. a DISCARD inside
                    // a brace group or function called from the string.
                    let code = if code == 2
                        && (self.discard_fold_frame() || self.in_parse_and_execute_frame())
                    {
                        1
                    } else {
                        code
                    };
                    self.exit_code = code;
                    // rubash#1563: at an eval/source boundary inside a
                    // subshell environment, GNU's parse_and_execute
                    // DISCARD arm folds and RE-JUMPS instead of
                    // returning (evalstring.c:427-450
                    // should_jump_to_top_level): the enclosing body is
                    // abandoned with the folded status. Absorbing here
                    // would let a command-substitution body continue
                    // past a failed eval/source (`x=$(eval ': ${v:=x}'
                    // || true; echo IN)` prints IN in the old code, GNU
                    // substitutes nothing and the body dies at 1).
                    if self.eval_list_depth.get() == Some(self.evalerror_exec_depth.get())
                        && self.in_subshell_environment()
                    {
                        return Err(ExecuteError::ExpansionFailure(code));
                    }
                    // GNU 5.3.20: under `set -e` a bad-substitution or
                    // failglob word-expansion failure exits the script
                    // (probe 2026-09-02: `set -e; echo ${#:}; echo after`
                    // stops after the bad substitution; same for
                    // `set -e; echo nope*` with failglob). An ARITHMETIC
                    // evalerror is a different class: expr.c's evalerror
                    // jumps DISCARD directly, bypassing the errexit
                    // epilogue in every context — `set -e` assignment,
                    // argument, subscript, for-list and case-word forms
                    // all discard the command and continue (rubash#1518,
                    // probes 2026-10-25). The 2026-09-02 comment here
                    // lumped arithmetic into the exiting classes from a
                    // single-line probe, where line-abandon and exit are
                    // indistinguishable; that was the #1518 regression.
                    if self.errexit_enabled()
                        && self.errexit_is_active()
                        && self.suppress_errexit == 0
                        && self.exit_code != 0
                        && !self.evalerror_arith_pending.get()
                        && !command.inverted
                        && command.and_or().is_none()
                    {
                        // DE-06 (design 9.3; PLAN row 12): the
                        // errexit decision — park a selected
                        // `set -e` filter before the exit path runs.
                        self.debugger_note_exception_site(
                            crate::debugger::ExceptionKind::Errexit,
                            self.exit_code,
                            None,
                        )?;
                        return Err(self.errexit_exit(self.exit_code));
                    }
                    // GNU eval.c:111 (reader_loop case DISCARD): the rest of
                    // the current command LIST — the whole LOGICAL line,
                    // including commands joined onto it by backslash-newline
                    // continuations — is abandoned. `logical_line` carries
                    // that list boundary; comparing physical `line` would
                    // stop the skip at the first continuation join and run
                    // commands GNU discarded (rubash#411).
                    let failed_line = command
                        .logical_line
                        .or(command.line)
                        .filter(|line| *line != 0);
                    if failed_line.is_some() {
                        while let Some(next) = commands.get(index + 1) {
                            let next_logical = next.logical_line.or(next.line);
                            if next_logical == failed_line && !next.subshell_end {
                                index += 1;
                            } else {
                                break;
                            }
                        }
                    }
                    // rubash#3382: the DISCARD has been absorbed — the
                    // rest of this logical line was skipped and the
                    // errexit exemption above already ran for THIS
                    // command. Consume the arith-evalerror exemption
                    // here so it cannot leak into the NEXT command's
                    // errexit adjudication: GNU's evalerror jumps
                    // DISCARD for the current command only (expr.c), so
                    // `set -e; x=$(( 1/0 )); false; echo after` exits
                    // at `false` instead of exempting it. Without this
                    // the flag survived every DISCARD source (assignment
                    // and argument forms included) and wrongly exempted
                    // later failures under `set -e`.
                    if self.evalerror_arith_pending.replace(false) {
                        self.errexit_suppressed_terminal.set(true);
                    }
                }
                Err(ExecuteError::IoError(error)) => {
                    // rubash#440: a closed output (SIGPIPE analogue) is this
                    // command's write failure — GNU's parent shell ignores
                    // SIGPIPE, reports the failed write with status 1 and
                    // keeps executing the list; only errexit promotes it.
                    self.report_io_error_routed(command, &error)?;
                    // A compound's own failed redirection (the wrapper's
                    // open() -> ExecuteError::IoError) is THIS level's
                    // failure, not a body-inherited aggregate: GNU fires
                    // the ERR trap for it (redir12.sub:
                    // `trap 'echo got error ERR' ERR;
                    // while ...; done </dev/null > unwritable-file`
                    // prints "got error ERR", redir.right). The #507
                    // pass-through exemption only covers the body's
                    // inherited status — without this fire the gated
                    // ERR site below skipped the trap and the redir
                    // snapshot lost its "got error ERR" byte (PR #553
                    // follow-up). maybe_run_error_trap's own gates keep
                    // the &&/||, ! and errtrace exclusions.
                    if command_status_produced_by_body(command) {
                        self.maybe_run_error_trap(command)?;
                    }
                    if self.errexit_enabled()
                        && self.errexit_is_active()
                        && self.suppress_errexit == 0
                        && !command.inverted
                        && command.and_or().is_none()
                    {
                        // DE-06 (design 9.3; PLAN row 12): the
                        // errexit decision — park a selected
                        // `set -e` filter before the exit path runs.
                        self.debugger_note_exception_site(
                            crate::debugger::ExceptionKind::Errexit,
                            1,
                            None,
                        )?;
                        return Err(self.errexit_exit(1));
                    }
                }
                Err(ExecuteError::ExitCode(code)) => {
                    handle_exit_code!(code, command)
                }
                // Bash runs a subshell with errexit active; when a command
                // fails inside the subshell the subshell exits with that
                // status but the parent script continues. Catch the error at
                // the subshell boundary instead of propagating it.
                Err(ExecuteError::ExpansionFailure(code)) if subshell_state.is_some() => {
                    // rubash#1542: same parse_and_execute fold as the
                    // discard-boundary arm — a `( )` region inside a
                    // command-substitution body that dies on a failed
                    // `${var:=word}` bind reports 1, not the pre-set 2.
                    let code = if code == 2 && self.discard_fold_frame() {
                        1
                    } else {
                        code
                    };
                    self.exit_code = code;
                    while index + 1 < commands.len() && !commands[index + 1].subshell_end {
                        index += 1;
                    }
                    if index + 1 < commands.len() {
                        index += 1;
                    }
                    if let Some(saved_state) = subshell_state.take() {
                        self.restore_flat_subshell(saved_state);
                        if let Some(saved) = subshell_fd_table.take() {
                            self.fd_table = saved;
                        }
                        if let Some(saved) = subshell_timed_stdin.take() {
                            self.timed_stdin = saved;
                        }
                        if let Some(saved) = saved_fork_collapse.take() {
                            self.subshell_fork_collapse.set(saved);
                        }
                        // rubash#720 form 2: the expansion-failure abort dies
                        // with the forked subshell (status `code`) and the
                        // parent's :769 wait-side ERR adjudication judges the
                        // status (rubash#439).
                        self.close_flat_region_err_adjudication(commands, index)?;
                    }
                    // A malformed subshell can leave the command list with
                    // no closing marker.  In that case there is no boundary
                    // to advance to; continuing would execute the same
                    // failing command forever (and repeatedly print the
                    // heredoc EOF diagnostic).
                    let has_subshell_end = commands[index + 1..]
                        .iter()
                        .any(|candidate| candidate.subshell_end);
                    if !command.subshell_end && !has_subshell_end {
                        return Err(ExecuteError::ExitCode(code));
                    }
                    // A failing subshell command triggers errexit like any
                    // other failing command: `(exit 17)` under `set -e` exits
                    // the script (set-e1.sub), while `true && (exit 1)` and
                    // `! (exit 1)` contexts keep running.
                    if self.exit_code != 0
                        && crate::builtins::set::shell_option_enabled(
                            &self.shell_state.env_vars,
                            "errexit",
                        )
                        && self.suppress_errexit == 0
                        && !command.inverted
                        && command.and_or().is_none()
                    {
                        return Err(self.errexit_exit(self.exit_code));
                    }
                    continue;
                }
                Err(ExecuteError::Return(code)) if subshell_state.is_some() => {
                    // GNU: `return N` inside a `( )` subshell ends the child
                    // with status N (return.def:57-76 return_builtin — the
                    // child's own return_catch), the parent observes a plain
                    // status-N completion and the function continues after
                    // the region. Absorb at the boundary (rubash#720 CR
                    // round 2).
                    handle_exit_code!(code, command)
                }
                Err(error) => {
                    // CR round 2 (rubash#720): an unwind crossing a flat
                    // region boundary must not leak the saved parent state —
                    // close first (a no-op outside a region), then let the
                    // unwind continue.
                    close_subshell_region_if_ended!(command);
                    return Err(error);
                }
            }
            if command.inverted {
                // rubash#846 (GNU execute_cmd.c:854-883 vs :1204): a
                // compound's OWN redirect failure suppresses the flip (mark
                // left set for an outer `! !` wrapper; boundaries consume).
                if !self.compound_redirect_failed.get() {
                    self.exit_code = invert_exit_status(self.exit_code);
                }
            }
            // GNU execute_cmd.c:1210-1224: PIPESTATUS is set from the exit
            // status only for simple commands and the `((...))`/`[[...]]`
            // compounds (cm_arith/cm_cond) — `if`/`while`/`until`/`for`/
            // `case`/etc. leave the last pipeline's PIPESTATUS untouched
            // (rubash#1383 #1384).
            let is_pipestatus_compound =
                command.arithmetic_command.is_some() || command.conditional_command.is_some();
            let is_non_pipestatus_compound = command.if_command.is_some()
                || command.loop_command.is_some()
                || command.for_command.is_some()
                || command.case_command.is_some()
                || command.select_command.is_some()
                || command.subshell_command.is_some()
                || command.function_command.is_some()
                || command.brace_group.is_some()
                || command.coproc_command.is_some();
            if !is_non_pipestatus_compound || is_pipestatus_compound {
                // rubash#1525: a command whose tempenv PIPESTATUS
                // absorbed the completion write inside the dispatch
                // funnel has already spent this write.
                if !self.pipestatus_write_absorbed.replace(false) {
                    self.set_pipestatus([self.exit_code]);
                }
            }

            // GNU order (rubash#344): the ERR trap fires for the failed
            // simple command (execute_cmd.c:1000/1166 run_error_trap)
            // BEFORE the errexit jump at execute_command_internal
            // (execute_cmd.c:624): `set -e; trap 'echo E' ERR; false`
            // prints E and exits 1.
            //
            // A pass-through compound (issue #507) is skipped: the body's
            // inner commands already had their ERR look in the nested walk,
            // and an exempt inner failure (`false && true` arm) must not
            // fire ERR a second time at the aggregate (GNU 5.3.0:
            // `trap 'echo E' ERR; if true; then false && true; fi; echo R`
            // prints only R).
            //
            // A subshell command running under the rubash#720 fork-collapse
            // is skipped too: GNU dispatched it in place inside the
            // already-forked parent subshell (execute_cmd.c:1799-1806 marks
            // the single-subshell-command body CMD_NO_FORK; execute_cmd.c:
            // 662-663 skips make_child/wait_for), so this frame performs no
            // :769 wait-side ERR adjudication for it — the failure is
            // observed one frame up (`( (false) )` fires 2, not 3).
            if !command_status_produced_by_body(command)
                && !(command.subshell_command.is_some() && self.subshell_fork_collapse.get())
            {
                self.maybe_run_error_trap(command)?;
            }

            // GNU execute_cmd.c:1004-1018 (simple command errexit): after a
            // simple command finishes, if errexit is active and the command's
            // exit status is non-zero, jump_to_top_level (ERREXIT) exits the
            // shell.
            //
            // The same pass-through compounds (issue #507) are exempt here:
            // `set -e; if true; then false && true; fi; echo R` must print R
            // with rc 0 — the if's nonzero aggregate is inherited from the
            // exempt arm, not this command's own failure.
            if !command_status_produced_by_body(command)
                && self.errexit_enabled()
                && self.errexit_is_active()
                && self.suppress_errexit == 0
                && self.exit_code != 0
                && !self.evalerror_arith_pending.get()
                && !self.errexit_suppressed_terminal.get()
                && !command.inverted
                && command.and_or().is_none()
            {
                // DE-06 (design 9.3; PLAN row 12): the errexit
                // decision — park a selected `set -e` filter
                // before the exit path runs.
                self.debugger_note_exception_site(
                    crate::debugger::ExceptionKind::Errexit,
                    self.exit_code,
                    None,
                )?;
                return Err(self.errexit_exit(self.exit_code));
            }

            if command.subshell_end {
                self.settle_discard_status();
                // A pending evalerror was raised inside the subshell that just
                // ended: GNU's jump_to_top_level(DISCARD) cannot cross the
                // forked process boundary, so the abort dies with the
                // subshell (`( a[$bad]=v ); echo after` runs `after`).
                self.evalerror_pending.set(false);
                self.nounset_force_eof.set(false);
                self.evalerror_subscript_pending.set(false);
                self.evalerror_failglob_pending.set(false);
                self.evalerror_arith_pending.set(false);
                self.evalerror_exit_toomany_pending.set(false);
                self.evalerror_line.set(None);
                if let Some(saved_state) = subshell_state.take() {
                    self.restore_flat_subshell(saved_state);
                    // rubash#2851: the flat boundary consumes one
                    // stop-unwind level (see the close macro above).
                    // Saturating: a no-op when no stop is in flight.
                    self.consume_stopped_loop_breaking();
                    if let Some(saved) = subshell_fd_table.take() {
                        self.fd_table = saved;
                    }
                    if let Some(saved) = subshell_timed_stdin.take() {
                        self.timed_stdin = saved;
                    }
                    if let Some(saved) = saved_fork_collapse.take() {
                        self.subshell_fork_collapse.set(saved);
                    }
                    // rubash#720 form 2: the normal-path region close — GNU's
                    // parent waits for the forked subshell here and runs the
                    // :769 ERR adjudication on the waited status.
                    self.close_flat_region_err_adjudication(commands, index)?;
                }
            }

            if let Some(next_index) = self.skip_and_or_rhs(commands, index) {
                index = next_index;
            } else {
                index += 1;
            }
        }
        // Same abort as the loop-top check, for a substitution parse error
        // raised by the final command in the list. Backtick-origin errors
        // stay contained (issue #515).
        if self.last_command_substitution_parse_error.get() {
            if self
                .last_command_substitution_parse_error_backtick
                .replace(false)
            {
                self.last_command_substitution_parse_error.set(false);
            } else {
                self.mark_parse_error();
                // rubash#2787: driver-remapped abort status, as at
                // the loop-top latch check above.
                return Err(ExecuteError::ExitCode(
                    self.comsub_parse_error_abort_status(),
                ));
            }
        }
        self.settle_discard_status();
        self.run_pending_signal_traps()?;
        Ok(())
    }
}
