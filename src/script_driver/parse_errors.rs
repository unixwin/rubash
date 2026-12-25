use crate::executor::Executor;
use crate::lexer::tokenize_with_initial_posix;
use crate::parser::CommandNode;

/// True when this command (or any nested command) carries one of the
/// pre-EOF event markers the unclosed-`(` parse can raise ahead of the
/// eof-from-`(` report: `__RUBASH_PARSE_ERROR_NEAR__` (word after a nested
/// subshell's closer), `__RUBASH_PARSE_ERROR_EOF_PAREN__` (compound
/// assignment never closed) and `__RUBASH_PARSE_ERROR_COND__` (a
/// conditional's own diagnostic). The COND marker belongs here because
/// the text-level close-char verdict has no conditional model: a `(`
/// pair inside `[[ ... ]]` reads as an unclosed command paren to the
/// scanner, but GNU's cond_term consumes the stream itself and its
/// diagnostic is the first error event (parse.y:5074-5247 — e.g.
/// `[[ a == ((a ]]' reports the operator-slot `(', never an
/// unclosed-`(' EOF, rubash#1538).
pub(super) fn command_tree_has_pre_eof_event_marker(command: &CommandNode) -> bool {
    if command.assignments.iter().any(|(name, _)| {
        name == "__RUBASH_PARSE_ERROR_NEAR__"
            || name == "__RUBASH_PARSE_ERROR_EOF_PAREN__"
            || name == "__RUBASH_PARSE_ERROR_COND__"
    }) {
        return true;
    }
    command_tree_walk_nested(command, command_tree_has_pre_eof_event_marker)
}

/// True when this command (or any nested command) carries the
/// conditional's own parse-error marker (`__RUBASH_PARSE_ERROR_COND__`).
pub(super) fn command_tree_has_cond_marker(command: &CommandNode) -> bool {
    if command
        .assignments
        .iter()
        .any(|(name, _)| name == "__RUBASH_PARSE_ERROR_COND__")
    {
        return true;
    }
    command_tree_walk_nested(command, command_tree_has_cond_marker)
}

/// True when this command (or any nested command) carries a parse-error
/// marker of any family OTHER than the conditional's own.
pub(super) fn command_tree_has_non_cond_parse_error(command: &CommandNode) -> bool {
    if command.assignments.iter().any(|(name, _)| {
        name.starts_with("__RUBASH_PARSE_ERROR") && name.as_str() != "__RUBASH_PARSE_ERROR_COND__"
    }) {
        return true;
    }
    command_tree_walk_nested(command, command_tree_has_non_cond_parse_error)
}

/// True when this command node, or any command nested inside it (pipeline
/// stages, and-or lists, compound bodies, clause bodies), carries one of
/// the parser's error markers. Mirrors the marker set the executor's
/// diagnostics read (command_execute.rs `__RUBASH_PARSE_ERROR*` arms).
pub(crate) fn command_tree_has_parse_error(command: &CommandNode) -> bool {
    if command
        .assignments
        .iter()
        .any(|(name, _)| name.starts_with("__RUBASH_PARSE_ERROR"))
    {
        return true;
    }
    command_tree_walk_nested(command, command_tree_has_parse_error)
}

/// True when this command (or any nested command) carries the
/// near-token parse-error marker — a token the parser rejected at its
/// position, as opposed to an end-of-input shortfall.
fn command_tree_has_near_marker(command: &CommandNode) -> bool {
    if command
        .assignments
        .iter()
        .any(|(name, _)| name == "__RUBASH_PARSE_ERROR_NEAR__")
    {
        return true;
    }
    command_tree_walk_nested(command, command_tree_has_near_marker)
}

