use super::super::*;

impl Executor {
    pub fn mark_parse_error(&mut self) {
        self.parse_error_occurred = true;
    }

    /// Whether a command-substitution body parse error is CONTAINED
    /// in the substituted child — GNU parses the body in the child at
    /// execution time (subst.c string_locale -> parse_and_execute) —
    /// when the body is an old-style backtick substitution (ambient
    /// `backtick_body_diagnostic`, issue #515) or an arithmetic
    /// fallback (ambient `arith_fallback_comsub_body`, rubash#2677:
    /// a `$((` span that failed chk_arithsub and fell back to a
    /// command substitution, subst.c:10841-10866). A contained error
    /// kills only the child — substitution empty, status 2, script
    /// continues — while a plain `$(`-body error is a read-time
    /// failure of the enclosing command and stays fatal.
    pub(in crate::executor) fn comsub_body_parse_is_contained(&self) -> bool {
        self.backtick_body_diagnostic.get() || self.arith_fallback_comsub_body.get()
    }

    /// Latch a command-substitution body parse error. When the failing
    /// body is an old-style backtick substitution (ambient
    /// `backtick_body_diagnostic`) or an arithmetic fallback
    /// (ambient `arith_fallback_comsub_body`, rubash#2677), the
    /// companion backtick latch records the contained origin: GNU
    /// parses such a body in the substituted child at execution time
    /// (subst.c string_locale -> parse_and_execute), so the error
    /// kills only the child — substitution empty, status 2, script
    /// continues (issue #515) — while a `$(`-body error is a
    /// read-time failure of the enclosing command and stays fatal.
    pub(in crate::executor) fn latch_command_substitution_parse_error(&self) {
        self.last_command_substitution_parse_error.set(true);
        if self.comsub_body_parse_is_contained() {
            self.last_command_substitution_parse_error_backtick
                .set(true);
        }
    }

    /// The exit status a latched `$(`-body read-time parse failure
    /// aborts THIS executor with (rubash#2787). GNU treats the body
    /// grammar error as a parse failure of the enclosing input, and
    /// the DRIVER that owns the input picks the status: the file and
    /// stdin readers exit 2 (the parser_error exit, error.c:300-316),
    /// but run_one_command (shell.c:1457-1482) maps the `-c` string's
    /// FORCE_EOF unwind to `last_command_exit_value = 127`
    /// (shell.c:1471-1472) — so `bash -c 'echo $(a |)'` exits 127
    /// while the same body in a script file exits 2. With errexit
    /// armed the report exits before the remap and the status stays
    /// 2 (`bash -e -c 'echo $(a |)'` → 2). An executor INSIDE the
    /// failing input (a command-substitution body, a `( )` subshell)
    /// is a contained child: it exits 2 and the latch re-aborts each
    /// enclosing list with that list's own value, so the 127 is
    /// produced by the top `-c` executor, never by a nested one. The
    /// substitution's own recorded status stays 2 everywhere — only
    /// the abort status is driver-remapped. Sibling of
    /// expansion_fatal_status (parameter_errors.rs), which encodes
    /// the same shell.c:1471 remap for the expansion-error family.
    pub(in crate::executor) fn comsub_parse_error_abort_status(&self) -> i32 {
        if self
            .shell_state
            .env_vars
            .contains_key("__RUBASH_COMSUB_BODY")
            || self.shell_state.subshell_depth.get() > 0
        {
            2
        } else if self.shell_state.env_vars.contains_key("__RUBASH_IS_C") {
            if self.errexit_enabled() {
                2
            } else {
                127
            }
        } else {
            2
        }
    }

    /// GNU parse.y:6865/6886 (report_syntax_error): the offending-input-line
    /// echo (`print_offending_line', parse.y:6814) is suppressed only for
    /// the interactive shell's OWN input stream — a line read from a FILE
    /// echoes in both modes (verified vs the GNU 5.3.20 oracle:
    /// `printf 'if then\n' | bash -i` prints no `` `if then' `` line, but
    /// `bash -i -c 'source badrc'` and `--rcfile badrc -i` both print
    /// `bash: badrc: line 1: \`if then'`; the earlier `bash -i < err.sh`
    /// verification covered only the stdin-stream case). Every
    /// `__RUBASH_PARSE_SOURCE__' echo site must consult this gate.
    pub(in crate::executor) fn offending_line_echo_enabled(&self) -> bool {
        !self.invocation_interactive() || self.in_source_context()
    }

