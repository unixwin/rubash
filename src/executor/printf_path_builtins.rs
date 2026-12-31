use super::*;

impl Executor {
    pub(in crate::executor) fn execute_printf(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        // GNU builtins/printf.def: `printf -v name[sub]` resolves the
        // operand's subscript under the ExpandedOnce argv rules — verbatim
        // with array_expand_once, one deferred expand_subscript_string pass
        // without it (SET_VFLAGS, builtins/common.h:277-289). A failed
        // indexed subscript is an expr.c evalerror: diagnostic already
        // printed, rest of the command list discarded, status 1.
        //
        // Borrow `&cmd.words[1..]` directly on the common path, cloning only
        // when a `-v` operand actually carries an array subscript (`[`).
        let mut owned_words: Option<Vec<String>> = None;
        let mut saw_v_option = false;
        let mut saw_help_option = false;
        let mut sync_posix = false;
        {
            let slice = &cmd.words[1..];
            let mut scan = 0usize;
            while scan < slice.len() {
                let arg = &slice[scan];
                if arg == "--help" {
                    saw_help_option = true;
                    break;
                }
                if arg == "--" || !arg.starts_with('-') || arg == "-" {
                    break;
                }
                if arg == "-v" {
                    saw_v_option = true;
                    if let Some(operand) = slice.get(scan + 1) {
                        let stripped = crate::builtins::arrayref::take_arrayref_flag(operand).1;
                        if stripped == "POSIXLY_CORRECT" {
                            sync_posix = true;
                        }
                        if operand.contains('[') {
                            let oneword = self.word_is_arrayref(cmd, scan + 2);
                            let operand_owned = operand.clone();
                            match self
                                .rewrite_operand_array_subscript_flags(&operand_owned, oneword)
                            {
                                Ok(rewritten) => {
                                    let mut words = slice.to_vec();
                                    words[scan + 1] = rewritten;
                                    owned_words = Some(words);
                                }
                                Err(()) => return Ok(1),
                            }
                        }
                    }
                    break;
                }
                if let Some(fused) = arg.strip_prefix("-v") {
                    if !fused.is_empty() {
                        saw_v_option = true;
                        let stripped = crate::builtins::arrayref::take_arrayref_flag(fused).1;
                        if stripped == "POSIXLY_CORRECT" {
                            sync_posix = true;
                        }
                        if fused.contains('[') {
                            let fused_owned = fused.to_string();
                            match self.rewrite_operand_array_subscript(&fused_owned) {
                                Ok(rewritten) => {
                                    let mut words = slice.to_vec();
                                    words[scan] = format!("-v{rewritten}");
                                    owned_words = Some(words);
                                }
                                Err(()) => return Ok(1),
                            }
                        }
                        break;
                    }
                }
                scan += 1;
            }
            // Keep the full-argv POSIXLY_CORRECT scan for edge cases where
            // multiple `-v` options appear in one command (e.g. `printf -v a -v POSIXLY_CORRECT`).
            if saw_v_option && !sync_posix && slice.len() > scan + 2 {
                let mut index = scan + 1;
                while index < slice.len() {
                    let word = &slice[index];
                    let operand = if word == "-v" {
                        index += 1;
                        slice.get(index).map(String::as_str)
                    } else if let Some(fused) = word.strip_prefix("-v") {
                        (!fused.is_empty()).then_some(fused)
                    } else {
                        None
                    };
                    if let Some(operand) = operand {
                        if crate::builtins::arrayref::take_arrayref_flag(operand).1
                            == "POSIXLY_CORRECT"
                        {
                            sync_posix = true;
                            break;
                        }
                    }
                    index += 1;
                }
            }
        }
        let words: &[String] = owned_words.as_deref().unwrap_or(&cmd.words[1..]);

        // Fast path for redirect-free `printf -v ...`: stdout is guaranteed
        // empty (unless `--help` appears in the option prefix), so skip
        // `OrderedOutputLog`, `pass_boundary`, and chunk routing when stderr
        // stays empty.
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
        let has_later_help = saw_v_option
            && words
                .iter()
                .take_while(|w| w.as_str() != "--")
                .any(|w| w.as_str() == "--help");
        if saw_v_option && !saw_help_option && !has_later_help && no_redirects {
            let mut stderr = Vec::new();
            let status = match self.try_printf_element(words, &mut stderr)? {
                Some(status) => status,
                None => crate::builtins::printf::execute_with_io_and_store(
                    words.iter().map(String::as_str),
                    &mut self.shell_state.env_vars,
                    Some(&mut self.shell_state.variables),
                    &mut std::io::sink(),
                    &mut stderr,
                    None,
                )?,
            };
            if sync_posix {
                self.sync_posix_mode_from_variable();
            }
            if stderr.is_empty() {
                self.last_builtin_write_failed.set(false);
            } else {
                self.write_buffered_builtin_output(cmd, &[], &stderr)?;
            }
            if self.take_builtin_write_failed() {
                return Ok(1);
            }
            return Ok(status);
        }

        // Direct-stdout fast lane for non-`-v`, non-`--help` `printf`:
        // bypasses `OrderedOutputLog`, chunk cloning, and redirect-router
        // state cloning when stdout is error-free and either redirect-free
        // with an open stdout/file endpoint, or a single literal `>/dev/null`
        // or `>&N` file-backed dup. On any diagnostic or write failure, the
        // already-rendered result is replayed through `OrderedOutputLog`
        // without re-executing `printf` (preserving `%n` side effects).
        #[cfg(any(test, debug_assertions))]
        let write_fault_armed = crate::fault_injection::write_fault_armed();
        #[cfg(not(any(test, debug_assertions)))]
        let write_fault_armed = false;
        if !saw_v_option && !saw_help_option && !write_fault_armed {
            let direct_default_stdout = no_redirects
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
            if direct_default_stdout || fast_path.is_some() {
                let mut rendered = crate::builtins::printf::render_direct_stdout_and_store(
                    words,
                    &mut self.shell_state.env_vars,
                    Some(&mut self.shell_state.variables),
                );
                let status = rendered.status;
                if !rendered.has_error {
                    let direct_ok = if direct_default_stdout {
                        if rendered.bytes.is_empty() {
                            Ok(true)
                        } else {
                            match self.write_default_stdout(&rendered.bytes) {
                                Ok(()) => Ok(true),
                                Err(ExecuteError::BrokenPipe) => Err(ExecuteError::BrokenPipe),
                                Err(_) => Ok(false),
                            }
                        }
                    } else {
                        match fast_path {
                            Some(super::trap_stack_builtins::BufferedStdoutFastPath::DevNull) => {
                                Ok(true)
                            }
                            Some(super::trap_stack_builtins::BufferedStdoutFastPath::DupFile(
                                file_fd,
                            )) => {
                                if rendered.bytes.is_empty()
                                    || crate::fd::write_all(file_fd.handle, &rendered.bytes).is_ok()
                                {
                                    Ok(true)
                                } else {
                                    Ok(false)
                                }
                            }
                            None => Ok(false),
                        }
                    }?;
                    if direct_ok {
                        crate::builtins::printf::recycle_stream_bytes_buf(std::mem::take(
                            &mut rendered.bytes,
                        ));
                        self.last_builtin_write_failed.set(false);
                        return Ok(status);
                    }
                }
                let mut log = super::trap_stack_builtins::OrderedOutputLog::new();
                log.mark_stdout_final_bytes();
                let mut pass_boundary = log.pass_boundary_writer();
                crate::builtins::printf::flush_rendered_to_io(
                    &rendered,
                    &mut log.stdout_writer(),
                    &mut log.stderr_writer(),
                    Some(&mut pass_boundary),
                )?;
                self.write_buffered_builtin_output_chunks(cmd, &log)?;
                if self.take_builtin_write_failed() {
                    return Ok(1);
                }
                return Ok(status);
            }
        }

        // rubash#3324: run against the ordered log (#2699) and route
        // the chunks in production order — GNU line-buffers stdout
        // (shell.c:1921-1922 sh_setlinebuf), so a conversion
        // diagnostic lands between the values around it in a merged
        // stream (`printf '%d\n' 5 bad 7` -> 5, diagnostic, 0, 7).
        let mut log = super::trap_stack_builtins::OrderedOutputLog::new();
        // rubash#3921 (D1): printf's Text segments are final bytes
        // (raw_bytes inside the builtin), so the direct flush must not
        // decode the fd-1 chunks a second time. Stderr diagnostics stay
        // transport text and still decode.
        log.mark_stdout_final_bytes();
        // rubash#3453: tag each rendering pass boundary into the log —
        // the chunk route drops the passes GNU's printf.def:819
        // ferror abort never renders once an fd-1 write fails.
        let mut pass_boundary = log.pass_boundary_writer();
        let status = crate::builtins::printf::execute_with_io_and_store(
            words.iter().map(String::as_str),
            &mut self.shell_state.env_vars,
            Some(&mut self.shell_state.variables),
            &mut log.stdout_writer(),
            &mut log.stderr_writer(),
            Some(&mut pass_boundary),
        )?;
        // GNU variables.c:5820/6257-6266 sv_strict_posix via
        // builtins/printf.def:112-113: the post-bind hook is keyed on
        // the -v operand AS WRITTEN, so only a bare POSIXLY_CORRECT
        // operand re-derives the mode; an element operand's text
        // carries the subscript and matches no special variable
        // (rubash#3661).
        if sync_posix {
            self.sync_posix_mode_from_variable();
        }
        self.write_buffered_builtin_output_chunks(cmd, &log)?;
        // GNU builtins/printf.def printf_builtin returns
        // sh_chkwrite(format/operands success): a failed flush (a closed
        // stdout fd) folds the write failure into the builtin's status —
        // `exec >&-; printf "end\n"` reports
        // `printf: write error: Bad file descriptor` AND exits 1 (issue
        // #510; builtins/common.c:320-334).
        if self.take_builtin_write_failed() {
            return Ok(1);
        }
        Ok(status)
    }