/// True when this command (or any nested command) carries a HARD
/// parse failure — a token the parser rejected (`__RUBASH_PARSE_ERROR_NEAR__`,
/// a plain `__RUBASH_PARSE_ERROR__` "unexpected token" value, a
/// `__RUBASH_PARSE_ERROR_COND__` condition error, or a
/// `__RUBASH_COMPOUND_SYNTAX_ERROR*` compound error). GNU's reader hits
/// these at the offending token's position, before EOF inside any
/// matched pair is ever reached, so they preempt the unclosed-pair
/// verdict (rubash#3641). The end-of-input marker family is excluded:
/// an unclosed keyword compound only reports "from `X' command" when
/// the reader reaches clean EOF, which a pair error inside it beats
/// (parse.y:6883-6901 checks shell_eof_token before compoundcmd_top).
pub(crate) fn command_tree_has_hard_parse_error(command: &CommandNode) -> bool {
    let hard = command.assignments.iter().any(|(name, value)| {
        name == "__RUBASH_PARSE_ERROR_NEAR__"
            || name == "__RUBASH_PARSE_ERROR_COND__"
            || name.starts_with("__RUBASH_COMPOUND_SYNTAX_ERROR")
            || (name == "__RUBASH_PARSE_ERROR__" && value.starts_with("unexpected token"))
    });
    hard || command_tree_walk_nested(command, command_tree_has_hard_parse_error)
}

/// First node in `command`'s tree carrying a HARD parse failure, in
/// the descent order of `command_tree_walk_nested` (the command itself
/// first, then nested bodies). The marker predicate is the
/// `command_tree_has_hard_parse_error` set except that a
/// `__RUBASH_PARSE_ERROR_COND__` marker holding an end-of-input value
/// (`eof...` / `eof`) is NOT hard: the body only reaches EOF, so the
/// caller must fall through to the EOF diagnostic rather than report
/// a token error (rubash#4080). Reuses the generic walker instead of
/// a second hand enumeration of the command variants — the walker's
/// field order (including `coproc` bodies, which the hand enumeration
/// missed) is the canonical one. The hit is recorded through a `Cell`
/// because the walker's predicate is `Fn` (shared): the walker's
/// `nested` helper and its direct predicate calls share one borrow,
/// so a capturing `FnMut` closure cannot be passed (E0499 on the
/// first two graft heads).
fn find_first_hard_parse_error_node(command: &CommandNode) -> Option<&CommandNode> {
    if is_hard_token_error_node(command) {
        return Some(command);
    }
    let found: std::cell::Cell<Option<&CommandNode>> = std::cell::Cell::new(None);
    command_tree_walk_nested(command, |nested| {
        if found.get().is_none() {
            if let Some(hit) = find_first_hard_parse_error_node(nested) {
                found.set(Some(hit));
                return true;
            }
        }
        false
    });
    found.get()
}

/// True when this node itself carries a hard token error (see
/// `find_first_hard_parse_error_node`).
fn is_hard_token_error_node(command: &CommandNode) -> bool {
    let sep = crate::executor::markers::PARSE_ERROR_FIELD_SEP;
    command.assignments.iter().any(|(name, value)| {
        name == "__RUBASH_PARSE_ERROR_NEAR__"
            || (name == "__RUBASH_PARSE_ERROR_COND__"
                && !value.starts_with(&format!("eof{sep}"))
                && value != "eof")
            || name.starts_with("__RUBASH_COMPOUND_SYNTAX_ERROR")
            || (name == "__RUBASH_PARSE_ERROR__" && value.starts_with("unexpected token"))
    })
}

/// rubash#4080: When an unclosed `${<funsub_char>...` body was not
/// closed by `}` in `reserved_word_acceptable` position (e.g.
/// `echo ${ case x in }`, `echo ${ in }`), GNU's `parse_comsub`
/// (`parse.y:4519, 4549`) still runs `yyparse()` on the body with
/// `shell_eof_token = '}'`. Any token-level syntax error inside the
/// body fails before EOF and reports `syntax error near unexpected
/// token ... while looking for matching '}'` + offending line
/// (`parse.y:6858-6865`), rather than `unexpected EOF`.
pub(super) fn funsub_body_token_error_reported(
    executor: &Executor,
    input: &str,
    line_offset: usize,
    parse_posix: bool,
    suppress_unclosed_diagnostic: bool,
) -> bool {
    let Some((body_start_byte, body_open_line)) = crate::lexer::unclosed_funsub_body_start(input)
    else {
        return false;
    };
    let body = &input[body_start_byte..];
    let body_start_line = body_open_line + line_offset;
    let tokens =
        crate::lexer::tokenize_comsub_body_marked(body, parse_posix, body_start_line, true, &[]);
    let ast = crate::parser::parse_with_options(
        &tokens,
        crate::parser::ParseLoopOptions {
            source_text: Some(body.into()),
            source_line_offset: body_start_line - 1,
            ..crate::parser::ParseLoopOptions::default()
        },
    );
    let Some(err_node) = ast
        .commands
        .iter()
        .find_map(find_first_hard_parse_error_node)
    else {
        return false;
    };
    if !suppress_unclosed_diagnostic {
        executor.report_comsub_body_parse_error(err_node, Some(body), true);
    }
    true
}

