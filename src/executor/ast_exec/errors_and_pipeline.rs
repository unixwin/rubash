use super::*;

impl Executor {
    /// Report an IoError escaping a command's execution. When it is the
    /// command's own redirect OPEN failure — the `{target}: ` head names a
    /// redirect-list entry, possibly through `!`/`time`/`&` wrappers — GNU
    /// redir.c:135 redirection_error routes the message through the fd-2
    /// binding the list's earlier entries already applied
    /// (`( :; ) 2>cap.txt > /missing` lands in cap.txt, rubash#940 R1).
    /// Any other IoError (body write errors, rubash#440 closed-output)
    /// keeps the direct stderr write so the reported bytes are identical.
    pub(in crate::executor) fn report_io_error_routed(
        &mut self,
        command: &CommandNode,
        error: &std::io::Error,
    ) -> Result<(), ExecuteError> {
        // GNU: a respawned `rubash -c` child emulates a FORK (async `&`,
        // coproc, both process-substitution forms): the forked child
        // restores every signal's startup disposition
        // (execute_cmd.c:1670 -> trap.c:1480 reset_signal_handlers), so
        // SIGPIPE is SIG_DFL and a write that meets a pipe with no
        // readers is the child's SIGPIPE death — silent, status 141.
        // restore_original_signals preserves a live ignored disposition
        // (trap.c:1433-1452), so `trap '' PIPE` instead reaches the
        // report path below as EPIPE. Unwind the SIGPIPE-shaped verdict;
        // the -c/script driver maps it to the child's 141 with no
        // diagnostic.
        if super::shell_options::is_broken_pipe_error(error)
            && self.respawned_child_broken_pipe_dies()
        {
            return Err(ExecuteError::BrokenPipe);
        }
        let mut owner = command;
        loop {
            if let Some(inner) = &owner.inverted_command {
                owner = &inner.command;
            } else if let Some(inner) = &owner.time_command {
                owner = &inner.command;
            } else if let Some(inner) = &owner.background_command {
                owner = &inner.command;
            } else {
                break;
            }
        }
        // GNU execute_cmd.c:854 do_redirections runs BEFORE the switch
        // stamps the command's own line — only cm_cond / cm_arith /
        // cm_arith_for report through executing_line_number's own-line
        // special case (execute_cmd.c:412-428) — so a compound command's
        // own redirect-open failure reports the AMBIENT line (the
        // enclosing frame's pinned line), not the compound's first line
        // the funnel stamped into CURRENT_LINE (rubash#3183: a multiline
        // top-level `for' reports its `done' line; inside `( ... )' the
        // subshell's `)' line; inside a function the definition's body
        // line). The cm_arith / cm_cond owners excluded from the
        // ambient class report at their COMPLETION line instead (their
        // parser stamp lands on the closing token). Try the
        // specially-composed message first for either class; when
        // identification fails the original composition below runs
        // byte-identical, so non-redirect IoErrors and simple commands
        // are untouched.
        let report_line = if super::command_text::compound_redirect_error_is_ambient(owner) {
            self.ambient_line.get().or(owner.end_line).or(owner.line)
        } else if super::command_text::redirect_error_uses_completion_line(owner) {
            super::command_text::redirect_error_completion_line(owner)
        } else {
            None
        };
        if let Some(line) = report_line {
            let prefix = self.error_prefix_at_line(line);
            let mut ambient_stderr = Vec::new();
            writeln!(
                &mut ambient_stderr,
                "{}{}",
                prefix,
                crate::posix_errors::message(error)
            )?;
            if self
                .failing_open_redirect_index_with_prefix(owner, &ambient_stderr, &prefix)
                .is_some()
            {
                let _ = self.write_redirect_diagnostic_routed_with_prefix(
                    owner,
                    &ambient_stderr,
                    &prefix,
                );
                self.exit_code = 1;
                return Ok(());
            }
        }
        let mut stderr = Vec::new();
        // GNU redir.c:135 redirection_error (internal_error family) honors
        // gnu_errfmt (rubash#1038).
        writeln!(
            &mut stderr,
            "{}{}",
            self.error_prefix(),
            crate::posix_errors::message(error)
        )?;
        if self.failing_open_redirect_index(owner, &stderr).is_some() {
            // A routed write that itself fails (closed fd 2) is lost like
            // GNU's builtin_error — never a second diagnostic (rubash#699).
            let _ = self.write_redirect_diagnostic_routed(owner, &stderr);
        } else {
            let _ = self.write_default_stderr(&stderr);
        }
        self.exit_code = 1;
        Ok(())
    }

