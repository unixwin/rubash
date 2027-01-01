use super::*;

impl Executor {
    pub(in crate::executor) fn execute_builtin_direct_command(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        let args = &cmd.words[1..];
        // Stage-2 ④ Phase 2: the option scan is the (table row +
        // `BuiltinOpt` + `Diag`) triple. GNU builtins/builtin.def:
        // `no_options()` (empty option string) with the leading
        // `--help` mapped to CASE_HELPOPT by internal_getopt
        // (rubash#1229); a bare `--` ends option parsing and is
        // skipped, so `builtin -- CMD` runs CMD (rubash#1376) and —
        // critically — a word AFTER `--` is a NAME, never an option:
        // `builtin -- --help` is `builtin: --help: not a shell
        // builtin`, rc 1 (rubash#2939), not an invalid-option error.
        // `BuiltinOpt` on the row's empty spec produces exactly that
        // shape: `--help` in option position → Help, `--` → End with
        // the rest as operands, `-x` → InvalidOpt, `--badflag` →
        // InvalidOpt("--") (bashgetopt.c:99, rubash#1259).
        // Fast option-prefix classification for `builtin` (spec `""`):
        // only an operand starting with `-` other than bare `-` or `--`
        // can trigger `--help` or an invalid-option diagnostic.
        let consumed = match args.first().map(String::as_str) {
            None | Some("-") => 1usize,
            Some("--") => 2usize,
            Some(first) if !first.starts_with('-') => 1usize,
            Some(_) => {
                let Some(row) = super::builtin_table::builtin_table_row("builtin") else {
                    self.exit_code = 1;
                    return Ok(());
                };
                let mut stdout = Vec::new();
                let mut stderr = Vec::new();
                let mut diag = super::builtin_diag::Diag::new(row, &mut stderr);
                let (help, remaining_len) = {
                    let mut opt = super::builtin_opt::BuiltinOpt::new(row, args, &mut diag, false);
                    let mut help = false;
                    match opt.next() {
                        super::builtin_opt::OptEvent::Help => {
                            help = true;
                        }
                        super::builtin_opt::OptEvent::End => {}
                        // The row's spec is `""`: no option character
                        // (and no argument-taking option) can ever arrive.
                        super::builtin_opt::OptEvent::Opt(_)
                        | super::builtin_opt::OptEvent::OptArg(_, _) => {
                            unreachable!("builtin spec is \"\"")
                        }
                    }
                    (help, opt.operands().len())
                };
                if help {
                    crate::builtins::help::print_builtin_help(row.name, &mut stdout)?;
                    // The scan records nothing on the help path, but flush
                    // anyway: a `Diag` dropped with pending diagnostics
                    // loses them, and the cost here is one `is_empty`.
                    diag.flush_with(|| self.diagnostic_prolog());
                    self.write_buffered_builtin_output(cmd, &stdout, &[])?;
                    self.exit_code = 2;
                    return Ok(());
                }
                if diag.status() != 0 {
                    diag.usage();
                    diag.flush_with(|| self.diagnostic_prolog());
                    let status = diag.status();
                    drop(diag);
                    self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                    self.exit_code = status;
                    return Ok(());
                }
                // Flush before the dispatch drops the handle: the scan
                // records nothing on the clean path, but the flush is the
                // only render point — dropping first would lose a message
                // the scan ever recorded without setting a status.
                diag.flush_with(|| self.diagnostic_prolog());
                drop(diag);
                cmd.words.len().saturating_sub(remaining_len)
            }
        };

        if consumed >= cmd.words.len() {
            // rubash#1643: a bare `builtin` runs no builtin, but GNU still
            // performs the invocation's own redirections first (redir.c
            // do_redirections runs for the command node, not for the named
            // builtin): `builtin > f` creates/truncates f, `builtin 2> e`
            // creates e, and a failing redirection fails the invocation
            // with status 1. Same helper the `:`/`true`/`false` arms use.
            let redirect_failed = self.apply_no_output_builtin_redirects_with_status(cmd)?;
            self.exit_code = i32::from(redirect_failed);
            return Ok(());
        }

        // Zero-allocation fast path for redirect-free `builtin :` / `true` / `false`.
        let raw_name = cmd.words[consumed].as_str();
        if matches!(raw_name, ":" | "true" | "false")
            && cmd.redirects.is_empty()
            && !crate::builtins::enable::is_disabled(&self.shell_state.env_vars, raw_name)
            && !crate::builtins::dynamic::is_loaded(raw_name)
        {
            self.note_simple_command_dispatch(raw_name);
            self.exit_code = i32::from(raw_name == "false");
            return Ok(());
        }

        let mut builtin_cmd = cmd.clone();
        if builtin_cmd.word_metadata.len() == cmd.words.len() {
            builtin_cmd.word_metadata.drain(..consumed);
        } else {
            builtin_cmd.word_metadata.clear();
        }
        builtin_cmd.words.drain(..consumed);

        // rubash#4755 rule (b): the name behind a `builtin` prefix gets
        // the same literal-first dequote fallback as a plain command
        // word; only a builtin-table hit counts as a literal resolution
        // on this path, and the fallback fires only when the dequoted
        // form IS a builtin (anything else keeps the historical
        // not-a-shell-builtin report under the literal name).
        let first_raw = builtin_cmd
            .word_metadata
            .first()
            .map(|metadata| metadata.raw.as_str());
        if let Some(dequoted) = super::command_prepare::midword_backslash_fallback_builtin_word(
            self,
            &builtin_cmd.words[0],
            first_raw,
        )
        .filter(|dequoted| crate::executor::builtin_names::is_shell_builtin_name(dequoted))
        {
            builtin_cmd.words[0] = dequoted;
        }
        let name = builtin_cmd.words[0].as_str();

        if crate::builtins::enable::is_disabled(&self.shell_state.env_vars, name) {
            self.write_builtin_not_found(cmd, name)?;
            self.exit_code = 1;
            return Ok(());
        }

        // rubash#2126: `builtin NAME` is itself a dispatch of NAME
        // (builtin.def calls the builtin's function directly), so the
        // tracker note follows the re-dispatched name — `builtin eval`
        // arms it exactly like a plain `eval` dispatch (GNU-verified),
        // anything else disarms. The catch-all arm below is the
        // not-a-shell-builtin error: no dispatch happened there, so it
        // restores the pre-note value.
        let tracker_before_builtin_redispatch = self.shell_state.last_dispatch_was_eval_or_source;
        self.note_simple_command_dispatch(name);
        // GNU builtins/builtin.def calls the named builtin's function
        // directly; loadable entries are part of shell_builtins, so
        // `builtin NAME` reaches them through the same table.
        if self.execute_dynamic_builtin_command(&builtin_cmd, name)? {
            return Ok(());
        }
        // rubash#2753: the named builtin's own CHECK_HELPOPT /
        // CASE_HELPOPT — `builtin cd --help` is cd's long help with
        // status 2, exactly as a plain `cd --help` through the funnel
        // gate (this re-dispatch calls the handlers directly and
        // never re-enters the funnel, so the gate must be applied
        // here too). The decision is the shared `help_opt_requested`
        // scan; the text rides `builtin_cmd`, which carries the
        // outer command's redirections. The dispatch itself is the
        // shared `apply_builtin_help`, so the pre-option-scan
        // prologue (rubash#3340: `builtin bind --help` still warns,
        // `set +h; builtin hash --help` still refuses) is replayed
        // here exactly as in the funnel.
        if self.builtin_help_gate(&builtin_cmd, name)? {
            return Ok(());
        }
        // GNU Bash has no `sudo` builtin (issue #759 item 4): the
        // host-capability builtin only exists while an embedding host
        // registered an elevation handler; otherwise `builtin sudo`
        // falls through to the not-a-builtin error below, matching
        // GNU's `builtin` on a non-builtin name.
        #[cfg(windows)]
        if name == "sudo" && self.elevation_handler.is_some() {
            self.exit_code = self.execute_sudo(&builtin_cmd)?;
            return Ok(());
        }

        // rubash#4204 slice 2: table-drive `builtin NAME` directly off
        // `BUILTIN_TABLE` (`HandlerSlot`). No `time` arm (rubash#1369):
        // `time` is a reserved word, not in `BUILTIN_TABLE`, so it falls
        // through to the not-a-shell-builtin error below with rc=1.
        let Some(target_row) = super::builtin_table::builtin_table_row(name) else {
            // rubash#2126: no dispatch — undo the note above.
            self.shell_state.last_dispatch_was_eval_or_source = tracker_before_builtin_redispatch;
            self.write_builtin_not_found(cmd, name)?;
            self.exit_code = 1;
            return Ok(());
        };

        // Shared late builtins reuse the funnel's `execute_shared_late_slot`
        // bodies (same delegation as `command_no_alias_late.rs`, rubash#4204
        // slices 1–2). The `test`/`[` disabled re-checks inside the shared
        // body are inert here because `is_disabled` already returned above.
        if let Some(late_slot) = target_row.handler.cmd_late_slot() {
            if late_slot == super::command_registry::LateSlot::Jobs {
                // rubash#2397: inner roll (execute_cmd.c:4810-4813); the
                // outer `builtin` dispatch already rolled `Other`.
                self.note_builtin_dispatch(crate::shell::BuiltinDispatchClass::Jobs);
            }
            return self.execute_shared_late_slot(&builtin_cmd, late_slot);
        }

        use super::builtin_table::HandlerSlot;
        match target_row.handler {
            HandlerSlot::Colon => self.execute_constant_no_output_builtin_with_redirect_status(
                &builtin_cmd,
                crate::builtins::colon::colon,
            ),
            HandlerSlot::True => self.execute_constant_no_output_builtin_with_redirect_status(
                &builtin_cmd,
                crate::builtins::colon::true_builtin,
            ),
            HandlerSlot::False => self.execute_constant_no_output_builtin_with_redirect_status(
                &builtin_cmd,
                crate::builtins::colon::false_builtin,
            ),
            HandlerSlot::Echo => self.execute_echo(&builtin_cmd),
            HandlerSlot::Printf => {
                self.execute_status_builtin(&builtin_cmd, Executor::execute_printf)
            }
            HandlerSlot::Pwd => self.execute_status_builtin(&builtin_cmd, Executor::execute_pwd),
            HandlerSlot::Cd => self.execute_status_builtin(&builtin_cmd, Executor::execute_cd),
            HandlerSlot::Hash => self.execute_status_builtin(&builtin_cmd, Executor::execute_hash),
            HandlerSlot::Help => self.execute_status_builtin(&builtin_cmd, Executor::execute_help),
            HandlerSlot::Alias => {
                self.execute_status_builtin(&builtin_cmd, Executor::execute_alias)
            }
            HandlerSlot::Unalias => {
                self.execute_status_builtin(&builtin_cmd, Executor::execute_unalias)
            }
            HandlerSlot::Export => {
                self.execute_status_builtin(&builtin_cmd, Executor::execute_export)
            }
            HandlerSlot::Readonly => {
                self.execute_status_builtin(&builtin_cmd, Executor::execute_readonly)
            }
            HandlerSlot::Declare => self.execute_declare_command(&builtin_cmd),
            HandlerSlot::Local => {
                self.execute_status_builtin(&builtin_cmd, Executor::execute_local)
            }
            HandlerSlot::Unset => {
                self.execute_status_builtin(&builtin_cmd, Executor::execute_unset)
            }
            HandlerSlot::Pushd => self.execute_stack_builtin_status(
                &builtin_cmd,
                crate::builtins::pushd::StackBuiltin::Pushd,
            ),
            HandlerSlot::Popd => self.execute_stack_builtin_status(
                &builtin_cmd,
                crate::builtins::pushd::StackBuiltin::Popd,
            ),
            HandlerSlot::Dirs => self.execute_stack_builtin_status(
                &builtin_cmd,
                crate::builtins::pushd::StackBuiltin::Dirs,
            ),
            HandlerSlot::Set => self.execute_set_command(&builtin_cmd),
            HandlerSlot::Getopts => {
                self.execute_status_builtin(&builtin_cmd, Executor::execute_getopts_command)
            }
            HandlerSlot::Shopt => {
                self.execute_status_builtin(&builtin_cmd, Executor::execute_shopt)
            }
            HandlerSlot::Enable => {
                self.execute_status_builtin(&builtin_cmd, Executor::execute_enable)
            }
            HandlerSlot::Exec => {
                self.builtin_wrapper_depth += 1;
                let result = self.execute_exec_command(&builtin_cmd);
                self.builtin_wrapper_depth -= 1;
                result
            }
            // rubash#1722: `exit` and `builtin` itself dispatch directly
            // like GNU's `builtins/builtin.def`.
            HandlerSlot::Exit => {
                // rubash#2397: the inner dispatch rolls like GNU's
                // direct builtin call (execute_cmd.c:4810-4813); the
                // outer `builtin` dispatch already rolled `Other`.
                self.note_builtin_dispatch(crate::shell::BuiltinDispatchClass::Exit);
                self.execute_exit_command_word(&builtin_cmd)?
            }
            HandlerSlot::Builtin => {
                self.builtin_wrapper_depth += 1;
                let result = self.execute_builtin_direct_command(&builtin_cmd);
                self.builtin_wrapper_depth -= 1;
                result
            }
            HandlerSlot::Logout => {
                // rubash#2397: inner roll, as at the Exit arm above.
                self.note_builtin_dispatch(crate::shell::BuiltinDispatchClass::Logout);
                self.execute_status_builtin(&builtin_cmd, Executor::execute_logout)
            }
            HandlerSlot::Eval => self.execute_eval(&builtin_cmd),
            HandlerSlot::Command => {
                self.builtin_wrapper_depth += 1;
                let result = self.execute_command_without_aliases(&builtin_cmd);
                self.builtin_wrapper_depth -= 1;
                result
            }
            HandlerSlot::Source => self.execute_source_command(&builtin_cmd),
            HandlerSlot::Return => self.execute_return(&builtin_cmd),
            HandlerSlot::Break => self.execute_loop_control(&builtin_cmd, LoopControlKind::Break),
            HandlerSlot::Continue => {
                self.execute_loop_control(&builtin_cmd, LoopControlKind::Continue)
            }
            HandlerSlot::Kill => self.execute_status_builtin(&builtin_cmd, Executor::execute_kill),
            HandlerSlot::Let => {
                self.apply_no_output_builtin_redirects(&builtin_cmd)?;
                self.exit_code = self.with_compound_output_redirects(&builtin_cmd, |executor| {
                    Ok(executor.execute_let(&builtin_cmd.words[1..]))
                })?;
                Ok(())
            }
            HandlerSlot::Umask => {
                self.execute_status_builtin(&builtin_cmd, Executor::execute_umask)
            }
            HandlerSlot::Ulimit => {
                self.execute_status_builtin(&builtin_cmd, Executor::execute_ulimit)
            }
            HandlerSlot::Read => self.execute_read_builtin(&builtin_cmd),
            HandlerSlot::Mapfile => {
                // Redirect preflight like the `let` arm above (GNU
                // execute_builtin applies redirections before the builtin;
                // rubash#324: `< missing` must report and return 1 with
                // the array untouched, before option validation).
                self.execute_mapfile_builtin(&builtin_cmd)
            }
            HandlerSlot::Shift => self.execute_shift_command(&builtin_cmd),
            // Every shared late slot is routed through `cmd_late_slot()` above.
            HandlerSlot::Bg
            | HandlerSlot::Bind
            | HandlerSlot::Caller
            | HandlerSlot::Compgen
            | HandlerSlot::Complete
            | HandlerSlot::Compopt
            | HandlerSlot::Disown
            | HandlerSlot::Fc
            | HandlerSlot::Fg
            | HandlerSlot::History
            | HandlerSlot::Jobs
            | HandlerSlot::Suspend
            | HandlerSlot::Test
            | HandlerSlot::TestBracket
            | HandlerSlot::Times
            | HandlerSlot::Trap
            | HandlerSlot::Type
            | HandlerSlot::Wait => {
                unreachable!("shared late HandlerSlot routed via cmd_late_slot() above")
            }
        }
    }
}
