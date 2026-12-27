use super::*;

impl Executor {
    pub(in crate::executor) fn execute_status_builtin(
        &mut self,
        cmd: &CommandNode,
        run: impl FnOnce(&mut Self, &CommandNode) -> Result<i32, ExecuteError>,
    ) -> Result<(), ExecuteError> {
        self.exit_code = run(self, cmd)?;
        Ok(())
    }

    pub(in crate::executor) fn execute_no_output_status_builtin(
        &mut self,
        cmd: &CommandNode,
        run: impl FnOnce(&mut Self, &CommandNode) -> Result<i32, ExecuteError>,
    ) -> Result<(), ExecuteError> {
        self.apply_no_output_builtin_redirects(cmd)?;
        self.execute_status_builtin(cmd, run)
    }

    pub(in crate::executor) fn execute_constant_no_output_builtin(
        &mut self,
        cmd: &CommandNode,
        status: fn() -> i32,
    ) -> Result<(), ExecuteError> {
        self.execute_no_output_status_builtin(cmd, |_, _| Ok(status()))
    }

    pub(in crate::executor) fn execute_constant_no_output_builtin_with_redirect_status(
        &mut self,
        cmd: &CommandNode,
        status: fn() -> i32,
    ) -> Result<(), ExecuteError> {
        let redirect_failed = self.apply_no_output_builtin_redirects_with_status(cmd)?;
        self.exit_code = if redirect_failed { 1 } else { status() };
        Ok(())
    }

    pub(in crate::executor) fn execute_test_builtin(
        &mut self,
        cmd: &CommandNode,
        bracket: bool,
    ) -> Result<(), ExecuteError> {
        self.execute_no_output_status_builtin(cmd, |executor, cmd| {
            executor.execute_test_words(&cmd.words[1..], bracket, cmd)
        })
    }

    pub(in crate::executor) fn execute_mapfile_builtin(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        self.execute_no_output_status_builtin(
            cmd,
            |executor, cmd| Ok(executor.execute_mapfile(cmd)),
        )
    }

    pub(in crate::executor) fn execute_read_builtin(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        self.execute_status_builtin(cmd, |executor, cmd| Ok(executor.execute_read(cmd)))
    }

    pub(in crate::executor) fn execute_stack_builtin_status(
        &mut self,
        cmd: &CommandNode,
        builtin: crate::builtins::pushd::StackBuiltin,
    ) -> Result<(), ExecuteError> {
        self.execute_status_builtin(cmd, |executor, cmd| {
            executor.execute_stack_builtin(cmd, builtin)
        })
    }

    pub(in crate::executor) fn execute_job_control_builtin(
        &mut self,
        cmd: &CommandNode,
        builtin: crate::builtins::fg_bg::JobControlBuiltin,
    ) -> Result<(), ExecuteError> {
        self.execute_status_builtin(cmd, |executor, cmd| executor.execute_fg_bg(cmd, builtin))
    }

    pub(in crate::executor) fn execute_completion_builtin_status(
        &mut self,
        cmd: &CommandNode,
        builtin: crate::builtins::complete::CompletionBuiltin,
    ) -> Result<(), ExecuteError> {
        self.execute_status_builtin(cmd, |executor, cmd| {
            executor.execute_completion_builtin(cmd, builtin)
        })
    }

    pub(in crate::executor) fn execute_identity_tool_or_external(
        &mut self,
        cmd: &CommandNode,
        name: &str,
    ) -> Result<(), ExecuteError> {
        if self.registered_stand_down(name) {
            return self.execute_external(cmd);
        }
        self.execute_status_builtin(cmd, |executor, cmd| {
            Ok(executor.execute_identity_tool(cmd, name))
        })
    }

    pub(in crate::executor) fn execute_console_mode_tool_or_external(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        if self.emulated_external_stands_down("stty") {
            return self.execute_external(cmd);
        }
        self.execute_status_builtin(cmd, |executor, cmd| {
            Ok(executor.execute_console_mode_tool(cmd))
        })
    }

