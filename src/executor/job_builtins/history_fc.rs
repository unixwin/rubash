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
}

mod fc;
