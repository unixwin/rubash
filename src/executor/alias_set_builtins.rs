use super::*;

mod set_builtin;

impl Executor {
    pub(in crate::executor) fn execute_unalias(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let args = &cmd.words[1..];
        // Fast path for single-operand `unalias name` where `name` exists:
        // skips eager `diagnostic_prolog()`, `BuiltinOpt`, and output Vecs.
        if args.len() == 1 {
            let name = args[0].as_str();
            if (!name.starts_with('-') || name == "-")
                && self.shell_state.aliases.remove(name).is_some()
            {
                self.shell_state.bump_alias_generation();
                self.remove_alias_definition_line_markers(name);
                if !cmd.redirects.is_empty() {
                    self.write_buffered_builtin_output(cmd, &[], &[])?;
                }
                return Ok(0);
            }
        }
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        // The dispatcher owns the prolog (Stage-2 ④ D3): the
        // builtin layer's lib prolog reads the process env, whose
        // carriers cannot express the interactive arm (rubash#2259),
        // so the executor hands its composed prolog in (rubash#3256).
        let prolog = self.diagnostic_prolog();
        let status = crate::builtins::alias::unalias_with_io(
            args,
            &mut self.shell_state.aliases,
            &mut stdout,
            &mut stderr,
            prolog,
        )?;
        // rubash#2828: the runtime parse cache keys on this generation —
        // every alias-table mutation must advance it (over-bumping is
        // safe; a missed bump serves a stale AST).
        self.shell_state.bump_alias_generation();
        self.clear_alias_definition_lines(args);
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        Ok(status)
    }

    fn remove_alias_definition_line_markers(&mut self, name: &str) {
        const LINE_PREFIX: &[u8] = b"__RUBASH_ALIAS_LINE_";
        const GEN_PREFIX: &[u8] = b"__RUBASH_ALIAS_GEN_";
        let name_bytes = name.as_bytes();
        if name_bytes.len() <= 44 {
            let mut buf = [0u8; 64];
            let line_len = LINE_PREFIX.len() + name_bytes.len();
            buf[..LINE_PREFIX.len()].copy_from_slice(LINE_PREFIX);
            buf[LINE_PREFIX.len()..line_len].copy_from_slice(name_bytes);
            if let Ok(key) = std::str::from_utf8(&buf[..line_len]) {
                self.shell_state.env_vars.remove(key);
            }
            let gen_len = GEN_PREFIX.len() + name_bytes.len();
            buf[..GEN_PREFIX.len()].copy_from_slice(GEN_PREFIX);
            buf[GEN_PREFIX.len()..gen_len].copy_from_slice(name_bytes);
            if let Ok(key) = std::str::from_utf8(&buf[..gen_len]) {
                self.shell_state.env_vars.remove(key);
            }
        } else {
            self.shell_state
                .env_vars
                .remove(&format!("__RUBASH_ALIAS_LINE_{name}"));
            self.shell_state
                .env_vars
                .remove(&format!("__RUBASH_ALIAS_GEN_{name}"));
        }
    }

    fn clear_alias_definition_lines(&mut self, args: &[String]) {
        let mut index = 0;
        let mut clear_all = false;
        while let Some(arg) = args.get(index) {
            if arg == "--" {
                index += 1;
                break;
            }
            if !arg.starts_with('-') || arg == "-" {
                break;
            }
            if arg[1..].chars().all(|option| option == 'a') {
                clear_all = true;
            }
            index += 1;
        }

        // rubash#817: each definition carries a (line, read-generation)
        // marker pair — clear both halves.
        if clear_all {
            self.shell_state.env_vars.retain(|name, _| {
                !name.starts_with("__RUBASH_ALIAS_LINE_")
                    && !name.starts_with("__RUBASH_ALIAS_GEN_")
            });
            return;
        }

        for name in &args[index..] {
            self.remove_alias_definition_line_markers(name);
        }
    }

