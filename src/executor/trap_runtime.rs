use super::*;

/// rubash#3467 (Windows only): how a console ^Z against the emulated
/// `sleep` settled — see `Executor::windows_stop_virtual_sleep`.
#[cfg(not(unix))]
enum VirtualSleepStop {
    /// The sleeper carrier materialized and is parked as the stopped
    /// job.
    Stopped,
    /// The remainder ran out before the stop could land: the sleep
    /// completed.
    Completed,
    /// No carrier could be built: the ^Z is lost, the sleep goes on.
    NotMaterialized,
}

/// rubash#1166: rebase a trap action's parsed line numbers onto the line
/// the trap fired at. GNU parses the action string with line_number
/// starting at the triggering command's line (trap.c _run_trap_internal
/// via parse_and_execute), so EVERY node in the action — nested bodies
/// included — reports trigger_line + (its action-relative line − 1). The
/// old per-runner stamping rewrote only the top-level nodes' `line`,
/// leaving nested commands (a `return` inside an `if` in the action) at
/// their action-relative lines, so diagnostics cited the trap's own
/// definition line instead of the triggering line. `delta` is signed
/// because the DEBUG action cache reuses one parse across firings at
/// different lines.
///
/// rubash#3327 re-derivation: the parse-error diagnostic VALUES on the
/// action's nodes carry parse-time line numbers too (the
/// `__RUBASH_PARSE_ERROR_EOF_COMPOUND__` / `__RUBASH_PARSE_ERROR_EOF_SUBSHELL__`
/// / `__RUBASH_PARSE_ERROR_NEAR__` / `__RUBASH_PARSE_ERROR_HD_WARN_n__`
/// assignments) — they are data, not node lines, so the slot rebase
/// above cannot see them. They are rebased by the same delta, in the
/// same walk, so the firing-line diagnostic survives while the action
/// keeps plain tokenize + base 1: tokenize-time start_line breaks the
/// debugger frame via the stale `first_word_end_line` stamp (the
/// bisection proved it — REPORT.md), so the line base must live ONLY
/// in this rebase, never in the tokenize call. Values track ast_base
/// exactly like node lines, so the DEBUG cache stays consistent
/// across firings.
pub(crate) fn shift_trap_action_lines(commands: &mut [CommandNode], delta: i64) {
    if delta == 0 {
        return;
    }
    fn shift_slot(slot: &mut Option<usize>, delta: i64) {
        if let Some(value) = slot {
            *value = (*value as i64 + delta).max(1) as usize;
        }
    }
    /// Shift one SEP-separated line field of a parse-error value by
    /// `delta` (clamped at 1, like shift_slot). Silently leaves the
    /// value alone when the field is absent or not a number — a
    /// diagnostic value is never corrupted by a rebase.
    fn shift_error_field(value: &mut String, index: usize, delta: i64) {
        let sep = crate::executor::markers::PARSE_ERROR_FIELD_SEP;
        let parts: Vec<&str> = value.split(sep).collect();
        let Some(field) = parts.get(index) else {
            return;
        };
        let Ok(line) = field.parse::<usize>() else {
            return;
        };
        let shifted = (line as i64 + delta).max(1) as usize;
        if shifted == line {
            return;
        }
        let mut out = String::with_capacity(value.len());
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                out.push(sep);
            }
            if i == index {
                out.push_str(&shifted.to_string());
            } else {
                out.push_str(part);
            }
        }
        *value = out;
    }
    /// Rebase the parse-error line fields carried as assignment VALUES
    /// on one node (see the fn-level note). Formats, all SEP-joined:
    /// EOF_COMPOUND `{name}{SEP}{name_line}{SEP}{eof_line}`;
    /// EOF_SUBSHELL `{paren_line}{SEP}{eof_line}`; NEAR
    /// `{name}{SEP}{line}`; HD_WARN_n
    /// `{delim}{SEP}{at_line}{SEP}{warn_line}`. The message-only
    /// shapes (EOF_PAREN, COMPOUND_SYNTAX_ERROR, plain PARSE_ERROR)
    /// carry no line numbers and need nothing.
    fn shift_parse_error_lines(node: &mut CommandNode, delta: i64) {
        for (name, value) in node.assignments.iter_mut() {
            if name == "__RUBASH_PARSE_ERROR_EOF_COMPOUND__" {
                shift_error_field(value, 1, delta);
                shift_error_field(value, 2, delta);
            } else if name == "__RUBASH_PARSE_ERROR_EOF_SUBSHELL__" {
                shift_error_field(value, 0, delta);
                shift_error_field(value, 1, delta);
            } else if name == "__RUBASH_PARSE_ERROR_NEAR__" {
                shift_error_field(value, 1, delta);
            } else if name.starts_with("__RUBASH_PARSE_ERROR_HD_WARN_") && name.ends_with("__") {
                shift_error_field(value, 1, delta);
                shift_error_field(value, 2, delta);
            }
        }
    }
    fn shift_node(node: &mut CommandNode, delta: i64) {
        shift_slot(&mut node.line, delta);
        shift_slot(&mut node.logical_line, delta);
        shift_slot(&mut node.end_line, delta);
        shift_slot(&mut node.subshell_end_line, delta);
        shift_slot(&mut node.heredoc_gather_line, delta);
        shift_parse_error_lines(node, delta);
        if let Some(pipeline) = &mut node.pipeline_command {
            shift_trap_action_lines(&mut pipeline.stages, delta);
        }
        if let Some(list) = &mut node.and_or_list {
            shift_trap_action_lines(&mut list.commands, delta);
        }
        if let Some(wrapper) = &mut node.time_command {
            shift_node(&mut wrapper.command, delta);
        }
        if let Some(wrapper) = &mut node.background_command {
            shift_node(&mut wrapper.command, delta);
        }
        if let Some(wrapper) = &mut node.inverted_command {
            shift_node(&mut wrapper.command, delta);
        }
        if let Some(for_command) = &mut node.for_command {
            shift_trap_action_lines(&mut for_command.body, delta);
        }
        if let Some(cond) = &mut node.conditional_command {
            shift_slot(&mut cond.line, delta);
        }
        if let Some(if_command) = &mut node.if_command {
            shift_trap_action_lines(&mut if_command.condition, delta);
            shift_trap_action_lines(&mut if_command.then_body, delta);
            for branch in &mut if_command.elif_branches {
                shift_trap_action_lines(&mut branch.condition, delta);
                shift_trap_action_lines(&mut branch.body, delta);
            }
            if let Some(else_body) = &mut if_command.else_body {
                shift_trap_action_lines(else_body, delta);
            }
        }
        if let Some(loop_command) = &mut node.loop_command {
            shift_trap_action_lines(&mut loop_command.condition, delta);
            shift_trap_action_lines(&mut loop_command.body, delta);
        }
        if let Some(subshell) = &mut node.subshell_command {
            shift_trap_action_lines(&mut subshell.body, delta);
        }
        if let Some(case_command) = &mut node.case_command {
            for clause in &mut case_command.clauses {
                shift_trap_action_lines(&mut clause.body, delta);
            }
        }
        if let Some(select_command) = &mut node.select_command {
            shift_trap_action_lines(&mut select_command.body, delta);
        }
        if let Some(function) = &mut node.function_command {
            shift_trap_action_lines(&mut function.body, delta);
        }
        if let Some(group) = &mut node.brace_group {
            shift_trap_action_lines(&mut group.body, delta);
        }
        if let Some(coproc) = &mut node.coproc_command {
            if let Some(body) = &mut coproc.body {
                shift_trap_action_lines(body, delta);
            }
        }
    }
    for command in commands {
        shift_node(command, delta);
    }
}

/// rubash#3641 (GNU trap.c:496 signal traps / trap.c:1071 exit trap /
/// trap.c:1196-1200 _run_trap_internal DEBUG/ERR/RETURN ->
/// builtins/evalstring.c:315 parse_and_execute): every trap action is
/// fresh parser input that GNU's reader loop consumes ONE COMPLETE
/// UNIT AT A TIME — `parse_command()` per iteration, executing each
/// finished unit before reading on (evalstring.c:355-470). An unclosed
/// quote is an end-of-input verdict the lexer folds into word text
/// BEFORE the parser sees it, so the re-parse above carries no
/// `__RUBASH_PARSE_ERROR*` marker and the malformed unit would
/// silently execute (`trap "echo 'ab" EXIT` printed `ab`).
///
/// Returns `Some((prefix, close, report_line, word_pair))` when the
/// just-parsed action (`commands`, marker-free by the caller's gate)
/// still has an unclosed matched pair per the continuation scanner:
/// `prefix` is the action text GNU's loop would already have executed
/// (possibly empty), `close`/`report_line`/`word_pair` describe the
/// diagnostic the failed unit owes. `line_base` maps action-relative
/// lines onto the numbering the site's tokens carry: 1 for the
/// SEVAL_RESETLINE runners (EXIT/signals parse the action at line 1),
/// the call/failed line for the anchored runners (DEBUG/RETURN/ERR —
/// trap.c:1196 omits SEVAL_RESETLINE for them, evalstring.c:333-337).
/// The posix flag is false everywhere: every trap re-parse tokenizes
/// non-posix (`tokenize` or `tokenize_with_initial_posix_and_line(..,
/// false, ..)`), so the scanner must read the same mode.
fn trap_action_unclosed_eof(
    action: &str,
    commands: &[CommandNode],
    line_base: usize,
) -> Option<(String, char, usize, bool)> {
    // Parser-owned failures keep their own diagnostics: a HARD parse
    // error (`echo )`, a bad `case` arm) is hit at its token's position
    // before the reader ever reaches EOF inside the pair
    // (parse.y:6833-6917 report_syntax_error), and a command-position
    // `(`/`{`/`((` construct carries special "from `X' command"
    // wording the generic matched-pair report cannot reproduce — both
    // stay with the `__RUBASH_PARSE_ERROR*` arms. End-of-input markers
    // do NOT block: an unclosed keyword compound only reports at clean
    // EOF, which the pair's own EOF inside it beats (parse.y:6883-6901
    // checks shell_eof_token before compoundcmd_top — the c12 shape:
    // `if true; then` above an unclosed quote reports the quote).
    if commands
        .iter()
        .any(|command| crate::script_driver::command_tree_has_hard_parse_error(command))
    {
        return None;
    }
    let unclosed = crate::lexer::unclosed_input_close_char_posix(action, false)?;
    if unclosed.command {
        return None;
    }
    let prefix = trap_action_eof_prefix(action, &unclosed);
    // parse.y:3912 reports a word-internal matched pair's OPEN line;
    // the yyerror site (parse.y:6890-6901) reports the EOF line for the
    // command-position `)' hunt — same split script_driver's unclosed
    // route applies, shifted into the site's line numbering.
    let selected = if unclosed.report_open {
        unclosed.open_line
    } else {
        unclosed.eof_line
    };
    // script_driver's unclosed route splits the EOF family the same
    // way for the status: a word-internal pair dies inside
    // read_token_word at EXECUTION_FAILURE=1, the command-position
    // `$(` hunt exits EX_BADUSAGE=2 (parse.y:489-490).
    let word_pair = !unclosed.command && (unclosed.close != ')' || unclosed.report_open);
    Some((prefix, unclosed.close, line_base + selected - 1, word_pair))
}

/// The action text GNU's parse_and_execute reader loop would already
/// have executed before the unit carrying `unclosed`'s construct: every
/// complete line before the OUTERMOST pending construct's line
/// (script_driver's #551-C5 cut — GNU's failed parse starts at the
/// outermost opener, so text inside the failed group never runs),
/// further retreated past keyword compounds the cut leaves open
/// (rubash#1589: `if true; then` above the quote line is itself
/// unclosed, so the compound — not its header — is the failed command)
/// and past trailing operators (`echo ok &&` is one incomplete unit —
/// GNU's `inputunit: simple_list simple_list_terminator` does not
/// terminate it at the newline, so nothing on it runs).
fn trap_action_eof_prefix(action: &str, unclosed: &crate::lexer::UnclosedInput) -> String {
    let mut keep = unclosed.outermost_line.saturating_sub(1);
    loop {
        let prefix = action.lines().take(keep).collect::<Vec<_>>().join("\n");
        if prefix.trim().is_empty() {
            return String::new();
        }
        if let Some(open) = crate::script_driver::unclosed_compound_open_line(&prefix) {
            keep = open.saturating_sub(1);
            continue;
        }
        if trap_action_prefix_incomplete(&prefix) {
            keep = keep.saturating_sub(1);
            continue;
        }
        return prefix;
    }
}

/// Whether `prefix` still parses as an incomplete unit — an
/// end-of-input verdict anywhere in its tree (`echo ok &&`, `echo ok |`,
/// an unclosed `[[`). The retreat loop drops the last line and retries;
/// hard token errors cannot appear here (the full action parsed
/// marker-free, and the prefix is a prefix of it).
fn trap_action_prefix_incomplete(prefix: &str) -> bool {
    let tokens = crate::lexer::tokenize(prefix);
    let ast =
        crate::parser::parse_with_options(&tokens, crate::parser::ParseLoopOptions::default());
    ast.commands
        .iter()
        .any(|command| crate::script_driver::command_tree_has_eof_parse_error(command))
}

/// Emit the deferred unclosed-pair diagnostic for a trap action whose
/// complete prefix just executed, and leave the action's status where
/// GNU's parse_and_execute put it (evalstring.c:578-586 breaks the
/// reader loop with `last_result = EX_BADUSAGE`; report_syntax_error /
/// the word-read EOF set `last_command_exit_value` — parse.y:489-490,
/// 6916 — which `_run_trap_internal` returns as trap_exit_value,
/// trap.c:1196-1200). Called only when the prefix ran to completion:
/// an unwind out of a prefix command (`exit`, `return`, break) means
/// GNU's loop never reached the failed unit, so nothing is reported.
///
/// The diagnostic goes through the fd-2 endpoint like every other
/// parse diagnostic (parser_error writes stderr, error.c:300-316) and
/// is recorded for contract runs. Under live errexit GNU's
/// parser_error exit_shell(2)s right after the report (error.c:324-327)
/// — `errexit_active_at_diagnostic` marks that and the result is
/// rewritten to the ExitCode the sites' `parser_error_errexited` arms
/// already propagate; otherwise the status is the EOF family's:
/// word-internal pairs die inside read_token_word at
/// EXECUTION_FAILURE=1, the command-position `$(` hunt at
/// EX_BADUSAGE=2 (script_driver's unclosed route).
fn finish_trap_action_eof(
    executor: &mut Executor,
    diag: Option<(char, usize, bool)>,
    result: &mut Result<(), ExecuteError>,
) {
    let Some((close, report_line, word_pair)) = diag else {
        return;
    };
    if !result.is_ok() {
        return;
    }
    let message = format!("unexpected EOF while looking for matching `{close}'");
    executor.write_diagnostic_fd2(
        format!(
            "{}{message}\n",
            executor.parser_error_prefix_for_line(report_line)
        )
        .as_bytes(),
    );
    executor.record_run_diagnostic(message, Some(report_line));
    if executor.errexit_active_at_diagnostic() {
        *result = Err(ExecuteError::ExitCode(2));
    } else {
        executor.exit_code = if word_pair { 1 } else { 2 };
    }
}

impl Executor {
    pub(in crate::executor) fn execute_eval(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let args = cmd.words[1..].to_vec();
        match crate::builtins::eval::execute_with_io(
            args.iter().map(String::as_str),
            &self.diagnostic_prefix(),
            &mut stdout,
            &mut stderr,
        )? {
            crate::builtins::eval::EvalAction::Complete(status) => {
                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                self.exit_code = status;
                // rubash#2117: eval's option faces (an invalid option,
                // --help) return EX_USAGE (builtins/eval.def:
                // CASE_HELPOPT / the invalidopt return) — a special
                // builtin's usage error marks special_builtin_failed
                // (execute_cmd.c:4886-4888). The Complete arm's status
                // vocabulary is only success or this face; statuses of
                // the executed string ride the Execute arm and never
                // mark it (an inner command's plain 2 is not > EX_SHERRBASE).
                if status == crate::builtins::eval::EX_USAGE {
                    self.special_builtin_failed.set(true);
                }
                Ok(())
            }
            crate::builtins::eval::EvalAction::Execute(source) => {
                self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                // GNU execute_cmd.c:5606-5614 (execute_builtin_or_function)
                // runs a builtin under its own do_redirections (redir.c
                // do_redirection_internal, RX_UNDOABLE): eval's INPUT
                // redirections — `< file`, heredocs, here-strings, numbered
                // inputs — bind for the whole parse_and_execute, so the
                // reparsed body's commands read eval's descriptors, not the
                // ambient stdin (rubash#4158: they were never installed, the
                // body read the caller's stdin and hung on a live one). The
                // ordinary redirect plan (with_command_input_redirects)
                // installs them; the output half keeps its existing
                // application inside execute_eval_source and nests under
                // this binding.
                self.with_command_input_redirects(cmd, |executor| {
                    executor.execute_eval_execute_arm(cmd, source)
                })
            }
        }
    }

