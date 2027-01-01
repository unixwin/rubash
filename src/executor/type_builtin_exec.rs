//! `type` builtin execution methods on `Executor`.

use super::super::*;

impl Executor {
    // niubash #108: the raw-stdout `execute_type` was removed — every `type`
    // invocation must go through `execute_type_redirected`, whose buffered
    // output reaches `self.stdout_capture` under command substitution
    // (`$(type -t ls)`) and honors explicit redirections elsewhere.

    pub(in crate::executor) fn execute_type_redirected(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let args = &cmd.words[1..];
        // Fast path for common single-flag or plain `type` invocations:
        // skips `OrderedOutputLog`, `BuiltinOpt`, `Diag`, and `--type/--path`
        // rewrite scan. Verbose misses fall through to the full path so
        // `Diag` emits identical prolog/ordering.
        if let Some((mode, force_path, skip_functions, first_name)) = fast_parse_type_args(args) {
            let names = &args[first_name..];
            let is_disabled_test_special = args.len() == 2 && args[0] == "-t" && args[1] == "test";
            if !is_disabled_test_special && (mode != TypeDescribeMode::Verbose || names.len() == 1)
            {
                let mut stdout: Vec<u8> = Vec::with_capacity(32);
                let mut status = 0;
                let mut verbose_miss = false;
                for name in names {
                    if !force_path && !name.contains('/') && !name.contains('\\') {
                        crate::builtins::hash::bump_hashed_path_hit(
                            &mut self.shell_state.env_vars,
                            name,
                        );
                    }
                    let found = self.describe_name_with_io(
                        name,
                        mode,
                        force_path,
                        skip_functions,
                        &mut stdout,
                    )?;
                    if !found {
                        if mode == TypeDescribeMode::Verbose {
                            verbose_miss = true;
                            break;
                        }
                        status = 1;
                    }
                }
                if !verbose_miss {
                    self.write_buffered_builtin_output(cmd, &stdout, &[])?;
                    return Ok(status);
                }
            }
        }
        let log = super::trap_stack_builtins::OrderedOutputLog::new();
        let status =
            self.execute_type_with_io(args, &mut log.stdout_writer(), &mut log.stderr_writer())?;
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
            let mut opt = super::builtin_opt::BuiltinOpt::new(row, rewritten, &mut diag, false);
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

fn fast_parse_type_args(args: &[String]) -> Option<(TypeDescribeMode, bool, bool, usize)> {
    let first = args.first()?.as_str();
    let (mode, force_path, skip_functions, first_name) = match first {
        "-t" => (TypeDescribeMode::TypeOnly, false, false, 1),
        "-p" => (TypeDescribeMode::PathOnly, false, false, 1),
        "-P" => (TypeDescribeMode::PathOnly, true, false, 1),
        "-f" => (TypeDescribeMode::Verbose, false, true, 1),
        word if !word.starts_with('-') => (TypeDescribeMode::Verbose, false, false, 0),
        _ => return None,
    };
    if args
        .get(first_name)
        .is_some_and(|next| next.starts_with('-') && next != "-")
    {
        return None;
    }
    Some((mode, force_path, skip_functions, first_name))
}
