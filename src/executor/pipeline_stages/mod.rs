mod builtin_stage;
mod compound_stage;
mod external_stage;
mod function_stage;

use super::redirection::OutputTarget;
use super::*;
use crate::executor::markers::STORAGE_WORD_PREFIX;
use crate::executor::pipeline_exec::command_is_compound_pipeline_stage;

/// niubash#345: adopt a duplicated host handle as a child's `Stdio`. The
/// caller hand-duplicates the pipeline write end so the child owns a private
/// copy (the parent keeps its own until the producer stage returns).
pub(in crate::executor) fn stdio_from_fd_handle(handle: crate::fd::HANDLE) -> Stdio {
    #[cfg(windows)]
    {
        use std::os::windows::io::FromRawHandle;
        unsafe { Stdio::from_raw_handle(handle as *mut std::ffi::c_void) }
    }
    #[cfg(unix)]
    {
        use std::os::unix::io::FromRawFd;
        unsafe { Stdio::from_raw_fd(handle) }
    }
}

#[derive(Debug, Default)]
pub(super) struct CoprocPipelinePrefix {
    pub(super) members: Vec<(String, std::process::Child)>,
    pub(super) reader: Option<Rc<FileFd>>,
}

impl Drop for CoprocPipelinePrefix {
    fn drop(&mut self) {
        // A successful launch drains the children into the job. Clean up
        // any unregistered writers if a spawn or name expansion failed.
        for (_, child) in &mut self.members {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Executor {
    // execute_cmd.c:2704 execute_pipeline runs an already parsed command.
    // Unlike a fresh substitution, its alias tokens have already passed
    // parse.y:3249 alias_expand_token, including the AL_BEINGEXPANDED guard.
    fn pipeline_stage_executor(&self) -> Executor {
        let mut stage = self.command_substitution_executor();
        if self.alias_streamed() {
            stage.mark_alias_streamed();
        }
        stage
    }

    pub(in crate::executor) fn execute_lastpipe_stage(
        &mut self,
        command: &CommandNode,
        input: &str,
    ) -> Result<(String, String, i32), ExecuteError> {
        let old_stdin = self.shell_state.env_vars.get(FUNCTION_STDIN).cloned();
        let old_stdin_offset = self
            .shell_state
            .env_vars
            .get(FUNCTION_STDIN_OFFSET)
            .cloned();
        // rubash#1902: the element's fd 0 is the inter-stage pipe; the
        // fd-fact sync reads the fact beside the mirror (restored with
        // it below), like execute_pipeline_stage's installation.
        let old_stage_pipe_fact = self.shell_state.env_vars.get(FD0_STAGE_PIPE).cloned();
        self.shell_state
            .env_vars
            .insert(FUNCTION_STDIN.to_string(), input.to_string());
        self.shell_state
            .env_vars
            .insert(FUNCTION_STDIN_OFFSET.to_string(), "0".to_string());
        self.shell_state
            .env_vars
            .insert(FD0_STAGE_PIPE.to_string(), "1".to_string());
        // The staged mirror IS the stage's fd 0 (same invariant as
        // execute_pipeline_stage): GNU runs the lastpipe element in the
        // current shell with the pipe dup2'd onto fd 0
        // (execute_cmd.c:2758), so a PERSISTENT fd-0 binding (`exec
        // 0<target`, an enclosing `done < file` stream bind) must not
        // shadow the staged payload. Clear the slot for the element and
        // restore it below — the parent keeps its descriptor.
        let saved_stage_fd0 = self.fd_table.entries.remove(&0);
        let stdin_rewrites = self.shell_state.env_vars.stdin_rewrites();

        let saved_stdout_capture = self.stdout_capture.take();
        let saved_stderr_capture = self.stderr_capture.take();
        self.stdout_capture = Some(Vec::new());
        self.stderr_capture = Some(Vec::new());

        // The element's own output redirections stay on the command: the
        // lastpipe element runs in the current shell, and its `>file` /
        // `>/dev/null` must rebind fd 1 for the body the way GNU's
        // do_redirection_internal does inside the element (see
        // execute_compound_pipeline_stage).
        // Direct-stdout builtins in the stage consult the thread-local
        // capture, which belongs to an enclosing capture when this pipeline
        // runs inside one; give the stage its own capture.
        let (thread_captured, result) = crate::executor::shell_options::capture_stdout(|| {
            // GNU execute_pipeline hands the lastpipe element to
            // execute_command in the current shell, where cm_group
            // dispatches to execute_group_command (execute_cmd.c:1104).
            // execute_command's compound dispatch has no brace-group arm —
            // the AST loop peels groups into execute_brace_group_pipeline
            // first — so a typed group node here fell to
            // execute_empty_words_command and dropped the body
            // (rubash#1320). Dispatch the group to that port the way
            // execute_compound_pipeline_stage does.
            if command.brace_group.is_some() {
                self.execute_brace_group_pipeline(command).map(|_| ())
            } else {
                self.execute_command(command)
            }
        });
        let mut output = self.stdout_capture.take().unwrap_or_default();
        output.extend_from_slice(&thread_captured);
        let stderr = self.stderr_capture.take().unwrap_or_default();
        self.stdout_capture = saved_stdout_capture;
        self.stderr_capture = saved_stderr_capture;
        // In-shell stage: the cursor visible on self is the element's real
        // fd-0 consumption within `input` (execute_cmd.c:2758 lastpipe).
        self.report_stage_stdin(stdin_rewrites, &self.shell_state.env_vars);
        // Restore the ambient fd-0 binding the element replaced (GNU's
        // in-shell dup2 is undone after the element — the shell keeps its
        // own descriptor, redir.c RX_ACTIVE persistence for `exec
        // 0<target`).
        match saved_stage_fd0 {
            Some(entry) => {
                self.fd_table.entries.insert(0, entry);
            }
            None => {
                self.fd_table.entries.remove(&0);
            }
        }
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            FD0_STAGE_PIPE,
            old_stage_pipe_fact,
        );
        restore_optional_env_var(&mut self.shell_state.env_vars, FUNCTION_STDIN, old_stdin);
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            FUNCTION_STDIN_OFFSET,
            old_stdin_offset,
        );
        // GNU execute_cmd.c:2758: the lastpipe stage runs in the current
        // shell.  `exit N` must therefore exit the current shell, not just
        // set the pipeline's exit status.  Convert ExitCode to LastpipeExit
        // so it propagates past the pipeline-status match in execute_ast_inner.
        match result {
            Ok(()) => {}
            Err(ExecuteError::ExitCode(code)) => {
                self.exit_code = code;
                return Err(ExecuteError::LastpipeExit(code));
            }
            // niubash#345: the lastpipe element is a shell-side producer too;
            // a broken pipe terminates it with the SIGPIPE status (141).
            Err(ExecuteError::BrokenPipe) => {
                self.exit_code = 141;
            }
            Err(error) => return Err(error),
        }

        Ok((
            crate::executor::substitution_metadata::bytes_to_shell_text(&output),
            crate::executor::substitution_metadata::bytes_to_shell_text(&stderr),
            self.last_exit_code(),
        ))
    }

    /// rubash#2895: a coproc in LAST pipeline position is set up in
    /// the CURRENT shell. GNU execute_pipeline (execute_cmd.c:2620)
    /// sends every element through execute_command_internal, whose
    /// cm_coproc dispatch (execute_cmd.c:667-669) calls execute_coproc
    /// in the parent shell itself — no element subshell — so the
    /// coproc's job registration and COPROC bindings land in the
    /// parent, and the element's pipe_in is closed unread
    /// (execute_cmd.c:2574 close_pipes): the coproc's stdin is its own
    /// pipe, never the pipeline's. The generic compound-stage route
    /// runs the element on a throwaway clone, which discarded the
    /// registration and left COPROC unset in the parent (and the
    /// orphaned child's writes died on a closed pipe). Run the
    /// command on this executor instead, under the stage's captures;
    /// the element produces no pipeline output (its stdout is the
    /// coproc pipe), so the returned streams are whatever the setup
    /// itself printed.
    pub(in crate::executor) fn execute_coproc_pipeline_tail(
        &mut self,
        command: &CommandNode,
        prefix: &[&CommandNode],
    ) -> Result<(String, String, i32), ExecuteError> {
        // GNU execute_pipeline (execute_cmd.c:2702) starts each writer
        // before launching the tail. Keep the final reader open through
        // setup, then close it unread. The worker uses its private pipe.
        let mut writers = CoprocPipelinePrefix::default();
        for stage in prefix {
            let source = bash_command_source_text(stage);
            let kind = super::trap_exec::ShellWriterKind::CoprocPrefix {
                stage,
                input: writers.reader.take(),
                leader: writers.members.first().map(|(_, child)| child.id()),
            };
            let (child, reader) = self
                .spawn_shell_writer(&source, None, &[], 0, None, kind)
                .ok_or_else(|| std::io::Error::other("cannot spawn coproc pipeline stage"))?;
            writers.members.push((source, child));
            writers.reader = Some(reader);
        }
        let saved_prefix = std::mem::replace(&mut self.coproc_pipeline_prefix, writers);
        let saved_stdout_capture = self.stdout_capture.take();
        let saved_stderr_capture = self.stderr_capture.take();
        self.stdout_capture = Some(Vec::new());
        self.stderr_capture = Some(Vec::new());
        let (thread_captured, result) =
            crate::executor::shell_options::capture_stdout(|| self.execute_command(command));
        self.coproc_pipeline_prefix = saved_prefix;
        let mut output = self.stdout_capture.take().unwrap_or_default();
        output.extend_from_slice(&thread_captured);
        let stderr = self.stderr_capture.take().unwrap_or_default();
        self.stdout_capture = saved_stdout_capture;
        self.stderr_capture = saved_stderr_capture;
        match result {
            Ok(()) => {}
            Err(ExecuteError::ExitCode(code)) => {
                self.exit_code = code;
            }
            Err(error) => return Err(error),
        }
        Ok((
            crate::executor::substitution_metadata::bytes_to_shell_text(&output),
            crate::executor::substitution_metadata::bytes_to_shell_text(&stderr),
            self.last_exit_code(),
        ))
    }

    pub(in crate::executor) fn write_pipeline_output(
        &mut self,
        command: &CommandNode,
        output: &str,
        already_routed: bool,
    ) -> Result<Option<i32>, ExecuteError> {
        // Final pipeline output is a byte boundary: decode owner-tagged
        // raw-byte markers exactly once before reaching files, captures,
        // or stdout.
        // Compound stages propagated their own output redirections into the
        // body already (execute_compound_pipeline_stage keeps redirect_out so
        // inner `3>&1` resolves the redirected fd 1), so only what escaped to
        // fd 1 remains here. Simple stages still carry theirs — resolve them
        // like the intermediate-stage routing does, covering `>f`, `1>&2`,
        // `>&-`, and numbered fds the way do_redirection_internal would (the
        // old mirror-only path once wrote `cat 1>&2`'s payload to a literal
        // file named `&2`). Callers that already ran
        // route_pipeline_stage_streams for the stage (the sequential stage
        // loop, and lastpipe/compound stages whose redirections were applied
        // inside) pass already_routed — a second pass would reopen `>f` and
        // truncate what the first pass wrote.
        if !already_routed && !command_is_compound_pipeline_stage(command) {
            let mut stdout = output.to_string();
            let mut stderr = String::new();
            let mut status = 0;
            if self.route_pipeline_stage_streams(command, &mut stdout, &mut stderr, &mut status)? {
                if status != 0 {
                    self.exit_code = status;
                }
                let mut write_status = (status != 0).then_some(status);
                if !stdout.is_empty() {
                    let payload =
                        crate::executor::substitution_metadata::shell_text_to_raw_bytes(&stdout);
                    // One fd-1 stream: the thread-local capture is the
                    // innermost live fd 1 while a stage body runs, so route
                    // through write_pipeline_default_stdout — writing the
                    // field capture first would reorder against
                    // thread-local writes from spawned children in the same
                    // body (procsub.tests: `x <(date) | cat` emitted the
                    // inner pipeline's wc output before the earlier spawned
                    // wc).
                    if let Some(failed) = self.write_pipeline_default_stdout(command, &payload)? {
                        write_status = Some(failed);
                    }
                }
                if !stderr.is_empty() {
                    let payload =
                        crate::executor::substitution_metadata::shell_text_to_raw_bytes(&stderr);
                    self.write_default_stderr(&payload)?;
                }
                return Ok(write_status);
            }
        }
        let payload = crate::executor::substitution_metadata::shell_text_to_raw_bytes(output);
        // Same single-fd-1 ordering: the live thread-local capture (if any)
        // is the stage's fd 1, ahead of self.stdout_capture.
        self.write_pipeline_default_stdout(command, &payload)
    }

    fn command_has_own_fd1_redirect(command: &CommandNode) -> bool {
        let is_own_fd1 = |redirect: &crate::parser::Redirect| {
            !crate::executor::support_names::is_injected_group_redirect(redirect)
                && redirect.fd.unwrap_or(1) == 1
                && matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Output
                        | crate::parser::RedirectKind::Append
                        | crate::parser::RedirectKind::ClobberOutput
                        | crate::parser::RedirectKind::DuplicateOutput
                        | crate::parser::RedirectKind::CloseOutput
                        | crate::parser::RedirectKind::CombinedOutput
                        | crate::parser::RedirectKind::CombinedAppend
                )
        };
        command.redirects.iter().any(is_own_fd1)
            || command.redirect_out.as_deref().is_some_and(is_own_fd1)
            || command.append.as_deref().is_some_and(is_own_fd1)
    }