    /// GNU error.c:324-327 (parser_error): when `exit_immediately_on_error`
    /// is live at diagnostic time the first line of a syntax-error report is
    /// followed by an immediate exit_shell(2). The dynamic state mirrors
    /// GNU's: errexit enabled and not suspended (execute_cmd.c:4998-5016
    /// clears exit_immediately_on_error around eval/source under
    /// CMD_IGNORE_RETURN; rubash's with_errexit_suppressed marks the same
    /// contexts). Records the exit so the eval containment propagates the
    /// ExitCode instead of converting it into eval's rc=2.
    pub(in crate::executor) fn errexit_active_at_diagnostic(&self) -> bool {
        let active = self.errexit_enabled() && self.errexit_is_active();
        if active {
            self.parser_error_errexited.set(true);
        }
        active
    }

    /// Read-only form of GNU's live `exit_immediately_on_error` for callers
    /// outside crate::executor (the script drivers' parser_error sites):
    /// true when errexit is enabled and not suspended. GNU error.c:324-327
    /// forces exit status 2 at a parser_error under this state (rubash#306).
    pub(crate) fn errexit_live_at_diagnostic(&self) -> bool {
        self.errexit_enabled() && self.errexit_is_active()
    }

    /// Emit the stored `__RUBASH_PARSE_ERROR__`/`__RUBASH_PARSE_SOURCE__`
    /// diagnostic for a command node — the same text the parse-error arm in
    /// execute_command prints. Shared so a command-substitution body that
    /// parsed to an error node can report GNU's `syntax error near ...`
    /// lines without executing the broken ast.
    ///
    /// Every line goes through write_diagnostic_fd2, never raw eprintln:
    /// GNU parser_error (error.c) writes to fd 2 AS CURRENTLY BOUND, so a
    /// parse error inside an eval/source body honors the caller's
    /// redirections (`eval '...' 2>&1` routes the diagnostic to stdout;
    /// rubash#1609, the #167 family).
    pub(in crate::executor) fn report_command_parse_error(&self, cmd: &crate::parser::CommandNode) {
        // The compound-EOF shape (parse.y yyerror EOF path, printed by the
        // execute_command arm for top-level nodes): a node carrying the
        // EOF_COMPOUND marker reports `syntax error: unexpected end of
        // file from `X' command on line N' — the plain-marker arm below
        // would misrender it as the near shape. Under the ambient
        // contained-child window (backtick, issue #515, or
        // arith-fallback, rubash#2677) the prefix is GNU's
        // parse_and_execute child name; otherwise the enclosing script's.
        if let Some(spec) = cmd.get_assignment("__RUBASH_PARSE_ERROR_EOF_COMPOUND__") {
            let mut fields = spec.split(crate::executor::markers::PARSE_ERROR_FIELD_SEP);
            let compound_name = fields.next().unwrap_or("(");
            let _open_line = fields
                .next()
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(1);
            let eof_line = fields
                .next()
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(1);
            let prefix = if self.comsub_body_parse_is_contained() {
                self.comsub_eof_error_diagnostic(eof_line)
            } else {
                self.parser_error_prefix_for_line(eof_line)
            };
            self.write_diagnostic_fd2(
                format!(
                    "{prefix}syntax error: unexpected end of file from `{compound_name}' command on line {_open_line}\n"
                )
                .as_bytes(),
            );
            self.record_run_diagnostic(
                format!(
                    "syntax error: unexpected end of file from `{compound_name}' command on line {_open_line}"
                ),
                Some(eof_line),
            );
            return;
        }
        // The COND encoding reaches this renderer through the same
        // delegate sites (a backtick body whose error is a malformed
        // conditional): render it like execute_command's COND arm —
        // each classifier message, then the near/EOF tail — under the
        // ambient contained-child prefix (backtick or arith-fallback)
        // when that window is live. The
        // bare-message fallback below would drop the whole report
        // (`` `[[ a ==]]` ``, rubash#2751).
        if let Some(spec) = cmd.get_assignment("__RUBASH_PARSE_ERROR_COND__") {
            let sep = crate::executor::markers::PARSE_ERROR_FIELD_SEP;
            let mut fields = spec.split(sep);
            let shape = fields.next().unwrap_or("near").to_string();
            let aux_a = fields.next().unwrap_or_default().to_string();
            let aux_b = fields
                .next()
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(1);
            let prefix_for = |this: &Self, line: usize| {
                if this.comsub_body_parse_is_contained() {
                    this.comsub_eof_error_diagnostic(line)
                } else {
                    this.parser_error_prefix_for_line(line)
                }
            };
            for field in fields {
                let (line, message) = field
                    .split_once('\u{1}')
                    .map(|(line, msg)| (line.parse::<usize>().unwrap_or(1), msg))
                    .unwrap_or((1, field));
                self.write_diagnostic_fd2(
                    format!("{}{}\n", prefix_for(self, line), message).as_bytes(),
                );
                self.record_run_diagnostic(message.to_string(), Some(line));
                if self.errexit_active_at_diagnostic() {
                    return;
                }
            }
            if shape == "eof" {
                self.write_diagnostic_fd2(
                    format!(
                        "{}syntax error: unexpected end of file from `[[' command on line {aux_a}\n",
                        prefix_for(self, aux_b)
                    )
                    .as_bytes(),
                );
                self.record_run_diagnostic(
                    format!(
                        "syntax error: unexpected end of file from `[[' command on line {aux_a}"
                    ),
                    Some(aux_b),
                );
                self.errexit_active_at_diagnostic();
            } else if shape != "bare" {
                self.write_diagnostic_fd2(
                    format!("{}syntax error near `{aux_a}'\n", prefix_for(self, aux_b)).as_bytes(),
                );
                self.record_run_diagnostic(format!("syntax error near `{aux_a}'"), Some(aux_b));
                if self.errexit_active_at_diagnostic() {
                    return;
                }
                if self.offending_line_echo_enabled() {
                    if let Some(source) = cmd.get_assignment("__RUBASH_PARSE_SOURCE__") {
                        self.write_diagnostic_fd2(
                            format!(
                                "{}`{}'\n",
                                prefix_for(self, aux_b),
                                super::super::command_execute::parse_error_source_display(source)
                            )
                            .as_bytes(),
                        );
                    }
                }
            }
            return;
        }
        // The NEAR encoding reaches this renderer through the
        // delegate sites (the backtick child's body report, the
        // session/function error paths): render it exactly like
        // execute_command's NEAR arm — the bare-message fallback below
        // would print `syntax error near unexpected token' with the
        // offender's name dropped (`` `while do done` ``,
        // rubash#2751).
        if let Some(spec) = cmd.get_assignment("__RUBASH_PARSE_ERROR_NEAR__") {
            let mut fields = spec.split(crate::executor::markers::PARSE_ERROR_FIELD_SEP);
            let token = fields.next().unwrap_or_default();
            let line = fields
                .next()
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or_else(|| cmd.line.unwrap_or(1));
            let prefix = if self.comsub_body_parse_is_contained() {
                self.comsub_eof_error_diagnostic(line)
            } else {
                self.parser_error_prefix_for_line(line)
            };
            self.write_diagnostic_fd2(
                format!("{prefix}syntax error near unexpected token `{token}'\n").as_bytes(),
            );
            self.record_run_diagnostic(
                format!("syntax error near unexpected token `{token}'"),
                Some(line),
            );
            if self.errexit_active_at_diagnostic() {
                return;
            }
            if self.offending_line_echo_enabled() {
                if let Some(source) = cmd.get_assignment("__RUBASH_PARSE_SOURCE__") {
                    self.write_diagnostic_fd2(format!("{prefix}`{source}'\n").as_bytes());
                }
            }
            return;
        }
        // The plain-EOF encoding (a body that ran out mid-list, e.g.
        // `` `echo hi |` ``): GNU's child reports `syntax error:
        // unexpected end of file' at the end-of-input line — the same
        // shape execute_command's EOF arm renders.
        if cmd.has_assignment("__RUBASH_PARSE_ERROR_EOF__") {
            let eof_line = cmd.line.map(|line| line + 1).unwrap_or(1);
            let prefix = if self.comsub_body_parse_is_contained() {
                self.comsub_eof_error_diagnostic(eof_line)
            } else {
                self.parser_error_prefix_for_line(eof_line)
            };
            self.write_diagnostic_fd2(
                format!("{prefix}syntax error: unexpected end of file\n").as_bytes(),
            );
            self.record_run_diagnostic(
                "syntax error: unexpected end of file".to_string(),
                Some(eof_line),
            );
            self.errexit_active_at_diagnostic();
            return;
        }
        let message = cmd
            .get_assignment("__RUBASH_PARSE_ERROR__")
            .map(String::as_str)
            .unwrap_or("unexpected token");
        // GNU parser_error (parse.y:6839 via error.c:300-316) cites the
        // parser's line_number AT the error — the offending token's line,
        // which the error node records (push_unexpected_token_error and the
        // subtree propagation both stamp it). A multi-line script's ambient
        // CURRENT_LINE is the LAST line read, not the failure line
        // (rubash#390: `while :; do case x in\nesac) ...` reports the
        // `esac)' line, not the `done' line).
        // A BACKTICK or arith-fallback body's report renders under GNU's
        // parse_and_execute child name (subst.c:7413 passes "command
        // substitution" as whom; error.c:300-316 prefixes `name: command
        // substitution: line N: `) — the enclosing script's prefix is the
        // `$(`-body shape, where the outer parse owns the diagnostic
        // (issue #515, rubash#2677).
        let prefix = match cmd.line {
            Some(line) if self.comsub_body_parse_is_contained() => {
                self.comsub_eof_error_diagnostic(line)
            }
            Some(line) => self.parser_error_prefix_for_line(line),
            None => self.parser_error_prefix(),
        };
        // A matched-pair EOF message (`unexpected EOF while looking
        // for matching `)'') is a COMPLETE diagnostic — GNU's
        // parse_matched_pair reports it through parser_error directly
        // (parse.y:3908-3915), with no `syntax error near' wrapper and
        // no offending-line echo. Rendering it through the near arm
        // below would manufacture the nonsense form `syntax error
        // near unexpected EOF...' (rubash#2749: the arithmetic-`for'
        // header scan's EOF node reaches this renderer via eval).
        let verbatim = message.starts_with("syntax error:")
            || message.starts_with("arithmetic syntax error:")
            || message.starts_with("unexpected EOF while looking for matching");
        if verbatim {
            self.write_diagnostic_fd2(format!("{prefix}{message}\n").as_bytes());
            self.record_run_diagnostic(message.to_string(), cmd.line);
            // GNU error.c:324-327 (parser_error): with
            // exit_immediately_on_error set, the first diagnostic line is
            // followed by an immediate exit_shell(2) — the second line of
            // the report never prints and no enclosing eval/source
            // containment applies (rubash#306).
            if self.errexit_active_at_diagnostic() {
                return;
            }
            // parse.y:6865: the offending-line echo is non-interactive only.
            if message.starts_with("syntax error:") && self.offending_line_echo_enabled() {
                if let Some(source) = cmd.get_assignment("__RUBASH_PARSE_SOURCE__") {
                    self.write_diagnostic_fd2(
                        format!("{prefix}syntax error: `{source}'\n").as_bytes(),
                    );
                }
            }
        } else {
            let message =
                super::super::command_execute::bash_style_unexpected_token_message(message);
            self.write_diagnostic_fd2(format!("{prefix}syntax error near {message}\n").as_bytes());
            self.record_run_diagnostic(format!("syntax error near {message}"), cmd.line);
            if self.errexit_active_at_diagnostic() {
                return;
            }
            // GNU parse.y:6813-6826 print_offending_line echoes the current
            // shell_input_line verbatim — only trailing newlines are
            // stripped; leading whitespace and the original spacing
            // (`if :;then ...') stay as read (rubash#285: the old
            // trim/`;then' display rewrite corrupted the physical line).
            // parse.y:6865: the echo is non-interactive only.
            if self.offending_line_echo_enabled() {
                if let Some(source) = cmd.get_assignment("__RUBASH_PARSE_SOURCE__") {
                    self.write_diagnostic_fd2(format!("{prefix}`{source}'\n").as_bytes());
                }
            }
        }
    }