    pub(in crate::executor) fn execute_exit(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<crate::builtins::exit::ExitAction, ExecuteError> {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        // builtins/exit.def:59-62: an interactive shell echoes "exit" (or
        // "logout" in a login shell) to stderr before parsing arguments;
        // CHECK_HELPOPT runs first, so `exit --help` stays silent. GNU's
        // condition is `interactive && sourcelevel == 0`: the echo is
        // suppressed while a sourced file runs (`sourcelevel > 0`), which is
        // why `bash --rcfile rc -i -c 'echo AFTER'` with `exit 3` in the rc
        // prints nothing while a reader-phase `exit 3` still echoes
        // (niubash#404). GNU's `interactive` C global is also 0 while the
        // startup files run (verified with gdb on WSL GNU 5.3.0: exit_builtin
        // in a --rcfile sees interactive=0, interactive_shell=1) and for an
        // `bash -i script` (shell.c:1715-1717 init_interactive_script ->
        // init_noninteractive zeroes interactive while interactive_shell
        // stays 1), so the echo is suppressed in those phases too
        // (rubash#297). `__RUBASH_IN_SOURCE` is the engine's sourcelevel.
        // The echo is likewise the interactive shell's OWN farewell: an
        // `exit` inside a `( )` subshell runs in the forked child and
        // prints nothing (pty-verified GNU 5.3.20: interactive `(exit 3)`
        // is silent, top-level `exit` echoes; rubash#1254) — the engine's
        // subshell_depth carries that distinction.
        if self.invocation_interactive()
            && self.get_env("__RUBASH_INTERACTIVE_FLAG_OFF").is_none()
            && self.get_env("__RUBASH_IN_SOURCE").is_none()
            && self.shell_state.subshell_depth.get() == 0
            && cmd.words.get(1).map(String::as_str) != Some("--help")
        {
            let login = self.invocation_login();
            writeln!(stderr, "{}", if login { "logout" } else { "exit" })?;
        }
        let args: Vec<&str> = cmd.words[1..].iter().map(String::as_str).collect();
        // GNU builtins/common.c:519 get_exitstat (POSIX interp 1602): a bare
        // `exit` inside a trap action exits with trap_saved_exit_value
        // (trap.c:367) — the $? saved BEFORE the trap ran; commands inside
        // the action cannot change it. The guard is the trap's recorded
        // function/source nesting level (trap.c:383): for ERR/RETURN the
        // exit must run at that level (inside a called function it is the
        // current $? instead — GNU probes 2026-10-12), while usize::MAX
        // marks the EXIT trap whose guard is open at every depth (see
        // run_exit_trap_for_status_with_output_redirects). Outside a trap
        // action it is the current $? (last_command_exit_value).
        // GNU builtins/common.c get_exitstat (bash 5.3): a leading `--` is
        // skipped before the status word, so `exit --` is argument-less for
        // this purpose — inside a trap action it exits with
        // trap_saved_exit_value exactly like a bare `exit`.
        let args_are_empty = args.is_empty() || (args.len() == 1 && args[0] == "--");
        let last_status = if args_are_empty {
            let trap_context = self.trap_saved_exit_value.is_some()
                && !self.debug_trap_running
                && (self.trap_saved_exit_context == usize::MAX
                    || (self.shell_state.function_depth + self.source_nest_depth
                        == self.trap_saved_exit_context));
            if trap_context {
                crate::builtins::exit::normalize_status(
                    self.trap_saved_exit_value.unwrap_or(self.exit_code),
                )
            } else {
                crate::builtins::exit::normalize_status(self.exit_code)
            }
        } else {
            self.exit_code
        };
        let action = if let Some(row) = super::builtin_table::builtin_table_row("exit") {
            let mut diag = super::builtin_diag::Diag::new(row, &mut stderr);
            let action = crate::builtins::exit::execute_with_io(
                row,
                &cmd.words[1..],
                last_status,
                &mut diag,
                &mut stdout,
            );
            diag.flush_with(|| self.diagnostic_prolog());
            action?
        } else {
            crate::builtins::exit::ExitAction::Exit(last_status)
        };
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        // GNU exit.def:147 (exit_or_logout -> bash_logout): once the
        // exit arguments have validated — an argument error returns in
        // GNU before bash_logout is ever reached, mirrored here by the
        // Exit arm only — a login shell sources ~/.bash_logout before
        // the exit unwinds, through the same latch the `logout` builtin
        // uses (rubash#2140). GNU's other bash_logout guards map as:
        // sourced_logout (the latch, preset on fork-copy executors so
        // pipeline/comsub faces never source) and
        // subshell_environment == 0 (flat subshells run in this
        // executor at depth > 0 and skip it, exactly as the farewell
        // echo above does).
        if matches!(action, crate::builtins::exit::ExitAction::Exit(_))
            && self.shell_state.subshell_depth.get() == 0
            && self.invocation_login()
        {
            self.source_bash_logout_once()?;
        }
        Ok(action)
    }

    /// GNU exit.def:156-166 (bash_logout): source ~/.bash_logout at
    /// most once per shell process. The caller establishes the login
    /// shape; the latch (`bash_logout_sourced`, preset by the
    /// fork-copy executor constructor) carries GNU's sourced_logout
    /// and subshell_environment guards for the cloned faces.
    fn source_bash_logout_once(&mut self) -> Result<(), ExecuteError> {
        if let Some(home) = self.shell_state.env_vars.get("HOME").cloned() {
            let logout_file = format!("{home}/.bash_logout");
            if !self.bash_logout_sourced
                && std::fs::metadata(shell_path_to_windows(
                    &logout_file,
                    &self.shell_state.env_vars,
                ))
                .is_ok()
            {
                self.bash_logout_sourced = true;
                let node = CommandNode {
                    words: vec![".".to_string(), logout_file],
                    ..Default::default()
                };
                self.execute_source_command(&node)?;
            }
        }
        Ok(())
    }

    pub(in crate::executor) fn execute_logout(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        // GNU builtins/exit.def:81 (logout_builtin): CHECK_HELPOPT runs
        // before everything else — `logout --help` prints the help,
        // returns EX_USAGE, and never exits, in login and non-login
        // shells alike (the same class execute_exit_command_word pins
        // for `exit --help`).
        if cmd.words.get(1).map(String::as_str) == Some("--help") {
            let mut stdout = Vec::new();
            crate::builtins::logout::write_help(&mut stdout)?;
            self.write_buffered_builtin_output(cmd, &stdout, &[])?;
            self.special_builtin_failed.set(true);
            return Ok(crate::builtins::exit::EX_USAGE);
        }

        // GNU builtins/exit.def:79-90 (logout_builtin): only a login shell
        // may logout; anything else reports and continues. The login
        // state the builtin sees is the EFFECTIVE one. GNU clears
        // login_shell at a real subshell boundary — execute_cmd.c:1637
        // (execute_in_subshell) and execute_cmd.c:5475
        // (execute_subshell_builtin_or_function) both run
        // `login_shell = interactive = 0` under the comment
        // "Subshells are neither login nor interactive" — so a `( )`
        // region of a login shell reports not-login and continues
        // instead of exiting as a login shell (rubash#2438). But the
        // command-substitution fork is not such a boundary:
        // subst.c:7143 command_substitute's child setup only sets
        // `interactive = 0` and ORs SUBSHELL_COMSUB into
        // subshell_environment — login_shell crosses untouched, so
        // `$(logout)` in a login shell silently exits the substitution
        // child with the last status. rubash's subshell_depth cannot
        // express the split: it is subshell_level (BASH_SUBSHELL),
        // which the comsub child increments too (rubash#403). The
        // dedicated latch subshell_login_cleared carries it instead:
        // set at the `( )` region entries, inherited by fork copies,
        // never set by a comsub boundary.
        let login_shell = self.invocation_login() && !self.shell_state.subshell_login_cleared.get();
        if !login_shell {
            let mut stderr = Vec::new();
            let status =
                crate::builtins::logout::execute_with_io(&self.diagnostic_prefix(), &mut stderr)?;
            self.write_buffered_builtin_output(cmd, &[], &stderr)?;
            return Ok(status);
        }

        // builtins/exit.def `exit_or_logout`: the interactive job
        // check runs before bash_logout — a blocked logout defers
        // with status 1 and ~/.bash_logout is not sourced
        // (rubash#2397). No banner: the typed-logout farewell echo is
        // not part of this path's current surface.
        if self.defer_exit_for_jobs(cmd, crate::shell::BuiltinDispatchClass::Logout, None)? {
            return Ok(1);
        }

        // GNU builtins/common.c:519-554 get_exitstat — the argument
        // parser exit and logout share (exit_or_logout,
        // builtins/exit.def:93-154). A leading `--` is skipped
        // (ISOPTION); the FIRST status word's numeric validity is
        // checked before the too-many arm; a bad number is
        // sh_neednumarg (common.c:182-185) and get_exitstat returns
        // EX_USAGE (258), which exit_or_logout returns untouched
        // because it exceeds EX_SHERRBASE (256) — the shell does NOT
        // exit, $? is 2, and bash_logout is never reached. The old
        // code parsed with unwrap_or(0) and exited silently
        // (rubash#2437).
        let args: Vec<&str> = cmd.words[1..].iter().map(String::as_str).collect();
        let rest: &[&str] = if args.first() == Some(&"--") {
            &args[1..]
        } else {
            &args[..]
        };
        let status = match rest.first() {
            None => self.exit_code,
            Some(word) => match super::builtin_diag::valid_number(word) {
                Some(value) => crate::builtins::exit::normalize_status(value),
                None => {
                    let mut stderr = Vec::new();
                    writeln!(
                        stderr,
                        "{}logout: {}: numeric argument required",
                        self.diagnostic_prefix(),
                        word
                    )?;
                    self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                    self.exit_code = 2;
                    // The same special-builtin failure class the exit
                    // intercept marks for this error
                    // (execute_cmd.c:4886-4888).
                    self.special_builtin_failed.set(true);
                    return Ok(2);
                }
            },
        };
        // no_args (builtins/common.c, fatal == 0): extra words after a
        // valid status word are the DISCARD class — the diagnostic,
        // set_exit_status (EX_BADUSAGE) leaves $? = 2, and the rest of
        // the current list is abandoned, exactly the vehicle
        // execute_exit_command_word arms for `exit 1 2`.
        if rest.len() > 1 {
            let mut stderr = Vec::new();
            writeln!(
                stderr,
                "{}logout: too many arguments",
                self.diagnostic_prefix()
            )?;
            self.write_buffered_builtin_output(cmd, &[], &stderr)?;
            self.exit_code = 2;
            self.raise_evalerror_abort();
            self.evalerror_exit_toomany_pending.set(true);
            return Ok(2);
        }

        // GNU exit.def:147,156-166 (exit_or_logout -> bash_logout): a
        // login shell sources ~/.bash_logout once before exiting —
        // only a validated exit reaches it (see the get_exitstat arms
        // above). bash_logout carries its own subshell guard
        // (exit.def:160: `subshell_environment == 0`): a logout that
        // exits a command-substitution child — the face whose login
        // state survives, above — must NOT source it. The fork-copy
        // executor presets the latch for exactly this, but the
        // shared-executor substitution faces run on the parent's
        // latch, so state the guard here the way execute_exit's call
        // site states its depth half: depth covers the `( )`/clone
        // boundaries, in_command_substitution covers the `$( )`
        // windows where depth is not bumped (rubash#2438).
        if self.shell_state.subshell_depth.get() == 0
            && !self.shell_state.in_command_substitution.get()
        {
            self.source_bash_logout_once()?;
        }

        // GNU exit.def:93-154 (exit_or_logout): jump_to_top_level
        // (EXITBLTIN) — the shell exits with the logout status (an
        // optional numeric argument overrides it), after the regular
        // exit trap.
        let status = self.run_exit_trap_for_status(status)?;
        Err(ExecuteError::ExitCode(status))
    }

    pub(in crate::executor) fn try_execute_dirname_fast_path(
        &mut self,
        cmd: &CommandNode,
    ) -> Option<i32> {
        let operands = simple_path_tool_operands(&cmd.words[1..])?;
        if operands.is_empty() {
            return None;
        }

        let mut stdout = Vec::new();
        for operand in operands {
            let path = self.expand_word(operand);
            stdout.extend_from_slice(dirname_value(&path).as_bytes());
            stdout.push(b'\n');
        }
        Some(self.write_path_tool_output(cmd, &stdout))
    }

    pub(in crate::executor) fn try_execute_basename_fast_path(
        &mut self,
        cmd: &CommandNode,
    ) -> Option<i32> {
        let operands = simple_path_tool_operands(&cmd.words[1..])?;
        if operands.is_empty() || operands.len() > 2 {
            return None;
        }

        let name = self.expand_word(operands[0]);
        let mut value = basename_value(&name);
        if let Some(suffix) = operands.get(1) {
            let suffix = self.expand_word(suffix);
            value = strip_basename_suffix(&value, &suffix);
        }

        let mut stdout = Vec::new();
        stdout.extend_from_slice(value.as_bytes());
        stdout.push(b'\n');
        Some(self.write_path_tool_output(cmd, &stdout))
    }

    fn write_path_tool_output(&mut self, cmd: &CommandNode, stdout: &[u8]) -> i32 {
        if self
            .write_buffered_builtin_output(cmd, stdout, &[])
            .is_err()
        {
            return 1;
        }
        0
    }

    /// `uname` / `arch` engine builtins (rubash#154). Identity is strategic
    /// information: the engine answers these itself — persona-valued fields
    /// come from `crate::executor::identity` — instead of spawning whatever
    /// `uname.exe` happens to sit on PATH (which also removes the spawn
    /// cost, #130). Full option parsing is handled in `builtins/uname.rs`.
    /// Availability follows the registry stand-down policy (rubash#2104):
    /// the caller reaches this function only when the name does not
    /// resolve, or resolves to a native image; a resolution landing on a
    /// script stands the face down so the script runs, as in GNU, where
    /// no builtin outranks the PATH hit.
    pub(in crate::executor) fn execute_identity_tool(
        &mut self,
        cmd: &CommandNode,
        tool: &str,
    ) -> i32 {
        // cmd.words are already expanded by expand_command_words (see
        // external_inner.rs), same contract as the sleep fast path.
        let output = match tool {
            "arch" => crate::builtins::uname::execute_arch(&cmd.words[1..]),
            _ => crate::builtins::uname::execute_uname(&cmd.words[1..]),
        };
        if self
            .write_buffered_builtin_output(cmd, &output.stdout, &output.stderr)
            .is_err()
        {
            return 1;
        }
        output.status
    }

    /// `stty` console-mode builtin (niubash#282): same buffered-output
    /// routing as the identity tools, so redirections apply.
    pub(in crate::executor) fn execute_console_mode_tool(&mut self, cmd: &CommandNode) -> i32 {
        let output = crate::builtins::stty::execute_stty(&cmd.words[1..]);
        if self
            .write_buffered_builtin_output(cmd, &output.stdout, &output.stderr)
            .is_err()
        {
            return 1;
        }
        output.status
    }
}

mod cd_builtin;

pub(in crate::executor) fn simple_path_tool_operands(args: &[String]) -> Option<Vec<&str>> {
    let mut operands = Vec::new();
    let mut parse_options = true;
    for arg in args {
        if parse_options && arg == "--" {
            parse_options = false;
            continue;
        }
        if parse_options && arg.starts_with('-') && arg.len() > 1 {
            return None;
        }
        operands.push(arg.as_str());
    }
    Some(operands)
}

pub(in crate::executor) fn basename_value(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    // niubash#709: an empty operand is the empty basename in GNU (`basename ''`
    // prints a blank line), but an all-slash operand stays `/` here because
    // that is the spelling the external WinuxCmd basename reports too
    // (the `//` root divergence is shared, not a fast-path defect).
    if normalized.is_empty() {
        return String::new();
    }
    let trimmed = trim_trailing_slashes(&normalized);
    if trimmed.is_empty() {
        return "/".to_string();
    }
    trimmed
        .rsplit_once('/')
        .map(|(_, name)| name)
        .unwrap_or(&trimmed)
        .to_string()
}

/// POSIX `dirname` (GNU lib/mdir_name + lib/dirname-lgpl.c dir_len): the final
/// component and any redundant slashes before it are stripped, `.` is returned
/// when nothing is left, and a leading `//` (exactly two slashes before a
/// non-slash, or a two-slash path) is the one prefix preserved. niubash#709:
/// the old `trim_trailing_slashes` collapsed both `//` and `''` to `/`.
/// Backslashes are normalized first, matching the other fast-path tools.
fn dirname_value(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let bytes = normalized.as_bytes();
    let len = bytes.len();
    // GNU dir_len: only a leading `//`-but-not-`///` prefix survives.
    let prefix_length = if len == 0 {
        0
    } else if bytes[0] == b'/' {
        if bytes.get(1) == Some(&b'/') && bytes.get(2) != Some(&b'/') {
            2
        } else {
            1
        }
    } else {
        0
    };
    // GNU last_component: skip leading slashes, then track the start of the
    // final non-slash run.
    let mut base = 0usize;
    while base < len && bytes[base] == b'/' {
        base += 1;
    }
    let mut saw_slash = false;
    let mut index = base;
    while index < len {
        if bytes[index] == b'/' {
            saw_slash = true;
        } else if saw_slash {
            base = index;
            saw_slash = false;
        }
        index += 1;
    }
    // Strip the basename and the redundant slashes before it, never eating
    // into the preserved prefix.
    let mut length = base;
    while prefix_length < length && bytes[length - 1] == b'/' {
        length -= 1;
    }
    if length == 0 {
        ".".to_string()
    } else {
        normalized[..length].to_string()
    }
}

fn trim_trailing_slashes(value: &str) -> String {
    let trimmed = value.trim_end_matches('/');
    if trimmed.is_empty() && value.contains('/') {
        String::new()
    } else {
        trimmed.to_string()
    }
}

pub(in crate::executor) fn strip_basename_suffix(name: &str, suffix: &str) -> String {
    if suffix.len() < name.len() && name.ends_with(suffix) {
        name[..name.len() - suffix.len()].to_string()
    } else {
        name.to_string()
    }
}