    /// Writes a final pipeline stage's fd-1 payload to the shell's live
    /// fd 1. When fd 1 is closed (`exec 1>&-`), write-less (`exec 1<ro`),
    /// or fails on write (`/dev/full`), emits the GNU diagnostic (`cat:
    /// standard output: ...` for emulated `cat`, `<builtin>: write error:
    /// ...` for shell builtins) and sets status 1 (rubash#4307).
    fn write_pipeline_default_stdout(
        &mut self,
        command: &CommandNode,
        payload: &[u8],
    ) -> Result<Option<i32>, ExecuteError> {
        let word = command.words.first().map(String::as_str).unwrap_or("");
        let is_cat = matches!(word, "cat" | "/bin/cat" | "/usr/bin/cat");
        let fd1_closed = self.fd_table.is_closed(1);
        let fd1_unwritable = self.fd_table.output_endpoint(1).is_none();
        if fd1_closed || fd1_unwritable {
            if is_cat && !Self::command_has_own_fd1_redirect(command) {
                let line = if fd1_closed {
                    format!("{word}: standard output: Bad file descriptor\n")
                } else {
                    format!("{word}: write error: Bad file descriptor\n")
                };
                let _ = self.write_default_stderr(line.as_bytes());
                self.exit_code = 1;
                return Ok(Some(1));
            }
            if !payload.is_empty() && !command_is_compound_pipeline_stage(command) {
                let cmd_name = if word.is_empty() { "command" } else { word };
                let line = format!(
                    "{}{cmd_name}: write error: Bad file descriptor\n",
                    self.diagnostic_prefix()
                );
                let _ = self.write_default_stderr(line.as_bytes());
                self.exit_code = 1;
                return Ok(Some(1));
            }
            if !payload.is_empty() {
                return Ok(None);
            }
        }
        match self.write_default_stdout(payload) {
            Ok(()) => Ok(None),
            Err(ExecuteError::IoError(error))
                if !super::shell_options::is_broken_pipe_error(&error) =>
            {
                let reason = crate::posix_errors::message(&error);
                if is_cat && !Self::command_has_own_fd1_redirect(command) {
                    let line = format!("{word}: write error: {reason}\n");
                    let _ = self.write_default_stderr(line.as_bytes());
                } else if !payload.is_empty() {
                    let cmd_name = if word.is_empty() { "command" } else { word };
                    let line = format!(
                        "{}{cmd_name}: write error: {reason}\n",
                        self.diagnostic_prefix()
                    );
                    let _ = self.write_default_stderr(line.as_bytes());
                }
                self.exit_code = 1;
                Ok(Some(1))
            }
            Err(error) => Err(error),
        }
    }