    pub(in crate::executor) fn execute_fastpath_or_external(
        &mut self,
        cmd: &CommandNode,
        name: &str,
        try_fast_path: impl FnOnce(&mut Self, &CommandNode) -> Option<i32>,
        record_resolution: impl FnOnce(&mut crate::shell::var_table::VarTable, &str),
    ) -> Result<(), ExecuteError> {
        if !self.emulated_external_stands_down(name) {
            if let Some(status) = try_fast_path(self, cmd) {
                // rubash#2736: an answered fast path records
                // the PATH resolution, as GNU's locate does.
                record_resolution(&mut self.shell_state.env_vars, name);
                self.exit_code = status;
                return Ok(());
            }
        }
        self.execute_external(cmd)
    }

    /// rubash#2753: the shared `--help` gate — GNU's CHECK_HELPOPT /
    /// CASE_HELPOPT (builtins/common.h:29-41), applied once here in
    /// the simple-command funnel instead of once per builtin parser.
    ///
    /// Placement is load-bearing and mirrors GNU's order in
    /// execute_cmd.c: functions have already been dispatched by the
    /// caller (a function named like a builtin shadows it, help word
    /// and all), a restricted refusal and the `enable -n` external
    /// fall-through above have already won, and a loadable
    /// (`enable -f`) builtin — which GNU's find_shell_builtin also
    /// prefers over the static table — has already run. What remains
    /// is a static builtin call, and for that call
    /// `help_opt_requested` replays the exact scan GNU's
    /// internal_getopt / CHECK_HELPOPT would have run inside the
    /// builtin: on a help word the long help goes to the command's
    /// stdout through the same buffered-output path every other
    /// builtin uses (so redirections and command substitution see
    /// it), the status is EX_USAGE (user-visible 2), and a SPECIAL
    /// builtin additionally takes the special_builtin_failed mark
    /// its own EX_USAGE return would have produced
    /// (execute_cmd.c:4886-4888; the loop-control arms set the same
    /// mark by hand for their identical first-word path).
    ///
    /// Handlers that already run the (row + BuiltinOpt + Diag)
    /// triple reach the same verdict through their own scan — the
    /// gate simply arrives first with the same text and status, so
    /// the two layers cannot disagree; handlers with no scan at all
    /// (the #2753 divergent set: cd, kill, trap, read, fc, bind,
    /// history, getopts, mapfile, pwd, the complete family, ...)
    /// are covered by this one site. The `--help` dispatch itself
    /// (including the pre-option-scan prologue replay, rubash#3340)
    /// lives in `apply_builtin_help` below, shared with the
    /// `builtin` re-dispatch.
    pub(in crate::executor) fn builtin_help_gate(
        &mut self,
        cmd: &CommandNode,
        word: &str,
    ) -> Result<bool, ExecuteError> {
        let Some(row) = super::builtin_table::builtin_table_row(word) else {
            return Ok(false);
        };
        if !super::builtin_opt::help_opt_requested(row, &cmd.words[1..]) {
            return Ok(false);
        }
        self.apply_builtin_help(cmd, row)?;
        Ok(true)
    }