/// True when this command (or any nested command) carries an
/// end-of-input verdict — the `__RUBASH_PARSE_ERROR_EOF*` marker family
/// or the plain `__RUBASH_PARSE_ERROR__` "unexpected end of file"
/// value (the incomplete-input family; hard `unexpected token'
/// diagnostics are excluded). Trap-action prefix screening uses this
/// to tell a complete command list from one GNU's parse_and_execute
/// reader loop would still be gathering (rubash#3641).
pub(crate) fn command_tree_has_eof_parse_error(command: &CommandNode) -> bool {
    if command.assignments.iter().any(|(name, value)| {
        name.starts_with("__RUBASH_PARSE_ERROR_EOF")
            || (name == "__RUBASH_PARSE_ERROR__" && value.starts_with("unexpected end of file"))
    }) {
        return true;
    }
    command_tree_walk_nested(command, command_tree_has_eof_parse_error)
}

/// True when this command (or any nested command) carries one of the
/// end-of-input marker family — the parse only failed for want of
/// more input, so an interactive reader should keep gathering.
fn command_tree_has_eof_marker(command: &CommandNode) -> bool {
    if command.assignments.iter().any(|(name, _)| {
        matches!(
            name.as_str(),
            "__RUBASH_PARSE_ERROR_EOF__"
                | "__RUBASH_PARSE_ERROR_EOF_COMPOUND__"
                | "__RUBASH_PARSE_ERROR_EOF_PAREN__"
                | "__RUBASH_PARSE_ERROR_EOF_SUBSHELL__"
        )
    }) {
        return true;
    }
    command_tree_walk_nested(command, command_tree_has_eof_marker)
}

/// True when this command (or any nested command) carries the generic
/// parse-error marker with an `unexpected token' diagnostic (the
/// hard-error value family; the same marker's `unexpected end of
/// file' values are the incomplete family).
fn command_tree_has_hard_token_error(command: &CommandNode) -> bool {
    if command.assignments.iter().any(|(name, value)| {
        name == "__RUBASH_PARSE_ERROR__" && value.starts_with("unexpected token")
    }) {
        return true;
    }
    command_tree_walk_nested(command, command_tree_has_hard_token_error)
}

/// rubash#2725: whether the interactive reader's accumulated text is
/// already a hard syntax error, judged by the real parser (the same
/// tokenize/parse options `command_paren_verdict_disproved_by_parser`
/// uses). Hard = a near-token marker anywhere in the tree, or an
/// `unexpected token' diagnostic with no end-of-input marker anywhere
/// (a diagnostic raised inside a still-open compound keeps the group
/// gathering; GNU reports it when the compound completes). Anything
/// else — clean parses, pure EOF shortfalls, unterminated quotes or
/// substitutions (which carry no marker) — is genuinely incomplete.
pub(super) fn interactive_pending_is_hard_syntax_error(
    executor: &Executor,
    input: &str,
    parse_posix: bool,
) -> bool {
    let tokens = tokenize_with_initial_posix(input, parse_posix);
    if crate::lexer::heredoc_overflow_line().is_some() {
        return false;
    }
    let ast = crate::parser::parse_with_options(
        &tokens,
        crate::parser::ParseLoopOptions {
            stray_close_is_error: true,
            source_text: Some(input.into()),
            diagnostic_text: None,
            source_line_offset: 0,
        },
    );
    if ast.commands.iter().any(command_tree_has_near_marker) {
        return true;
    }
    // rubash#3306: a command substitution whose extracted body already
    // carries a hard parse error is wrong at the `)` that closed it —
    // GNU's parse_comsub yyparse dies on the body token while reading
    // (parse.y:4549-4555, 6858-6865), it does not wait for more input.
    // The tree predicates cannot see the body's markers (they live on
    // the comsub node, not in the tree), so ask the body walker
    // directly; a body that merely ran out stays "incomplete" exactly
    // like an unclosed `(`.
    if executor.comsub_body_error_pending(&ast.commands) {
        return true;
    }
    ast.commands.iter().any(command_tree_has_hard_token_error)
        && !ast.commands.iter().any(command_tree_has_eof_marker)
}

