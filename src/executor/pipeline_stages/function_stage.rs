use super::*;

impl Executor {
    pub(in crate::executor) fn execute_function_pipeline_stage(
        &mut self,
        command: &CommandNode,
        input: &str,
        live_stdin: bool,
    ) -> Result<Option<(String, String, i32)>, ExecuteError> {
        if command.words.is_empty() {
            return Ok(Some((String::new(), String::new(), 0)));
        }
        let expanded_first = self.expand_stage_first_word(command);
        let Some(expanded_name) = expanded_first.first().cloned() else {
            return Ok(None);
        };
        // GNU execute_cmd.c:4657-4663 (execute_simple_command — reached
        // for every pipeline element through execute_pipeline): in posix
        // mode a special builtin is found BEFORE functions, so
        // find_function is never consulted for one. The sequential
        // driver's early classification declines function-named posix
        // special elements, but this stage is also the driver's
        // fall-through route for unclaimed names, so the preclusion is
        // stated here, at the function route itself — the same decline
        // execute_function_command_invocation performs for the
        // top-level call (rubash#2081).
        if self.posix_mode_enabled() && is_posix_special_builtin(&expanded_name) {
            return Ok(None);
        }
        let Some(function_name) = self
            .function_name_for_command_word(&expanded_name)
            // Bash posix-mode notes (item 19): POSIX mode never executes a
            // function whose name contains a slash; the stage falls through
            // to the external command search.
            .filter(|function_name| !(self.posix_mode_enabled() && function_name.contains('/')))
        else {
            return Ok(None);
        };
        // GNU subst.c process_substitute: a <( ) word in the command's
        // argument list materializes before the command runs
        // (procsub.tests: count_lines <(date) | ... must pass the
        // substitution result as \$1, not the raw <(date) text). The
        // top-level function path does this through
        // command_with_process_substitution_files; pipeline stages skipped
        // it, leaving $1 as the literal <(date) string.
        // rubash#2003: the materialization below rewrites an fd-0 alias
        // redirect (`<&N` on a buffered source) into a temp-file path
        // for the external-spawn layer and CONSUMES the source endpoint
        // (command_with_process_substitution_files' redirect snapshot).
        // A function element is never spawned: its body resolves the
        // alias itself, so the consumption must not stand — snapshot
        // the alias source's offset (and its per-fd mirror-offset key)
        // and restore both after the call.
        let alias_snapshot = self.stage_fd_alias_source(command).and_then(|alias_fd| {
            self.fd_table
                .input_snapshot_bytes(alias_fd)
                .map(|(_, offset)| (alias_fd, offset))
        });
        let alias_offset_key = alias_snapshot.map(|(alias_fd, _)| {
            (
                alias_fd,
                self.shell_state
                    .env_vars
                    .get(&fd_stdin_offset_key(alias_fd))
                    .cloned(),
            )
        });
        let (mut materialized_command, procsub_files) =
            self.command_with_process_substitution_files(command)?;
        if let Some((alias_fd, offset)) = alias_snapshot {
            self.fd_table.set_input_offset(alias_fd, offset);
            if let Some((key_fd, saved)) = &alias_offset_key {
                restore_optional_env_var(
                    &mut self.shell_state.env_vars,
                    &fd_stdin_offset_key(*key_fd),
                    saved.clone(),
                );
            }
            // Undo the snapshot's redirect rewrite too: the temp path
            // would stage a second text channel inside the body (a read
            // loop then iterates the alias bytes twice — once staged,
            // once through the fd-0 dup below). Only the alias spelling
            // is restored; a `<( )` target's rewrite is a real
            // materialization the body depends on.
            if let (Some(original), Some(rewritten)) = (
                command.redirect_in.as_ref(),
                materialized_command.redirect_in.as_mut(),
            ) {
                if redirect_target_fd(&original.target) == Some(alias_fd)
                    && rewritten.target != original.target
                {
                    rewritten.target = original.target.clone();
                }
            }
        }
        // GNU expands a pipeline element's words through the same word-list
        // machinery as any simple command (execute_cmd.c:624
        // execute_command_internal -> execute_simple_command ->
        // subst.c:13219 expand_word_list_internal): "$@" becomes a LIST of
        // individually quoted words (subst.c:10691 case '@'), unquoted $*/$@
        // field-split, and unquoted patterns pathname-expand — none of that
        // depends on pipeline membership. The old per-word `expand_word`
        // joined "$@" into ONE space-joined argument (rubash#330: FFmpeg's
        // `map ... "$@" | awk` lost every per-arg word), left `g*.g`
        // unexpanded, and produced an empty word for an empty "$@".
        // expand_stage_tail_words is the same argv builder the external and
        // builtin stages use (field split + marker restore + glob).
        let args = self.expand_stage_tail_words(&materialized_command);
        let mut call = materialized_command.clone();
        call.words = std::iter::once(function_name.clone())
            .chain(args.iter().cloned())
            .collect();
        call.redirect_out = None;
        call.append = None;

        // G-02: no process-cwd save/restore (stage subshell clone, as above).
        let mut subshell = self.pipeline_stage_executor();
        // rubash#3875: the stage gate's parked opens (the pending
        // channel) belong to this stage's redirect list - move the
        // entries that name this stage's own entries into the stage
        // subshell, keyed by the same list positions, and exempt the
        // subshell's first reject gate from clearing them, so the
        // body's binds adopt the gate's one open per entry instead
        // of re-opening by path (the builtin stage's transfer is the
        // strip-aware twin of this move).
        let mut transferred_any = false;
        for (position, redirect) in command.redirects.iter().enumerate() {
            if redirect.fd_var.is_some() {
                continue;
            }
            let target = self.expand_redirect_target(redirect);
            if let Some(file_fd) = self.take_pending_preopened(position, &target) {
                subshell.store_pending_preopened(position, &target, file_fd);
                transferred_any = true;
            }
        }
        if transferred_any {
            subshell.preopened_pending_preserved_once.set(true);
        }
        // rubash#2487: a pipeline element is an execute_in_subshell
        // child — its job_control variable starts erased
        // (jobs.c:5356-5366 without_job_control) even when the
        // enclosing shell ran `set -m`; the monitor flag letter
        // stays in the element's `$-`, and a `set -m` inside the
        // element re-arms the variable through flags.c:257.
        subshell.shell_state.job_control.set(false);
        // GNU execute_cmd.c:6373 do_piping: an element that is not the
        // rightmost is forked with dup2(pipe_out, 1) — the pipe REPLACES
        // whatever fd 1 the enclosing context bound (a function/group
        // call's `>file` redirect included). The stage clone inherits
        // the context's fd-1 entry verbatim, so without this rebind the
        // body's writes follow the enclosing binding and never reach
        // the stage capture — the same rebind the command-substitution
        // child performs (command_substitution.rs, subst.c:7320). The
        // rightmost element gets NO_PIPE: its fd 1 stays the context
        // binding, which is the pipeline's own stdout (rubash#1807).
        if !self.pipeline_final_stage.get() {
            subshell.fd_table.entries.insert(
                1,
                crate::executor::fd_table::FdEntry {
                    read: None,
                    write: Some(FdWriteEndpoint::Stdout),
                    closed: false,
                    dynamic: false,
                },
            );
        }
        // A pipeline member runs in a subshell: caught signal traps reset to
        // the inherited disposition (execute_cmd.c subshell trap reset), so
        // only traps the function body itself installs run at its exit. The
        // ERR trap follows errtrace inheritance like a `( )` child
        // (reset_for_subshell_child, rubash#2482 face b): with `set -E`
        // the parent's ERR trap fires for the body's failing commands.
        crate::builtins::trap::reset_for_subshell_child(&mut subshell.shell_state.env_vars);
        // Function pipeline stages are compound command bodies for errexit
        // (execute_cmd.c execute_function: the body inherits the element's
        // CMD_IGNORE_RETURN), so the subshell keeps the parent's
        // suppress_errexit like the compound-stage path above.
        // If the pipeline driver added +1 suppression only because speculative
        // admission declined a command-substitution command name (e.g.
        // `$(echo f) | cat`), undo that one extra level so the resolved
        // function inherits the pipeline's actual suppress_errexit depth.
        if self.pipeline_stage_added_errexit_suppression.get() {
            subshell.suppress_errexit = subshell.suppress_errexit.saturating_sub(1);
        }
        // rubash#1873: when the element is stage 0 and its fd 0 is the
        // shell's live fd 0 (live_stdin), the mirror stays ABSENT — the
        // body's readers pull the inherited handle / file endpoint the
        // clone's fd table carries (the #761 streaming treatment). Any
        // ambient mirror the clone inherited is removed with it: in
        // this state the live descriptor, not the buffer, is fd 0.
        // rubash#2003: when the element's own fd-0 winner is an fd alias
        // (`<&N`, `< /dev/fd/N`), the descriptor is the element's only
        // stdin channel (execute_cmd.c:2620 execute_pipeline; redir.c
        // do_redirection_internal dups the source onto the element's
        // fd 0). Bind the clone's fd 0 to the source endpoint — dup
        // shares the open file description — and keep the mirror absent
        // like the live_stdin treatment: a body command reading the
        // descriptor channel (`cat`, an external child) otherwise sees
        // an unbound fd 0 and reads EOF while only mirror readers
        // (`read`) are served. A failed dup (unbound source) keeps the
        // mirror fallback.
        let alias_bound = self
            .stage_fd_alias_source(command)
            .is_some_and(|alias_fd| subshell.fd_table.dup_input(0, alias_fd).is_ok());
        // rubash#2483: an armed `pipeline_stdin_stream` binds the
        // stage's fd 0 to a live pipe in the fd table (the streaming
        // tail's and the streaming sandwich's binding) — the mirror
        // must stay absent exactly as in the live_stdin treatment, or
        // the body reads the empty staged mirror and sees EOF while
        // the producer is still writing. The compound funnel receives
        // the same fact as its `streaming_stdin` parameter; this
        // funnel's signature predates it, so the arming field itself
        // is consulted.
        let streaming_stdin = self.pipeline_stdin_stream.is_some();
        if live_stdin || alias_bound || streaming_stdin {
            subshell.shell_state.env_vars.remove(FUNCTION_STDIN);
            subshell.shell_state.env_vars.remove(FUNCTION_STDIN_OFFSET);
        } else {
            subshell
                .shell_state
                .env_vars
                .insert(FUNCTION_STDIN.to_string(), input.to_string());
            subshell
                .shell_state
                .env_vars
                .insert(FUNCTION_STDIN_OFFSET.to_string(), "0".to_string());
            // rubash#2106: the armed mirror IS the element's fd 0 — drop
            // the inherited fd-0 entry so an ambient File binding cannot
            // outrank the pipe payload in the body's read ladder (see
            // execute_compound_pipeline_stage for the full rationale).
            subshell.fd_table.entries.remove(&0);
        }

        // rubash#1605: same final-member rule as the compound stage
        // above — a final function element whose fd 1 IS the shell's own
        // stdout runs uncaptured, so external children in the body
        // inherit the real fd 1 instead of a fresh capture pipe.
        let stream_final_stdout = self.pipeline_final_stage.get()
            && self.pipeline_stdout_stream.is_none()
            && self.final_member_stdout_streams_to_host(command);
        if !stream_final_stdout {
            subshell.stdout_capture = Some(Vec::new());
        }
        // rubash#2483: same live-stderr arming as the compound stage
        // (Executor::pipeline_stage_stderr_live).
        if !self.pipeline_stage_stderr_live {
            subshell.stderr_capture = Some(Vec::new());
        }
        // GNU: a pipeline element's forked child runs the element's simple
        // command itself, so the command's assignment words are processed
        // in the child — subst.c:13153 expand_word_list_internal picks
        // assign_in_env (variables.c:3536) to build the temporary_env, and
        // execute_function (execute_cmd.c:5181) receives it as the
        // function's variable context via push_context
        // (execute_cmd.c:5233/5252). The non-pipeline invocation path
        // (execute_function_command_invocation) performs exactly this
        // apply on the executing executor; the stage clone IS the forked
        // child, so the apply belongs on the clone, before the body runs
        // (rubash#1765: the stage used to drop the prefix assignments
        // entirely and the body saw the outer values).
        let assignment_raws = (materialized_command.assignment_raws.len()
            == materialized_command.assignments.len())
        .then_some(materialized_command.assignment_raws.as_slice());
        let (temporary_assignments, assignments_failed) = subshell.apply_temporary_assignments(
            &materialized_command.assignments,
            assignment_raws,
            &materialized_command.words,
        );
        // GNU variables.c push_context: the call tempenv becomes the
        // function's variable context — recorded so a posix special
        // builtin's merged tempenv inside the body can tell a context
        // binding from an ordinary command tempenv binding (mirrors
        // execute_function_command_invocation).
        subshell.function_tempenv_names.push(
            materialized_command
                .assignments
                .iter()
                .map(|(name, _)| assignment_name_and_append(name).0.to_string())
                .collect(),
        );
        // Direct-stdout builtins in the function consult the thread-local
        // capture, which belongs to an enclosing capture when this stage
        // runs inside one; give the call its own capture.
        // The failure classes mirror execute_function_command_invocation:
        // a posix-fatal tempenv failure or a DISCARD-class expansion error
        // skips the body with status 1 (in the child both end the element);
        // any other failure (default-mode readonly) only diagnosed — the
        // window stays partially applied and the body still runs.
        // rubash#2613: the clone IS the element's forked child, and
        // the plain invocation reaches execute_function with the
        // funnel's dynamic-fd applier bindings already standing in
        // the executing executor's descriptor table — the call's
        // redirect walk resolves a numbered reference to a `{var}`
        // allocation (`{v}>&9 1>&10`) against those bindings. This
        // stage path never ran the applier, so the allocated slot was
        // missing from the clone's space and the reference silently
        // left fd 1 bound to the pipe. Run the SAME applier on the
        // clone for the duration of the call, then undo: one applier,
        // one descriptor space. (The driver's gates already
        // adjudicated the list under their own bracket, so a failure
        // verdict here is not expected; the bindings that stand are
        // what the walk consumes either way.)
        let stage_call_has_varfd = super::redirection::command_has_dynamic_fd_var_redirects(&call);
        if stage_call_has_varfd {
            let _ = subshell.apply_dynamic_fd_var_redirects(&call, true, true);
        }
        // rubash#1605: short of that fatal skip, a final stage whose fd 1
        // IS the shell's own stdout runs the body uncaptured (no
        // thread-local capture frame), exactly as in the compound stage.
        // rubash#4445: same dead-pipe arming as the compound and
        // builtin funnels — a downstream stage that never reads its
        // stdin leaves this function's pipe reader-less past the
        // pipe capacity, so the body's writes must fail with EPIPE
        // instead of buffering without bound. The budget is set
        // INSIDE the capture closure: begin_stdout_capture parks an
        // enclosing frame's budget (a nested capture is not the
        // pipe), so arming outside the frame would be parked away.
        let arm_dead_pipe = self.pipeline_stage_dead_pipe;
        let (thread_captured, result) = if assignments_failed
            && (subshell.posix_assignment_failure_is_fatal() || subshell.evalerror_pending.get())
        {
            subshell.exit_code = 1;
            (Vec::new(), Err(ExecuteError::ExpansionFailure(1)))
        } else if stream_final_stdout {
            (
                Vec::new(),
                subshell.execute_function(&function_name, &args, &call),
            )
        } else {
            crate::executor::shell_options::capture_stdout_streamed(
                self.pipeline_stdout_stream,
                || {
                    if arm_dead_pipe {
                        crate::executor::shell_options::set_stdout_capture_budget(Some(
                            crate::executor::shell_options::DEAD_PIPE_CAPACITY,
                        ));
                    }
                    let result = subshell.execute_function(&function_name, &args, &call);
                    if arm_dead_pipe {
                        crate::executor::shell_options::set_stdout_capture_budget(None);
                    }
                    result
                },
            )
        };
        if stage_call_has_varfd {
            subshell.undo_child_fd_var_redirects();
        }
        // The window dies with the command, before the element's EXIT
        // trap runs (the trap is subshell teardown, after the command
        // completed and its temp vars were popped). The clone is dropped
        // after the stage, so this restore only keeps the clone's own
        // bookkeeping balanced for the trap run below.
        subshell.restore_temporary_assignments(temporary_assignments);
        subshell.function_tempenv_names.pop();
        // GNU execute_cmd.c:1761-1763 (execute_in_subshell): a pipeline
        // element is a forked subshell whose exit — implicit after the body
        // as much as via `exit` — runs the subshell's EXIT trap. The trap
        // table was reset at entry above, so only traps the body installed
        // can fire (rubash#1104: `f | cat` with `trap ... EXIT` inside f
        // carries the trap output down the pipe). Run before harvesting the
        // captures so both the field buffer and the thread-local capture
        // (still open) receive the trap output.
        // (No trampoline fold here, unlike the builtin stage: a no_args
        // DISCARD raised inside a function element's body keeps the
        // pre-set EX_BADUSAGE 2 — GNU 5.3.20 probe: `f() { exit 1 2; };
        // f | cat` reports PIPESTATUS 2. Only a builtin that IS the
        // element folds to 1.)
        let body_status = subshell.last_exit_code();
        let (trap_thread_captured, trap_result) = if stream_final_stdout {
            (Vec::new(), subshell.run_exit_trap_for_status(body_status))
        } else {
            crate::executor::shell_options::capture_stdout_streamed(
                self.pipeline_stdout_stream,
                || {
                    if arm_dead_pipe {
                        crate::executor::shell_options::set_stdout_capture_budget(Some(
                            crate::executor::shell_options::DEAD_PIPE_CAPACITY,
                        ));
                    }
                    let result = subshell.run_exit_trap_for_status(body_status);
                    if arm_dead_pipe {
                        crate::executor::shell_options::set_stdout_capture_budget(None);
                    }
                    result
                },
            )
        };
        let mut output = subshell.stdout_capture.take().unwrap_or_default();
        // rubash#1141: field-sink bytes precede the thread-sink bytes in
        // the assembled output — snapshot the prefix for the recorder.
        crate::executor::shell_options::capture_timing_set_prefix(&output);
        output.extend_from_slice(&thread_captured);
        output.extend_from_slice(&trap_thread_captured);
        // The call's ORDERED redirect list (call.redirects) still carries
        // the stage's output redirects, and execute_function's redirect
        // walk applied them onto the subshell's fd table before the body
        // ran -- GNU execute_cmd.c semantics: an element's redirections
        // run inside the element after the pipe binds fd 1, so the body's
        // writes already landed on the opened targets. Tell the pipeline
        // loop this stage owns its stream placement; the routing walk
        // would re-open `>f` and TRUNCATE what the body just wrote
        // (rubash#412: `printf x | f > OUT` lost pwd's line and the
        // piped payload). Brace-group stages get the same skip via
        // command_is_compound_pipeline_stage; external stages that wire
        // both fds onto one open file set this flag themselves.
        if command_has_output_redirects(command) {
            self.pipeline_stage_fds_pre_wired.set(true);
        }
        let stderr = subshell.stderr_capture.take().unwrap_or_default();

        let status = match (result, trap_result) {
            (Ok(()), Ok(trap_status)) => trap_status,
            (Err(ExecuteError::ExitCode(code)), Ok(_)) => code,
            // rubash#1542: an expansion-phase DISCARD harvested from the
            // element clone keeps its pre-set class status (EX_BADUSAGE
            // 2 for a failed `${var:=word}` bind) — except when this
            // pipeline itself runs inside a parse_and_execute catch,
            // which folds it to EXECUTION_FAILURE like every DISCARD in
            // that frame (builtins/evalstring.c:423-450): a command-
            // substitution body (discard_fold_frame) or an enclosing
            // parse_and_execute frame — eval, or the `-c` driver's
            // run_one_command frame (shell.c; rubash#2528: GNU gives
            // element status 1 under `-c` and inside eval, 2 from the
            // script reader). The script reader_loop (eval.c:111-118)
            // is not such a catch and preserves the 2.
            (Err(ExecuteError::ExpansionFailure(code)), Ok(_)) => {
                if code == 2 && (self.discard_fold_frame() || self.in_parse_and_execute_frame()) {
                    1
                } else {
                    code
                }
            }
            // rubash#1423: the element runs in a subshell — a `return`
            // raised by the element body ends the element with that
            // status instead of unwinding the enclosing function.
            (Err(ExecuteError::Return(code)), Ok(_)) => code,
            // niubash#345: a function pipeline element writing past the
            // consumer's exit is SIGPIPE-killed (status 141).
            (Err(ExecuteError::BrokenPipe), Ok(_)) | (_, Err(ExecuteError::BrokenPipe)) => 141,
            (_, Err(error)) | (Err(error), _) => return Err(error),
        };
        self.report_stage_stdin(
            self.shell_state.env_vars.stdin_rewrites(),
            &subshell.shell_state.env_vars,
        );
        // Drain output substitutions (none expected for <( ) arguments) and
        // delete the materialized input temp files after the call.
        self.finish_process_substitutions(procsub_files)?;
        Ok(Some((
            crate::executor::substitution_metadata::bytes_to_shell_text(&output),
            crate::executor::substitution_metadata::bytes_to_shell_text(&stderr),
            status,
        )))
    }
}
