use super::*;

impl Executor {
    pub(in crate::executor) fn run_ast_command_substitution_with_context(
        &mut self,
        source: &str,
        context: SubstitutionQuoteContext,
        // The untrimmed extracted body, carried only for the
        // body-error report (rubash#2785).
        body_text: &str,
    ) -> Option<SubstitutionOutput> {
        if command_substitution_contains_heredoc(source) {
            return None;
        }

        // Keep GNU's in-place line counter: the body was extracted from the
        // current word, so body diagnostics must report the original script
        // line instead of restarting at 1.
        let body_start_line = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .and_then(|line| line.parse::<usize>().ok())
            .filter(|line| *line > 0)
            .unwrap_or(1);
        let (alias_spliced, comsub_marks, nested_comsubs) =
            self.comsub_body_alias_splice_extracted_marked(source);
        // GNU's parse_and_execute reads the backtick body as a LINE — the
        // body is newline-terminated at its parse (subst.c string_locale),
        // so a 1-line unterminated `case x in` body reports its EOF on the
        // NEXT line (`command substitution: line 2: ... on line 1`, issue
        // #515). A `$(` body keeps the verbatim text (the outer parse owns
        // its EOF shape). The terminator is withheld when the body ends
        // with an active backslash: it would be quoted into a line
        // continuation instead of terminating (see
        // backtick_body_ends_with_active_backslash in
        // command_substitution.rs).
        let newline_terminated;
        let source: &str = if self.backtick_body_diagnostic.get()
            && !alias_spliced.ends_with('\n')
            && !super::command_substitution::backtick_body_ends_with_active_backslash(
                &alias_spliced,
            ) {
            newline_terminated = format!("{alias_spliced}\n");
            &newline_terminated
        } else {
            &alias_spliced
        };
        let tokens = crate::lexer::tokenize_comsub_body_marked(
            source,
            self.posix_mode_enabled(),
            body_start_line,
            true,
            &comsub_marks,
        );
        // GNU parses the body as its own input (subst.c parse_and_execute)
        // and echoes the offending line verbatim (parse.y print_offending_line
        // over the body's shell_input_line) — thread the body text so the
        // near guard slices it instead of joining tokens (`( 1 + 2)x', not
        // `( 1 + 2 ) x', rubash#2677). Tokens are seeded at body_start_line,
        // so the offset maps them back to lines of the body text.
        let mut commands = crate::parser::parse_with_options(
            &tokens,
            crate::parser::ParseLoopOptions {
                source_text: Some(source.into()),
                source_line_offset: body_start_line - 1,
                ..crate::parser::ParseLoopOptions::default()
            },
        );
        super::command_substitution::normalize_comsub_body_statement_lines(&mut commands, &tokens);
        // rubash#2751: the same body screen the typed route runs —
        // a parse-errored body executes nothing and reports once, in
        // the child shape; executing it here would run the body's
        // early commands and re-report through the execute arms
        // under the enclosing script's prefix, with the enclosing
        // command's escalation printing a second line.
        if self.report_comsub_body_error_if_any(&commands.commands, Some(body_text)) {
            return Some(SubstitutionOutput::readback(Vec::new(), 2, context));
        }
        if !command_substitution_needs_ast_execution(&commands.commands) {
            return None;
        }

        // subst.c:7143 command_substitute / execute_cmd.c:1576
        // execute_in_subshell: the body runs in a forked child, so NO shell
        // state — variables, functions, aliases, positional params, the job
        // registry (`$( sleep 5 & )` jobs stay invisible to the parent),
        // coproc names, scopes, RNG, or expansion-error latches — may leak
        // back. The typed ShellState clone is the whole boundary (the cwd
        // rides it since G-02); process resources (OS env, exit code,
        // captures) are handled separately below.
        let saved_state = self.shell_state.save_for_in_place_child();
        // The forked child owns its descriptor table: `exec 2>/dev/null`
        // inside the body (modernish fatal.sh line 37) must not silence the
        // parent's stderr or xtrace after the substitution returns. The
        // flat `( )` region (ast_exec.rs) uses the same clone/restore
        // boundary; GNU has it for free from fork() (subst.c:7143
        // command_substitute -> the child's do_redirections die with the
        // child).
        let saved_fd_table = self.fd_table.saved_table();
        // rubash#5122: `exit_trap_ran` lives on Executor (not ShellState), so
        // mirror subshell/mod.rs and bracket it across the in-place comsub
        // boundary: a child's EXIT trap must not leave `exit_trap_ran = true`
        // on the parent executor (suppressing later `$(f2)` or the caller's
        // own EXIT trap), while inheriting `true` when already inside an outer
        // EXIT trap matches GNU bash's `running_trap` inheritance.
        let saved_exit_trap_ran = self.exit_trap_ran.get();
        // The body is fresh parser input whose alias expansion GNU applies
        // at its read (subst.c:7143 parse_and_execute); it already ran at
        // stream level in comsub_body_alias_splice above, so mark the inner
        // execution streamed — saved_state rolls the marker back below.
        self.mark_alias_streamed();
        if !nested_comsubs.is_empty() {
            self.shell_state
                .record_comsub_alias_newlines(nested_comsubs);
        }
        self.shell_state
            .subshell_depth
            .set(saved_state.subshell_depth.get() + 1);
        // rubash#1115: the substitution child reseeds RANDOM
        // (variables.c:1418-1423 get_random_number); saved_state keeps
        // the parent's sequence for the restore.
        self.shell_state.random_state.reseed_fresh();
        self.shell_state.in_command_substitution.set(true);

        let saved_capture = self.stdout_capture.take();
        self.stdout_capture = Some(Vec::new());
        // GNU subst.c:7306-7313 command_substitute: the substitution
        // child's stdout is the capture pipe, never the caller's fd 1 —
        // dup2(fildes[1], 1) replaces whatever binding the parent carried,
        // so an enclosing function-call/group redirect (`f >/dev/null`,
        // `for ...; do ...; done > summary`) must not route the body's
        // writes to the outer target while the capture reads empty
        // (rubash#362: direnv path_add's `path=$(IFS=:; echo "${a[*]}")`
        // under `layout go >/dev/null` exported an EMPTY PATH). This body
        // runs in place on the caller's executor, so the same fd-1 rebind
        // the subshell path (command_list_substitution_output_typed) and
        // the function shortcut (rubash#161) apply must be bracketed here
        // too: saved_fd_table (cloned above) restores the caller's binding
        // afterwards, and body-level redirects rebind fd 1 on this table
        // for their own duration. fd 2 stays inherited — `$()` does not
        // capture stderr (GNU subst.c:7149).
        self.fd_table.entries.insert(
            1,
            crate::executor::fd_table::FdEntry {
                read: None,
                write: Some(FdWriteEndpoint::Stdout),
                closed: false,
                dynamic: false,
            },
        );
        // rubash#4530: clear any inherited fd 1 stdout_alias_generation (e.g.
        // from `exec >&3`) so builtin writes inside `$(cmd1; cmd2)` go to this
        // capture instead of bypassing it to the terminal. `saved_fd_table`
        // restores the caller's map afterwards.
        self.fd_table.stdout_alias_generation.remove(&1);
        // GNU trap.c reset_or_restore_signal_handlers (~1480): the forked
        // command-substitution child resets every inherited non-ignored
        // trap, so a parent trap cannot fire inside the substitution. The
        // in-place body below runs on this executor, but the wholesale
        // state restore at the end rolls the parent's trap table back.
        // The ERR trap is the errtrace exception (rubash#1133): under
        // `set -E` it stays live in the child, like the `( )` path.
        let termsig_scope = self.begin_inplace_comsub_termsig_scope();
        crate::builtins::trap::reset_for_subshell_child(&mut self.shell_state.env_vars);
        // Bash runs command substitution in a subshell where the -e option
        // is turned off at child entry: `$(false; echo ok)` prints ok
        // because the inner `false` does not abort the substitution
        // (set-e.tests "command subst should not inherit -e"); only the
        // substitution's final status (echo's 0) propagates to the outer
        // assignment, which then checks -e. POSIX mode (and the
        // inherit_errexit shopt it enables) is the exception:
        // `set -o posix; z=$(false;echo posix)` exits (set-e1.sub), so the
        // adjustments below are skipped there and errexit stays active.
        let posix_mode = self
            .shell_state
            .env_vars
            .get("__RUBASH_POSIX_MODE")
            .map(String::as_str)
            == Some("1");
        let inherit_errexit =
            crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "inherit_errexit");
        // GNU subst.c:7356-7362 command_substitute child: without
        // inherit_errexit (POSIX mode enables it) the child runs
        // `builtin_ignoring_errexit = 0; change_flag ('e', FLAG_OFF);
        // set_shellopts();` — it clears the -e OPTION itself, so `${-}` and
        // `$SHELLOPTS` inside the body show no errexit and an explicit
        // `set -e` inside the body re-enables it (set-e.tests
        // `x=$(set -e; false; echo bad)` prints nothing). This body runs
        // in place on the caller's executor, so the adjustments are
        // bracketed: restore_flat_subshell rolls the env pair back from
        // saved_state, and the caller's suppression counter (the
        // `builtin_ignoring_errexit` counterpart) is restored after the
        // capture, alongside the fd/exit-code restores.
        let saved_suppress_errexit = self.suppress_errexit;
        if !posix_mode && !inherit_errexit {
            self.suppress_errexit = 0;
            crate::builtins::set::set_shell_option(
                &mut self.shell_state.env_vars,
                "errexit",
                false,
            );
        }
        // Direct-stdout builtins inside the body consult the thread-local
        // capture, which belongs to an enclosing pipeline stage when this
        // substitution runs inside one; give the body its own capture.
        // GNU subst.c:7340-7341: the child ends with `rc = run_exit_trap ();
        // exit (rc);` — an EXIT trap the body installed (directly, or
        // indirectly through eval, a function, or a sourced file —
        // modernish fatal.sh via `command . "$MSH_AUX/fatal.sh"`,
        // rubash#252) runs HERE, its stdout joining the capture, and its
        // status becoming the substitution's status. It must run before
        // restore_flat_subshell, which is the in-place fork boundary that
        // discards the child's trap table.
        // errpath2 (#1541/#1542): this body runs in place on the caller's
        // executor, but GNU runs it in the forked substitution child
        // (subst.c:7143 command_substitute), whose frame folds DISCARD-class
        // statuses (evalstring.c:423-426 catch) and whose expansion-error
        // latches die with the child — this fn's own boundary comment above
        // already promises latch isolation, and the ShellState clone does
        // not cover the Executor-side latch cells. Carry the same
        // __RUBASH_COMSUB_BODY frame mark the forked-child path inserts for
        // the body's duration (restore_flat_subshell rolls the env back),
        // and bracket the discard latches explicitly.
        let saved_discard_latches = self.snapshot_discard_latches();
        self.shell_state
            .env_vars
            .insert("__RUBASH_COMSUB_BODY".to_string(), "1".to_string());
        let mut trap_status: Option<i32> = None;
        // rubash#3932: the body's single plain command takes GNU's
        // fork-suppression mark (evalstring.c:532 should_suppress_fork in
        // the forked comsub child) and exports live-1 (execute_cmd.c
        // 5816-5817). Redirects block (the comsub face passes
        // subshell==0 to should_optimize_fork); the trap gate is
        // re-checked at the spawn seam against this child's reset table.
        self.nofork_spawn_face_allows_redirects.set(false);
        self.nofork_spawn_body_walk_pending.set(true);
        self.nofork_spawn_body_candidate_pending.set(
            crate::executor::Executor::nofork_spawn_body_tail_ok(&commands.commands, false),
        );
        let (thread_captured, result) = crate::executor::shell_options::capture_stdout(|| {
            // GNU subst.c:7413 parse_and_execute ("command substitution") →
            // evalstring.c:348 indirection_level++: the body's traces render
            // one PS4 level deeper (rubash#254).
            self.with_xtrace_indirection(|executor| {
                // The GNU child adjustments (marker removed, option off,
                // counter reset) were applied above; the body itself — and
                // an explicit `set -e` inside it — decides errexit from the
                // live env, exactly like the forked child (flags.c:261-263
                // recompute exit_immediately_on_error from errexit_flag).
                let result = executor.execute_ast(&commands);
                let body_status = match &result {
                    Ok(()) => executor.exit_code,
                    Err(ExecuteError::Return(status))
                    | Err(ExecuteError::ExitCode(status))
                    | Err(ExecuteError::ExpansionFailure(status)) => *status,
                    Err(_) => 1,
                };
                // rubash#1541: a no_args DISCARD raised inside this
                // in-place body folds at the body's parse_and_execute
                // catch (builtins/evalstring.c:423-426) to
                // EXECUTION_FAILURE, and the EXIT trap below runs on
                // the CAUGHT status (subst.c:7340-7341). The walk's own
                // tail conversion cannot see this case: it is gated on
                // the reader-top frame, and this body runs nested
                // inside the caller's walk on the shared executor. A
                // too-many pending that survives to here was raised by
                // the body and never consumed (a loop abandon leaves
                // it armed past the loop's end).
                let body_status = if executor.evalerror_exit_toomany_pending.get() {
                    1
                } else if body_status == 2 && executor.command_expansion_failed.get() {
                    // rubash#1563: the same catch folds the param-assign
                    // DISCARD class (`${var:=word}` against a readonly
                    // target, subst.c's EX_BADUSAGE preset): the body's
                    // last command died on the failed bind
                    // (command_expansion_failed is reset per command, so
                    // it names that command's class), and the catch the
                    // DISCARD lands on is this body's parse_and_execute
                    // frame. A plain status-2 command (exit 2, a failing
                    // test) carries no expansion failure and keeps 2.
                    1
                } else {
                    body_status
                };
                if let Ok(exit_status) = executor.run_exit_trap_for_status(body_status) {
                    trap_status = Some(exit_status);
                }
                result
            })
        });
        let mut output = self.stdout_capture.take().unwrap_or_default();
        output.extend_from_slice(&thread_captured);
        self.stdout_capture = saved_capture;