/// Drives `predicate` over every command nested inside `command`
// (pipeline stages, and-or lists, compound bodies, clause bodies).
// The predicate is a plain `Fn` rather than a `fn` pointer so a
// caller can capture state — but only through shared borrows (see
// `find_first_hard_parse_error_node`, which records its hit in a
// `Cell`): the `nested` helper below and the direct predicate calls
// share one borrow, so an `FnMut` closure cannot be passed (E0499
// on the first two graft heads), and the predicate's argument
// lifetime is bound to the command's own lifetime so a hit can be
// stored into the caller's `Option<&CommandNode>` (an elided
// `impl FnMut(&CommandNode)` would be higher-ranked; the `nested`
// helper's parameter carries the same `'a`, otherwise its anonymous
// lifetime cannot outlive it — E0521 on the second graft head).
// Plain function items still coerce, so the existing
// `command_tree_has_*` callers are untouched.
fn command_tree_walk_nested<'a>(
    command: &'a CommandNode,
    predicate: impl Fn(&'a CommandNode) -> bool,
) -> bool {
    let nested = |body: &'a [CommandNode]| body.iter().any(&predicate);
    command
        .pipeline_command
        .as_ref()
        .is_some_and(|pipeline| nested(&pipeline.stages))
        || command
            .and_or_list
            .as_ref()
            .is_some_and(|list| nested(&list.commands))
        || command
            .time_command
            .as_ref()
            .is_some_and(|time| predicate(&time.command))
        || command
            .background_command
            .as_ref()
            .is_some_and(|background| predicate(&background.command))
        || command
            .inverted_command
            .as_ref()
            .is_some_and(|inverted| predicate(&inverted.command))
        || command
            .for_command
            .as_ref()
            .is_some_and(|for_command| nested(&for_command.body))
        || command.if_command.as_ref().is_some_and(|if_command| {
            nested(&if_command.condition)
                || nested(&if_command.then_body)
                || if_command
                    .elif_branches
                    .iter()
                    .any(|branch| nested(&branch.condition) || nested(&branch.body))
                || if_command
                    .else_body
                    .as_ref()
                    .is_some_and(|else_body| nested(else_body))
        })
        || command.loop_command.as_ref().is_some_and(|loop_command| {
            nested(&loop_command.condition) || nested(&loop_command.body)
        })
        || command
            .subshell_command
            .as_ref()
            .is_some_and(|subshell| nested(&subshell.body))
        || command
            .case_command
            .as_ref()
            .is_some_and(|case| case.clauses.iter().any(|clause| nested(&clause.body)))
        || command
            .select_command
            .as_ref()
            .is_some_and(|select| nested(&select.body))
        || command
            .function_command
            .as_ref()
            .is_some_and(|function| nested(&function.body))
        || command
            .brace_group
            .as_ref()
            .is_some_and(|brace_group| nested(&brace_group.body))
        || command
            .coproc_command
            .as_ref()
            .is_some_and(|coproc| coproc.body.as_ref().is_some_and(|body| nested(body)))
}