    /// rubash#2783: the offending-line echo for a command-substitution
    /// body error — the physical line of the ENCLOSING input at the
    /// error's line (GNU print_offending_line, parse.y:6814, over
    /// shell_input_line), read out of the reader unit text the driver
    /// parked on the shell state for the executing unit's extent.
    /// Falls back to the body fragment stored on the error node when
    /// no unit text is parked (eval strings run through their own
    /// parse_and_execute route, not the reader-unit driver) or when
    /// the line sits outside the parked unit.
    pub(in crate::executor) fn comsub_body_echo_source(&self, line: usize, stored: &str) -> String {
        let unit = self.shell_state.reader_unit_source.borrow();
        if let Some((text, offset)) = unit.as_ref() {
            if line > *offset {
                if let Some(found) = text.lines().nth(line - offset - 1) {
                    return found.to_string();
                }
            }
        }
        stored.to_string()
    }

    /// rubash#2751: report a substitution-body parse error in GNU's
    /// read-time shape. GNU parses the body inside the enclosing reader
    /// with shell_eof_token = the construct's closer (parse.y:4519-4521
    /// for `$(`, parse.y:4727 `closer = shell_eof_token = funsub ? '}' :
    /// ')'` for `${`), so the report is the enclosing command's own
    /// yyerror, re-presented at the body boundary — `funsub` selects the
    /// `}'` closer a `${ cmds; }`/`${| cmds; }` body names (rubash#4017):
    /// - a NEAR error gains the suffix ` while looking for matching
    ///   `X'` (`echo $(if then)' names `then' with the `)' suffix, a
    ///   funsub body with `}');
    /// - an error that ran the body into its end (plain EOF,
    ///   compound-EOF, conditional-EOF) names the closer itself — the
    ///   token the reader actually tripped on at the body boundary
    ///   (`echo $(if true; then echo)' names `)', a funsub body `}');
    /// - a conditional's follow-on walk (the SHORT near form, which
    ///   GNU computes with error_token_from_text over the enclosing
    ///   line) extends over the closer ONLY when it is glued to the
    ///   conditional's end (`$([[ a == ]])' names `]])'); a stored
    ///   near that is itself a break character (`;' from a glued
    ///   separator follower) stands alone, and a conditional that does
    ///   not end the body keeps its body-level near. `body_text` is the
    ///   extracted body, whose end is where the enclosing closer sat.
    /// The echo line is the physical line of the enclosing input at
    /// the error's line, read from the reader unit text the driver
    /// parks on the shell state (see [`Self::comsub_body_echo_source`]);
    ///
    /// routes with no parked unit text keep the stored body fragment.
    pub(crate) fn report_comsub_body_parse_error(
        &self,
        cmd: &crate::parser::CommandNode,
        body_text: Option<&str>,
        funsub: bool,
    ) {
        let sep = crate::executor::markers::PARSE_ERROR_FIELD_SEP;
        // GNU's shell_eof_token for this body (parse.y:4727): `}' for a
        // `${ cmds; }`/`${| cmds; }` funsub, `)' for `$(`.
        let close = if funsub { '}' } else { ')' };
        let eof_token = close.to_string();
        if let Some(spec) = cmd.get_assignment("__RUBASH_PARSE_ERROR_COND__") {
            let mut fields = spec.split(sep);
            let shape = fields.next().unwrap_or("near").to_string();
            let aux_a = fields.next().unwrap_or_default().to_string();
            let aux_b = fields
                .next()
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(1);
            let messages: Vec<(usize, String)> = fields
                .filter_map(|field| {
                    field
                        .split_once('\u{1}')
                        .map(|(line, msg)| (line.parse::<usize>().unwrap_or(1), msg.to_string()))
                })
                .collect();
            for (line, message) in &messages {
                self.write_diagnostic_fd2(
                    format!("{}{}\n", self.parser_error_prefix_for_line(*line), message).as_bytes(),
                );
                self.record_run_diagnostic(message.clone(), Some(*line));
                if self.errexit_active_at_diagnostic() {
                    return;
                }
            }
            match shape.as_str() {
                "bare" => {}
                "eof" => {
                    let paren_line = aux_b.saturating_sub(1).max(1);
                    self.write_diagnostic_fd2(
                        format!(
                            "{}syntax error near unexpected token `{eof_token}'\n",
                            self.parser_error_prefix_for_line(paren_line)
                        )
                        .as_bytes(),
                    );
                    self.record_run_diagnostic(
                        format!("syntax error near unexpected token `{eof_token}'"),
                        Some(paren_line),
                    );
                }
                _ => {
                    // The walk extends over the paren only when it was
                    // glued to the conditional's end: the extracted
                    // body then ends with the conditional's closing
                    // token (the node's last word, or the stored near
                    // itself for the absorbed-closer encoding, whose
                    // node carries no words). A break-character near
                    // (`;' / `|' / `&' from a follower) is where the
                    // walk stopped — it stands alone.
                    let break_only = matches!(aux_a.as_str(), ";" | "|" | "&");
                    let closer = cmd.words.last().map(String::as_str).unwrap_or(&aux_a);
                    let glued = !break_only && body_text.is_some_and(|text| text.ends_with(closer));
                    let near = if glued {
                        format!("{aux_a}{close}")
                    } else {
                        aux_a.clone()
                    };
                    self.write_diagnostic_fd2(
                        format!(
                            "{}syntax error near `{near}'\n",
                            self.parser_error_prefix_for_line(aux_b)
                        )
                        .as_bytes(),
                    );
                    self.record_run_diagnostic(format!("syntax error near `{near}'"), Some(aux_b));
                    if self.errexit_active_at_diagnostic() {
                        return;
                    }
                    if self.offending_line_echo_enabled() {
                        if let Some(source) = cmd.get_assignment("__RUBASH_PARSE_SOURCE__") {
                            let source = self.comsub_body_echo_source(aux_b, source);
                            self.write_diagnostic_fd2(
                                format!(
                                    "{}`{}'\n",
                                    self.parser_error_prefix_for_line(aux_b),
                                    super::super::command_execute::parse_error_source_display(
                                        &source
                                    )
                                )
                                .as_bytes(),
                            );
                        }
                    }
                }
            }
            return;
        }
        if let Some(spec) = cmd.get_assignment("__RUBASH_PARSE_ERROR_NEAR__") {
            let mut fields = spec.split(sep);
            let token = fields.next().unwrap_or_default().to_string();
            let line = fields
                .next()
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(1);
            // rubash#3405: GNU's suffix rule (parse.y:6858-6859) adds
            // "while looking for matching" only when the offending
            // token is NOT the sub-parse's EOF token. A missing-target
            // error whose operator is the body's LAST token — no
            // physical newline follows it inside the body text — died
            // on the comsub's own `)' (the stream's EOF token,
            // parse.y:4519): name it, without the suffix. An operator
            // followed by a real newline inside the body keeps
            // `newline' with the suffix.
            // rubash#3306: a literal closer offender IS the sub-parse's
            // EOF token itself (parse.y:4519-4521 for `$(`, parse.y:4727
            // for funsub) — same no-suffix rule, e.g. the empty pattern
            // of `$(case x in ())`.
            let died_on_body_eof = token == eof_token
                || (token == "newline"
                    && body_text.is_some_and(|text| {
                        let trimmed = text.trim_end_matches([' ', '\t', '\r']);
                        !trimmed.ends_with('\n')
                            && matches!(trimmed.chars().last(), Some('>' | '<' | '&' | '|'))
                    }));
            let (token, suffix) = if died_on_body_eof {
                (eof_token.clone(), String::new())
            } else {
                (token, format!(" while looking for matching `{close}'"))
            };
            self.write_diagnostic_fd2(
                format!(
                    "{}syntax error near unexpected token `{token}'{suffix}\n",
                    self.parser_error_prefix_for_line(line)
                )
                .as_bytes(),
            );
            self.record_run_diagnostic(
                format!("syntax error near unexpected token `{token}'{suffix}"),
                Some(line),
            );
            if self.errexit_active_at_diagnostic() {
                return;
            }
            if self.offending_line_echo_enabled() {
                if let Some(source) = cmd.get_assignment("__RUBASH_PARSE_SOURCE__") {
                    let source = self.comsub_body_echo_source(line, source);
                    self.write_diagnostic_fd2(
                        format!("{}`{}'\n", self.parser_error_prefix_for_line(line), source)
                            .as_bytes(),
                    );
                }
            }
            return;
        }
        if let Some(spec) = cmd.get_assignment("__RUBASH_PARSE_ERROR_EOF_COMPOUND__") {
            let mut fields = spec.split(sep);
            let _compound = fields.next();
            let _open_line = fields.next();
            let eof_line = fields
                .next()
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(1);
            let paren_line = eof_line.saturating_sub(1).max(1);
            self.write_diagnostic_fd2(
                format!(
                    "{}syntax error near unexpected token `{eof_token}'\n",
                    self.parser_error_prefix_for_line(paren_line)
                )
                .as_bytes(),
            );
            self.record_run_diagnostic(
                format!("syntax error near unexpected token `{eof_token}'"),
                Some(paren_line),
            );
            if self.errexit_active_at_diagnostic() {
                return;
            }
            if self.offending_line_echo_enabled() {
                // The compound-EOF producer records no offending line
                // of its own; the reader unit still names the enclosing
                // line (comsub_body_echo_source prefers it), which is
                // the line GNU's print_offending_line (parse.y:6814)
                // echoes for this body-boundary re-presentation
                // (rubash#3184: `: $( for z in 1 2 3; do )').
                let stored = cmd
                    .get_assignment("__RUBASH_PARSE_SOURCE__")
                    .map(String::as_str)
                    .unwrap_or("");
                let source = self.comsub_body_echo_source(paren_line, stored);
                if !source.is_empty() {
                    self.write_diagnostic_fd2(
                        format!(
                            "{}`{}'\n",
                            self.parser_error_prefix_for_line(paren_line),
                            source
                        )
                        .as_bytes(),
                    );
                }
            }
            return;
        }
        if cmd.has_assignment("__RUBASH_PARSE_ERROR_EOF__") {
            let paren_line = cmd.line.unwrap_or(1);
            self.write_diagnostic_fd2(
                format!(
                    "{}syntax error near unexpected token `{eof_token}'\n",
                    self.parser_error_prefix_for_line(paren_line)
                )
                .as_bytes(),
            );
            self.record_run_diagnostic(
                format!("syntax error near unexpected token `{eof_token}'"),
                Some(paren_line),
            );
            if self.errexit_active_at_diagnostic() {
                return;
            }
            if self.offending_line_echo_enabled() {
                if let Some(source) = cmd.get_assignment("__RUBASH_PARSE_SOURCE__") {
                    let source = self.comsub_body_echo_source(paren_line, source);
                    self.write_diagnostic_fd2(
                        format!(
                            "{}`{}'\n",
                            self.parser_error_prefix_for_line(paren_line),
                            source
                        )
                        .as_bytes(),
                    );
                }
            }
            return;
        }
        // The message encoding of a near error (`unexpected token
        // `X'' — push_unexpected_token_error's stored form) gains the
        // same suffix the NEAR encoding gets above: inside the body
        // every yyerror report carries shell_eof_token (parse.y:4519).
        if let Some(message) = cmd.get_assignment("__RUBASH_PARSE_ERROR__") {
            if message.starts_with("unexpected token `") {
                let line = cmd.line.unwrap_or(1);
                let styled =
                    super::super::command_execute::bash_style_unexpected_token_message(message);
                self.write_diagnostic_fd2(
                    format!(
                        "{}syntax error near {styled} while looking for matching `{close}'\n",
                        self.parser_error_prefix_for_line(line)
                    )
                    .as_bytes(),
                );
                self.record_run_diagnostic(
                    format!("syntax error near {styled} while looking for matching `{close}'"),
                    Some(line),
                );
                if self.errexit_active_at_diagnostic() {
                    return;
                }
                if self.offending_line_echo_enabled() {
                    if let Some(source) = cmd.get_assignment("__RUBASH_PARSE_SOURCE__") {
                        let source = self.comsub_body_echo_source(line, source);
                        self.write_diagnostic_fd2(
                            format!("{}`{}'\n", self.parser_error_prefix_for_line(line), source)
                                .as_bytes(),
                        );
                    }
                }
                return;
            }
        }
        // A matched-pair EOF stored as a plain message (the
        // arithmetic scans' encoding) is the same body-boundary EOF:
        // the `)' is the token the reader tripped on.
        if cmd
            .get_assignment("__RUBASH_PARSE_ERROR__")
            .is_some_and(|message| message.starts_with("unexpected EOF while looking for matching"))
        {
            let paren_line = cmd.line.unwrap_or(1);
            self.write_diagnostic_fd2(
                format!(
                    "{}syntax error near unexpected token `{eof_token}'\n",
                    self.parser_error_prefix_for_line(paren_line)
                )
                .as_bytes(),
            );
            self.record_run_diagnostic(
                format!("syntax error near unexpected token `{eof_token}'"),
                Some(paren_line),
            );
            if self.errexit_active_at_diagnostic() {
                return;
            }
            if self.offending_line_echo_enabled() {
                if let Some(source) = cmd.get_assignment("__RUBASH_PARSE_SOURCE__") {
                    let source = self.comsub_body_echo_source(paren_line, source);
                    self.write_diagnostic_fd2(
                        format!(
                            "{}`{}'\n",
                            self.parser_error_prefix_for_line(paren_line),
                            source
                        )
                        .as_bytes(),
                    );
                }
            }
            return;
        }
        // Message class: the shared renderer owns it.
        self.report_command_parse_error(cmd);
    }

