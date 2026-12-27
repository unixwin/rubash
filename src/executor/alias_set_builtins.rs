use super::*;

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

    pub(in crate::executor) fn execute_set(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let bare_listing = cmd.words.len() == 1;
        // rubash#1569: the bare listing renders the bindings
        // underneath this command's own tempenv frame. Only bare `set`
        // (zero operands) consumes `underlay` and `dynamic_set_views`.
        let underlay = if bare_listing {
            self.tempenv_listing_underlay()
        } else {
            crate::shell::var_table::TempenvListingUnderlay::new()
        };
        // builtins/set.def:210 routes `-o history` through bash_set_history;
        // when THIS command flipped the option ON (the fast `-o` arm in
        // shell_options.rs already fired its own hook and would have made
        // the prior state read on), the FLAG_ON re-arm load runs.
        let history_prior = self.shell_state.env_vars.shell_option_enabled("history");
        let mut o_writes: Vec<(String, bool)> = Vec::new();
        let dynamic_set_views = if bare_listing {
            self.dynamic_set_views()
        } else {
            Vec::new()
        };
        let status = {
            let Some(row) = super::builtin_table::builtin_table_row("set") else {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "set row missing from BUILTIN_TABLE",
                )
                .into());
            };
            let mut diag = super::builtin_diag::Diag::new(row, &mut stderr);
            let status = crate::builtins::set::set_with_io_and_o_writes(
                row,
                &cmd.words[1..],
                &mut self.shell_state.env_vars,
                &mut diag,
                &mut stdout,
                &underlay,
                &dynamic_set_views,
                &|| {
                    Self::render_function_set_views(
                        &self.shell_state.functions,
                        &self.shell_state.function_def_infos,
                    )
                },
                &mut o_writes,
            );
            diag.flush_with(|| self.diagnostic_prolog());
            status?
        };
        if !history_prior && self.shell_state.env_vars.shell_option_enabled("history") {
            self.reload_history_file_on_rearm();
        }
        // GNU builtins/set.def:476-491 set_minus_o_option invokes the
        // vi/emacs setter (set.def:424-447 set_edit_mode) on EVERY
        // `-o` write via SET_BINARY_O_OPTION_VALUE (set.def:247-249):
        // a FLAG_ON write runs rl_variable_bind("editing-mode", name)
        // whether or not the option cell transitioned, and a FLAG_OFF
        // write never touches the variable. Replay the writes
        // set_with_io reported, in operand order — the same funnel
        // the shopt door replays (rubash#2435). A before/after state
        // diff cannot see a redundant write whose cell was already on
        // (rubash#2448).
        for (name, enabled) in &o_writes {
            if *enabled && (name == "vi" || name == "emacs") {
                self.bind_registry()
                    .borrow_mut()
                    .set_readline_variable("editing-mode", name);
            }
            // flags.c:257: changing the `m` flag calls set_job_control,
            // so a monitor write moves the job_control variable
            // (jobs.c:223) with the flag — replayed here in write
            // order, last write wins, exactly like the option cell
            // itself (rubash#2487).
            if name == "monitor" {
                self.shell_state.job_control.set(*enabled);
            }
            // flags.c:226: change_flag('i') flips forced_interactive
            // — reachable only inside an inline `-o` operand
            // (`set -ovi`; a standalone ±i is refused by the
            // pre-scan). The state lives on ShellState beside the
            // invocation bit, and `$-` renders from it
            // (rubash#2961).
            if name == "forced_interactive" {
                self.shell_state.forced_interactive = *enabled;
            }
        }
        // The no-argument listing's function half (print_func_list,
        // rubash#1056/#1260) prints inside print_shell_variables from
        // the function_set_views supplied above, so every route to the
        // enumerator — bare `set` here and bare `declare` alike —
        // carries it (rubash#3487).
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        self.load_history_file_if_needed();
        // GNU set.def returns EX_USAGE (258 > EX_SHERRBASE) for invalid
        // options/option names; execute_cmd.c:4888 sets special_builtin_failed
        // for `set` (a POSIX special builtin). Rubash's set_with_io returns
        // the converted status (EX_BADUSAGE = 2); mark the failure so the
        // POSIX non-interactive shell exits.
        if status == crate::builtins::set::EX_USAGE {
            self.special_builtin_failed.set(true);
        }
        Ok(status)
    }

    /// builtins/set.def:456-472 bash_set_history, the FLAG_ON arm: applying
    /// `set -o history` re-arms recording and then runs
    /// `if (history_lines_this_session == 0) load_history();` — the session
    /// resumes from $HISTFILE when nothing has been recorded yet. There is
    /// NO already-loaded guard on GNU's arm: re-arming after a startup-file
    /// opt-out re-reads the file onto the startup-loaded list (verified
    /// bash 5.3.20: rcfile `set +o history`, prompt `set -o history`,
    /// `history` lists the seeded file twice — the startup load plus this
    /// re-arm load). The separate first-arm rule below (load_history_file_
    /// if_needed, rubash#1668) keeps its own already-loaded guard; this arm
    /// must not inherit it (niubash#660 resume semantics).
    pub(in crate::executor) fn reload_history_file_on_rearm(&mut self) {
        let Some(session) = self.ensure_session_history() else {
            return;
        };
        if session.borrow().lines_this_session != 0 {
            return;
        }
        let Some(path) = self.get_env("HISTFILE").map(String::from) else {
            return;
        };
        if path.is_empty() {
            return;
        }
        // bashhist.c:323-328 load_history: the HISTSIZE/HISTFILESIZE
        // defaults and the sv_histsize("HISTFILESIZE") truncation run on
        // every load, then the file is read into the list.
        if self.get_env("HISTSIZE").is_none() {
            self.set_env("HISTSIZE", "500");
        }
        if self.get_env("HISTFILESIZE").is_none() {
            if let Some(histsize) = self.get_env("HISTSIZE").map(String::from) {
                self.set_env("HISTFILESIZE", &histsize);
            }
        }
        let resolved = self.resolve_shell_path(&path);
        let write_ts = self.get_env("HISTTIMEFORMAT").is_some();
        if let Some(max) = crate::history::SessionHistory::size_limit(self.get_env("HISTFILESIZE"))
        {
            let _ = session
                .borrow_mut()
                .truncate_file(&resolved.to_string_lossy(), max, write_ts);
        }
        if resolved.exists() {
            let histsize = crate::history::SessionHistory::size_limit(self.get_env("HISTSIZE"));
            let mut shell = session.borrow_mut();
            shell.histfile_loaded = true;
            // sv_histtimefmt's comment-char arming is sticky (rubash#3535):
            // a HISTTIMEFORMAT bound and unset earlier in the session
            // still arms this load's timestamp recognition.
            let comment_armed = self.shell_state.history_comment_char_armed || write_ts;
            let _ = shell.load_file_with_arming(
                &resolved.to_string_lossy(),
                histsize,
                write_ts,
                comment_armed,
            );
        }
    }

    /// bashhist.c load_history: the first "set -o history" in a session
    /// reads HISTFILE into the list (only when no lines have been recorded
    /// yet and the file has not already been loaded).
    pub(in crate::executor) fn load_history_file_if_needed(&mut self) {
        if !self.shell_state.env_vars.shell_option_enabled("history") {
            return;
        }
        // builtins/set.def bash_set_history reaches load_history with
        // whatever list the shell has; a shell that has not touched
        // history yet (the non-interactive stdin driver installs no
        // session up front) still loads, so create the list on demand
        // under the history builtin's rule (rubash#1668).
        let Some(session) = self.ensure_session_history() else {
            return;
        };
        let needs_load = {
            let shell = session.borrow_mut();
            !shell.histfile_loaded && shell.lines_this_session == 0
        };
        if !needs_load {
            return;
        }
        let Some(path) = self.get_env("HISTFILE") else {
            return;
        };
        let histsize = crate::history::SessionHistory::size_limit(self.get_env("HISTSIZE"));
        // The load reads with the caller's current comment-char arming
        // (rubash#1669), like any other history file read — including
        // the sticky arming an earlier HISTTIMEFORMAT bind left behind
        // (rubash#3535).
        let timestamps_armed = self.get_env("HISTTIMEFORMAT").is_some();
        let comment_armed = self.shell_state.history_comment_char_armed || timestamps_armed;
        let mut shell = session.borrow_mut();
        shell.histfile_loaded = true;
        let _ = shell.load_file_with_arming(path, histsize, timestamps_armed, comment_armed);
    }

    /// flags.c:257: a `set -m`/`set +m` write routes through
    /// set_job_control, so the job_control variable (jobs.c:223)
    /// shadows the monitor flag. The fast set arms apply the flag
    /// directly on env_vars without reporting the write (the full
    /// path reports it through o_writes and execute_set replays it);
    /// when the words wrote monitor, re-read the resulting flag into
    /// the variable (rubash#2487).
    fn sync_job_control_after_fast_set(&mut self, args: &[String]) {
        if set_words_write_monitor(args) {
            let enabled = self.shell_state.env_vars.shell_option_enabled("monitor");
            self.shell_state.job_control.set(enabled);
        }
    }

    pub(in crate::executor) fn execute_set_command(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        // GNU execute_cmd.c:5584 execute_builtin_or_function runs
        // do_redirections BEFORE the builtin (a failed redirect reports
        // EX_REDIRFAIL without running it); the buffered builtin applies
        // those redirect side effects in write_buffered_builtin_output.
        // The fast paths below used to return without it, silently
        // dropping `set ... > f` (no file, no error -- rubash#1020).
        // Routing every redirected `set` to the full path instead is
        // wrong: the full set_with_io never assigns positional params,
        // so `set -- -a -b > f` would lose $@. Route every fast path
        // through the same redirect application the slow path uses;
        // with no redirects it is a proven no-op skip.
        if cmd.words.get(1).map(String::as_str) == Some("--") {
            self.write_buffered_builtin_output(cmd, &[], &[])?;
            if self.last_builtin_write_failed.get() {
                self.exit_code = 1;
                return Ok(());
            }
            self.shell_state.dollar_vars_changed_by_set = true;
            let new_params = &cmd.words[2..];
            let params = &mut self.shell_state.positional_params;
            let shared = params.len().min(new_params.len());
            for (dst, src_word) in params[..shared].iter_mut().zip(&new_params[..shared]) {
                dst.clone_from(src_word);
            }
            if new_params.len() < params.len() {
                params.truncate(new_params.len());
            } else if new_params.len() > params.len() {
                params.extend(new_params[shared..].iter().cloned());
            }
            self.shell_state.positional_offset = 0;
            self.exit_code = 0;
            return Ok(());
        }
        if self.shell_state.env_vars.shell_option_enabled("restricted")
            && cmd.words[1..]
                .iter()
                .any(|word| word.starts_with('+') && word[1..].chars().any(|flag| flag == 'r'))
        {
            self.exit_code = self.execute_set(cmd)?;
            return Ok(());
        }
        if self.apply_simple_set_flags(&cmd.words[1..]) {
            self.sync_job_control_after_fast_set(&cmd.words[1..]);
            self.write_buffered_builtin_output(cmd, &[], &[])?;
            self.exit_code = 0;
            return Ok(());
        }
        if self.apply_set_positional_operands(&cmd.words[1..]) {
            self.sync_job_control_after_fast_set(&cmd.words[1..]);
            self.write_buffered_builtin_output(cmd, &[], &[])?;
            self.exit_code = 0;
            return Ok(());
        }
        self.exit_code = self.execute_set(cmd)?;
        Ok(())
    }
}

