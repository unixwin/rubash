use super::redirection::OutputTarget;
use super::*;
use crate::executor::markers::STORAGE_WORD_PREFIX;
use crate::executor::pipeline_exec::command_is_compound_pipeline_stage;

/// niubash#345: adopt a duplicated host handle as a child's `Stdio`. The
/// caller hand-duplicates the pipeline write end so the child owns a private
/// copy (the parent keeps its own until the producer stage returns).
pub(in crate::executor) fn stdio_from_fd_handle(handle: crate::fd::HANDLE) -> Stdio {
    #[cfg(windows)]
    {
        use std::os::windows::io::FromRawHandle;
        unsafe { Stdio::from_raw_handle(handle as *mut std::ffi::c_void) }
    }
    #[cfg(unix)]
    {
        use std::os::unix::io::FromRawFd;
        unsafe { Stdio::from_raw_fd(handle) }
    }
}

impl Executor {
    // execute_cmd.c:2704 execute_pipeline runs an already parsed command.
    // Unlike a fresh substitution, its alias tokens have already passed
    // parse.y:3249 alias_expand_token, including the AL_BEINGEXPANDED guard.
    fn pipeline_stage_executor(&self) -> Executor {
        let mut stage = self.command_substitution_executor();
        if self.alias_streamed() {
            stage.mark_alias_streamed();
        }
        stage
    }

