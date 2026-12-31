mod direct_script;
use direct_script::direct_windows_shell_script_path;

use super::*;
use crate::executor::ast_exec::is_closed_output_io_error;
use crate::executor::markers::DATA_DOLLAR_STR;
use std::hash::BuildHasher;

impl Executor {
    /// Emits an emulated external command's bare stdout write-error
    /// diagnostic through `cmd`'s routed fd 2, sets `exit_code = 1`, marks
    /// `external_write_diagnosed` so `execute_external_file_builtin` keeps
    /// status 1 without passing the error to `command_execute`'s
    /// shell-prefix `redirection_error` handler, and returns an `Err` to
    /// unwind any streaming loop or post-write `self.exit_code = 0`
    /// assignment (GNU coreutils `cat.c` / `close_stdout` vs `redir.c:135`).
    pub(in crate::executor) fn fail_external_stdout_write(
        &mut self,
        cmd: &CommandNode,
        message: &str,
    ) -> ExecuteError {
        let stderr = format!("{message}\n");
        let _ = self.finish_external_error(cmd, stderr.as_bytes(), 1);
        self.external_write_diagnosed.set(true);
        ExecuteError::IoError(std::io::Error::other(message.to_string()))
    }

    pub(in crate::executor) fn fail_cat_closed_stdout(
        &mut self,
        cmd: &CommandNode,
    ) -> ExecuteError {
        let prog = cmd.words.first().map(String::as_str).unwrap_or("cat");
        self.fail_external_stdout_write(
            cmd,
            &format!("{prog}: standard output: Bad file descriptor"),
        )
    }

    /// Writes `output` to the shell's live fd 1 on behalf of an emulated
    /// external command (`cat`, `sed`, `tty`, `tput`). When fd 1 is closed
    /// (`exec 1>&-`, `redir.c:1239 r_close_this`), open-but-write-less
    /// (`exec 1<ro`), or rejects the write (`/dev/full` ENOSPC), emits the
    /// bare external diagnostic on routed fd 2 and fails with status 1
    /// instead of silently dropping bytes (rubash#4307).
    pub(in crate::executor) fn write_cat_default_stdout(
        &mut self,
        cmd: &CommandNode,
        output: &[u8],
    ) -> Result<(), ExecuteError> {
        if self.fd_table.is_closed(1) {
            return Err(self.fail_cat_closed_stdout(cmd));
        }
        let prog = cmd.words.first().map(String::as_str).unwrap_or("cat");
        if self.fd_table.output_endpoint(1).is_none() {
            return Err(self.fail_external_stdout_write(
                cmd,
                &format!("{prog}: write error: Bad file descriptor"),
            ));
        }
        match self.write_default_stdout(output) {
            Ok(()) => Ok(()),
            Err(ExecuteError::IoError(error))
                if !super::shell_options::is_broken_pipe_error(&error) =>
            {
                let message = format!(
                    "{prog}: write error: {}",
                    crate::posix_errors::message(&error)
                );
                Err(self.fail_external_stdout_write(cmd, &message))
            }
            Err(error) => Err(error),
        }
    }

