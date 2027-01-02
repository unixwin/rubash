use super::*;

impl Executor {
    /// GNU execute_cmd.c:1759-1762 execute_in_subshell: the element's child
    /// applies the redirections first and exits with status 1, body unrun,
    /// when one fails. This is the ordered check a simple element already
    /// passes; it reports the first bad entry (ambiguous word, bad
    /// descriptor, unopenable input). A list with a `{var}` entry or a
    /// process substitution is left to the binder, which alone can resolve
    /// the word.
    fn element_redirects_rejected(&mut self, command: &CommandNode) -> Result<bool, ExecuteError> {
        let bound_later = command.redirects.iter().any(|redirect| {
            redirect.fd_var.is_some()
                || crate::parser::raw_word_has_unquoted_process_substitution(
                    &redirect.target_metadata.raw,
                )
        });
        if command.redirects.is_empty() || bound_later {
            return Ok(false);
        }
        let rejection = self.reject_invalid_redirects(command, false, false)?;
        // The binder opens its own descriptors, so a handle parked by the
        // check would only occupy a number.
        self.pending_preopened_redirects.borrow_mut().clear();
        Ok(rejection.is_some())
    }

    pub(in crate::executor) fn execute_compound_pipeline_stage(
        &mut self,
        command: &CommandNode,
        input: &str,
        streaming_stdin: bool,
        live_stdin: bool,
        stdin_is_pipe: bool,
    ) -> Result<(String, String, i32), ExecuteError> {
        // G-02: no process-cwd save/restore — the stage subshell is a clone
        // with its own session cwd field.
        let mut subshell = self.pipeline_stage_executor();
        // rubash#3605: stand in for the pipe_in != NO_PIPE fact GNU's
        // element child carries into execute_in_subshell (its
        // `stdin_redir |= pipe_in` at execute_cmd.c:4570, and the
        // `( )` assign at :1733 that reads pipe_in). The marker is a
        // one-shot: the element's own compound dispatch consumes it —
        // the `( )` :1733 assign and the :826 stdin_redir assignments
        // (which GNU skips for pipe-connected elements because their
        // redirects were consumed pre-dispatch, :1759-1764) — so a
        // nested `( )` or control structure in the body assigns its
        // own verdict only, like GNU.
        subshell.shell_state.element_pipe_stdin.set(stdin_is_pipe);
        // rubash#2557: a pipeline element is a forked child — it does
        // NOT inherit the parent's parse_and_execute catch. The clone
        // constructor renumbers the parent's frames +1 with the child's
        // subshell_depth, which keeps in_parse_and_execute_frame()
        // true inside the clone, so the inner simple command's
        // param_assign_discard_status folds the element's DISCARD to 1
        // under `-c`/eval. GNU's forked child runs outside the parent's
        // parse_and_execute loop: its DISCARD is preserved by
        // execute_in_subshell's catch (execute_cmd.c:1821-1825 — a
        // non-EXIT result keeps last_command_exit_value, the pre-set
        // EX_BADUSAGE 2), and the parent reads the child's exit status.
        // The compound harvest below is deliberately raw, so the leak
        // must close at this fork boundary: drop the inherited frames
        // on the clone. An eval inside the body pushes its own frame
        // and still folds (child-side catch), matching GNU.
        subshell.parse_and_execute_frames.clear();
        // rubash#2487: a pipeline element is an execute_in_subshell
        // child — its job_control variable starts erased
        // (jobs.c:5356-5366 without_job_control) even when the
        // enclosing shell ran `set -m`; the monitor flag letter
        // stays in the element's `$-`, and a `set -m` inside the
        // element re-arms the variable through flags.c:257.
        subshell.shell_state.job_control.set(false);
        // GNU execute_cmd.c:6373 do_piping: an element that is not the
        // rightmost is forked with dup2(pipe_out, 1) — the pipe REPLACES
        // whatever fd 1 the enclosing context bound (a group/function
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
        // A compound pipeline element passes execute_in_subshell, which
        // resets loop_level to 0 (execute_cmd.c:1642, Posix interp 842)
        // ONLY above compat44 (execute_cmd.c:1641: `if
        // (shell_compatibility_level > 44) loop_level = 0;`):
        // break/continue inside `{ break; } | cat` are "only meaningful"
        // there even when the pipeline sits in a loop — unlike a SIMPLE
        // element, which inherits the depth (rubash#1064). At compat44
        // and below the element keeps the inherited depth like a simple
        // element (audit B4-F07).
        if crate::builtins::shopt::compatibility_level(&subshell.shell_state.env_vars) > 44 {
            subshell.shell_state.inherited_loop_depth = 0;
        }
        // A pipeline member runs in a subshell: caught signal traps reset to
        // the inherited disposition (execute_cmd.c subshell trap reset), so
        // only traps set inside the member run at its exit. The ERR trap
        // follows errtrace inheritance exactly like a `( )` child
        // (reset_for_subshell_child): GNU fires it for a failing command
        // inside a pipeline element when `set -E` is on — `( false ) |
        // cat` and `f | cat` with a failing `f` body both fire once,
        // inside the element (rubash#2482 face b).
        crate::builtins::trap::reset_for_subshell_child(&mut subshell.shell_state.env_vars);
        // GNU execute_cmd.c execute_pipeline (2702-2708 left elements,
        // 2722-2723 rightmost) propagates the pipeline command's
        // CMD_IGNORE_RETURN into EVERY element, and a group command pushes
        // it into its inner list (1104-1108). The stage subshell therefore
        // inherits the parent's errexit suppression verbatim: at top level
        // (ignore_return clear) `{ false; echo x; } | cat` dies on `false`,
        // while under `!`/if/while/&&/||/comsub suppression the same group
        // runs to completion (set-e1.sub:40 prints `A 1`).
        subshell
            .shell_state
            .env_vars
            .insert(FUNCTION_STDIN.to_string(), input.to_string());
        subshell
            .shell_state
            .env_vars
            .insert(FUNCTION_STDIN_OFFSET.to_string(), "0".to_string());
        // rubash#761: a streaming tail's body reads fd 0 (the real OS pipe
        // bound by `execute_external_prefix_streaming_tail`). Leave
        // FUNCTION_STDIN ABSENT so `read`/`mapfile` inside the body pull the
        // live pipe instead of short-circuiting to an empty mirror
        // (read_io.rs:361-363); the subshell inherits the fd-0 file endpoint
        // through the cloned fd table.
        // rubash#1873: the same absence when the element is stage 0 and
        // its fd 0 is the shell's live fd 0 (live_stdin) — the body's
        // readers pull the inherited handle / file endpoint the clone's
        // fd table carries.
        if streaming_stdin || live_stdin {
            subshell.shell_state.env_vars.remove(FUNCTION_STDIN);
            subshell.shell_state.env_vars.remove(FUNCTION_STDIN_OFFSET);
        }
        // rubash#2106: when the mirror stays armed it IS the element's
        // fd 0 (the inter-stage pipe, execute_cmd.c:2620 execute_pipeline).
        // The clone also inherited the enclosing context's fd-0 entry,
        // and a File endpoint there outranks the mirror in the fd-0 read
        // ladder (read_io.rs: a File binding is a real open file
        // description whose EOF is final — the niubash#276 rule, written
        // for a compound's OWN binding). Inside a stage that precedence
        // serves the ambient binding instead of the pipe:
        // `{ awk | while read …; } < file > /dev/null` iterated over the
        // group's file in the loop element and never saw the pipe
        // payload. Drop the inherited entry; the element's own fd-0
        // redirections still bind inside the subshell afterwards (the
        // #2003 alias arm below; execute_command's redirect application)
        // — GNU's pipe-first, then-the-element's-redirections order.
        if !streaming_stdin && !live_stdin {
            subshell.fd_table.entries.remove(&0);
        }
        // rubash#2003: when the element's own fd-0 winner is an fd alias
        // (`<&N`, `< /dev/fd/N`), GNU binds the element's fd 0 to that
        // descriptor (execute_cmd.c:2620 execute_pipeline forks the
        // element with the shell's descriptors; redir.c
        // do_redirection_internal dups the source onto fd 0) — the
        // descriptor is the element's ONLY stdin channel. Arming the
        // FUNCTION_STDIN mirror with the resolved payload as well makes
        // mirror readers drain the mirror and then fall through to the
        // endpoint, serving the same bytes twice (a stage-0 read loop
        // iterated its input twice), so bind the clone's fd 0 to the
        // source endpoint — dup shares the open file description — and
        // drop the mirror, the live_stdin treatment above. A failed dup
        // (unbound source) keeps the mirror fallback.
        //
        // rubash#2591: this bind is only the clone's preliminary
        // descriptor channel. The element's body re-applies its own
        // redirections inside the subshell (with_command_input_redirects
        // → bind_command_fd0_input), and THAT application owns the
        // open-vs-dup distinction: a SPELLED `< /dev/fd/N` winner is
        // served there as redir.c:725's plain open (fresh, via
        // loop_redirect_input's reopen arm) and displaces this bind,
        // while a `<&N` winner keeps the shared serve this dup models
        // (redir.c:1193). An earlier funnel-side fresh bind here was
        // superseded by that inner application on every path and has
        // been removed — one owner for the distinction, not two.
        if let Some(alias_fd) = self.stage_fd_alias_source(command) {
            if subshell.fd_table.dup_input(0, alias_fd).is_ok() {
                subshell.shell_state.env_vars.remove(FUNCTION_STDIN);
                subshell.shell_state.env_vars.remove(FUNCTION_STDIN_OFFSET);
            }
        }
        let raws_aligned = command.assignment_raws.len() == command.assignments.len();
        for (index, (name, value)) in command.assignments.iter().enumerate() {
            // rubash#3499: GNU abandons the list at the first expansion
            // failure (subst.c:4288-4296) — a later assignment RHS is
            // never expanded (its command substitutions never run).
            if subshell.shell_state.parameter_bad_substitution.get() {
                break;
            }
            let (base_name, _) = assignment_name_and_append(name);
            let raw = raws_aligned
                .then(|| command.assignment_raws.get(index))
                .flatten()
                .map(String::as_str);
            let expanded_value = subshell.expand_assignment_value_with_raw(name, value, raw);
            subshell
                .shell_state
                .env_vars
                .insert(base_name.to_string(), expanded_value);
        }

        // rubash#1605 (residual of #1454): when this stage is the
        // pipeline's final member and its fd 1 IS the shell's own stdout
        // (the final_member_stdout_streams_to_host predicate: no output
        // redirect on the element, fd 1 open on the Stdout endpoint, no
        // enclosing capture), GNU execute_cmd.c execute_pipeline runs the
        // element with the inherited stdout — `echo hi | { readlink
        // /proc/self/fd/1; }` names the shell's stdout target. An fd-1
        // capture here would resolve the body's external children to the
        // capture pipe instead (a fresh pipe), so skip both capture
        // layers and let the body write straight to the live endpoint;
        // the stage's returned stdout stays empty. The stderr capture is
        // unaffected.
        let stream_final_stdout = self.pipeline_final_stage.get()
            && self.pipeline_stdout_stream.is_none()
            && self.final_member_stdout_streams_to_host(command);
        if !stream_final_stdout {
            subshell.stdout_capture = Some(Vec::new());
        }
        // rubash#2483: a concurrent driver running this stage against
        // live streams leaves its stderr uncaptured (see the field doc
        // on Executor::pipeline_stage_stderr_live).
        if !self.pipeline_stage_stderr_live {
            subshell.stderr_capture = Some(Vec::new());
        }

        // GNU execute_cmd.c execute_pipeline + redir.c do_redirection_internal:
        // inside the element's subshell the pipe is bound to fd 1 first and
        // the element's own redirections run after it — `( inner ) >/dev/null`
        // rebinds fd 1 for the whole body, so an inner `3>&1` duplicates the
        // null device, not the pipe. Keep redirect_out/append on the stage
        // command so the compound-redirect propagation applies them inside.
        // Builtins that write the process stdout directly (notably the exec
        // builtin's printenv/external fallback via io::stdout()) bypass the
        // subshell's stdout_capture field, so their output would leak past a
        // downstream pipe element. Wrap the stage in the same thread-local
        // stdout capture execute_builtin_pipeline_stage uses and merge both
        // capture sources.
        let saved_capture = if stream_final_stdout {
            None
        } else {
            let saved = crate::executor::shell_options::begin_stdout_capture();
            // niubash#345: this element is the shell-side producer when the
            // driver armed `pipeline_stdout_stream`; give its capture frame the
            // pipe target so the body streams (nested frames still capture).
            crate::executor::shell_options::set_capture_stream(self.pipeline_stdout_stream);
            Some(saved)
        };

        // rubash#2482 face b: a `( )` element's own completion takes
        // no wait-side ERR adjudication — GNU's execute_pipeline has
        // no wait frame for the element itself (the :769 fire belongs
        // to a frame that forked a subshell COMMAND). Mark the stage
        // root depth so execute_command's subshell tail can tell the
        // element's own completion from a nested `( )` command's
        // (which sits deeper and keeps its fire).
        if command.subshell_command.is_some() {
            // rubash#2722: paren absorb, the pipeline twin of the
            // background path's background_paren_absorbable coalesce.
            // GNU forks ONE child per pipeline element
            // (execute_cmd.c:2620 execute_pipeline): when the element
            // IS a `( )`, that fork is the subshell — the child runs
            // execute_in_subshell's level increment as its element
            // dispatch, so the body observes exactly one level. The
            // stage clone has already paid the element level
            // (command_substitution_executor's +1) and the subshell
            // node would bump a second time in
            // execute_subshell_command_with_redirects, reporting
            // $BASH_SUBSHELL one too deep (`( echo $BASH_SUBSHELL ) |
            // cat` printed 2). Hand the paid level back before
            // dispatch: the node's own bump lands on the stage level,
            // a nested `( )` in the body still bumps from there, and
            // the BASHPID fabrication (pid + depth - origin) stays
            // distinct from the parent's. The root-depth marker below
            // records the post-absorb dispatch depth, which is what
            // the execute_command tail compares against.
            subshell
                .shell_state
                .subshell_depth
                .set(subshell.shell_state.subshell_depth.get().saturating_sub(1));
            subshell
                .subshell_element_root_depth
                .set(Some(subshell.shell_state.subshell_depth.get()));
        }
        // rubash#4445: a downstream stage that never reads its stdin
        // leaves this stage's pipe reader-less — arm the capture's
        // dead-pipe budget so the body's writes fail with EPIPE
        // once the pipe capacity is written (BUG_PUTIOERR). Only a
        // begun capture frame can carry the budget.
        if saved_capture.is_some() && self.pipeline_stage_dead_pipe {
            crate::executor::shell_options::set_stdout_capture_budget(Some(
                crate::executor::shell_options::DEAD_PIPE_CAPACITY,
            ));
        }
        let redirects_rejected = subshell.element_redirects_rejected(command);
        let result = if !matches!(redirects_rejected, Ok(false)) {
            redirects_rejected.and(Err(ExecuteError::ExitCode(1)))
        } else if command.brace_group.is_some() {
            subshell.compound_redirect_failed.set(false);
            match subshell.execute_brace_group_pipeline(command) {
                // The group's own redirect failed (redir.c:237): the
                // element reports it and exits 1, the others still run.
                Err(ExecuteError::IoError(error)) if subshell.compound_redirect_failed.get() => {
                    let message = format!(
                        "{}{}\n",
                        subshell.compound_redirect_error_prefix(command),
                        crate::posix_errors::message(&error)
                    );
                    let _ = subshell.write_default_stderr(message.as_bytes());
                    subshell.finish_brace_redirect_failure(command).map(|_| ())
                }
                other => other.map(|_| ()),
            }
        } else {
            subshell.execute_command(command)
        };
        subshell.subshell_element_root_depth.set(None);
        // A failglob-aborted redirect expansion must escape the stage
        // boundary (GNU subst.c:12663-12668 DISCARD): the forked child owns
        // the element's do_redirections, so the parent never re-applies
        // them. Converting the abort into a stage status here would let the
        // parent's routing phase re-expand the target, print `no match' a
        // second time, and open the literal — propagate instead.
        if subshell.shell_state.redirect_failglob_seen.replace(false) {
            if let Err(error) = result {
                // rubash#846: the thread-local stdout capture above is
                // active — restore it before propagating so later stdout
                // writes in the script are not swallowed into the
                // orphaned buffer.
                if let Some(saved) = saved_capture {
                    crate::executor::shell_options::restore_stdout_capture(saved);
                }
                return Err(error);
            }
        }
        // GNU execute_cmd.c:1761-1763 (execute_in_subshell): a pipeline
        // element is a forked subshell whose exit — implicit after the body
        // as much as via `exit` — runs the subshell's EXIT trap
        // (subshell_exit -> run_exit_trap; trap4.sub's group without a
        // trailing `exit` still prints its "in trap EXIT"). The trap table
        // was reset at entry (reset_for_subshell above), so only traps the
        // body itself installed can fire; the explicit-`exit` case already
        // consumed the action through the exit builtin, and take_exit_trap
        // leaves nothing for this second run.
        let body_status = subshell.last_exit_code();
        let trap_result = subshell.run_exit_trap_for_status(body_status);
        if saved_capture.is_some() && self.pipeline_stage_dead_pipe {
            crate::executor::shell_options::set_stdout_capture_budget(None);
        }
        // rubash#1605: a streamed final stage installed no thread capture
        // (saved_capture is None); its bytes already went to the live
        // stdout, so there is nothing to take or restore.
        let mut thread_output = if saved_capture.is_some() {
            crate::executor::shell_options::take_stdout_capture()
        } else {
            Vec::new()
        };
        let mut output = subshell.stdout_capture.take().unwrap_or_default();
        let stderr = subshell.stderr_capture.take().unwrap_or_default();

        if let Some(saved) = saved_capture {
            crate::executor::shell_options::restore_stdout_capture(saved);
        }
        // rubash#1141: the stage's output assembles field-sink bytes
        // first, thread-sink bytes after — snapshot the prefix totals so
        // the timing recorder can place thread arrivals behind them.
        crate::executor::shell_options::capture_timing_set_prefix(&output);
        output.append(&mut thread_output);

        let status = match (result, trap_result) {
            (Ok(()), Ok(trap_status)) => trap_status,
            (Err(ExecuteError::ExitCode(code)), Ok(_)) => code,
            (Err(ExecuteError::ExpansionFailure(code)), Ok(_)) => code,
            // rubash#1423: a pipeline element runs in a subshell, so a
            // `return` raised by the element body ends the ELEMENT with
            // that status — it must not unwind the enclosing function
            // (GNU: `{ return 3; } | cat` inside f leaves f running).
            (Err(ExecuteError::Return(code)), Ok(_)) => code,
            // niubash#345: the stage's fd-1 write hit a broken pipe (the
            // downstream consumer exited): the element is SIGPIPE-killed, so
            // report 141 rather than unwinding the whole pipeline.
            (Err(ExecuteError::BrokenPipe), Ok(_)) | (_, Err(ExecuteError::BrokenPipe)) => 141,
            (_, Err(error)) | (Err(error), _) => return Err(error),
        };
        // The subshell's FUNCTION_STDIN cursor is the element's fd-0
        // consumption within `input`; report it for the driver writeback.
        self.report_stage_stdin(
            self.shell_state.env_vars.stdin_rewrites(),
            &subshell.shell_state.env_vars,
        );

        Ok((
            crate::executor::substitution_metadata::bytes_to_shell_text(&output),
            crate::executor::substitution_metadata::bytes_to_shell_text(&stderr),
            status,
        ))
    }
}
