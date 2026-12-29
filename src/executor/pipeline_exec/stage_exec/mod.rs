mod outer;
mod stage0_input;
mod word_prepare;

use super::super::*;

use super::super::command_registry::{pipeline_precheck_claims, pipeline_stage_slot, PipelineSlot};
use super::inline_filters::*;
use crate::executor::command_prepare::mixed_assignment_statement_admission;
use crate::executor::markers::STORAGE_WORD_PREFIX;

impl Executor {
    pub(super) fn execute_pipeline_stage_inner(
        &mut self,
        command: &CommandNode,
        input: &str,
        stdin_inherit: bool,
        streaming_stdin: bool,
        live_stdin: bool,
        stdin_is_pipe: bool,
    ) -> Result<Option<(String, String, i32)>, ExecuteError> {
        // rubash#3324: an inline arm records its ordered output
        // chunks here for the driver's merge (see the field doc); a
        // stage that records none must not inherit the previous
        // stage's log, so clear it up front. This is the single
        // dispatch point for the slot arms (the outer wrapper and
        // the redirect-carrier path both come through here).
        self.pipeline_stage_ordered_chunks.borrow_mut().take();
        // rubash#1540: entry snapshot for the post-scan adjudication
        // below — the no-fields scan expands every word with the full
        // walker, and the arithmetic verdict flags / brace latch it
        // may raise are delta-checked there (the wrapper owns the
        // restore side).
        let inner_saved_arith = self.snapshot_arithmetic_error_flags();
        let inner_saved_no_closing_brace = self.no_closing_brace_failure.get();
        // rubash#3499: entry value for the delta adjudication below
        // (same shape as the no-closing-brace latch).
        let inner_saved_bad_substitution = self.shell_state.parameter_bad_substitution.get();
        if let Some(time_command) = &command.time_command {
            let started = time_command_started();
            let Some((output, stderr, status)) = self.execute_pipeline_stage(
                &time_command.command,
                input,
                false,
                live_stdin,
                stdin_is_pipe,
            )?
            else {
                return Ok(None);
            };
            if self.defer_stage_time_report {
                // Element 0 of a pipeline: GNU's `time`/`!` bind to the
                // whole pipeline, so neither print nor invert here — the
                // pipeline executor owns both (rubash#1263).
                self.pending_stage_time_report = Some((started, time_command.posix_format));
                return Ok(Some((output, stderr, status)));
            }
            self.print_time_shell(time_command.posix_format, started);
            let status = if time_command.inverted {
                invert_exit_status(status)
            } else {
                status
            };
            return Ok(Some((output, stderr, status)));
        }

        if command_is_compound_pipeline_stage(command) {
            return self
                .execute_compound_pipeline_stage(
                    command,
                    input,
                    streaming_stdin,
                    live_stdin,
                    stdin_is_pipe,
                )
                .map(Some);
        }

        // rubash#1568: an element that is entirely assignment words
        // is an assignment STATEMENT in the element's subshell (GNU
        // execute_simple_command's WORDS==0 arm in the forked child):
        // every word binds there permanently and nothing leaks to
        // the parent. The compound route supplies the subshell
        // isolation and capture plumbing; the clone's own funnel
        // runs the mixed-statement arm.
        if mixed_assignment_statement_admission(command) {
            return self
                .execute_compound_pipeline_stage(
                    command,
                    input,
                    streaming_stdin,
                    live_stdin,
                    stdin_is_pipe,
                )
                .map(Some);
        }

        // rubash#1568: the pipeline-level strip covers the common
        // routes; a `time`-wrapped element reaches this point with
        // its prefix intact (the time arm above re-dispatches the
        // inner command), so apply the same strip here. Diagnostics
        // route to the ambient fd 2, matching the expansion-error
        // checks below (GNU reports them during the element's word
        // expansion, before its own redirections apply).
        let stage_stripped;
        let command =
            if !command.words.is_empty() && command_word_is_array_element_assignment(command, 0) {
                let (stripped, diagnostics) =
                    self.strip_invalid_env_assignment_prefixes_collecting(command);
                for line in &diagnostics {
                    self.write_default_stderr(line.as_bytes())?;
                }
                stage_stripped = stripped;
                &stage_stripped
            } else {
                command
            };

        // GNU execute_cmd.c:4617 expand_words runs BEFORE the element's own
        // do_redirections (execute_builtin_or_function execute_cmd.c:5606),
        // so a word-expansion diagnostic (`${x?word}`, bad substitution)
        // writes to the element's ambient fd 2 — the real stderr for a
        // top-level pipeline — never through the command's own `2>&1`.
        // Stage helpers expand words via expand_command_word which would
        // silently substitute the `${x?word}` error word, so run the same
        // expansion-error check the top-level command path runs first.
        if let Some((name, message, status)) = self.parameter_expansion_error(command) {
            let line = format!("{}{}: {}\n", self.diagnostic_prefix(), name, message);
            self.write_default_stderr(line.as_bytes())?;
            let code = if status == Self::FATAL_PARAMETER_EXPANSION_STATUS {
                // subst.c:10416-10418/11032-11034: interactive_shell takes
                // the error branch (DISCARD) — the pipeline is abandoned
                // with status 1 and the session keeps reading.
                if self.expansion_error_is_interactive_discard() {
                    self.note_unit_expansion_error_discard();
                    1
                } else {
                    self.expansion_fatal_status()
                }
            } else if status == 2 {
                // rubash#2556: status 2 here is the EX_BADUSAGE DISCARD
                // class (subst.c:8164 pre-set + bash_variable_assignment_
                // error) — the one gate status a parse_and_execute catch
                // folds (builtins/evalstring.c:423-450: `-c`, eval, and
                // comsub-body catches fold to EXECUTION_FAILURE, while
                // the script reader_loop, eval.c:111-118, preserves 2).
                // The gate returns before the stage runs, so the stage
                // wrapper's latch tail never sees this bind; fold here
                // with the same function and prev-status semantics it
                // uses, or an inline/builtin/external element keeps 2
                // under `-c`/eval where GNU gives 1 (oracle-verified
                // across all three routes). Other gate statuses are
                // frame-independent (1 stays 1) and untouched.
                self.param_assign_discard_status(2, self.exit_code)
            } else {
                status
            };
            self.pipeline_stage_bad_substitution_discarded.set(true);
            return Ok(Some((String::new(), String::new(), code)));
        }

        // Same gate for the element's heredoc bodies and here-string word:
        // GNU applies do_redirections inside the element's forked child
        // (execute_cmd.c:5606/5884), so a nounset unbound variable in a
        // `<<<` word or heredoc body reports and kills only the element —
        // the top-level command path runs this check
        // (parameter_heredoc_expansion_error, command_execute.rs), but the
        // stage path skipped it, so `cat <<< prefix$p | wc -w` silently
        // expanded `$p` to empty (rubash#1130).
        if let Some((name, message, status)) = self.parameter_heredoc_expansion_error(command) {
            let line = format!("{}{}: {}\n", self.diagnostic_prefix(), name, message);
            self.write_default_stderr(line.as_bytes())?;
            let code = if status == Self::FATAL_PARAMETER_EXPANSION_STATUS {
                if self.expansion_error_is_interactive_discard() {
                    self.note_unit_expansion_error_discard();
                    1
                } else {
                    self.expansion_fatal_status()
                }
            } else if status == 2 {
                // rubash#2556: same EX_BADUSAGE DISCARD fold as the word
                // gate above — a `:=` bad-subscript bind in a here-string
                // or heredoc body is the same bind class, and its element
                // status folds at a parse_and_execute catch identically.
                self.param_assign_discard_status(2, self.exit_code)
            } else {
                status
            };
            self.pipeline_stage_bad_substitution_discarded.set(true);
            return Ok(Some((String::new(), String::new(), code)));
        }

        // GNU runs brace expansion exactly ONCE per word, inside
        // expand_word_internal (subst.c:11229 -> braces.c brace_expand),
        // reached from this stage through the per-word machinery below
        // (split_pipeline_stage_command_word's expand_command_word for the
        // head, expand_pipeline_stage_arg_words for the arguments). The
        // text-level pre-pass this port used to pay here rewrote `words`
        // while leaving `word_metadata` on the pre-expansion word, so the
        // per-word expansion re-ran braces from the stale raw and
        // duplicated the tail fields (`printf 'x\n' | printf '%s\n' {a,b}`
        // printed a, b, b), and for a quoted-brace word (`'{a,b}'{c,d}`)
        // the rewritten field lost the quote state only the raw carries.
        let command = self.split_pipeline_stage_command_word(command);
        let command = &command;
        let Some(name) = command.words.first().map(String::as_str) else {
            return self
                .execute_compound_pipeline_stage(
                    command,
                    input,
                    streaming_stdin,
                    live_stdin,
                    stdin_is_pipe,
                )
                .map(Some);
        };

        // GNU execute_simple_command (execute_cmd.c:4617): expand_words
        // runs BEFORE do_redirections (execute_cmd.c:5518/5606). Every
        // word of the pipeline element is expanded once into the
        // stage-scoped memo (`pipeline_stage_word_memo`) here:
        // - word-expansion side effects (`$((x=5))`, `${x:=5}`, comsubs)
        //   take effect before redirect targets (`2>$x`) are expanded
        //   (rubash#4313);
        // - word-expansion failures (`$((8#8))`, `set -u` nounset,
        //   bad substitution, readonly/bad-subscript assignment,
        //   failglob) discard the element BEFORE the redirect preflight
        //   opens or creates any target file (rubash#4305, rubash#4312);
        // - downstream stage routes consume the memoized expansion so
        //   command substitutions never run twice (rubash#4311).
        let mut stage_expands_to_no_fields = !command.words.is_empty();
        for (index, word) in command.words.iter().enumerate() {
            if self.shell_state.parameter_bad_substitution.get()
                || self.parameter_assignment_failure.get()
                || (self.shell_state.arithmetic_fatal_error.get() && !inner_saved_arith.2)
                || (self.shell_state.arithmetic_nonfatal_error.get() && !inner_saved_arith.1)
                || (self.shell_state.arithmetic_nounset_error.get() && !inner_saved_arith.3)
                || (self.no_closing_brace_failure.get() && !inner_saved_no_closing_brace)
            {
                stage_expands_to_no_fields = false;
                break;
            }
            let raw = command
                .word_metadata
                .get(index)
                .map(|metadata| metadata.raw.as_str());
            if !self
                .expand_command_word(command, index, word, raw)
                .is_empty()
            {
                stage_expands_to_no_fields = false;
            }
        }

        if self.parameter_assignment_failure.get() {
            self.pipeline_stage_bad_substitution_discarded.set(true);
            let prev = self.parameter_assignment_failure_prev_status.get();
            return Ok(Some((
                String::new(),
                String::new(),
                self.param_assign_discard_status(2, prev.unwrap_or(self.exit_code)),
            )));
        }
        if let Some((name, message)) = self.parameter_assignment_error(command) {
            let class = if matches!(message, "readonly variable" | "bad array subscript" | "") {
                2
            } else {
                1
            };
            if !message.is_empty() {
                let line = format!("{}{}: {}\n", self.error_prefix(), name, message);
                self.write_diagnostic_fd2(line.as_bytes());
            }
            self.pipeline_stage_bad_substitution_discarded.set(true);
            return Ok(Some((
                String::new(),
                String::new(),
                self.param_assign_discard_status(class, self.exit_code),
            )));
        }
        if self.shell_state.arithmetic_nounset_error.get() && !inner_saved_arith.3 {
            self.pipeline_stage_bad_substitution_discarded.set(true);
            return Ok(Some((String::new(), String::new(), 127)));
        }
        if (self.shell_state.arithmetic_fatal_error.get() && !inner_saved_arith.2)
            || (self.shell_state.arithmetic_nonfatal_error.get() && !inner_saved_arith.1)
            || (self.no_closing_brace_failure.get() && !inner_saved_no_closing_brace)
        {
            self.pipeline_stage_bad_substitution_discarded.set(true);
            return Ok(Some((String::new(), String::new(), 1)));
        }
        if self.shell_state.parameter_bad_substitution.get() && !inner_saved_bad_substitution {
            self.pipeline_stage_bad_substitution_discarded.set(true);
            return Ok(Some((String::new(), String::new(), 1)));
        }
        if self.evalerror_failglob_pending.get() {
            self.pipeline_stage_bad_substitution_discarded.set(true);
            return Ok(Some((String::new(), String::new(), 1)));
        }
        for word in &command.words {
            if !crate::executor::parameter_errors::word_has_unquoted_glob_meta(word)
                || word.contains('$')
                || word.contains('`')
            {
                continue;
            }
            if let glob::PathnameExpansion::Fail(pattern) = glob::pathname_expand_word(
                word,
                &self.shell_state.env_vars,
                &self.shell_state.cwd,
                &self.open_fds(),
            ) {
                if !self.evalerror_failglob_pending.replace(true) {
                    self.report_failglob(&pattern);
                }
                self.pipeline_stage_bad_substitution_discarded.set(true);
                return Ok(Some((String::new(), String::new(), 1)));
            }
        }

        // Bash applies a pipeline element's redirections before running the
        // command (redir.c do_redirection_internal runs for every command, and
        // the dup arms report failures through the already-redirected fd2).
        let saved_capture = crate::executor::shell_options::begin_stdout_capture();
        let settle_superseded_net_outputs =
            self.superseded_net_output_settlement_applies(command, true);
        let stage_has_varfd = super::redirection::command_has_dynamic_fd_var_redirects(command);
        let writes_mark = Self::scan_pending_writes_mark();
        if stage_has_varfd {
            let fd_var_walk_undoable = self.fd_var_walk_undoable(command);
            match self.apply_dynamic_fd_var_redirects(command, true, fd_var_walk_undoable) {
                Ok(false) => {}
                Ok(true) => {
                    self.undo_child_fd_var_redirects();
                    Self::scan_pending_writes_rollback(writes_mark);
                    self.pipeline_stage_fds_pre_wired.set(true);
                    let captured = crate::executor::shell_options::take_stdout_capture();
                    crate::executor::shell_options::restore_stdout_capture(saved_capture);
                    return Ok(Some((
                        crate::executor::substitution_metadata::bytes_to_shell_text(&captured),
                        String::new(),
                        1,
                    )));
                }
                Err(error) => {
                    Self::scan_pending_writes_rollback(writes_mark);
                    crate::executor::shell_options::restore_stdout_capture(saved_capture);
                    return Err(error);
                }
            }
        }
        let stage_redirect_rejected =
            match self.reject_invalid_redirects(command, settle_superseded_net_outputs, false) {
                Ok(rejected) => rejected,
                Err(error) => {
                    if stage_has_varfd {
                        self.undo_child_fd_var_redirects();
                    }
                    Self::scan_pending_writes_rollback(writes_mark);
                    crate::executor::shell_options::restore_stdout_capture(saved_capture);
                    return Err(error);
                }
            };
        if stage_has_varfd {
            self.undo_child_fd_var_redirects();
        }
        Self::scan_pending_writes_rollback(writes_mark);
        if stage_redirect_rejected.is_some() {
            self.pipeline_stage_fds_pre_wired.set(true);
            let captured = crate::executor::shell_options::take_stdout_capture();
            crate::executor::shell_options::restore_stdout_capture(saved_capture);
            return Ok(Some((
                crate::executor::substitution_metadata::bytes_to_shell_text(&captured),
                String::new(),
                1,
            )));
        }
        let (stage_output_redirect_failed, mut stage_preopened) =
            match self.pipeline_stage_output_redirect_fails_with_preopened(command) {
                Ok(pair) => pair,
                Err(error) => {
                    crate::executor::shell_options::restore_stdout_capture(saved_capture);
                    return Err(error);
                }
            };
        self.park_preopened_redirects(command, &stage_preopened);
        if stage_output_redirect_failed {
            self.pipeline_stage_fds_pre_wired.set(true);
            let captured = crate::executor::shell_options::take_stdout_capture();
            crate::executor::shell_options::restore_stdout_capture(saved_capture);
            return Ok(Some((
                crate::executor::substitution_metadata::bytes_to_shell_text(&captured),
                String::new(),
                1,
            )));
        }
        crate::executor::shell_options::restore_stdout_capture(saved_capture);

        if let Some(restricted) = self.restricted_command_error(command, name) {
            self.pipeline_stage_restricted_refused.set(true);
            return Ok(Some((String::new(), restricted, 1)));
        }

        if stage_expands_to_no_fields {
            return Ok(Some((String::new(), String::new(), 0)));
        }

        // GNU execute_cmd.c:4649 (execute_simple_command): every pipeline
        // element is a simple command in its own forked subshell, and its
        // xtrace line (indirection_level_string + expanded words) prints
        // right before dispatch — `false | false | false` under `set -x`
        // traces each `false` at its own line (trap3.sub). The in-process
        // stage fast path below bypasses the full command path, so trace
        // here once for every simple stage.
        if self.xtrace_enabled() {
            let prefix = self.xtrace_prefix();
            let mut trace = Vec::new();
            for line in self.xtrace_command_lines(command) {
                writeln!(trace, "{prefix}{line}").ok();
            }
            self.xtrace_write(&trace);
        }

        // GNU execute_simple_command classifies a pipeline element exactly
        // like a top-level command: special builtins first
        // (execute_cmd.c:4657-4663), then func = find_function
        // (execute_cmd.c:4674-4677) — a user-defined function shadows every
        // ordinary builtin — and only when BOTH lookups miss does
        // execute_from_filesystem (execute_cmd.c:4919-4925
        // execute_disk_command) search $PATH. execute_pipeline
        // (execute_cmd.c:2620) routes every element through that same
        // execute_command, so `date(){ echo FAKE; }; date | cat` runs the
        // function (WSL GNU 5.3.0: FAKE). The hardcoded ordinary-builtin
        // arms below and execute_builtin_pipeline_stage classify by name
        // alone and never consult the function table, and the concurrent
        // native pipelines fall back to the sequential loop for them, so
        // function-named members previously fell through to the disk
        // command (issue #587: the real date(1) ran; `t(){ ...; }; t git
        // log | wc -l` silently executed a PATH stub). Route function-named
        // elements to the function stage first, keeping
        // execute_function_command_invocation's posix special-builtin
        // exception (command_prepare.rs; GNU: in posix mode a special
        // builtin precludes find_function, execute_cmd.c:4657-4663).
        // Classification precedes the fd-0 redirect routing below:
        // GNU's find_function runs in the element's forked child
        // regardless of the element's own redirections, which the
        // chosen execution path then applies internally
        // (execute_function's do_redirections, execute_cmd.c:5606).
        // Routing a function-named element with `< file` straight to
        // the external spawner skipped the function table entirely
        // and reported the function as `command not found`
        // (rubash#1823).
        if let Some(word) = command.words.first() {
            let function_shadows = !(self.posix_mode_enabled() && is_posix_special_builtin(word))
                && self.function_name_for_command_word(word).is_some();
            if function_shadows {
                return self.execute_function_pipeline_stage(command, input, live_stdin);
            }
        }

        // GNU forks every pipeline element and applies the ELEMENT'S OWN
        // redirections in the forked child (execute_cmd.c:4617
        // execute_simple_command -> redir.c do_redirection_internal), so a
        // stage carrying an fd-0 FILE redirect (`< /dev/null`, `<> f`, `<&N`)
        // runs with its fd 0 ON THE REDIRECT TARGET — the inline builtin
        // arms below read the upstream payload instead and would drop the
        // redirect (`echo hi | cat < /dev/null` prints nothing under GNU).
        // Only a file/ReadWrite winner routes: a heredoc/here-string winner
        // IS the payload the inline arms read (initial_pipeline_input), and
        // the external spawner resolves the same winner through
        // apply_external_stdin_redirect (rubash#429 class).
        let stage_fd0_file_redirect =
            match crate::executor::shell_options::fd0_stdin_redirect_winner(command) {
                Some(crate::parser::RedirectKind::Input)
                | Some(crate::parser::RedirectKind::ReadWrite) => true,
                Some(_) => false,
                None => command.redirect_in.is_some(),
            };
        if stage_fd0_file_redirect {
            // GNU runs every element in a forked subshell and applies the
            // element's redirections there before dispatch — a BUILTIN
            // element with an fd-0 file redirect runs as the builtin with
            // its stdin on the file, not as an external child (a pipeline
            // `read x < f` is still the read builtin; routing it to the
            // external spawner reported `read: command not found` with
            // status 127 where GNU runs the builtin, rubash#525). External
            // programs keep the spawner route below.
            let first_raw = command
                .word_metadata
                .first()
                .map(|metadata| metadata.raw.as_str());
            let builtin_stage = command
                .words
                .first()
                .and_then(|name| {
                    self.expand_command_word(command, 0, name, first_raw)
                        .into_iter()
                        .next()
                })
                .is_some_and(|expanded| self.routes_as_builtin(&expanded));
            if !builtin_stage {
                return self.execute_external_pipeline_stage(
                    command,
                    input,
                    stdin_inherit,
                    Some(&mut stage_preopened),
                );
            }
        }

        // rubash#3792: a NON-builtin stage whose fd-0 winner is a
        // `<&N` dup of a WRITE-only fd (`printf x | cat <&3` after
        // `exec 3>f`) cannot be served by the inline slot arms either:
        // GNU applies the element's do_redirections after do_piping
        // (execute_cmd.c:2620 execute_pipeline), so the dup replaces
        // the pipe on the element's fd 0 and the element's own reads
        // fail EBADF — the ELEMENT reports it (redir.c:1193 dup2 takes
        // no access-mode argument). The text serve declines that dup
        // by design (#2101) and the arms would fall back to the
        // upstream payload the dup already superseded. Route to the
        // external stage spawner like the file winners above: its
        // fd-0 adjudication (#2255) replays
        // apply_external_stdin_redirect, which dups the write
        // endpoint's handle into the child. Builtin stages keep the
        // stage-subshell route (their funnel binds fd 0 itself).
        if self.fd0_write_only_dup_source(command).is_some() {
            let first_raw = command
                .word_metadata
                .first()
                .map(|metadata| metadata.raw.as_str());
            let builtin_stage = command
                .words
                .first()
                .and_then(|name| {
                    self.expand_command_word(command, 0, name, first_raw)
                        .into_iter()
                        .next()
                })
                .is_some_and(|expanded| self.routes_as_builtin(&expanded));
            if !builtin_stage {
                return self.execute_external_pipeline_stage(
                    command,
                    input,
                    stdin_inherit,
                    Some(&mut stage_preopened),
                );
            }
        }

        // rubash#2255: a NON-builtin stage whose own redirect list
        // binds a numbered input fd (`3<seed`, `3< <(...)`, `4<&0`)
        // cannot be served by the inline slot arms below: they run on
        // this executor against the stage's text payload and hold no
        // per-element fd table, so the binding — and every `<&N` dup
        // or /dev/fd/N operand that reads it — is silently dropped
        // (`cat 3<seed <&3 | wc -c` printed 0). GNU forks the element
        // and applies its whole ordered list in the child
        // (redir.c:237 do_redirections), so decline to the external
        // stage spawner, which applies the list through the shared
        // path (apply_external_stdin_redirect for fd 0,
        // apply_external_fd_delivery for the numbered bindings) —
        // the same decline the fd-0 file gate above makes. Builtin
        // stages keep the stage-subshell route, whose funnel binds
        // numbered fds into the clone's table; {var} entries belong
        // to the dynamic-fd applier, not this gate.
        {
            let first_raw = command
                .word_metadata
                .first()
                .map(|metadata| metadata.raw.as_str());
            let builtin_stage = command
                .words
                .first()
                .and_then(|name| {
                    self.expand_command_word(command, 0, name, first_raw)
                        .into_iter()
                        .next()
                })
                .is_some_and(|expanded| self.routes_as_builtin(&expanded));
            if !builtin_stage
                && command.redirects.iter().any(|redirect| {
                    redirect.fd_var.is_none()
                        && redirect.fd.is_some_and(|fd| fd >= 3)
                        && matches!(
                            redirect.kind,
                            crate::parser::RedirectKind::Input
                                | crate::parser::RedirectKind::ReadWrite
                                | crate::parser::RedirectKind::DuplicateInput
                                | crate::parser::RedirectKind::CloseInput
                        )
                })
            {
                return self.execute_external_pipeline_stage(
                    command,
                    input,
                    stdin_inherit,
                    Some(&mut stage_preopened),
                );
            }
        }

        // rubash#2124: a builtin element carrying a /dev/tcp|udp input
        // redirect (fd-0 winner or a numbered fd) must run in the
        // stage subshell, where the simple-command funnel's bind
        // performs the open — for a net target the open IS the
        // connect (redir.c do_redirections in the element's fork,
        // execute_cmd.c:2620). The inline slot arms below apply no
        // redirections at all, so the connect silently never happened
        // (`echo hi < /dev/tcp/... | cat` connected zero times). The
        // external route above already owns non-builtin stages.
        {
            let first_raw = command
                .word_metadata
                .first()
                .map(|metadata| metadata.raw.as_str());
            let builtin_stage = command
                .words
                .first()
                .and_then(|name| {
                    self.expand_command_word(command, 0, name, first_raw)
                        .into_iter()
                        .next()
                })
                .is_some_and(|expanded| self.routes_as_builtin(&expanded));
            if builtin_stage {
                let has_net_input = command.redirects.iter().any(|redirect| {
                    redirect.kind == crate::parser::RedirectKind::Input
                        && !redirect.append
                        && crate::special_paths::is_net_redirect_target(
                            &self.expand_redirect_target(redirect),
                        )
                }) || command.redirect_in.as_deref().is_some_and(|redirect| {
                    redirect.kind == crate::parser::RedirectKind::Input
                        && !redirect.append
                        && crate::special_paths::is_net_redirect_target(
                            &self.expand_redirect_target(redirect),
                        )
                });
                if has_net_input {
                    return self.execute_builtin_pipeline_stage(
                        command,
                        input,
                        streaming_stdin,
                        live_stdin,
                    );
                }
            }
        }

        // rubash#815 profiler: the pipeline-stage dispatch point (GNU runs
        // every element through execute_simple_command in its forked child,
        // execute_cmd.c:2620 execute_pipeline -> 4617). Armed TENTATIVE like
        // the top-level dispatch frame: the arms that re-route through the
        // classified helpers cancel it (external stage guard, function
        // entry, the builtin stage's re-dispatch through execute_command),
        // and a pure inline fast-path arm (`echo`/`printf`/`tr`/...) is
        // confirmed as a builtin when the stage returns.
        let _profiler_stage = super::profiler::enter_prepared_command(name);
        // GNU findcmd.c search_for_command: a slash-free external name
        // runs only when it resolves — with PATH unset nothing resolves
        // (rubash#1126), and a set PATH holding no such command fails
        // identically (rubash#1545). The inline arms below that emulate
        // external programs (head, cat, sed, grep, wc, tr) must stand
        // down in both cases and let the external stage report the
        // failure. Builtin arms are unaffected.
        // The pre-check set is the registry's PIPELINE_PRECHECK
        // projection (rubash#2036 S4): the non-builtin stage claims.
        if pipeline_precheck_claims(name)
            && (self.host_external_command_handler.is_some()
                || self.emulated_external_stands_down(name))
        {
            return self.execute_external_pipeline_stage(
                command,
                input,
                stdin_inherit,
                Some(&mut stage_preopened),
            );
        }
        // The stage arms are the registry's PIPELINE_STAGE projection
        // (rubash#2036 S4); the restricted-guard claims (`.`, cd,
        // command, exec, source) never reach this match — they were
        // judged by restricted_command_error above.
        // rubash#3456: the never-declining inline arms (echo/printf/:/false)
        // never expand the element's prefix assignments, so a fatal
        // arithmetic error there was swallowed whole. Probe the prefix
        // now — the arms below that decline to the builtin/external
        // routes probe at their own commit points instead, so a declined
        // stage is never expanded twice.
        if matches!(
            pipeline_stage_slot(name),
            Some(
                PipelineSlot::TrueColon
                    | PipelineSlot::False
                    | PipelineSlot::Echo
                    | PipelineSlot::Printf
            )
        ) {
            if let Some(status) = self.pipeline_prefix_arith_status(command) {
                self.pipeline_stage_bad_substitution_discarded.set(true);
                return Ok(Some((String::new(), String::new(), status)));
            }
        }
        match pipeline_stage_slot(name) {
            Some(PipelineSlot::TrueColon) => Ok(Some((String::new(), String::new(), 0))),
            Some(PipelineSlot::False) => Ok(Some((String::new(), String::new(), 1))),
            Some(PipelineSlot::Echo) => {
                // rubash#1488: same variable-table locale guard as the
                // plain execute_echo path — a pipeline stage's \u/\U
                // gate must see the shell's LC_ALL, not the process env.
                let _locale_guard =
                    crate::locale::ShellLocaleGuard::new(&self.shell_state.env_vars);
                let args = self.expand_pipeline_stage_arg_words(command, 1);
                let mut output = Vec::new();
                crate::builtins::echo::write_echo_decoded(
                    args.iter().map(String::as_str),
                    &mut output,
                )?;
                // rubash#4445: the reader-less-pipe verdict for a payload
                // past the pipe capacity (see inline_slot_dead_pipe_verdict).
                if let Some((kept, stderr_line, status)) =
                    self.inline_slot_dead_pipe_verdict("echo", output.len())
                {
                    output.truncate(kept);
                    return Ok(Some((
                        crate::executor::substitution_metadata::bytes_to_shell_text(&output),
                        stderr_line,
                        status,
                    )));
                }
                Ok(Some((
                    crate::executor::substitution_metadata::bytes_to_shell_text(&output),
                    String::new(),
                    0,
                )))
            }
            Some(PipelineSlot::Printf) => {
                let args: Vec<String> = self.expand_pipeline_stage_arg_words(command, 1);
                let mut env_vars = self.shell_state.env_vars.clone();
                // rubash#3324: same ordered-log treatment as the Trap
                // arm below — printf interleaves its values with its
                // diagnostics (e.g. `printf '%d\n' 5 bad 7` prints 5,
                // the `bad: invalid number` diagnostic, then 0, 7), and
                // the two-Vec split loses that order.
                let mut log = super::trap_stack_builtins::OrderedOutputLog::new();
                // rubash#3453: tag printf's rendering pass boundaries
                // into the log — the driver's stream routing drops the
                // passes GNU's printf.def:819 ferror abort never
                // renders once an fd-1 write fails.
                let mut pass_boundary = log.pass_boundary_writer();
                let status = crate::builtins::printf::execute_with_io_and_store(
                    args.iter().map(String::as_str),
                    &mut env_vars,
                    None,
                    &mut log.stdout_writer(),
                    &mut log.stderr_writer(),
                    Some(&mut pass_boundary),
                )?;
                // rubash#4445: the reader-less-pipe verdict for a payload
                // past the pipe capacity (see inline_slot_dead_pipe_verdict).
                // The fold runs on the ordered log so the stream routing
                // sees the truncated fd-1 channel plus the trailing
                // diagnostic chunk, keeping every transport consistent.
                let mut status = status;
                {
                    let written: usize = log
                        .chunks()
                        .iter()
                        .filter(|(fd, _)| *fd == 1)
                        .map(|(_, bytes)| bytes.len())
                        .sum();
                    if let Some((kept, stderr_line, verdict)) =
                        self.inline_slot_dead_pipe_verdict("printf", written)
                    {
                        log.truncate_stdout_channel(kept, stderr_line.as_bytes());
                        status = verdict;
                    }
                }
                let mut output = Vec::new();
                let mut stderr = Vec::new();
                let mut chunks = Vec::new();
                let mut pass = 0u32;
                for (fd, bytes) in log.chunks().iter() {
                    if *fd == u8::MAX {
                        pass += 1;
                        continue;
                    }
                    match fd {
                        1 => output.extend_from_slice(bytes),
                        _ => stderr.extend_from_slice(bytes),
                    }
                    chunks.push((
                        *fd,
                        crate::executor::substitution_metadata::bytes_to_shell_text(bytes),
                        pass,
                    ));
                }
                *self.pipeline_stage_ordered_chunks.borrow_mut() = Some(chunks);
                Ok(Some((
                    crate::executor::substitution_metadata::bytes_to_shell_text(&output),
                    crate::executor::substitution_metadata::bytes_to_shell_text(&stderr),
                    status,
                )))
            }
            Some(PipelineSlot::Trap) => {
                // A `trap ACTION EXIT` install as a pipeline element runs in
                // the forked subshell in GNU and fires at the element's exit
                // (execute_cmd.c:1761-1763; rubash#1104: `trap 'echo X' EXIT
                // | cat` carries X down the pipe). The inline path below runs
                // the builtin against a throwaway env clone, so an install
                // would be silently discarded. Decline EXIT installs to the
                // subshell stage (which resets and runs the EXIT trap);
                // queries (`trap -p`), resets (`trap - EXIT`), and non-EXIT
                // installs keep the inline path — a stage is a single
                // command, so DEBUG/RETURN/ERR installs have nothing left to
                // fire at, and resets are no-ops on the reset table.
                if trap_stage_installs_exit(command) {
                    return self.execute_builtin_pipeline_stage(
                        command,
                        input,
                        streaming_stdin,
                        live_stdin,
                    );
                }
                // rubash#3456: committed to the inline arm — probe the prefix.
                if let Some(status) = self.pipeline_prefix_arith_status(command) {
                    return Ok(Some((String::new(), String::new(), status)));
                }
                let args = command.words[1..]
                    .iter()
                    .enumerate()
                    .map(|(offset, word)| self.expand_stage_inline_word(command, offset + 1, word))
                    .collect::<Vec<_>>();
                // rubash#2753: CASE_HELPOPT (builtins/common.h:38-41)
                // for the inline stage — this arm calls the trap
                // handler directly, so the shared gate decision is
                // applied here: `trap --help | cat` prints the long
                // help down the pipe with status 2, exactly as the
                // funnel gate's plain dispatch does.
                if let Some(row) = super::builtin_table::builtin_table_row("trap") {
                    if super::builtin_opt::help_opt_requested(row, &args) {
                        let mut out = Vec::new();
                        crate::builtins::help::print_builtin_help("trap", &mut out)?;
                        return Ok(Some((
                            crate::executor::substitution_metadata::bytes_to_shell_text(&out),
                            String::new(),
                            2,
                        )));
                    }
                }
                let mut env_vars = self.shell_state.env_vars.clone();
                // rubash#3324: run the handler against the ordered log
                // (#2699) instead of two separate Vecs — the log keeps
                // the listing/diagnostic production order (GNU's
                // display_traps writes both to the element's own
                // descriptors, builtins/trap.def:333) so the driver's
                // merge can interleave the streams when the stage
                // merges them (`2>&1`). The split pair below stays the
                // stage's result for the unmerged legs.
                let log = super::trap_stack_builtins::OrderedOutputLog::new();
                let status = crate::builtins::trap::execute_with_io_for_platform(
                    &args,
                    &mut env_vars,
                    &mut log.stdout_writer(),
                    &mut log.stderr_writer(),
                    self.shell_state.platform,
                )?;
                // The POSIX reset-by-name usage failure returns GNU's raw
                // internal EX_USAGE (258) for the execute_trap wrapper's
                // special_builtin_failed gate; a pipeline stage surfaces the
                // user-visible conversion instead (execute_cmd.c:4886-4888).
                let status = if status > 256 { 2 } else { status };
                let mut output = Vec::new();
                let mut stderr = Vec::new();
                let mut chunks = Vec::new();
                for (fd, bytes) in log.chunks().iter() {
                    match fd {
                        1 => output.extend_from_slice(bytes),
                        _ => stderr.extend_from_slice(bytes),
                    }
                    chunks.push((
                        *fd,
                        crate::executor::substitution_metadata::bytes_to_shell_text(bytes),
                        0,
                    ));
                }
                *self.pipeline_stage_ordered_chunks.borrow_mut() = Some(chunks);
                Ok(Some((
                    crate::executor::substitution_metadata::bytes_to_shell_text(&output),
                    crate::executor::substitution_metadata::bytes_to_shell_text(&stderr),
                    status,
                )))
            }
            Some(PipelineSlot::Head) => {
                let args = command.words[1..]
                    .iter()
                    .enumerate()
                    .map(|(offset, word)| self.expand_stage_inline_word(command, offset + 1, word))
                    .collect::<Vec<_>>();
                // GNU head with file operands ignores stdin and reads the
                // files (`printf x | head -1 f*` prints the file header, not
                // the pipe input), and byte mode has no line representation.
                // Only the plain line-count shapes parse_head_line_count
                // accepts may stay inline; every malformed/missing/negative
                // count (niubash#708) declines so the real head reports it.
                let Some(spec) = parse_head_line_count(&args) else {
                    return self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    );
                };
                // rubash#3456: committed to the inline arm — probe the prefix.
                if let Some(status) = self.pipeline_prefix_arith_status(command) {
                    return Ok(Some((String::new(), String::new(), status)));
                }
                let output = spec.apply(input);
                // rubash#2029: the arm consumed exactly the prefix it printed,
                // through the stage's payload COPY. Report the amount so the
                // driver folds it into the shared cursor — the FUNCTION_STDIN
                // base for an ambient-buffer source, or the materialized
                // stage-0 fd-alias endpoint (#2003) for a `<&N` source. GNU
                // forks the element with the shell's own descriptors and the
                // element's `<&N` is a dup2 sharing the open-file offset
                // (execute_cmd.c:2620 execute_pipeline; redir.c:1138
                // do_redirection_internal case r_duplicating_input -> dup2 at
                // :1193), so head's reads advance the position a later
                // `cat <&3` continues from — this report is the missing
                // consumption-amount channel for the inline arm.
                self.pipeline_stdin_consumed.set(Some(spec.consumed(input)));
                Ok(Some(self.fold_inline_external_dead_pipe(
                    "head",
                    output,
                    String::new(),
                    0,
                )))
            }
            Some(PipelineSlot::Cat) => {
                // rubash#2066: this arm IS the in-process layer, so the
                // host flag gates it exactly like the simple-command face
                // (handle_external_file_builtins returns not-handled when
                // the flag is off): with the layer off, the stage runs
                // the real PATH program. Spotted downstream by
                // SpookyWaste/dsh-bash-native patch 0003 — the pipeline
                // faces never read the flag.
                if !self.emulated_external_backend_active() {
                    return self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    );
                }
                use crate::executor::external_file_builtins::{
                    cat_format, parse_cat_argv, CatParsed,
                };
                // niubash#165: GNU cat (coreutils 9.4 src/cat.c) parses its
                // whole option surface once in main() (getopt_long) and
                // passes the SAME option block to cat() for every input fd
                // — file operands, `-', and the no-operand stdin fallback
                // all run the identical filter loop, so options apply
                // identically on pipe input. This inline stage arm used to
                // carry its own `-v'-only mini-cat, silently dropping
                // -n/-b/-s/-E/-T/-e/-t/-A, long options, cross-operand
                // filter state, and usage-error validation whenever cat
                // read a pipe (`printf 'z\n' | cat -n' printed `z').
                // Route the stage through the same parse_cat_argv +
                // cat_format pair the simple-command path (external_cat,
                // rubash#415) uses: one parser, one formatter.
                let (options, operands) = match parse_cat_argv(command) {
                    CatParsed::HelpOrVersion => {
                        // The real binary prints its own --help/--version.
                        return self.execute_external_pipeline_stage(
                            command,
                            input,
                            stdin_inherit,
                            Some(&mut stage_preopened),
                        );
                    }
                    CatParsed::Usage(message) => {
                        return Ok(Some((String::new(), message, 1)));
                    }
                    CatParsed::Options { options, operands } => (options, operands),
                };
                // rubash#3456: committed to the inline arm — probe the prefix.
                if let Some(status) = self.pipeline_prefix_arith_status(command) {
                    return Ok(Some((String::new(), String::new(), status)));
                }
                // Pathname-expand the operands the way
                // execute_simple_command does, or `cat f*` opens the
                // literal name "f*" and reports it as missing (probe
                // 2026-09-09: `printf x | cat f*` printed nothing).
                // parse_cat_argv lends references straight out of
                // command.words, so pointer identity recovers each
                // operand's word index for its quoting metadata.
                let mut file_operands: Vec<String> = Vec::new();
                for word in operands {
                    // GNU cat: a bare `-` operand is stdin at that
                    // position, never a flag.
                    if word.as_str() == "-" {
                        file_operands.push(word.clone());
                        continue;
                    }
                    let word_index = command
                        .words
                        .iter()
                        .position(|candidate| std::ptr::eq(candidate, word))
                        .unwrap_or(0);
                    let value = self.expand_stage_inline_word(command, word_index, word);
                    // \x1d marks a fully quoted word and \x1b a quoted
                    // tilde; both stay literal.
                    if value.starts_with(STORAGE_WORD_PREFIX)
                        || value.starts_with(crate::executor::markers::QUOTED_WORD_PREFIX)
                    {
                        file_operands.push(unguard_pipeline_operand(&value));
                        continue;
                    }
                    // Quoted words (e.g. "*.txt") must not be glob-expanded.
                    let metadata = command.word_metadata.get(word_index);
                    let raw = metadata.map(|metadata| metadata.raw.as_str());
                    if crate::executor::command_prepare::raw_word_suppresses_pathname_expansion(
                        raw, metadata,
                    ) {
                        file_operands.push(unguard_pipeline_operand(&value));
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
                        glob::PathnameExpansion::Matches(matches) => file_operands.extend(matches),
                        glob::PathnameExpansion::NoMatch | glob::PathnameExpansion::Fail(_) => {
                            file_operands.push(unguard_pipeline_operand(&value))
                        }
                    }
                }
                if !file_operands.is_empty() {
                    // GNU cat.c: one filter pass over the concatenation —
                    // the numbering counter and squeeze state carry across
                    // operand boundaries, so `cat -n - f' numbers f's
                    // first line after stdin's (WSL 9.4 probes, rubash#415).
                    let mut stream: Vec<u8> = Vec::new();
                    let mut stderr = String::new();
                    let mut status = 0;
                    // `cat -` consumes the stage's stdin once; later `-`
                    // operands see EOF. Resolved lazily so commands without
                    // a `-` operand never touch the stdin machinery.
                    let mut stdin_remaining: Option<String> = None;
                    for path in file_operands {
                        if path == "-" {
                            if stdin_remaining.is_none() {
                                stdin_remaining = Some(
                                    self.stdin_string_for_command_mut(command)
                                        .unwrap_or_else(|| input.to_string()),
                                );
                            }
                            let text = stdin_remaining.take().unwrap_or_default();
                            stream.extend(
                                crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                                    &text,
                                ),
                            );
                            continue;
                        }
                        // `/dev/stdin`/`/dev/fd/N`/`/proc/self/fd/N`
                        // operands resolve against this stage's fd
                        // endpoints, not the filesystem: fd 0 is the
                        // stage input (same lazy cursor as `-`), higher
                        // fds come from the executor's fd table.
                        if let Some(fd) = crate::executor::dev_fd_operands::dev_operand_fd(&path) {
                            let bytes_opt = if fd == 0 {
                                if stdin_remaining.is_none() {
                                    stdin_remaining = Some(
                                        self.stdin_string_for_command_mut(command)
                                            .unwrap_or_else(|| input.to_string()),
                                    );
                                }
                                Some(
                                    crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                                        &stdin_remaining.take().unwrap_or_default(),
                                    ),
                                )
                            } else {
                                match self.dev_fd_operand_bytes_for_command(command, fd) {
                                    // GNU cat.c: the operand resolves to the
                                    // file fd 1 writes to — report, skip,
                                    // exit 1.
                                    Some(read) if read.stdout_file && !read.bytes.is_empty() => {
                                        stderr.push_str(&format!(
                                            "{}cat: {path}: input file is output file\n",
                                            self.diagnostic_prefix()
                                        ));
                                        status = 1;
                                        None
                                    }
                                    other => other.map(|read| read.bytes),
                                }
                            };
                            match bytes_opt {
                                Some(bytes) => stream.extend(bytes),
                                None => {
                                    stderr.push_str(&format!(
                                        "{}cat: {path}: No such file or directory\n",
                                        self.diagnostic_prefix()
                                    ));
                                    status = 1;
                                }
                            }
                            continue;
                        }
                        // niubash#177: resolve through the operand form so a
                        // virtual-root file operand that exists only under
                        // its `.exe` spelling (`/usr/bin/seq`) opens like the
                        // spawned cat.exe sees it (same exists-first rule as
                        // the argv funnel).
                        let operand_path =
                            self.session_path(crate::executor::path::windows_operand_file_path(
                                shell_path_to_windows(&path, &self.shell_state.env_vars),
                                &self.shell_state.env_vars,
                            ));
                        // rubash#4175: GNU cat.c — the same refusal as
                        // the simple-command serve: a last stage under
                        // an exec-persisted stdout writes to that file,
                        // so an operand naming it is reported and
                        // skipped instead of being read and written
                        // back. A middle stage's fd 1 binds the pipe,
                        // so command_stdout_file_target finds no file
                        // target and nothing fires there.
                        if self.cat_operand_is_output_file(command, &operand_path) {
                            stderr.push_str(&format!(
                                "{}cat: {path}: input file is output file\n",
                                self.diagnostic_prefix()
                            ));
                            status = 1;
                            continue;
                        }
                        match fs::read(operand_path) {
                            Ok(bytes) => stream.extend(bytes),
                            Err(_) => {
                                stderr.push_str(&format!(
                                    "{}cat: {path}: No such file or directory\n",
                                    self.diagnostic_prefix()
                                ));
                                status = 1;
                            }
                        }
                    }
                    let output = crate::executor::substitution_metadata::bytes_to_shell_text(
                        &cat_format(&stream, &options),
                    );
                    return Ok(Some(
                        self.fold_inline_external_dead_pipe("cat", output, stderr, status),
                    ));
                }
                let output = if options.identity() {
                    // Byte-identical passthrough keeps the transport text
                    // as-is (no decode round trip).
                    self.stdin_string_for_command_mut(command)
                        .unwrap_or_else(|| input.to_string())
                } else {
                    // The line filters (numbering, squeeze, $-ends) carry
                    // state across the whole stream, so a formatting
                    // invocation formats the complete stdin (GNU streams;
                    // the in-process emulation buffers — bounded by the
                    // stage input, like every other emulated reader).
                    let text = self
                        .stdin_string_for_command_mut(command)
                        .unwrap_or_else(|| input.to_string());
                    crate::executor::substitution_metadata::bytes_to_shell_text(&cat_format(
                        &crate::executor::substitution_metadata::shell_text_to_raw_bytes(&text),
                        &options,
                    ))
                };
                Ok(Some(self.fold_inline_external_dead_pipe(
                    "cat",
                    output,
                    String::new(),
                    0,
                )))
            }
            Some(PipelineSlot::Sed) => {
                // rubash#2066: same host-flag gate as the cat arm above —
                // with the in-process layer off, the stage runs the real
                // PATH program (and reports 127 when there is none),
                // never the bridge. Without the gate, the inverted
                // recheck below only half-masked the blind spot: a host
                // that turned the layer off still got the bridge on
                // the one shape the recheck cannot see (hash-resolved
                // but missed by the PATH walk).
                if !self.emulated_external_backend_active() {
                    return self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    );
                }
                let args = command.words[1..]
                    .iter()
                    .enumerate()
                    .map(|(offset, word)| self.expand_stage_inline_word(command, offset + 1, word))
                    .collect::<Vec<_>>();
                // GNU has no sed builtin: a bare `sed` resolves through
                // PATH (findcmd.c), so when a sed IS resolvable the
                // internal bridge must not shadow it — a user or test
                // harness sed earlier in PATH is the program GNU would
                // run (rubash#1462). The bridge only serves the
                // no-sed-on-PATH case it was built for.
                if find_user_command("sed", &self.shell_state.env_vars).is_some() {
                    return self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    );
                }
                // rubash#3456: committed to the inline arm — probe the prefix.
                if let Some(status) = self.pipeline_prefix_arith_status(command) {
                    return Ok(Some((String::new(), String::new(), status)));
                }
                if let Some(output) = apply_simple_sed_args(input, &args) {
                    // rubash#2029: the arm transformed the whole payload
                    // copy — report the full consumption so the driver
                    // folds the shared cursor (a stream reader's sed
                    // consumes its whole input).
                    self.pipeline_stdin_consumed.set(Some(input.len()));
                    Ok(Some(self.fold_inline_external_dead_pipe(
                        "sed",
                        output,
                        String::new(),
                        0,
                    )))
                } else {
                    self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    )
                }
            }
            Some(PipelineSlot::Grep) => {
                // The inline fast path handles the flag forms GNU pipelines use
                // most (grep [-cinvq] [--] PATTERN with stdin input only).
                // Anything else -- regex engine flags, file operands, unknown
                // options -- must run the real grep; historically words[1] was
                // treated as the pattern even when it was a flag, so
                // "set | grep -c VTILDE" grepped for the literal "-c" (it
                // matched SHELLOPTS' "interactive-comments") and printed the
                // matching lines instead of a count.
                let args: Vec<String> = command.words[1..]
                    .iter()
                    .enumerate()
                    .map(|(offset, word)| self.expand_stage_inline_word(command, offset + 1, word))
                    .collect();
                let Some(spec) = inline_grep_args(&args) else {
                    return self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    );
                };
                // rubash#3456: committed to the inline arm — probe the prefix.
                if let Some(status) = self.pipeline_prefix_arith_status(command) {
                    return Ok(Some((String::new(), String::new(), status)));
                }
                let mut selected = 0usize;
                let mut line_number = 0usize;
                let mut output = String::new();
                for line in input.split_inclusive('\n') {
                    line_number += 1;
                    let comparable = line.strip_suffix('\n').unwrap_or(line);
                    let haystack = if spec.ignore_case {
                        comparable.to_lowercase()
                    } else {
                        comparable.to_string()
                    };
                    let needle = if spec.ignore_case {
                        spec.pattern.to_lowercase()
                    } else {
                        spec.pattern.to_string()
                    };
                    let hit = simple_grep_pattern_matches(&haystack, &needle) != spec.invert;
                    if !hit {
                        continue;
                    }
                    selected += 1;
                    if spec.quiet || spec.count_mode {
                        continue;
                    }
                    if spec.line_numbers {
                        output.push_str(&line_number.to_string());
                        output.push(':');
                    }
                    output.push_str(line);
                    if !line.ends_with('\n') {
                        output.push('\n');
                    }
                }
                if spec.count_mode {
                    output = format!("{selected}\n");
                }
                // rubash#2029: the arm scanned the whole payload copy —
                // report the full consumption so the driver folds the
                // shared cursor (a stream reader's grep reads to EOF).
                self.pipeline_stdin_consumed.set(Some(input.len()));
                Ok(Some(self.fold_inline_external_dead_pipe(
                    "grep",
                    output,
                    String::new(),
                    i32::from(selected == 0),
                )))
            }
            Some(PipelineSlot::Wc) => {
                let args: Vec<String> = command.words[1..]
                    .iter()
                    .enumerate()
                    .map(|(offset, word)| self.expand_stage_inline_word(command, offset + 1, word))
                    .collect();
                // niubash#383: the stage input is transport text, so carrier
                // bytes such as 0x1B/0x0C travel as U+E000+U+E0xx marker
                // pairs (locale.rs:352). A bare `input.as_bytes().len()` or
                // `input.bytes()` therefore measures the CARRIER encoding,
                // not the payload: `printf '\033' | wc -c` reported 6. Byte
                // and word counts must therefore run over exactly the payload
                // bytes the external wc would receive
                // (`shell_text_to_raw_bytes`, the same boundary its
                // child-stdin write uses). The carrier encoding hides a
                // whitespace byte (0x0C) inside U+E000+U+E0xx, so splitting on
                // transport text counts `printf 'a\014b' | wc -w` as 1 where
                // GNU reports 2, and payload must never be fed to
                // `decode_to_visible_text` (internal-text decoder: a payload
                // control byte such as 0x11 is taken as the CTLESC carrier
                // and consumes the following character, corrupting the byte
                // stream — the output-side asserts that used to catch this
                // were removed by #838, so the corruption is silent). The
                // line-count arm needs no decode:
                // 0x0A is not a carrier byte, so every `\n` is already real.
                // Only the single-flag fast paths are emulated inline; every
                // other invocation (-L, -m, --words, combined flags, file
                // operands) must run the real external `wc`. Returning None
                // here would abort the whole pipeline with the misleading
                // "pipeline command could not execute" diagnostic.
                if args.len() == 1 {
                    // rubash#3456: committed to the inline arm — probe the prefix.
                    if let Some(status) = self.pipeline_prefix_arith_status(command) {
                        return Ok(Some((String::new(), String::new(), status)));
                    }
                    let value = match args[0].as_str() {
                        "-c" => {
                            crate::executor::substitution_metadata::shell_text_to_raw_bytes(input)
                                .len()
                        }
                        "-l" => input.bytes().filter(|byte| *byte == b'\n').count(),
                        "-w" => inline_wc_word_count(input),
                        _ => {
                            return self.execute_external_pipeline_stage(
                                command,
                                input,
                                stdin_inherit,
                                Some(&mut stage_preopened),
                            );
                        }
                    };
                    // rubash#2029: full consumer — report the consumption so
                    // the driver folds the shared cursor to EOF.
                    self.pipeline_stdin_consumed.set(Some(input.len()));
                    return Ok(Some((format!("{value}\n"), String::new(), 0)));
                }
                // Default (no operands) matches GNU wc: lines, words, bytes.
                if args.is_empty() {
                    // rubash#3456: committed to the inline arm — probe the prefix.
                    if let Some(status) = self.pipeline_prefix_arith_status(command) {
                        return Ok(Some((String::new(), String::new(), status)));
                    }
                    let lines = input.bytes().filter(|byte| *byte == b'\n').count();
                    let words = inline_wc_word_count(input);
                    let bytes =
                        crate::executor::substitution_metadata::shell_text_to_raw_bytes(input)
                            .len();
                    // rubash#2029: full consumer — same fold report.
                    self.pipeline_stdin_consumed.set(Some(input.len()));
                    return Ok(Some((
                        format!("{lines:>7} {words:>7} {bytes:>7}\n"),
                        String::new(),
                        0,
                    )));
                }
                self.execute_external_pipeline_stage(
                    command,
                    input,
                    stdin_inherit,
                    Some(&mut stage_preopened),
                )
            }
            Some(PipelineSlot::Tr) => {
                let args = command.words[1..]
                    .iter()
                    .enumerate()
                    .map(|(offset, word)| {
                        unguard_pipeline_operand(&self.expand_stage_inline_word(
                            command,
                            offset + 1,
                            word,
                        ))
                    })
                    .collect::<Vec<_>>();
                // Options (-d/-s/-c/-t/--) are NOT sets: `tr -d b` would be read as
                // SET1="-d" by the translate fast path — input without '-'
                // or 'd' then passes through unchanged, rc=0, silent
                // (niubash#166). GNU coreutils tr owns option parsing; only
                // plain two-set operands may take the fast path. A bare `-`
                // of length 1 is a literal 1-char set (`tr " " "-"`), not an
                // option cluster.
                if args.iter().any(|arg| arg.starts_with('-') && arg.len() > 1) {
                    self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    )
                } else if args.len() == 2 && matches!(args[0].as_str(), "\\n" | "\n") {
                    if let Some(target_set) =
                        inline_expand_tr_set(&args[1]).filter(|set| set.len() == 1)
                    {
                        // rubash#3456: committed to the inline arm — probe the prefix.
                        if let Some(status) = self.pipeline_prefix_arith_status(command) {
                            return Ok(Some((String::new(), String::new(), status)));
                        }
                        // rubash#2029: full consumer — fold report (see wc).
                        self.pipeline_stdin_consumed.set(Some(input.len()));
                        let mut buf = [0u8; 4];
                        let replacement = target_set[0].encode_utf8(&mut buf);
                        Ok(Some(self.fold_inline_external_dead_pipe(
                            "tr",
                            input.replace('\n', replacement),
                            String::new(),
                            0,
                        )))
                    } else {
                        // rubash#4524: SET2 has escapes, multiple chars, classes, or is
                        // empty — defer to the real external `tr`.
                        self.execute_external_pipeline_stage(
                            command,
                            input,
                            stdin_inherit,
                            Some(&mut stage_preopened),
                        )
                    }
                } else if args.len() == 2
                    && inline_expand_tr_set(&args[0]).is_some()
                    && inline_expand_tr_set(&args[1]).is_some()
                {
                    // rubash#3456: committed to the inline arm — probe the prefix.
                    if let Some(status) = self.pipeline_prefix_arith_status(command) {
                        return Ok(Some((String::new(), String::new(), status)));
                    }
                    // rubash#2029: full consumer — fold report (see wc).
                    self.pipeline_stdin_consumed.set(Some(input.len()));
                    Ok(Some(self.fold_inline_external_dead_pipe(
                        "tr",
                        translate_tr(input, &args[0], &args[1]),
                        String::new(),
                        0,
                    )))
                } else {
                    // Specs the inline fast path cannot represent (POSIX
                    // classes it does not know, `[x*n]` repeats, escapes)
                    // must run the real external `tr`; silently returning the
                    // input unchanged is never acceptable.
                    self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    )
                }
            }
            // #800A: the same inline stand-in the simple-command path uses
            // (external_file_builtins::external_tput). The harvest assets'
            // `$(tput …)` bodies are single-command pipelines, so without
            // this arm the stage spawner paid the full child spawn per call
            // (~17ms host, ~300ms on the harvest runner). Admission stays
            // the byte-exact whitelist; anything else falls through to the
            // real binary exactly as before.
            #[cfg(windows)]
            Some(PipelineSlot::Tput) => {
                // rubash#2066: same host-flag gate as the cat/sed arms —
                // the simple-command tput face sits behind the flag in
                // handle_external_file_builtins, so the stage arm must
                // not answer when the host turned the layer off.
                if !self.emulated_external_backend_active() {
                    return self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    );
                }
                // Stage argv is pre-expansion here (the arms expand their
                // own arguments), so resolve against the expanded operands
                // — a non-admitted expansion falls through below.
                let args = self.expand_pipeline_stage_arg_words(command, 1);
                let mut probe = command.clone();
                probe.words = vec![command.words[0].clone()];
                probe.words.extend(args);
                if let Some(outcome) = self.admitted_tput_outcome(&probe) {
                    self.record_tput_resolution(&probe);
                    let (output, status) = match outcome {
                        crate::executor::tput_emulation::TputOutcome::Bytes(bytes) => {
                            (bytes.into_owned(), 0)
                        }
                        // ncurses: an absent capability prints nothing,
                        // exits 1 (verified `TERM=vt100 tput setaf 1`).
                        crate::executor::tput_emulation::TputOutcome::Absent => (String::new(), 1),
                    };
                    Ok(Some((output, String::new(), status)))
                } else {
                    self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    )
                }
            }
            // Unclaimed names — and, off Windows, the Tput slot (its
            // arm is cfg(windows): the whitelist exists to dodge the
            // Windows spawn floor) — take the historical fallback:
            // function stage, builtin stage, external stage.
            _ => {
                if let Some(output) =
                    self.execute_function_pipeline_stage(command, input, live_stdin)?
                {
                    Ok(Some(output))
                } else {
                    if let Some(output) = self.execute_builtin_pipeline_stage(
                        command,
                        input,
                        streaming_stdin,
                        live_stdin,
                    )? {
                        Ok(Some(output))
                    } else {
                        self.execute_external_pipeline_stage(
                            command,
                            input,
                            stdin_inherit,
                            Some(&mut stage_preopened),
                        )
                    }
                }
            }
        }
    }
}