    /// GNU redir.c r_duplicating_output (redir.c:1193): `>&N` / `>&N-`
    /// dup2s fd N's open file description onto the command's fd 1, so
    /// the write shares N's description — its offset and append mode —
    /// and never re-opens N's path (that fresh open is the /dev/fd/N
    /// alias face, redir.c:725, owned by write_dev_stdio_redirect_output).
    /// An open-but-write-less source (a read-only file fd, a pipe read
    /// end, the procsub body's plan-restored read slot) passes the dup2
    /// and fails the write EBADF — the command reports
    /// `<name>: write error: Bad file descriptor` (coreutils cat.c) —
    /// where the alias face used to re-open the source's path for
    /// writing and silently succeed, even truncating the file
    /// (rubash#3980). A closed source fails the dup at setup
    /// (`N: Bad file descriptor`, redir.c redirection_error) — the
    /// reject gate reports it before dispatch; reached anyway the same
    /// verdict is returned here. Returns None for non-dup targets.
    pub(in crate::executor) fn write_cat_dup_fd_output(
        &mut self,
        cmd: &CommandNode,
        target: &str,
        output: &[u8],
    ) -> Option<Result<(), ExecuteError>> {
        if !crate::executor::execution_misc::redirect_target_is_dup_spelling(target) {
            return None;
        }
        let (source_fd, _move_fd) =
            crate::executor::execution_misc::redirect_target_fd_and_move(target)?;
        if !self.fd_table.is_open(source_fd) {
            return Some(Err(ExecuteError::IoError(std::io::Error::other(format!(
                "{source_fd}: Bad file descriptor"
            )))));
        }
        let command = cmd
            .words
            .first()
            .map(String::as_str)
            .unwrap_or("cat")
            .to_string();
        if self.fd_table.output_endpoint(source_fd).is_some() {
            return Some(match self.write_fd_endpoint(source_fd, output) {
                Ok(()) => Ok(()),
                Err(ExecuteError::IoError(error))
                    if !super::shell_options::is_broken_pipe_error(&error) =>
                {
                    let msg = format!(
                        "{command}: write error: {}",
                        crate::posix_errors::message(&error)
                    );
                    Err(self.fail_external_stdout_write(cmd, &msg))
                }
                Err(other) => Err(other),
            });
        }
        Some(Err(self.fail_external_stdout_write(
            cmd,
            &format!("{command}: write error: Bad file descriptor"),
        )))
    }

    /// rubash#3875: the retained preflight walk (the rubash#3828
    /// probe channel) may already hold this entry's one open -
    /// adopt it instead of re-opening the mirror target by path
    /// (the cat emulation's writers are the bind for its fd 1
    /// mirror; GNU opens the entry once, redir.c:237).
    pub(in crate::executor) fn take_parked_output_mirror(
        &mut self,
        cmd: &CommandNode,
        target: &str,
    ) -> Option<crate::fd::RedirectFile> {
        let position = self.output_entry_position(cmd, 1, target);
        let file_fd = self.take_pending_preopened(position, target)?;
        file_fd.duplicate_redirect_file().ok()
    }

