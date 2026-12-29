use super::*;

impl Session {
    /// The post-run flag accounting both shipped hosts poll by
    /// hand, folded into the outcome value: a parse-flagged
    /// run's pending jump is the reader discard, not an exit
    /// (the startup-file rule of rubash#1158, applied to every
    /// driver route); a real exit jump becomes
    /// [`Flow::ExitRequested`]. The outcome's classification
    /// (GAP-1) records the adjudicated reads — `exit_jump` is
    /// the corrected jump (Q6 arm B: an errexit unwind is not a
    /// jump), and `unwind` carries the adjudicated stop kind.
    /// Q6 arm B: this route now computes the same errexit
    /// verdict as the grouped driver through
    /// `script_driver::errexit_break_verdict` (arm A reported
    /// `errexit_break: false` here unconditionally — the
    /// line-route hole); the stdin feeder's own stop rule can
    /// now read the adjudicated fields instead of re-deriving.
    pub(super) fn outcome_after_driver(
        &mut self,
        status: i32,
        source_name: Option<&str>,
    ) -> RunOutcome {
        let parse_error = self.executor.take_parse_error();
        // Q6 arm B: same fact reads and the same adjudication
        // order as the grouped driver — the raw jump corrected
        // by the executor's errexit-unwind mark, the discard
        // record surfaced as a field, and the shared errexit
        // verdict computed (arm A hardcoded `errexit_break:
        // false` on this route: the line-route errexit hole).
        // Precedence, identical to the grouped loop: a real
        // jump that counts (not riding a parse abort) outranks
        // the verdict; a parse abort discards the jump but an
        // armed verdict on the parse status still adjudicates
        // the break (GNU's interactive reader exits on a syntax
        // error under `set -e`); a signal discard does NOT
        // preempt the verdict (it abandons the line; the
        // verdict on the interrupted status decides the
        // session — Q6 pty evidence on GNU 5.3.20).
        let exit_jump_raw = self.executor.take_exit_jump_pending();
        let errexit_unwind = self.executor.take_errexit_unwind_armed();
        let exit_jump = exit_jump_raw && !errexit_unwind;
        let discarded = self.executor.take_unit_signal_discard();
        let expansion_discarded = self.executor.take_unit_expansion_error_discard();
        // rubash#2810: the same per-unit take as the grouped route —
        // a cancelled unit reports its own flow beside the script
        // unwind classes.
        let cancelled = self.executor.take_unit_cancelled();
        let errexit_break = script_driver::errexit_break_verdict(&self.executor, status);
        let unwind = if exit_jump && !parse_error {
            Some(RunUnwind::ExitJump)
        } else if errexit_break {
            Some(RunUnwind::ErrexitBreak)
        } else {
            None
        };
        let flow = if cancelled {
            Flow::Cancelled
        } else {
            match unwind {
                Some(RunUnwind::ExitJump) => Flow::ExitRequested(status),
                Some(RunUnwind::ErrexitBreak) => Flow::ErrexitBreak(status),
                None => Flow::Completed,
            }
        };
        RunOutcome {
            status,
            flow,
            diagnostics: self.drain_run_diagnostics(source_name),
            classification: RunClassification {
                parse_error,
                signal_discard: discarded,
                expansion_error_discard: expansion_discarded,
                exit_jump,
                exit_jump_raw,
                errexit_break,
                last_inverted: self.executor.last_command_inverted(),
                unwind,
                cancelled,
            },
        }
    }

    /// GAP-2: drain the executor's armed run-diagnostics
    /// capture into contract values — one [`Diagnostic`] per
    /// recorded parse diagnostic, stamped with the run's
    /// source name, each also delivered to the session's
    /// diagnostic sink (the delivery [`Session::parse`]
    /// already performs for its own production). An unarmed
    /// or silent run drains empty.
    pub(super) fn drain_run_diagnostics(&mut self, source_name: Option<&str>) -> Vec<Diagnostic> {
        let records = self.executor.take_run_diagnostics();
        let mut diagnostics = Vec::with_capacity(records.len());
        for record in records {
            let diagnostic = Diagnostic {
                kind: DiagnosticKind::Parse,
                message: record.message,
                source_name: source_name.map(str::to_string),
                line: record.line,
                status: None,
            };
            if let Some(sink) = self.diagnostic_sink.as_mut() {
                sink.diagnostic(&diagnostic);
            }
            diagnostics.push(diagnostic);
        }
        diagnostics
    }

    pub(super) fn startup_files_for(&mut self, class: StartupClass) -> Vec<PathBuf> {
        if let Some(policy) = self.rc_policy.as_mut() {
            let context = StartupContext {
                home: self.executor.get_env("HOME").map(str::to_string),
                rc_override: self.rc_override.clone(),
                bash_env: crate::invocation::bash_env_file(&self.executor),
            };
            return policy.startup_files(class, &context);
        }
        match class {
            StartupClass::LoginProfile => self.default_login_profile_files(),
            StartupClass::InteractiveRc => {
                let home = self.executor.get_env("HOME").unwrap_or_default();
                if home.is_empty() {
                    return Vec::new();
                }
                crate::invocation::nonlogin_interactive_files(
                    home,
                    self.rc_override.as_deref(),
                    |path| std::fs::metadata(self.executor.resolve_shell_path(path)).is_ok(),
                )
                .into_iter()
                .map(PathBuf::from)
                .collect()
            }
            StartupClass::EnvFile => crate::invocation::bash_env_file(&self.executor)
                .into_iter()
                .map(PathBuf::from)
                .collect(),
        }
    }