        let status = match result {
            Ok(()) => trap_status.unwrap_or(self.exit_code),
            Err(ExecuteError::Return(status)) => trap_status.unwrap_or(status),
            Err(ExecuteError::ExitCode(status)) | Err(ExecuteError::ExpansionFailure(status)) => {
                trap_status.unwrap_or(status)
            }
            Err(_) => trap_status.unwrap_or(1),
        };

        // GNU parse.y: a syntax error inside the substitution body is a
        // read-time failure of the ENCLOSING command — after this command
        // finishes, the reader stops (`$( esac ; ...)` in a case pattern:
        // the `*)` arm still prints `ok 2`, `echo we should not see this`
        // never runs). The body ran in place, so its parse_error latch is
        // already ours — propagate it to the abort flag the commands loop checks.
        if self.parse_error_occurred {
            self.latch_command_substitution_parse_error();
        }

        self.restore_flat_subshell(saved_state);
        self.restore_discard_latches(&saved_discard_latches);
        self.end_inplace_comsub_termsig_scope(termsig_scope);
        self.exit_trap_ran.set(saved_exit_trap_ran);
        self.fd_table = saved_fd_table;
        // rubash#846: the substitution body ran in a fork-equivalent child
        // frame (GNU subst.c:7143 command_substitute has no :1831-style
        // invert step), so an inner compound's own redirect failure arrives
        // here as plain status — never flipped. Discard the mark; the
        // parent judges the enclosing command by status only.
        self.compound_redirect_failed.set(false);
        // rubash#485: GNU subst.c command_substitute reaps the substitution
        // child in the parent and its exit status becomes the shell's
        // last_command_exit_value BEFORE the enclosing command runs, so a
        // later `$?` on the same command line (word list, later assignment
        // RHS on the same simple command) sees the substitution's status:
        // `echo "$(exit 3)" $?` -> " 3", and a SUCCESSFUL substitution
        // clobbers it just the same (`false; echo "$(true) $?"` -> " 0").
        // The enclosing command's own status then overwrites it when it runs.
        self.exit_code = status;
        self.suppress_errexit = saved_suppress_errexit;
        self.last_command_substitution_status.set(Some(status));