    pub(in crate::executor) fn write_cat_output(
        &mut self,
        cmd: &CommandNode,
        output: &[u8],
    ) -> Result<(), ExecuteError> {
        // GNU redir.c: ALL `>` redirects are opened in order (each file
        // created/truncated); only the LAST receives the output (rubash#1392).
        let mut seen_last = false;
        for redirect in cmd.redirects.iter().rev() {
            if !matches!(
                redirect.kind,
                crate::parser::RedirectKind::Output | crate::parser::RedirectKind::ClobberOutput
            ) {
                continue;
            }
            if redirect.fd.unwrap_or(1) != 1 {
                continue;
            }
            if seen_last {
                let target = self.expand_redirect_target(redirect);
                if crate::executor::execution_misc::redirect_target_fd(&target).is_none()
                    && !target.starts_with("<(")
                    && !target.starts_with(">(")
                {
                    let _ =
                        self.create_redirect_output_for(Some(redirect), &target, redirect.clobber);
                }
            } else {
                seen_last = true;
            }
        }
        if let Some(redirect) = &cmd.redirect_out {
            let target = self.expand_redirect_target(redirect);
            // rubash#4301 / rubash#4307: same injected-redirect discipline as
            // the append arm below — an injected group redirect is already
            // realized (or closed/rebound by a body `exec`) in `fd_table`,
            // so write through the live fd-1 binding instead of re-opening.
            if self.injected_redirect_fd_is_bound(redirect, 1) {
                return self.write_cat_default_stdout(cmd, output);
            }
            if crate::executor::execution_misc::is_closed_redirect_target(&target) {
                return Err(self.fail_cat_closed_stdout(cmd));
            }
            // rubash#3980: `>&N` is a dup2 of fd N's description, not
            // an fd-alias open — serve it before the alias face below
            // (which would fresh-open N's path and clobber a
            // write-less source instead of failing the write EBADF).
            if let Some(result) = self.write_cat_dup_fd_output(cmd, &target, output) {
                return result;
            }
            // rubash#2329: an fd-alias PATH spelling resolves against
            // the descriptor bound at the entry's own list position
            // (redir.c:237 do_redirections) — when this command's list
            // bound the aliased fd to a plain file, the serve is a
            // fresh open of THAT file, exactly like the mirror
            // appliers' positional arm; the ambient resolver below
            // cannot see an in-list binding and fell through to a
            // literal open of the spelling (ENOENT).
            if let Some(opened) = self.open_alias_spelling_fresh_output_positional(
                cmd,
                self.output_entry_position(cmd, 1, &target),
                &target,
                false,
                redirect.clobber,
            ) {
                let file = opened?;
                crate::fd::write_redirect_for_fd(1, &file, output)?;
                return Ok(());
            }
            // /dev/std*, /dev/fd/N: resolve as a dup of the aliased fd's
            // current binding (implicit std fds write their default stream)
            // instead of reopening the alias as a literal Windows path
            // (write_dev_stdio_redirect_output, rubash#216).
            if let Some(result) =
                self.write_dev_stdio_redirect_output(&target, output, false, redirect.clobber)
            {
                return result;
            }
            let file = match self.take_parked_output_mirror(cmd, &target) {
                Some(file) => file,
                None => {
                    self.create_redirect_output_for(Some(redirect), &target, redirect.clobber)?
                }
            };
            crate::fd::write_redirect_for_fd(1, &file, output)?;
        } else if let Some(redirect) = &cmd.append {
            let target = self.expand_redirect_target(redirect);
            // rubash#4301: an injected group redirect
            // (GROUP_REDIRECT_INJECTED_MARK) is already realized by the
            // live fd-1 File binding — the enclosing compound opened the
            // target once and bound fd 1 to it
            // (open_compound_output_redirects). Re-opening it here (the
            // parked mirror or a fresh append open) writes through a
            // second open file description whose offset does not track
            // the bound one, so the body's later writes through the
            // bound handle overwrite the cat bytes — the same class the
            // builtin ordered walk already skips via
            // injected_redirect_fd_is_bound (niubash#532). Route through
            // the live fd 1 instead; an `exec > f` rebind inside the
            // body is honored the same way (the bound description is f).
            if self.injected_redirect_fd_is_bound(redirect, 1) {
                return self.write_cat_default_stdout(cmd, output);
            }
            // rubash#2329: append twin of the positional arm above.
            if let Some(opened) = self.open_alias_spelling_fresh_output_positional(
                cmd,
                self.output_entry_position(cmd, 1, &target),
                &target,
                true,
                true,
            ) {
                let file = opened?;
                crate::fd::write_redirect_for_fd(1, &file, output)?;
                return Ok(());
            }
            if let Some(result) = self.write_dev_stdio_redirect_output(&target, output, true, true)
            {
                return result;
            }
            // Classified append open (rubash#1964): the raw mapped
            // open this replaces could not reach /dev/tcp targets
            // (their mapped name is not a file).
            // rubash#3372: the node form (see open_cat_output_sink
            // above) — the create arm in this same function already
            // takes it, and the append arm's string record is the
            // same collision.
            let file = match self.take_parked_output_mirror(cmd, &target) {
                Some(file) => file,
                None => self.open_append_target_for(Some(redirect), &target)?,
            };
            crate::fd::write_redirect_for_fd(1, &file, output)?;
        } else {
            self.write_cat_default_stdout(cmd, output)?;
        }
        Ok(())
    }