/// First node in `command`'s tree carrying a `__RUBASH_PARSE_ERROR*`
/// marker, in the descent order of [`command_tree_walk_nested`] (the
/// command itself first, then nested bodies). Used to report a parked
/// syntax error without executing the broken reader unit around it
/// (rubash#1138).
pub(crate) fn first_parse_error_node(command: &CommandNode) -> Option<CommandNode> {
    // The parser propagates a body's error marker up onto the compound
    // carrier, but executing the carrier would run its valid body
    // commands before the walker reaches the marked node — the report
    // must go through the INNERMOST marked node, whose execute_command
    // marker arm fires before any dispatch. Only a node whose marker
    // is its own (no marked descendant) reports itself.
    let mut bodies: Vec<&[CommandNode]> = Vec::new();
    if let Some(pipeline) = &command.pipeline_command {
        bodies.push(&pipeline.stages);
    }
    if let Some(list) = &command.and_or_list {
        bodies.push(&list.commands);
    }
    if let Some(for_command) = &command.for_command {
        bodies.push(&for_command.body);
    }
    if let Some(select) = &command.select_command {
        bodies.push(&select.body);
    }
    if let Some(if_command) = &command.if_command {
        bodies.push(&if_command.condition);
        bodies.push(&if_command.then_body);
        for branch in &if_command.elif_branches {
            bodies.push(&branch.condition);
            bodies.push(&branch.body);
        }
        if let Some(else_body) = &if_command.else_body {
            bodies.push(else_body);
        }
    }
    if let Some(loop_command) = &command.loop_command {
        bodies.push(&loop_command.condition);
        bodies.push(&loop_command.body);
    }
    if let Some(subshell) = &command.subshell_command {
        bodies.push(&subshell.body);
    }
    if let Some(case_command) = &command.case_command {
        for clause in &case_command.clauses {
            bodies.push(&clause.body);
        }
    }
    if let Some(function) = &command.function_command {
        bodies.push(&function.body);
    }
    if let Some(brace_group) = &command.brace_group {
        bodies.push(&brace_group.body);
    }
    for body in bodies {
        for nested in body {
            if let Some(found) = first_parse_error_node(nested) {
                return Some(found);
            }
        }
    }
    if let Some(time) = &command.time_command {
        if let Some(found) = first_parse_error_node(&time.command) {
            return Some(found);
        }
    }
    if let Some(background) = &command.background_command {
        if let Some(found) = first_parse_error_node(&background.command) {
            return Some(found);
        }
    }
    if let Some(inverted) = &command.inverted_command {
        if let Some(found) = first_parse_error_node(&inverted.command) {
            return Some(found);
        }
    }
    if let Some(coproc) = &command.coproc_command {
        if let Some(body) = &coproc.body {
            for nested in body {
                if let Some(found) = first_parse_error_node(nested) {
                    return Some(found);
                }
            }
        }
    }
    if command
        .assignments
        .iter()
        .any(|(name, _)| name.starts_with("__RUBASH_PARSE_ERROR"))
    {
        return Some(command.clone());
    }
    None
}

/// Whether [`apply_parse_error_unit_voiding`] would change `ast`.
pub(crate) fn has_parse_error_unit(ast: &crate::parser::Ast) -> bool {
    ast.commands.iter().any(command_tree_has_parse_error)
}

/// rubash#1138: GNU read_command parses one complete command — a
/// whole line's list, multi-line compounds included — before executing
/// any of it, so a syntax error anywhere in that reader unit voids the
/// ENTIRE unit (`echo hi; [[ a ==]]` runs nothing; in `echo a` /
/// `echo b; [[ a ==]]` only the first line runs). Rubash's parser
/// parks the error as a marker node inside the AST and execute_ast
/// would run the unit's valid prefix first. Rewrite the command list
/// to the commands from earlier units (starting on earlier lines)
/// plus the innermost marked node itself: executing that node reports
/// the diagnostic through execute_command's parse-error arms and
/// returns ExitCode(2), with none of its unit-mates running. Returns
/// true when a parse error was found (and the list rewritten).
pub(crate) fn apply_parse_error_unit_voiding(ast: &mut crate::parser::Ast) -> bool {
    let Some(err_pos) = ast.commands.iter().position(command_tree_has_parse_error) else {
        return false;
    };
    let error_node = first_parse_error_node(&ast.commands[err_pos])
        .unwrap_or_else(|| ast.commands[err_pos].clone());
    // Compound carriers (a brace group) may carry no line of their own;
    // the marked node's line is the unit's start for grouping purposes.
    let Some(unit_line) = ast.commands[err_pos].line.or(error_node.line) else {
        return false;
    };
    let cut = ast.commands[..err_pos]
        .iter()
        .position(|command| command.line.is_some_and(|line| line >= unit_line))
        .unwrap_or(err_pos);
    ast.commands.truncate(cut);
    ast.commands.push(error_node);
    true
}