    pub(in crate::executor) fn execute_alias(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let args = &cmd.words[1..];
        // Fast path for pure valid `alias name=val ...` definitions (no
        // options, no queries, no invalid names): skips eager
        // `diagnostic_prolog()`, `OrderedOutputLog`, and `BuiltinOpt`.
        if !args.is_empty()
            && args.iter().all(|arg| {
                (!arg.starts_with('-') || arg == "-")
                    && arg
                        .split_once('=')
                        .is_some_and(|(name, _)| crate::builtins::alias::valid_alias_name(name))
            })
        {
            for arg in args {
                if let Some((name, value)) = arg.split_once('=') {
                    let stripped = crate::builtins::alias::strip_quote_marker(value);
                    if let Some(existing) = self.shell_state.aliases.get_mut(name) {
                        existing.update_from(stripped);
                    } else {
                        self.shell_state.aliases.insert(
                            name.to_string(),
                            crate::builtins::alias::Alias::new(stripped),
                        );
                    }
                }
            }
            self.shell_state.bump_alias_generation();
            self.record_alias_definition_lines(args, cmd.line);
            if !cmd.redirects.is_empty() {
                self.write_buffered_builtin_output(cmd, &[], &[])?;
            }
            return Ok(0);
        }
        // Fast path for read-only alias listings (`alias`, `alias -p`) and
        // queries (`alias name...`) where every queried name exists: skips
        // eager `diagnostic_prolog()`, `OrderedOutputLog`, `BuiltinOpt`,
        // unnecessary `bump_alias_generation()`, and `record_alias_definition_lines()`.
        let is_list_all = args.is_empty() || (args.len() == 1 && args[0] == "-p");
        let is_all_existing_queries = !is_list_all
            && args.iter().all(|arg| {
                (!arg.starts_with('-') || arg == "-")
                    && !arg.contains('=')
                    && self.shell_state.aliases.contains_key(arg.as_str())
            });
        if is_list_all || is_all_existing_queries {
            let no_redirects = cmd.redirects.is_empty()
                && cmd.redirect_in.is_none()
                && cmd.redirect_out.is_none()
                && cmd.append.is_none()
                && cmd.redirect_err.is_none()
                && cmd.redirect_err_append.is_none()
                && cmd.heredoc.is_none()
                && cmd.heredoc_body.is_none()
                && cmd.here_string.is_none()
                && cmd.here_string_carrier.is_none()
                && cmd.heredoc_redirects.is_empty();
            #[cfg(any(test, debug_assertions))]
            let write_fault_armed = crate::fault_injection::write_fault_armed();
            #[cfg(not(any(test, debug_assertions)))]
            let write_fault_armed = false;
            let direct_default_stdout = !write_fault_armed
                && no_redirects
                && match self.fd_table.entries.get(&1) {
                    None => true,
                    Some(entry) => {
                        !entry.closed
                            && matches!(
                                entry.write.as_ref(),
                                Some(
                                    crate::executor::fd_table::FdWriteEndpoint::Stdout
                                        | crate::executor::fd_table::FdWriteEndpoint::File(_)
                                )
                            )
                    }
                };
            let fast_path = if direct_default_stdout {
                None
            } else {
                self.classify_buffered_stdout_fast_path(cmd)
            };
            if matches!(
                fast_path,
                Some(super::trap_stack_builtins::BufferedStdoutFastPath::DevNull)
            ) {
                self.last_builtin_write_failed.set(false);
                return Ok(0);
            }
            let pflag = args.len() == 1 && args[0] == "-p";
            let include_prefix = pflag || !self.posix_mode_enabled();
            let mut stdout = Vec::with_capacity(64);
            if is_list_all {
                crate::builtins::alias::print_aliases(
                    &self.shell_state.aliases,
                    &mut stdout,
                    include_prefix,
                )?;
            } else {
                for arg in args {
                    if let Some(alias) = self.shell_state.aliases.get(arg.as_str()) {
                        crate::builtins::alias::print_alias(
                            arg,
                            alias,
                            &mut stdout,
                            include_prefix,
                        )?;
                    }
                }
            }
            if direct_default_stdout {
                if stdout.is_empty() {
                    self.last_builtin_write_failed.set(false);
                    return Ok(0);
                }
                match self.write_default_stdout(&stdout) {
                    Ok(()) => {
                        self.last_builtin_write_failed.set(false);
                        return Ok(0);
                    }
                    Err(ExecuteError::BrokenPipe) => return Err(ExecuteError::BrokenPipe),
                    Err(_) => {}
                }
            } else if let Some(super::trap_stack_builtins::BufferedStdoutFastPath::DupFile(
                file_fd,
            )) = fast_path
            {
                if stdout.is_empty() || crate::fd::write_all(file_fd.handle, &stdout).is_ok() {
                    self.last_builtin_write_failed.set(false);
                    return Ok(0);
                }
            }
            self.write_buffered_builtin_output(cmd, &stdout, &[])?;
            if self.take_builtin_write_failed() {
                return Ok(1);
            }
            return Ok(0);
        }
        // rubash#4677: preserve operand-order interleaving between `not found`
        // diagnostics on stderr and alias definitions on stdout when merged
        // (`2>&1`), matching GNU builtins/alias.def (cf. rubash#3408).
        let log = super::trap_stack_builtins::OrderedOutputLog::new();
        let posix = self.posix_mode_enabled();
        // The dispatcher owns the prolog, as in execute_unalias above.
        let prolog = self.diagnostic_prolog();
        let status = {
            let mut stdout = log.stdout_writer();
            let mut stderr = log.stderr_writer();
            crate::builtins::alias::alias_with_io(
                args,
                &mut self.shell_state.aliases,
                &mut stdout,
                &mut stderr,
                posix,
                prolog,
            )?
        };
        // rubash#2828: see execute_unalias — alias-table mutations bump
        // the generation so cached runtime ASTs can never go stale.
        self.shell_state.bump_alias_generation();
        self.record_alias_definition_lines(args, cmd.line);
        self.write_buffered_builtin_output_chunks(cmd, &log)?;
        Ok(status)
    }