    /// Streaming counterpart of `write_cat_output` for the chunked cat paths
    /// (`stream_inherited_cat`, `stream_cat_stdin_operand`): a `>`/`>>` target is
    /// opened ONCE for the whole copy, like GNU cat.c. Calling
    /// `write_cat_output` per chunk re-created — and therefore truncated — the
    /// target, so a chunked stdin kept only the last block (niubash#198).
    /// `None` means the chunk must go through `write_cat_output` per call (no
    /// redirect, or an fd alias such as `/dev/stdout` whose binding lives in the
    /// fd table, not on disk).
    pub(in crate::executor) fn open_cat_output_sink(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<Option<crate::fd::RedirectFile>, ExecuteError> {
        // rubash#3372: keep the node alongside the expanded target —
        // the sink's opens below resolve the node's own recorded
        // spelling, never the folded-string record (a sibling
        // `2>"$a"` expansion would otherwise steer this `>"$b"` /
        // `>>"$b"` open onto the raw-byte file).
        let (target, clobber, append, redirect) = match (&cmd.redirect_out, &cmd.append) {
            (Some(redirect), _) => (
                self.expand_redirect_target(redirect),
                redirect.clobber,
                false,
                Some(&**redirect),
            ),
            (None, Some(append)) => (
                self.expand_redirect_target(append),
                true,
                true,
                Some(&**append),
            ),
            (None, None) => return Ok(None),
        };
        // rubash#4301: an injected group redirect already realized by
        // the live fd-1 File binding must not open a second description
        // for the chunked copy — return None so chunks flow through
        // write_cat_output, which routes them through the live fd 1.
        if let Some(redirect) = redirect {
            if self.injected_redirect_fd_is_bound(redirect, 1) {
                return Ok(None);
            }
        }
        if crate::executor::execution_misc::is_closed_redirect_target(&target) {
            return Err(self.fail_cat_closed_stdout(cmd));
        }
        // fd aliases (`/dev/stdout`, `/dev/fd/N`) resolve through the fd table,
        // not a reopened path — leave those to the per-chunk path.
        if crate::executor::execution_misc::redirect_target_fd(&target).is_some() {
            return Ok(None);
        }
        if let Some(file) = self.take_parked_output_mirror(cmd, &target) {
            return Ok(Some(file));
        }
        if append {
            // Classified append open (rubash#1964), the streaming
            // twin of write_cat_output's append arm.
            return Ok(Some(self.open_append_target_for(redirect, &target)?));
        }
        Ok(Some(
            self.create_redirect_output_for(redirect, &target, clobber)?,
        ))
    }

    pub(in crate::executor) fn finish_external_error(
        &mut self,
        cmd: &CommandNode,
        stderr: &[u8],
        status: i32,
    ) -> Result<(), ExecuteError> {
        // rubash#3222: the staged diagnostic accompanies an outcome the
        // caller has already decided; it is never part of the result.
        // GNU assigns the exit status before printing (execute_cmd.c:6145
        // shell_execve) and internal_error never observes the fprintf
        // outcome (error.c:207-218), so a failed diagnostic write (ENOSPC
        // on /dev/full, a closed descriptor) must not displace `status`:
        // attempt the write, drop its result, and always record the
        // status the caller decided.
        let _ = self.write_buffered_builtin_output(cmd, &[], stderr);
        self.exit_code = status;
        Ok(())
    }

    /// rubash#2345: whether a same-shell script child of THIS
    /// executor must be a real OS process. True only for the rooted
    /// executor of a binary that opted in (builtins::exec::
    /// enable_real_shell_children — rubash's own main): GNU's child
    /// is a forked process (execute_cmd.c:6139 shell_execve), so its
    /// pid, signal dispositions, and trap domain are its own
    /// (variables.c:546). Fork-copy clones (subshells, pipeline
    /// stages, command substitution) keep the in-process emulation:
    /// their GNU model is a subshell of this very process, where
    /// `$$` still names the root shell. Library hosts never opt in,
    /// so their Session executors keep the emulation wholesale.
    pub(in crate::executor) fn real_shell_children_apply(&self) -> bool {
        self.owns_process_image && crate::builtins::exec::real_shell_children_enabled()
    }

    /// niubash#1517: whether a compound pipeline writer may run as a respawn
    /// of this binary next to its reader. Only for the rooted executor of a
    /// host that opted in (enable_pipeline_shell_writers).
    pub(in crate::executor) fn pipeline_shell_writers_apply(&self) -> bool {
        self.owns_process_image && crate::builtins::exec::pipeline_shell_writers_enabled()
    }

    pub(in crate::executor) fn execute_same_shell_script(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<bool, ExecuteError> {
        // GNU forks a new shell process here (execute_cmd.c:6139
        // shell_execve in the forked child) while preserving the
        // underlying input stream for redirected stdin. Where this
        // executor may route the child to a real spawn
        // (real_shell_children_apply), it declines below and the
        // ordinary disk-command path spawns this binary — except
        // when the parent is consuming a virtual stdin stream whose
        // remainder only exists in this process (FUNCTION_STDIN /
        // fd-0 input offset: the tests/input-line.sh shape, where
        // launching the wrapper on Windows loses the next stdin line
        // before `read` can consume it); those keep the in-process
        // execution.
        let Some(command_name) = cmd.words.first() else {
            return Ok(false);
        };
        // GNU execute_cmd.c:6139 shell_execve decides same-shell by path
        // equivalence, not by the command text naming THIS_SH — the word
        // arrives here already expanded by command materialization, so
        // `${THIS_SH}` has resolved to the same path, while a literal
        // `THIS_SHxx` word must not match. The materialized text is used
        // verbatim: GNU expands a command word exactly once, and running
        // the expansion engine over the result a second time would walk
        // expansion DATA that merely looks like syntax (e.g. a trailing
        // literal `${` produced by $'...' or by plain quoting) as a live
        // fragment and print a spurious `bad substitution` (rubash#3030).
        let expanded_command_name = command_name.clone();
        let expanded_is_this_shell =
            self.shell_state
                .env_vars
                .get("THIS_SH")
                .is_some_and(|this_sh| {
                    shell_path_to_windows(this_sh, &self.shell_state.env_vars)
                        == shell_path_to_windows(&expanded_command_name, &self.shell_state.env_vars)
                });
        if !expanded_is_this_shell {
            if let Some(script_path) =
                direct_windows_shell_script_path(&expanded_command_name, &self.shell_state.env_vars)
            {
                // GNU execute_cmd.c:6139-6233: a file the OS cannot exec
                // directly is classified by its first bytes before the
                // shell-script fallback runs; an unresolvable #! interpreter
                // ("bad interpreter") or a binary first line ("cannot
                // execute binary file") is refused with exit status 126.
                if let Some((diagnostic, status)) = self.exec_format_refusal(cmd, &script_path) {
                    let mut stderr = Vec::new();
                    let _ = writeln!(&mut stderr, "{diagnostic}");
                    self.finish_external_error(cmd, &stderr, status)?;
                    return Ok(true);
                }
                // rubash#3415: a `#!` line naming a resolvable NON-shell
                // interpreter is not a shell script — decline so the
                // ordinary disk-command path spawns the interpreter (the
                // MSYS/Git Bash model; GNU execute_shell_script,
                // execute_cmd.c:6001-6043, re-execs through the NAMED
                // interpreter). Running it here would parse a node body
                // as bash (syntax error, rc 2) and let a shebang-only
                // file exit 0 in silence.
                if crate::executor::path::foreign_shebang_interpreter(
                    &script_path,
                    &self.shell_state.env_vars,
                )
                .is_some()
                {
                    return Ok(false);
                }
                // Exec model, like GNU: a `#!` script is exec'd by the
                // kernel as a NEW interpreter process, and a shebangless
                // text file hits execute_cmd.c:6237-6260's ENOEXEC tail,
                // where the forked child sh_longjmps to subshell_top_level
                // and restarts through shell.c:429-464 shell_reinitialize —
                // a FRESH shell in both cases, seeded only from the
                // exported environment (rubash#363: fork-model in-process
                // execution leaked the script's variable assignments back
                // into the caller's typed variable store, and let the
                // script see the caller's unexported variables).
                self.execute_direct_shell_script(
                    cmd,
                    &expanded_command_name,
                    &script_path,
                    true,
                    true,
                )?;
                return Ok(true);
            }
        }
        // A nested same-shell script still needs to run in-process when its
        // parent is consuming virtual stdin (for example a script supplied
        // through `< input-line.sh`).  Spawning the wrapper in that case
        // loses the unread portion of the parent's input stream.  Keep the
        // recursion guard for ordinary nested scripts, where no virtual
        // input needs to be transferred.
        if self
            .shell_state
            .env_vars
            .contains_key("__RUBASH_SCRIPT_NAME")
            && !self.shell_state.env_vars.contains_key(FUNCTION_STDIN)
            && self.fd_table.input_offset(0).is_none()
            && !expanded_is_this_shell
        {
            return Ok(false);
        }
        let command_name = expanded_command_name;
        let normalized_command = shell_display_path(&command_name).replace('\\', "/");
        let normalized_current_exe = env::current_exe()
            .ok()
            .map(|path| shell_display_path(&path.to_string_lossy()).replace('\\', "/"));
        if !expanded_is_this_shell
            && normalized_current_exe.as_deref() != Some(normalized_command.as_str())
            && !normalized_command.ends_with("/rubash-wrapper")
            && normalized_command != "rubash-wrapper"
        {
            return Ok(false);
        }

        let Some(script) = cmd.words.get(1) else {
            return Ok(false);
        };
        // Materialized like the command word above: already expanded
        // once by the dispatch chain; a second expansion pass over the
        // result is not GNU's model (rubash#3030).
        let script = script.clone();
        let script_path = shell_path_to_windows(&script, &self.shell_state.env_vars);
        if !script_path.is_file() {
            return Ok(false);
        }
        // rubash#2345: on a rooted, opted-in executor this invocation
        // is a child shell PROCESS in GNU (execute_cmd.c:6139:
        // execute_disk_command forks, the child execs this shell on
        // the script), with its own pid (variables.c:546), signal
        // dispositions, and trap domain. Decline so the ordinary
        // disk-command path spawns this binary and waits it out like
        // any other child — the death notice, the 128+signal status,
        // and the parent's trap deferral across the wait are then the
        // real-child machinery's, not the emulation's. The in-process
        // run remains for the one shape a spawn cannot serve: the
        // parent is mid-consumption of a virtual stdin stream
        // (FUNCTION_STDIN set, or fd 0 carries a virtual input
        // offset) whose unread remainder exists only in this
        // process's buffers — a spawned child would start from the
        // raw descriptor and lose or re-read lines (the
        // tests/input-line.sh shape the TODO above this function
        // originally recorded).
        if self.real_shell_children_apply()
            && !self.shell_state.env_vars.contains_key(FUNCTION_STDIN)
            && self.fd_table.input_offset(0).is_none()
        {
            return Ok(false);
        }
        self.execute_direct_shell_script(cmd, &script, &script_path, false, true)?;
        Ok(true)
    }

    /// GNU execute_cmd.c:6237-6260 (shell_execve ENOEXEC tail): a text file
    /// the kernel refuses to exec is run by the forked child as THIS shell,
    /// in-process — args[0] = shell_name, then `sh_longjmp
    /// (subshell_top_level, 1)` lands in shell.c:429-464 where main()
    /// restarts with `shell_reinitialize()`. The script therefore runs as a
    /// FRESH shell (only the exported environment carries over; unexported
    /// variables and functions are gone) while kernel-preserved SIG_IGN
    /// dispositions survive and become SIG_HARD_IGNORE
    /// (trap.c set_signal). It is not /bin/sh. `used_shell` callers and the
    /// Windows mailbox keep the find_shell spawn path (runtime cfg!(unix)
    /// gate at the call site).
    pub(in crate::executor) fn execute_enoexec_shell_script(
        &mut self,
        cmd: &CommandNode,
        program: &std::path::Path,
    ) -> Result<(), ExecuteError> {
        let Some(script) = self.enoexec_script_spelling(cmd, program) else {
            return Ok(());
        };
        self.execute_direct_shell_script(cmd, &script, program, true, false)
    }

    /// The script name an ENOEXEC child shell is entered with: the
    /// spelling GNU's re-entry records as the child's script_name
    /// ($0, shell.c:1613; the BASH_SOURCE push, variables.c:5718 via
    /// shell.c:1640; the in-script diagnostic prefix). Shared by the
    /// in-process entry (execute_enoexec_shell_script) and the
    /// real-spawn route (rubash#2345), which hands this exact string
    /// to the spawned shell as its script argument so the child's
    /// own CLI records the identical name.
    pub(in crate::executor) fn enoexec_script_spelling(
        &self,
        cmd: &CommandNode,
        program: &std::path::Path,
    ) -> Option<String> {
        // $0 keeps the invoked spelling (`./trap2.sub`), like
        // shell.c:720 dollar_vars[0] = shell_script_filename.
        let command_name = cmd.words.first()?;
        // The word arrives materialized (already expanded once by the
        // dispatch chain); shell_execve's ENOEXEC tail classifies that
        // exact text. Re-expanding it would treat expansion data as
        // syntax and print a spurious `bad substitution` (rubash#3030).
        let script = command_name.clone();
        // rubash#2302: for a slash-less word the invoked spelling is
        // NOT what GNU's reader sees. execute_disk_command resolves
        // the word through find_user_command (findcmd.c:247;
        // find_user_command_in_path returns the PATH-joined full_path,
        // findcmd.c:623) and shell_execve's ENOEXEC re-exec replaces
        // the typed word with that resolved name outright
        // (execute_cmd.c:6237-6260: args[1] = command overwrites the
        // shifted args[0]), so the fresh shell's script_name — $0
        // (shell.c:1613), the BASH_SOURCE push (variables.c:5718
        // push_source via shell.c:1640) and the in-script diagnostic
        // prefix alike — is the resolved path. `program` here IS that
        // find_user_command result. A word carrying a slash is never
        // PATH-searched (findcmd.c:385), so its typed spelling stands.
        // rubash#2317: the resolved name GNU records is the walk's own
        // string — the as-written join of the winning PATH element
        // (find_in_path_element's sh_makepath (xpath, name, 0)) — so for
        // a relative element it records `./name` / `sub/name`, not the
        // session-cwd anchor rubash spawns through. Take the join from
        // the same scoped walk; fall back to the program rendering if
        // the walk no longer resolves the word.
        let script = if script.contains('/') {
            script
        } else if let Some(as_written) = self.find_scoped_user_command_as_written(&script) {
            shell_display_path(&as_written)
        } else {
            shell_display_path(&program.to_string_lossy())
        };
        Some(script)
    }

    /// rubash#2345: the real-spawn target for an ENOEXEC script
    /// child on a rooted, opted-in executor: (this binary's path,
    /// the re-entry spelling). The foreground classification in
    /// external_inner retargets its shared spawn tail at this
    /// binary with the spelling as the lead argument — observably
    /// the explicit `rubash script` invocation, a distinct process
    /// with its own pid and signal domain, which is where GNU's
    /// re-entry lives (inside the forked child,
    /// execute_cmd.c:6237-6260). None when this executor keeps the
    /// in-process entry (library hosts, fork-copy clones) or the
    /// target cannot be composed.
    #[cfg(unix)]
    pub(in crate::executor) fn enoexec_spawn_target(
        &self,
        cmd: &CommandNode,
        program: &std::path::Path,
    ) -> Option<(std::path::PathBuf, String)> {
        if !self.real_shell_children_apply() {
            return None;
        }
        let exe = std::env::current_exe().ok()?;
        let spelling = self.enoexec_script_spelling(cmd, program)?;
        Some((exe, spelling))
    }
}
