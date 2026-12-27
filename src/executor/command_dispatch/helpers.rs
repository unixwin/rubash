use super::*;

#[path = "helpers/dispatch_and_tempenv.rs"]
mod dispatch_and_tempenv;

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
}
