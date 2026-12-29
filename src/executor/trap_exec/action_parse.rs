use super::*;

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
    /// Rebase the parse-error line fields carried as assignment VALUES
    /// on one node (see the fn-level note). The typed view decodes the
    /// legacy encoding, shifts its line fields, and writes back only the
    /// fields that moved:
    /// `src/parser/parse_error_view.rs::shift_parse_error_assignments`.
    /// Formats, all SEP-joined: EOF_COMPOUND
    /// `{name}{SEP}{name_line}{SEP}{eof_line}`; EOF_SUBSHELL
    /// `{paren_line}{SEP}{eof_line}`; NEAR `{name}{SEP}{line}`; HD_WARN_n
    /// `{delim}{SEP}{at_line}{SEP}{warn_line}`. The message-only shapes
    /// (EOF_PAREN, COMPOUND_SYNTAX_ERROR, plain PARSE_ERROR) carry no
    /// line numbers and need nothing.
    fn shift_parse_error_lines(node: &mut CommandNode, delta: i64) {
        crate::parser::parse_error_view::shift_parse_error_assignments(
            &mut node.assignments,
            delta,
        );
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
pub(super) fn trap_action_unclosed_eof(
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
        .any(crate::script_driver::command_tree_has_hard_parse_error)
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
        .any(crate::script_driver::command_tree_has_eof_parse_error)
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
pub(super) fn finish_trap_action_eof(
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