    /// Pretty-print driver entry (`bash --pretty-print`, eval.c:215-253
    /// pretty_print_loop): a command node carrying a parse-error marker
    /// makes read_command() longjmp — yyerror's stderr diagnostic is the
    /// ONLY output for that command (nothing reaches stdout) and the loop
    /// returns EXECUTION_FAILURE. The internal `__RUBASH_PARSE_*` marker
    /// assignments must never pretty-print as command text.
    pub fn report_pretty_print_parse_error(&self, cmd: &crate::parser::CommandNode) {
        if let Some(spec) = cmd.get_assignment("__RUBASH_PARSE_ERROR_NEAR__") {
            let mut fields = spec.split(crate::executor::markers::PARSE_ERROR_FIELD_SEP);
            let token = fields.next().unwrap_or_default();
            let line = fields
                .next()
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or_else(|| cmd.line.unwrap_or(1));
            let prefix = self.parser_error_prefix_for_line(line);
            self.write_diagnostic_fd2(
                format!("{prefix}syntax error near unexpected token `{token}'\n").as_bytes(),
            );
            self.record_run_diagnostic(
                format!("syntax error near unexpected token `{token}'"),
                Some(line),
            );
            // parse.y:6865: the offending-line echo is non-interactive only.
            if self.offending_line_echo_enabled() {
                if let Some(source) = cmd.get_assignment("__RUBASH_PARSE_SOURCE__") {
                    self.write_diagnostic_fd2(format!("{prefix}`{source}'\n").as_bytes());
                }
            }
            return;
        }
        self.report_command_parse_error(cmd);
    }