    fn record_alias_definition_lines(&mut self, args: &[String], line: Option<usize>) {
        let Some(line) = line else {
            return;
        };
        // rubash#817: the line alone is ambiguous across nested read units
        // (a sourced file restarts at 1; an eval string renumbers
        // caller_line + i - 1), so the definition also records the
        // read-unit generation it was consumed by — the guard suppresses
        // only when BOTH match, which is GNU's same-read rule
        // (parse.y read-time expansion).
        let generation = self.shell_state.read_generation;
        let mut line_buf = [0u8; 20];
        let line_str = format_usize_to_buf(line, &mut line_buf);
        let mut gen_buf = [0u8; 20];
        let gen_str = format_usize_to_buf(generation, &mut gen_buf);
        let mut index = 0;
        while let Some(arg) = args.get(index) {
            if arg == "--" {
                index += 1;
                continue;
            }
            if arg.starts_with('-') && arg != "-" {
                index += 1;
                continue;
            }
            if let Some((name, _)) = arg.split_once('=') {
                if !name.is_empty() {
                    self.upsert_alias_marker(b"__RUBASH_ALIAS_LINE_", name, line_str);
                    self.upsert_alias_marker(b"__RUBASH_ALIAS_GEN_", name, gen_str);
                }
            }
            index += 1;
        }
    }

    fn upsert_alias_marker(&mut self, prefix: &[u8], name: &str, value: &str) {
        let name_bytes = name.as_bytes();
        let total = prefix.len() + name_bytes.len();
        if total <= 64 {
            let mut buf = [0u8; 64];
            buf[..prefix.len()].copy_from_slice(prefix);
            buf[prefix.len()..total].copy_from_slice(name_bytes);
            if let Ok(key) = std::str::from_utf8(&buf[..total]) {
                if self.shell_state.env_vars.get(key).map(String::as_str) == Some(value) {
                    return;
                }
                self.shell_state
                    .env_vars
                    .insert(key.to_string(), value.to_string());
                return;
            }
        }
        let prefix_str = std::str::from_utf8(prefix).unwrap_or_default();
        let key = format!("{prefix_str}{name}");
        if self.shell_state.env_vars.get(&key).map(String::as_str) == Some(value) {
            return;
        }
        self.shell_state.env_vars.insert(key, value.to_string());
    }
}

fn format_usize_to_buf(mut n: usize, buf: &mut [u8; 20]) -> &str {
    let mut pos = buf.len();
    loop {
        pos -= 1;
        buf[pos] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    std::str::from_utf8(&buf[pos..]).unwrap_or("0")
}