    /// Apply a `--help` dispatch for `row` under `cmd`: replay the
    /// builtin's pre-option-scan prologue first, then either emit
    /// the prologue's fatal diagnostic with its status and no help,
    /// or the long help (status 2) with the prologue's stderr ahead
    /// of it. The caller returns without running the handler either
    /// way. Shared by the funnel gate above and the `builtin`
    /// re-dispatch (builtin_direct_command.rs), which never
    /// re-enters the funnel — the trap pipeline-stage site
    /// (pipeline_exec.rs) is trap-only and trap has no prologue,
    /// so it keeps its own inline decision.
    ///
    /// rubash#3340: GNU runs each builtin's prologue BEFORE its
    /// option scan (bind.def:122-131 warning + initialize_readline
    /// before CASE_HELPOPT at :191; hash.def:86-90 hashing-disabled
    /// refusal before the getopt loop), so a `--help` dispatch must
    /// replay the prologue before the long help — the gate used to
    /// return before the handler was ever entered and swallowed it.
    /// The prologue is dispatched on the row's handler identity
    /// (not the name) and runs exactly once on this path: the gate
    /// returns before the handler is entered, so the handler's own
    /// prologue never runs twice. A refusing prologue (hash with
    /// hashing disabled) aborts the dispatch: its diagnostic is
    /// emitted with status 1 and no help is printed. The survey
    /// in tests/issue3340_help_gate_leading_diagnostics.rs read
    /// every other builtin's `.def` prologue — only bind and hash
    /// have observable code before the help check.
    pub(in crate::executor) fn apply_builtin_help(
        &mut self,
        cmd: &CommandNode,
        row: &super::builtin_table::BuiltinRow,
    ) -> Result<(), ExecuteError> {
        let mut prologue_stderr = Vec::new();
        if let PreHelpOutcome::Abort(status) =
            self.run_pre_help_prologue(row, &mut prologue_stderr)?
        {
            self.write_buffered_builtin_output(cmd, &[], &prologue_stderr)?;
            self.exit_code = status;
            return Ok(());
        }
        let mut stdout = Vec::new();
        crate::builtins::help::print_builtin_help(row.name, &mut stdout)?;
        // GNU emits a builtin's diagnostics unbuffered while its
        // output flushes at builtin exit (the #1134 printf rule),
        // so the prologue's stderr precedes the help text on a
        // merged stream (`bind --help 2>&1` shows the warning
        // first). The ordered-chunk log below is the mechanism that
        // preserves that stderr-first order (union #3399 + #3385).
        let log = super::trap_stack_builtins::OrderedOutputLog::new();
        {
            use std::io::Write;
            let _ = log.stderr_writer().write_all(&prologue_stderr);
            let _ = log.stdout_writer().write_all(&stdout);
        }
        self.write_buffered_builtin_output_chunks(cmd, &log)?;
        self.exit_code = 2;
        if row
            .flags
            .contains(super::builtin_table::BuiltinFlags::SPECIAL)
        {
            self.special_builtin_failed.set(true);
        }
        Ok(())
    }

    /// Run a builtin's pre-option-scan prologue for a `--help`
    /// dispatch (rubash#3340); see `builtin_help_gate`.
    pub(super) fn run_pre_help_prologue(
        &mut self,
        row: &super::builtin_table::BuiltinRow,
        stderr: &mut Vec<u8>,
    ) -> Result<PreHelpOutcome, ExecuteError> {
        use super::builtin_table::HandlerSlot;
        match row.handler {
            HandlerSlot::Bind => {
                let prefix = self.diagnostic_prefix();
                self.bind_pre_help_prologue(self.invocation_interactive(), &prefix, stderr);
                Ok(PreHelpOutcome::Proceed)
            }
            HandlerSlot::Hash => {
                let mut diag = super::builtin_diag::Diag::new(row, stderr);
                if crate::builtins::hash::check_hashing_enabled(
                    &self.shell_state.env_vars,
                    &mut diag,
                ) {
                    Ok(PreHelpOutcome::Proceed)
                } else {
                    diag.flush_with(|| self.diagnostic_prolog());
                    Ok(PreHelpOutcome::Abort(1))
                }
            }
            _ => Ok(PreHelpOutcome::Proceed),
        }
    }