    /// The Execute arm of execute_eval, run under the eval command's
    /// own bound redirections (see the call site). Split out so the
    /// binding scope wraps every exit path of the arm at once.
    fn execute_eval_execute_arm(
        &mut self,
        cmd: &CommandNode,
        source: String,
    ) -> Result<(), ExecuteError> {
        let source = eval_source_for_reparse(&source);
        // GNU parse.y: EOF inside a matched-pair construct of the
        // eval string reports "unexpected EOF while looking for
        // matching `X'" naming the innermost close delimiter
        // (eval3.sub: `eval 'x() { _;}>_[${' -> "eval: line N:
        // unexpected EOF while looking for matching `}'"). The
        // probe runs on the raw eval text: GNU's parser sees the
        // string as written, before alias expansion splices bodies
        // (which can consume `${ $() }' text and hide the error).
        // Heredoc bodies are raw text, so inputs carrying `<<` skip
        // this probe like the script driver does.
        if !source.contains("<<") {
            // rubash#318/#333: an unclosed `(' in the eval string is
            // NOT the generic close-char shape. GNU re-parses the
            // string as fresh parser input continuing the caller's
            // line counter (evalstring.c:345-357), and the failure
            // class decides both the diagnostic and the abort:
            //
            // 1. A token error inside a comsub body (`$(echo (`)
            //    fails the comsub's own yyparse and parse.y:4588-
            //    4596 jumps FORCE_EOF — exit 1, nothing after the
            //    eval, no `command' gate.
            // 2. A token error inside a compound-assignment list
            //    (`x=((`) dies the same way in posix mode
            //    (parse.y:7173-7179, exit 1) and is otherwise
            //    contained with eval status 1 (DISCARD arm).
            // 3. Everything else — an unclosed comsub at EOF
            //    (parse.y:4576-4587 returns matched_pair_error
            //    without jumping), a plain subshell at the main
            //    level, or a main-level token error — fails the
            //    MAIN yyparse into evalstring.c:584-600. That arm
            //    only exits when posixly_correct AND the builtin is
            //    eval/source AND NOT under `command'
            //    (executing_command_builtin, execute_cmd.c:4735):
            //    ERREXIT exit 2 before the || branch runs. In every
            //    other case the error is CONTAINED to the eval
            //    string — push_stream/pop_stream clear EOF_Reached
            //    per stream (parse.y:1908/1915), so it can never
            //    stop the outer script's reader by itself.
            if let Some((shape, open_line)) = crate::lexer::unclosed_comsub_eof_shape(
                &source,
                // The classification must use the same live
                // extglob value the unit's parse will use
                // (the pin execute_eval_source applies):
                // a pattern operator's group inside a
                // compound assignment is word text only
                // while the gate is live (rubash#2876).
                crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "extglob"),
            ) {
                let caller_line: usize = self
                    .shell_state
                    .env_vars
                    .get("__RUBASH_CURRENT_LINE")
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(1);
                // evalstring.c:359-451: complete commands before the
                // failing construct's line already ran.
                if open_line > 1 {
                    let prefix = source
                        .lines()
                        .take(open_line - 1)
                        .collect::<Vec<_>>()
                        .join("\n");
                    if !prefix.trim().is_empty() {
                        self.execute_eval_source(&prefix, caller_line, cmd)?;
                    }
                }
                let saved_eval_context = self
                    .shell_state
                    .env_vars
                    .insert("__RUBASH_EVAL_CONTEXT".to_string(), "1".to_string());
                let diagnostic = match &shape {
                    crate::lexer::UnclosedComsubShape::ComsubBodyTokenError { line, token } => {
                        // parse.y:6858-6865 with shell_eof_token==')'
                        // (parse.y:4519): the paren shifted as a
                        // function-definition candidate, the NEXT
                        // token named, plus the offending source
                        // line, all at the paren's line.
                        let report = caller_line + line - 1;
                        let prefix = self.parser_error_prefix_for_line(report);
                        let offending =
                            source.lines().nth(line - 1).unwrap_or_default().to_string();
                        self.record_run_diagnostic(
                                format!(
                                    "syntax error near unexpected token `{token}' while looking for matching `)'"
                                ),
                                Some(report),
                            );
                        format!(
                                "{prefix}syntax error near unexpected token `{token}' while looking for matching `)'\n{prefix}`{offending}'\n"
                            )
                    }
                    crate::lexer::UnclosedComsubShape::ComsubEof { line } => {
                        self.record_run_diagnostic(
                            "unexpected EOF while looking for matching `)'".to_string(),
                            Some(caller_line + line),
                        );
                        format!(
                            "{}unexpected EOF while looking for matching `)'\n",
                            self.parser_error_prefix_for_line(caller_line + line)
                        )
                    }
                    crate::lexer::UnclosedComsubShape::ArithEof { line } => {
                        self.record_run_diagnostic(
                            "unexpected EOF while looking for matching `)'".to_string(),
                            Some(caller_line + line - 1),
                        );
                        format!(
                            // parse.y:3908-3915 parse_matched_pair:
                            // the arithmetic scan's EOF names its
                            // start_lineno — the `$((` open line,
                            // mapped like the other open-line reports
                            // (caller_line + line - 1).
                            "{}unexpected EOF while looking for matching `)'\n",
                            self.parser_error_prefix_for_line(caller_line + line - 1)
                        )
                    }
                    crate::lexer::UnclosedComsubShape::PlainSubshellEof { line, open_line } => {
                        // y.tab.c:9258-9260: the bash-5.3 compoundcmd
                        // EOF report — a plain `(` leaves
                        // shell_eof_token == 0, so yyerror's EOF
                        // branch names the construct instead of a
                        // close delimiter. Reported at one past the
                        // last input line; the `('s line is in the
                        // message text.
                        self.record_run_diagnostic(
                            format!(
                                "syntax error: unexpected end of file from `(' command on line {}",
                                caller_line + open_line - 1
                            ),
                            Some(caller_line + line),
                        );
                        format!(
                            "{}syntax error: unexpected end of file from `(' command on line {}\n",
                            self.parser_error_prefix_for_line(caller_line + line),
                            caller_line + open_line - 1
                        )
                    }
                    crate::lexer::UnclosedComsubShape::MainLevelTokenError { line, token } => {
                        // y.tab.c:9208-9215 yyerror branch 1 with
                        // shell_eof_token == 0: same token naming as
                        // the comsub class but WITHOUT the
                        // "while looking for matching" suffix.
                        let report = caller_line + line - 1;
                        let prefix = self.parser_error_prefix_for_line(report);
                        let offending =
                            source.lines().nth(line - 1).unwrap_or_default().to_string();
                        self.record_run_diagnostic(
                            format!("syntax error near unexpected token `{token}'"),
                            Some(report),
                        );
                        format!(
                                "{prefix}syntax error near unexpected token `{token}'\n{prefix}`{offending}'\n"
                            )
                    }
                    crate::lexer::UnclosedComsubShape::CompassignTokenError {
                        line,
                        token,
                        in_comsub,
                    } => {
                        // parse.y:7141-7159: the compound-assignment
                        // token loop rejects the first non-WORD
                        // token at the list's own level;
                        // report_syntax_error (parse.y:6858-6859)
                        // appends the matching suffix when the
                        // list sits inside a command/process
                        // substitution (shell_eof_token `)').
                        let report = caller_line + line - 1;
                        let prefix = self.parser_error_prefix_for_line(report);
                        let offending =
                            source.lines().nth(line - 1).unwrap_or_default().to_string();
                        let suffix = if *in_comsub {
                            " while looking for matching `)'"
                        } else {
                            ""
                        };
                        self.record_run_diagnostic(
                            format!("syntax error near unexpected token `{token}'{suffix}"),
                            Some(report),
                        );
                        format!(
                                "{prefix}syntax error near unexpected token `{token}'{suffix}\n{prefix}`{offending}'\n"
                            )
                    }
                };
                let write_result =
                    self.write_buffered_builtin_output(cmd, &[], diagnostic.as_bytes());
                match saved_eval_context {
                    Some(previous) => {
                        self.shell_state
                            .env_vars
                            .insert("__RUBASH_EVAL_CONTEXT".to_string(), previous);
                    }
                    None => {
                        self.shell_state.env_vars.remove("__RUBASH_EVAL_CONTEXT");
                    }
                }
                write_result?;
                let posix_mode = self.get_env("__RUBASH_POSIX_MODE").as_deref() == Some("1");
                let interactive = self.invocation_interactive();
                // evalstring.c:588-595: the ONLY exit for a
                // main-grammar parse error in the eval'd string —
                // non-interactive + posix + bare eval/source (not
                // under `command`). ERREXIT unwinds before the ||
                // branch runs (GNU probes p3/p5a/p8a/p17/p18: rc 2,
                // empty stdout).
                let posix_errexit = posix_mode && !interactive && self.command_builtin_depth == 0;
                match shape {
                    // parse.y:4588-4596: the comsub body's own
                    // yyparse failed (r != 0) — FORCE_EOF exits 1
                    // with no `command' gate (GNU probes p12a-c:
                    // `command eval '$(echo ('` dies rc 1 too). The
                    // status is stored like exit.def does so the
                    // grouped reader's break keeps it as the shell's
                    // exit status.
                    crate::lexer::UnclosedComsubShape::ComsubBodyTokenError { .. } => {
                        self.exit_code = 1;
                        return Err(ExecuteError::ExitCode(1));
                    }
                    // parse.y:7173-7179: a token error inside a
                    // compound assignment — posix dies rc 1 with no
                    // `command' gate (GNU probe p24), otherwise the
                    // DISCARD arm contains it with status 1.
                    crate::lexer::UnclosedComsubShape::CompassignTokenError {
                        line,
                        in_comsub,
                        ..
                    } => {
                        // error.c:324-327: a parser_error printed
                        // while errexit is live exits 2 before the
                        // FORCE_EOF/DISCARD decision.
                        // GAP-1: the exit IS the errexit
                        // decision (error.c:324-326 exit_shell
                        // under exit_immediately_on_error), so
                        // the raise carries the errexit mark
                        // like every other errexit gate — an
                        // unmarked ExitCode read as a real
                        // exit jump in the run classification.
                        if self.errexit_enabled() && self.errexit_is_active() {
                            self.exit_code = 2;
                            return Err(self.errexit_exit(2));
                        }
                        if in_comsub || (posix_mode && !interactive) {
                            self.exit_code = 1;
                            return Err(ExecuteError::ExitCode(1));
                        }
                        self.exit_code = 1;
                        let mut seen_nl = 0usize;
                        let mut tail_start = None;
                        for (idx, ch) in source.char_indices() {
                            if ch == '\n' {
                                seen_nl += 1;
                                if seen_nl == line {
                                    tail_start = Some(idx + 1);
                                    break;
                                }
                            }
                        }
                        if let Some(off) = tail_start {
                            let tail = &source[off..];
                            if !tail.trim().is_empty() {
                                return self.execute_eval_source(tail, caller_line + line, cmd);
                            }
                        }
                        return Ok(());
                    }
                    // Main-grammar parse errors: contained to the
                    // eval string (never a reader abort — pop_stream
                    // clears EOF_Reached, parse.y:1915), except the
                    // posix ERREXIT gate above. eval returns 2
                    // (EX_BADUSAGE, evalstring.c:586).
                    _ => {
                        if self.errexit_enabled() && self.errexit_is_active() {
                            self.exit_code = 2;
                            return Err(self.errexit_exit(2));
                        }
                        if posix_errexit {
                            self.exit_code = 2;
                            return Err(ExecuteError::ExitCode(2));
                        }
                        self.exit_code = 2;
                        return Ok(());
                    }
                }
            }
            let eval_posix = self.get_env("__RUBASH_POSIX_MODE").as_deref() == Some("1");
            if let Some(unclosed) =
                crate::lexer::unclosed_input_close_char_posix(&source, eval_posix)
            {
                let (close, open_line, eof_line, report_open, array_list) = (
                    unclosed.close,
                    unclosed.open_line,
                    unclosed.eof_line,
                    unclosed.report_open,
                    unclosed.array_list,
                );
                // GNU eval continues the caller's line numbering:
                // eval-input line i sits at caller_line+i-1;
                // quote/arithmetic constructs report their open line,
                // while `}'/`)' report the end-of-input line
                // (parse.y:3912 start_lineno vs 6891 line_number).
                let caller_line: usize = self
                    .shell_state
                    .env_vars
                    .get("__RUBASH_CURRENT_LINE")
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(1);
                // GNU's eval reader executes the complete input lines
                // before the line where the unclosed construct
                // opened; that line itself is part of the failed
                // parse and runs nothing.
                if open_line > 1 {
                    let prefix = source
                        .lines()
                        .take(open_line - 1)
                        .collect::<Vec<_>>()
                        .join("\n");
                    if !prefix.trim().is_empty() {
                        self.execute_eval_source(&prefix, caller_line, cmd)?;
                    }
                }
                let internal = if report_open {
                    open_line.saturating_sub(1)
                } else {
                    // GNU yyerror (parse.y:6883-6891) reports
                    // `line_number` at EOF — one past the last
                    // input line of the string, in the SAME
                    // numbering the open_line arm maps through
                    // `caller_line + i - 1` (evalstring.c:345
                    // line_number--). eof_line is a line index,
                    // so it takes the identical -1 mapping:
                    // `eval 'f() { _; } >_[${ $() }]'` at caller
                    // line N reports N+1, not N+2 (rubash#3605
                    // class B, run-exportfunc). Siblings
                    // (command_substitution.rs, command_input_
                    // scope.rs) already map `base + eof_line - 1`.
                    eof_line.saturating_sub(1)
                };
                let saved_eval_context = self
                    .shell_state
                    .env_vars
                    .insert("__RUBASH_EVAL_CONTEXT".to_string(), "1".to_string());
                // GNU eval_builtin binds the builtin's redirections
                // before parse_and_execute reads the string
                // (redir.c do_redirection_internal), so the EOF
                // diagnostic honors eval's own `2>/dev/null` — route
                // it through the command's fd-2 endpoint instead of a
                // raw eprintln that bypasses every redirect
                // (rubash#167 family, seen from rubash#190).
                let diagnostic = format!(
                    "{}unexpected EOF while looking for matching `{close}'\n",
                    self.parser_error_prefix_for_line(caller_line + internal)
                );
                self.write_buffered_builtin_output(cmd, &[], diagnostic.as_bytes())?;
                match saved_eval_context {
                    Some(previous) => {
                        self.shell_state
                            .env_vars
                            .insert("__RUBASH_EVAL_CONTEXT".to_string(), previous);
                    }
                    None => {
                        self.shell_state.env_vars.remove("__RUBASH_EVAL_CONTEXT");
                    }
                }
                // GNU error.c:324-327: this single-line diagnostic is
                // also a parser_error, so with live errexit the shell
                // exit_shell(2)s right after it — even inside a
                // function body — instead of returning eval's rc=2.
                if self.errexit_enabled() && self.errexit_is_active() {
                    self.exit_code = 2;
                    return Err(self.errexit_exit(2));
                }
                // rubash#318: an unclosed `name=(` compound list is
                // the parse_compound_assignment EOF family — eval
                // returns its exit 1 (verified vs WSL GNU 5.3.0:
                // `eval "x=("` -> rc 1), like the script-level path
                // (parse.y:7140-7152). In posix mode the failure is
                // fatal instead: parse.y:7173-7179 jumps FORCE_EOF
                // with status 1 and NO `command'-builtin gate (GNU
                // probe p13/p24: `command eval 'x=('` posix dies
                // rc 1, nothing after the eval runs), while
                // non-posix keeps the DISCARD containment (p6b).
                if array_list && eval_posix {
                    self.exit_code = 1;
                    return Err(ExecuteError::ExitCode(1));
                }
                self.exit_code = if array_list { 1 } else { 2 };
                return Ok(());
            }
        }
        // GNU parse.y re-reads the eval string as parser input, so
        // alias expansion applies at command position
        // (parse.y alias_expand_token / push_string; comsub21.sub
        // `eval my_alias` inside a substitution body expands here).
        let source = self.comsub_body_alias_splice(&source);
        // GNU eval continues the caller's line numbering: eval-input
        // line i sits at script line caller_line+i-1, and EOF inside
        // the input reports at one past the last input line.
        let caller_line: usize = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .and_then(|value| value.parse().ok())
            .unwrap_or(1);
        self.execute_eval_source(&source, caller_line, cmd)
    }

    /// Set the extglob gate from the live `extglob` shopt state (GNU
    /// builtins/shopt.def:640 keeps the parser's `extended_glob` equal
    /// to `extglob_flag`; see `execute_eval_source` for why the pin
    /// spans the whole parse_and_execute unit, rubash#2876).
    fn pin_extglob_gate_to_live(&self) {
        crate::lexer::set_parse_extended_glob(crate::builtins::shopt::option_enabled(
            &self.shell_state.env_vars,
            "extglob",
        ));
    }

    /// Reparse and execute one eval-source string with the caller's line
    /// numbering (GNU variables.c:parse_and_execute SEVAL flags; eval-input
    /// line i sits at script line caller_line+i-1).
    ///
    /// rubash#817: the string is its own read unit — evalstring.c
    /// parse_and_execute pushes it as fresh parser input — so alias
    /// definitions inside record a fresh read-generation (enter_read_unit)
    /// and an eval-body line that renumbers onto the caller's physical
    /// line N must not collide with a use at the caller's line N (GNU
    /// expands there: the definition was read in the eval string's stream,
    /// earlier than the caller's token). The generation drops when the
    /// string's execution returns, on every path.
    // pub(in crate::executor): the mapfile -C callback path
    // (mapfile_helpers.rs) runs its command string through this same
    // parse_and_execute unit (rubash#1586).
    pub(in crate::executor) fn execute_eval_source(
        &mut self,
        source: &str,
        caller_line: usize,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        let saved_read_generation = self.enter_read_unit();
        // rubash#1563: the string runs through GNU's parse_and_execute
        // (evalstring.c) — push its frame (the DISCARD fold catch, and
        // the CMD_IGNORE_RETURN errexit-clearing frame when this eval
        // was itself dispatched from an exempt position) for the body's
        // duration, restored on every path below.
        let saved_frame = self.enter_parse_and_execute_frame();
        // rubash#2876: the extglob gate is pinned to the live shopt
        // state for the WHOLE parse_and_execute unit, parse and
        // execution alike. GNU keeps one live value:
        // builtins/shopt.def:640 (shopt_set_extglob) writes
        // extended_glob = extglob_flag and parse.y:3502 (reset_parser)
        // propagates it, so evalstring.c parse_and_execute parses the
        // string and runs it against the same flag. rubash reads the
        // gate at execution time too — compound-assignment element
        // splitting (split_compound_assignment_words) and the pattern
        // consumers in the assignment/array executors — so a pin that
        // ends at the parse boundary leaves those readers on the
        // ambient stream gate and an eval'd `arr=(x/!(a))` dies with a
        // syntax error even with extglob on. On exit the gate is
        // pinned again to the live state AS IT THEN STANDS: a
        // `shopt -s/-u extglob` executed by the eval'd text updated
        // that state (and the gate, through the shopt builtin) and
        // must persist, exactly like GNU's single variable — restoring
        // the value saved at entry would silently undo it.
        self.pin_extglob_gate_to_live();
        // rubash#2824: this unit is a parse_and_execute string unit;
        // GNU runs those with SEVAL_NOHIST unless the caller asked
        // otherwise (evalstring.c:291-292), which clears
        // remember_on_history for the unit — a `history -s` inside
        // appends without popping (builtins/history.def:435-439).
        // The depth is raised around the inner body only, so the
        // restore below runs on every path out of the unit.
        self.nohist_parse_depth
            .set(self.nohist_parse_depth.get() + 1);
        // rubash#3320: GNU builtins/evalstring.c:359-451 parse_and_execute
        // loops command-by-command, calling shell_getc (parse.y:2712) to
        // read physical lines on demand so mid-string `set -v` / `set +v`
        // toggles take effect for subsequent lines. Single-line evals
        // are read all at once at entry; multi-line evals gather and
        // execute group-by-group via `read_next_source_group`.
        let result = if source.contains('\n') {
            self.execute_eval_source_grouped(source, caller_line, cmd)
        } else {
            crate::script_driver::echo_verbose_input_lines(self, source);
            self.execute_eval_source_inner(source, caller_line, cmd, true, true)
                .0
        };
        self.nohist_parse_depth
            .set(self.nohist_parse_depth.get() - 1);
        self.pin_extglob_gate_to_live();
        self.exit_parse_and_execute_frame(saved_frame);
        self.exit_read_unit(saved_read_generation);
        // rubash#846: eval runs its string as a fresh frame (GNU evalstring
        // parse_and_execute) — an inner compound's own redirect failure
        // arrives here as plain status, never flipped. Discard the mark;
        // the caller judges by status only.
        self.compound_redirect_failed.set(false);
        result
    }

    fn execute_eval_source_grouped(
        &mut self,
        source: &str,
        caller_line: usize,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        self.with_compound_output_redirects(cmd, |executor| {
            let raw_lines: Vec<&str> = source.split_inclusive('\n').collect();
            let mut index = 0usize;
            let mut any_commands = false;
            while let Some((pending, start_line, _group, _feeder_tokens, _gather_info)) =
                crate::script_driver::read_next_source_group(executor, &raw_lines, &mut index)
            {
                let group_caller_line = caller_line + start_line.saturating_sub(1);
                let (res, had_commands, had_parse_error) = executor.execute_eval_source_inner(
                    &pending,
                    group_caller_line,
                    cmd,
                    false,
                    false,
                );
                if had_commands {
                    any_commands = true;
                }
                res?;
                if had_parse_error {
                    break;
                }
            }
            if !any_commands {
                executor.exit_code = 0;
            }
            Ok(())
        })
    }

    fn execute_eval_source_inner(
        &mut self,
        source: &str,
        caller_line: usize,
        cmd: &CommandNode,
        wrap_redirects: bool,
        reset_empty_exit: bool,
    ) -> (Result<(), ExecuteError>, bool, bool) {
        // The extglob gate for this unit is pinned by the caller
        // (execute_eval_source) for the unit's whole duration, parse
        // AND execution (rubash#2876). GNU evalstring.c
        // parse_and_execute parses the string with the CURRENT
        // extglob_flag (builtins/shopt.def:640 propagates the option
        // to the parser when the builtin RUNS), and that same live
        // value serves every execution-side gate reader. The pin must
        // not end at this parse boundary: the lexer global is a
        // lex-time simulation for the script stream — the feeder flips
        // it when it LEXES a `shopt -s/-u extglob` line, which can be
        // lines ahead of execution, so an eval running before that
        // shopt line executes would see the gate flipped early and
        // accept extglob patterns GNU rejects (rubash#1114) — and
        // compound-assignment element splitting reads the gate when
        // the assignment RUNS, after this parse is done, so restoring
        // the stream value here left the split on the ambient gate
        // (rubash#2876).
        // rubash#1520: eval's string is a fresh reader unit parsed at
        // this moment (evalstring.c parse_and_execute), so its initial
        // parse mode is the live one — the plain tokenize() default
        // (posix off) would freeze parse-time verdicts (e.g. the `time`
        // dash-word rule, parse.y:3286) under the wrong mode.
        // rubash#2828: bounded content-keyed parse cache. The key carries
        // the exact (already alias-spliced) bytes the tokenize sees plus
        // every parser-affecting input — caller line offset, posix mode,
        // the ambient extglob gate, expand_aliases, and the alias-table
        // generation — so a repeated `eval "$x"` re-executes the AST
        // instead of re-tokenizing and re-parsing, while an alias
        // mutation between two identical strings can never serve a stale
        // expansion.
        let (posix_mode, extglob_gate, aliases_enabled, alias_generation) =
            self.runtime_parse_state();
        let cache_key = RuntimeParseCacheKey::eval(
            source,
            caller_line.saturating_sub(1),
            posix_mode,
            extglob_gate,
            aliases_enabled,
            alias_generation,
        );
        let mut ast = match self.runtime_parse_lookup(&cache_key) {
            Some(ast) => ast,
            None => {
                let mut tokens = crate::lexer::tokenize_with_initial_posix(source, posix_mode);
                // GNU eval reports errors with the caller line numbering:
                // the string lines continue the script line counter
                // (posix2.tests: "eval: line 199: syntax error ...").
                if caller_line > 1 {
                    for token in tokens.iter_mut() {
                        token.position += caller_line - 1;
                        // rubash#3605: end_position shares position's line space.
                        token.end_position += caller_line - 1;
                        // rubash#3605: the gather end line shifts in lockstep
                        // (see script_driver.rs).
                        token.heredoc_end_line =
                            token.heredoc_end_line.map(|line| line + caller_line - 1);
                    }
                }
                let ast = crate::parser::parse_with_options(
                    &tokens,
                    crate::parser::ParseLoopOptions {
                        stray_close_is_error: true,
                        diagnostic_text: None,
                        source_text: Some(source.into()),
                        source_line_offset: caller_line.saturating_sub(1),
                    },
                );
                self.runtime_parse_store(cache_key, &ast);
                ast
            }
        };
        // Graft resolution (#4078 x #4071): the PR's cache block above,
        // the redirect application in #4071's conditional form — the
        // function now returns (Result, bool, bool), so the PR's bare
        // `?` would not compile here.
        if wrap_redirects {
            if let Err(err) = self.apply_command_output_redirects(cmd, &mut ast) {
                return (Err(err), false, false);
            }
        }
        crate::script_driver::apply_parse_error_unit_voiding(&mut ast);
        // GNU builtins/evalstring.c:351 parse_and_execute: last_result starts
        // at EXECUTION_SUCCESS, so a string that parses to zero commands
        // (empty, blank, or comment-only) returns 0 instead of preserving $?
        // (rubash#1013: `false; eval ""; echo $?` -> 0).
        if ast.commands.is_empty() && reset_empty_exit {
            self.exit_code = 0;
        }
        // A syntax error inside the eval string makes eval return 2;
        // it does not abort the calling script the way a top-level
        // parse error does. An inner exit still exits the shell, so
        // only the parse-error marker (status 2) becomes a status.
        let has_parse_error = ast
            .commands
            .iter()
            .any(|command| command.has_assignment("__RUBASH_PARSE_ERROR__"));
        // rubash#1013: an eval string that parses to no commands at all
        // (empty, blanks, or comments only) succeeds — GNU evalstring.c
        // parse_and_execute on an empty string leaves eval_builtin
        // returning EXECUTION_SUCCESS, so the caller's $? must not
        // survive it (`false; eval ""; echo $?` -> 0).
        let no_commands = ast.commands.is_empty();
        let saved_eval_context = self
            .shell_state
            .env_vars
            .insert("__RUBASH_EVAL_CONTEXT".to_string(), "1".to_string());
        // eval re-reads its string as fresh parser input; the alias
        // expansion GNU applies there (parse.y alias_expand_token)
        // already ran on `source` above via comsub_body_alias_splice,
        // so executor-level expansion must not fire a second time.
        let saved_alias_streamed = self.mark_alias_streamed();
        // GNU eval_builtin runs the reparsed body with eval's own
        // redirections still bound (redir.c do_redirection_internal for the
        // builtin's duration), so a body's `1>&3` resolves fd 3 to eval's
        // `3>&1`, not the leaf's own fd 1.
        let saved_eval_list_depth = self
            .eval_list_depth
            .replace(Some(self.evalerror_exec_depth.get() + 1));
        // GNU builtins/evalstring.c:348: parse_and_execute raises
        // indirection_level around the eval'd list, so under `set -x`
        // the body's traces render one PS4 level deeper than the eval
        // line itself (`++ echo ...`) — rubash#1341.
        let result = if wrap_redirects {
            self.with_compound_output_redirects(cmd, |executor| {
                executor.with_xtrace_indirection(|executor| executor.execute_ast(&ast))
            })
        } else {
            self.with_xtrace_indirection(|executor| executor.execute_ast(&ast))
        };
        self.eval_list_depth.set(saved_eval_list_depth);

        self.resume_alias_streamed(saved_alias_streamed);
        match saved_eval_context {
            Some(previous) => {
                self.shell_state
                    .env_vars
                    .insert("__RUBASH_EVAL_CONTEXT".to_string(), previous);
            }
            None => {
                self.shell_state.env_vars.remove("__RUBASH_EVAL_CONTEXT");
            }
        }
        // GNU evalstring.c:579-599 (parse_and_execute parse-failure arm):
        // a syntax error in the string being evaluated only `break`s the
        // parse_and_execute loop and RETURNS EX_BADUSAGE to the builtin;
        // `should_jump_to_top_level` fires solely when `posixly_correct`
        // (evalstring.c:583-589). The eval'd parse-error diagnosis sets the
        // executor's reader-abort flag (command_execute mark_parse_error on
        // the __RUBASH_PARSE_ERROR__ node) on its way up; take it now so the
        // containment below cannot leave it set — otherwise the script
        // driver treats the eval'd parse error as a top-level syntax error
        // and aborts the whole script instead of continuing with eval's
        // rc=2 (rubash#306: `eval "echo >"` must not kill the caller).
        // The flag also covers parse errors diagnosed in nested layers the
        // top-level AST marker cannot see (comsub bodies inside the eval
        // string, ast_exec last_command_substitution_parse_error), which
        // GNU's single yyparse rejects wholesale before running anything.
        let parse_error_raised_during_eval = self.take_parse_error();
        // GNU error.c:324-327: a parse-error diagnostic printed while errexit
        // was live already exit_shell(2)ed inside parser_error — before
        // parse_and_execute's containment could see it. Such an error is a
        // real shell exit, not eval's rc=2.
        let parser_error_errexited = self.parser_error_errexited.take();
        let eval_result = match result {
            Err(ExecuteError::ExitCode(code))
                if code == 2
                    && !parser_error_errexited
                    && (has_parse_error || parse_error_raised_during_eval) =>
            {
                self.exit_code = code;
                // rubash#2126: GNU builtins/evalstring.c:589-596 — a
                // syntax error (EX_BADSYNTAX) out of parse_and_execute
                // in a posixly_correct non-interactive shell whose most
                // recent dispatch is eval/source itself is NOT contained
                // by the eval boundary: jump_to_top_level (ERREXIT) with
                // EX_BADUSAGE. The containment arms own every other
                // shape (non-POSIX mode, `command eval` via the depth
                // gate inside evalstring_syntax_error_exits, a string
                // whose own commands already dispatched something else).
                if self.evalstring_syntax_error_exits() {
                    Err(ExecuteError::ExitCode(2))
                } else {
                    Ok(())
                }
            }
            // Same containment when an inner boundary already absorbed the
            // error and execute_ast came back Ok with the flag set: GNU's
            // parse-failure arm still breaks the eval loop with
            // EX_BADUSAGE, never the caller's reader.
            Ok(()) if parse_error_raised_during_eval && !parser_error_errexited => {
                self.exit_code = 2;
                // rubash#2126: same evalstring.c:589-596 conversion for
                // the surface where the driver swallowed the abort into
                // an Ok result (parse unit voided after a good prefix).
                if self.evalstring_syntax_error_exits() {
                    Err(ExecuteError::ExitCode(2))
                } else {
                    Ok(())
                }
            }
            // GNU evalstring.c:372 installs a local top_level catch for the
            // string being evaluated ("prevents errors in substitution from
            // restarting the reader loop directly"); its DISCARD arm
            // (evalstring.c:423-450) runs the pe_dispose cleanup, forces
            // last_command_exit_value = EXECUTION_FAILURE, and — outside a
            // subshell — RETURNS from parse_and_execute instead of
            // unwinding further. A bad substitution (or any DISCARD-class
            // word-expansion failure) inside `eval '...'` therefore ends
            // only the eval'd string: eval yields the failure status and
            // the CALLER's remaining commands run — inside a function body
            // `f() { eval 'x=${.sh.version}'; return 5; }` reaches the
            // `return 5` (rubash#188), and at script top level the next
            // line runs. The flat-subshell boundary in the eval'd list
            // absorbs its own ExpansionFailure before it can reach here,
            // matching GNU's forked-subshell re-jump.
            Err(ExecuteError::ExpansionFailure(code)) => {
                // rubash#1563: in a subshell environment GNU's
                // parse_and_execute DISCARD arm does NOT return — it
                // folds the status and re-jumps to the enclosing catch
                // (evalstring.c:427-450 should_jump_to_top_level), so
                // the enclosing body (comsub body, `( )` region) is
                // abandoned with the folded status instead of
                // continuing past the eval. The class cleanup still
                // runs (pe_dispose), then the Err keeps unwinding.
                if self.in_subshell_environment() {
                    self.absorb_failglob_discard();
                    return (
                        Err(ExecuteError::ExpansionFailure(code)),
                        !no_commands,
                        false,
                    );
                }
                self.exit_code = code;
                // rubash#753: the escaped Err can only be a failglob /
                // redirect-no-match discard raised where the eval'd list's
                // own dispatch could not consume it (a function body called
                // from the string keeps function_depth > 0, so its frame
                // absorbed the Err instead). GNU's evalstring DISCARD arm
                // contains it here — drop the class flag (and the abandon
                // it armed) so the caller's reader loop does not also skip
                // its same-line commands (`f() { eval 'set -- nope*'; };
                // f; echo after` prints `after`). Other classes keep their
                // established escaping behavior (rubash#637/#639).
                self.absorb_failglob_discard();
                Ok(())
            }
            // GNU evalstring.c:365,422-442: a DISCARD-class word-expansion
            // failure (failglob / redirect no-match, rubash#753) inside the
            // eval'd string is caught at the eval boundary — eval returns
            // the failure status and the CALLER's remaining commands run
            // (`eval 'set -- /no/such/*.zzz'; echo K` prints K, verified
            // GNU 5.3). The same-line skip inside the string already ran at
            // the eval'd list level (`eval_list_depth` makes that list the
            // discard boundary); this arm owns the trailing case — the
            // failing command was the string's last, so the armed abandon
            // survived the list — and must not leak into the caller's
            // reader loop. The exit code is left alone: the failglob site
            // already set 1, and a later line that ran fine yields eval rc
            // 0, GNU's parse_and_execute loop semantics.
            Ok(()) if self.absorb_failglob_discard() => Ok(()),
            Ok(()) if self.evalerror_subscript_pending.replace(false) => {
                // GNU evalstring.c:365,422-442: DISCARD inside the eval'd
                // string is caught at the eval boundary — eval returns
                // failure and the caller continues (rubash#637). Absorb
                // exactly the bad-subscript class (armed alongside the
                // abort); arithmetic and nounset failures keep escaping,
                // and a real Err below propagates untouched. The exit code
                // is left alone: it already holds the last status (a later
                // line that ran fine yields eval rc 0, GNU's
                // parse_and_execute loop semantics).
                self.evalerror_pending.set(false);
                self.evalerror_line.set(None);
                Ok(())
            }
            other => {
                // A real error outranks containment: drop a subscript mark
                // the eval did not absorb so an outer eval cannot mistake
                // it for its own string's failure. Plain Ok results never
                // reach here with the mark set (the absorb arm above owns
                // Ok+marked), so an ancestor eval's mark survives a nested
                // successful eval untouched.
                if other.is_err() {
                    self.evalerror_subscript_pending.set(false);
                }
                // Not a contained parse error (e.g. a real `exit`): the
                // parse-error flag raised inside the eval'd string keeps its
                // abort meaning for the enclosing reader.
                if parse_error_raised_during_eval {
                    self.mark_parse_error();
                }
                // GAP-1: a parser_error that exit_shell(2)ed under
                // live errexit (error.c:324-326, recorded as
                // parser_error_errexited) propagates as the
                // errexit-class exit it is — carry the errexit
                // mark so the run classification names an errexit
                // break, not an exit jump.
                if parser_error_errexited {
                    if let Err(ExecuteError::ExitCode(code)) = other {
                        return (Err(self.errexit_exit(code)), !no_commands, true);
                    }
                }
                other
            }
        };
        // rubash#1013: see `no_commands` above — an empty eval string
        // that ran without error reports success, not the stale status.
        if eval_result.is_ok() && no_commands && reset_empty_exit {
            self.exit_code = 0;
        }
        (
            eval_result,
            !no_commands,
            has_parse_error || parse_error_raised_during_eval,
        )
    }

    pub fn run_exit_trap(&mut self) -> Result<i32, ExecuteError> {
        self.run_exit_trap_for_status(self.exit_code)
    }

    pub fn run_exit_trap_with_status(&mut self, exit_status: i32) -> Result<i32, ExecuteError> {
        self.run_exit_trap_for_status(exit_status)
    }

    pub(in crate::executor) fn run_exit_trap_for_status(
        &mut self,
        exit_status: i32,
    ) -> Result<i32, ExecuteError> {
        self.run_exit_trap_for_status_with_output_redirects(exit_status, None)
    }

    pub(in crate::executor) fn run_exit_trap_for_status_with_output_redirects(
        &mut self,
        exit_status: i32,
        redirect_cmd: Option<&CommandNode>,
    ) -> Result<i32, ExecuteError> {
        let result = self.run_exit_trap_action(exit_status, redirect_cmd);
        // rubash#2482: the EXIT action (or, for an already-consumed
        // trap, this funnel's early return) is the last reader of the
        // call stack a fatal ExitCode unwind leaked onto the stacks —
        // drop the leaked frames so a continuing session never sees
        // the dead stack again. Fork-boundary restores supersede this:
        // they restore the stacks and the counter wholesale.
        self.drop_exit_unwind_leaked_frames();
        result
    }

    /// rubash#2482: remove the frames an ExitCode/LastpipeExit unwind
    /// left on the call stacks (see the function epilogue in
    /// function_calls.rs and the counter field in shell/state.rs).
    pub(in crate::executor) fn drop_exit_unwind_leaked_frames(&mut self) {
        let leaked = self.shell_state.exit_unwind_leaked_frames.get();
        if leaked == 0 {
            return;
        }
        self.shell_state.exit_unwind_leaked_frames.set(0);
        for _ in 0..leaked {
            if !self.shell_state.function_name_stack.is_empty() {
                self.shell_state.function_name_stack.remove(0);
            }
            if !self.shell_state.bash_lineno_stack.is_empty() {
                self.shell_state.bash_lineno_stack.remove(0);
            }
            if !self.shell_state.bash_source_stack.is_empty() {
                self.shell_state.bash_source_stack.remove(0);
            }
        }
    }

    fn run_exit_trap_action(
        &mut self,
        exit_status: i32,
        redirect_cmd: Option<&CommandNode>,
    ) -> Result<i32, ExecuteError> {
        // rubash#1012 (GNU builtins/exec.def exec_builtin ->
        // execute_cmd.c:6126 shell_execve): a successful `exec command`
        // replaces the shell image with no exit path, and trap.c:1440
        // reset_or_restore_signal_handlers cleared SIG_TRAPPED for the exit
        // trap before a failing shell_execve — neither runs the EXIT trap.
        // The exec-replacement unwind carries the exec_replaced latch.
        if self.exec_replaced {
            return Ok(exit_status);
        }
        // rubash#2212: the EXIT trap runs once per exit (see the
        // exit_trap_ran field) — a later funnel entry for the same
        // exit must not fire an action the first handler re-registered.
        if self.exit_trap_ran.get() {
            return Ok(exit_status);
        }
        let Some(action) = crate::builtins::trap::take_exit_trap(&mut self.shell_state.env_vars)
        else {
            return Ok(exit_status);
        };
        if action.is_empty() {
            return Ok(exit_status);
        }
        self.exit_trap_ran.set(true);

        self.exit_code = exit_status;
        // GNU trap.c:1128 run_exit_trap saves the exiting status in
        // trap_saved_exit_value before the action runs; a bare `exit`
        // inside the EXIT action exits with that saved status
        // (builtins/common.c get_exitstat, interp 1602). The exit path
        // wipes the function/source nesting before the trap fires
        // (execute_cmd.c:6090), and a bare `exit` inside a FUNCTION called
        // by the EXIT action still exits with the saved status (GNU probes
        // 2026-10-12: entry $? 5, `false` then bare `exit` -> 5, both at
        // the action's own level and inside a called function) — so the
        // context guard is open at every depth here, unlike ERR/RETURN
        // (where a called function's bare exit uses the current $?
        // instead; the C-level nesting bookkeeping behind the difference
        // is not settled by the vendored source, so this cell is pinned
        // behaviorally).
        let prev_saved_exit = std::mem::replace(&mut self.trap_saved_exit_value, Some(exit_status));
        let prev_saved_context = std::mem::replace(&mut self.trap_saved_exit_context, usize::MAX);
        // A trap action is fresh parser input (parse.y alias_expand_token
        // applies at its read); expand at stream level and mark the batch
        // so executor-level expansion does not fire a second time.
        let action = self.comsub_body_alias_splice(&action);
        // GNU trap.c:1071 run_exit_trap runs the action through
        // parse_and_execute (trap_command, "exit trap", ...): the
        // string name becomes yy_input_name, so parser_error
        // (error.c:300-316) reports `<script>: exit trap: line N:`.
        // Mirror the signal path's __RUBASH_TRAP_CONTEXT marker
        // (trap.c:496, rubash#1351) with the exit trap's own name for
        // the duration of the re-parse and execution (rubash#2716).
        let old_trap_context = self
            .shell_state
            .env_vars
            .insert("__RUBASH_TRAP_CONTEXT".to_string(), "exit trap".to_string());
        // rubash#2828: bounded content-keyed parse cache (see the eval
        // site above). An EXIT action fires once per shell exit but can
        // be re-set and re-fired by nested runners — identical text +
        // state reuses the AST.
        let (posix_mode, extglob_gate, aliases_enabled, alias_generation) =
            self.runtime_parse_state();
        let cache_key = RuntimeParseCacheKey::trap(
            &action,
            0,
            posix_mode,
            extglob_gate,
            aliases_enabled,
            alias_generation,
        );
        let mut ast = match self.runtime_parse_lookup(&cache_key) {
            Some(ast) => ast,
            None => {
                let tokens = crate::lexer::tokenize(&action);
                // rubash#3328: GNU trap.c:1071 parse_and_execute reads the
                // action string as parser input, so parser_error echoes the
                // action's own line verbatim (error.c:300-316) — thread the
                // string as the diagnostic source instead of the bare parse(),
                // whose token-join fallback re-serializes it (`echo inaction
                // ; echo (` for `echo inaction; echo (`).
                let ast = crate::parser::parse_with_options(
                    &tokens,
                    crate::parser::ParseLoopOptions {
                        source_text: Some(action.as_str().into()),
                        ..Default::default()
                    },
                );
                self.runtime_parse_store(cache_key, &ast);
                ast
            }
        };
        // rubash#3641: an unclosed matched pair the lexer folded into
        // word text leaves this re-parse marker-free — run only the
        // complete prefix GNU's parse_and_execute loop would have
        // executed, then report the failed unit's EOF diagnostic.
        let mut trap_eof_diag = None;
        if let Some((prefix, close, report_line, word_pair)) =
            trap_action_unclosed_eof(&action, &ast.commands, 1)
        {
            let tokens = crate::lexer::tokenize(&prefix);
            ast = crate::parser::parse_with_options(
                &tokens,
                crate::parser::ParseLoopOptions {
                    source_text: Some(prefix.as_str().into()),
                    ..Default::default()
                },
            );
            trap_eof_diag = Some((close, report_line, word_pair));
        }
        if let Some(redirect_cmd) = redirect_cmd {
            self.apply_inherited_command_output_redirects(redirect_cmd, &mut ast)?;
        }
        let saved_trap_command = self.shell_state.debug_trap_command.borrow().clone();
        let has_command = self.shell_state.debug_trap_command.borrow().is_none();
        if has_command {
            *self.shell_state.debug_trap_command.borrow_mut() = self
                .shell_state
                .env_vars
                .get("__RUBASH_LAST_COMMAND")
                .or_else(|| self.shell_state.env_vars.get("__RUBASH_CURRENT_COMMAND"))
                .cloned();
        }
        let saved_alias_streamed = self.mark_alias_streamed();
        // GNU trap.c run_exit_trap runs the action while the subshell's
        // redirections are still in force — execute_in_subshell never undoes
        // the child's do_redirections before run_exit_trap
        // (execute_cmd.c:1576-1763). The caller runs this inside the scoped
        // fd-table binding (with_command_input_redirects), so the action's
        // output rides the same open file description as the body — no
        // re-binding here, which would re-open `>file` and truncate what
        // the body already wrote.
        // rubash#2482 (face a, correcting the #2212 F4 reading): the
        // action does NOT run under a DEBUG-silencing umbrella. GNU
        // execute_cmd.c:4506 calls run_debug_trap unconditionally for
        // every simple command — the `running_trap == 0` gate at
        // execute_cmd.c:4498 covers only the refresh of
        // the_printed_command_except_trap (BASH_COMMAND's backing), and
        // run_debug_trap itself (trap.c:1263) gates only on the DEBUG
        // trap's own SIG_INPROGRESS. Commands inside the EXIT action
        // therefore DO take DEBUG firings, each wearing the frozen
        // pre-trap command — that first in-action firing is the
        // re-presentation bats' tracing ring (LAST/LASTLAST) depends on
        // after a DISCARD-class failure (GNU 5.3.20 probes: string,
        // function, and redirect-bearing EXIT actions all re-fire once
        // per action command with $BASH_COMMAND unchanged). The window
        // bit's only job is the BASH_COMMAND freeze, which
        // run_debug_trap consults (exit_trap_running below).
        // rubash#3320: GNU trap.c:1071 runs the EXIT trap action through
        // parse_and_execute, so verbose echoes the action lines at read time.
        crate::script_driver::echo_verbose_input_lines(self, &action);
        let saved_exit_trap_running = std::mem::replace(&mut self.exit_trap_running, true);
        let mut result = self.with_xtrace_indirection(|executor| executor.execute_ast(&ast));
        finish_trap_action_eof(self, trap_eof_diag, &mut result);
        self.exit_trap_running = saved_exit_trap_running;
        self.resume_alias_streamed(saved_alias_streamed);
        *self.shell_state.debug_trap_command.borrow_mut() = saved_trap_command;
        self.trap_saved_exit_value = prev_saved_exit;
        self.trap_saved_exit_context = prev_saved_context;
        match old_trap_context {
            Some(value) => {
                self.shell_state
                    .env_vars
                    .insert("__RUBASH_TRAP_CONTEXT".to_string(), value);
            }
            None => {
                self.shell_state.env_vars.remove("__RUBASH_TRAP_CONTEXT");
            }
        }
        // GNU trap.c:1071-1080: parse_and_execute's own status is
        // discarded — retval stays trap_saved_exit_value unless the
        // action jumped out (an explicit exit, or an ERREXIT jump whose
        // retval is last_command_exit_value). A parse failure of the
        // action is the discarded class: its diagnostics stand, but the
        // pending exit status is not replaced (rubash#2716). Consume
        // the parse-error flag either way so it cannot leak into a
        // continuing session (the subshell funnel returns to a live
        // parent). A parser_error that exit_shell(2)ed under live
        // errexit (error.c:324-327) is a real errexit-class exit, not
        // the discarded class — it keeps propagating, marked.
        let parse_error_raised = self.take_parse_error();
        let parser_error_errexited = self.parser_error_errexited.take();
        match result {
            Ok(()) => {
                self.exit_code = exit_status;
                Ok(exit_status)
            }
            Err(ExecuteError::ExitCode(_)) if parse_error_raised && !parser_error_errexited => {
                self.exit_code = exit_status;
                Ok(exit_status)
            }
            Err(ExecuteError::ExitCode(code)) if parser_error_errexited => {
                Err(self.errexit_exit(code))
            }
            Err(ExecuteError::ExitCode(code)) => {
                self.exit_code = code;
                Ok(code)
            }
            Err(_error) if parse_error_raised && !parser_error_errexited => {
                self.exit_code = exit_status;
                Ok(exit_status)
            }
            Err(error) => Err(error),
        }
    }

    /// Runs the DEBUG trap action before a command, mirroring Bash's
    /// per-command debug hook. Nested executions of the trap action are
    /// suppressed (Bash does not re-enter the DEBUG trap while an action
    /// is running). `command_text` is the text of the command about to run,
    /// exposed to the trap action through BASH_COMMAND like Bash does.
    ///
    /// Returns `Some(trap_status)` when the pending unit must be SKIPPED —
    /// GNU's fire-site contract (execute_cmd.c:3057/3191/3532/3672/3924/
    /// 4157/4510/5391): `debugging_mode && retval != EXECUTION_SUCCESS`,
    /// i.e. only under extdebug and with ANY non-zero trap status. rubash's
    /// old rule (status == 2 with no extdebug gate) failed both directions:
    /// a status-1 trap under extdebug never skipped, and a status-2 trap
    /// skipped without extdebug (issue #521). `$?` is preserved across the
    /// firing (probe 2026-10-12: `trap 'false' DEBUG; true; echo $?` prints
    /// 0); the action's status reaches the fire site through this return
    /// value only.
    pub(crate) fn run_debug_trap(
        &mut self,
        seam: crate::debugger::SeamKind,
        command_text: &str,
    ) -> Result<Option<i32>, ExecuteError> {
        // The only re-entrancy gate is the DEBUG trap's own
        // SIG_INPROGRESS (trap.c:1263 run_debug_trap): the trap never
        // fires for commands executed inside the DEBUG action itself.
        // Other trap windows (ERR/RETURN/signal/EXIT) are deliberately
        // NOT firing gates — GNU execute_cmd.c:4506 calls
        // run_debug_trap unconditionally for simple commands, so
        // commands inside any trap action take firings wearing the
        // frozen BASH_COMMAND (the update gate below): the post-ERR
        // re-presentation seams (probe rDbg: GNU fires DEBUG between
        // the inner and outer ERR firings) and the EXIT action's
        // first-command re-presentation (rubash#2482 face a) both
        // live behind this rule. (The #2212-era claim that GNU gates
        // every call site on running_trap == 0 misread
        // execute_cmd.c:4498 — that gate covers only the
        // the_printed_command_except_trap refresh, not the call.)
        if self.debug_trap_running || self.host_internal_depth.get() > 0 {
            return Ok(None);
        }
        // niubash#681 (design 4.2/9.1): the consult below decides
        // about THIS seam, so its location facts are snapshotted at
        // funnel arrival — before the user's trap action runs. The
        // action executes in full ahead of the consult (the design's
        // order), and an action that calls a function leaves the
        // ambient line stamp at that function's definition line on
        // exit (execute_function's deliberate restamp for the RETURN
        // trap, function_calls.rs). A consult that re-read the
        // ambient stamp after the action would adjudicate this
        // seam's breakpoints against the trap function's definition
        // line: line breakpoints silently never match, or replay at
        // the stale line wearing this seam's command text. GNU
        // establishes the seam's line in the caller before
        // run_debug_trap (execute_cmd.c) and runs the action inside
        // a saved/restored parser state (trap.c _run_trap_internal),
        // so the post-action line state is the seam's by
        // construction; the snapshot is the same guarantee here.
        // Taken only while a session is armed (the gate load the
        // funnel already pays), so the debugger-off path is
        // unchanged.
        let seam_facts = if crate::debugger::SESSION_ACTIVE.is_armed() {
            Some(self.debugger_location())
        } else {
            None
        };
        // WP-3 (design 4.4; WP-1 gap G-02; 150-c REPORT section 5
        // note 1): the session gate is consulted BEFORE the
        // trap-action lookup below, so an attached session is asked
        // on every funnel arrival — including the no-action early
        // return — while a disarmed gate costs one atomic load and
        // the funnel behaves exactly as before. The first arrival
        // serves the entry stop (note 4).
        if crate::debugger::SESSION_ACTIVE.is_armed() {
            self.debugger_serve_entry_stop()?;
        }
        self.debug_trap_running = true;
        // rubash#375: borrowing, allocation-free consult (GNU trap.c:1154
        // reads trap_list[sig] once; the old path built a BTreeSet from the
        // reset list and cloned the action string per firing).
        let Some(action) =
            crate::builtins::trap::active_trap_action_ref(&self.shell_state.env_vars, "DEBUG")
        else {
            // G-03 (WP-1): the no-action path is still a seam
            // arrival — the consult is asked here too (150-c
            // REPORT section 5, note 1).
            if crate::debugger::SESSION_ACTIVE.is_armed() {
                // The re-entrancy flag stays up for the consult
                // itself (its condition evaluations rely on it),
                // but it comes down before any error propagates:
                // a forced return (design 6.1) unwinds out of the
                // consult with the run still alive in the caller,
                // and a stuck flag would silence every later seam
                // of this executor.
                let consult_result = self.debugger_consult(seam, command_text, seam_facts);
                self.debug_trap_running = false;
                consult_result?;
                return Ok(None);
            }
            self.debug_trap_running = false;
            return Ok(None);
        };
        let saved_exit_code = self.exit_code;
        // rubash#546 (cell 2): GNU get_bash_command (variables.c:1558) reads
        // the_printed_command_except_trap, which the printer only refreshes
        // while NO trap action is executing. Inside an ERR/DEBUG/signal/
        // RETURN/EXIT action the value stays frozen at whatever the trap fired
        // with — the ERR action's entry DEBUG reports the FAILED command
        // (`false`), never the action's own first command (probe
        // 2026-10-12: `trap 'echo DEBUG: $BASH_COMMAND' DEBUG;
        // trap 'echo ACT; false' ERR; false` GNU prints `DEBUG: false` for
        // every in-action firing, not `DEBUG: echo ACT`).
        let update_bash_command = !(self.error_trap_running
            || self.signal_trap_running
            || self.return_trap_running
            || self.exit_trap_running);
        if update_bash_command {
            *self.shell_state.debug_trap_command.borrow_mut() = Some(command_text.to_string());
        }
        let call_line = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .and_then(|line| line.parse::<usize>().ok());
        // rubash#375: parse the action once per distinct spliced text (GNU
        // parses at trap invocation, trap.c read_trap_action); per-firing
        // tokenize+parse of a stable action is dead work. The AST is taken
        // out of the cache cell, re-stamped and executed, then put back —
        // no clone on the per-firing path.
        let action = self.comsub_body_alias_splice(action);
        // rubash#3327 bisection: plain tokenize + recorded base 1
        // (pre-fix shape). The __RUBASH_TRAP_CONTEXT insert and the
        // take_parse_error() containment below are kept — this step
        // isolates whether the tokenize/start_line half causes the
        // two bashdb head-only regressions (CI run 43673700641).
        // The firing-line rationale lives in REPORT.md Round 3;
        // do NOT re-derive the DEBUG shape in this commit.
        let old_trap_context = self.shell_state.env_vars.insert(
            "__RUBASH_TRAP_CONTEXT".to_string(),
            "debug trap".to_string(),
        );
        // rubash#2828: the single-slot cache key now carries the ambient
        // extglob gate and the alias-table state alongside the spliced
        // text — a `shopt`/`alias` change between two firings of the same
        // action text must re-parse rather than serve the stale AST. The
        // cell also records the gate the miss path's tokenize left
        // behind, replayed on a hit (the lexer's line-loop flips the
        // global for a top-level `shopt -s extglob` in the action).
        let entry_extglob_gate = crate::lexer::parse_extended_glob();
        let entry_alias_enabled = self.alias_expansion_enabled();
        let entry_alias_generation = self.shell_state.alias_generation;
        let (mut ast, mut ast_base, cache_key, post_parse_gate) = {
            let taken = self.debug_trap_action_cache.borrow_mut().take();
            match taken {
                Some((key, cached_ast, base, stored_gate))
                    if key.action == action
                        && key.extglob == entry_extglob_gate
                        && key.alias_expansion_enabled == entry_alias_enabled
                        && key.alias_generation == entry_alias_generation =>
                {
                    crate::lexer::set_parse_extended_glob(stored_gate);
                    (cached_ast, base, key, stored_gate)
                }
                _ => {
                    let tokens = crate::lexer::tokenize(&action);
                    // rubash#3328: thread the spliced action as the
                    // diagnostic source (same shape as the EXIT-trap
                    // site): the bare parse() re-serializes the echo line.
                    let ast = crate::parser::parse_with_options(
                        &tokens,
                        crate::parser::ParseLoopOptions {
                            source_text: Some(action.as_str().into()),
                            ..Default::default()
                        },
                    );
                    let key = DebugTrapCacheKey {
                        action: action.clone(),
                        extglob: entry_extglob_gate,
                        alias_expansion_enabled: entry_alias_enabled,
                        alias_generation: entry_alias_generation,
                    };
                    (ast, 1, key, crate::lexer::parse_extended_glob())
                }
            }
        };
        // rubash#3641: an unclosed matched pair the lexer folded into
        // word text leaves this re-parse marker-free — run only the
        // complete prefix GNU's parse_and_execute loop would have
        // executed, then report the failed unit's EOF diagnostic.
        let mut trap_eof_diag = None;
        if let Some((prefix, close, report_line, word_pair)) =
            trap_action_unclosed_eof(&action, &ast.commands, call_line.unwrap_or(1))
        {
            let tokens = crate::lexer::tokenize(&prefix);
            ast = crate::parser::parse_with_options(
                &tokens,
                crate::parser::ParseLoopOptions {
                    source_text: Some(prefix.as_str().into()),
                    ..Default::default()
                },
            );
            ast_base = 1;
            trap_eof_diag = Some((close, report_line, word_pair));
        }
        // rubash#1166: rebase the whole action onto this firing's line —
        // nested nodes keep their action-relative offsets from it (see
        // shift_trap_action_lines). The cache tracks the base the stored
        // lines currently reflect, so reuse shifts by the delta only.
        let ast_base = match call_line {
            Some(line) => {
                shift_trap_action_lines(&mut ast.commands, line as i64 - ast_base);
                line as i64
            }
            None => ast_base,
        };
        let saved_alias_streamed = self.mark_alias_streamed();
        // rubash#2969: mark the action's own execution — break/continue
        // defer to the pending loop-control flags only inside this
        // window (debugger consults and their evaluations run under
        // debug_trap_running but outside this flag, and keep the
        // unwind channel).
        // rubash#3320: GNU trap.c:1285-1290 runs the DEBUG trap action
        // through _run_trap_internal -> parse_and_execute, echoing under
        // verbose unless suppress_debug_trap_verbose is set (fc.def:540).
        if !self.suppress_debug_trap_verbose.get() {
            crate::script_driver::echo_verbose_input_lines(self, &action);
        }
        let saved_debug_action = std::mem::replace(&mut self.debug_action_running, true);
        let mut result = self.with_xtrace_indirection(|executor| executor.execute_ast(&ast));
        finish_trap_action_eof(self, trap_eof_diag, &mut result);
        self.debug_action_running = saved_debug_action;
        // Cache the (re-based) AST under its spliced text for the next
        // firing; the recorded base makes the next rebase exact. A
        // verdict-fired action caches nothing: its stored AST is the
        // complete prefix, not the action's own parse (rubash#3641).
        if trap_eof_diag.is_none() {
            *self.debug_trap_action_cache.borrow_mut() =
                Some((cache_key, ast, ast_base, post_parse_gate));
        }
        self.resume_alias_streamed(saved_alias_streamed);
        // rubash#546 (cell 2): when the firing happened inside a trap
        // action the frozen BASH_COMMAND belongs to the enclosing action —
        // leave it exactly as it was found.
        if update_bash_command {
            *self.shell_state.debug_trap_command.borrow_mut() = None;
        }
        self.debug_trap_running = false;
        match old_trap_context {
            Some(value) => {
                self.shell_state
                    .env_vars
                    .insert("__RUBASH_TRAP_CONTEXT".to_string(), value);
            }
            None => {
                self.shell_state.env_vars.remove("__RUBASH_TRAP_CONTEXT");
            }
        }
        // rubash#3327: a parse failure of the action is contained, like
        // the EXIT runner's — its diagnostics stand, but the pending
        // status is not replaced and the script continues (GNU
        // parse_and_execute's own status is discarded). A parse error
        // that exit_shell(2)ed under live errexit keeps propagating,
        // marked (parser_error_errexited, same as the signal/exit
        // runners).
        let parse_error_raised = self.take_parse_error();
        let parser_error_errexited = self.parser_error_errexited.take();
        if parse_error_raised && !parser_error_errexited {
            self.exit_code = saved_exit_code;
        } else {
            result?;
        }
        let trap_status = self.exit_code;
        self.exit_code = saved_exit_code;
        let extdebug =
            crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "extdebug");
        let skip_command = extdebug && trap_status != 0;
        if skip_command {
            // Design 4.2's order: the extdebug veto (step 4) is
            // decided before the consult (step 5) — a vetoed unit
            // neither executes nor parks at a stop.
            return Ok(Some(trap_status));
        }
        if crate::debugger::SESSION_ACTIVE.is_armed() {
            self.debugger_consult(seam, command_text, seam_facts)?;
        }
        Ok(None)
    }

    /// Runs the RETURN trap action when a function (or sourced script)
    /// returns. Mirrors Bash's `trap ... RETURN` hook used by debuggers.
    pub(crate) fn run_return_trap(&mut self) -> Result<(), ExecuteError> {
        if self.return_trap_running || self.host_internal_depth.get() > 0 {
            return Ok(());
        }
        self.return_trap_running = true;
        let Some(action) =
            crate::builtins::trap::active_trap_action_ref(&self.shell_state.env_vars, "RETURN")
        else {
            self.return_trap_running = false;
            return Ok(());
        };
        // rubash#3327: own the action before inserting
        // __RUBASH_TRAP_CONTEXT below — the ref borrows env_vars, and
        // the insert needs it mutably (E0502 on CI run 43672182309).
        let action = action.to_owned();
        // GNU trap.c:367: the RETURN fire saves the pre-trap $? for a bare
        // `exit`/`return` inside the action (interp 1602).
        let prev_saved_exit =
            std::mem::replace(&mut self.trap_saved_exit_value, Some(self.exit_code));
        let prev_saved_context = std::mem::replace(
            &mut self.trap_saved_exit_context,
            self.shell_state.function_depth + self.source_nest_depth,
        );
        // GNU trap.c:_run_trap_internal:1196 only sets SEVAL_RESETLINE for
        // ordinary signal traps; the RETURN trap keeps the caller's current
        // line_number, so $LINENO inside the action (and the DEBUG fire for
        // the trap command itself, execute_simple_command:4506) reports the
        // caller's line. Tokenize the action at that line (rubash#3327),
        // which anchors both the node lines and the parse diagnostics —
        // the post-parse rebase the old code did here is subsumed.
        // Mirror the EXIT runner's __RUBASH_TRAP_CONTEXT marker with the
        // return trap's own name for the duration of the re-parse and
        // execution (trap.c:1340 passes "return trap").
        let call_line = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .and_then(|line| line.parse::<usize>().ok());
        let old_trap_context = self.shell_state.env_vars.insert(
            "__RUBASH_TRAP_CONTEXT".to_string(),
            "return trap".to_string(),
        );
        // rubash#2828: bounded content-keyed parse cache. The caller
        // line anchors the parse (source_line_offset), so it is part of
        // the key — a RETURN action firing from different call lines
        // parses per anchor but a stable (action, line, state) triple
        // reuses the AST.
        let (posix_mode, extglob_gate, aliases_enabled, alias_generation) =
            self.runtime_parse_state();
        let cache_key = RuntimeParseCacheKey::trap(
            &action,
            call_line.unwrap_or(1).saturating_sub(1),
            posix_mode,
            extglob_gate,
            aliases_enabled,
            alias_generation,
        );
        let mut ast = match self.runtime_parse_lookup(&cache_key) {
            Some(ast) => ast,
            None => {
                let tokens = crate::lexer::tokenize_with_initial_posix_and_line(
                    &action,
                    false,
                    call_line.unwrap_or(1),
                );
                // rubash#3328: thread the action as the diagnostic source
                // (same shape as the EXIT-trap site): GNU _run_trap_internal
                // parses the action string as fresh input, so the echo line
                // is the action's own line verbatim, not a token-join rebuild.
                let ast = crate::parser::parse_with_options(
                    &tokens,
                    crate::parser::ParseLoopOptions {
                        source_text: Some(action.as_str().into()),
                        // Token positions are absolute (start_line-anchored), so
                        // the parse must know the same shift to map them back
                        // onto action-text lines and to compute the physical EOF
                        // line — same contract as the eval runner above
                        // (trap.c:_run_trap_internal parses the action at the
                        // caller's line_number).
                        source_line_offset: call_line.unwrap_or(1).saturating_sub(1),
                        ..Default::default()
                    },
                );
                self.runtime_parse_store(cache_key, &ast);
                ast
            }
        };
        // rubash#3641: an unclosed matched pair the lexer folded into
        // word text leaves this re-parse marker-free — run only the
        // complete prefix GNU's parse_and_execute loop would have
        // executed, then report the failed unit's EOF diagnostic.
        let mut trap_eof_diag = None;
        if let Some((prefix, close, report_line, word_pair)) =
            trap_action_unclosed_eof(&action, &ast.commands, call_line.unwrap_or(1))
        {
            let tokens = crate::lexer::tokenize_with_initial_posix_and_line(
                &prefix,
                false,
                call_line.unwrap_or(1),
            );
            ast = crate::parser::parse_with_options(
                &tokens,
                crate::parser::ParseLoopOptions {
                    source_text: Some(prefix.as_str().into()),
                    source_line_offset: call_line.unwrap_or(1).saturating_sub(1),
                    ..Default::default()
                },
            );
            trap_eof_diag = Some((close, report_line, word_pair));
        }
        // rubash#1165: the function's return status is fixed BEFORE the
        // RETURN trap runs (execute_cmd.c's return_catch value becomes
        // last_command_exit_value; trap.c _run_trap_internal saves and
        // restores it around the action) — the action's own last-command
        // status must not replace it in either direction (`trap 'echo X'
        // RETURN` after `false` keeps rc 1; `trap 'false' RETURN` after
        // `true` keeps rc 0). Save/restore like the ERR/signal runners;
        // unwinds (exit/return in the action) still propagate.
        //
        // rubash#1406: `break`/`continue` in the RETURN trap must NOT leak
        // into the caller's loop (GNU errors "only meaningful in a loop").
        // The trap runs in the function's return context, which has no loop,
        // even if the caller is in a loop. Save/clear loop_depth around the
        // action so break/continue see no loop.
        let saved_exit = self.exit_code;
        let saved_loop_depth = self.shell_state.loop_depth;
        let saved_inherited = self.shell_state.inherited_loop_depth;
        self.shell_state.loop_depth = 0;
        self.shell_state.inherited_loop_depth = 0;
        // rubash#3320: GNU trap.c:1340,1200 runs the RETURN trap action
        // through _run_trap_internal -> parse_and_execute.
        crate::script_driver::echo_verbose_input_lines(self, &action);
        let mut result = self.with_xtrace_indirection(|executor| executor.execute_ast(&ast));
        finish_trap_action_eof(self, trap_eof_diag, &mut result);
        self.shell_state.loop_depth = saved_loop_depth;
        self.shell_state.inherited_loop_depth = saved_inherited;
        self.trap_saved_exit_value = prev_saved_exit;
        self.trap_saved_exit_context = prev_saved_context;
        self.return_trap_running = false;
        match old_trap_context {
            Some(value) => {
                self.shell_state
                    .env_vars
                    .insert("__RUBASH_TRAP_CONTEXT".to_string(), value);
            }
            None => {
                self.shell_state.env_vars.remove("__RUBASH_TRAP_CONTEXT");
            }
        }
        // rubash#3327: a parse failure of the action is contained, like
        // the EXIT runner's — its diagnostics stand, the pending return
        // status is not replaced, and the script continues. A parse error
        // that exit_shell(2)ed under live errexit keeps propagating,
        // marked (parser_error_errexited).
        let parse_error_raised = self.take_parse_error();
        let parser_error_errexited = self.parser_error_errexited.take();
        if parse_error_raised && !parser_error_errexited {
            self.exit_code = saved_exit;
            return Ok(());
        }
        if result.is_ok() {
            self.exit_code = saved_exit;
        }
        result
    }

    /// Whether the DEBUG trap is in execution scope at the current context.
    /// GNU removes the DEBUG trap inside functions that do not inherit it
    /// (execute_cmd.c:5270: no trace attribute and functrace off), so fires
    /// for compound-command sub-parts (for / arith-for expressions) only
    /// happen at the top level or inside inheriting functions.
    /// GNU builtins/source.def:208-216 unsets the ENTRY DEBUG trap for a
    /// sourced file when functrace is off — the same TABLE-driven shape as
    /// the function case, so a trap the file INSTALLS fires like any other
    /// command (trap.c:750-756: "If the function or sourced file changes
    /// the DEBUG trap, SIG_TRAPPED will be set and we don't bother
    /// restoring the original trap string"); only the entry trap's absence
    /// is scoped (rubash#797).
    /// Whether the DEBUG trap is in execution scope at the current context.
    /// Function-level suppression is table-driven: execute_function removes
    /// the inherited DEBUG trap at entry unless the function carries the
    /// trace attribute or functrace is on (execute_cmd.c:5270), and a trap
    /// set inside the body fires like any other command (trap.tests
    /// "func[29] funcdebug"). Subshell environments (command substitutions,
    /// pipeline members) inherit the DEBUG trap only under functrace, which
    /// the cli trap contract encodes: without functrace the
    /// substitution-internal commands do not fire, with functrace they do
    /// (dbg-support.tests caller echoes carry the debug lines).
    pub(crate) fn debug_trap_in_scope(&self) -> bool {
        if self.host_internal_depth.get() > 0 {
            return false;
        }
        if self.shell_state.subshell_depth.get() > 0 {
            // Table-driven (rubash#345): every subshell entry marks an
            // inherited DEBUG trap reset unless functrace is on
            // (trap.rs reset_for_subshell, GNU trap.c:1588), so an ACTIVE
            // action inside a subshell was armed there and must fire for
            // the remaining subshell commands
            // (`echo "$(trap 'echo DC' DEBUG; echo x)"` prints DC then x).
            // functrace keeps the inherited action active instead.
            return crate::builtins::set::shell_option_enabled(
                &self.shell_state.env_vars,
                "functrace",
            ) || crate::builtins::trap::has_active_trap_action(
                &self.shell_state.env_vars,
                "DEBUG",
                "__RUBASH_TRAP_DEBUG",
            );
        }
        true
    }

    /// Whether a function carries the trace attribute (declare -ft name;
    /// trap.def/execute_cmd.c trace_p(var)) making it inherit the DEBUG and
    /// RETURN traps even with the global functrace option off.
    pub(crate) fn function_has_trace_attribute(&self, name: &str) -> bool {
        marked_env_names(&self.shell_state.env_vars, FUNC_TRACE_FUNCTIONS)
            .iter()
            .any(|entry| entry == name)
    }

    /// Whether the RETURN trap can fire at a sourced-file exit here.
    /// GNU evalfile.c:395 (source_file) runs the RETURN trap unconditionally,
    /// but inside a function that does not inherit it the trap was already
    /// restored to default (execute_cmd.c:5295: `signal_in_progress
    /// (DEBUG_TRAP) || ((trace_p (var) == 0) && function_trace_mode == 0)`),
    /// so nothing fires (dbg-support.tests:96/97: no `return lineno` when
    /// functrace is off, but `return lineno: 98 main` at the top level).
    pub(crate) fn return_trap_in_scope(&self) -> bool {
        if self.host_internal_depth.get() > 0 {
            return false;
        }
        if self.shell_state.function_depth == 0 {
            return true;
        }
        if self.debug_trap_running {
            return false;
        }
        crate::builtins::set::shell_option_enabled(&self.shell_state.env_vars, "functrace")
    }

    /// GNU builtins/source.def:209-217 (source_builtin): snapshot the ENTRY
    /// DEBUG action and `restore_default_signal (DEBUG_TRAP)` it, so the
    /// sourced file's commands do not fire the trap that was live at entry
    /// (functrace off). The live trap table decides every fire inside the
    /// file — a trap the file INSTALLS fires normally (trap.c:750-756).
    /// Membership, not action text: an entry IGNORE (`trap '' DEBUG`) is
    /// skipped whole — TRAP_STRING is NULL for an ignored trap
    /// (trap.h:57-59), so source.def:211's `if (debug_trap && ...)` never
    /// arms the snapshot/remove/restore chain and the ignore stays trapped
    /// through the file (`trap -p DEBUG` keeps showing `trap -- '' DEBUG`).
    /// Returns the entry action for `source_exit_debug_trap_restore`.
    pub(crate) fn source_entry_debug_trap_save(&mut self) -> Option<String> {
        // get_trap_action's Some/None IS the SIG_TRAPPED analog: Some("")
        // for a live ignore, None for untrapped or subshell-reset — the
        // __RUBASH_TRAPS membership the CR review keys on.
        let entry = crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, "DEBUG")?;
        if entry.is_empty() {
            return None;
        }
        crate::builtins::trap::remove_trap(&mut self.shell_state.env_vars, "DEBUG");
        Some(entry)
    }

    /// GNU trap.c:737-763 (trap_if_untrapped via uw_maybe_set_debug_trap,
    /// popped by source.def:216's unwind-protect after source_file's
    /// run_return_trap): the ENTRY action comes back only when DEBUG is
    /// UNTRAPPED at exit — SIG_TRAPPED is set for a plain install AND for
    /// an ignore (trap.c:900 marks ignored traps SIG_TRAPPED too), so a
    /// `trap '' DEBUG` from the file (or its RETURN action) survives and
    /// the entry action stays retired (rubash#797 CR R1/R3: membership,
    /// not action text — get_trap_action's Some("") must read as trapped).
    pub(crate) fn source_exit_debug_trap_restore(&mut self, entry: Option<String>) {
        if let Some(action) = entry {
            if crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, "DEBUG").is_none()
            {
                crate::builtins::trap::set_trap(&mut self.shell_state.env_vars, "DEBUG", &action);
            }
        }
    }

    /// rubash#2233: GNU jobs.c:1783 hangup_all_jobs — SIGHUP to every
    /// job's process group, plus SIGCONT to a stopped job's group so
    /// the HUP is actually taken; jobs marked with `disown -h`
    /// (jobs.h J_NOHUP) are skipped. Called from finish_shell on the
    /// two hangup funnels: an interactive shell that received SIGHUP
    /// (sig.c:621-622 termsig_handler) and an interactive LOGIN shell
    /// exiting with `shopt -s huponexit' (shell.c:1017-1020
    /// exit_shell). Completed jobs are skipped: their processes are
    /// already reaped, and unlike GNU — whose table drops a job at
    /// notification — this table keeps completed entries until a
    /// later cleanup, so signalling their groups could only hit a
    /// recycled pgrp.
    #[cfg(unix)]
    pub(crate) fn hangup_all_jobs(&self) {
        for job in self.shell_state.job_table.jobs.values() {
            if job.nohup || job.pgrp == 0 {
                continue;
            }
            if job.state == crate::jobs::ProcessState::Completed {
                continue;
            }
            // SAFETY: killpg on recorded job process groups; a group
            // that vanished since the snapshot answers ESRCH, ignored.
            unsafe {
                libc::killpg(job.pgrp as libc::pid_t, libc::SIGHUP);
                if job.state == crate::jobs::ProcessState::Stopped {
                    libc::killpg(job.pgrp as libc::pid_t, libc::SIGCONT);
                }
            }
        }
    }

    /// rubash#2233, generalized by rubash#2346: whether GNU settles an
    /// untrapped delivery of `signal` through termsig_handler
    /// (sig.c:590) in this shell — the terminating set is caught when
    /// an EXIT trap is armed (sig.c:226-229, the kill.rs exit_reroutes
    /// set is exactly that catch set), and SIGHUP is additionally
    /// caught in interactive shells (sig.c:315-316). Without a catch,
    /// the signal stays at SIG_DFL and the kernel kills the shell in
    /// place; no drain ever sees the delivery. The one exception is
    /// SIGINT in an interactive shell: GNU routes it to the dedicated
    /// sigint handler (sig.c sigint_sighandler), whose verdict is a
    /// top-level DISCARD, never the termsig death — so it is never
    /// armed here, EXIT trap or not.
    /// rubash#2130: interactivity is judged by the typed invocation
    /// shape, not the env carrier.
    #[cfg(unix)]
    fn termsig_death_armed(&self, signal: i32) -> bool {
        let interactive = self.invocation_interactive();
        if interactive && signal == libc::SIGINT as i32 {
            return false;
        }
        if crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, "EXIT").is_some()
            && crate::signals::exit_reroutes(signal)
        {
            return true;
        }
        interactive && signal == libc::SIGHUP as i32
    }

    /// rubash#2233, generalized by rubash#2346: the untrapped
    /// terminating-signal verdict shared by every mailbox drain
    /// (boundary dispatch, blocked-wait observer, the `wait` builtin's
    /// drain): where GNU catches the delivery (termsig_death_armed) it
    /// is neither a discard (the shell does NOT survive —
    /// termsig_handler runs the EXIT trap and dies by the signal) nor
    /// a plain exit (the death must be BY the signal, after the finish
    /// funnel runs the EXIT trap). Record the termsig-death mark and
    /// unwind exit-class with 128+sig; finish_shell consumes the mark.
    /// Returns true when the delivery was a termsig death (the caller
    /// then unwinds with the returned error class), false otherwise.
    /// (Built for SIGHUP under #2233; the audit found TERM, INT and
    /// USR1 taking the plain-exit path below the drains instead, so
    /// the verdict now covers the whole caught terminating set.)
    #[cfg(unix)]
    pub(crate) fn note_untrapped_termsig(&mut self, signal: i32) -> bool {
        if !self.termsig_death_armed(signal) {
            return false;
        }
        // rubash#2352: capture the EXIT trap's entry status BEFORE
        // the 128+sig overwrite — at every drain that reaches here,
        // exit_code is still the last completed command's status
        // (trap.c:1036 trap_saved_exit_value). The boundary dispatch
        // may replace the capture for an ancestor-lane delivery with
        // the entry's sender snapshot (the pre-carrier value).
        self.termsig_death_trap_status = Some(self.exit_code);
        self.exit_code = 128 + signal;
        self.termsig_death_pending = Some(signal);
        true
    }

    /// rubash#2353: the ancestor lane's complementary verdict. A
    /// #1654 routed delivery is synthetic — no kernel disposition
    /// ever fires for it — so the boundary dispatch must enact the
    /// addressed shell's verdict itself. Where GNU catches an
    /// untrapped terminating delivery (termsig_death_armed: an EXIT
    /// trap is armed, or an interactive SIGHUP), note_untrapped_
    /// termsig above settles it. In the complementary cell — no
    /// EXIT trap, non-interactive — GNU installs NO terminating-
    /// signal handler at all (sig.c:230-236: for non-interactive
    /// shells initialize_terminating_signals runs only when an EXIT
    /// trap is defined), so the delivery stays at SIG_DFL and the
    /// kernel kills the shell in place, BY the signal. Arm the same
    /// termsig-death mark so finish_shell performs that death.
    /// Exclusions, each load-bearing:
    ///   * SIGINT: while a script shell waits for a foreground job,
    ///     GNU's wait_sigint_handler (jobs.c:2908) records the
    ///     delivery and otherwise ignores it — the shell dies of it
    ///     only when the job itself died of SIGINT (jobs.c:4384,
    ///     4410 child_caught_sigint), a cooperative path the
    ///     ancestor lane is not (the carrier completed normally by
    ///     construction). The dispatch absorbs that cell instead.
    ///   * a contained in-process child (direct-child route armed):
    ///     its death is simulated — the adjudicated record carries
    ///     the signaled form to the parent's wait and the hosting
    ///     process must not die (rubash#2236).
    ///   * an interactive shell: untrapped deliveries there take
    ///     the DISCARD classification the dispatch already records
    ///     (rubash#1662); an interactive shell also ignores SIGTERM
    ///     outright (sig.c:337-341).
    /// The signal universe is the same terminating set as
    /// exit_reroutes: the default-ignore pair (URG/WINCH), the stop
    /// class, SIGCONT and the realtime block have no SIG_DFL death
    /// to enact; SIGQUIT never reaches here (the dispatch drops it
    /// above — bash ignores QUIT for itself, sig.c:333).
    #[cfg(unix)]
    pub(crate) fn note_routed_untrapped_termsig(&mut self, signal: i32) -> bool {
        if signal == libc::SIGINT as i32
            || self.invocation_interactive()
            || crate::signals::direct_child_route_active()
            || !crate::signals::exit_reroutes(signal)
        {
            return false;
        }
        self.exit_code = 128 + signal;
        self.termsig_death_pending = Some(signal);
        true
    }

    /// Non-unix: no routed lane exists (the ancestor queue is a unix
    /// mechanism), so there is no routed verdict to record.
    #[cfg(not(unix))]
    pub(crate) fn note_routed_untrapped_termsig(&mut self, _signal: i32) -> bool {
        false
    }

    /// Non-unix shells have no signal death to settle (the Windows
    /// console hangup face is a different mechanism); the drains'
    /// untrapped classification is unchanged there.
    #[cfg(not(unix))]
    pub(crate) fn note_untrapped_termsig(&mut self, _signal: i32) -> bool {
        false
    }

    /// rubash#3467: whether an UNTRAPPED mailbox `signal` is one this
    /// shell ignores for itself as an interactive shell — the stop
    /// class, which GNU's interactive shell sets to SIG_IGN
    /// (jobs.c:4949-4957 initialize_job_signals), so a SIGTSTP,
    /// SIGTTIN or SIGTTOU addressed to it (`kill -TSTP $$`,
    /// `Session::inject_signal`) neither stops it nor interrupts what
    /// it is running. The mailbox drains drop such a delivery like the
    /// SIGQUIT ignore above them (sig.c:333), instead of the
    /// interactive 128+N discard. On unix the kernel disposition
    /// already is that ignore (rubash#2836(i), dispositions.rs) and
    /// the drains' stale-handler checks discard queued copies, so the
    /// rule is non-unix only. A non-interactive shell keeps the
    /// untrapped classification (GNU's SIG_DFL stops the script shell
    /// itself, which the mailbox cannot model). A console ^Z never
    /// reaches this queue at all — it is addressed to the foreground
    /// job, see signals::console_stop.
    pub(crate) fn interactive_shell_ignores_stop_signal(&self, signal: i32) -> bool {
        #[cfg(unix)]
        {
            let _ = signal;
            false
        }
        #[cfg(not(unix))]
        {
            crate::signals::is_wire_stop_class(signal) && self.invocation_interactive()
        }
    }

    /// rubash#2233: poll the mailbox for an untrapped interactive
    /// SIGHUP WITHOUT running any trap actions. The interactive
    /// reader's tty-read-error path needs exactly this asymmetry:
    /// GNU settles an untrapped hangup by signal death even when the
    /// dead terminal's EIO is what surfaced (termsig preempts — the
    /// trapped-HUP control dies 128 via the read-error arm because
    /// the queued trap is NOT serviced first), so the reader may
    /// classify a queued hangup here but must not dispatch the queue.
    /// Non-hangup deliveries are re-queued untouched. The kernel
    /// delivery races the failed read (the handler can land a hair
    /// after the read returns), so an empty first drain earns one
    /// short-settle retry before the caller takes the read-error arm.
    /// Classify one drained batch for the hangup verdict: returns
    /// (found, saw_sighup) — found when an untrapped, termsig-armed
    /// SIGHUP was in the batch (it is consumed and the hangup-death
    /// mark recorded); every other signal is re-queued untouched.
    /// The trap table keys by the canonical SIGNALS spelling
    /// ("SIGHUP"); a "HUP" lookup reads a phantom key and would
    /// misclassify a TRAPPED hangup as untrapped (the drains above
    /// reach note_untrapped_termsig only after the canonical lookup
    /// found no action).
    #[cfg(unix)]
    fn classify_drained_hangup(&mut self, signals: Vec<i32>) -> (bool, bool) {
        let mut rest = Vec::new();
        let mut found = false;
        let mut saw_sighup = false;
        for signal in signals {
            if signal == libc::SIGHUP as i32 {
                saw_sighup = true;
                if !found
                    && crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, "SIGHUP")
                        .is_none()
                    && self.termsig_death_armed(signal)
                {
                    found = true;
                    continue;
                }
            }
            rest.push(signal);
        }
        if !rest.is_empty() {
            crate::signals::requeue_pending_signals(rest);
        }
        if found {
            // rubash#2352: same trap-entry capture as
            // note_untrapped_termsig — the reader's exit_code here
            // is still the last completed command's status.
            self.termsig_death_trap_status = Some(self.exit_code);
            self.exit_code = 128 + libc::SIGHUP as i32;
            self.termsig_death_pending = Some(libc::SIGHUP as i32);
        }
        (found, saw_sighup)
    }

    #[cfg(unix)]
    pub(crate) fn poll_untrapped_hangup(&mut self) -> bool {
        if self.hangup_death_pending() {
            return true;
        }
        for attempt in 0..2 {
            if attempt == 1 {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let signals =
                crate::signals::take_pending_signals_now(std::process::id()).unwrap_or_default();
            if signals.is_empty() {
                continue;
            }
            let (found, _) = self.classify_drained_hangup(signals);
            return found;
        }
        false
    }

    /// rubash#2233: the settled variant for callers that KNOW the
    /// terminal is dead (the slave read returned EOF with POLLHUP on
    /// the fd, or EIO): the kernel delivered SIGHUP at the same
    /// moment it retired the terminal, but the mailbox queues it
    /// asynchronously, and under load the queueing can lag the
    /// reader's fold by far more than poll_untrapped_hangup's 5 ms
    /// settle — the fold then wins and the hangup is lost (or is
    /// noted mid-finish by the EXIT trap's drain, surfacing as a
    /// plain 129 with no signal death). Drain until the delivery
    /// lands or the budget expires; a SIGHUP that IS queued resolves
    /// at once (an untrapped one classifies as the hangup, a trapped
    /// or ignored one ends the wait as a plain fold — its trap must
    /// not run on this path). GNU never faces this window: its
    /// termsig handler is synchronous with the delivery.
    #[cfg(unix)]
    pub(crate) fn poll_untrapped_hangup_settled(&mut self, budget: std::time::Duration) -> bool {
        if self.hangup_death_pending() {
            return true;
        }
        let deadline = std::time::Instant::now() + budget;
        loop {
            let signals =
                crate::signals::take_pending_signals_now(std::process::id()).unwrap_or_default();
            if !signals.is_empty() {
                let (found, saw_sighup) = self.classify_drained_hangup(signals);
                if found || saw_sighup {
                    return found;
                }
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    pub(crate) fn run_pending_signal_traps(&mut self) -> Result<(), ExecuteError> {
        // Pending signals belong to the shell process. A subshell sharing
        // this process (the flat `( ... )` emulation, the in-process
        // ${THIS_SH} child) must not consume the parent's mailbox or
        // dispatch the parent's traps after resetting caught dispositions.
        // A respawned `rubash -c` background child is different: it owns its
        // own mailbox (`{pid}.alive` names the real process id), and GNU
        // runs a trap set INSIDE its subshell body inside that subshell —
        // execute_cmd.c:1670 execute_in_subshell resets only the INHERITED
        // dispositions, a `trap` in the body installs fresh ones
        // (builtins/trap.def), and the pending TERM dispatches at the next
        // execute_cmd.c:643 run_pending_traps before the body scope ends.
        if self.signal_trap_running
            || (self.shell_state.subshell_depth.get() > 0 && self.shell_pid == std::process::id())
        {
            return Ok(());
        }

        // Unix kernel-disposition reconcile (rubash#226): mirror GNU's
        // per-signal handler state before dispatching. trap.c trap_builtin
        // installs one handler per trapped signal (sig.c:830, sa_flags=0 --
        // no SA_RESTART); every other terminating signal stays SIG_DFL
        // (sig.c:315-316: initialize_terminating_signals is
        // interactive-only), so an untrapped signal kills the process at the
        // KERNEL, never through this queue. The boundary poll (and the trap
        // builtin's own mutation path) keeps the two in lockstep.
        #[cfg(unix)]
        crate::signals::reconcile_kernel_trap_dispositions(&self.shell_state.env_vars);

        // rubash#1654: deliveries a flat subshell addressed to the
        // shell's own pid were queued for THIS layer's adjudication
        // (kill.rs ANCESTOR_SIGNALS). They go first — in GNU the
        // addressed (parent) process acts on them while the subshell
        // is still its foreground job, ahead of anything that arrived
        // later — and the stale-handler check does not apply: they
        // were never routed through this layer's kernel dispositions,
        // so the CURRENT (restored top-level) trap table below is
        // their only judge (trapped -> run, ignored -> drop,
        // untrapped -> the 128+sig death).
        let signals = crate::signals::take_pending_signals(std::process::id())?;
        // #682: with_capacity(4) heap-allocated at every command boundary
        // even when no delivery is pending (the common case); Vec::new()
        // defers the allocation to the first push — identical growth
        // semantics, one malloc/free per command removed from the floor.
        // The third element is the ancestor entry's sender-status
        // snapshot (rubash#2352; kernel-lane entries carry None).
        let mut queue: Vec<(i32, bool, Option<i32>)> = Vec::new();
        #[cfg(unix)]
        queue.extend(
            crate::signals::take_ancestor_signals()
                .into_iter()
                .map(|(signal, sender_status)| (signal, false, Some(sender_status))),
        );
        queue.extend(signals.into_iter().map(|signal| (signal, true, None)));
        for (signal, stale_check, sender_status) in queue {
            // Stale registry flag from a disposition flip (trap cleared while
            // a delivery raced): a signal the kernel no longer routes here
            // cannot be a legitimate pending trap.
            #[cfg(unix)]
            if stale_check && !crate::signals::kernel_handler_installed(signal) {
                continue;
            }
            let Some(signal_name) = signal_trap_name(signal) else {
                continue;
            };
            let action =
                crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, &signal_name);
            let Some(action) = action else {
                // Bash's default disposition for SIGCHLD is to ignore it.
                // Child completion/reaping notifications must not turn into
                // a synthetic 128+SIGCHLD shell exit when no CHLD trap is
                // installed (busybox ash `reap*.tests`). SIGCHLD follows
                // the TARGET numbering: 17 on Linux, 20 on Darwin/BSD
                // (crate::signals::SIGCHLD_NUMBER resolves libc on
                // unix; non-unix keeps the mailbox wire-format 17).
                if signal == crate::signals::SIGCHLD_NUMBER {
                    continue;
                }
                // sig.c:333 (initialize_shell_signals): every shell sets
                // SIGQUIT to SIG_IGN for itself before the interactive-only
                // SIGINT/SIGTERM installs, so an untrapped QUIT delivery is
                // dropped, never a 128+SIGQUIT shell exit. Only a user trap
                // overrides the ignore, and `trap - QUIT` returns to it
                // (trap.c marks SIGQUIT SIG_SPECIAL for that reset).
                if signal == crate::signals::SIGQUIT_NUMBER {
                    continue;
                }
                // jobs.c:4949-4957: an interactive shell ignores the
                // stop class for itself (rubash#3467, see
                // interactive_shell_ignores_stop_signal).
                if self.interactive_shell_ignores_stop_signal(signal) {
                    continue;
                }
                // rubash#2233/#2346: an untrapped terminating signal
                // GNU catches (an EXIT trap is armed, or an interactive
                // SIGHUP) is a termsig death (sig.c:590
                // termsig_handler): the session does NOT survive as
                // the discard classification below would have it, and
                // the finish funnel owes the EXIT trap (and, for an
                // interactive hangup, the jobs' hangup) before the
                // shell dies BY the signal. The helper records the
                // mark and the exit status; unwind exit-class.
                if self.note_untrapped_termsig(signal) {
                    // rubash#2352: for an ancestor-lane delivery the
                    // trap's entry status is the entry's sender
                    // snapshot, not this layer's exit_code — the
                    // carrier construct already committed its own
                    // status here, but GNU's addressed shell was
                    // still waiting for it, so its last_command_
                    // exit_value is the pre-carrier one (trap.c:1036;
                    // the wait is preempted, never completed).
                    if let Some(sender_status) = sender_status {
                        self.termsig_death_trap_status = Some(sender_status);
                    }
                    // rubash#2236: record the death so an in-process
                    // child's exit boundary can queue the parent's
                    // job-death notice for it (a real child's wait(2)
                    // status carries the same fact).
                    crate::signals::note_adjudicated_signal_death(signal);
                    return Err(ExecuteError::ExitCode(128 + signal));
                }
                // rubash#2353: a routed (ancestor-lane) delivery in
                // the complementary cell — no EXIT trap caught it
                // above, non-interactive — is a SIG_DFL death GNU
                // never runs a handler for (sig.c:230-236), enacted
                // here by arming the same termsig mark. Kernel-lane
                // entries keep the plain path below: their stale
                // check already proved a handler story this lane
                // never has, and a contained child's routed entries
                // are excluded inside the helper (its death is the
                // simulated plain path below, rubash#2236).
                if !stale_check && self.note_routed_untrapped_termsig(signal) {
                    crate::signals::note_adjudicated_signal_death(signal);
                    return Err(ExecuteError::ExitCode(128 + signal));
                }
                // rubash#2353 (SIGINT cell): a routed SIGINT the
                // verdicts above did not take is absorbed. GNU's
                // script shell waiting on the carrier — this lane's
                // only posture, since the entry surfaces after the
                // carrier completed — records an untrapped SIGINT
                // and otherwise ignores it (jobs.c:2908
                // wait_sigint_handler); it dies of SIGINT only when
                // the foreground job itself died of it (jobs.c:4384,
                // 4410), which a completed carrier did not. Drop the
                // entry: the carrier's status stands and the script
                // continues. A contained child's entries keep the
                // plain path (its simulated death is adjudicated
                // below), as do interactive shells (DISCARD, #1662).
                #[cfg(unix)]
                if !stale_check
                    && signal == libc::SIGINT as i32
                    && !self.invocation_interactive()
                    && !crate::signals::direct_child_route_active()
                {
                    continue;
                }
                self.exit_code = 128 + signal;
                // rubash#2236: record the death so an in-process
                // child's exit boundary can queue the parent's
                // job-death notice for it (a real child's wait(2)
                // status carries the same fact).
                crate::signals::note_adjudicated_signal_death(signal);
                // rubash#1662: in an interactive shell this abort is a
                // DISCARD-class unwind (GNU: the interrupted command
                // ends with 128+sig and the reader prompts again), not
                // an exit — mark it so run_source_impl does not record
                // an exit jump for the unit. Non-interactive shells keep
                // the exit classification (the delivery is how a script
                // shell dies at 128+sig, running any EXIT trap).
                if self.invocation_interactive() {
                    self.signal_discard_pending = true;
                }
                return Err(ExecuteError::ExitCode(128 + signal));
            };
            if action.is_empty() {
                continue;
            }

            let saved_exit = self.exit_code;
            self.exit_code = saved_exit;
            self.signal_trap_running = true;
            let old_signal_status = self.shell_state.env_vars.insert(
                "__RUBASH_SIGNAL_TRAP_STATUS".to_string(),
                saved_exit.to_string(),
            );
            // The pre-trap status override for a bare "return" applies only
            // to the return that terminates the trap action itself (posix
            // interp 1602). A "return" in a function CALLED by the action
            // uses the current $?, so record the action's entry
            // function_depth for the return builtin to compare.
            let old_signal_depth = self.shell_state.env_vars.insert(
                "__RUBASH_SIGNAL_TRAP_DEPTH".to_string(),
                self.shell_state.function_depth.to_string(),
            );
            // GNU trap.c _run_trap_internal:373-385 binds BASH_TRAPSIG to the
            // signal number of the trap being executed for the duration of
            // the action, restoring the previous value afterwards
            // (save_bash_trapsig/set_bash_trapsig/restore_bash_trapsig).
            let old_bash_trapsig = self.shell_state.env_vars.get("BASH_TRAPSIG").cloned();
            self.shell_state
                .env_vars
                .insert("BASH_TRAPSIG".to_string(), signal.to_string());
            // BASH_TRAPSIG is bound unexported (bind_var_to_int attrs 0), but
            // command substitutions run as child processes that only receive
            // exported variables, so the trap action's $(kill -l
            // $BASH_TRAPSIG) would otherwise see nothing. Export it for the
            // duration of the action; this is invisible to the script.
            let bash_trapsig_was_exported =
                marked_env_names(&self.shell_state.env_vars, EXPORTED_VARS)
                    .iter()
                    .any(|name| name == "BASH_TRAPSIG");
            if !bash_trapsig_was_exported {
                mark_env_name(
                    &mut self.shell_state.env_vars,
                    EXPORTED_VARS,
                    "BASH_TRAPSIG",
                );
            }
            // GNU trap.c:496 runs the action through parse_and_execute
            // with the input name "trap" ("interrupt trap" for SIGINT):
            // parser_error's prolog becomes `<script>: trap: line N:`.
            // Mirror the __RUBASH_EVAL_CONTEXT marker for the duration
            // of the action.
            let old_trap_context = self.shell_state.env_vars.insert(
                "__RUBASH_TRAP_CONTEXT".to_string(),
                if signal == 2 {
                    "interrupt trap".to_string()
                } else {
                    "trap".to_string()
                },
            );
            // rubash#2828: bounded content-keyed parse cache — a signal
            // trap fires the same action text on every delivery, so the
            // AST is reused until the text or a parser-affecting input
            // (alias table, expand_aliases, posix, extglob gate) changes.
            let (posix_mode, extglob_gate, aliases_enabled, alias_generation) =
                self.runtime_parse_state();
            let cache_key = RuntimeParseCacheKey::trap(
                &action,
                0,
                posix_mode,
                extglob_gate,
                aliases_enabled,
                alias_generation,
            );
            let mut ast = match self.runtime_parse_lookup(&cache_key) {
                Some(ast) => ast,
                None => {
                    let tokens = crate::lexer::tokenize(&action);
                    // rubash#3328: thread the action as the diagnostic source
                    // (same shape as the EXIT-trap site): GNU trap.c:496 runs
                    // the action through parse_and_execute, so the echo line
                    // is the action's own line verbatim.
                    let ast = crate::parser::parse_with_options(
                        &tokens,
                        crate::parser::ParseLoopOptions {
                            source_text: Some(action.as_str().into()),
                            ..Default::default()
                        },
                    );
                    self.runtime_parse_store(cache_key, &ast);
                    ast
                }
            };
            // rubash#3641: an unclosed matched pair the lexer folded into
            // word text leaves this re-parse marker-free — run only the
            // complete prefix GNU's parse_and_execute loop would have
            // executed, then report the failed unit's EOF diagnostic.
            let mut trap_eof_diag = None;
            if let Some((prefix, close, report_line, word_pair)) =
                trap_action_unclosed_eof(&action, &ast.commands, 1)
            {
                let tokens = crate::lexer::tokenize(&prefix);
                ast = crate::parser::parse_with_options(
                    &tokens,
                    crate::parser::ParseLoopOptions {
                        source_text: Some(prefix.as_str().into()),
                        ..Default::default()
                    },
                );
                trap_eof_diag = Some((close, report_line, word_pair));
            }
            // trap.c:496 runs the action through parse_and_execute: the
            // xtrace indirection level rises by one for the action.
            // rubash#3320: GNU trap.c:496 runs the signal trap action
            // through parse_and_execute.
            crate::script_driver::echo_verbose_input_lines(self, &action);
            let mut result = self.with_xtrace_indirection(|executor| executor.execute_ast(&ast));
            finish_trap_action_eof(self, trap_eof_diag, &mut result);
            match old_trap_context {
                Some(value) => {
                    self.shell_state
                        .env_vars
                        .insert("__RUBASH_TRAP_CONTEXT".to_string(), value);
                }
                None => {
                    self.shell_state.env_vars.remove("__RUBASH_TRAP_CONTEXT");
                }
            }
            if !bash_trapsig_was_exported {
                unmark_env_name(
                    &mut self.shell_state.env_vars,
                    EXPORTED_VARS,
                    "BASH_TRAPSIG",
                );
            }
            match old_bash_trapsig {
                Some(value) => {
                    self.shell_state
                        .env_vars
                        .insert("BASH_TRAPSIG".to_string(), value);
                }
                None => {
                    self.shell_state.env_vars.remove("BASH_TRAPSIG");
                }
            }
            match old_signal_depth {
                Some(value) => {
                    self.shell_state
                        .env_vars
                        .insert("__RUBASH_SIGNAL_TRAP_DEPTH".to_string(), value);
                }
                None => {
                    self.shell_state
                        .env_vars
                        .remove("__RUBASH_SIGNAL_TRAP_DEPTH");
                }
            }
            match old_signal_status {
                Some(value) => {
                    self.shell_state
                        .env_vars
                        .insert("__RUBASH_SIGNAL_TRAP_STATUS".to_string(), value);
                }
                None => {
                    self.shell_state
                        .env_vars
                        .remove("__RUBASH_SIGNAL_TRAP_STATUS");
                }
            }
            self.signal_trap_running = false;
            // GNU trap.c:496 (parse_and_execute inside _run_trap_internal)
            // contains a syntax error in the action: the diagnostic
            // stands, the action yields its failure, and the shell goes
            // on with the pre-trap $? — the parse error must not unwind
            // the whole script the way a top-level syntax error does
            // (rubash#1351). Consume the flag either way so it cannot
            // leak into the script driver; a parse error that already
            // exit_shell(2)ed under live errexit (parser_error_errexited)
            // is a real shell exit and keeps propagating.
            let parse_error_raised = self.take_parse_error();
            let parser_error_errexited = self.parser_error_errexited.take();
            match result {
                Err(ExecuteError::ExitCode(2)) if parse_error_raised && !parser_error_errexited => {
                    self.take_exit_jump_pending();
                    self.exit_code = saved_exit;
                }
                Ok(()) => self.exit_code = saved_exit,
                Err(error @ ExecuteError::Return(_)) => return Err(error),
                // GAP-1: a parse error that exit_shell(2)ed under
                // live errexit (error.c:324-326) is an errexit-class
                // exit — propagate it with the errexit mark, like
                // the eval containment's propagation.
                Err(ExecuteError::ExitCode(code)) if parser_error_errexited => {
                    return Err(self.errexit_exit(code));
                }
                Err(error @ ExecuteError::ExitCode(_)) => return Err(error),
                Err(error) => return Err(error),
            }
        }

        // WP-3 (design 4.4; WP-1 gaps G-05/G-10; 150-c REPORT
        // section 5, note 5): the asynchronous stop is serviced
        // here — after any signal trap for it has been dispatched
        // above — at the boundary poll. While a trap action runs,
        // servicing waits: the poll's later arrivals (after the
        // action completes) synchronize on the same point.
        if !self.debug_trap_running && !self.return_trap_running && !self.error_trap_running {
            self.debugger_service_async_stop()?;
        }
        Ok(())
    }

    /// The Windows-mailbox port of GNU's "record the signal while blocked"
    /// step: trap.c:545-627 trap_handler only calls set_trap_state
    /// (trap.c:537-543, `pending_traps[sig]++`) when a caught signal arrives
    /// while the shell is blocked inside a command; the ACTION itself is
    /// deferred to the next command boundary (execute_cmd.c:643
    /// run_pending_traps — bash manual, SIGNALS: "If bash is waiting for a
    /// command to complete and receives a signal for which a trap has been
    /// set, the trap will not be executed until the command completes"). An
    /// untrapped terminating signal has no handler at all in GNU: SIG_DFL
    /// kills the shell immediately, even mid-wait_for.
    ///
    /// Called from the sleep fast path and the foreground external wait.
    /// Trapped deliveries are re-queued into the in-process queue (which the
    /// boundary poll drains unconditionally), ignored ones are dropped (the
    /// boundary would skip them anyway, trap_exec run_pending_signal_traps
    /// `action.is_empty()`), and an untrapped terminating delivery ends the
    /// shell now with 128+sig — the SIG_DFL equivalent. The subshell guard
    /// mirrors run_pending_signal_traps above: a flat subshell sharing this
    /// process must leave the shared mailbox alone, while a respawned
    /// background child observes its own mailbox even inside its subshell
    /// body.
    pub(crate) fn observe_signals_while_blocked(&mut self) -> Result<(), ExecuteError> {
        self.observe_signals_while_blocked_ex(None)
    }

    /// rubash#2729: the GNU wait_for recording model — while the shell
    /// waits for a foreground job with no job control, its
    /// wait_sigint_handler (jobs.c:2908) only RECORDS a shell-side
    /// SIGINT (wait_sigint_received); trapped or not, the delivery is
    /// never dispatched mid-wait. The wait's tail adjudicates it by
    /// the job's outcome (jobs.c:4157-4163 child_caught_sigint, the
    /// 4410ff cleanup's maybe_call_trap_handler / termsig_handler
    /// re-raise). `sigint_received` swallows every queued SIGINT into
    /// the flag for that tail classification.
    #[cfg(unix)]
    pub(crate) fn observe_signals_while_blocked_recording_sigint(
        &mut self,
        sigint_received: &mut bool,
    ) -> Result<(), ExecuteError> {
        self.observe_signals_while_blocked_ex(Some(sigint_received))
    }

    fn observe_signals_while_blocked_ex(
        &mut self,
        #[cfg_attr(not(unix), allow(unused_mut, unused_variables))] mut record_sigint: Option<
            &mut bool,
        >,
    ) -> Result<(), ExecuteError> {
        // rubash#3401: the command-substitution conduit is exempt from
        // the flat-layer guard below — a clone whose drain permit is
        // set drains the shared mailbox only to hand a parent-death
        // delivery back (see observe_signals_comsub_conduit), never to
        // dispatch a trap.
        if self.signal_trap_running
            || (!self.comsub_drain_permit.get()
                && self.shell_state.subshell_depth.get() > 0
                && self.shell_pid == std::process::id())
        {
            return Ok(());
        }
        #[cfg(unix)]
        if self.comsub_drain_permit.get() {
            return self.observe_signals_comsub_conduit();
        }
        let signals =
            crate::signals::take_pending_signals_now(std::process::id()).unwrap_or_default();
        if signals.is_empty() {
            return Ok(());
        }
        let mut trapped = Vec::new();
        for &signal in &signals {
            // rubash#2729: inside a recording foreground wait every
            // queued SIGINT — trapped or untrapped — is the delivery
            // GNU's wait_sigint_handler records; its dispatch is the
            // wait tail's, by the child's outcome.
            #[cfg(unix)]
            if signal == libc::SIGINT as i32 {
                if let Some(sink) = record_sigint.as_deref_mut() {
                    *sink = true;
                    continue;
                }
            }
            // Stale registry flag from a disposition flip: drop it (see
            // run_pending_signal_traps above).
            #[cfg(unix)]
            if !crate::signals::kernel_handler_installed(signal) {
                continue;
            }
            let Some(signal_name) = signal_trap_name(signal) else {
                continue;
            };
            let action =
                crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, &signal_name);
            match action {
                Some(action) if !action.is_empty() => trapped.push(signal),
                Some(_) => {}
                None if signal == crate::signals::SIGCHLD_NUMBER => {}
                // sig.c:333: every shell ignores SIGQUIT for itself; an
                // untrapped delivery while blocked is dropped, not fatal.
                None if signal == crate::signals::SIGQUIT_NUMBER => {}
                // jobs.c:4949-4957: an interactive shell ignores the
                // stop class for itself (rubash#3467).
                None if self.interactive_shell_ignores_stop_signal(signal) => {}
                None => {
                    // rubash#2233/#2346: an untrapped terminating
                    // signal GNU catches, delivered while blocked, is
                    // the termsig death, not the interactive discard
                    // the generic arm below records (see the boundary
                    // dispatch's untrapped branch).
                    if self.note_untrapped_termsig(signal) {
                        return Err(ExecuteError::ExitCode(128 + signal));
                    }
                    // Record $? before the unwind so an interactive host that
                    // only maps ExitCode(code) still reports 130 after Ctrl+C.
                    self.exit_code = 128 + signal;
                    // niubash#698: the same classification the other two
                    // mailbox drains make for this exact event — the
                    // boundary dispatch's untrapped branch above
                    // (run_pending_signal_traps) and the `wait` builtin's
                    // drain (job_builtins wait_pending_signal_status,
                    // rubash#1825): in an interactive session an untrapped
                    // delivery is a DISCARD-class unwind (GNU jobs.c:3315
                    // ADDINTERRUPT throws the interrupted wait to the
                    // top-level reader; the session survives with
                    // $?=128+sig), not a jump_to_top_level exit. This
                    // mid-wait drain is the ONLY consumer on the paths
                    // where no kernel delivery adjudicates first — the
                    // Windows foreground/pipeline waits (#2020) and the
                    // non-unix builtin sleep — so without the mark the
                    // source driver read the bare ExitCode as an exit
                    // jump and an interactive niu died at rc=130 on the
                    // first untrapped Ctrl+C of a foreground command.
                    // The test reads the executor's session flag (the
                    // host-declared interactive state every sibling
                    // classification reads), never the process env.
                    // Non-interactive sessions set nothing and keep the
                    // exit classification byte-identically.
                    if self.invocation_interactive() {
                        self.signal_discard_pending = true;
                    }
                    // rubash#2236: same death record as the boundary
                    // dispatch — a blocked wait inside an in-process
                    // child adjudicates the child's death too.
                    crate::signals::note_adjudicated_signal_death(signal);
                    return Err(ExecuteError::ExitCode(128 + signal));
                }
            }
        }
        crate::signals::requeue_pending_signals(trapped);
        Ok(())
    }

    /// rubash#3401 (face 1): the parent-side death verdict for a
    /// command-substitution conduit — `termsig_death_armed` evaluated
    /// against the snapshot the clone took at build time (the clone's
    /// own trap table was reset for the subshell child, so its own
    /// `termsig_death_armed` can never fire). Mirrors that helper
    /// exactly: EXIT-armed plus `exit_reroutes`, or an interactive
    /// SIGHUP; an interactive SIGINT is never armed. EXIT-armed has
    /// TWO sources: the clone's snapshot Cell AND the live trap table.
    /// The Cell is the clone's only source, but on the parent executor
    /// it is always false — initialised false, only ever set when a
    /// clone is built — so the fast path (which runs on the parent)
    /// must also consult the live table, exactly like
    /// `termsig_death_armed`. Without the live read the verdict never
    /// returns death on the fast path and the wait rides out the whole
    /// child (pin term-comsub died at 5.05s on head ddd41e5c).
    #[cfg(unix)]
    fn comsub_parent_termsig_armed(&self, signal: i32) -> bool {
        if self.invocation_interactive() && signal == libc::SIGINT as i32 {
            return false;
        }
        if self.invocation_interactive() && signal == libc::SIGHUP as i32 {
            return true;
        }
        let exit_armed = self.comsub_parent_exit_armed.get()
            || crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, "EXIT").is_some();
        exit_armed && crate::signals::exit_reroutes(signal)
    }

    /// rubash#3401: the shared termsig classifier for `&self` waits
    /// (the comsub conduit and the external-command fast path). Drains
    /// the mailbox once and sorts each delivery like the normal drain —
    /// trapped ones re-queued, ignored / SIGCHLD / SIGQUIT dropped —
    /// except an untrapped terminating delivery whose parent-side
    /// verdict is death, which is returned raw for the caller to act
    /// on (the caller re-queues it itself after killing its child, so
    /// the parent's next boundary poll adjudicates it — EXIT trap
    /// first, then death by the signal — before the next command
    /// runs). `&self` only: the mailbox is process-global free fns
    /// and the trap table is read through `&self`, so no `&mut`
    /// receiver is needed — the fast path runs in `&self` expansion
    /// contexts that cannot lend one
    /// (expand_command_substitution_inner is `&self`).
    #[cfg(unix)]
    pub(in crate::executor) fn pending_termsig_verdict(&self) -> Option<i32> {
        let signals =
            crate::signals::take_pending_signals_now(std::process::id()).unwrap_or_default();
        if signals.is_empty() {
            return None;
        }
        let mut trapped = Vec::new();
        let mut death = None;
        for &signal in &signals {
            if death.is_some() {
                // A death verdict is already taken: preserve the rest
                // for the next boundary poll rather than dropping them.
                trapped.push(signal);
                continue;
            }
            if !crate::signals::kernel_handler_installed(signal) {
                continue;
            }
            let Some(signal_name) = signal_trap_name(signal) else {
                continue;
            };
            let action =
                crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, &signal_name);
            match action {
                Some(action) if !action.is_empty() => trapped.push(signal),
                Some(_) => {}
                None if signal == crate::signals::SIGCHLD_NUMBER => {}
                // sig.c:333: every shell ignores SIGQUIT for itself; an
                // untrapped delivery while blocked is dropped, not fatal.
                None if signal == crate::signals::SIGQUIT_NUMBER => {}
                None => {
                    if self.comsub_parent_termsig_armed(signal) {
                        death = Some(signal);
                    } else {
                        trapped.push(signal);
                    }
                }
            }
        }
        crate::signals::requeue_pending_signals(trapped);
        death
    }

    /// rubash#3401 (face 1): the command-substitution conduit drain.
    /// A comsub clone shares this process, so GNU's model — the parent
    /// waiting on its forked child observes the termsig in `wait_for`
    /// (jobs.c:3064 CHECK_TERMSIG) and dies — has no direct analogue:
    /// the clone IS the parent's wait. The clone therefore acts as a
    /// conduit, not a judge: it drains the shared mailbox (which the
    /// flat-layer guard otherwise forbids it to touch) and sorts each
    /// delivery exactly like the normal drain — trapped ones re-queued
    /// for the parent's boundary poll, ignored / SIGCHLD / SIGQUIT
    /// dropped — except an untrapped terminating delivery whose
    /// parent-side verdict is death. That one is recorded raw in
    /// `comsub_termsig_pending` and aborts the clone's wait, so the
    /// teardown can hand the signal to the parent for adjudication
    /// against its own trap table. A delivery whose parent verdict is
    /// NOT death is re-queued and the clone keeps waiting: the parent
    /// adjudicates it at its boundary after the substitution completes,
    /// exactly as on the base tree. A death already recorded aborts
    /// the next wait at once, so a doomed clone's body never runs past
    /// its verdict into a further long wait.
    #[cfg(unix)]
    fn observe_signals_comsub_conduit(&mut self) -> Result<(), ExecuteError> {
        if let Some(sig) = self.comsub_termsig_pending.get() {
            return Err(ExecuteError::ExitCode(128 + sig));
        }
        // The shared classifier already re-queued the trapped batch
        // (an earlier form of this drain returned here without doing
        // so, dropping them); the death signal itself is recorded raw
        // — the teardown re-queues it for the parent's boundary poll.
        if let Some(sig) = self.pending_termsig_verdict() {
            self.comsub_termsig_pending.set(Some(sig));
            return Err(ExecuteError::ExitCode(128 + sig));
        }
        Ok(())
    }

    /// GNU `sleep N` is an external child process, so the waiting shell
    /// stays interruptible (jobs.c:3064 wait_for; a caught signal is
    /// recorded by trap.c:545 trap_handler and dispatched when the sleep
    /// completes, an untrapped one kills the shell via SIG_DFL). The
    /// in-process fast path emulates that by slicing the sleep and running
    /// observe_signals_while_blocked between slices.
    ///
    /// rubash#1034: the emulation has one gap a real child does not —
    /// a group-delivered terminating signal (^C) kills GNU's real
    /// sleep instantly, wait_for returns, and the shell's trap
    /// dispatches at once; the virtual child cannot die, so without a
    /// model the trap sits queued for the sleep's whole remainder.
    /// But the model must key on WHO the delivery could have killed:
    /// a kill(2) addressed to the shell alone (`kill -INT $$` from a
    /// background job) leaves GNU's real sleep untouched, and GNU
    /// defers the trap until the sleep completes — the first port of
    /// this model aborted on ANY trapped terminating delivery and
    /// fired the trap immediately there too, the mirror-image bug.
    /// The observable boundary is the delivery's origin (siginfo
    /// si_code, recorded by the kernel backend's drain): a
    /// KERNEL-caused delivery is the terminal driver's group signal
    /// (^C/^\\), which a real foreground child in the group dies
    /// from — model the child as killed by it: dispatch the pending
    /// traps now and end the sleep, reporting the killing signal so
    /// the caller records 128+sig as the command's status, exactly
    /// like a reaped signal death. Kill(2)-caused deliveries (any
    /// sender process, including this shell's own kill builtin) keep
    /// GNU's defer-to-completion semantics untouched, as do
    /// non-terminating trapped signals (WINCH, CHLD...).
    ///
    /// rubash#2241 refines the kill(2) boundary: siginfo cannot say
    /// whether a kill(2) addressed this pid or this whole process
    /// group, but the SENDER's group membership can (see
    /// delivery_would_kill_virtual_child). bats' CTRL-C tests deliver
    /// `kill -INT -- -pgid` from a driver process outside the group;
    /// GNU's real sleep dies from that delivery and the trap runs at
    /// once, so the virtual child dies the same death. A sender
    /// inside the group is one of the shell's own jobs (`kill -INT
    /// $$`), whose addressing was the shell alone — deferral stands.
    /// rubash#2241: would a real foreground child have died from the
    /// latest kill(2) delivery of `signal`? The emulated sleep's
    /// virtual child shares the shell's process group exactly when
    /// job control is off (GNU jobs.c:2390 make_child groups the
    /// child only under job control; without it the child stays in
    /// the shell's group, and with it a delivery that reached the
    /// shell never reached the child's own group). A kill(2) arriving
    /// from a sender OUTSIDE the shell's process group was addressed
    /// to the shell alone or to its whole group; addressed to the
    /// group, GNU's real child dies from it and jobs.c:3064 wait_for
    /// dispatches the pending trap immediately. A sender INSIDE the
    /// group — one of the shell's own jobs running `kill -INT $$` —
    /// is rubash#1034's shape: the addressing was the shell alone and
    /// the child sleeps on, so the trap keeps deferring. An exited
    /// sender (getpgid fails) also defers: the #1034 sender exits
    /// right after sending, while a group-kill sender (bats' driver)
    /// is still alive, waiting on the group it killed. The one
    /// indistinguishable residue — an outside sender pid-addressing
    /// the shell alone — is accepted and modeled as a group delivery:
    /// no observable separates the two, and deferring there is the
    /// failure mode this issue is about.
    #[cfg(unix)]
    fn delivery_would_kill_virtual_child(&self, signal: i32) -> bool {
        if crate::builtins::set::shell_option_enabled(&self.shell_state.env_vars, "monitor") {
            return false;
        }
        let Some(sender) = crate::signals::last_delivery_sender_pid(signal) else {
            return false;
        };
        if sender == std::process::id() {
            return false;
        }
        let sender_pgid = unsafe { libc::getpgid(sender as libc::pid_t) };
        if sender_pgid <= 0 {
            return false;
        }
        let own_pgid = unsafe { libc::getpgid(0) };
        own_pgid > 0 && sender_pgid != own_pgid
    }

    pub(crate) fn sleep_interruptibly(
        &mut self,
        seconds: f64,
        command_text: &str,
    ) -> Result<Option<i32>, ExecuteError> {
        const SLICE: std::time::Duration = std::time::Duration::from_millis(50);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs_f64(seconds);
        // The command text feeds only the non-unix stop arm below
        // (the unix sleep is a real child since rubash#3488).
        #[cfg(unix)]
        let _ = command_text;
        // rubash#1250: the issue's `sleep 30` repro lands here (sleep is a
        // builtin), not in wait_external_child. An interactive shell with
        // untrapped SIGINT must survive Ctrl-C with rc=130 like GNU, which
        // reaps its signal-killed external sleep; SIG_DFL would kill this
        // process inside the slice sleep. The guard BLOCKS (not ignores)
        // so the arrival stays observable: poll_abort ends the sleep with
        // 128+SIGINT instead of running it to completion (rc=0).
        #[cfg(unix)]
        let _builtin_guard =
            super::external_inner::ForegroundBuiltinSigintGuard::hold_if_interactive_untrapped(
                self,
            );
        // rubash#3467: the emulation stands in for GNU's foreground
        // `sleep` child — the job a console ^Z addresses (see
        // foreground_stop_window for when the channel is live).
        #[cfg(not(unix))]
        let stop_window = self.foreground_stop_window();
        loop {
            // rubash#2810: the token poll inside the wait loop — one
            // relaxed load per 50ms slice, same cadence as the signal
            // checks below. This returns the dedicated unwind, NOT a
            // signal verdict: no trap fires, no 128+N is synthesized.
            if self.host_cancel_requested() {
                return Err(ExecuteError::HostCancelled);
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            std::thread::sleep((deadline - now).min(SLICE));
            // rubash#1250: the hold above routed untrapped SIGINT to the
            // mailbox for this wait. Consume it HERE (before observe drains
            // it as an exit-jump error): abort the virtual child with
            // 128+SIGINT like a reaped signal death, and keep the reader
            // going. take_sigint_abort is armed-gated so a TRAPPED SIGINT
            // still flows through observe and runs its action.
            #[cfg(unix)]
            if _builtin_guard.take_sigint_abort() {
                return Ok(Some(libc::SIGINT));
            }
            // The µs race (delivery lands between the take above and
            // observe's own take) surfaces as the untrapped error; fold it
            // into the same abort instead of an exit jump — but only for
            // a kernel-caused delivery (rubash#1640): a shell-only
            // kill(2) SIGINT leaves GNU's real child running, and the
            // interrupt observe just consumed is forgotten, so the
            // virtual child sleeps on to completion (rc=0).
            #[cfg(unix)]
            match self.observe_signals_while_blocked() {
                Err(ExecuteError::ExitCode(code)) if code == 128 + libc::SIGINT => {
                    if crate::signals::last_delivery_kernel_caused(libc::SIGINT) {
                        return Ok(Some(libc::SIGINT));
                    }
                    // The delivery is forgotten (see above), so the
                    // discard classification observe attached to its
                    // unwind is forgotten with it: the mark classifies
                    // the unwind it was set for, and a swallowed
                    // unwind must not leave it behind to misclassify a
                    // later genuine exit in the same unit (niubash#698).
                    self.take_signal_discard_pending();
                }
                other => other?,
            }
            #[cfg(not(unix))]
            self.observe_signals_while_blocked()?;
            // rubash#3467: the console ^Z reached the emulated child —
            // the stop waitchld's WUNTRACED report delivers
            // (jobs.c:4077). A stop that could not materialize leaves
            // the sleep running, the ^Z lost like a stop the terminal
            // never delivered.
            #[cfg(not(unix))]
            if stop_window
                .as_ref()
                .is_some_and(|window| window.take_request())
            {
                match self.windows_stop_virtual_sleep(command_text, deadline) {
                    VirtualSleepStop::Stopped => {
                        return Ok(Some(crate::signals::SIGTSTP_NUMBER));
                    }
                    VirtualSleepStop::Completed => return Ok(None),
                    VirtualSleepStop::NotMaterialized => {}
                }
            }
            // observe_signals_while_blocked re-queued any trapped
            // deliveries; take them back for the virtual-child check
            // and put back whatever does not abort the sleep.
            let pending =
                crate::signals::take_pending_signals_now(std::process::id()).unwrap_or_default();
            if pending.is_empty() {
                continue;
            }
            let abort = pending.iter().copied().find(|&signal| {
                #[cfg(unix)]
                {
                    // rubash#2344: a stop-class signal never KILLS a
                    // real foreground child (it stops it), so the death
                    // model below cannot fire for one — the delivery
                    // defers to the sleep's completion like any other
                    // trapped arrival. Before the stop class joined
                    // the managed set no such delivery could be pending
                    // here at all; the exclusion keeps that invariant.
                    !crate::signals::kernel_is_stop_class(signal)
                        && crate::signals::kernel_handler_installed(signal)
                        // Kernel-caused (terminal ^C): the real child
                        // dies, rubash#1034. Kill(2)-caused: the real
                        // child dies only when the delivery addressed
                        // the shared process group (rubash#2241).
                        && (crate::signals::last_delivery_kernel_caused(signal)
                            || self.delivery_would_kill_virtual_child(signal))
                        && signal_trap_name(signal).is_some_and(|name| {
                            crate::builtins::trap::get_trap_action(
                                &self.shell_state.env_vars,
                                &name,
                            )
                            .is_some_and(|action| !action.is_empty())
                        })
                }
                #[cfg(not(unix))]
                {
                    let _ = signal;
                    false
                }
            });
            crate::signals::requeue_pending_signals(pending);
            if let Some(signal) = abort {
                self.run_pending_signal_traps()?;
                return Ok(Some(signal));
            }
        }
    }

    /// rubash#3467 (Windows only): the Stopped carrier for the virtual
    /// sleep. The in-process emulation has no pid and no child handle,
    /// so there is nothing to suspend or park — the stop MATERIALIZES
    /// the carrier instead: spawn this binary as a real sleeper child
    /// (`rubash -c "sleep <remaining>"`, the same self re-exec the
    /// `&` respawn uses, resolved through the same exe chain), suspend
    /// it at once, and park it as the stopped job. Everything after
    /// that reuses the real-child machinery unchanged: fg resumes it
    /// (per-pid SIGCONT), bg resumes it in the background, `wait`
    /// waits on the parked handle, `kill %1` terminates it, and the
    /// sleeper exits 0 when its remainder runs out — so the resumed
    /// sleep completes with the status GNU reports for it. The spawn
    /// is lazy (only on ^Z): the common no-^Z path keeps the
    /// zero-spawn fast path. The child inherits the session PATH so
    /// its own `sleep` takes the fast path too; its stdio is null
    /// (a sleeper prints nothing).
    ///
    /// The caller turns [`VirtualSleepStop::Stopped`] into the 128+20
    /// status of the unix stopped wait; `Completed` means the
    /// remainder ran out before the suspend landed (the sleep
    /// completed, not stopped); `NotMaterialized` means no carrier
    /// could be built and the sleep goes on — never an unwind, which
    /// would read as an exit jump in an interactive session.
    #[cfg(not(unix))]
    fn windows_stop_virtual_sleep(
        &mut self,
        command: &str,
        deadline: std::time::Instant,
    ) -> VirtualSleepStop {
        use crate::signals::SIGTSTP_NUMBER;
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return VirtualSleepStop::Completed;
        }
        let exe = crate::executor::test_rubash_binary_from_env()
            .or_else(crate::executor::test_rubash_binary_from_current_exe)
            .or_else(|| std::env::current_exe().ok())
            .unwrap_or_else(|| "rubash".into());
        let mut sleeper = std::process::Command::new(exe);
        sleeper
            .arg("-c")
            .arg(format!("sleep {}", remaining.as_secs_f64()))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if let Some(path) = self.get_env("PATH") {
            sleeper.env("PATH", path);
        }
        let mut child = match crate::fault_injection::spawn_command(&mut sleeper) {
            Ok(child) => child,
            Err(_) => return VirtualSleepStop::NotMaterialized,
        };
        let pid = child.id();
        // Suspend promptly. A few retries: the thread snapshot can
        // race process creation under wine. A failed attempt changed
        // no thread (the Windows STOP path fails only then), so a
        // retry can never suspend a thread twice.
        let mut suspended = false;
        for _ in 0..3 {
            if crate::signals::send_signal(pid, SIGTSTP_NUMBER).is_ok() {
                suspended = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if !suspended {
            // The sleeper may have run out the remainder before the
            // suspend landed: a finished sleeper means the sleep
            // completed, not stopped.
            if let Ok(Some(_)) = child.try_wait() {
                return VirtualSleepStop::Completed;
            }
            let _ = child.kill();
            let _ = child.wait();
            return VirtualSleepStop::NotMaterialized;
        }
        // A stop is neither a death nor a list discard: the list
        // continues after it (GNU jobs.c:3243; see
        // windows_stop_fg_child).
        self.windows_mark_fg_stopped(pid, command, SIGTSTP_NUMBER);
        self.background_children
            .insert(pid, crate::fd::SpawnedChild::from(child));
        VirtualSleepStop::Stopped
    }

    /// Run the ERR trap after a command (or pipeline) completes with a
    /// non-zero status. GNU execute_cmd.c fires the error trap for every
    /// failing command that is not part of a &&/|| list, not inverted with
    /// the ! keyword, and not suppressed by errexit handling; functions
    /// inherit it only under "set -o errtrace" (trap.c error_trace_mode).
    pub(crate) fn maybe_run_error_trap(
        &mut self,
        command: &CommandNode,
    ) -> Result<(), ExecuteError> {
        self.maybe_run_error_trap_inner(command, None, None, false)
    }

    /// Run the ERR adjudication for a flat `f() ( list )` region boundary —
    /// the rubash#720 form 2 fire. GNU runs a user subshell's completion ERR
    /// check in the frame that waited for the fork, after wait_for
    /// (execute_cmd.c:769-778), keyed on the subshell command itself: the
    /// site checks user_subshell, was_error_trap, ignore_return, invert and
    /// the status — there is NO &&/|| exemption there (probe: `f() ( false
    /// && true ); f` fires). The forkless engine has no command node for
    /// the region, so `command_text` carries the region's print_cmd text —
    /// GNU's the_printed_command_except_trap is make_command_string of the
    /// subshell, fixed by the fork preamble (execute_cmd.c:703-710) — and
    /// `line` is the subshell's own close-paren line (execute_cmd.c:696
    /// SET_LINE_NUMBER(command->value.Subshell->line), the line the :769
    /// fire reports as $LINENO).
    pub(crate) fn maybe_run_error_trap_for_flat_region(
        &mut self,
        command: &CommandNode,
        command_text: String,
        line: Option<usize>,
    ) -> Result<(), ExecuteError> {
        self.maybe_run_error_trap_inner(command, Some(command_text), line, true)
    }

    fn maybe_run_error_trap_inner(
        &mut self,
        command: &CommandNode,
        command_text_override: Option<String>,
        line_override: Option<usize>,
        bypass_and_or_gate: bool,
    ) -> Result<(), ExecuteError> {
        // GNU trap.c run_error_trap (execute_cmd.c callers): the ERR trap
        // refuses to run while it is already in progress —
        // `signal_in_progress (ERROR_TRAP)` — so a failing command inside
        // the ERR action cannot recursively re-trigger it. Rubash's
        // error_trap_running flag mirrors SIG_INPROGRESS.
        if self.exit_code == 0
            || command.inverted
            || (command.and_or().is_some() && !bypass_and_or_gate)
            || self.suppress_errexit != 0
            || self.error_trap_running
            // rubash#2117: the dispatch-level special_builtin_failed
            // gate already fired this command's ERR trap (and the
            // trap's own commands rescued the POSIX exit by clearing
            // the flag, execute_cmd.c:4480) — GNU fires it once, in
            // execute_command_internal; a second fire here would
            // double the action's side effects.
            || self.err_trap_fired_at_dispatch.get()
            || self.host_internal_depth.get() > 0
            // rubash#439: a word/assignment expansion error (GNU subst.c
            // expand_wdesc_error -> exp_jump_to_top_level(DISCARD)) abandons
            // the command BEFORE it executes, and the DISCARD jump bypasses
            // the run_error_trap call sites in execute_cmd.c — so the trap
            // never fires for the expansion failure itself (`trap 'echo E'
            // ERR; x=${!bad}` must print only the diagnostic). A command
            // substitution failure (`x=$(false)`) is NOT this class: the
            // inner command ran and the assignment carries its status, so
            // the ERR trap still fires there.
            || self.command_expansion_failed.get()
        {
            return Ok(());
        }
        // No function-depth gate here (rubash#1163): GNU execute_cmd.c
        // execute_function (5284-5290) saves and CLEARS an inherited ERR
        // trap at function entry when errtrace is off and restores it at
        // exit — function_calls.rs mirrors that — so any ERR action
        // visible while function_depth > 0 was set inside a function and
        // must fire for that function's failing commands. The former
        // `function_depth > 0 && !errtrace` early return here suppressed
        // exactly those function-local traps, checking (in effect) only
        // the function's final status at depth 0.
        // rubash#1164: GNU adjudicates against was_error_trap sampled
        // before the failing command started (execute_cmd.c:914) — a trap
        // installed BY that command does not fire for it. The action string
        // itself is read live here, as GNU reads trap_list at fire time (a
        // trap replaced mid-command fires its NEW action at the enclosing
        // frame whose sample was armed).
        if self.err_trap_armed_sample.get() == Some(false) {
            return Ok(());
        }
        let Some(action) =
            crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, "ERR")
        else {
            return Ok(());
        };
        if action.is_empty() {
            return Ok(());
        }
        // DE-06 (design 9.3; PLAN row 12): every gate passed and
        // the action is about to run — a selected `err-trap`
        // filter reports the site and parks the session here,
        // before the action executes.
        self.debugger_note_exception_site(
            crate::debugger::ExceptionKind::ErrTrap,
            self.exit_code,
            None,
        )?;
        self.error_trap_running = true;
        let saved_exit = self.exit_code;
        // GNU trap.c:367 _run_trap_internal saves last_command_exit_value in
        // trap_saved_exit_value before running the action (the failing
        // command's status here); trap.c:383 records funcnest + sourcenest
        // as trap_return_context. A bare `exit` inside the action resolves
        // to the saved value (builtins/common.c get_exitstat, POSIX interp
        // 1602) — commands inside the action cannot change it.
        let prev_saved_exit = std::mem::replace(&mut self.trap_saved_exit_value, Some(saved_exit));
        let prev_saved_context = std::mem::replace(
            &mut self.trap_saved_exit_context,
            self.shell_state.function_depth + self.source_nest_depth,
        );
        let saved_trap_command = self.shell_state.debug_trap_command.borrow().clone();
        // GNU get_bash_command (variables.c:1558) reads
        // the_printed_command_except_trap — the last command printed
        // while no trap was in progress — not necessarily the node that
        // failed: a failing function call reports the function body's
        // last inner command (cond-error1.sub: `func` at line 28 reports
        // `[[ -z nonempty ]]`), and a failing pipeline reports its last
        // stage (`true | false` reports `false`). The flat-region caller
        // overrides with the region's own `( list )` text: GNU's
        // except_trap at the :769 wait still holds make_command_string of
        // the subshell from the fork preamble, not the body's last command.
        *self.shell_state.debug_trap_command.borrow_mut() = command_text_override
            .or_else(|| {
                self.shell_state
                    .env_vars
                    .get("__RUBASH_LAST_COMMAND")
                    .or_else(|| self.shell_state.env_vars.get("__RUBASH_CURRENT_COMMAND"))
                    .cloned()
            })
            .or_else(|| {
                Some(crate::executor::command_text::bash_command_source_text(
                    command,
                ))
            });
        // GNU executes the ERR trap action with LINENO bound to the failed
        // command's line (trap3.sub: `false | false | false` on line 8 makes
        // the ERR action's $LINENO print 8). The action AST re-parses with
        // position-1 lines, which set_current_line would otherwise clobber
        // the tracking value with — pin the action's node lines instead, the
        // way run_debug_trap does. The flat-region caller pins the subshell's
        // close-paren line (execute_cmd.c:696, honored by the :769 fire).
        // GNU binds `line_number_for_err_trap` here (execute_cmd.c:873):
        // for a leaf command it IS command.line (the leaf stamped it), but
        // a compound's own redirect failure reports the PREVIOUS leaf's
        // line — `{ :; } </bad` after `echo x` names echo's line, and a
        // failing compound inside a function names the call line
        // (rubash#3553).
        let failed_line = line_override
            .or_else(|| self.err_trap_line.get())
            .or(command.line);
        let action = self.comsub_body_alias_splice(&action);
        // rubash#3327: GNU _run_trap_internal (trap.c:1196-1198) does NOT
        // set SEVAL_RESETLINE for the ERR trap — the action parses at the
        // failed command's line, so a syntax error reports that line, not
        // action-relative line 1. Tokenize at the failed line (the
        // post-parse rebase the old code did here is subsumed: the
        // tokens already carry the right lines). Mirror the EXIT
        // runner's __RUBASH_TRAP_CONTEXT marker with the error trap's
        // own name for the duration of the re-parse and execution
        // (trap.c:1324 passes "error trap").
        let old_trap_context = self.shell_state.env_vars.insert(
            "__RUBASH_TRAP_CONTEXT".to_string(),
            "error trap".to_string(),
        );
        // rubash#2828: bounded content-keyed parse cache — the failed
        // command's line anchors the parse (source_line_offset), so it
        // is part of the key like the RETURN runner's call line.
        let (posix_mode, extglob_gate, aliases_enabled, alias_generation) =
            self.runtime_parse_state();
        let cache_key = RuntimeParseCacheKey::trap(
            &action,
            failed_line.unwrap_or(1).saturating_sub(1),
            posix_mode,
            extglob_gate,
            aliases_enabled,
            alias_generation,
        );
        let mut ast = match self.runtime_parse_lookup(&cache_key) {
            Some(ast) => ast,
            None => {
                let tokens = crate::lexer::tokenize_with_initial_posix_and_line(
                    &action,
                    false,
                    failed_line.unwrap_or(1),
                );
                // rubash#3328: thread the spliced action as the diagnostic
                // source (same shape as the EXIT-trap site): the bare parse()
                // re-serialized the echo line.
                let ast = crate::parser::parse_with_options(
                    &tokens,
                    crate::parser::ParseLoopOptions {
                        source_text: Some(action.as_str().into()),
                        // Same start_line-anchored contract as the RETURN runner:
                        // the physical EOF line is source_line_offset + the
                        // action's newline count + 1, so the offset must be
                        // failed_line - 1 for GNU's `line N+1` EOF diagnostic.
                        source_line_offset: failed_line.unwrap_or(1).saturating_sub(1),
                        ..Default::default()
                    },
                );
                self.runtime_parse_store(cache_key, &ast);
                ast
            }
        };
        // rubash#3641: an unclosed matched pair the lexer folded into
        // word text leaves this re-parse marker-free — run only the
        // complete prefix GNU's parse_and_execute loop would have
        // executed, then report the failed unit's EOF diagnostic.
        let mut trap_eof_diag = None;
        if let Some((prefix, close, report_line, word_pair)) =
            trap_action_unclosed_eof(&action, &ast.commands, failed_line.unwrap_or(1))
        {
            let tokens = crate::lexer::tokenize_with_initial_posix_and_line(
                &prefix,
                false,
                failed_line.unwrap_or(1),
            );
            ast = crate::parser::parse_with_options(
                &tokens,
                crate::parser::ParseLoopOptions {
                    source_text: Some(prefix.as_str().into()),
                    source_line_offset: failed_line.unwrap_or(1).saturating_sub(1),
                    ..Default::default()
                },
            );
            trap_eof_diag = Some((close, report_line, word_pair));
        }
        let saved_alias_streamed = self.mark_alias_streamed();
        // rubash#3320: GNU trap.c:1324,1200 runs the ERR trap action
        // through _run_trap_internal -> parse_and_execute.
        crate::script_driver::echo_verbose_input_lines(self, &action);
        let mut result = self.with_xtrace_indirection(|executor| executor.execute_ast(&ast));
        finish_trap_action_eof(self, trap_eof_diag, &mut result);
        self.resume_alias_streamed(saved_alias_streamed);
        *self.shell_state.debug_trap_command.borrow_mut() = saved_trap_command;
        match old_trap_context {
            Some(value) => {
                self.shell_state
                    .env_vars
                    .insert("__RUBASH_TRAP_CONTEXT".to_string(), value);
            }
            None => {
                self.shell_state.env_vars.remove("__RUBASH_TRAP_CONTEXT");
            }
        }
        self.error_trap_running = false;
        self.trap_saved_exit_value = prev_saved_exit;
        self.trap_saved_exit_context = prev_saved_context;
        // GNU builtins/exit.def (exit_or_logout): an `exit` inside ANY trap
        // action unwinds to the top level immediately (the EXITBLTIN jump) —
        // the unwind passes THROUGH run_error_trap, and the shell
        // terminates with that status instead of returning to the
        // interrupted flow (execute_cmd.c:5537 honors the jump by ending
        // execution with last_command_exit_value; eval.c reader_loop ends
        // the run). The discarded execute_ast result used to swallow that
        // unwind, so `trap 'echo ETRAP; exit 42' ERR; false; echo never`
        // printed ETRAP + never and exited 0; GNU prints ETRAP and exits 42
        // (rubash#524). A bare `exit` exits with the trap-time $?, which
        // GNU resolves from trap_saved_exit_value (builtins/common.c
        // get_exitstat; probe: GNU exits 1). Only the exit unwind
        // propagates — other action-level states keep the historical
        // swallow here.
        let exit_unwind = matches!(result, Err(ExecuteError::ExitCode(_)));
        // rubash#1164: a `return` inside the ERR action targets the frame
        // the trap fired in (GNU runs the action in the interrupted
        // function's context, so return_catch is live): when the trap
        // fired while a function or sourced script was on the stack
        // (trap_return_context > 0), the Return unwind must reach that
        // frame instead of being swallowed — the function's remaining
        // body is skipped and it returns the action's status. At the top
        // level the return builtin itself errors and produces no unwind,
        // so a stray Return here keeps the historical swallow.
        let return_unwind = matches!(result, Err(ExecuteError::Return(_)))
            && (self.shell_state.function_depth + self.source_nest_depth) > 0;
        // rubash#1405: `break`/`continue` in the ERR trap action must
        // propagate to the enclosing loop (GNU honors it). The trap runs
        // in the loop's context, so the Break/Continue unwind must reach
        // the loop frame instead of being swallowed.
        let loop_unwind = matches!(
            result,
            Err(ExecuteError::Break(_)) | Err(ExecuteError::Continue(_))
        );
        self.exit_code = saved_exit;
        // rubash#3327: a parse failure of the action is contained, like
        // the EXIT runner's — its diagnostics stand, the failing
        // command's status is not replaced, and the script continues.
        // The parse-error arm precedes the unwind arms (same order as
        // the EXIT runner's match): GNU never executes an action that
        // failed to parse, so no unwind from it is live. A parse error
        // that exit_shell(2)ed under live errexit keeps propagating,
        // marked (parser_error_errexited).
        let parse_error_raised = self.take_parse_error();
        let parser_error_errexited = self.parser_error_errexited.take();
        if parse_error_raised && !parser_error_errexited {
            return Ok(());
        }
        if exit_unwind || return_unwind || loop_unwind {
            // For Break/Continue from the trap, preserve the failing
            // command's status (saved_exit) as the loop's exit status.
            // The loop's Break handler uses break_failure_status if set.
            if loop_unwind {
                self.break_failure_status.set(Some(saved_exit));
            }
            return result;
        }
        Ok(())
    }

    /// Run the SIGCHLD trap once for one reaped child. GNU bash processes
    /// each child-death notification after waitpid and runs a set SIGCHLD
    /// trap at the next boundary (trap8.sub: four CHLD firings for the
    /// reaped background subshell, two background sleeps, and the
    /// foreground sleep).
    pub(crate) fn run_sigchld_trap_for_reaped_child(&mut self) -> Result<(), ExecuteError> {
        if self.signal_trap_running {
            // A child death notification arrived while the SIGCHLD trap
            // action is already running: queue it, and the outermost run
            // re-executes the action once per pending notification (bash
            // delivers one SIGCHLD per reaped child; trap.tests expects
            // three catches for three background jobs).
            self.sigchld_notifications_pending
                .set(self.sigchld_notifications_pending.get() + 1);
            return Ok(());
        }
        if self.shell_state.subshell_depth.get() > 0 {
            return Ok(());
        }
        let Some(action) =
            crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, "SIGCHLD")
        else {
            return Ok(());
        };
        if action.is_empty() {
            return Ok(());
        }
        let saved_exit = self.exit_code;
        self.signal_trap_running = true;
        // rubash#3328: the action text is the diagnostic source for
        // every re-parse in the loop below (same shape as the
        // EXIT-trap site): the bare parse() re-serialized the echo line.
        let action_source: std::rc::Rc<str> = action.as_str().into();
        let mut result: Result<(), ExecuteError>;
        // rubash#2828: bounded content-keyed parse cache — pending CHLD
        // notifications re-fire the same action text; the first firing
        // parses, the rest reuse.
        let (posix_mode, extglob_gate, aliases_enabled, alias_generation) =
            self.runtime_parse_state();
        let cache_key = RuntimeParseCacheKey::trap(
            &action,
            0,
            posix_mode,
            extglob_gate,
            aliases_enabled,
            alias_generation,
        );
        loop {
            let mut ast = match self.runtime_parse_lookup(&cache_key) {
                Some(ast) => ast,
                None => {
                    let tokens = crate::lexer::tokenize(&action);
                    let ast = crate::parser::parse_with_options(
                        &tokens,
                        crate::parser::ParseLoopOptions {
                            source_text: Some(action_source.clone()),
                            ..Default::default()
                        },
                    );
                    self.runtime_parse_store(cache_key.clone(), &ast);
                    ast
                }
            };
            // rubash#3641: an unclosed matched pair the lexer folded into
            // word text leaves this re-parse marker-free — run only the
            // complete prefix GNU's parse_and_execute loop would have
            // executed, then report the failed unit's EOF diagnostic.
            let mut trap_eof_diag = None;
            if let Some((prefix, close, report_line, word_pair)) =
                trap_action_unclosed_eof(&action, &ast.commands, 1)
            {
                let tokens = crate::lexer::tokenize(&prefix);
                ast = crate::parser::parse_with_options(
                    &tokens,
                    crate::parser::ParseLoopOptions {
                        source_text: Some(prefix.as_str().into()),
                        ..Default::default()
                    },
                );
                trap_eof_diag = Some((close, report_line, word_pair));
            }
            // rubash#3320: GNU trap.c:496 runs the SIGCHLD trap action through
            // parse_and_execute, so verbose echoes the action lines at read time.
            crate::script_driver::echo_verbose_input_lines(self, &action);
            result = self.with_xtrace_indirection(|executor| executor.execute_ast(&ast));
            finish_trap_action_eof(self, trap_eof_diag, &mut result);
            if result.is_err() {
                break;
            }
            if self.sigchld_notifications_pending.get() == 0 {
                break;
            }
            self.sigchld_notifications_pending
                .set(self.sigchld_notifications_pending.get() - 1);
        }
        self.signal_trap_running = false;
        match result {
            Ok(()) => self.exit_code = saved_exit,
            Err(error) => return Err(error),
        }
        Ok(())
    }

    pub(crate) fn run_function_return_trap(&mut self) -> Result<Option<i32>, ExecuteError> {
        // GNU execute_cmd.c:5295 (execute_function): while the DEBUG trap is
        // executing (signal_in_progress (DEBUG_TRAP)), a function does not
        // inherit the RETURN trap at all (restore_default_signal(RETURN_TRAP)
        // plus the unwind-protect restore), so no RETURN trap fires when the
        // DEBUG trap handler function itself returns
        // (dbg-support.tests: no "return lineno" lines for print_debug_trap).
        if self.debug_trap_running {
            return Ok(None);
        }
        // GNU execute_cmd.c:5377-5407: the fire itself is unconditional —
        // run_return_trap runs whatever trap_list[RETURN_TRAP] currently
        // holds. Inheritance scoping happens at ENTRY (execute_function
        // removes the inherited trap for untraced functions; see
        // execute_function_dispatch), not here, so a nested body install is
        // global last-set-wins: the outer return fires it too (rubash#1105).
        // The old function-scoped gate (__RUBASH_RETURN_TRAP_FUNCTION:
        // outer-must-match) dropped the outer fire.
        //
        // A `return N` inside the RETURN action REFIRES the trap in GNU:
        // trap.c _run_trap_internal rethrows through return_catch and
        // execute_cmd.c:5377 runs the trap again because the
        // from_return_trap suppression setter is #if 0'd out, so
        // `trap 'return 9' RETURN` spins forever (oracle: timeout kill,
        // rubash#1106). Mirror it: a Return out of the action restarts
        // the fire with that status as the pending return value; when a
        // fire completes without returning, the function returns the
        // LAST thrown status (finite-chain oracle: fires that return 9
        // while n<3, then complete, leave rc=9 with n=3 — not the body's
        // original status and not the completing fire's $?).
        let mut trap_status = None;
        loop {
            match self.run_return_trap() {
                Err(ExecuteError::Return(status)) => trap_status = Some(status),
                Ok(()) => break,
                Err(error) => return Err(error),
            }
        }
        Ok(trap_status)
    }
}

pub(crate) fn signal_trap_name(signal: i32) -> Option<String> {
    if signal <= 0 {
        return None;
    }
    crate::signals::translate_signal(&signal.to_string()).map(|name| format!("SIG{name}"))
}
