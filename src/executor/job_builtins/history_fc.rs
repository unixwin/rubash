use super::*;
use std::io::Write;

impl Executor {
    pub(in crate::executor) fn execute_history(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let args = &cmd.words[1..];
        // builtins/history.def: The history builtin works for file I/O
        // (-r/-w/-a/-n) and listing even without `set -o history`.
        // remember_on_history only controls automatic recording. Create
        // a session history on demand so the builtin can read/list —
        // but only when no host provider is installed: an installed
        // provider IS the history list (the host owns interactive
        // history), so an auto-created empty session must not shadow
        // it (Executor::ensure_session_history owns the rule).
        self.ensure_session_history();
        if let Some(session) = self.shell_state.session_history.clone() {
            // The shell's own session history (scripts that ran
            // "set -o history") takes precedence over the host provider.
            let status = crate::executor::history_exec::execute_history_session(
                self,
                args,
                session,
                &mut stdout,
                &mut stderr,
            )?;
            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
            return Ok(status);
        }
        let provider = self.history_provider.as_ref().cloned();
        if let Some(provider) = provider {
            // rubash#2007: the display base is host list state (readline
            // history.c:113 history_base; a stifled store advances it like
            // stifle_history/add_history, history.c:389-404,675-698), so the
            // provider contract carries it — the trait default is the
            // unstifled 1. Both the display numbering and the positive
            // `history -d' operands (history.def:203-216,243-260) are
            // history_base-based.
            let provider_history_base = provider.borrow_mut().history_base();
            // Detect history file I/O modes (-a/-n/-r/-w) and optional -c.
            let mut has_io = false;
            let mut do_append = false;
            let mut do_read_new = false;
            let mut do_read = false;
            let mut do_write = false;
            let mut do_clear = false;
            let mut file_arg: Option<String> = None;
            {
                let mut idx = 0;
                while let Some(arg) = args.get(idx) {
                    if arg == "--" {
                        idx += 1;
                        break;
                    }
                    if !arg.starts_with('-') || arg == "-" {
                        break;
                    }
                    for option in arg[1..].chars() {
                        match option {
                            'a' => {
                                has_io = true;
                                do_append = true;
                            }
                            'n' => {
                                has_io = true;
                                do_read_new = true;
                            }
                            'r' => {
                                has_io = true;
                                do_read = true;
                            }
                            'w' => {
                                has_io = true;
                                do_write = true;
                            }
                            'c' => {
                                do_clear = true;
                            }
                            _ => {}
                        }
                    }
                    idx += 1;
                }
                if has_io {
                    file_arg = args.get(idx).cloned();
                }
                // GNU history.def:145: only one of -anrw may be given.
                let io_flags = [do_append, do_read_new, do_read, do_write]
                    .iter()
                    .filter(|flag| **flag)
                    .count();
                if io_flags > 1 {
                    writeln!(
                        stderr,
                        "{}history: cannot use more than one of -anrw",
                        self.diagnostic_prefix()
                    )?;
                    self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                    return Ok(1);
                }
            }

            if has_io {
                let from_histfile = file_arg.is_none();
                // builtins/history.def history_builtin: the
                // null-filename block prints its diagnostic and returns
                // `interactive ? EXECUTION_SUCCESS : EXECUTION_FAILURE'
                // (shell.c:143 `interactive'; rubash#1830) — the
                // engine's interactive_reader_session predicate.
                let null_filename_status = if self.interactive_reader_session() {
                    0
                } else {
                    1
                };
                let Some(file) = file_arg.or_else(|| self.get_env("HISTFILE").map(String::from))
                else {
                    // builtins/history.def history_builtin file branch:
                    // no operand and $HISTFILE unset is the `parameter
                    // null or not set' diagnostic (rubash#1633).
                    writeln!(
                        stderr,
                        "{}history: HISTFILE: parameter null or not set",
                        self.diagnostic_prefix()
                    )?;
                    self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                    return Ok(null_filename_status);
                };
                if file.is_empty() {
                    // builtins/history.def: a null $HISTFILE and an
                    // explicitly empty operand are distinct diagnostics
                    // (rubash#1289 B3, rubash#1633).
                    writeln!(
                        stderr,
                        "{}history: {}",
                        self.diagnostic_prefix(),
                        if from_histfile {
                            "HISTFILE: parameter null or not set"
                        } else {
                            "empty filename"
                        }
                    )?;
                    self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                    return Ok(null_filename_status);
                }
                // The resolved filename names a real file: fold a
                // stored E400 pair to the raw char before every
                // provider call and diagnostic below (rubash#3076;
                // twin of the history_exec.rs resolution point).
                let file = crate::executor::substitution_metadata::fold_literal_char_escapes(&file);
                // niubash#646: sv_histtimefmt (variables.c:6168-6177) arms
                // the file faces whenever HISTTIMEFORMAT exists as a
                // variable (`history_write_timestamps = (v != 0)`), and
                // the effective stamps come from the host's
                // entry_timestamps channel or the engine's dispatch-time
                // ledger. Fetched before the scoped borrows below — and
                // after a `-c` clears the list, so a stamp slice never
                // outlives the list it ran parallel to.
                if do_clear {
                    provider.borrow_mut().clear()?;
                    // `-c` empties entries and timestamps together
                    // (builtins/history.def:185); the ledger follows.
                    self.sync_provider_stamp_ledger();
                    let _ = std::fs::write(&file, "");
                }
                let write_ts = self.get_env("HISTTIMEFORMAT").is_some();
                let io_stamps = if write_ts {
                    self.provider_history_stamps().unwrap_or_default()
                } else {
                    Vec::new()
                };
                // The file modes report through the builtin's own
                // diagnostic surface, exactly like the session path in
                // history_exec.rs: an io failure is a builtin outcome
                // with status 1, never an executor error leaking the
                // bare io text out of the builtin (rubash#1830 —
                // `history -a <missing-dir>/f` through a host provider
                // surfaced as just `No such file or directory`).
                if do_append {
                    // histfile.c:815 history_append: with
                    // history_write_timestamps a stamped entry is two file
                    // lines (`#<epoch>` then the command). The plain call
                    // below is the unarmed legacy path — byte-identical
                    // to the trait default.
                    let outcome = if write_ts {
                        provider
                            .borrow_mut()
                            .append_history_timestamped(&file, &io_stamps)
                    } else {
                        provider.borrow_mut().append_history(&file)
                    };
                    if let Err(err) = outcome {
                        // bashhist.c:450 maybe_append_history: the
                        // `cannot create' line belongs to the branch
                        // where the target does not exist (stat ->
                        // ENOENT, the pre-create open fails); every
                        // other append failure stays silent. The
                        // portable form of that condition is the
                        // error's NotFound kind.
                        if err.kind() == std::io::ErrorKind::NotFound {
                            writeln!(
                                stderr,
                                "{}history: {file}: cannot create: {}",
                                self.diagnostic_prefix(),
                                crate::posix_errors::message(&err)
                            )?;
                        }
                        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                        return Ok(1);
                    }
                }
                if do_read_new {
                    let outcome = provider.borrow_mut().read_new_history(&file);
                    if outcome.is_err() {
                        // GNU read failures are silent: the
                        // read-error report in builtins/history.def
                        // is wrapped in `#if 0' in both the RFLAG
                        // branch (history.def:303) and the NFLAG
                        // branch (history.def:322), so -r/-n return
                        // EXECUTION_FAILURE with no diagnostic
                        // (rubash#1852).
                        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                        return Ok(1);
                    }
                    // The list grew by the file's new entries; the ledger
                    // fills their read-time stamps (histfile.c add_history
                    // → hist_inittime; per-entry file stamp parsing through
                    // a provider is the host's niubash#622 read face).
                    self.sync_provider_stamp_ledger();
                }
                if do_read {
                    let outcome = provider.borrow_mut().read_history(&file);
                    if outcome.is_err() {
                        // Silent, like -n above (rubash#1852).
                        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                        return Ok(1);
                    }
                    self.sync_provider_stamp_ledger();
                }
                if do_write {
                    // histfile.c:738 history_write_slow: with
                    // history_write_timestamps each entry that HAS a stamp
                    // is preceded by its `#<epoch>` line; HISTFILESIZE
                    // still counts command lines (histfile.c:633). The
                    // plain call is the unarmed legacy path — a store that
                    // has not opted into the stamp channel must not find
                    // `#<epoch>` side lines its reader would swallow as
                    // entries (the niubash#646 file-face blocker).
                    let outcome = if write_ts {
                        provider
                            .borrow_mut()
                            .write_history_timestamped(&file, &io_stamps)
                    } else {
                        provider.borrow_mut().write_history(&file)
                    };
                    if outcome.is_err() {
                        // GNU write_history failures are silent
                        // (histfile.c history_do_write returns the
                        // errno unreported).
                        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                        return Ok(1);
                    }
                }
                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                return Ok(0);
            }

            let clear = do_clear || args.iter().any(|arg| arg == "-c" || arg == "-pc");
            let save = args.iter().position(|arg| arg == "-s" || arg == "-ps");
            let delete = args.iter().position(|arg| arg == "-d");
            // niubash#646: display_history renders the entry stamps only
            // when HISTTIMEFORMAT is set AND non-empty
            // (builtins/history.def:400 `histtimefmt && *histtimefmt`),
            // while sv_histtimefmt arms the file faces on the variable's
            // bare existence (variables.c:6168-6177) — the same split the
            // session path keeps in history_exec.rs.
            let time_format = self
                .get_env("HISTTIMEFORMAT")
                .filter(|format| !format.is_empty())
                .map(str::to_string);
            let entries = if clear {
                provider.borrow_mut().clear()?;
                // builtins/history.def:185: -c clears entries and
                // timestamps together; the ledger follows.
                self.sync_provider_stamp_ledger();
                Vec::new()
            } else if let Some(index) = save {
                let command = args[index + 1..].join(" ");
                if !command.is_empty() {
                    provider.borrow_mut().append(command)?;
                    // The -s push is an add_history: its stamp is the add
                    // time (readline/history.c hist_inittime).
                    self.sync_provider_stamp_ledger();
                }
                Vec::new()
            } else if let Some(index) = delete {
                let mut entries = provider.borrow_mut().entries()?;
                // GNU 5.3 history.def:190-222: `history -d start-end`
                // deletes the INCLUSIVE range. The separator scan starts
                // after a leading '-' (so `-2-4` is start -2, end 4);
                // negative numbers count back from the end of the list
                // (-1 is the last entry), positive numbers are the
                // displayed numbers (offset by history_base = 1).
                // remove_history_range (lib/readline/history.c) silently
                // refuses first > last and out-of-range positions.
                let history_number = |text: &str| -> Option<i128> {
                    let value: i128 = text.parse().ok()?;
                    let length = entries.len() as i128;
                    if text.starts_with('-') && value < 0 {
                        Some(value + length)
                    } else if value > 0 {
                        // Positive operands are display numbers, offset by
                        // history_base (history.def:243-260) — the provider
                        // base, not a hard-wired 1 (rubash#2007).
                        Some(value - provider_history_base as i128)
                    } else {
                        Some(0)
                    }
                };
                if let Some(arg) = args.get(index + 1) {
                    let search_from = if arg.starts_with('-') { 1 } else { 0 };
                    let range_pos = arg[search_from..].find('-').map(|pos| pos + search_from);
                    if let Some(pos) = range_pos {
                        let (start_text, end_text) = (&arg[..pos], &arg[pos + 1..]);
                        match (history_number(start_text), history_number(end_text)) {
                            (Some(start), Some(end))
                                if start >= 0
                                    && end >= 0
                                    && (start as usize) < entries.len()
                                    && (end as usize) < entries.len()
                                    && start <= end =>
                            {
                                entries.drain(start as usize..=end as usize);
                                // The stamp ledger mirrors the exact index
                                // surgery: remove_history_range moves the
                                // HIST_ENTRY structs with their timestamp
                                // fields intact (lib/readline/history.c),
                                // so survivors keep their own stamps.
                                {
                                    let mut ledger = self.provider_stamp_ledger.borrow_mut();
                                    if (start as usize) < ledger.len() {
                                        let last = (end as usize).min(ledger.len() - 1);
                                        ledger.drain(start as usize..=last);
                                    }
                                }
                                provider.borrow_mut().replace(entries.clone())?;
                                self.sync_provider_stamp_ledger();
                            }
                            _ => {
                                writeln!(
                                    stderr,
                                    "{}history: {arg}: history position out of range",
                                    self.diagnostic_prefix()
                                )?;
                                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                                return Ok(1);
                            }
                        }
                    } else if let Some(value) = history_number(arg) {
                        if value >= 0 && (value as usize) < entries.len() {
                            entries.remove(value as usize);
                            // Ledger mirror: the removed entry's stamp goes
                            // with it; the survivors' stamps travel with
                            // their entries (remove_history_range keeps the
                            // timestamp fields attached).
                            {
                                let mut ledger = self.provider_stamp_ledger.borrow_mut();
                                if (value as usize) < ledger.len() {
                                    ledger.remove(value as usize);
                                }
                            }
                            provider.borrow_mut().replace(entries.clone())?;
                            self.sync_provider_stamp_ledger();
                        } else {
                            writeln!(
                                stderr,
                                "{}history: {arg}: history position out of range",
                                self.diagnostic_prefix()
                            )?;
                            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                            return Ok(1);
                        }
                    }
                }
                Vec::new()
            } else {
                provider.borrow_mut().entries()?
            };
            let mut surplus = false;
            // niubash#646: the stamps behind the listing come from the
            // host's entry_timestamps channel (niubash#622) or, when that
            // is not carrying stamps, the engine's dispatch-time ledger —
            // synced here so entries the engine never observed (loaded
            // before the first dispatch) still carry their read-time
            // stamps, the histfile.c add_history shape, instead of
            // rendering stamp-less (`??`).
            let stamps = if time_format.is_some() {
                self.provider_history_stamps().unwrap_or_default()
            } else {
                Vec::new()
            };
            let status = crate::builtins::history::execute_with_history(
                args,
                &self.diagnostic_prefix(),
                &entries,
                provider_history_base,
                time_format.as_deref(),
                &stamps,
                &self.shell_state.env_vars,
                &mut stdout,
                &mut stderr,
                &mut surplus,
            )?;
            if surplus {
                // rubash#1660: no_args DISCARD (see history_exec.rs).
                self.raise_evalerror_abort();
                self.evalerror_exit_toomany_pending.set(true);
            }
            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
            return Ok(status);
        }
        let (status, surplus) = crate::builtins::history::execute_with_io(
            args,
            &self.diagnostic_prefix(),
            &mut stderr,
        )?;
        if surplus {
            // rubash#1660: no_args DISCARD (see history_exec.rs).
            self.raise_evalerror_abort();
            self.evalerror_exit_toomany_pending.set(true);
        }
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        Ok(status)
    }