    pub(in crate::executor) fn skip_and_or_rhs(
        &self,
        commands: &[CommandNode],
        index: usize,
    ) -> Option<usize> {
        // TODO(parse.y/execute_cmd.c): Bash executes AND_AND/OR_OR lists from
        // the grammar, not by scanning flattened commands. This narrow bridge
        // keeps `cmd || { echo ...; exit 1; }` failure handlers from running
        // after a successful command in upstream source8.sub.
        let connector = commands.get(index)?.and_or()?;
        let should_skip = (connector && self.exit_code != 0) || (!connector && self.exit_code == 0);
        if !should_skip {
            return None;
        }

        if commands
            .get(index)
            .is_some_and(|command| is_arithmetic_command_words(&command.words))
        {
            return Some((index + 2).min(commands.len()));
        }

        // The skip is bounded by the LOGICAL line (GNU executes the
        // and_or list as one unit regardless of line breaks): commands
        // joined by backslash-newline continuations share the boundary
        // even though their physical lines differ (rubash#411).
        let start_line = commands
            .get(index + 1)
            .and_then(|command| command.logical_line.or(command.line));
        let mut next_index = index + 1;
        while next_index < commands.len()
            && commands[next_index]
                .logical_line
                .or(commands[next_index].line)
                == start_line
            && commands[next_index].and_or().is_none()
        {
            next_index += 1;
        }
        Some(next_index.max(index + 1))
    }

