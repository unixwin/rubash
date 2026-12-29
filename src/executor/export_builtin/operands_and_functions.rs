use super::super::*;

impl Executor {
    /// Whether any export/readonly operand is an assignment-class failure the
    /// POSIX fatality rule (posix-mode notes item 40) keys on: an invalid
    /// identifier (`sh_invalidid`) or an assignment to a readonly variable
    /// (`err_readonly`). Mirrors setattr/apply.rs's per-operand checks — the
    /// shared setattr status alone cannot distinguish them from `export -f`
    /// failures ("not a function" / "cannot export"), which GNU does NOT
    /// treat as fatal. Only consulted when the builtin actually failed, so
    /// the nameref-cell quirk (`export ref` on an invalid cell reports
    /// SUCCESS) stays non-fatal like GNU.
    pub(in crate::executor) fn special_assignment_operand_failure(&self, args: &[String]) -> bool {
        for arg in args {
            if arg.starts_with('-') && arg != "-" {
                continue;
            }
            if arg == "--" {
                continue;
            }
            let (name, _append, value) = crate::builtins::setattr::value::split_assignment(arg);
            let base = name.split('[').next().unwrap_or(name);
            if !crate::builtins::setattr::value::valid_identifier(base) {
                return true;
            }
            if value.is_some() && is_marked_var(&self.shell_state.env_vars, READONLY_VARS, base) {
                return true;
            }
        }
        false
    }

    /// export/readonly mutate only the legacy env_vars map, but parameter
    /// expansion reads the typed shell_state.variables owner first, so a
    /// scalar that already exists there (e.g. HOME seeded at startup) keeps a
    /// stale value after an export NAME=value assignment. Mirror the assigned
    /// values into the typed owner for plain scalar names; arrays/assocs/
    /// namerefs are synced by their own paths. One attr_of probe covers the
    /// three shape flags; a missing typed cell skips the mirror entirely
    /// (expansion falls back to env_vars).
    pub(in crate::executor) fn sync_setattr_typed_assignments<'a>(
        &mut self,
        args: impl Iterator<Item = &'a str>,
    ) {
        for arg in args {
            if arg == "--" {
                continue;
            }
            if (arg.starts_with('-') || arg.starts_with('+')) && arg != "-" && arg != "+" {
                continue;
            }
            if !arg.contains('=') {
                continue;
            }
            let (raw_name, _) = arg.split_once('=').unwrap_or((arg, ""));
            let name = raw_name.strip_suffix('+').unwrap_or(raw_name);
            let (base, _) = assignment_name_and_append(name);
            let attrs = self.shell_state.env_vars.attr_of(base);
            if attrs.array || attrs.assoc || attrs.nameref {
                continue;
            }
            if self.shell_state.variables.get(base).is_none() {
                continue;
            }
            if let Some(value) = self.shell_state.env_vars.get(base).cloned() {
                if let Some(variable) = self.shell_state.variables.get_mut(base) {
                    variable.value = crate::shell::ShellValue::Scalar(value);
                }
            } else {
                self.shell_state.variables.remove(base);
            }
        }
    }

    pub(in crate::executor) fn execute_export_functions<W, E>(
        &mut self,
        args: &[String],
        stdout: &mut W,
        stderr: &mut E,
    ) -> io::Result<i32>
    where
        W: Write,
        E: Write,
    {
        // The -f face speaks through the export row (Stage-2 ④
        // Phase 4): the invalid-option diagnostic + usage come from
        // the Diag, and the flush runs before the buffered stderr is
        // read by the caller.
        let Some(row) = crate::executor::builtin_table::builtin_table_row("export") else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "export row missing from BUILTIN_TABLE",
            ));
        };
        let mut diag = crate::executor::builtin_diag::Diag::new(row, stderr);
        let mut unset = false;
        let mut print = false;
        let operands: Vec<&str> = {
            let mut opt =
                crate::executor::builtin_opt::BuiltinOpt::new(row, args, &mut diag, false);
            loop {
                match opt.next() {
                    crate::executor::builtin_opt::OptEvent::Help => {
                        crate::builtins::help::print_builtin_help(row.name, stdout)?;
                        return Ok(2);
                    }
                    crate::executor::builtin_opt::OptEvent::End => break,
                    crate::executor::builtin_opt::OptEvent::Opt(c) => match c {
                        b'f' => {}
                        b'n' => unset = true,
                        b'p' => print = true,
                        _ => {}
                    },
                    crate::executor::builtin_opt::OptEvent::OptArg(_, _) => {}
                }
            }
            let operands: Vec<&str> = opt.operands().iter().map(String::as_str).collect();
            if diag.status() != 0 {
                diag.usage();
                diag.flush_with(|| self.diagnostic_prolog());
                return Ok(diag.status());
            }
            operands
        };

        if print && operands.is_empty() {
            let mut names = marked_env_names(&self.shell_state.env_vars, EXPORTED_FUNCTIONS);
            names.sort();
            for name in names {
                if let Some(body) = self.shell_state.functions.get(&name) {
                    self.write_function_definition(&name, &body.commands, true, stdout)?;
                }
            }
            return Ok(0);
        }

        let mut status = 0;
        for name in operands.iter().copied() {
            // Whole-word function lookup (setattr.def:184): the
            // operand is looked up as written — `export -f f=x`
            // reports `f=x: not a function`, never a split name.
            if !self.shell_state.functions.contains_key(name) {
                diag.free(format_args!("{name}: not a function"));
                status = 1;
                continue;
            }
            if !unset && !is_exportable_function_name(name) {
                diag.free(format_args!("{name}: cannot export"));
                status = 1;
                continue;
            }
            if unset {
                unmark_env_name(&mut self.shell_state.env_vars, EXPORTED_FUNCTIONS, name);
            } else {
                mark_env_name(&mut self.shell_state.env_vars, EXPORTED_FUNCTIONS, name);
            }
        }
        diag.flush_with(|| self.diagnostic_prolog());

        Ok(status)
    }
}
