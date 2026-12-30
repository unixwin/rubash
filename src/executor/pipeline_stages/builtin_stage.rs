use super::*;

impl Executor {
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
            (Err(ExecuteError::BrokenPipe), Ok(_)) | (_, Err(ExecuteError::BrokenPipe)) => 141,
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
}