    /// The default login chain: the engine's
    /// `invocation::login_profile_files` list.
    #[cfg(not(windows))]
    fn default_login_profile_files(&self) -> Vec<PathBuf> {
        let home = self.executor.get_env("HOME").unwrap_or_default();
        if home.is_empty() {
            return Vec::new();
        }
        crate::invocation::login_profile_files(home, |path| {
            std::fs::metadata(self.executor.resolve_shell_path(path)).is_ok()
        })
        .into_iter()
        .map(PathBuf::from)
        .collect()
    }

    /// The login chain is a Unix requirement; on Windows there
    /// is no real login concept and the shipped binary's branch
    /// sources nothing (kept deliberately, rubash#1158).
    #[cfg(windows)]
    fn default_login_profile_files(&self) -> Vec<PathBuf> {
        Vec::new()
    }

    /// One startup file, with the binary's `run_init_file`
    /// semantics (src/main.rs): the sourced-file context is
    /// established for the run and restored afterwards; a
    /// parse error consumes the discard jump so a broken file
    /// cannot end startup, while a real `exit` stays pending
    /// for the caller to see.
    pub(super) fn source_one_startup_file(&mut self, init_file: &str) -> Result<i32, SessionError> {
        let path = self.executor.resolve_shell_path(init_file);
        let contents =
            script_driver::read_script_bytes(&path).map_err(|error| SessionError::Execution {
                status: Some(1),
                message: format!("{init_file}: {}", crate::posix_errors::message(&error)),
            })?;
        self.executor.set_env("__RUBASH_INTERACTIVE_FLAG_OFF", "1");
        let old_in_source = self
            .executor
            .get_env("__RUBASH_IN_SOURCE")
            .map(str::to_string);
        let old_script_name = self
            .executor
            .get_env("__RUBASH_SCRIPT_NAME")
            .map(str::to_string);
        self.executor.set_env("__RUBASH_IN_SOURCE", "1");
        self.executor.set_env("__RUBASH_SCRIPT_NAME", init_file);
        let _ = self.executor.take_parse_error();
        let status = script_driver::run_source(&mut self.executor, &contents, false);
        if self.executor.take_parse_error() {
            self.executor.take_exit_jump_pending();
        }
        match old_script_name {
            Some(value) => self.executor.set_env("__RUBASH_SCRIPT_NAME", &value),
            None => self.executor.remove_env("__RUBASH_SCRIPT_NAME"),
        }
        match old_in_source {
            Some(value) => self.executor.set_env("__RUBASH_IN_SOURCE", &value),
            None => self.executor.remove_env("__RUBASH_IN_SOURCE"),
        }
        self.executor.remove_env("__RUBASH_INTERACTIVE_FLAG_OFF");
        Ok(status)
    }
}

/// Extract the §6.3 value from the parser's error node: the
/// message is the node's stored marker text (the plain marker
/// verbatim; the near-token and EOF-compound markers in the
/// same wording the text form's report renders from those
/// fields), the line the node's own stamp.
pub(super) fn diagnostic_from_error_node(
    node: &crate::parser::CommandNode,
    source_name: Option<&str>,
) -> Diagnostic {
    let sep = crate::executor::markers::PARSE_ERROR_FIELD_SEP;
    let (message, line) = if let Some(message) = node.get_assignment("__RUBASH_PARSE_ERROR__") {
        (message.clone(), node.line)
    } else if let Some(spec) = node.get_assignment("__RUBASH_PARSE_ERROR_NEAR__") {
        let mut fields = spec.split(sep);
        let token = fields.next().unwrap_or_default();
        let line = fields
            .next()
            .and_then(|value| value.parse::<usize>().ok())
            .or(node.line);
        (
            format!("syntax error near unexpected token `{token}'"),
            line,
        )
    } else if node.get_assignment("__RUBASH_PARSE_ERROR_EOF__").is_some() {
        // Plain end-of-input error (dangling `|`/`&&`/`||`): GNU parse.y
        // yyerror "syntax error: unexpected end of file" at the line after
        // the node's line (deep-audit B6-F1).
        (
            "syntax error: unexpected end of file".to_string(),
            node.line.map(|line| line + 1).or(node.line),
        )
    } else if let Some(spec) = node.get_assignment("__RUBASH_PARSE_ERROR_EOF_COMPOUND__") {
        let mut fields = spec.split(sep);
        let name = fields.next().unwrap_or("(");
        let open_line = fields
            .next()
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(1);
        let eof_line = fields.next().and_then(|value| value.parse::<usize>().ok());
        (
            format!(
                "syntax error: unexpected end of file from `{name}' command on line {open_line}"
            ),
            eof_line.or(node.line),
        )
    } else {
        ("syntax error".to_string(), node.line)
    };
    Diagnostic {
        kind: DiagnosticKind::Parse,
        message,
        source_name: source_name.map(str::to_string),
        line,
        status: None,
    }
}
