//! Pipeline stage outer entry and prefix-arithmetic failure helpers.

use super::*;

impl Executor {
    pub(in crate::executor) fn execute_pipeline_stage(
        &mut self,
        command: &CommandNode,
        input: &str,
        stdin_inherit: bool,
        live_stdin: bool,
        stdin_is_pipe: bool,
    ) -> Result<Option<(String, String, i32)>, ExecuteError> {
        // rubash#3387: a pipeline element is a forked child (GNU
        // execute_cmd.c:2620 execute_pipeline), so its `times` reads
        // from this stage's entry baseline, not the host's
        // accumulated rusage. The guard pops on every exit path. The
        // lastpipe last element never comes through here
        // (execute_lastpipe_stage), so its `times` keeps the
        // accumulated reading (execute_cmd.c:2758).
        let _times_baseline = crate::executor::read_helpers::TimesBaselineGuard::enter(
            crate::executor::read_helpers::TimesBaselineKind::PipelineStage,
            self.shell_state.subshell_depth.get(),
        );
        // rubash#1333/niubash#345: SIGPIPE is SIG_DFL for the shell
        // process (GNU parity), but a pipeline member executed in
        // process shares that disposition — GNU forks members, so a
        // member's write to a closed pipe may only kill the MEMBER.
        // Block SIGPIPE for the stage's duration: member writes fail
        // with EPIPE and the stage machinery reports 141 for the member
        // while the shell survives.
        #[cfg(unix)]
        let _sigpipe_block = crate::signals::sigpipe_block_guard();
        // rubash#1551: a pipeline element is a forked child (see the
        // RANDOM bracket below) — its hash-table writes stay inside it.
        let _hashed_fork =
            crate::executor::path::hashed_cache_fork_guard(&self.shell_state.env_vars);
        // rubash#2126: same fork argument for the evalstring tracker
        // bit — a stage's dispatches happen in the forked element, so
        // the parent's this_shell_builtin (builtins/common.c:70) is
        // untouched by them; restored with the other stage state below.
        // (execute_lastpipe_stage deliberately does NOT come through
        // here: the lastpipe element runs in the current shell.)
        let saved_dispatch_tracker = self.shell_state.last_dispatch_was_eval_or_source;
        // rubash#2397: same isolation for the this/last builtin pair —
        // a stage's rolls stay inside the element (builtins/common.c:70).
        let saved_builtin_classes = (
            self.shell_state.this_builtin_class,
            self.shell_state.last_builtin_class,
        );
        // `|&` → trailing `2>&1` (parse.y:1470-1487; normalize_pipeerr_stage).
        // execute_simple_pipeline already normalized every gathered stage;
        // this idempotent pass covers the recursion entry points that bypass
        // the gather (the `time` prefix arm and the timed-read followup).
        let command = &normalize_pipeerr_stage(command);
        // rubash#1843: GNU stamps every simple element's own line
        // before it runs (execute_cmd.c:936 SET_LINE_NUMBER in
        // execute_simple_command) — execute_pipeline forks each
        // element into that same funnel. This stage funnel never
        // re-entered the command_execute stamping seam, so an element
        // inside a function body reported the body's ambient
        // (definition) line for its diagnostics instead of its own.
        // set_current_line's fallback keeps wrapper/compound elements
        // on the ambient line per the command_sets_own_line table.
        self.set_current_line(command);
        // rubash#1115: GNU forks every pipeline element
        // (execute_cmd.c:2620 execute_pipeline -> execute_simple_command
        // in the child), so the element's word expansion and body draw
        // from a RESEEDED generator (variables.c:1418-1423
        // get_random_number) and never advance the parent's sequence.
        // The stage runs in place on the shared executor here, so
        // bracket it: snapshot the parent's generator, reseed for the
        // stage's duration, restore on exit. (lastpipe's last element
        // runs through execute_lastpipe_stage instead — it IS the
        // current shell and keeps the parent sequence.)
        let saved_random = self.shell_state.random_state.clone_state();
        self.shell_state.random_state.reseed_fresh();
        // rubash#2438: the forked element also loses login_shell —
        // a builtin/function element runs through
        // execute_subshell_builtin_or_function (execute_cmd.c:5474-5475)
        // and a compound element through execute_in_subshell
        // (execute_cmd.c:1636-1637); both reset it. The stage runs in
        // place here, so bracket the reset like the generator above:
        // `logout | cat` in a login shell reports not-login with stage
        // status 1 instead of silently exiting the element as a login
        // shell. (lastpipe's last element runs through
        // execute_lastpipe_stage instead — it IS the current shell and
        // keeps login_shell.)
        let saved_login_cleared = self.shell_state.subshell_login_cleared.replace(true);
        // rubash#2487: the same fork erases the job_control variable
        // (jobs.c:5356-5366 without_job_control, the call the
        // job-table swap below already cites via rubash#1349): the
        // element's `suspend` must refuse even when the enclosing
        // shell ran `set -m`, while the monitor flag letter stays in
        // the element's `$-`. Bracket the variable like the login
        // reset; a `set -m` inside the element re-arms it through
        // flags.c:257. (lastpipe's last element keeps the variable —
        // it IS the current shell.)
        let saved_job_control = self.shell_state.job_control.replace(false);
        let children_before = self.child_pids();
        // rubash#2694: the same fork argument for the PROCESS umask.
        // The element runs in place on this process, so a `umask`
        // executed inside the element re-masks the parent shell
        // itself; GNU's element child (execute_cmd.c:2620
        // execute_pipeline -> execute_simple_command in the fork)
        // takes its mask changes to its grave. Bracket the process
        // mask like the generator above — the command-substitution
        // boundary (InteriorSnapshot::process_umask) and the `( )`
        // boundary (fork_saved_process_umask) already carry this
        // half; the pipeline-stage path was the one boundary missing
        // it, so `umask 077 | cat` leaked 0077 into the parent.
        let saved_process_umask = crate::builtins::umask::snapshot_process_umask();
        // rubash#2636: the same fork argument for the PROCESS rlimit
        // set — a `ulimit` executed inside the element re-limits the
        // parent shell itself (builtins/ulimit.rs drives the real
        // setrlimit on unix); GNU's element child takes its limit
        // changes to its grave. Bracket the set like the mask above.
        let saved_process_rlimits = crate::builtins::ulimit::snapshot_process_rlimits();
        // rubash#3605: the element is one more in-process GNU fork
        // child — its `ulimit` sets must virtualize (env cells) instead
        // of setrlimit, where a hard drop could never be restored. The
        // env cells die with the element; an enclosing virtualized
        // region's own cells are preserved.
        let saved_ulimit_cells =
            crate::builtins::ulimit::emulated_cells_snapshot(&self.shell_state.env_vars);
        self.emulated_child_depth
            .set(self.emulated_child_depth.get() + 1);
        // rubash#4445: the same fork argument for the trap table.
        // GNU's element child starts from reset signal handlers
        // (execute_cmd.c:1670 -> trap.c:1480 reset_signal_handlers);
        // a stage clone derives that state through
        // reset_for_subshell_child, but an in-place stage shares the
        // parent's live table, so an inherited caught trap is
        // indistinguishable from one the element installs itself.
        // Snapshot the trap family and mark the inherited caught
        // signal traps reset for the stage's duration (restored
        // with the other brackets below): get_trap_action then
        // reads an inherited disposition as unset — the element's
        // SIGPIPE death — while a trap the element installs itself
        // un-resets and is unambiguously local.
        let saved_trap_family: Vec<(String, Option<String>)> = self
            .shell_state
            .env_vars
            .keys()
            .filter(|key| {
                key.starts_with(crate::builtins::trap::TRAP_PREFIX)
                    || key.as_str() == crate::builtins::trap::TRAP_LIST
            })
            .map(|key| (key.clone(), self.shell_state.env_vars.get(key).cloned()))
            .collect();
        crate::builtins::trap::mark_inherited_signal_traps_reset(&mut self.shell_state.env_vars);
        // rubash#1349: GNU forks every pipeline element, and
        // execute_cmd.c's execute_subshell_builtin_or_function calls
        // without_job_control() (jobs.c: delete_all_jobs) in the child —
        // a pipeline element starts from an EMPTY job table, so
        // `compgen -A job | cat` lists nothing even when the parent shell
        // has live jobs. The one exception is the jobs builtin itself
        // (execute_cmd.c's jobs_hack keeps the table for it). Stages run
        // in place on the shared executor here, so swap the table out
        // for the stage's duration and restore it below. (The lastpipe
        // last element runs through execute_lastpipe_stage instead — it
        // IS the current shell and keeps its jobs.)
        let stage_is_jobs = command.words.first().map(String::as_str) == Some("jobs");
        let saved_job_table = if stage_is_jobs {
            None
        } else {
            Some(std::mem::take(&mut self.shell_state.job_table))
        };
        // A pipeline element runs in its own subshell: an expansion error
        // raised while expanding the element's words on the shared executor
        // (notably `set -u` unbound in `$(( ))`) terminates only that
        // element with status 127, not the enclosing script (GNU 5.2:
        // `set -u; echo $((b)) | cat; echo after` prints the diagnostic and
        // "after", rc=0; issue #67). Snapshot and restore the arithmetic
        // error flags around the stage so the outer word-expansion check in
        // command_execute never observes them.
        let saved = self.snapshot_arithmetic_error_flags();
        // rubash#1540: the same fork containment for the rest of the
        // DISCARD latch family. The stage runs in place on this
        // executor (its inline arms expand the element's words here;
        // the helper stages run on clones), so snapshot the latches,
        // clear the adjudication inputs, and at exit convert whatever
        // the stage raised into the element's own (output, status) —
        // GNU's element child dies on its expansion error
        // (execute_cmd.c:2620 execute_pipeline -> execute_simple_command
        // -> subst.c:11229 expand_word_internal -> expand_word_error ->
        // jump_to_top_level(DISCARD)) with the class's pre-set status
        // and no output, and the parent never learns it happened.
        // command_expansion_failed is snapshot/restore only: it gates
        // the PARENT's ERR-trap adjudication, which an element's
        // failure must not suppress.
        let saved_discard = self.snapshot_discard_latches();
        self.parameter_assignment_failure.set(false);
        self.parameter_assignment_failure_prev_status.set(None);
        self.evalerror_failglob_pending.set(false);
        self.evalerror_pending.set(false);
        self.evalerror_exit_toomany_pending.set(false);
        // rubash#3499: the bad-substitution verdict is cleared with the
        // rest of the family (the element starts clean, like GNU's
        // forked child). The print budget is NOT cleared: a speculative
        // attempt may already have printed this element's diagnostic,
        // and the re-expansion below must not print it again.
        let stage_bad_sub_reported_before = self.shell_state.bad_substitution_reported.get();
        self.shell_state.parameter_bad_substitution.set(false);
        self.shell_state.bad_substitution_discard_only.set(false);
        self.pipeline_stage_bad_substitution_discarded.set(false);
        let saved_stage_word_memo = self.pipeline_stage_word_memo.replace(Some(HashMap::new()));
        // rubash#3605: GNU's element child ORs the async-stdin flag
        // with its own pipe-fed fd 0 (execute_cmd.c:4570,
        // `stdin_redir |= (pipe_in != NO_PIPE)`, in the forked element
        // before its inner dispatch) — a pipe-fed element's `cmd &`
        // then inherits the pipe instead of taking the /dev/null arm
        // at execute_cmd.c:2837. The stage runs in place on this
        // executor, so bracket the same verdict and restore below.
        // Stage 0 reads the shell's fd 0 (pipe_in == NO_PIPE ->
        // stdin_is_pipe false); the lastpipe element never reaches
        // here — GNU dispatches it with prev == NO_PIPE
        // (execute_cmd.c:2725-2741), so it keeps the shell's flag.
        let saved_stdin_redir = self.shell_state.stdin_redir.get();
        if stdin_is_pipe {
            self.shell_state.stdin_redir.set(true);
        }
        // rubash#1564: the same fork containment for the VARIABLE
        // state — the one piece of child state the brackets above do
        // not cover. The stage's word expansions, classification
        // probes and inline arms run on this shared executor, so a
        // successful side-effecting expansion (`${var:=word}`,
        // `$((var=expr))`, an array-element bind) would otherwise
        // stay bound in the parent after the pipeline. Snapshot both
        // stores before the stage (gated on expansion-bearing text so
        // literal stages pay nothing) and restore them in the funnel
        // below; the stage's own execution — including the child
        // environment an external element spawns with — still sees
        // the binds, exactly like GNU's forked element.
        let saved_stage_variables = self.snapshot_spec_env(command);
        // GNU forks a <( ) / >( ) child while expanding the pipeline
        // element's words inside that element's subshell (subst.c
        // process_substitute, execute_cmd.c). The builtin/function/external
        // stage helpers each run their own materialization, but the inline
        // arms below consume command.words directly, so a procsub argument
        // there survived as a literal path (issue #113:
        // `cat <(echo ps) | grep -q ps`). Run the shared materialization
        // here so every stage form sees real paths; the helpers' own
        // materialization calls are no-ops on the rewritten node.
        // GNU gives every pipeline stage the pipe as its fd 0. Stage helpers
        // and external stages already receive it through FUNCTION_STDIN;
        // expose it the same way while the inline arms run so fd-alias
        // redirections like `cat < /dev/stdin` (niubash#118) resolve to the
        // stage input instead of the process's own stdin handle.
        // rubash#1902: the fd-0 stage-pipe fact rides the same
        // save/restore bracket (see the mirror installation below).
        let old_stage_pipe_fact = self.shell_state.env_vars.get(FD0_STAGE_PIPE).cloned();
        let old_stdin = self.shell_state.env_vars.get(FUNCTION_STDIN).cloned();
        let old_stdin_offset = self
            .shell_state
            .env_vars
            .get(FUNCTION_STDIN_OFFSET)
            .cloned();
        // rubash#761: a streaming tail reads fd 0 directly (a real OS pipe
        // bound by `execute_external_prefix_streaming_tail`), so the
        // FUNCTION_STDIN mirror must stay ABSENT — a present mirror (even an
        // empty one) short-circuits `read` back to the buffered channel and
        // it would see EOF instead of the producer's stream
        // (read_io.rs:361-363).
        // rubash#1873: the same absence for a stage-0 element whose fd 0
        // is the shell's live fd 0 (live_stdin, classified by the
        // drivers): its readers must reach the fd-table transports, not
        // an empty payload mirror.
        let streaming_stdin = self.pipeline_stdin_stream.is_some();
        // The staged mirror IS the stage's fd 0. GNU execute_cmd.c
        // execute_pipeline forks every element and do_piping
        // (execute_cmd.c:6373, `if (pipe_in) dup2 (pipe_in, 0)`) replaces
        // the forked element's fd 0 with the inter-stage pipe; an element
        // whose fd 0 is a staged payload (heredoc, here-string, its own
        // `< file`) gets the same replacement from its own
        // do_redirections. A PERSISTENT shell binding must not leak into
        // the stage: after `exec 0</dev/null` (trap_exec.rs
        // execute_stdio_only_exec_redirect binds fd-table slot 0
        // persistently) or an enclosing `while read; done < file` stream
        // bind (command_input_scope.rs bind_command_fd0_input), every
        // stage consumer that judges fd 0 from the fd table (read_io.rs's
        // fd-0 File arm, external_setup.rs apply_external_stdin_redirect's
        // inherit arm) read the binding instead of the pipe payload staged
        // in FUNCTION_STDIN. Clear the slot for the stage's duration so
        // the staged mirror governs — the same shape the streaming tail
        // uses when it binds the tail pipe onto fd 0
        // (execute_external_prefix_streaming_tail) — and restore the
        // snapshot in the unwind below: the dup2 happens in GNU's forked
        // child, so the parent's descriptor survives the pipeline.
        let saved_stage_fd0 = if streaming_stdin || live_stdin {
            self.shell_state.env_vars.remove(FUNCTION_STDIN);
            self.shell_state.env_vars.remove(FUNCTION_STDIN_OFFSET);
            None
        } else {
            self.shell_state
                .env_vars
                .insert(FUNCTION_STDIN.to_string(), input.to_string());
            self.shell_state
                .env_vars
                .insert(FUNCTION_STDIN_OFFSET.to_string(), "0".to_string());
            // rubash#1902: the staged mirror IS the stage's fd 0 and the
            // fd-table slot is cleared below, so the fd-fact sync has no
            // entry to classify — record what the mirror stands for.
            // When the mirror carries an upstream stage's payload (or a
            // text-production payload: heredoc / here-string / procsub,
            // all pipes in GNU) fd 0 is the pipe; the inherit arm instead
            // hands the element the ambient fd 0 itself, whose fact an
            // outer stage's installation (or no installation) already
            // states, so it is left untouched.
            if !stdin_inherit {
                self.shell_state
                    .env_vars
                    .insert(FD0_STAGE_PIPE.to_string(), "1".to_string());
            }
            Some(self.fd_table.entries.remove(&0))
        };
        self.pipeline_stdin_consumed.set(None);
        self.pipeline_stdin_rewritten.replace(None);
        let stdin_rewrites = self.shell_state.env_vars.stdin_rewrites();
        let result = if command_has_pipeline_process_substitution(command) {
            // The substitution child inherits the stage's stdin — the
            // upstream pipe — so expose the captured input while the
            // substitution sources run.
            let old_stdin = self.shell_state.env_vars.get(FUNCTION_STDIN).cloned();
            let old_stdin_offset = self
                .shell_state
                .env_vars
                .get(FUNCTION_STDIN_OFFSET)
                .cloned();
            if !streaming_stdin && !live_stdin {
                self.shell_state
                    .env_vars
                    .insert(FUNCTION_STDIN.to_string(), input.to_string());
                self.shell_state
                    .env_vars
                    .insert(FUNCTION_STDIN_OFFSET.to_string(), "0".to_string());
            }
            // GNU forks the pipeline element before word expansion
            // (execute_cmd.c:4468 execute_simple_command), so its <(...)
            // read ends never enter the parent. Scope the in-process
            // stage's bindings to the same lifetime, preserving outer fds.
            let procsub_fd_base = self.command_scoped_procsub_input_fds.len();
            let materialized = self.command_with_process_substitution_files(command);
            restore_optional_env_var(&mut self.shell_state.env_vars, FUNCTION_STDIN, old_stdin);
            restore_optional_env_var(
                &mut self.shell_state.env_vars,
                FUNCTION_STDIN_OFFSET,
                old_stdin_offset,
            );
            let result = match materialized {
                Ok((materialized, process_substitutions)) => {
                    // rubash#2184: materialization rewrites a redirect-
                    // position `>(...)` target into an empty carrier
                    // path, but the stage runners capture the stage's
                    // streams as strings and leave placement to the
                    // driver loop's routing walk — which re-resolves
                    // the ORIGINAL node's redirects, so the payload
                    // lands in a literal file named after the raw
                    // `>(...)` text while the consumer (spawned by
                    // finish below) reads the still-empty carrier.
                    // GNU connects the element's redirected fd straight
                    // to the substitution pipe (subst.c process_
                    // substitute; execute_cmd.c execute_pipeline runs
                    // each element with its own redirects applied), so
                    // when a redirect target was rewritten into a
                    // carrier, route the captured streams here, through
                    // the MATERIALIZED node's redirect state, before
                    // finish spawns the consumer, and mark the stage
                    // pre-wired so the driver skips its own walk.
                    let redirect_carrier =
                        stage_redirect_rewritten_to_carrier(command, &materialized);
                    let mut inner = self.execute_pipeline_stage_inner(
                        &materialized,
                        input,
                        stdin_inherit,
                        streaming_stdin,
                        live_stdin,
                        stdin_is_pipe,
                    );
                    // A stage whose runner already placed its streams
                    // itself — a function stage applying redirects to
                    // its fd table, an external stage on the shared-
                    // file arm — claims so via pipeline_stage_fds_pre_
                    // wired; its carrier already holds the payload and
                    // the captured strings are empty, so routing them
                    // would only truncate the carrier back to empty.
                    // Compound stages place their streams inside their
                    // stage subshell the same way and are likewise out
                    // of the routing population — the driver loop's
                    // routing walk skips exactly this same set.
                    if redirect_carrier
                        && !self.pipeline_stage_fds_pre_wired.get()
                        && !self.pipeline_stage_bad_substitution_discarded.get()
                        && !command_is_compound_pipeline_stage(command)
                    {
                        inner = match inner {
                            Ok(Some((mut output, mut stderr, mut status))) => {
                                match self.route_pipeline_stage_streams(
                                    &materialized,
                                    &mut output,
                                    &mut stderr,
                                    &mut status,
                                ) {
                                    Ok(true) => {
                                        self.pipeline_stage_fds_pre_wired.set(true);
                                        Ok(Some((output, stderr, status)))
                                    }
                                    Ok(false) => Ok(Some((output, stderr, status))),
                                    Err(error) => Err(error),
                                }
                            }
                            other => other,
                        };
                    }
                    match self.finish_process_substitutions(process_substitutions) {
                        Err(error) => Err(error),
                        Ok(()) => inner,
                    }
                }
                Err(error) => Err(error),
            };
            self.close_command_scoped_procsub_input_fds_from(procsub_fd_base);
            result
        } else {
            self.execute_pipeline_stage_inner(
                command,
                input,
                stdin_inherit,
                streaming_stdin,
                live_stdin,
                stdin_is_pipe,
            )
        };
        self.pipeline_stage_word_memo.replace(saved_stage_word_memo);
        // Restore the parent's job table (rubash#1349 swap above).
        if let Some(saved) = saved_job_table {
            self.shell_state.job_table = saved;
        }
        // Restore the ambient fd-0 binding the stage replaced: GNU's
        // do_piping dup2 ran in the forked element, so the parent shell
        // keeps its own descriptor after the pipeline (redir.c RX_ACTIVE
        // persistence for `exec 0<target`).
        if let Some(saved) = saved_stage_fd0 {
            match saved {
                Some(entry) => {
                    self.fd_table.entries.insert(0, entry);
                }
                None => {
                    self.fd_table.entries.remove(&0);
                }
            }
        }
        // Inline stage arms that ran on `self` consumed FUNCTION_STDIN
        // directly; subshell/child stages report through the cell. Whichever
        // is missing falls back to the cursor visible here.
        if self.pipeline_stdin_consumed.get().is_none() {
            self.report_stage_stdin(stdin_rewrites, &self.shell_state.env_vars);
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
        // rubash#1564: roll the stage's variable side effects back
        // (after the FUNCTION_STDIN bookkeeping above has read and
        // restored its own mirror entries in the stage's table).
        self.restore_spec_variables(saved_stage_variables);
        // rubash#3605: the element's stdin_redir verdict dies with it.
        self.shell_state.stdin_redir.set(saved_stdin_redir);
        self.shell_state.random_state.restore_state(&saved_random);
        // rubash#2438: the element's login reset dies with the element.
        self.shell_state
            .subshell_login_cleared
            .set(saved_login_cleared);
        // rubash#2487: the element's job-control erasure dies with it.
        self.shell_state.job_control.set(saved_job_control);
        // The element's substitutions are children of the element.
        self.mark_children_of_fork(&children_before);
        // rubash#2694: the element's process-umask changes die with it.
        if let Some(mask) = saved_process_umask {
            crate::builtins::umask::apply_process_umask(mask);
        }
        // rubash#2636: the element's process-rlimit changes die with
        // it too.
        if let Some(rlimits) = &saved_process_rlimits {
            crate::builtins::ulimit::apply_process_rlimits(rlimits);
        }
        self.emulated_child_depth
            .set(self.emulated_child_depth.get() - 1);
        crate::builtins::ulimit::emulated_cells_restore(
            &mut self.shell_state.env_vars,
            &saved_ulimit_cells,
        );
        // rubash#4445: the stage's trap bookkeeping dies with it —
        // drop any trap-family keys the element created (including
        // the reset markers added at entry) and put the entry state
        // back, so neither a locally installed trap nor the reset
        // marking leaks into the parent.
        let element_trap_keys: Vec<String> = self
            .shell_state
            .env_vars
            .keys()
            .filter(|key| {
                key.starts_with(crate::builtins::trap::TRAP_PREFIX)
                    || key.as_str() == crate::builtins::trap::TRAP_LIST
            })
            .cloned()
            .collect();
        for key in element_trap_keys {
            if !saved_trap_family.iter().any(|(saved, _)| saved == &key) {
                self.shell_state.env_vars.remove(&key);
            }
        }
        for (key, value) in saved_trap_family {
            match value {
                Some(value) => {
                    self.shell_state.env_vars.insert(key, value);
                }
                None => {
                    self.shell_state.env_vars.remove(&key);
                }
            }
        }
        // rubash#2126: the stage's dispatches stay inside the element.
        self.shell_state.last_dispatch_was_eval_or_source = saved_dispatch_tracker;
        self.shell_state.this_builtin_class = saved_builtin_classes.0;
        self.shell_state.last_builtin_class = saved_builtin_classes.1;
        // rubash#1540: harvest the DISCARD latches this stage raised
        // (they were cleared at entry), then restore the entry state so
        // nothing leaks to the parent. The arithmetic verdict delta is
        // read before restore_arithmetic_error_flags puts the entry
        // values back.
        let stage_param_assign_failed = self.parameter_assignment_failure.get();
        let stage_param_assign_prev = self.parameter_assignment_failure_prev_status.get();
        let stage_failglob_failed = self.evalerror_failglob_pending.get();
        let stage_toomany_raised = self.evalerror_exit_toomany_pending.get();
        let stage_arith_failed = (self.shell_state.arithmetic_fatal_error.get() && !saved.2)
            || (self.shell_state.arithmetic_nonfatal_error.get() && !saved.1);
        // rubash#3499: a bad substitution raised while expanding this
        // element's words (GNU subst.c:10277-10288 expand_word_error ->
        // DISCARD, pre-set status 1, no output). Read before the
        // restore below: the verdict was cleared at entry, so a set
        // value here is this element's own failure — including one a
        // speculative attempt raised and the sequential re-expansion
        // re-raised silently under the held print budget. Unlike the
        // arithmetic delta above this is set-at-exit, not a delta:
        // the re-raised verdict is indistinguishable from the held
        // one, and a held verdict always belongs to this element's
        // own words (the driver restores the family before the loop,
        // so no earlier element's verdict can be standing here).
        let stage_bad_sub = self.shell_state.parameter_bad_substitution.get();
        self.restore_discard_latches(&saved_discard);
        if stage_bad_sub {
            // The harvest below consumes the verdict, so the print
            // budget for this diagnostic is spent with it (the
            // restore above put the entry verdict back; a raised
            // verdict must not leak to the parent).
            self.shell_state.parameter_bad_substitution.set(false);
            self.shell_state.bad_substitution_reported.set(false);
            self.shell_state.bad_substitution_discard_only.set(false);
        } else if saved_discard.7 {
            // The inner consumed a verdict it inherited: the
            // diagnostic that verdict carried is spent, so the print
            // budget dies with it instead of being restored.
            self.shell_state.bad_substitution_reported.set(false);
        } else {
            self.shell_state
                .bad_substitution_reported
                .set(stage_bad_sub_reported_before);
        }
        let nounset_hit = self.restore_arithmetic_error_flags(&saved);
        match result {
            Ok(Some((output, stderr, _status))) if nounset_hit => {
                // The stage re-raised (or consumed) the unbound-variable
                // error; clear the expansion-error latch so it does not
                // leak into the enclosing command's exit-status handling.
                self.shell_state.arithmetic_expansion_error.set(false);
                self.pipeline_stage_bad_substitution_discarded.set(true);
                Ok(Some((output, stderr, 127)))
            }
            // rubash#1540/#1542: a failed `${var:=word}` bind raised
            // while expanding this element's words on the shared
            // executor. GNU's element child prints the diagnostic from
            // inside bind_variable (variables.c err_readonly ->
            // error.c report_error): under a live errexit flag
            // report_error exit_shells the child with the pre-bind
            // status (EXECUTION_FAILURE for 0); otherwise the DISCARD
            // keeps the pre-set EX_BADUSAGE 2 — folded to 1 when this
            // pipeline itself runs inside a command-substitution body
            // (the parse_and_execute catch, builtins/evalstring.c:
            // 423-426). The element produces no output.
            Ok(Some((_, stderr, _))) if stage_param_assign_failed => {
                self.pipeline_stage_bad_substitution_discarded.set(true);
                let code =
                    self.param_assign_discard_status(2, stage_param_assign_prev.unwrap_or(0));
                Ok(Some((String::new(), stderr, code)))
            }
            // rubash#1540: an arithmetic expansion error in the
            // element's words — the pre-set status is EXECUTION_FAILURE
            // (subst.c:4295-4296 set_exit_status before the DISCARD),
            // and the failed expansion's empty product must not run.
            Ok(Some((_, stderr, _))) if stage_arith_failed => {
                self.pipeline_stage_bad_substitution_discarded.set(true);
                Ok(Some((String::new(), stderr, 1)))
            }
            // rubash#1540: a failglob failure in the element's words —
            // subst.c failglob_error -> expand_word_error (DISCARD)
            // with the pre-set status 1, no output.
            Ok(Some((_, stderr, _))) if stage_failglob_failed => {
                self.pipeline_stage_bad_substitution_discarded.set(true);
                Ok(Some((String::new(), stderr, 1)))
            }
            // rubash#3499: a bad substitution in the element's words —
            // subst.c:10277-10288 expand_word_error (DISCARD) with the
            // pre-set status 1, no output. The diagnostic already
            // printed once during the element's expansion (through the
            // ambient fd 2, never the stage's captured stderr), so the
            // captured stderr here holds only the doomed run's own
            // noise — a `""` argv's filename error, a usage error on
            // the dropped argv — and is discarded with the output. A
            // pipeline element is a forked child, so even POSIX mode
            // contains the jump at execute_cmd.c:1811 and exits 1 —
            // the plain 1 here, not the top-level fatal mapping.
            // GNU runs expand_words before do_redirections, so the
            // element's redirects never apply: flag the discard so
            // the driver's routing walk does not materialize them
            // (a `>file` would otherwise be created).
            Ok(Some((_, _, _))) if stage_bad_sub => {
                self.pipeline_stage_bad_substitution_discarded.set(true);
                Ok(Some((String::new(), String::new(), 1)))
            }
            // rubash#1540: a no_args DISCARD (break/continue/exit/
            // return with too many arguments) raised by an inline stage
            // arm on this executor — inside the forked element the
            // execute_subshell_builtin_or_function trampoline
            // (execute_cmd.c) converts it to subshell_exit(1). Helper
            // stages running on clones fold at their own harvest.
            Ok(Some((output, stderr, _))) if stage_toomany_raised => Ok(Some((output, stderr, 1))),
            other => other,
        }
    }

    /// rubash#3456: fold a fatal arithmetic error raised while composing
    /// a pipeline element's prefix assignments into the element's
    /// status. `before` is the arithmetic-flag snapshot taken before the
    /// composing region (see `snapshot_arithmetic_error_flags`); returns
    /// `Some(1)` when the region newly raised a fatal arithmetic error —
    /// including a `set -u` unbound variable inside `$(( ))`, whose GNU
    /// element status is 1, not 127 — and `None` otherwise. On `Some`,
    /// the flags are restored to `before`: the diagnostic was already
    /// printed exactly once by the expansion itself, and the status
    /// carries the verdict, so no latch may leak into the next command
    /// (the concurrent spawners have no stage wrapper to restore them).
    /// The expansion-failed latch is set so no ERR trap fires for a
    /// stage that never ran.
    pub(in crate::executor) fn take_prefix_arith_failure(
        &mut self,
        before: &(
            bool,
            bool,
            bool,
            bool,
            Option<crate::executor::arithmetic::ArithmeticErrorCategory>,
        ),
    ) -> Option<i32> {
        let nounset_hit = self.shell_state.arithmetic_nounset_error.get() && !before.3;
        let fatal_hit = (self.shell_state.arithmetic_expansion_error.get() && !before.0)
            || (self.shell_state.arithmetic_nonfatal_error.get() && !before.1)
            || (self.shell_state.arithmetic_fatal_error.get() && !before.2);
        if !nounset_hit && !fatal_hit {
            return None;
        }
        self.restore_arithmetic_error_flags(before);
        self.command_expansion_failed.set(true);
        Some(1)
    }

    /// rubash#3456: the sequential-external-stage variant of
    /// `take_prefix_arith_failure`. The host channel
    /// (`invoke_host_external_command`) already expanded this prefix
    /// once with the non-consuming `expand_assignment_value_with_raw`
    /// before the sequential stage's own composition loop, so a
    /// snapshot-delta taken here would miss the failure — the flags
    /// were already set on entry. The three arithmetic flags are
    /// therefore read absolutely: between the stage's post-scan
    /// adjudication (which returns early on a fatal word error) and
    /// this loop, only the prefix expansion can set them, and a set
    /// flag means GNU discards the element whether the failure came
    /// from the prefix or (hypothetically) a re-expanded word. The
    /// nounset flag still uses the delta: a word-scan nounset is the
    /// words' own failure, adjudicated by the wrapper, not the prefix's.
    pub(in crate::executor) fn take_prefix_arith_failure_absolute(
        &mut self,
        before: &(
            bool,
            bool,
            bool,
            bool,
            Option<crate::executor::arithmetic::ArithmeticErrorCategory>,
        ),
    ) -> Option<i32> {
        let nounset_hit = self.shell_state.arithmetic_nounset_error.get() && !before.3;
        let fatal_hit = self.shell_state.arithmetic_expansion_error.get()
            || self.shell_state.arithmetic_nonfatal_error.get()
            || self.shell_state.arithmetic_fatal_error.get();
        if !nounset_hit && !fatal_hit {
            return None;
        }
        self.restore_arithmetic_error_flags(before);
        self.command_expansion_failed.set(true);
        Some(1)
    }

    /// rubash#3456: probe a pipeline element's prefix assignments for a
    /// fatal arithmetic expansion error, without binding anything. GNU
    /// expands the assignments during expand_words, before dispatch
    /// (subst.c expand_word_list_internal -> assign_in_env): a fatal
    /// `$(( ))` error prints once and discards the whole element with
    /// status 1. The inline slot arms below never expand the assignments
    /// at all, so `x=$((1/0)) echo hi | cat` ran echo with status 0 and
    /// no diagnostic. Expand each RHS once here — the diagnostic prints
    /// once through the expansion itself — and return the discard status
    /// (`Some(1)`); `None` when the prefix expands clean. Expansion
    /// stops at the first failure, matching GNU's DISCARD mid-expansion.
    /// The probe runs on the shared executor, so every variable write it
    /// performs is rolled back afterwards: GNU ran the expansion in the
    /// forked child and the parent never sees it. The expanded VALUES
    /// are discarded — the inline arms expand their arguments against
    /// the outer environment, exactly as GNU expands the command's words
    /// before the prefix binds. Only call where the stage has committed
    /// to an inline arm: the builtin/function/external routes expand the
    /// prefix themselves, and a probe there would print the diagnostic a
    /// second time.
    pub(in crate::executor) fn pipeline_prefix_arith_status(
        &mut self,
        command: &CommandNode,
    ) -> Option<i32> {
        if command.assignments.is_empty() {
            return None;
        }
        let saved_env_vars = self.shell_state.env_vars.clone();
        let saved_variables = self.shell_state.variables.clone();
        let saved_exit_code = self.exit_code;
        let arith_before = self.snapshot_arithmetic_error_flags();
        let raws_aligned = command.assignment_raws.len() == command.assignments.len();
        let mut status = None;
        for (index, (name, value)) in command.assignments.iter().enumerate() {
            let raw = raws_aligned
                .then(|| command.assignment_raws.get(index))
                .flatten()
                .map(String::as_str);
            let result = self.expand_assignment_value_result_with_raw(name, value, raw);
            // A `set -u` unbound variable inside `$(( ))` is reported
            // through arithmetic_nounset_error, which the _result_
            // variant does not consume — and it also sets
            // arithmetic_error, so test it first. Only a flag newly set
            // by THIS rhs counts: a stale flag from the word scan is the
            // words' own failure, adjudicated by the wrapper.
            if self.shell_state.arithmetic_nounset_error.get() && !arith_before.3 {
                self.shell_state.arithmetic_nounset_error.set(false);
                status = Some(1);
                break;
            }
            if result.arithmetic_error || result.arithmetic_nonfatal_error {
                status = Some(1);
                break;
            }
        }
        // Roll back the probe's writes (GNU ran this expansion in the
        // forked child) and restore the arithmetic flags to the
        // pre-probe snapshot — the verdict is carried by `status`, and
        // no probe latch may leak into the stage or the next command.
        self.shell_state.env_vars = saved_env_vars;
        self.shell_state.variables = saved_variables;
        self.exit_code = saved_exit_code;
        self.restore_arithmetic_error_flags(&arith_before);
        if status.is_some() {
            self.command_expansion_failed.set(true);
        }
        status
    }
}