    pub(in crate::executor) fn execute_alias_escaped_pipe(
        &mut self,
        commands: &[CommandNode],
        index: usize,
    ) -> Result<Option<usize>, ExecuteError> {
        // TODO(parse.y/alias.c): Bash pushes alias text back to the parser, so
        // an alias ending with backslash can quote the next input character.
        // This covers alias4.sub's `alias a='printf "<%s>\n" \'` followed by
        // `a|cat`, which should pass literal `|cat` to printf.
        let Some(command) = commands.get(index) else {
            return Ok(None);
        };
        if command.pipe.is_none() || command.words.len() != 1 {
            return Ok(None);
        }
        if self.aliases_inactive() {
            return Ok(None);
        }

        let Some(alias) = self.shell_state.aliases.get(&command.words[0]) else {
            return Ok(None);
        };
        if !alias.value.ends_with('\\') {
            return Ok(None);
        }

        let Some(next_command) = commands.get(index + 1) else {
            return Ok(None);
        };
        let mut source = alias.value.trim_end_matches('\\').trim_end().to_string();
        source.push_str(" \\|");
        source.push_str(&next_command.words.join(" "));

        let tokens = crate::lexer::tokenize(&source);
        let reparsed = crate::parser::parse(&tokens);
        self.execute_ast(&reparsed)?;
        Ok(Some(index + 2))
    }
}

/// The file target a stage's merged pipe stood in for (both fds on one
/// open file description — `>f 2>&1`, `>f |&`): the drained merged bytes
/// append here after the child exits.
enum MergedSharedFile {
    Path(String),
    Handle(crate::fd::HANDLE),
}