    /// rubash#1497: the node shapes GNU's fork optimization accepts
    /// for the last command of a -c string (builtins/evalstring.c:106
    /// should_optimize_fork: a cm_simple command, not a pipeline
    /// element, carrying no redirections; parse_and_execute also
    /// refuses CMD_TIME_PIPELINE / CMD_INVERT_RETURN carriers). Prefix
    /// assignments are fine — they fold into the child's environment
    /// exactly as in the fork path. A folded &&/|| list qualifies
    /// through its last element, mirroring optimize_connection_fork
    /// (builtins/evalstring.c:148).
    ///
    pub(in crate::executor) fn execute_inverted_pipeline(
        &mut self,
        commands: &[CommandNode],
        index: usize,
    ) -> Result<Option<usize>, ExecuteError> {
        // TODO(parse.y/execute_cmd.c/execute_pipeline): Bash attaches `!` to a
        // pipeline command node and executes the whole pipeline before status
        // inversion. Rubash still flattens pipelines into simple commands, so
        // cover the small status-only cases used by upstream invert.tests.
        let Some(command) = commands.get(index) else {
            return Ok(None);
        };

        if !command.inverted || command.pipe.is_none() {
            return Ok(None);
        }

        let mut pipeline = vec![command];
        let mut end = index;
        while commands
            .get(end)
            .is_some_and(|command| command.pipe.is_some())
        {
            end += 1;
            let Some(next) = commands.get(end) else {
                return Ok(None);
            };
            pipeline.push(next);
        }

        // The parser stores the complete pipeline on the first inverted command.
        // Execute that pipeline through the normal stage executor so output,
        // PIPESTATUS, pipefail, and command failures retain their real semantics.
        if let Some(pipeline_command) = &command.pipeline_command {
            self.with_errexit_suppressed(|executor| {
                executor.execute_pipeline_command(pipeline_command)
            })?;
            // rubash#846: pipeline-level `!` always flips (GNU
            // execute_cmd.c:763 wait-side); consume any stage-set mark — the
            // pipeline owns the adjudicated status from here.
            self.take_compound_redirect_failed();
            self.exit_code = invert_exit_status(self.exit_code);
            return Ok(Some(end + 1));
        }

        // Keep the flattened fallback for parser forms that do not yet expose a
        // PipelineCommand, but do not use it when the real pipeline is available.
        for command in pipeline {
            self.execute_command(command)?;
        }
        // rubash#846: same pipeline-level always-flip rule as above.
        self.take_compound_redirect_failed();
        self.exit_code = invert_exit_status(self.exit_code);
        Ok(Some(end + 1))
    }

    /// rubash#720 form 2: the wait-side ERR adjudication for a closing flat
    /// `f() ( list )` region. GNU runs it in the frame that waited for the
    /// subshell fork — wait_for then run_error_trap keyed on the subshell
    /// command itself (execute_cmd.c:756-778; the site checks user_subshell,
    /// was_error_trap, ignore_return, invert and the status, with no
    /// &&/|| exemption). The forkless region has no subshell node: the
    /// opener command stands in for the gates (its invert/and_or context is
    /// the region's own parse context), the text is the region's print_cmd
    /// rendering, and the line is the opener's close-paren end_line
    /// (execute_cmd.c:696). Callers run it after restore_flat_subshell, so
    /// the trap table is the parent's — GNU's child died with its own.
    pub(super) fn close_flat_region_err_adjudication(
        &mut self,
        commands: &[CommandNode],
        closer_index: usize,
    ) -> Result<(), ExecuteError> {
        let last = commands.len().saturating_sub(1);
        let Some(open_index) = (0..=closer_index.min(last))
            .rev()
            .find(|i| commands[*i].subshell)
        else {
            return Ok(());
        };
        let opener = &commands[open_index];
        let body = &commands[open_index..=closer_index.min(last)];
        let text = crate::executor::command_text::flat_subshell_region_source_text(body);
        let line = opener.subshell_end_line.or(opener.end_line);
        self.maybe_run_error_trap_for_flat_region(opener, text, line)
    }
}

pub(in crate::executor) fn is_closed_output_io_error(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::BrokenPipe || error.raw_os_error() == Some(232)
}

/// True for a compound whose body runs IN THIS PROCESS through the same
/// walker — `if`/`elif`/`else`, `while`/`until`, `for` (word and arithmetic),
/// `case`, `select` — so the body's aggregate status passes through it.
///
/// Issue #507: the walker below is also the nested walk a body runs under,
/// and every inner command already had its own errexit/ERR adjudication
/// there. A non-exempt inner failure unwinds as `ExecuteError::ExitCode`
/// before the compound ever returns (`set -e; if true; then false; fi` exits
/// via the inner `false`), so a nonzero aggregate that survives to the
/// compound level was produced by an EXEMPT inner failure — a `&&`/`||`
/// short-circuit arm or a `!` pipeline (POSIX XCU 2.14: -e is ignored for
/// "any command of an AND-OR list other than the last" and for `!`
/// pipelines). Re-adjudicating that inherited status here killed the shell
/// after `set -e; if true; then false && true; fi` where GNU prints `R` and
/// exits 0 — GNU's execute_if_command (execute_cmd.c:5200 family) hands the
/// body's status up without an errexit check of its own: one adjudication
/// per failure, at the site that produced it.
///
/// Deliberately NOT pass-through — the aggregate is a fresh status this
/// level owns, and the errexit/ERR checks stay live for them:
/// - `subshell_command` — GNU forks it; nothing adjudicated inside the
///   child, so the parent sees the wait status fresh (`set -e; (false &&
///   true)` exits 1; execute_command's post-compound errexit check owns it).
/// - `conditional_command` (`[[ ]]`) and `arithmetic_command` (`(( ))`) —
///   these ARE the innermost failing command (`set -e; [[ 1 = 2 ]]` exits 1).
/// - a function call — the call's status belongs to the call (`f() { false
///   && true; }; f` exits 1).
/// - a compound's own failed redirection — the wrapper's failure, not an
///   inherited one (`set -e; { :; } > /nonexistent/x` exits 1).
pub(in crate::executor) fn command_status_produced_by_body(command: &CommandNode) -> bool {
    command.if_command.is_some()
        || command.loop_command.is_some()
        || command.for_command.is_some()
        || command.case_command.is_some()
        || command.select_command.is_some()
}
