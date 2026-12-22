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
        let mut any_found = false;
        for name in names {
            if !use_standard_path && !name.contains('/') && !name.contains('\\') {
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

    // niubash #108: the raw-stdout `execute_type` was removed — every `type`
    // invocation must go through `execute_type_redirected`, whose buffered
    // output reaches `self.stdout_capture` under command substitution
    // (`$(type -t ls)`) and honors explicit redirections elsewhere.

    pub(in crate::executor) fn execute_type_redirected(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let log = super::trap_stack_builtins::OrderedOutputLog::new();
        let status = self.execute_type_with_io(
            &cmd.words[1..],
            &mut log.stdout_writer(),
            &mut log.stderr_writer(),
        )?;
        self.write_buffered_builtin_output_chunks(cmd, &log)?;
        Ok(status)
    }

    pub(in crate::executor) fn execute_type_with_io<W, E>(
        &mut self,
        args: &[String],
        stdout: &mut W,
        stderr: &mut E,
    ) -> Result<i32, ExecuteError>
    where
        W: Write,
        E: Write,
    {
        if let Some(status) = self.execute_type_with_disabled_builtin_state_with_io(args, stdout)? {
            return Ok(status);
        }

        // Stage-2 ④ Phase 2: the option scan is the (table row +
        // `BuiltinOpt` + `Diag`) triple (`internal_getopt (list,
        // "afptP")`, builtins/type.def:145-146). GNU runs a PRESCAN
        // first (type.def:122-141): the loop walks the LEADING dash
        // words and rewrites `-type`/`--type` to `-t`, `-path`/`--path`
        // to `-p`, `-all`/`--all` to `-a` IN PLACE, continuing past a
        // bare `-` and stopping at the first non-dash word — so
        // `type - -type echo` and `type -- -type echo` describe `-t`
        // as a NAME (rubash#2940). Only then does getopt scan the
        // rewritten list.
        let Some(row) = super::builtin_table::builtin_table_row("type") else {
            return Ok(1);
        };
        let needs_rewrite = args
            .iter()
            .take_while(|word| word.starts_with('-'))
            .any(|word| {
                matches!(
                    &word[1..],
                    "type" | "-type" | "path" | "-path" | "all" | "-all"
                )
            });
        let rewritten_owned;
        let rewritten: &[String] = if needs_rewrite {
            let mut words: Vec<String> = args.to_vec();
            for word in words.iter_mut() {
                if !word.starts_with('-') {
                    break;
                }
                let rest = &word[1..];
                if rest == "type" || rest == "-type" {
                    *word = "-t".to_string();
                } else if rest == "path" || rest == "-path" {
                    *word = "-p".to_string();
                } else if rest == "all" || rest == "-all" {
                    *word = "-a".to_string();
                }
            }
            rewritten_owned = words;
            &rewritten_owned
        } else {
            args
        };
        let mut diag = super::builtin_diag::Diag::new(row, stderr);
        let (all, force_path, mode, skip_functions, help, operand_start) = {
            let mut opt = super::builtin_opt::BuiltinOpt::new(row, &rewritten, &mut diag, false);
            let mut all = false;
            let mut force_path = false;
            // GNU builtins/type.def:153-154 — `-f` sets CDESC_NOFUNCS,
            // which suppresses ONLY the function lookup (type.def:281);
            // aliases, keywords, builtins and files are still reported.
            let mut skip_functions = false;
            let mut mode = TypeDescribeMode::Verbose;
            let mut help = false;
            loop {
                match opt.next() {
                    super::builtin_opt::OptEvent::Opt(b'a') => all = true,
                    super::builtin_opt::OptEvent::Opt(b'f') => skip_functions = true,
                    super::builtin_opt::OptEvent::Opt(b'p') => {
                        mode = TypeDescribeMode::PathOnly;
                        force_path = false;
                    }
                    super::builtin_opt::OptEvent::Opt(b'P') => {
                        mode = TypeDescribeMode::PathOnly;
                        force_path = true;
                    }
                    super::builtin_opt::OptEvent::Opt(b't') => mode = TypeDescribeMode::TypeOnly,
                    super::builtin_opt::OptEvent::Help => {
                        help = true;
                        break;
                    }
                    super::builtin_opt::OptEvent::End => break,
                    // The row's spec is `"afptP"`: no other option
                    // character (and no argument-taking option) can
                    // ever arrive.
                    super::builtin_opt::OptEvent::Opt(_)
                    | super::builtin_opt::OptEvent::OptArg(_, _) => {
                        unreachable!("type spec is \"afptP\"")
                    }
                }
            }
            let operand_start = rewritten.len() - opt.operands().len();
            (all, force_path, mode, skip_functions, help, operand_start)
        };
        let names = &rewritten[operand_start..];
        if help {
            crate::builtins::help::print_builtin_help(row.name, stdout)?;
            // The scan records nothing on the help path, but flush
            // anyway: a `Diag` dropped with pending diagnostics
            // loses them, and the cost here is one `is_empty`.
            diag.flush_with(|| self.diagnostic_prolog());
            return Ok(2);
        }
        if diag.status() != 0 {
            diag.usage();
            diag.flush_with(|| self.diagnostic_prolog());
            return Ok(diag.status());
        }

        let mut status = 0;
        for name in names {
            // GNU type.def -> describe_command -> find_user_command: each
            // non-absolute name lookup runs phash_search, whose hit bumps
            // times_found (hashlib.c:254). `-P` (force_path) skips the table.
            if !force_path && !name.contains('/') && !name.contains('\\') {
                crate::builtins::hash::bump_hashed_path_hit(&mut self.shell_state.env_vars, name);
            }
            let found = if all {
                self.describe_name_all_with_io(name, mode, force_path, skip_functions, stdout)?
            } else {
                self.describe_name_with_io(name, mode, force_path, skip_functions, stdout)?
            };
            if !found {
                status = 1;
                if mode == TypeDescribeMode::Verbose {
                    diag.free(format_args!("{name}: not found"));
                }
            }
            // rubash#2699: flush the diagnostic for THIS operand now,
            // so the stderr chunk lands in the log immediately after
            // this operand's stdout describe chunk (GNU type.def
            // writes through the descriptors as it goes;
            // builtin_error is unbuffered). A no-op when nothing is
            // pending — TypeOnly/PathOnly record nothing, so the
            // comsub fast path is unaffected.
            diag.flush_with(|| self.diagnostic_prolog());
        }
        diag.flush_with(|| self.diagnostic_prolog());
        Ok(status)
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
