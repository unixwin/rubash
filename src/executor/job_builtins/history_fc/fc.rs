use super::super::*;

impl Executor {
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
                delete_selection,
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
                            if delete_selection {
                                shell.lines_this_session =
                                    shell.lines_this_session.saturating_sub(1);
                            }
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
                // fc.def fc_builtin: -D acts on the post-pop offsets after a
                // successful edit, even if the editor emptied the file.
                if delete_selection {
                    if let Some(session) = session.as_ref() {
                        let mut shell = session.borrow_mut();
                        if end < shell.entries.len() {
                            shell.entries.drain(start..=end);
                            shell.timestamps.drain(start..=end);
                            shell.lines_this_session =
                                shell.lines_this_session.saturating_sub(end - start + 1);
                        }
                    }
                }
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
                        shell.record(&edited, control, ignore, histsize, comment_char_armed)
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
                        shell.record(&command, control, ignore, histsize, comment_char_armed)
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