        Some(SubstitutionOutput::readback(output, status, context))
    }

    pub(in crate::executor) fn run_function_command_substitution(
        &mut self,
        words: &[String],
    ) -> Option<String> {
        let name = words.first()?;
        if !self.shell_state.functions.contains_key(name) {
            return None;
        }
        // A function call is only a shortcut when the substitution body is a
        // single simple command. GNU subst.c parses the body into a command
        // list first: `$(f a b | wc -l)` must pipe f's output through wc,
        // not run f with `| wc -l` in its positional params (issue #70).
        if command_substitution_words_have_operators(words) {
            return None;
        }

        let args = words[1..]
            .iter()
            .flat_map(|word| self.expand_command_substitution_arg_values(word))
            .collect::<Vec<_>>();
        let mut call = CommandNode::new();
        call.words = words.to_vec();

        // `$(f)` runs the function inside the substitution's subshell — a
        // forked child in GNU — so variable/scope/job mutations of the call
        // die with the substitution. Whole-state clone, not a field list.
        let saved_state = self.shell_state.save_for_in_place_child();
        // GNU subst.c:7143 command_substitute forks a child whose
        // execute_in_subshell frame carries the parent's subshell level + 1
        // (execute_cmd.c:1576). The in-place call must carry that level too:
        // without it the shared-process boundary poll treats the body as the
        // parent shell and can consume a signal that belongs to the comsub
        // conduit before the foreground wait records it.
        self.shell_state
            .subshell_depth
            .set(saved_state.subshell_depth.get() + 1);
        self.shell_state.in_command_substitution.set(true);
        // rubash#1115: the substitution child reseeds RANDOM
        // (variables.c:1418-1423 get_random_number); saved_state keeps
        // the parent's sequence for restore_flat_subshell.
        self.shell_state.random_state.reseed_fresh();
        let saved_capture = self.stdout_capture.take();
        self.stdout_capture = Some(Vec::new());
        // GNU subst.c:7306-7313 command_substitute: the substitution child's
        // stdout is the capture pipe, never the caller's fd 1 — dup2
        // (fildes[1], 1) replaces whatever binding the parent carried. This
        // shortcut runs the function on the caller's own executor, so the
        // same replacement must be bracketed around the call (identical to
        // the fd-1 rebind in command_list_substitution_output_typed,
        // niubash shell-quirks Q16). Without it, an enclosing `exec > f` /
        // `source f > f` fd-1 file binding routes the function's stdout to
        // the outer file while the capture reads an empty pipe (rubash#161:
        // bash-it alias reload empty, nvm `nvm ls` missing default aliases).
        // fd 2 stays inherited — `$()` does not capture stderr (GNU
        // subst.c:7149) — but a forked child's descriptor changes all die
        // with the child, so snapshot the whole table here: an
        // `exec 2>/dev/null` inside the function must not silence the
        // caller's stderr after the substitution returns.
        let saved_fd_table = self.fd_table.saved_table();
        // rubash#5122: bracket Executor-side `exit_trap_ran` across the
        // in-place `$(f)` child boundary (same contract as the AST fast path
        // above and subshell/mod.rs) so `$(f1)`'s EXIT trap does not suppress
        // a subsequent `$(f2)` or the caller's own EXIT trap.
        let saved_exit_trap_ran = self.exit_trap_ran.get();
        let _saved_fd1 = self.fd_table.entries.insert(
            1,
            crate::executor::fd_table::FdEntry {
                read: None,
                write: Some(FdWriteEndpoint::Stdout),
                closed: false,
                dynamic: false,
            },
        );
        // The fresh fd 1 is the LIVE alias of this capture, exactly like the
        // subshell rebind in command_list_substitution_output_typed
        // (command_substitution.rs). An alias-generation record left on fd 1
        // by an enclosing `1>&N` dup (fd_table dup_output propagates the
        // source's record onto fd 1) reroutes the function body's stdout
        // writes to that snapshot's capture generation instead of the
        // substitution's own buffer — the #335 residue: inside nvm's
        // `{ provided="$(nvm_rc_version 3>&1 1>&4)"; } 4>&1` every nested
        // `$(func)` fast-path capture leaked one level up and read back
        // empty. GNU subst.c:7306-7313 command_substitute dup2's the pipe
        // onto fd 1: the child's fd 1 is a NEW open file description and
        // inherits none of the parent fd 1's dup2 aliases.
        self.fd_table.stdout_alias_generation.remove(&1);
        // GNU subst.c:7356-7362 command_substitute child (this shortcut is
        // the `$(f)` instance of that child): without inherit_errexit (POSIX
        // mode enables it) the child resets builtin_ignoring_errexit and
        // turns the -e OPTION itself off — change_flag('e', FLAG_OFF)
        // clears errexit_flag (flags.c:171), exit_immediately_on_error
        // follows (flags.c:261-263), and set_shellopts() re-renders. The
        // function body therefore runs to completion under a parent
        // `set -e` (`set -e; f() { false; echo inner; }; echo $(f)` captures
        // `inner`), and an explicit `set -e` inside the body re-enables it.
        // The in-place call is bracketed: restore_flat_subshell rolls the
        // env pair back from saved_state and the caller's suppression
        // counter is restored after the capture.
        let posix_mode = self.posix_mode_enabled();
        let inherit_errexit =
            crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "inherit_errexit");
        let saved_suppress_errexit = self.suppress_errexit;
        if !posix_mode && !inherit_errexit {
            self.suppress_errexit = 0;
            crate::builtins::set::set_shell_option(
                &mut self.shell_state.env_vars,
                "errexit",
                false,
            );
        }
        // Direct-stdout builtins inside the function consult the thread-local
        // capture, which belongs to an enclosing pipeline stage when this
        // substitution runs inside one; give the call its own capture.
        // GNU trap.c reset_or_restore_signal_handlers (~1480): the forked
        // command-substitution child resets every inherited non-ignored
        // trap, so a parent trap cannot fire inside the substitution. The
        // in-place call runs on this executor, but the wholesale state
        // restore at the end rolls the parent's trap table back.
        let termsig_scope = self.begin_inplace_comsub_termsig_scope();
        crate::builtins::trap::reset_for_subshell(&mut self.shell_state.env_vars);
        // errpath2 (#1541/#1542): this body runs in place on the caller's
        // executor, but GNU runs it in the forked substitution child
        // (subst.c:7143 command_substitute), whose frame folds DISCARD-class
        // statuses (evalstring.c:423-426 catch) and whose expansion-error
        // latches die with the child — this fn's own boundary comment above
        // already promises latch isolation, and the ShellState clone does
        // not cover the Executor-side latch cells. Carry the same
        // __RUBASH_COMSUB_BODY frame mark the forked-child path inserts for
        // the body's duration (restore_flat_subshell rolls the env back),
        // and bracket the discard latches explicitly.
        let saved_discard_latches = self.snapshot_discard_latches();
        self.shell_state
            .env_vars
            .insert("__RUBASH_COMSUB_BODY".to_string(), "1".to_string());
        let (thread_captured, result) = crate::executor::shell_options::capture_stdout(|| {
            // GNU runs `$(f)` through command_substitute → parse_and_execute
            // → evalstring, whose reader bumps indirection_level
            // (builtins/evalstring.c:348), so the whole substitution — the
            // invocation head line and the body's traces alike — renders one
            // PS4 level deeper (`++ f`, `++ echo ...`). execute_cmd.c:4649
            // still prints the head before the function dispatch (issue
            // #247); the fast path bypasses execute_materialized_command, so
            // trace the head here from the (provably trivial) words.
            self.with_xtrace_indirection(|executor| {
                if executor.xtrace_enabled() {
                    let prefix = executor.xtrace_prefix();
                    let mut trace = Vec::new();
                    for line in executor.xtrace_command_lines(&call) {
                        writeln!(trace, "{prefix}{line}").ok();
                    }
                    executor.xtrace_write(&trace);
                }
                executor.execute_function(name, &args, &call)
            })
        });
        // GNU subst.c:7340-7341: the child ends with `rc = run_exit_trap ();
        // exit (rc);` — an EXIT trap the function installed runs HERE, its
        // stdout joining the capture and its status becoming the
        // substitution's status (rubash#1104: `x=$(f)` with `trap ... EXIT`
        // inside f captures the trap output). It must run before
        // restore_flat_subshell, the in-place fork boundary that discards
        // the child's trap table — the same shape as the AST substitution
        // tail above. A bare `return` from the EXIT action cannot re-fire
        // anything (no function frame is exiting here); absorb it into the
        // status like the body-result arms do.
        let body_status = match &result {
            Ok(()) => self.exit_code,
            Err(ExecuteError::Return(status))
            | Err(ExecuteError::ExitCode(status))
            | Err(ExecuteError::ExpansionFailure(status)) => *status,
            Err(_) => 1,
        };
        // rubash#1541: same parse_and_execute catch fold as the AST
        // substitution above — the trap below runs on the caught status.
        // rubash#1563: the param-assign DISCARD class folds there too
        // (see the AST substitution tail for the discriminator).
        let body_status = if self.evalerror_exit_toomany_pending.get()
            || (body_status == 2 && self.command_expansion_failed.get())
        {
            1
        } else {
            body_status
        };
        let mut trap_status: Option<i32> = None;
        let (trap_thread_captured, _) = crate::executor::shell_options::capture_stdout(|| {
            if let Ok(exit_status) = self.run_exit_trap_for_status(body_status) {
                trap_status = Some(exit_status);
            }
        });
        let mut output = self.stdout_capture.take().unwrap_or_default();
        output.extend_from_slice(&thread_captured);
        output.extend_from_slice(&trap_thread_captured);
        self.stdout_capture = saved_capture;
        let status = match result {
            Ok(()) => trap_status.unwrap_or(self.exit_code),
            Err(ExecuteError::Return(status)) => trap_status.unwrap_or(status),
            Err(ExecuteError::ExitCode(status)) | Err(ExecuteError::ExpansionFailure(status)) => {
                trap_status.unwrap_or(status)
            }
            Err(_) => trap_status.unwrap_or(1),
        };
        self.restore_flat_subshell(saved_state);
        self.restore_discard_latches(&saved_discard_latches);
        self.end_inplace_comsub_termsig_scope(termsig_scope);
        self.exit_trap_ran.set(saved_exit_trap_ran);
        // rubash#5094: restore the caller's descriptor table AFTER the EXIT
        // trap finishes (matching the AST substitution tail above) so that
        // (a) descriptors opened in the function body remain live while its
        // EXIT trap runs, and (b) `exec` redirections performed by the EXIT
        // trap do not leak into the caller after `$(f)` returns.
        self.fd_table = saved_fd_table;
        // Same rubash#485 reap contract as the AST substitution tail above:
        // the substitution's status is the executor's $? the moment the
        // child is reaped, before the enclosing command runs.
        self.exit_code = status;
        self.suppress_errexit = saved_suppress_errexit;
        self.last_command_substitution_status.set(Some(status));

        Some(
            bytes_to_shell_text(&output)
                .trim_capture_terminator()
                .to_string(),
        )
    }

    fn begin_inplace_comsub_termsig_scope(
        &mut self,
    ) -> (Option<i32>, Option<i32>, Option<i32>, bool, bool) {
        let saved_termsig_death = self.termsig_death_pending.take();
        let saved_termsig_trap_status = self.termsig_death_trap_status.take();
        let saved_comsub_termsig = self.comsub_termsig_pending.replace(None);
        let saved_comsub_drain_permit = self.comsub_drain_permit.replace(true);
        let saved_comsub_parent_exit_armed = self.comsub_parent_exit_armed.replace(
            self.comsub_parent_exit_armed.get()
                || crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, "EXIT")
                    .is_some(),
        );
        (
            saved_termsig_death,
            saved_termsig_trap_status,
            saved_comsub_termsig,
            saved_comsub_drain_permit,
            saved_comsub_parent_exit_armed,
        )
    }

    fn end_inplace_comsub_termsig_scope(
        &mut self,
        (
            saved_termsig_death,
            saved_termsig_trap_status,
            saved_comsub_termsig,
            saved_comsub_drain_permit,
            saved_comsub_parent_exit_armed,
        ): (Option<i32>, Option<i32>, Option<i32>, bool, bool),
    ) {
        self.comsub_drain_permit.set(saved_comsub_drain_permit);
        self.comsub_parent_exit_armed
            .set(saved_comsub_parent_exit_armed);
        let child_termsig = self
            .comsub_termsig_pending
            .replace(saved_comsub_termsig)
            .or_else(|| self.termsig_death_pending.take());
        self.termsig_death_pending = saved_termsig_death;
        self.termsig_death_trap_status = saved_termsig_trap_status;
        if let Some(sig) = child_termsig {
            self.handoff_comsub_termsig_to_parent(sig);
        }
    }
}