/// Whether a `set` command's words write the monitor option, in the
/// restricted grammars the two fast arms accept: leading flag words
/// (a `-o`/`+o` word consumes the next word as the option name) up to
/// the first positional word, `--`, or `-` — exactly the prefix each
/// fast arm applies before it claims the command (rubash#2487).
fn set_words_write_monitor(args: &[String]) -> bool {
    let mut index = 0;
    while let Some(word) = args.get(index) {
        if word == "--" || word == "-" {
            break;
        }
        let Some(body) = word.strip_prefix('-').or_else(|| word.strip_prefix('+')) else {
            break;
        };
        if body.is_empty() {
            break;
        }
        if body == "o" {
            if args.get(index + 1).map(String::as_str) == Some("monitor") {
                return true;
            }
            index += 2;
            continue;
        }
        let mut chars = body.chars().peekable();
        while let Some(flag) = chars.next() {
            if flag == 'm' {
                return true;
            }
            if flag == 'o' && chars.peek().is_none() {
                // set.def's `o` branch: the option name is the next
                // word (trailing characters of this word would be
                // applied as further flags, a shape the fast arms
                // reject to the full path anyway).
                if args.get(index + 1).map(String::as_str) == Some("monitor") {
                    return true;
                }
            }
        }
        index += 1;
    }
    false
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