    pub(in crate::executor) fn execute_lastpipe_stage(
        &mut self,
        command: &CommandNode,
        input: &str,
    ) -> Result<(String, String, i32), ExecuteError> {
        let old_stdin = self.shell_state.env_vars.get(FUNCTION_STDIN).cloned();
        let old_stdin_offset = self
            .shell_state
            .env_vars
            .get(FUNCTION_STDIN_OFFSET)
            .cloned();
        // rubash#1902: the element's fd 0 is the inter-stage pipe; the
        // fd-fact sync reads the fact beside the mirror (restored with
        // it below), like execute_pipeline_stage's installation.
        let old_stage_pipe_fact = self.shell_state.env_vars.get(FD0_STAGE_PIPE).cloned();
        self.shell_state
            .env_vars
            .insert(FUNCTION_STDIN.to_string(), input.to_string());
        self.shell_state
            .env_vars
            .insert(FUNCTION_STDIN_OFFSET.to_string(), "0".to_string());
        self.shell_state
            .env_vars
            .insert(FD0_STAGE_PIPE.to_string(), "1".to_string());
        // The staged mirror IS the stage's fd 0 (same invariant as
        // execute_pipeline_stage): GNU runs the lastpipe element in the
        // current shell with the pipe dup2'd onto fd 0
        // (execute_cmd.c:2758), so a PERSISTENT fd-0 binding (`exec
        // 0<target`, an enclosing `done < file` stream bind) must not
        // shadow the staged payload. Clear the slot for the element and
        // restore it below — the parent keeps its descriptor.
        let saved_stage_fd0 = self.fd_table.entries.remove(&0);
        let stdin_rewrites = self.shell_state.env_vars.stdin_rewrites();

        let saved_stdout_capture = self.stdout_capture.take();
        let saved_stderr_capture = self.stderr_capture.take();
        self.stdout_capture = Some(Vec::new());
        self.stderr_capture = Some(Vec::new());

        // The element's own output redirections stay on the command: the
        // lastpipe element runs in the current shell, and its `>file` /
        // `>/dev/null` must rebind fd 1 for the body the way GNU's
        // do_redirection_internal does inside the element (see
        // execute_compound_pipeline_stage).
        // Direct-stdout builtins in the stage consult the thread-local
        // capture, which belongs to an enclosing capture when this pipeline
        // runs inside one; give the stage its own capture.
        let (thread_captured, result) = crate::executor::shell_options::capture_stdout(|| {
            // GNU execute_pipeline hands the lastpipe element to
            // execute_command in the current shell, where cm_group
            // dispatches to execute_group_command (execute_cmd.c:1104).
            // execute_command's compound dispatch has no brace-group arm —
            // the AST loop peels groups into execute_brace_group_pipeline
            // first — so a typed group node here fell to
            // execute_empty_words_command and dropped the body
            // (rubash#1320). Dispatch the group to that port the way
            // execute_compound_pipeline_stage does.
            if command.brace_group.is_some() {
                self.execute_brace_group_pipeline(command).map(|_| ())
            } else {
                self.execute_command(command)
            }
        });
        let mut output = self.stdout_capture.take().unwrap_or_default();
        output.extend_from_slice(&thread_captured);
        let stderr = self.stderr_capture.take().unwrap_or_default();
        self.stdout_capture = saved_stdout_capture;
        self.stderr_capture = saved_stderr_capture;
        // In-shell stage: the cursor visible on self is the element's real
        // fd-0 consumption within `input` (execute_cmd.c:2758 lastpipe).
        self.report_stage_stdin(stdin_rewrites, &self.shell_state.env_vars);
        // Restore the ambient fd-0 binding the element replaced (GNU's
        // in-shell dup2 is undone after the element — the shell keeps its
        // own descriptor, redir.c RX_ACTIVE persistence for `exec
        // 0<target`).
        match saved_stage_fd0 {
            Some(entry) => {
                self.fd_table.entries.insert(0, entry);
            }
            None => {
                self.fd_table.entries.remove(&0);
            }
        }
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            FD0_STAGE_PIPE,
            old_stage_pipe_fact,
        );
        restore_optional_env_var(&mut self.shell_state.env_vars, FUNCTION_STDIN, old_stdin);
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            FUNCTION_STDIN_OFFSET,
            old_stdin_offset,
        );
        // GNU execute_cmd.c:2758: the lastpipe stage runs in the current
        // shell.  `exit N` must therefore exit the current shell, not just
        // set the pipeline's exit status.  Convert ExitCode to LastpipeExit
        // so it propagates past the pipeline-status match in execute_ast_inner.
        match result {
            Ok(()) => {}
            Err(ExecuteError::ExitCode(code)) => {
                self.exit_code = code;
                return Err(ExecuteError::LastpipeExit(code));
            }
            // niubash#345: the lastpipe element is a shell-side producer too;
            // a broken pipe terminates it with the SIGPIPE status (141).
            Err(ExecuteError::BrokenPipe) => {
                self.exit_code = 141;
            }
            Err(error) => return Err(error),
        }

        Ok((
            crate::executor::substitution_metadata::bytes_to_shell_text(&output),
            crate::executor::substitution_metadata::bytes_to_shell_text(&stderr),
            self.last_exit_code(),
        ))
    }

    /// rubash#2895: a coproc in LAST pipeline position is set up in
    /// the CURRENT shell. GNU execute_pipeline (execute_cmd.c:2620)
    /// sends every element through execute_command_internal, whose
    /// cm_coproc dispatch (execute_cmd.c:667-669) calls execute_coproc
    /// in the parent shell itself — no element subshell — so the
    /// coproc's job registration and COPROC bindings land in the
    /// parent, and the element's pipe_in is closed unread
    /// (execute_cmd.c:2574 close_pipes): the coproc's stdin is its own
    /// pipe, never the pipeline's. The generic compound-stage route
    /// runs the element on a throwaway clone, which discarded the
    /// registration and left COPROC unset in the parent (and the
    /// orphaned child's writes died on a closed pipe). Run the
    /// command on this executor instead, under the stage's captures;
    /// the element produces no pipeline output (its stdout is the
    /// coproc pipe), so the returned streams are whatever the setup
    /// itself printed.
    pub(in crate::executor) fn execute_coproc_pipeline_tail(
        &mut self,
        command: &CommandNode,
    ) -> Result<(String, String, i32), ExecuteError> {
        let saved_stdout_capture = self.stdout_capture.take();
        let saved_stderr_capture = self.stderr_capture.take();
        self.stdout_capture = Some(Vec::new());
        self.stderr_capture = Some(Vec::new());
        let (thread_captured, result) =
            crate::executor::shell_options::capture_stdout(|| self.execute_command(command));
        let mut output = self.stdout_capture.take().unwrap_or_default();
        output.extend_from_slice(&thread_captured);
        let stderr = self.stderr_capture.take().unwrap_or_default();
        self.stdout_capture = saved_stdout_capture;
        self.stderr_capture = saved_stderr_capture;
        match result {
            Ok(()) => {}
            Err(ExecuteError::ExitCode(code)) => {
                self.exit_code = code;
            }
            Err(error) => return Err(error),
        }
        Ok((
            crate::executor::substitution_metadata::bytes_to_shell_text(&output),
            crate::executor::substitution_metadata::bytes_to_shell_text(&stderr),
            self.last_exit_code(),
        ))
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
        let result = if command.brace_group.is_some() {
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
            (Err(ExecuteError::BrokenPipe), Ok(_)) => 141,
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
            (Err(ExecuteError::BrokenPipe), Ok(_)) => 141,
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

    /// Runs a builtin command inside a subshell for a pipeline stage and
    /// captures its stdout/stderr/status. Bash runs every pipeline element in
    /// a subshell, so special builtins like `set`, `export`, `type`, `trap`
    /// work as pipeline stages without leaking state to the parent.
    pub(in crate::executor) fn execute_builtin_pipeline_stage(
        &mut self,
        command: &CommandNode,
        input: &str,
        streaming_stdin: bool,
        live_stdin: bool,
    ) -> Result<Option<(String, String, i32)>, ExecuteError> {
        if command.words.is_empty() {
            return Ok(None);
        }
        // GNU bash field-splits the expanded first word before command
        // dispatch, so `v="echo hi"; $v | cat` runs the builtin echo in this
        // stage. expand_word alone would classify the joined "echo hi" string
        // as a non-builtin name and fall through to the external stage.
        let expanded_first = self.expand_stage_first_word(command);
        let Some(expanded_name) = expanded_first.first() else {
            return Ok(None);
        };
        if !self.routes_as_builtin(expanded_name) {
            return Ok(None);
        }

        let mut call = command.clone();
        call.redirect_out = None;
        call.append = None;

        let saved_capture = crate::executor::shell_options::begin_stdout_capture();
        // niubash#345: this builtin element is the shell-side producer when
        // the driver armed `pipeline_stdout_stream`; bind its capture frame
        // to the pipe so an unbounded writer streams.
        crate::executor::shell_options::set_capture_stream(self.pipeline_stdout_stream);

        // Bash applies a pipeline element's redirections before running the
        // command (redir.c do_redirection_internal runs for every command). A
        // failing dup must abort the command with its diagnostic routed through
        // the already-redirected fd2 -- which, after a 2>&1 dup, is this
        // stage's pipe. The stripped clone below never reached that machinery,
        // so "echo foo 2>&1 >&$v | cat" silently ran echo instead of failing
        // with a $v: Bad file descriptor diagnostic down the pipe. Run the same
        // ordered redirect preflight the top-level builtin path uses, while the
        // stdout capture is active so a 2>&1-routed diagnostic lands in this
        // stage's stdout (the pipe) exactly like GNU's.
        // rubash#846: the preflight can return Err (unopenable `>file`).
        // Restore the active thread-local capture before propagating or
        // every later stdout write is swallowed into the orphaned buffer.
        let (builtin_stage_output_redirect_failed, builtin_stage_preopened) =
            match self.pipeline_stage_output_redirect_fails_with_preopened(&call) {
                Ok(pair) => pair,
                Err(error) => {
                    crate::executor::shell_options::restore_stdout_capture(saved_capture);
                    return Err(error);
                }
            };
        // rubash#3875: park the clone gate's opens back into the
        // pending channel (its walk adopted most of them from there)
        // so the driver's routing walk — which applies the original
        // command's list, the same positions this gate walked —
        // adopts the entries' one open instead of re-opening by path.
        self.park_preopened_redirects(&call, &builtin_stage_preopened);
        if builtin_stage_output_redirect_failed {
            // rubash#1844: same pre-wired contract as the stage
            // preflight in pipeline_exec.rs — the element died at
            // do_redirections; the driver must not re-apply its list.
            self.pipeline_stage_fds_pre_wired.set(true);
            let captured = crate::executor::shell_options::take_stdout_capture();
            crate::executor::shell_options::restore_stdout_capture(saved_capture);
            return Ok(Some((
                crate::executor::substitution_metadata::bytes_to_shell_text(&captured),
                String::new(),
                1,
            )));
        }

        // rubash#1835: the stderr file redirects join redirect_out/append
        // under the driver's sole ownership. The clone used to keep them,
        // so the builtin's immediate-channel diagnostics were written to
        // the file DURING the stage — and the driver's
        // route_pipeline_stage_streams then re-applied the same redirect,
        // its truncating setup open erasing the bytes it was about to
        // route (the captured stderr was empty: it had never entered the
        // capture). With the clone stripped, diagnostics land in the
        // stage's stderr capture exactly like a stage without its own
        // `2>`, and the driver applies the redirect once (GNU applies a
        // pipeline element's redirections once, in the element's
        // subshell: execute_cmd.c:2620 execute_pipeline). The preflight
        // above already validated the unstripped list (failing dups keep
        // their in-pipe diagnostics). Fd-2 dup entries (`2>&1`) are
        // stripped too: applied in-clone they merge the diagnostics
        // into the stdout capture before the driver can resolve the
        // dup against the ordered list — `2>&1 >f` then wrongly lands
        // in f, and `>f 2>&1` loses the text between the clone's file
        // write and the driver's truncating setup. The driver's walk
        // resolves the dup in list order against the original command,
        // which is exactly GNU's ordering.
        call.redirect_err = None;
        call.redirect_err_append = None;
        // rubash#2106: the fd-1 half of the same double application. The
        // retain below used to strip only the fd-2 assignments, so an
        // element's own fd-1 entries (`> own.txt`, `1>&2`) stayed in the
        // clone's list and the subshell applied them itself — an external
        // leaf wrote straight to the file, a builtin straight to the
        // rebound fd 1 — after which the driver's route re-applied the
        // same redirect from the (empty) capture and its truncating
        // setup open erased the bytes (`printf … | command awk '…'
        // > own.txt` produced an empty own.txt, in a redirected group or
        // not). GNU applies an element's redirections ONCE, in the
        // element's fork (execute_cmd.c:2620 execute_pipeline -> redir.c
        // do_redirection_internal); in this model the driver's ordered
        // walk IS that single application, so every output-side entry
        // assigning fd 1 or fd 2 leaves the clone. Numbered assignments
        // (fd >= 3) stay: no stream routes through them, and the clone's
        // fd table is where their bindings must live. Input-side
        // entries stay too — the driver routes only output streams, and
        // a DuplicateInput assigning fd 1 (`1<&2`) is an fd-1 assignment
        // the walk resolves, while one assigning fd 0 (`<&2`) is the
        // element's stdin and stays.
        // rubash#3875: the strip predicate, shared with the
        // preopened transfer below (which re-keys parked handles by
        // the positions entries hold AFTER this strip).
        let stage_redirect_stripped = |redirect: &crate::parser::Redirect| -> bool {
            if redirect.fd_var.is_some() {
                return false;
            }
            match redirect.kind {
                crate::parser::RedirectKind::CombinedOutput
                | crate::parser::RedirectKind::CombinedAppend => true,
                crate::parser::RedirectKind::Output
                | crate::parser::RedirectKind::Append
                | crate::parser::RedirectKind::ClobberOutput
                | crate::parser::RedirectKind::DuplicateOutput => {
                    matches!(redirect.fd, None | Some(1) | Some(2))
                }
                crate::parser::RedirectKind::DuplicateInput => {
                    matches!(redirect.fd, Some(1) | Some(2))
                }
                crate::parser::RedirectKind::ReadWrite => redirect.writes_output(),
                // `>&- >f`: with `>f` gone the close would outlive it.
                crate::parser::RedirectKind::CloseOutput => {
                    let fd = redirect.fd.unwrap_or(1);
                    let list = &command.redirects;
                    fd <= 2
                        && list
                            .iter()
                            .rposition(|entry| entry == redirect)
                            .is_some_and(|close| {
                                list[close + 1..].iter().any(|later| {
                                    later.fd_var.is_none()
                                        && later.writes_output()
                                        && later.fd.unwrap_or(1) == fd
                                })
                            })
                }
                _ => false,
            }
        };
        call.redirects
            .retain(|redirect| !stage_redirect_stripped(redirect));

        let mut subshell = self.pipeline_stage_executor();
        subshell
            .pipeline_stage_word_memo
            .replace(self.pipeline_stage_word_memo.borrow().clone());
        // rubash#3875: hand the subshell the parked handles for the
        // entries that survive the strip, re-keyed to their stripped
        // positions: the parent's reject probe and stage gates
        // already performed those entries' one open (GNU opens each
        // entry once, redir.c do_redirections), so the subshell's
        // funnels adopt instead of re-opening — a re-open fails
        // EACCES on a target created without owner-write (umask
        // masking 0200). The one-shot flag keeps the subshell's
        // first reject gate from clearing the transferred entries
        // before its probe and bind walks can adopt them.
        {
            let mut stripped_position = 0usize;
            for (position, redirect) in command.redirects.iter().enumerate() {
                if stage_redirect_stripped(redirect) {
                    continue;
                }
                let target = self.expand_redirect_target(redirect);
                if let Some(file_fd) = self.take_pending_preopened(position, &target) {
                    subshell.store_pending_preopened(stripped_position, &target, file_fd);
                }
                stripped_position += 1;
            }
            subshell.preopened_pending_preserved_once.set(true);
        }
        // rubash#2487: a pipeline element is an execute_in_subshell
        // child — its job_control variable starts erased
        // (jobs.c:5356-5366 without_job_control) even when the
        // enclosing shell ran `set -m`; the monitor flag letter
        // stays in the element's `$-`, and a `set -m` inside the
        // element re-arms the variable through flags.c:257.
        subshell.shell_state.job_control.set(false);
        // A pipeline member runs in a subshell: caught signal traps reset to
        // the inherited disposition (execute_cmd.c subshell trap reset), so
        // only traps the member itself installs run at its exit. The
        // compound and function stages already reset at entry; this
        // builtin stage missed it, so the parent's live EXIT action
        // fired at the element's teardown (run_exit_trap_for_status
        // below) and again at shell exit (rubash#3409: `trap 'echo
        // bye' EXIT; type ls | cat` printed `bye` twice). GNU
        // disarms the EXIT trap in the forked element child:
        // execute_cmd.c:4833 reset_signal_handlers() in the
        // already-forked simple-command child, via trap.c:1433
        // reset_or_restore_signal_handlers (SIG_TRAPPED cleared for
        // EXIT_TRAP, trap string kept); the element still runs its
        // exit trap (shell.c:1054 subshell_exit calls run_exit_trap
        // only if signal_is_trapped(0)), so a trap set INSIDE the
        // element re-arms and fires, exactly as the compound and
        // function stages already behave.
        crate::builtins::trap::reset_for_subshell_child(&mut subshell.shell_state.env_vars);
        // GNU execute_cmd.c:6373 do_piping: EVERY element is forked with
        // its fd 1 bound to the pipeline — the pipe for a non-rightmost
        // element, the pipeline's own stdout for the rightmost — never to
        // whatever fd 1 the enclosing context happened to bind. The stage
        // clone inherits the context's fd-1 entry verbatim, so an
        // enclosing compound's output binding (a group's/function call's
        // `>file`, realized in the fd table by
        // open_compound_output_redirects) survived into the stage: an
        // external or emulated leaf resolved its stdout to that File
        // handle and the stage materialized empty while the bytes went
        // to the compound's target (rubash#2106: `{ awk | while read …; }
        // <<EOF > /dev/null` iterated zero times). The function and
        // compound stage executors rebind the clone's fd 1 for their
        // non-final elements; this executor missed the rebind entirely.
        // It is unconditional here (final stage included) because the
        // sequential driver materializes EVERY builtin stage's output
        // and applies the stage's own — and the pipeline's — output
        // redirects to the captured stream itself: a final element
        // keeping the ambient binding lost its output the same way when
        // it carried its own redirect (`… | awk '…' > own.txt` inside a
        // redirected group) or when the pipeline node carried the file
        // redirect (the driver's end-of-pipeline route then rewrote the
        // target from the empty capture). Rebind fd 1 to the default
        // Stdout endpoint — it resolves to the active stage capture in
        // write_fd_endpoint and in the external stdio plan — exactly the
        // rebind the command-substitution child performs
        // (command_substitution.rs, subst.c:7320). fd 2 stays inherited:
        // a pipeline never pipes an element's stderr (execute_cmd.c:2620
        // execute_pipeline).
        subshell.fd_table.entries.insert(
            1,
            crate::executor::fd_table::FdEntry {
                read: None,
                write: Some(FdWriteEndpoint::Stdout),
                closed: false,
                dynamic: false,
            },
        );
        // A pipeline member runs in a subshell: caught signal traps reset to
        // the inherited disposition (execute_cmd.c subshell trap reset), so
        // only traps the member itself installs run at its exit.
        // rubash#761: a streaming tail's reader pulls fd 0 (the real OS pipe
        // bound by `execute_external_prefix_streaming_tail`); leave
        // FUNCTION_STDIN ABSENT so `read` does not short-circuit to the
        // buffered mirror and report EOF (read_io.rs:361-363). The subshell
        // inherits the fd-0 file endpoint through the cloned fd table.
        // rubash#1873: the same absence when the element is stage 0 and
        // its fd 0 is the shell's live fd 0 (live_stdin).
        if streaming_stdin || live_stdin {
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
            // outrank the pipe payload in the command's stdin resolution
            // (an emulated reader with an empty payload otherwise falls
            // through to the ambient descriptor and reads the shell's own
            // stdin; see execute_compound_pipeline_stage).
            subshell.fd_table.entries.remove(&0);
        }

        subshell.stderr_capture = Some(Vec::new());
        // rubash#2689: GNU applies a pipeline element's redirections
        // ONCE, in the element's fork (execute_cmd.c:2620
        // execute_pipeline -> redir.c do_redirections), and the
        // command the element runs inherits those descriptors. The
        // strip above removed the stdio entries from the clone's node
        // so the driver's routing walk could apply them to the
        // captured streams — but a `command <external>` redispatch
        // plans its stdio from this clone's fd table, and with the
        // entries nowhere bound, the spawn inherited the ambient
        // stderr/stdout while the route created the target file
        // empty. Function stages never hit the hole: execute_function
        // applies the call's redirects onto the clone's fd table and
        // the stage claims the pre-wired latch so no route re-applies
        // them. Mirror that composition here: bind the element's
        // output redirects into the clone (in list order, dup targets
        // resolving at their position, exactly do_redirections), so
        // in-process writes and respawned children alike land on the
        // opened targets, and claim the latch when the bind stands.
        // A failed bind falls back to the stripped dispatch — the
        // preflight above already adjudicated the list, and the
        // driver's route keeps its current failure behavior.
        if command_has_output_redirects(command)
            && subshell.open_compound_output_redirects(command).is_ok()
        {
            self.pipeline_stage_fds_pre_wired.set(true);
        }
        // rubash#1342: the pipeline driver already emitted this stage's
        // xtrace line; mark the clone so its dispatch re-trace is
        // suppressed once (nested commands still trace normally).
        subshell.pipeline_stage_pre_traced.set(true);
        // rubash#815 profiler: this stage re-dispatches through
        // execute_command, whose own prepared-command seam confirms the
        // element — cancel the stage-level tentative frame so the element is
        // not recorded twice.
        super::profiler::cancel_pending_dispatch();
        // rubash#4445: same dead-pipe arming as the compound funnel —
        // a downstream stage that never reads its stdin leaves this
        // builtin's pipe reader-less past the pipe capacity.
        if self.pipeline_stage_dead_pipe {
            crate::executor::shell_options::set_stdout_capture_budget(Some(
                crate::executor::shell_options::DEAD_PIPE_CAPACITY,
            ));
        }
        let result = subshell.execute_command(&call);
        // GNU execute_cmd.c:1761-1763 (execute_in_subshell): the element's
        // exit runs the subshell's EXIT trap (rubash#1104 family: `trap
        // 'echo X' EXIT | cat` carries X down the pipe). The table was reset
        // at entry, so only traps the member installed can fire. Run before
        // harvesting the captures so the trap output joins the pipe.
        // rubash#1540: a no_args DISCARD raised by the element builtin
        // itself (exit/return with too many arguments) is caught by the
        // execute_subshell_builtin_or_function trampoline
        // (execute_cmd.c) and converted to subshell_exit(1) — the
        // element reports 1 (and its EXIT trap runs with 1), never the
        // pre-set EX_BADUSAGE 2 the clone's reader-level adjudication
        // leaves behind. Expansion-phase failures keep their class
        // status (see the match below): the trampoline only ever sees
        // jumps raised while the builtin runs.
        let body_status = if subshell.evalerror_exit_toomany_pending.get() {
            1
        } else {
            subshell.last_exit_code()
        };
        let trap_result = subshell.run_exit_trap_for_status(body_status);
        if self.pipeline_stage_dead_pipe {
            crate::executor::shell_options::set_stdout_capture_budget(None);
        }
        let output = crate::executor::shell_options::take_stdout_capture();
        let stderr = subshell.stderr_capture.take().unwrap_or_default();

        crate::executor::shell_options::restore_stdout_capture(saved_capture);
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
            // niubash#345: a builtin pipeline element writing past the
            // consumer's exit is SIGPIPE-killed (status 141).
            (Err(ExecuteError::BrokenPipe), Ok(_)) => 141,
            (_, Err(error)) | (Err(error), _) => return Err(error),
        };
        self.report_stage_stdin(
            self.shell_state.env_vars.stdin_rewrites(),
            &subshell.shell_state.env_vars,
        );
        Ok(Some((
            crate::executor::substitution_metadata::bytes_to_shell_text(&output),
            crate::executor::substitution_metadata::bytes_to_shell_text(&stderr),
            status,
        )))
    }

    pub(in crate::executor) fn execute_external_pipeline_stage(
        &mut self,
        command: &CommandNode,
        input: &str,
        stdin_inherit: bool,
        preopened: Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
    ) -> Result<Option<(String, String, i32)>, ExecuteError> {
        let (command, process_substitution_files) =
            self.command_with_process_substitution_files(command)?;
        // rubash#815 profiler: external pipeline elements spawn here without
        // passing execute_external, so the spawn face needs its own frame.
        // Builtin elements need none — the stage body funnels through
        // execute_command, whose dispatch seam confirms them already.
        let _profiler_external = super::profiler::enter_external(
            command.words.first().map(String::as_str).unwrap_or("?"),
        );
        // rubash#2272: GNU applies every element's redirections in
        // the element's fork (execute_cmd.c:2620 execute_pipeline ->
        // redir.c:237 do_redirections), {var} entries included. The
        // stage spawner bypasses the simple-command funnel whose
        // applier binds {var} entries into the fd table, so without
        // this the element's {var} bindings never exist and the
        // shared delivery helper (apply_external_fd_delivery) has
        // nothing to deliver. Apply them here, scoped by the same
        // undo the external face uses: the binding lives only for
        // this stage's spawn. A failed {var} redirect kills the
        // element with status 1 — the applier has already rendered
        // the diagnostic — exactly like a numbered redirect failure
        // in the element; the pipeline itself continues.
        let fd_var_failed = self.apply_dynamic_fd_var_redirects(&command, true, false)?;
        let result = if fd_var_failed {
            Ok(Some((String::new(), String::new(), 1)))
        } else {
            self.execute_external_pipeline_stage_inner(&command, input, stdin_inherit, preopened)
        };
        // rubash#2590: the stage's child has exited by now (the inner
        // funnel reaps it before returning), so settle any own-binding
        // consumption folds its redirect resolution registered — the
        // source endpoints' cursors land at the child's true reads
        // instead of the bind-time drain.
        self.settle_own_binding_folds();
        self.undo_child_fd_var_redirects();
        let finish_result = self.finish_process_substitutions(process_substitution_files);
        let output = result?;
        finish_result?;
        Ok(output)
    }

    /// Expands a pipeline stage's words into its final argv:
    /// (program name, argument words). Field-splits the expanded first word
    /// like GNU bash (`v="echo -n hi there"; $v | cat` dispatches on the
    /// first field "echo" and passes the rest as leading arguments), restores
    /// path-escape carriers, and pathname-expands unquoted argument words
    /// (execute_cmd.c execute_simple_command -> expand_words). Computed once
    /// per stage so substitution side effects in arguments do not run twice.
    fn expand_stage_argv(&mut self, command: &CommandNode) -> (String, Vec<String>) {
        let mut first_fields = self.expand_stage_first_word(command).into_iter().peekable();
        let expanded_name = first_fields.next().unwrap_or_default();
        let mut args: Vec<String> = first_fields.collect();
        args.extend(self.expand_stage_tail_words(command));
        (expanded_name, args)
    }

    /// The stage's expanded first word, field-split like GNU
    /// execute_simple_command's dispatch word (`v="echo hi"; $v | cat` runs
    /// two fields). Every field after the first becomes a leading argument.
    /// Shared by the sequential stage executor and the concurrent native
    /// pipeline path so both produce byte-identical argv: the text-layer
    /// `expand_word` re-reads already-dequoted quote characters as syntax
    /// and strips embedded `"` data (rubash#205 — GNU never re-parses argv
    /// text between pipeline elements; execute_cmd.c:2620 execute_pipeline
    /// forks each element with words expanded once from the parsed WORD
    /// structs, and subst.c:4807 dequote_string only removes CTLESC
    /// escapes, leaving bare `"` data characters for execve verbatim).
    pub(in crate::executor) fn expand_stage_first_word(
        &mut self,
        command: &CommandNode,
    ) -> Vec<String> {
        let Some(name) = command.words.first() else {
            return Vec::new();
        };
        let first_raw = command
            .word_metadata
            .first()
            .map(|metadata| metadata.raw.as_str());
        // Strip a leading unquoted command-word escape BEFORE expansion so
        // `expand_command_word` uses the exact same memo key as builtin
        // redispatch in `command_prepare/mod.rs` (Refs #5211).
        let name =
            crate::executor::command_prepare::strip_unquoted_command_word_escape(name, first_raw);
        let mut fields: Vec<String> = self
            .expand_command_word(command, 0, name, first_raw)
            .into_iter()
            .map(|word| {
                crate::executor::command_prepare::restore_pathname_escape_markers(&word.replace(
                    [
                        crate::executor::markers::PROTECTED_BACKSLASH,
                        crate::executor::markers::DATA_BACKSLASH,
                    ],
                    "\\",
                ))
            })
            .collect();
        if let Some(first) = fields.first() {
            if let Some(dequoted) =
                crate::executor::command_prepare::midword_backslash_fallback_word(
                    self, first, first_raw,
                )
            {
                fields[0] = dequoted;
            }
        }
        fields
    }

    /// The stage's argument words (words[1..]), expanded with the same
    /// per-word machinery as the sequential stage executor: marker restore,
    /// quoted-word glob suppression, and pathname expansion for unquoted
    /// words (execute_cmd.c execute_simple_command -> expand_words).
    pub(in crate::executor) fn expand_stage_tail_words(
        &mut self,
        command: &CommandNode,
    ) -> Vec<String> {
        // GNU execute_simple_command runs pathname expansion on every
        // argument of an external command in a pipeline element, so
        // `ls *` hands ls the directory listing rather than a literal
        // `*`. Without this the pattern reached the host binary verbatim
        // (probe 2026-09-09: `ls * | wc -c` gave 2 bytes instead of 15,
        // while `ls -1 | wc -c` was correct).
        let mut args: Vec<String> = Vec::new();
        for (offset, word) in command.words[1..].iter().enumerate() {
            // rubash#3499: GNU abandons the word list at the first
            // expansion failure (subst.c:4288-4296) — later words are
            // never expanded (same guard as #3019 in
            // expand_command_words; the sequential stage's twin is
            // expand_pipeline_stage_arg_words).
            if self.shell_state.parameter_bad_substitution.get() {
                break;
            }
            let index = offset + 1;
            let raw = command
                .word_metadata
                .get(index)
                .map(|metadata| metadata.raw.as_str());
            for expanded in self.expand_command_word(command, index, word, raw) {
                let value = crate::executor::command_prepare::restore_pathname_escape_markers(
                    &expanded.replace(
                        [
                            crate::executor::markers::PROTECTED_BACKSLASH,
                            crate::executor::markers::DATA_BACKSLASH,
                        ],
                        "\\",
                    ),
                )
                .to_string();
                // \x1d marks a fully quoted word and \x1b a quoted tilde;
                // both stay literal, as command_prepare does.
                if expanded.starts_with(STORAGE_WORD_PREFIX)
                    || expanded.starts_with(crate::executor::markers::QUOTED_WORD_PREFIX)
                {
                    args.push(value);
                    continue;
                }
                // Quoted words (e.g. "*.txt") must not be glob-expanded.
                let metadata = command.word_metadata.get(index);
                let suppress =
                    crate::executor::command_prepare::raw_word_suppresses_pathname_expansion(
                        raw, metadata,
                    );
                if suppress {
                    args.push(value);
                    continue;
                }
                let glob_pattern = raw
                    .and_then(glob::source_literal_glob_pattern)
                    .unwrap_or_else(|| value.clone());
                match glob::pathname_expand_word(
                    &glob_pattern,
                    &self.shell_state.env_vars,
                    &self.shell_state.cwd,
                    &self.open_fds(),
                ) {
                    glob::PathnameExpansion::Matches(matches) => args.extend(matches),
                    glob::PathnameExpansion::NoMatch => args.push(value),
                    // rubash#1540: same failglob funnel as the stage
                    // arg-words path — report once and latch; the
                    // caller's stage wrapper (sequential path) or the
                    // spec latch net (concurrent path) adjudicates the
                    // failure as the element's own (empty, 1) result
                    // instead of running the literal pattern.
                    glob::PathnameExpansion::Fail(pattern) => {
                        if !self.evalerror_failglob_pending.replace(true) {
                            self.report_failglob(&pattern);
                        }
                        args.push(value)
                    }
                }
            }
            // rubash#3499: this word's expansion raised the
            // bad-substitution verdict — the element is discarded, so
            // drop every argument gathered so far (a pre-failure
            // `file` in `rm file ${-x}` must not reach the command;
            // the concurrent spec's fields are the failure's empty
            // product, not runnable argv). The loop-top guard above
            // guarantees the verdict was clear when this word started,
            // so a set value here is this word's own.
            if self.shell_state.parameter_bad_substitution.get() {
                return Vec::new();
            }
        }
        args
    }

    /// rubash#3091: the pipeline member died without running — GNU's
    /// forked child reported the shell_execve/lookup verdict on its
    /// own fd 2 and exited with the status (execute_cmd.c:6126-6159).
    /// Wrap the stage's (stdout, stderr, status) result and flag the
    /// death so the driver treats this element's stdin as a dead read
    /// end when it adjudicates the producer's SIGPIPE verdict.
    fn dead_member_stage_result(
        &mut self,
        stdout: String,
        stderr: String,
        status: i32,
    ) -> Option<(String, String, i32)> {
        self.pipeline_stage_spawn_dead.set(true);
        Some((stdout, stderr, status))
    }

    fn execute_external_pipeline_stage_inner(
        &mut self,
        command: &CommandNode,
        input: &str,
        stdin_inherit: bool,
        preopened: Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
    ) -> Result<Option<(String, String, i32)>, ExecuteError> {
        // rubash#2502: a fresh command recomputes its own numbered
        // input bindings (the rubash#2235 discipline the plain path
        // applies in apply_external_redirects). The stage path never
        // cleared the stash, so a binding materialized for one
        // command's list (a temp carrier for `3<&6`, drained by that
        // command's child) answered the NEXT command's `<&3` walk —
        // `cat 3< /dev/fd/6 <&3 | wc -c` after any `3<&…` command
        // read the previous command's drained carrier instead of
        // this list's own fresh open.
        self.own_input_bindings.clear();
        let Some(name) = command.words.first() else {
            return Ok(Some((String::new(), String::new(), 0)));
        };
        // Expand the argv once up front. The host external handler receives
        // the same contract as the top-level dispatch (execute_cmd.c
        // expand_words before execute_disk_command): raw word text would leak
        // lexer carriers (\x1a) to the child argv — a single-quoted sed
        // script 'a`q`c' reached the host sed as "a\x1aq\x1ac" and its output
        // lost the literal backticks (rubash#177).
        let (expanded_name, args) = self.expand_stage_argv(command);
        // rubash#3499: a bad substitution raised while expanding this
        // element's argv (subst.c:10277-10288 expand_word_error ->
        // DISCARD) — the element never execs. Its words' empty product
        // must not reach a child: a `""` argv reached cat as a
        // filename, and a live-piped producer's bytes escaped the
        // wrapper's string harvest through the real pipe (the
        // shell-writer path binds the producer's fd 1 to pipe[0]).
        // The wrapper harvest owns the status-1 verdict; return the
        // discarded shape here, before any spawn or redirect. The
        // wrapper cleared the verdict at entry, so a set value here
        // is this stage's own failure.
        if self.shell_state.parameter_bad_substitution.get() {
            return Ok(Some((String::new(), String::new(), 1)));
        }
        let mut host_cmd = command.clone();
        host_cmd.words = std::iter::once(expanded_name.clone())
            .chain(args.iter().cloned())
            // expand_command_word keeps the lexer's C0 data carriers; the
            // host external handler contract (top-level dispatch) receives
            // visible argv text, so decode the carriers here.
            .map(|word| super::execution_misc::restore_command_substitution_output(&word))
            .collect();
        // Pipeline-stage path: the stage's assignments were never applied
        // to the table (they live only on the cloned command node), so the
        // host channel must compose appends itself (rubash#1766).
        // GNU execute_cmd.c:6373 do_piping connects fd 0 before the
        // stage's redirects. Offer only an already buffered pipe payload
        // when no explicit redirect takes precedence. A live pipe must
        // remain unread in case the handler delegates.
        let buffered = (!stdin_inherit
            && crate::executor::shell_options::fd0_stdin_redirect_winner(command).is_none()
            && (!input.is_empty() || self.fd_table.read_endpoint(0).is_none()))
        .then_some(input);
        if let Some(output) = self.invoke_host_external_command(&host_cmd, false, buffered) {
            return Ok(Some((
                crate::executor::substitution_metadata::bytes_to_shell_text(&output.stdout),
                crate::executor::substitution_metadata::bytes_to_shell_text(&output.stderr),
                output.status,
            )));
        }
        let _ = name;
        let Some(program) = find_user_command(&expanded_name, &self.shell_state.env_vars) else {
            // GNU findcmd.c:385-386: a slash-containing name skips the PATH
            // search and its failure is classified by execve's errno
            // (execute_cmd.c:6126-6159) — "No such file or directory" /
            // "Is a directory" / "Permission denied" — not the PATH-miss
            // "command not found" (rubash#173).
            let not_found_word = super::execution_misc::printable_filename(&expanded_name);
            let (word, message, _status) =
                match super::external_inner::slash_command_execve_error_message(
                    &expanded_name,
                    &self.shell_state.env_vars,
                ) {
                    Some((message, status)) => (
                        format!("{not_found_word}: {message}"),
                        String::new(),
                        status,
                    ),
                    None => (
                        not_found_word.clone(),
                        // With PATH unset the name is never searched, so
                        // GNU reports the execve ENOENT text (rubash#1145).
                        if crate::executor::path::path_is_unset(&self.shell_state.env_vars) {
                            ": No such file or directory".to_string()
                        } else {
                            ": command not found".to_string()
                        },
                        127,
                    ),
                };
            // slash-classified execve error or PATH-miss "command not
            // found" (execute_cmd.c internal_error via error_prolog) honors
            // gnu_errfmt (rubash#1038).
            let diagnostic = format!("{}{}{}\n", self.error_prefix(), word, message);
            // Bash applies a pipeline element's redirections before the
            // command lookup fails (redir.c do_redirection_internal runs for
            // every command): `2>/dev/null` discards the diagnostic,
            // `2>file` writes it there, and `2>&1` sends it down this
            // stage's pipe (issue #70's `git ... 2>/dev/null | sed` idiom).
            if let Some(redirect) = &command.redirect_err {
                let target = self.expand_redirect_target(redirect);
                if redirect_target_fd(&target) == Some(1) {
                    return Ok(self.dead_member_stage_result(diagnostic, String::new(), 127));
                }
                if !is_closed_redirect_target(&target) && redirect_target_fd(&target).is_none() {
                    if let Ok(file) =
                        self.create_redirect_output_for(Some(redirect), &target, redirect.clobber)
                    {
                        let _ = file.write_all(diagnostic.as_bytes());
                    }
                    // rubash#1571: the diagnostic was just delivered
                    // through the element's own open of the target. The
                    // driver's routing walk would re-run the ordered
                    // redirects for this stage and its probe-open
                    // (open_command_output_target) truncates the file
                    // again before writing the stage's (empty) captured
                    // stderr — the delivered diagnostic died for every
                    // non-first stage. The stage owns its stream
                    // placement exactly like the shared-file wiring
                    // below and the function stage's rubash#412 case:
                    // mark it pre-wired so the driver skips routing.
                    self.pipeline_stage_fds_pre_wired.set(true);
                    return Ok(self.dead_member_stage_result(String::new(), String::new(), 127));
                }
            } else if let Some(redirect) = &command.redirect_err_append {
                let target = self.expand_redirect_target(redirect);
                if !is_closed_redirect_target(&target) && redirect_target_fd(&target).is_none() {
                    if let Ok(mut file) =
                        open_redirect_append(&self.session_path(shell_path_to_windows(
                            &target,
                            &self.shell_state.env_vars,
                        )))
                    {
                        let _ = file.write_all(diagnostic.as_bytes());
                    }
                    // rubash#1571: same direct delivery as above.
                    self.pipeline_stage_fds_pre_wired.set(true);
                    return Ok(self.dead_member_stage_result(String::new(), String::new(), 127));
                }
            }
            return Ok(self.dead_member_stage_result(String::new(), diagnostic, 127));
        };

        let args: Vec<String> = args
            .into_iter()
            // The spawned child receives visible argv text; the lexer's C0
            // data carriers (\x1a for a quoted backtick) would reach the
            // external program as control bytes (rubash#177 sequential
            // pipeline stages). The concurrent path already decodes them
            // through expand_word.
            .map(|word| super::execution_misc::restore_command_substitution_output(&word))
            .collect();
        // GNU execute_cmd.c:6139-6233 (shell_execve): a file the OS cannot
        // exec natively is classified by its first bytes before the
        // shell-script fallback: an unresolvable #! interpreter is refused
        // ("bad interpreter", EX_NOEXEC) and a binary first line is refused
        // ("cannot execute binary file", EX_BINARY_FILE), both with status
        // 126. Plain text falls through to the shell-script execution.
        if crate::executor::path::should_run_with_shell(&program) {
            if let Some((diagnostic, status)) = self.exec_format_refusal(command, &program) {
                return Ok(self.dead_member_stage_result(
                    String::new(),
                    format!("{diagnostic}\n"),
                    status,
                ));
            }
        }

        // GNU execute_cmd.c:4617 execute_simple_command: the forked pipeline
        // element applies ITS OWN redirections after the pipeline binds its
        // fds (redir.c do_redirection_internal), so a stage's `< file` /
        // `<> file` fd-0 redirect REPLACES the inherited shell stdin (an
        // unbound stage 0) or the upstream pipe payload. This spawner only
        // modeled inherit-or-payload: a stage-0 `< /dev/null` left the child
        // reading the live console/pipe forever (rubash#429 — the bash-it
        // iterate theme's per-prompt `$BASH --norc -i < /dev/null | sed`
        // wedged the whole ConPTY session), and `echo hi | cat < /dev/null`
        // fed the upstream payload where GNU feeds the empty file.
        // rubash#2255: the fd-0 dup/close winners take the same
        // shared adjudication — a `<&N` dup resolves against the
        // ambient fd table and (via the replay apply_external_stdin_
        // redirect performs for the plain path) the command's own
        // list; a closed fd 0 stays closed. Before this, only the
        // file winners were adjudicated and a dup winner silently
        // fell through to the pipe payload below.
        let fd0_redirect_wins =
            match crate::executor::shell_options::fd0_stdin_redirect_winner(command) {
                Some(crate::parser::RedirectKind::Input)
                | Some(crate::parser::RedirectKind::ReadWrite)
                | Some(crate::parser::RedirectKind::DuplicateInput)
                | Some(crate::parser::RedirectKind::CloseInput) => true,
                // A heredoc/here-string winner is the payload already fed
                // through the piped arm below (initial_pipeline_input).
                Some(_) => false,
                None => command.redirect_in.is_some(),
            };
        // rubash#3149 (REPORT §3.1 scheme (b)): a stage-0 fd 0 the
        // wrapper left bound is a LIVE pipe read end (the streaming
        // sandwich's producer pipe) — re-read it from the fd table at
        // the spawn point instead of feeding the empty staged payload
        // through a fresh pipe (GNU execute_cmd.c:6373 do_piping:
        // the pipe replaces fd 0). The `!input.is_empty()` guard
        // never discards a computed payload; drivers guarantee empty
        // input on the live path, so it is unreachable in the
        // intended cases.
        let live_fd0: Option<crate::fd::HANDLE> = if stdin_inherit
            || fd0_redirect_wins
            || !input.is_empty()
        {
            None
        } else {
            match self.fd_table.read_endpoint(0) {
                Some(crate::executor::fd_table::FdReadEndpoint::File(file)) => Some(file.handle),
                _ => None,
            }
        };
        // The stage's fd 0 is the buffered `input` payload fed through a
        // pipe below (or the live inherited stdin for an unbound stage 0)
        // and fd 1 is captured by the caller — /dev/fd operands
        // materialize against those endpoints, not the fd table.
        let dev_stdin = if stdin_inherit || live_fd0.is_some() {
            crate::executor::dev_fd_operands::DevOperandStdin::FdTable
        } else {
            crate::executor::dev_fd_operands::DevOperandStdin::Payload(
                crate::executor::substitution_metadata::shell_text_to_raw_bytes(input),
            )
        };
        let (dev_args, mut dev_ops) = self.materialize_dev_fd_operands(
            &args,
            dev_stdin,
            crate::executor::dev_fd_operands::DevOperandStdout::Capture,
            Some(program.as_path()),
        );
        // rubash#2602: the setup span below (process construction,
        // stdio wiring, the stage's fd delivery) precedes the spawn by
        // a long stretch, and a failure anywhere in it means no child
        // ever ran. The deferred finish models the child's reads and
        // writes, so the record stays disarmed across the span and is
        // armed once the child exists (below, after the spawn
        // resolves); from there the two wait paths either finish it
        // explicitly or settle it through its Drop.
        dev_ops.disarm_finish();
        // rubash#1905: synthetic /proc operands become spawn-time
        // snapshot files for a child without its own /proc layer; the
        // record lives until the stage's output is collected below
        // (where dev_ops is finished).
        let (proc_args, _proc_ops) = crate::executor::proc_operands::materialize_proc_operands(
            &dev_args,
            Some(&expanded_name),
            Some(program.as_path()),
            &self.shell_state.env_vars,
        );
        let (mut process, _) = external_command_for_named_program_with_exec_name(
            &program,
            Some(&expanded_name),
            &proc_args,
            &self.shell_state.env_vars,
            self.bash_argv0_env_supplied(&[]),
            // rubash#2442: a sequential pipeline stage is the same
            // execute_disk_command spawn as the concurrent members —
            // its execve filename comes from the shared funnel.
            crate::executor::path::spawn_exec_name(
                &expanded_name,
                &program,
                &self.shell_state.env_vars,
            )
            .as_deref(),
        );

        let mut pairs = self.compose_child_environment();
        // rubash#3456: snapshot the arithmetic flags so the prefix
        // composition below can be adjudicated before the spawn (the
        // absolute variant below reads them — the host channel already
        // expanded this prefix once, so a delta would miss it).
        let prefix_arith_before = self.snapshot_arithmetic_error_flags();
        let raws_aligned = command.assignment_raws.len() == command.assignments.len();
        // The stage's assignments were never applied to the table, so
        // each composed bind is staged into the lookup path as the
        // loop walks left to right — GNU's assign_in_env /
        // temporary_env order (see stage_composition_bind) — and
        // restored when the composition finishes.
        let mut composition_undo = Vec::new();
        for (index, (var_name, var_value)) in command.assignments.iter().enumerate() {
            let (base_name, append) = assignment_name_and_append(var_name);
            let raw = raws_aligned
                .then(|| command.assignment_raws.get(index))
                .flatten()
                .map(String::as_str);
            let expanded_value = self.expand_assignment_value_with_raw(var_name, var_value, raw);
            // Marker hygiene (rubash#1620): a compound `name=(...)`
            // tempenv word binds as the literal list text; the internal
            // COMPOUND_ASSIGNMENT_MARKER must not reach the child.
            let expanded_value = expanded_value
                .strip_prefix(crate::executor::types::COMPOUND_ASSIGNMENT_MARKER)
                .unwrap_or(&expanded_value);
            if append {
                // A pipeline stage's assignments are NOT pre-applied to
                // the variable table (the direct external path's child
                // inherits the window binding via compose_child_environment;
                // a stage's table still holds the outer value), so the
                // spawner composes the window value itself, mirroring
                // assign_in_env with ASS_APPEND: the target's scalar view
                // plus the literal RHS text (rubash#1620 — re-applying the
                // raw RHS lost the base and leaked the marker).
                let window = format!("{}{}", self.tempenv_scalar_view(base_name), expanded_value);
                self.stage_composition_bind(&mut composition_undo, base_name, &window);
                if is_valid_process_env(base_name, &window) {
                    let value = if cfg!(windows)
                        && (base_name == "TMPDIR" || base_name.eq_ignore_ascii_case("PATH"))
                    {
                        self.child_env_value(base_name, &window)
                    } else {
                        window
                    };
                    crate::executor::readonly_functions::env_pair_supercede(
                        &mut pairs,
                        base_name.to_string(),
                        value,
                    );
                }
                continue;
            }
            self.stage_composition_bind(&mut composition_undo, base_name, expanded_value);
            if is_valid_process_env(base_name, expanded_value) {
                let value = if cfg!(windows)
                    && (base_name == "TMPDIR" || base_name.eq_ignore_ascii_case("PATH"))
                {
                    self.child_env_value(base_name, expanded_value)
                } else {
                    expanded_value.to_string()
                };
                crate::executor::readonly_functions::env_pair_supercede(
                    &mut pairs,
                    base_name.to_string(),
                    value,
                );
            }
        }
        self.restore_composition_binds(composition_undo);
        // rubash#3456: a fatal arithmetic error in the prefix was already
        // diagnosed once by the composition above (and the stage status
        // folds to 1); GNU discards the whole element, so the child must
        // never spawn — return the dead member now, before any stdio
        // wiring or spawn. Dropping `process` here releases the pipe
        // ends it took, so the downstream reads EOF exactly as when
        // GNU's dead child closed them.
        if let Some(status) = self.take_prefix_arith_failure_absolute(&prefix_arith_before) {
            return Ok(self.dead_member_stage_result(String::new(), String::new(), status));
        }
        // rubash#5186: apply the composed child + prefix pairs through the
        // native-Windows conversion gate so later pipeline stages receive
        // Windows-form PATH/TMPDIR and converted path variables just like
        // direct external spawns.
        self.apply_external_child_pairs(&mut process, &program, pairs);
        let mut measured_stdin: Option<crate::executor::external_setup::MeasuredStdinFile> = None;
        if fd0_redirect_wins {
            self.apply_external_stdin_redirect(command, &mut process)?;
        } else if stdin_inherit {
            process.stdin(Stdio::inherit());
        } else if let Some(handle) = live_fd0 {
            // rubash#3149: the fd table's fd 0 is the live upstream
            // pipe read end — hand the child a duplicate of it (the
            // same shape as the stdout stream arm below, and GNU
            // execute_cmd.c:6373 do_piping dup2'ing the pipe onto
            // fd 0). The child then holds the producer pipe itself,
            // so no empty-payload writer thread is started and
            // child.stdin stays None.
            let duplicated =
                crate::fd::duplicate_handle_inheritable(handle).map_err(ExecuteError::IoError)?;
            process.stdin(stdio_from_fd_handle(duplicated));
        } else if self.pipeline_stage_measure_stdin.get() {
            let payload = crate::executor::substitution_metadata::shell_text_to_raw_bytes(input);
            if let Some((dup, tracker)) = self.create_measured_stdin_file(&payload) {
                // rubash#4924: share one open file description with stage 0 so
                // `pipeline_stdin_consumed` reports actual bytes read rather
                // than unconditionally claiming `input.len()`.
                process.stdin(Stdio::from(dup));
                measured_stdin = Some(tracker);
            } else {
                process.stdin(Stdio::piped());
            }
        } else {
            process.stdin(Stdio::piped());
        }

        // Bash applies a pipeline element's redirections before running the
        // command (redir.c do_redirection_internal), with the pipe bound to
        // fd 1 first (execute_cmd.c execute_pipeline): the element's FINAL
        // fd-1/fd-2 targets decide the child's wiring.
        //
        // niubash#144: when both targets are the stage pipe (`2>&1`,
        // `2>&3 3>&1`, `|&`), the child gets ONE shared pipe for both
        // streams — GNU's dup2 (redir.c:1169-1170) leaves both descriptors
        // on the pipe's write end, so the merged bytes interleave in true
        // write order; two pipes concatenated stdout-first would reorder
        // and withhold the stderr half. `|&` arrives as a trailing `2>&1`
        // redirect (normalize_pipeerr_stage, parse.y:1470-1487), so the
        // ordered walk — not a pipe == Some(2) special case — decides.
        //
        // When BOTH fds resolve onto one FILE description (`>f 2>&1`,
        // `>f |&` — the dup follows the file open), GNU holds both
        // descriptors on the SAME open file: the child writes both streams
        // live through it. Wire both ends of one append-open directly and
        // mark the stage pre-wired — the post-hoc routing pass would
        // otherwise re-truncate the file the child already wrote (its walk
        // re-opens `>f`). The walk above already applied the redirect's
        // create/truncate/noclobber semantics once.
        let (fd1_target, fd2_target) = self
            .pipeline_stage_stdio_targets(command)?
            .unwrap_or((OutputTarget::Stdout, OutputTarget::Stderr));
        let stderr_merges_into_stdout = matches!(fd1_target, OutputTarget::Stdout)
            && matches!(fd2_target, OutputTarget::Stdout);
        let stage_fds_share_one_file = match (&fd1_target, &fd2_target) {
            (OutputTarget::Path(a), OutputTarget::Path(b)) => a == b,
            (OutputTarget::SharedFile(a), OutputTarget::SharedFile(b)) => std::rc::Rc::ptr_eq(a, b),
            _ => false,
        };
        let mut merged_stage_reader = None;
        let mut merged_shared_file: Option<MergedSharedFile> = None;
        if stderr_merges_into_stdout {
            let (reader, writer) = os_pipe::pipe().map_err(ExecuteError::IoError)?;
            let writer_clone = writer.try_clone().map_err(ExecuteError::IoError)?;
            process.stdout(Stdio::from(writer_clone));
            process.stderr(Stdio::from(writer));
            merged_stage_reader = Some(reader);
        } else if stage_fds_share_one_file {
            // Both fds share ONE open file description in GNU — model it
            // with ONE merged pipe (true write order) and append the
            // drained bytes to the shared file after exit. The stage pipe
            // payload stays empty (GNU hands the downstream stage nothing).
            // Directly wiring the child's fds onto the file does not work
            // for every child here (msys children lose direct stage-wired
            // file handles), so the child only ever sees pipes.
            let (reader, writer) = os_pipe::pipe().map_err(ExecuteError::IoError)?;
            let writer_clone = writer.try_clone().map_err(ExecuteError::IoError)?;
            process.stdout(Stdio::from(writer_clone));
            process.stderr(Stdio::from(writer));
            merged_stage_reader = Some(reader);
            merged_shared_file = Some(match &fd1_target {
                OutputTarget::Path(path) => MergedSharedFile::Path(path.clone()),
                OutputTarget::SharedFile(file) => MergedSharedFile::Handle(file.handle),
                _ => unreachable!("guarded above"),
            });
            self.pipeline_stage_fds_pre_wired.set(true);
        } else {
            // niubash#345: a shell-writer pipeline producer wires the child's
            // fd 1 onto the inter-member pipe (the caller's `os_pipe` write
            // end) instead of a parent capture — GNU binds the stage pipe to
            // the element's fd 1 (execute_cmd.c:2702) and the element writes
            // it directly, dying of SIGPIPE when the consumer exits. The
            // parent keeps its own copy of the write end open until the stage
            // returns, then closes it so a finite producer's EOF reaches the
            // consumer.
            let streamed_stdout = if matches!(&fd1_target, OutputTarget::Stdout) {
                self.pipeline_stdout_stream
            } else {
                None
            };
            match streamed_stdout {
                Some(stream) => {
                    let duplicated = crate::fd::duplicate_handle_inheritable(stream)
                        .map_err(ExecuteError::IoError)?;
                    process.stdout(stdio_from_fd_handle(duplicated));
                }
                None => {
                    // rubash#1454: for the FINAL stage, fd 1's payload
                    // lands on the shell's own stdout (write_pipeline_output
                    // is the only consumer), so when that resolution is the
                    // host stdout itself, hand the child the real fd
                    // (GNU execute_cmd.c:2620) instead of a capture pipe
                    // the shell forwards after exit — the member then
                    // sees the terminal/file directly (pagers page).
                    // wait_with_output yields an empty stdout for the
                    // inherited end, so the returned payload stays empty.
                    if matches!(&fd1_target, OutputTarget::Stdout)
                        && self.pipeline_final_stage.get()
                        && self.final_member_stdout_streams_to_host(command)
                    {
                        process.stdout(Stdio::inherit());
                    } else {
                        process.stdout(Stdio::piped());
                    }
                }
            }
            match &fd2_target {
                // fd 2 still on the stage pipe (`2>&1 >f`: the dup ran
                // before fd 1 left for the file): pipe it and let the
                // routing pass place the payload on the pipe.
                OutputTarget::Stdout => {
                    process.stderr(Stdio::piped());
                }
                // fd 2 on the walk's file (`2>err`, `>f 2>&1`): pipe it and
                // let the routing pass place the payload in the file (its
                // walk applies the redirect's create/truncate semantics
                // again, then appends the payload — the file holds exactly
                // the stream's bytes in write order). Direct stage-side
                // file wiring is not reliable for every child (msys
                // children lose it), so the child only ever sees pipes.
                OutputTarget::Path(_) | OutputTarget::SharedFile(_) => {
                    process.stderr(Stdio::piped());
                }
                OutputTarget::Null => {
                    process.stderr(Stdio::null());
                }
                // Closed fd 2: pipe the payload so the routing pass reports
                // `write error: Bad file descriptor` with status 1 the way
                // GNU's EBADF write does.
                OutputTarget::Closed => {
                    process.stderr(Stdio::piped());
                }
                // rubash#3308: ambient dup snapshots of the shell's stdout
                // (`2>&1`), a coproc's input, /dev/full, a synthetic
                // /proc entry, and an in-memory channel have no direct
                // child handle — pipe them like the merged arm so the
                // driver's routing pass places the bytes at the resolved
                // target instead of the child inheriting the process
                // stderr past the binding.
                OutputTarget::ProcessStdout
                | OutputTarget::ProcessStdoutAt(_)
                | OutputTarget::CoprocStdin(_)
                | OutputTarget::FullDevice
                | OutputTarget::ProcContentWrite
                | OutputTarget::PipeChannel(_) => {
                    process.stderr(Stdio::piped());
                }
                // Ambient stderr, dup snapshots the walk cannot express, or
                // a failed walk: keep the per-redirect legacy handling.
                _ => {
                    if let Some(redirect) = &command.redirect_err {
                        let target = self.expand_redirect_target(redirect);
                        if !is_closed_redirect_target(&target)
                            && redirect_target_fd(&target).is_none()
                        {
                            if let Ok(file) = self.create_redirect_output_for(
                                Some(redirect),
                                &target,
                                redirect.clobber,
                            ) {
                                process.stderr(Stdio::from(file));
                            }
                        }
                    } else if let Some(redirect) = &command.redirect_err_append {
                        let target = self.expand_redirect_target(redirect);
                        if !is_closed_redirect_target(&target)
                            && redirect_target_fd(&target).is_none()
                        {
                            if let Ok(file) = open_redirect_append(&self.session_path(
                                shell_path_to_windows(&target, &self.shell_state.env_vars),
                            )) {
                                process.stderr(Stdio::from(file));
                            }
                        }
                    }
                }
            }
        }

        // rubash#2293: when the stdin face above rebound this
        // stage's fd 0 (fd0_redirect_wins), a numbered dup sourcing
        // fd 0 EARLIER in the element's list copies the element's
        // stdin channel — the payload the stage was fed through,
        // bound before the element's own walk runs
        // (execute_cmd.c:2620 execute_pipeline) — not the winner
        // the child's fd 0 will hold and not the shell's ambient
        // stdin. In this composition the payload exists only as
        // this spawner's `input` text, so materialize it into a
        // carrier pipe (the text-endpoint delivery shape) and hand
        // its read end to the shared delivery as fd 0's
        // at-position binding.
        let dup0_precedes_fd0_winner = fd0_redirect_wins && {
            let last_fd0 = command.redirects.iter().rposition(|entry| {
                entry.fd_var.is_none()
                    && entry
                        .fd
                        .unwrap_or(if entry.is_input_side() { 0 } else { 1 })
                        == 0
            });
            match last_fd0 {
                Some(last) => command.redirects.iter().take(last).any(|entry| {
                    entry.fd_var.is_none()
                        && matches!(entry.kind, crate::parser::RedirectKind::DuplicateInput)
                        && redirect_target_fd(&self.expand_redirect_target(entry)) == Some(0)
                }),
                None => false,
            }
        };
        let mut stage_stdio = super::external_inner::StageStdioContext {
            stdin_channel: None,
            dup_channels: Vec::new(),
        };
        let mut stage_stdin_carrier: Option<os_pipe::PipeReader> = None;
        if dup0_precedes_fd0_winner {
            if let Ok((reader, mut writer)) = os_pipe::pipe() {
                #[cfg(unix)]
                let channel = {
                    use std::os::unix::io::AsRawFd;
                    reader.as_raw_fd() as crate::fd::HANDLE
                };
                #[cfg(windows)]
                let channel = {
                    use std::os::windows::io::AsRawHandle;
                    reader.as_raw_handle() as crate::fd::HANDLE
                };
                #[cfg(not(any(unix, windows)))]
                let channel = 0 as crate::fd::HANDLE;
                let payload =
                    crate::executor::substitution_metadata::shell_text_to_raw_bytes(input);
                std::thread::spawn(move || {
                    #[cfg(unix)]
                    crate::signals::block_sigpipe_on_this_thread();
                    let _ = writer.write_all(&payload);
                });
                stage_stdio.stdin_channel = Some(channel);
                stage_stdin_carrier = Some(reader);
            }
        }

        // rubash#2293: a numbered OUTPUT dup of fd 1/2 whose source
        // slot a LATER list entry rebinds (`3>&1 1>f.txt`) copies
        // the stage channel at its position (execute_cmd.c:2620
        // execute_pipeline binds the pipes before the element's own
        // walk, redir.c:237 do_redirections). The child shares ONE
        // capture pipe per stdio slot, and the routing walk places
        // that capture whole at the slot's FINAL target — a dup
        // pinned onto the wired slot lands its bytes in the file
        // with fd 1's payload instead of on the stage pipe. Give
        // each such dup its own carrier pipe: the delivery pins the
        // carrier's write end at the dup's slot, a reader thread
        // drains it while the stage runs, and the drained payload
        // is placed at the dup's own resolved target (the stash
        // route_pipeline_stage_streams consumes, or the merged
        // branch below when this stage's streams are pre-wired).
        // The predicate mirrors deliver_numbered_dup's ladder
        // exactly, so a carrier exists precisely for the dups its
        // step (4) serves from the stage context: an ambient File
        // endpoint at the source is step (3)'s delivery, a closed
        // source delivers nothing, and walk/table bindings keyed by
        // slots >= 3 can never shadow a stdio source.
        let mut stage_dup_readers: Vec<(u32, u32, std::thread::JoinHandle<Vec<u8>>)> = Vec::new();
        let mut stage_dup_writers: Vec<os_pipe::PipeWriter> = Vec::new();
        for (position, entry) in command.redirects.iter().enumerate() {
            if entry.fd_var.is_some()
                || !matches!(entry.kind, crate::parser::RedirectKind::DuplicateOutput)
            {
                continue;
            }
            let Some(target_fd) = entry.fd.filter(|fd| *fd >= 3) else {
                continue;
            };
            let entry_target = self.expand_redirect_target(entry);
            if !redirect_target_is_dup_spelling(&entry_target) {
                continue;
            }
            let Some(source_fd) = redirect_target_fd(&entry_target) else {
                continue;
            };
            if !(1..=2).contains(&source_fd) || self.fd_table.is_closed(source_fd) {
                continue;
            }
            if matches!(
                self.fd_table.write_endpoint(source_fd),
                Some(crate::executor::fd_table::FdWriteEndpoint::File(_))
                    | Some(crate::executor::fd_table::FdWriteEndpoint::CoprocStdin { .. })
            ) {
                continue;
            }
            let rebound_later = command.redirects.iter().enumerate().any(|(index, later)| {
                index > position
                    && later.fd_var.is_none()
                    && later
                        .fd
                        .unwrap_or(if later.is_input_side() { 0 } else { 1 })
                        == source_fd
            });
            if !rebound_later {
                continue;
            }
            let Ok((reader, writer)) = os_pipe::pipe() else {
                continue;
            };
            #[cfg(unix)]
            let channel = {
                use std::os::unix::io::AsRawFd;
                writer.as_raw_fd() as crate::fd::HANDLE
            };
            #[cfg(windows)]
            let channel = {
                use std::os::windows::io::AsRawHandle;
                writer.as_raw_handle() as crate::fd::HANDLE
            };
            #[cfg(not(any(unix, windows)))]
            let channel = 0 as crate::fd::HANDLE;
            stage_stdio
                .dup_channels
                .push((target_fd, source_fd, channel));
            stage_dup_writers.push(writer);
            stage_dup_readers.push((
                target_fd,
                source_fd,
                std::thread::spawn(move || {
                    use std::io::Read;
                    let mut reader = reader;
                    let mut payload = Vec::new();
                    let _ = reader.read_to_end(&mut payload);
                    payload
                }),
            ));
        }

        // rubash#1688 + rubash#2255: this sequential stage spawner
        // builds its child by hand, so run the SAME fd delivery
        // spawn_external_process runs for a simple command
        // (apply_external_fd_delivery): the ambient descriptors are
        // pinned/stamped (a member of a mixed pipeline otherwise sees
        // EBADF on every `exec` fd) AND the stage's own numbered
        // redirects are opened and delivered — GNU applies the
        // element's own redirections in its fork before exec
        // (redir.c:237 do_redirections), so a stage child must find
        // its `3<seed` binding at fd 3.
        // rubash#3875: the stage gate's preopened map is threaded
        // here from execute_pipeline_stage_inner (the gate runs
        // there, the spawn here) — the stage's fd>=3 delivery binds
        // the gate's descriptions instead of re-opening by path
        // (the probe-then-bind residual of rubash#3828).
        let stage_fd_delivery_dups =
            self.apply_external_fd_delivery(command, &mut process, Some(&stage_stdio), preopened);
        // rubash#438: pin the buffered process-substitution pipe read ends at
        // their /dev/fd/N numbers in the child (fork-exec dup2), so the
        // literal argv word resolves through the OS /dev/fd layer.
        #[cfg(unix)]
        crate::executor::dev_fd_operands::attach_unix_dev_fd_operands(&mut process, &dev_ops);
        self.stamp_spawn_cwd(&mut process);
        suppress_orphan_console(&mut process);
        let spawned = crate::fault_injection::spawn_command(&mut process);
        // The child holds its own duplicated inheritable handles;
        // close the parent-side duplicates the fd delivery opened —
        // the same unwind spawn_external_process performs once its
        // spawn resolves, on both outcomes.
        for dup in stage_fd_delivery_dups {
            crate::fd::close_handle(dup);
        }
        // rubash#2293: the child holds its own dup2'd copy of the
        // stdin channel after the pin; drop the parent-side carrier
        // read end now that the spawn resolved, so the writer
        // thread sees EOF/EPIPE and ends.
        drop(stage_stdin_carrier);
        // rubash#2293: same unwind for the dup carriers — the child
        // holds its own dup2'd copy of each write end after the
        // pin; drop the parent's writers now that the spawn
        // resolved, so the reader threads see EOF when the child
        // exits.
        drop(stage_dup_writers);
        // rubash#2293: join the dup carrier readers and fold their
        // payloads into (target fd, source fd, text) triples. One
        // slot carries one binding: a later dup to the same target
        // overwrote the earlier one's pin in the child (GNU's
        // sequential dup2, redir.c:1193), so only the LAST carrier
        // per target holds the slot's payload.
        let mut collect_dup_payloads = move || -> Vec<(u32, u32, String)> {
            let mut payloads: Vec<(u32, u32, String)> = Vec::new();
            for (target_fd, source_fd, reader) in std::mem::take(&mut stage_dup_readers) {
                let bytes = reader.join().unwrap_or_default();
                if bytes.is_empty() {
                    continue;
                }
                let text = crate::executor::substitution_metadata::bytes_to_shell_text(&bytes);
                payloads.retain(|(fd, _, _)| *fd != target_fd);
                payloads.push((target_fd, source_fd, text));
            }
            payloads
        };
        let mut child = match spawned {
            Ok(child) => child,
            Err(error) => {
                // rubash#3091: a failed stage spawn is the forked
                // element's shell_execve verdict (execute_cmd.c:
                // 6126-6159 — EACCES -> 126 "Permission denied",
                // ENOENT -> 127 "No such file or directory"): the
                // child reports the classified diagnostic on ITS
                // fd 2 and exits with that status, and wait_for
                // records it into PIPESTATUS — the pipeline is not
                // aborted. Return the diagnostic as this stage's
                // fd-2 payload: the driver's routing pass places it
                // at the member's resolved fd-2 target (a `2>f`
                // file, the stdout channel on `2>&1`, /dev/null).
                // Two shapes bypass that return: the pre-wired
                // shared-file arm (`>f 2>&1`) whose routing the
                // driver skips — release the latch so the walk
                // places the payload in the file — and a closed
                // fd 2, where the dead child's fprintf fails
                // silently and nothing is emitted.
                let (diagnostic, status) =
                    self.member_spawn_failure(&program, &expanded_name, &error);
                let _ = collect_dup_payloads();
                if merged_shared_file.is_some() {
                    self.pipeline_stage_fds_pre_wired.set(false);
                }
                if matches!(fd2_target, OutputTarget::Closed) {
                    return Ok(self.dead_member_stage_result(String::new(), String::new(), status));
                }
                return Ok(self.dead_member_stage_result(String::new(), diagnostic, status));
            }
        };
        // rubash#2602: the child exists — arm the operand record's
        // deferred finish (disarmed across the setup span above). A
        // failed spawn returns just above with the record still
        // disarmed, so its donors stay untouched.
        dev_ops.arm_finish();
        adopt_orphan_console(child.id());
        // Drop the Command NOW: std retains the `Stdio::from(PipeWriter)`
        // values set above, and a live Command keeps the merged pipe's
        // write end open in the parent — the drain below would never see
        // EOF even after the child exits. The child holds its own
        // duplicated inheritable handles (the fork-and-dup of GNU's
        // execute_pipeline element setup).
        drop(process);
        // niubash#158: feed the stdin payload from a writer thread. Writing
        // synchronously deadlocks when the payload exceeds the stdin pipe's
        // capacity and the child is a pass-through that already filled its
        // own (still undrained) stdout pipe: the shell blocks in write_all,
        // the child stops reading, and the drain below never starts
        // (`cat bigfile | cat`). GNU never mediates this write — the
        // upstream element writes the inter-member pipe directly
        // (execute_cmd.c:2645-2711) and dies on SIGPIPE when the reader
        // goes away — so a broken-pipe result here (the child exited
        // early, e.g. `head -1`) is the child's choice and is swallowed
        // like SIGPIPE's silence, not propagated as a stage error.
        let stdin_writer = child.stdin.take().map(|mut stdin| {
            let payload = crate::executor::substitution_metadata::shell_text_to_raw_bytes(input);
            // The child was handed the whole payload; model it as consumed
            // (same approximation as comsub_stdin_writeback — a spawned
            // process's read() calls are not observable here).
            //
            // `input` is transport text and this delta is folded into
            // FUNCTION_STDIN_OFFSET, a transport byte index into the same
            // buffer (`function_stdin_remaining`/`read_function_stdin` slice
            // `input[offset..]`). Advance by the TRANSPORT length, never the
            // raw payload length: a raw delta under-advances by the carrier
            // overhead (x6 per control byte, x2 per high byte) and replays
            // bytes the child already consumed (niubash#383 follow-up).
            self.pipeline_stdin_consumed.set(Some(input.len()));
            std::thread::spawn(move || {
                // The payload write must survive a broken pipe as a plain
                // EPIPE (see the spawn comment): SIGPIPE is SIG_DFL for
                // the shell process since rubash#1333, so block it here.
                #[cfg(unix)]
                crate::signals::block_sigpipe_on_this_thread();
                // rubash#2693: but the EPIPE itself is the verdict GNU's
                // producer dies on — an upstream element writing the
                // inter-member pipe gets SIGPIPE when the reader closes
                // it (execute_cmd.c:2645-2711; the forked element's
                // reset_signal_handlers at execute_cmd.c:1670 leaves
                // SIGPIPE at SIG_DFL). Report whether this feed died on
                // it so the driver can mark the PRODUCING stage 141 —
                // the emulation's producer finished into a buffer, so
                // this is the only place the event exists.
                stdin
                    .write_all(&payload)
                    .err()
                    .is_some_and(|error| super::shell_options::is_broken_pipe_error(&error))
            })
        });
        // rubash#4620: when this external stage writes to the stage pipe
        // (`fd1_target == Stdout`, unstreamed) and the downstream stage never
        // reads stdin (`pipeline_stage_dead_pipe`), draining the capture pipe
        // to EOF hides the broken pipe from the child — so under `trap '' PIPE`
        // the child exits 0 and the post-stage boundary check blindly rewrites
        // PIPESTATUS to silent 141 instead of letting the child observe EPIPE
        // and emit its own write-error diagnostic. Close the parent's read end
        // before waiting so the child gets a real kernel EPIPE / SIGPIPE
        // respecting its inherited SIGPIPE disposition (on non-Unix, which has
        // no kernel SIGPIPE, only close early when SIGPIPE is ignored so
        // default/caught dispositions keep silent 141 via the boundary check).
        let dead_pipe_stage_stdout = self.pipeline_stage_dead_pipe
            && matches!(fd1_target, OutputTarget::Stdout)
            && merged_shared_file.is_none()
            && self.pipeline_stdout_stream.is_none()
            && {
                #[cfg(unix)]
                {
                    true
                }
                #[cfg(not(unix))]
                {
                    matches!(
                        crate::builtins::trap::get_trap_action(
                            &self.shell_state.env_vars,
                            "SIGPIPE"
                        ),
                        Some(action) if action.is_empty()
                    )
                }
            };
        if let Some(reader) = merged_stage_reader {
            // One pipe carries the merged stream in true write order; drain
            // it while the child runs, then reap. rubash#2020: on Windows
            // the drain runs on a reader thread and the child wait polls
            // the engine signal mailbox between slices (a recorded ^C
            // settles 128+sig instead of running the member to natural
            // end); unix keeps the plain blocking read-to-EOF-then-wait
            // (the kernel already records group deliveries).
            self.note_foreground_wait();
            let (status, mut merged) = if dead_pipe_stage_stdout {
                drop(reader);
                (
                    super::pipeline_exec::wait_pipeline_member_interruptibly(self, &mut child)?,
                    Vec::new(),
                )
            } else {
                super::pipeline_exec::wait_pipeline_stage_merged_output(self, &mut child, reader)?
            };
            // The child is gone; its stdin pipe is broken, so the payload
            // writer thread (spawned above) has finished or is about to.
            if stdin_writer
                .map(|writer| writer.join().unwrap_or_default())
                .unwrap_or_default()
            {
                self.pipeline_stage_feed_sigpipe.set(true);
            }
            if let Some(tracker) = measured_stdin {
                let consumed_raw = tracker.finish().unwrap_or(0);
                let delta = crate::executor::substitution_metadata::shell_text_prefix_for_raw_len(
                    input,
                    consumed_raw,
                );
                self.pipeline_stdin_consumed.set(Some(delta));
            }
            merged.extend(self.finish_dev_fd_operands(dev_ops));
            if let Some(target) = merged_shared_file {
                // The merged pipe stood for BOTH fds on one shared file
                // (`>f 2>&1`, `>f |&`): the ordered walk already applied
                // the redirect's open/truncate once, so append the drained
                // bytes in true write order and hand the downstream stage
                // an empty pipe (GNU's next element reads nothing).
                match target {
                    MergedSharedFile::Path(path) => {
                        // rubash#2121: open through the registry-
                        // classifying append (open_append_target), not
                        // a raw filesystem open of the session-mapped
                        // word — for `/dev/tcp/... 2>&1` on an external
                        // pipeline stage the raw open turned the net
                        // word into a bogus filesystem path (ENOENT,
                        // zero connects, stage rc 1) where GNU connects
                        // once and delivers the merged bytes. Plain
                        // files take the same session-anchored mapped
                        // append as before (rubash#1964).
                        let file = self
                            .open_append_target(&path)
                            .map_err(ExecuteError::IoError)?;
                        file.write_all(&merged)?;
                    }
                    MergedSharedFile::Handle(handle) => {
                        crate::fd::write_all(handle, &merged).map_err(ExecuteError::IoError)?;
                    }
                }
                // rubash#2293: this stage's streams are pre-wired
                // (the driver skips routing), so a dup carrier's
                // payload is placed here: a source-1 carrier holds
                // stage-pipe bytes (the return's stdout), a
                // source-2 carrier holds stderr-channel bytes.
                let mut dup_stdout = String::new();
                let mut dup_stderr = String::new();
                for (_, source_fd, text) in collect_dup_payloads() {
                    if source_fd == 1 {
                        dup_stdout.push_str(&text);
                    } else {
                        dup_stderr.push_str(&text);
                    }
                }
                return Ok(Some((
                    dup_stdout,
                    dup_stderr,
                    crate::executor::wait_status::process_exit_status(&status),
                )));
            }
            // rubash#2293: both channels merged into the pipe, but
            // the driver still routes this stage — stash the dup
            // carriers' payloads for route_pipeline_stage_streams.
            self.stage_dup_channel_payloads.borrow_mut().extend(
                collect_dup_payloads()
                    .into_iter()
                    .map(|(target_fd, _, text)| (target_fd, text)),
            );
            return Ok(Some((
                crate::executor::substitution_metadata::bytes_to_shell_text(&merged),
                String::new(),
                crate::executor::wait_status::process_exit_status(&status),
            )));
        }
        self.note_foreground_wait();
        if dead_pipe_stage_stdout {
            drop(child.stdout.take());
        }
        // rubash#2020: the drain+wait face of a sequential stage member. On
        // Windows the captured stdout/stderr drain on reader threads while
        // the child wait polls the engine signal mailbox between slices (a
        // recorded ^C settles 128+sig instead of running the member to its
        // natural end — the parent used to sit in the blocking read for the
        // member's whole lifetime); unix keeps the plain wait_with_output.
        let output = super::pipeline_exec::wait_pipeline_stage_output(self, &mut child)?;
        // Same reaping boundary as the merged branch above: the exited child
        // broke the stdin pipe, the payload writer thread ends on its
        // broken-pipe write, and joining here keeps the thread's lifetime
        // inside the stage call.
        if stdin_writer
            .map(|writer| writer.join().unwrap_or_default())
            .unwrap_or_default()
        {
            self.pipeline_stage_feed_sigpipe.set(true);
        }
        if let Some(tracker) = measured_stdin {
            let consumed_raw = tracker.finish().unwrap_or(0);
            let delta = crate::executor::substitution_metadata::shell_text_prefix_for_raw_len(
                input,
                consumed_raw,
            );
            self.pipeline_stdin_consumed.set(Some(delta));
        }

        // rubash#2293: stash the dup carriers' payloads for the
        // driver's routing pass — route_pipeline_stage_streams
        // resolves each dup's fd at its own list position and
        // places the payload there (fd 1's own capture, routed to
        // the file `1>f.txt` installed, must not swallow it).
        self.stage_dup_channel_payloads.borrow_mut().extend(
            collect_dup_payloads()
                .into_iter()
                .map(|(target_fd, _, text)| (target_fd, text)),
        );

        let mut stdout_bytes = output.stdout;
        stdout_bytes.extend(self.finish_dev_fd_operands(dev_ops));
        // Both-fds-on-the-pipe shapes took the merged-pipe branch above and
        // returned early; here the streams stay separate and the driver's
        // route_pipeline_stage_streams places each payload (fd 2 on the
        // pipe = `2>&1 >f` lands on stdout's pipe content, a file target
        // lands in the file).
        let stderr_bytes = output.stderr;

        Ok(Some((
            crate::executor::substitution_metadata::bytes_to_shell_text(&stdout_bytes),
            crate::executor::substitution_metadata::bytes_to_shell_text(&stderr_bytes),
            crate::executor::wait_status::process_exit_status(&output.status),
        )))
    }

    pub(in crate::executor) fn write_pipeline_output(
        &mut self,
        command: &CommandNode,
        output: &str,
        already_routed: bool,
    ) -> Result<Option<i32>, ExecuteError> {
        // Final pipeline output is a byte boundary: decode owner-tagged
        // raw-byte markers exactly once before reaching files, captures,
        // or stdout.
        // Compound stages propagated their own output redirections into the
        // body already (execute_compound_pipeline_stage keeps redirect_out so
        // inner `3>&1` resolves the redirected fd 1), so only what escaped to
        // fd 1 remains here. Simple stages still carry theirs — resolve them
        // like the intermediate-stage routing does, covering `>f`, `1>&2`,
        // `>&-`, and numbered fds the way do_redirection_internal would (the
        // old mirror-only path once wrote `cat 1>&2`'s payload to a literal
        // file named `&2`). Callers that already ran
        // route_pipeline_stage_streams for the stage (the sequential stage
        // loop, and lastpipe/compound stages whose redirections were applied
        // inside) pass already_routed — a second pass would reopen `>f` and
        // truncate what the first pass wrote.
        if !already_routed && !command_is_compound_pipeline_stage(command) {
            let mut stdout = output.to_string();
            let mut stderr = String::new();
            let mut status = 0;
            if self.route_pipeline_stage_streams(command, &mut stdout, &mut stderr, &mut status)? {
                if status != 0 {
                    self.exit_code = status;
                }
                let mut write_status = (status != 0).then_some(status);
                if !stdout.is_empty() {
                    let payload =
                        crate::executor::substitution_metadata::shell_text_to_raw_bytes(&stdout);
                    // One fd-1 stream: the thread-local capture is the
                    // innermost live fd 1 while a stage body runs, so route
                    // through write_pipeline_default_stdout — writing the
                    // field capture first would reorder against
                    // thread-local writes from spawned children in the same
                    // body (procsub.tests: `x <(date) | cat` emitted the
                    // inner pipeline's wc output before the earlier spawned
                    // wc).
                    if let Some(failed) = self.write_pipeline_default_stdout(command, &payload)? {
                        write_status = Some(failed);
                    }
                }
                if !stderr.is_empty() {
                    let payload =
                        crate::executor::substitution_metadata::shell_text_to_raw_bytes(&stderr);
                    self.write_default_stderr(&payload)?;
                }
                return Ok(write_status);
            }
        }
        let payload = crate::executor::substitution_metadata::shell_text_to_raw_bytes(output);
        // Same single-fd-1 ordering: the live thread-local capture (if any)
        // is the stage's fd 1, ahead of self.stdout_capture.
        self.write_pipeline_default_stdout(command, &payload)
    }

    fn command_has_own_fd1_redirect(command: &CommandNode) -> bool {
        let is_own_fd1 = |redirect: &crate::parser::Redirect| {
            !crate::executor::support_names::is_injected_group_redirect(redirect)
                && redirect.fd.unwrap_or(1) == 1
                && matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Output
                        | crate::parser::RedirectKind::Append
                        | crate::parser::RedirectKind::ClobberOutput
                        | crate::parser::RedirectKind::DuplicateOutput
                        | crate::parser::RedirectKind::CloseOutput
                        | crate::parser::RedirectKind::CombinedOutput
                        | crate::parser::RedirectKind::CombinedAppend
                )
        };
        command.redirects.iter().any(is_own_fd1)
            || command.redirect_out.as_deref().is_some_and(is_own_fd1)
            || command.append.as_deref().is_some_and(is_own_fd1)
    }

    /// Writes a final pipeline stage's fd-1 payload to the shell's live
    /// fd 1. When fd 1 is closed (`exec 1>&-`), write-less (`exec 1<ro`),
    /// or fails on write (`/dev/full`), emits the GNU diagnostic (`cat:
    /// standard output: ...` for emulated `cat`, `<builtin>: write error:
    /// ...` for shell builtins) and sets status 1 (rubash#4307).
    fn write_pipeline_default_stdout(
        &mut self,
        command: &CommandNode,
        payload: &[u8],
    ) -> Result<Option<i32>, ExecuteError> {
        let word = command.words.first().map(String::as_str).unwrap_or("");
        let is_cat = matches!(word, "cat" | "/bin/cat" | "/usr/bin/cat");
        let fd1_closed = self.fd_table.is_closed(1);
        let fd1_unwritable = self.fd_table.output_endpoint(1).is_none();
        if fd1_closed || fd1_unwritable {
            if is_cat && !Self::command_has_own_fd1_redirect(command) {
                let line = if fd1_closed {
                    format!("{word}: standard output: Bad file descriptor\n")
                } else {
                    format!("{word}: write error: Bad file descriptor\n")
                };
                let _ = self.write_default_stderr(line.as_bytes());
                self.exit_code = 1;
                return Ok(Some(1));
            }
            if !payload.is_empty() && !command_is_compound_pipeline_stage(command) {
                let cmd_name = if word.is_empty() { "command" } else { word };
                let line = format!(
                    "{}{cmd_name}: write error: Bad file descriptor\n",
                    self.diagnostic_prefix()
                );
                let _ = self.write_default_stderr(line.as_bytes());
                self.exit_code = 1;
                return Ok(Some(1));
            }
            if !payload.is_empty() {
                return Ok(None);
            }
        }
        match self.write_default_stdout(payload) {
            Ok(()) => Ok(None),
            Err(ExecuteError::IoError(error))
                if !super::shell_options::is_broken_pipe_error(&error) =>
            {
                let reason = crate::posix_errors::message(&error);
                if is_cat && !Self::command_has_own_fd1_redirect(command) {
                    let line = format!("{word}: write error: {reason}\n");
                    let _ = self.write_default_stderr(line.as_bytes());
                } else if !payload.is_empty() {
                    let cmd_name = if word.is_empty() { "command" } else { word };
                    let line = format!(
                        "{}{cmd_name}: write error: {reason}\n",
                        self.diagnostic_prefix()
                    );
                    let _ = self.write_default_stderr(line.as_bytes());
                }
                self.exit_code = 1;
                Ok(Some(1))
            }
            Err(error) => Err(error),
        }
    }

    pub(in crate::executor) fn skip_and_or_rhs(
        &self,
        commands: &[CommandNode],
        index: usize,
    ) -> Option<usize> {
        // TODO(parse.y/execute_cmd.c): Bash executes AND_AND/OR_OR lists from
        // the grammar, not by scanning flattened commands. This narrow bridge
        // keeps `cmd || { echo ...; exit 1; }` failure handlers from running
        // after a successful command in upstream source8.sub.
        let connector = commands.get(index)?.and_or()?;
        let should_skip = (connector && self.exit_code != 0) || (!connector && self.exit_code == 0);
        if !should_skip {
            return None;
        }

        if commands
            .get(index)
            .is_some_and(|command| is_arithmetic_command_words(&command.words))
        {
            return Some((index + 2).min(commands.len()));
        }

        // The skip is bounded by the LOGICAL line (GNU executes the
        // and_or list as one unit regardless of line breaks): commands
        // joined by backslash-newline continuations share the boundary
        // even though their physical lines differ (rubash#411).
        let start_line = commands
            .get(index + 1)
            .and_then(|command| command.logical_line.or(command.line));
        let mut next_index = index + 1;
        while next_index < commands.len()
            && commands[next_index]
                .logical_line
                .or(commands[next_index].line)
                == start_line
            && commands[next_index].and_or().is_none()
        {
            next_index += 1;
        }
        Some(next_index.max(index + 1))
    }

    pub(in crate::executor) fn execute_alias_escaped_pipe(
        &mut self,
        commands: &[CommandNode],
        index: usize,
    ) -> Result<Option<usize>, ExecuteError> {
        // TODO(parse.y/alias.c): Bash pushes alias text back to the parser, so
        // an alias ending with backslash can quote the next input character.
        // This covers alias4.sub's `alias a='printf "<%s>\n" \'` followed by
        // `a|cat`, which should pass literal `|cat` to printf.
        let Some(command) = commands.get(index) else {
            return Ok(None);
        };
        if command.pipe.is_none() || command.words.len() != 1 {
            return Ok(None);
        }
        if self.aliases_inactive() {
            return Ok(None);
        }

        let Some(alias) = self.shell_state.aliases.get(&command.words[0]) else {
            return Ok(None);
        };
        if !alias.value.ends_with('\\') {
            return Ok(None);
        }

        let Some(next_command) = commands.get(index + 1) else {
            return Ok(None);
        };
        let mut source = alias.value.trim_end_matches('\\').trim_end().to_string();
        source.push_str(" \\|");
        source.push_str(&next_command.words.join(" "));

        let tokens = crate::lexer::tokenize(&source);
        let reparsed = crate::parser::parse(&tokens);
        self.execute_ast(&reparsed)?;
        Ok(Some(index + 2))
    }
}

/// The file target a stage's merged pipe stood in for (both fds on one
/// open file description — `>f 2>&1`, `>f |&`): the drained merged bytes
/// append here after the child exits.
enum MergedSharedFile {
    Path(String),
    Handle(crate::fd::HANDLE),
}