    pub fn take_parse_error(&mut self) -> bool {
        std::mem::take(&mut self.parse_error_occurred)
    }

    /// GAP-2 (unixwin/niubash#863): arm the run-diagnostics
    /// capture — subsequent parse diagnostics this executor
    /// produces are also recorded as [`RunDiagnostic`] values
    /// (see [`Executor::record_run_diagnostic`]) until
    /// [`Executor::take_run_diagnostics`] drains them. Arming an
    /// already-armed capture keeps the records it holds (a
    /// contract operation arms once at its own entry; nested
    /// driver runs below it accumulate into the same capture,
    /// exactly as their text diagnostics reach the same error
    /// stream).
    pub(crate) fn arm_run_diagnostics(&self) {
        let mut capture = self.run_diagnostics.borrow_mut();
        if capture.is_none() {
            *capture = Some(Vec::new());
        }
    }

    /// Record one parse diagnostic the run just rendered in
    /// text form: `message` is the rendered text after its
    /// prefix, `line` the 1-based line the prefix named (the
    /// raw carrier — the Session contract stamps source name
    /// and kind at its drain). A no-op while the capture is
    /// unarmed, so production sites record unconditionally and
    /// non-contract consumers never accumulate.
    pub(crate) fn record_run_diagnostic(&self, message: String, line: Option<usize>) {
        if let Some(records) = self.run_diagnostics.borrow_mut().as_mut() {
            records.push(RunDiagnostic { message, line });
        }
    }

    /// Drain the armed capture and disarm it: the records the
    /// run produced, in production order. An unarmed capture
    /// drains empty.
    pub(crate) fn take_run_diagnostics(&self) -> Vec<RunDiagnostic> {
        self.run_diagnostics.borrow_mut().take().unwrap_or_default()
    }

    /// Non-consuming read of the parse-error mark (see
    /// [`Executor::take_parse_error`]). The source builtin's
    /// RETURN-trap tail must distinguish a parse-abort ExitCode
    /// (an ordinary evalfile return in GNU) from an `exit` unwind
    /// (a longjmp past it) without consuming the mark the caller's
    /// own conversion still needs (audit B3-F01).
    pub fn parse_error_pending(&self) -> bool {
        self.parse_error_occurred
    }
}