    pub(super) fn execute_prepared_command(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        let Some(word) = cmd.words.first() else {
            return Ok(());
        };
        // rubash#815 profiler: the simple-command dispatch point (GNU
        // execute_cmd.c:624 execute_command_internal). The frame is armed as
        // TENTATIVE here — the real dispatcher classifies it: a function or
        // external dispatch cancels the frame (the classifier is the
        // dispatch that actually happened, no second admission list,
        // rubash#117), and any other return confirms it as a builtin on
        // drop. Off path: one relaxed AtomicBool load.
        let _profiler_command = super::profiler::enter_prepared_command(word);
        // GNU execute_cmd.c:4750-4757: a simple command whose first word
        // starts with `%` is a job spec — dispatch to fg (bg when async)
        // before builtin/function/PATH lookup, with the `%` word itself as
        // the jobspec operand (fg_bg.def get_job_spec sees it in word[0]).
        // The fg builtin itself reports "no job control" when the monitor
        // option is off.
        if word.starts_with('%') {
            // rubash#2397: execute_cmd.c:4753-4755 rolls this/last
            // with the fg builtin's address for the jobspec dispatch.
            self.note_builtin_dispatch(crate::shell::BuiltinDispatchClass::Other);
            let mut fg_cmd = cmd.clone();
            fg_cmd.words.insert(0, "fg".to_string());
            self.exit_code =
                self.execute_fg_bg(&fg_cmd, crate::builtins::fg_bg::JobControlBuiltin::Fg)?;
            return Ok(());
        }
        if let Some(message) = self.restricted_command_error(cmd, word) {
            self.write_default_stderr(message.as_bytes())?;
            self.exit_code = 1;
            return Ok(());
        }
        // rubash#2126: this funnel is where a simple command commits to
        // dispatch (execute_cmd.c:4813's this_shell_builtin assignment
        // point) — a restricted refusal above never dispatches, so the
        // note belongs after it. The classification itself (eval /
        // source / `.` arm, everything else disarms, disabled names
        // resolve externally) lives in note_simple_command_dispatch.
        self.note_simple_command_dispatch(word);
        if crate::builtins::enable::is_disabled(&self.shell_state.env_vars, word) {
            return self.execute_external(cmd);
        }
        // GNU find_shell_builtin sees dynamically loaded entries in
        // shell_builtins (enable.def:449-466), so a loadable builtin
        // shadows the compiled table exactly like a static one.
        if self.execute_dynamic_builtin_command(cmd, word)? {
            return Ok(());
        }
        if self.builtin_help_gate(cmd, word)? {
            return Ok(());
        }
        if let Some(result) = self.execute_primary_builtin_command(cmd, word)? {
            return result;
        }
        self.execute_late_builtin_command(cmd, word)
    }

    /// Run NAME if it was installed by `enable -f`.  The plugin receives
    /// GNU's `WORD_LIST` of arguments (no command word) and returns the
    /// builtin status directly (`sh_builtin_func_t`, general.h:240).
    pub(in crate::executor) fn execute_dynamic_builtin_command(
        &mut self,
        cmd: &CommandNode,
        word: &str,
    ) -> Result<bool, ExecuteError> {
        if !crate::builtins::dynamic::is_loaded(word) {
            return Ok(false);
        }
        // rubash#2397: execute_cmd.c:4810-4813 roll, same as the static
        // primary/late slots.
        self.note_builtin_dispatch(Self::builtin_dispatch_class(word));
        // GNU runs the builtin's redirections before its function and lets
        // it write to those descriptors.  The plugin writes through libc,
        // so its fd 1/2 bytes are captured and replayed through the same
        // buffered router every in-process builtin uses (redirects,
        // command substitution, pipeline stages).
        // execute_cmd.c:5097 passes `words->next` — arguments only.
        let args = cmd.words.get(1..).unwrap_or(&[]);
        let Some(output) = crate::builtins::dynamic::call_captured(word, args) else {
            self.exit_code = 1;
            return Ok(true);
        };
        // execute_cmd.c:4881 EX_DISKFALLBACK: the builtin declined and
        // asks the shell to run the disk command of the same name.
        if output.status == 262 {
            self.execute_external(cmd)?;
            return Ok(true);
        }
        self.exit_code = crate::builtins::dynamic::normalize_builtin_status(output.status);
        self.write_buffered_builtin_output(cmd, &output.stdout, &output.stderr)?;
        Ok(true)
    }
}