    pub(in crate::executor) fn execute_fc(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let posix_mode = self
            .get_env("__RUBASH_POSIX_MODE")
            .map(|v| v == "1")
            .unwrap_or(false);
        let session = self.shell_state.session_history.clone();
        let result = if let Some(session) = session.as_ref() {
            let (entries, base, last_added) = {
                let shell = session.borrow();
                (shell.entries.clone(), shell.base, shell.last_line_added)
            };
            // fc.def:334: rh = remember_on_history (the `history` set -o
            // option; on for interactive shells).
            let remember = self.shell_state.env_vars.shell_option_enabled("history");
            crate::builtins::fc::execute_with_history(
                &cmd.words[1..],
                &self.diagnostic_prefix(),
                entries,
                base,
                last_added,
                remember,
                posix_mode,
                &mut stdout,
                &mut stderr,
            )?
        } else {
            // fc.def:328-335 over the host store: the provider path
            // mirrors the interactive shapes the formula was written for.
            // rh (remember_on_history) is ON — the bridge replaces the
            // engine's interactive recording, which init_interactive arms
            // unconditionally (shell.c:1830-1842 `remember_on_history =
            // enable_history_list`, default 1); the host recorded the
            // submitted line before dispatch (the contract's
            // save-at-accept shape), so whether the in-flight line is
            // actually IN the list comes from the provider's
            // last_line_added channel (bashhist.c:174, set by
            // really_add_history:957-964) instead of a hard-wired false —
            // that hard-wiring is what let `fc -l` list the fc line
            // itself and the whole history (rubash#2006). history_base is
            // host list state (rubash#2007). Both trait channels default
            // to the GNU C initializers, so providers predating the
            // contract keep compiling and behave as before.
            let (provider_entries, provider_base, provider_last_added) =
                match self.history_provider.as_ref() {
                    Some(provider) => {
                        let mut p = provider.borrow_mut();
                        let entries = p.entries()?;
                        (entries, p.history_base(), p.last_line_added())
                    }
                    None => (Vec::new(), 1, false),
                };
            crate::builtins::fc::execute_with_history(
                &cmd.words[1..],
                &self.diagnostic_prefix(),
                provider_entries,
                provider_base,
                provider_last_added,
                true,
                posix_mode,
                &mut stdout,
                &mut stderr,
            )?
        };
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        match result {
            crate::builtins::fc::FcResult::EditWith {
                editor,
                start,
                end,
                rev,
                drop_last_entry,
            } => {
                // fc.def edit_and_execute_command: write the selected
                // entries to a temp file, run the editor with inherited
                // stdio, read the result back, remember and execute it.
                // The fc-line deletion (fc.def:403-421) happens first:
                // EditWith indices address the post-deletion list. An
                // empty selection still runs the editor on an empty
                // file, exactly like GNU (#1117).
                if drop_last_entry {
                    if let Some(session) = session.as_ref() {
                        let mut shell = session.borrow_mut();
                        if !shell.entries.is_empty() {
                            shell.entries.pop();
                            shell.timestamps.pop();
                        }
                    } else {
                        // fc.def:403-405 bash_delete_last_history
                        // (bashhist.c:392-417) deletes from THE history
                        // list; with no engine session the provider IS
                        // that list (rubash#2006) — drop the fc line the
                        // same way the session path pops above.
                        self.history_provider_drop_last();
                    }
                }
                let indices: Vec<usize> = if rev {
                    (start..=end).rev().collect()
                } else {
                    (start..=end).collect()
                };
                let session_entries: Vec<String> = session
                    .as_ref()
                    .map(|s| s.borrow().entries.clone())
                    .unwrap_or_default();
                let selected: Vec<String> = indices
                    .iter()
                    .filter(|i| **i < session_entries.len())
                    .map(|i| session_entries[*i].clone())
                    .collect();
                let editor_name = editor
                    .or_else(|| self.get_env("FCEDIT").map(String::from))
                    .or_else(|| self.get_env("EDITOR").map(String::from))
                    .unwrap_or_else(|| String::from("vi"));
                // fc.def: sh_mktmpfp ("bash-fc", MT_USERANDOM|MT_USETMPDIR)
                // -- a six-character random suffix, created exclusively.
                let file_text = if selected.is_empty() {
                    String::new()
                } else {
                    selected.join("\n") + "\n"
                };
                let mut path = std::env::temp_dir();
                let mut rng_state = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos() as u64)
                    .unwrap_or(0x9e37_79b9_7f4a_7c15)
                    ^ (std::process::id() as u64).rotate_left(17)
                    | 1;
                let mut created = false;
                for _ in 0..16 {
                    let suffix: String = (0..6)
                        .map(|_| {
                            // xorshift64*; take a letter/digit like mkstemp.
                            rng_state ^= rng_state >> 12;
                            rng_state ^= rng_state << 25;
                            rng_state ^= rng_state >> 27;
                            let v = (rng_state.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 58) as u8;
                            match v % 62 {
                                0..=25 => char::from(b'a' + v % 62),
                                26..=51 => char::from(b'A' + v % 62 - 26),
                                _ => char::from(b'0' + v % 62 - 52),
                            }
                        })
                        .collect();
                    path.push(format!("bash-fc.{suffix}"));
                    match std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&path)
                    {
                        Ok(mut file) => {
                            created = file.write_all(file_text.as_bytes()).is_ok();
                            break;
                        }
                        Err(_) => {
                            path.pop();
                        }
                    }
                }
                if !created {
                    writeln!(
                        stderr,
                        "{pfx}fc: cannot open temp file",
                        pfx = self.diagnostic_prefix(),
                    )?;
                    self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                    return Ok(1);
                }
                // fc.def edit_and_execute_command: the editor string is
                // a shell COMMAND LINE run through parse_and_execute with
                // the temp file appended (sprintf "%s %s", ename, fn) —
                // builtins, functions and multi-word editors all work
                // (`fc -e :`, `fc -e 'sed -i s/a/b/'`), and any failure
                // makes fc fail with EXECUTION_FAILURE (#1117).
                let editor_line = format!("{editor_name} {}", path.display());
                let editor_tokens = crate::lexer::tokenize(&editor_line);
                let mut editor_ast = crate::parser::parse_with_options(
                    &editor_tokens,
                    crate::parser::ParseLoopOptions {
                        stray_close_is_error: true,
                        diagnostic_text: None,
                        source_text: Some(editor_line.as_str().into()),
                        source_line_offset: 0,
                    },
                );
                self.apply_command_output_redirects(cmd, &mut editor_ast)?;
                let editor_result = self.with_compound_output_redirects(cmd, |executor| {
                    executor.execute_ast(&editor_ast)
                });
                let editor_status = self.exit_code;
                match editor_result {
                    Ok(()) if editor_status == 0 => {}
                    Ok(()) => {
                        let _ = std::fs::remove_file(&path);
                        self.exit_code = 1;
                        return Ok(1);
                    }
                    Err(ExecuteError::ExitCode(code)) => {
                        let _ = std::fs::remove_file(&path);
                        return Err(ExecuteError::ExitCode(code));
                    }
                    Err(_) => {
                        let _ = std::fs::remove_file(&path);
                        self.exit_code = 1;
                        return Ok(1);
                    }
                }
                let edited = std::fs::read_to_string(&path).unwrap_or_default();
                let _ = std::fs::remove_file(&path);
                let edited = edited.trim_end().to_string();
                if edited.is_empty() {
                    return Ok(0);
                }
                // fc.def:539: echo_input_at_read = 1 before fc_execute_file.
                // y.tab.c:5071-5075: each input line is echoed to stderr —
                // the COMMAND's stderr, so an `fc ... 2>file` redirect
                // captures the echo like any builtin diagnostic. The raw
                // eprintln! here bypassed the redirect entirely
                // (rubash#1211). The echo is written below, inside the
                // compound-redirect scope: that scope is what binds fd 2
                // to the command's redirect target, and writing before it
                // opens would lose the bytes to its truncation.
                let mut echo = Vec::new();
                for line in edited.lines() {
                    use std::io::Write as _;
                    let _ = writeln!(echo, "{line}");
                }
                if let Some(session) = session.as_ref() {
                    let control = self.get_env("HISTCONTROL").unwrap_or_default();
                    let ignore = self.get_env("HISTIGNORE").unwrap_or_default();
                    let histsize =
                        crate::history::SessionHistory::size_limit(self.get_env("HISTSIZE"));
                    // readline/history.c hist_inittime: the stamp an
                    // entry takes is armed by the first HISTTIMEFORMAT
                    // bind (rubash#3392).
                    let comment_char_armed = self.shell_state.history_comment_char_armed
                        || self.get_env("HISTTIMEFORMAT").is_some();
                    let mut shell = session.borrow_mut();
                    // The fc-line entry was already deleted above
                    // (fc.def:403-421); the executed text is remembered
                    // in its place (fc_execute_file with
                    // remember_on_history forced on, fc.def:530).
                    // fc.def:770-780 fc_replhist returns early on an
                    // empty command (`*command == '\0'`) — the empty
                    // guard lives at the fc caller, not in the shared
                    // record gate (rubash#3329).
                    let was_recorded = if edited.is_empty() {
                        false
                    } else {
                        shell.record(&edited, &control, &ignore, histsize, comment_char_armed)
                    };
                    shell.last_line_added = was_recorded;
                }
                let tokens = crate::lexer::tokenize(&edited);
                let mut ast = crate::parser::parse_with_options(
                    &tokens,
                    crate::parser::ParseLoopOptions {
                        stray_close_is_error: true,
                        diagnostic_text: None,
                        source_text: Some(edited.as_str().into()),
                        source_line_offset: 0,
                    },
                );
                self.apply_command_output_redirects(cmd, &mut ast)?;
                self.with_compound_output_redirects(cmd, |executor| {
                    // rubash#1211: the fc echo (built above) goes to fd 2
                    // as bound by this command's redirects, BEFORE the
                    // re-executed text runs — GNU's echo_input_at_read
                    // order (fc.def:539).
                    executor.write_default_stderr(&echo)?;
                    let saved_suppress = executor.suppress_debug_trap_verbose.replace(true);
                    let res = executor.execute_ast(&ast);
                    executor.suppress_debug_trap_verbose.set(saved_suppress);
                    res
                })?;
                Ok(self.exit_code)
            }
            crate::builtins::fc::FcResult::Status(status) => Ok(status),
            crate::builtins::fc::FcResult::Reexec { command } => {
                // fc -s: the substituted command is remembered (the C
                // parse_and_execute remembers it) and then executed.
                if let Some(session) = session.as_ref() {
                    let control = self.get_env("HISTCONTROL").unwrap_or_default();
                    let ignore = self.get_env("HISTIGNORE").unwrap_or_default();
                    let histsize =
                        crate::history::SessionHistory::size_limit(self.get_env("HISTSIZE"));
                    // readline/history.c hist_inittime: the stamp an
                    // entry takes is armed by the first HISTTIMEFORMAT
                    // bind (rubash#3392).
                    let comment_char_armed = self.shell_state.history_comment_char_armed
                        || self.get_env("HISTTIMEFORMAT").is_some();
                    let mut shell = session.borrow_mut();
                    // fc.def fc_replhist (766-780): for a non-empty
                    // command the executed command REPLACES the last
                    // entry — `bash_delete_last_history` runs
                    // UNCONDITIONALLY, then `maybe_add_history` adds
                    // the new command. The delete is NOT gated on
                    // `hist_last_line_added`: whenever the `fc -s`
                    // line itself was never recorded — e.g.
                    // interactively when HISTIGNORE filters it, or
                    // when the script driver takes the history-off
                    // branch (script_driver.rs:2301) — the gate left
                    // the previous entry in place and the new command
                    // was APPENDED (rubash#3391 face 2). The same
                    // unconditional delete is what GNU does interactively
                    // when HISTIGNORE filters the `fc` line itself: the
                    // previous real command is deleted and the new one
                    // takes its place (PTY probe vs GNU 5.3.20, clean
                    // HISTFILE, HISTIGNORE="fc *").
                    // `bash_delete_last_history` (bashhist.c:392) is a
                    // no-op on an empty list, hence the emptiness guard
                    // below. fc_replhist returns early on an empty command
                    // (fc.def:770-780 `*command == '\0'`) BEFORE the
                    // delete, so an empty command pops nothing and
                    // records nothing (rubash#3329).
                    let was_recorded = if command.is_empty() {
                        false
                    } else {
                        if !shell.entries.is_empty() {
                            shell.entries.pop();
                            shell.timestamps.pop();
                        }
                        shell.record(&command, &control, &ignore, histsize, comment_char_armed)
                    };
                    shell.last_line_added = was_recorded;
                }
                let tokens = crate::lexer::tokenize(&command);
                let mut ast = crate::parser::parse_with_options(
                    &tokens,
                    crate::parser::ParseLoopOptions {
                        stray_close_is_error: true,
                        diagnostic_text: None,
                        source_text: Some(command.as_str().into()),
                        source_line_offset: 0,
                    },
                );
                self.apply_command_output_redirects(cmd, &mut ast)?;
                self.with_compound_output_redirects(cmd, |executor| executor.execute_ast(&ast))?;
                Ok(self.exit_code)
            }
        }
    }
}
