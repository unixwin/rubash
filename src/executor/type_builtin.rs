use super::*;

impl Executor {
    // rubash#289d: the raw-stdout `execute_command_describe` (raw println!
    // describe, no buffering) was removed — every `command -v/-V`
    // invocation must go through `execute_command_describe_redirected`,
    // whose buffered output reaches the comsub capture via
    // write_buffered_builtin_output and honors redirections elsewhere
    // (mirrors the niubash #108 `type` precedent on this file).

    pub(in crate::executor) fn execute_command_describe_redirected(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<bool, ExecuteError> {
        let args = &cmd.words[1..];
        // Fast reject for plain execution forms (`command cmd`, `command -- cmd`,
        // `command -p cmd`): these never describe or emit diagnostics here, so
        // skip `OrderedOutputLog`, `BuiltinOpt`, and redundant `execute_with_io`.
        if args.first().is_some_and(|first| {
            !first.starts_with('-')
                || (first == "--" && args.len() > 1)
                || (first == "-p" && args.get(1).is_some_and(|w| !w.starts_with('-')))
        }) {
            return Ok(false);
        }
        // Fast path for single-flag `command -v <name...>` (never writes stderr):
        // skips `OrderedOutputLog`, `BuiltinOpt`, and `discard` Vec allocation.
        if let Some((mode, use_standard_path, first_name)) = fast_parse_command_describe_args(args)
        {
            if mode == TypeDescribeMode::Reusable {
                let mut stdout: Vec<u8> = Vec::new();
                let mut stderr: Vec<u8> = Vec::new();
                self.run_command_describe_loop(
                    &args[first_name..],
                    mode,
                    use_standard_path,
                    &mut stdout,
                    &mut stderr,
                )?;
                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                return Ok(true);
            }
        }
        let log = super::trap_stack_builtins::OrderedOutputLog::new();
        if self.execute_command_describe_with_io(
            args,
            &mut log.stdout_writer(),
            &mut log.stderr_writer(),
        )? {
            self.write_buffered_builtin_output_chunks(cmd, &log)?;
            return Ok(true);
        }

        let mut stdout: Vec<u8> = Vec::new();
        let mut stderr: Vec<u8> = Vec::new();
        let action = {
            let Some(row) = super::builtin_table::builtin_table_row("command") else {
                return Ok(false);
            };
            let mut diag = super::builtin_diag::Diag::new(row, &mut stderr);
            let action = crate::builtins::command::execute_with_io(
                row,
                &cmd.words[1..],
                &mut diag,
                &mut stdout,
            );
            diag.flush_with(|| self.diagnostic_prolog());
            action?
        };
        match action {
            crate::builtins::command::CommandAction::Complete(status) => {
                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                self.exit_code = status;
                Ok(true)
            }
            crate::builtins::command::CommandAction::Execute { .. } => Ok(false),
        }
    }

    pub(in crate::executor) fn execute_command_describe_with_io<W, E>(
        &mut self,
        args: &[String],
        stdout: &mut W,
        stderr: &mut E,
    ) -> Result<bool, ExecuteError>
    where
        W: Write,
        E: Write,
    {
        // The parse is only a predicate here: its Diag is a discard
        // sink over a throwaway buffer — a missing mode, an invalid
        // option, or `--help` all return None and the caller falls
        // through to the builtin's own scan, which reports them. The
        // sink MUST be throwaway: the predicate's BuiltinOpt reports
        // an invalid option through its Diag, and writing that into
        // the real stderr would print the diagnostic TWICE (once here,
        // once in the builtin's own scan — caught by the E1 after-run,
        // 2026-11-07: `command -z` printed the error twice).
        let parsed = match fast_parse_command_describe_args(args) {
            Some(p) => Some(p),
            None => {
                let mut discard: Vec<u8> = Vec::new();
                let Some(row) = super::builtin_table::builtin_table_row("command") else {
                    return Ok(false);
                };
                let mut diag = super::builtin_diag::Diag::new(row, &mut discard);
                parse_command_describe_args(args, &mut diag)
            }
        };
        let Some((mode, use_standard_path, first_name)) = parsed else {
            return Ok(false);
        };
        self.run_command_describe_loop(
            &args[first_name..],
            mode,
            use_standard_path,
            stdout,
            stderr,
        )?;
        Ok(true)
    }

    fn run_command_describe_loop<W, E>(
        &mut self,
        names: &[String],
        mode: TypeDescribeMode,
        use_standard_path: bool,
        stdout: &mut W,
        stderr: &mut E,
    ) -> Result<(), ExecuteError>
    where
        W: Write,
        E: Write,
    {
        // builtins/command.def:96-97 command_builtin(): `if (list == 0)
        // return (EXECUTION_SUCCESS);` -- the no-operand early return comes
        // BEFORE the describe loop, so `command -v`/`-V` with no names
        // succeeds with no output (GNU probe rc=0) even though the
        // any_found accumulator below would otherwise report failure.
        if names.is_empty() {
            self.exit_code = 0;
            return Ok(());
        }
        let saved_path = self.use_standard_path_for_lookup(use_standard_path);
        // rubash#704 R6.2: `command -v`/`-V` use GNU's ANY-found rule
        // (builtins/command.def: `if (describe_command (...) == 0)
        // any_found++` -> EXECUTION_SUCCESS when one operand resolved).
        // `type` is the all-found builtin and keeps its own accumulator
        // below/elsewhere, so this loop must not double as it: the old
        // shared "any miss sets status 1" made `command -v echo nosuch`
        // return 1 while GNU returns 0.
        let has_hash_table = !use_standard_path
            && self
                .shell_state
                .env_vars
                .get("__RUBASH_HASH_TABLE")
                .is_some_and(|table| !table.is_empty());
        let mut any_found = false;
        for name in names {
            if has_hash_table && !name.contains('/') && !name.contains('\\') {
                crate::builtins::hash::bump_hashed_path_hit(&mut self.shell_state.env_vars, name);
            }
            if self.describe_name_with_io(name, mode, false, false, stdout)? {
                any_found = true;
            } else if mode == TypeDescribeMode::Verbose {
                writeln!(
                    stderr,
                    "{}command: {name}: not found",
                    self.diagnostic_prefix()
                )?;
            }
        }
        self.restore_lookup_path(saved_path);
        self.exit_code = if any_found { 0 } else { 1 };
        Ok(())
    }

    pub(in crate::executor) fn use_standard_path_for_lookup(
        &mut self,
        enabled: bool,
    ) -> Option<Option<String>> {
        if !enabled {
            return None;
        }

        let saved_path = self.shell_state.env_vars.get("PATH").cloned();
        let standard = standard_path(&self.shell_state.env_vars);
        self.shell_state
            .env_vars
            .insert("PATH".to_string(), standard);
        Some(saved_path)
    }

    pub(in crate::executor) fn restore_lookup_path(&mut self, saved_path: Option<Option<String>>) {
        let Some(saved_path) = saved_path else {
            return;
        };

        match saved_path {
            Some(path) => {
                self.shell_state.env_vars.insert("PATH".to_string(), path);
            }
            None => {
                self.shell_state.env_vars.remove("PATH");
            }
        }
    }
}

fn fast_parse_command_describe_args(args: &[String]) -> Option<(TypeDescribeMode, bool, usize)> {
    let first = args.first()?.as_str();
    let (mode, use_standard_path) = match first {
        "-v" => (TypeDescribeMode::Reusable, false),
        "-V" => (TypeDescribeMode::Verbose, false),
        "-pv" | "-vp" => (TypeDescribeMode::Reusable, true),
        "-pV" | "-Vp" => (TypeDescribeMode::Verbose, true),
        _ => return None,
    };
    if let Some(second) = args.get(1) {
        if second.starts_with('-') && second != "-" {
            return None;
        }
    }
    Some((mode, use_standard_path, 1))
}

#[path = "type_builtin_exec.rs"]
mod type_exec;