impl Executor {
    /// GNU declare.def:1045-1083 + variables.c:4662 merge_temporary_env:
    /// when a tempenv binding is CONVERTED into a real binding — an
    /// attribute builtin absorbing its named operands (declare -x /
    /// export / readonly on a tempvar), or a posix-mode keep where the
    /// tempenv merges into the context — the window value is rebound
    /// through the UNDERLYING variable (bind_variable runs
    /// make_variable_value), so a conversion attribute on that variable
    /// (integer/case) recomputes the value and the surviving attribute
    /// word is saved | tempvar's. The tempenv shadow (rubash#1567,
    /// #1556) keeps the window value verbatim with fresh exported-only
    /// marks, so a converted name whose saved entry carries a
    /// conversion attribute must be merged back here, or
    /// `declare -i s=5; s=007 declare -x s` would persist
    /// `declare -x s="007"` instead of GNU's `declare -ix s="7"`.
    /// Array underlyings keep the shadow outcome (bind_variable's
    /// element-0 rule for an absorbed array tempvar is a separate
    /// surface); names without a saved binding (fresh tempvars)
    /// persist as the shadow they are.
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    pub(in crate::executor) fn merge_converted_tempenv_bindings(
        &mut self,
        names: &std::collections::HashSet<String>,
        saved: &std::collections::HashMap<
            String,
            (
                Option<String>,
                Option<crate::shell::Variable>,
                Option<VarAttrs>,
            ),
        >,
    ) {
        for name in names {
            let Some((saved_env, saved_typed, saved_attrs)) = saved.get(name) else {
                continue;
            };
            let Some(saved_attrs) = saved_attrs else {
                continue;
            };
            if saved_env.is_none() && saved_typed.is_none() {
                continue;
            }
            if !(saved_attrs.integer || saved_attrs.uppercase || saved_attrs.lowercase) {
                continue;
            }
            if saved_attrs.array || saved_attrs.assoc {
                continue;
            }
            let Some(window_value) = self.shell_state.env_vars.get(name).cloned() else {
                continue;
            };
            if matches!(
                self.shell_state.variables.get(name).map(|v| &v.value),
                Some(
                    crate::shell::ShellValue::IndexedArray(_)
                        | crate::shell::ShellValue::AssociativeArray(_)
                )
            ) {
                continue;
            }
            let merged_value = if saved_attrs.integer {
                match self.eval_integer_assignment_checked(&window_value) {
                    Some(result) => result.to_string(),
                    None => {
                        // bind_variable failed (evalerror already
                        // reported): GNU leaves the underlying variable
                        // untouched — reinstall the saved binding
                        // wholesale instead of merging.
                        match saved_env {
                            Some(value) => {
                                self.shell_state
                                    .env_vars
                                    .insert(name.clone(), value.clone());
                                set_session_env(name, value);
                            }
                            None => {
                                self.shell_state.env_vars.remove(name);
                                crate::executor::local_helpers::unset_session_env(name);
                            }
                        }
                        self.restore_typed_temporary_value(name, saved_typed.clone());
                        set_var_attrs(&mut self.shell_state.env_vars, name, *saved_attrs);
                        continue;
                    }
                }
            } else if saved_attrs.uppercase {
                crate::locale::simple_uppercase(&window_value)
            } else {
                crate::locale::simple_lowercase(&window_value)
            };
            let current_attrs = capture_var_attrs(&self.shell_state.env_vars, name);
            let mut merged_attrs = *saved_attrs;
            merged_attrs.exported = saved_attrs.exported || current_attrs.exported;
            merged_attrs.readonly = saved_attrs.readonly || current_attrs.readonly;
            merged_attrs.declared_unset = false;
            self.shell_state
                .env_vars
                .insert(name.clone(), merged_value.clone());
            let _ = self.shell_state.variables.set(
                name.clone(),
                crate::shell::Variable::scalar(merged_value.clone()),
            );
            set_var_attrs(&mut self.shell_state.env_vars, name, merged_attrs);
            sync_shell_assignment_session_env(&self.shell_state.env_vars, name, &merged_value);
            // rubash#1692: the merge reinstalls the binding — GNU's
            // sv_locale watcher runs on the reinstall.
            self.note_locale_assignment(name);
        }
    }
}
