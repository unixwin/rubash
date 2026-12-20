use super::*;

pub(super) fn finish_function_command(
    mut command: CommandNode,
    tokens: &[Token],
    index: usize,
) -> (CommandNode, usize) {
    // GNU parse.y function_def: a syntax error anywhere in the body makes
    // the entire definition fail — yyerror aborts the parse before the
    // function is ever defined. The strict body parse parks its
    // `__RUBASH_PARSE_ERROR__' node inside the body; return THAT node in
    // place of the definition so the executor's standard parse-error arm
    // reports both GNU lines (message + offending line) and aborts with
    // EX_BADUSAGE=2 instead of silently defining a broken function
    // (rubash#213: `f() { echo ); }' used to define and rc=0).
    if let Some(function) = command.function_command.as_ref() {
        if let Some(error) = find_body_parse_error(&function.body) {
            return (error, index);
        }
    }
    // rubash#3209: a bare `name()` definition plants the body's
    // first-command stamp at the name's line (GNU parse.y:5849-5851
    // via the command-position word capture; the `function` keyword
    // forms plant nothing because the name follows the FUNCTION
    // token). The definition node's own line is the name token's
    // line on every construction path above.
    if let Some(definition_line) = command.line {
        if let Some(function) = command.function_command.as_mut() {
            if !function.keyword && function.has_parentheses {
                restamp_function_body_first_command(&mut function.body, definition_line);
            }
        }
    }
    let (command, mut next_i) = finish_compound_command(command, tokens, index);
    while tokens
        .get(next_i)
        .is_some_and(|token| token.kind == TokenKind::Semicolon)
    {
        next_i += 1;
    }
    (command, next_i)
}

/// Parse a function-body token slice with the driver's strictness: a `)' or
/// case terminator at command position is a syntax error node, not a
/// silently dropped token. `diagnostic_text' is the original source text
/// (parse.y shell_input_line) so the error echoes the physical offending
/// line; body token positions are absolute script lines, so the outer
/// parse's `source_line_offset' maps them into that text.
pub(super) fn parse_function_body(
    tokens: &[Token],
    diagnostic_text: Option<&std::rc::Rc<str>>,
    source_line_offset: usize,
) -> Vec<CommandNode> {
    crate::parser::parse_with_options(
        tokens,
        crate::parser::ParseLoopOptions {
            stray_close_is_error: true,
            source_text: diagnostic_text.cloned(),
            source_line_offset,
            ..Default::default()
        },
    )
    .commands
}

/// Depth-first search for a parse-error node anywhere in a function body
/// tree. Returns a clone of the node carrying the
/// `__RUBASH_PARSE_ERROR__'/`__RUBASH_PARSE_SOURCE__' pair (line numbers
/// and verbatim source ride on it), or None when the whole body parsed.
pub(crate) fn find_body_parse_error(commands: &[CommandNode]) -> Option<CommandNode> {
    for command in commands {
        if command
            .assignments
            .iter()
            .any(|(name, _)| name.starts_with("__RUBASH_PARSE_ERROR"))
        {
            return Some(command.clone());
        }
        let nested: Option<&Vec<CommandNode>> =
            if let Some(function) = command.function_command.as_ref() {
                Some(&function.body)
            } else if let Some(group) = command.brace_group.as_ref() {
                Some(&group.body)
            } else if let Some(subshell) = command.subshell_command.as_ref() {
                Some(&subshell.body)
            } else if let Some(coproc) = command.coproc_command.as_ref() {
                coproc.body.as_ref()
            } else {
                None
            };
        if let Some(found) = nested.and_then(|body| find_body_parse_error(body)) {
            return Some(found);
        }
        if let Some(for_command) = command.for_command.as_ref() {
            if let Some(found) = find_body_parse_error(&for_command.body) {
                return Some(found);
            }
        }
        if let Some(if_command) = command.if_command.as_ref() {
            for branch in if_command
                .condition
                .iter()
                .chain(if_command.then_body.iter())
                .chain(
                    if_command
                        .elif_branches
                        .iter()
                        .flat_map(|branch| branch.condition.iter().chain(branch.body.iter())),
                )
                .chain(if_command.else_body.iter().flatten())
            {
                if let Some(found) = find_body_parse_error(std::slice::from_ref(branch)) {
                    return Some(found);
                }
            }
        }
        if let Some(loop_command) = command.loop_command.as_ref() {
            for branch in loop_command
                .condition
                .iter()
                .chain(loop_command.body.iter())
            {
                if let Some(found) = find_body_parse_error(std::slice::from_ref(branch)) {
                    return Some(found);
                }
            }
        }
        if let Some(select_command) = command.select_command.as_ref() {
            if let Some(found) = find_body_parse_error(&select_command.body) {
                return Some(found);
            }
        }
        if let Some(case_command) = command.case_command.as_ref() {
            for clause in &case_command.clauses {
                if let Some(found) = find_body_parse_error(&clause.body) {
                    return Some(found);
                }
            }
        }
        if let Some(pipeline) = command.pipeline_command.as_ref() {
            if let Some(found) = find_body_parse_error(&pipeline.stages) {
                return Some(found);
            }
        }
        if let Some(and_or) = command.and_or_list.as_ref() {
            if let Some(found) = find_body_parse_error(&and_or.commands) {
                return Some(found);
            }
        }
        if let Some(time) = command.time_command.as_ref() {
            if let Some(found) = find_body_parse_error(std::slice::from_ref(&time.command)) {
                return Some(found);
            }
        }
        if let Some(background) = command.background_command.as_ref() {
            if let Some(found) = find_body_parse_error(std::slice::from_ref(&background.command)) {
                return Some(found);
            }
        }
        if let Some(inverted) = command.inverted_command.as_ref() {
            if let Some(found) = find_body_parse_error(std::slice::from_ref(&inverted.command)) {
                return Some(found);
            }
        }
    }
    None
}

// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
pub(super) fn function_command(
    name: String,
    name_raw: String,
    body: Vec<CommandNode>,
    keyword: bool,
    keyword_metadata: Option<Box<WordMetadata>>,
    has_parentheses: bool,
    open_paren_metadata: Option<Box<WordMetadata>>,
    close_paren_metadata: Option<Box<WordMetadata>>,
    body_kind: FunctionBodyKind,
    body_start: Option<usize>,
    body_end: Option<usize>,
    body_end_line: Option<usize>,
    body_open_line: Option<usize>,
) -> Box<FunctionCommand> {
    let (
        body_open_delimiter,
        body_open_delimiter_metadata,
        body_close_delimiter,
        body_close_delimiter_metadata,
    ) = match body_kind {
        FunctionBodyKind::BraceGroup => (
            Some("{".to_string()),
            Some(delimiter_metadata("{")),
            Some("}".to_string()),
            Some(delimiter_metadata("}")),
        ),
        FunctionBodyKind::Subshell => (
            Some("(".to_string()),
            Some(delimiter_metadata("(")),
            Some(")".to_string()),
            Some(delimiter_metadata(")")),
        ),
        FunctionBodyKind::CommandSequence | FunctionBodyKind::CompoundCommand => {
            (None, None, None, None)
        }
    };

    Box::new(FunctionCommand {
        name_metadata: build_word_metadata(0, &name, &name_raw),
        name,
        body,
        keyword,
        keyword_text: keyword.then(|| "function".to_string()),
        keyword_metadata,
        has_parentheses,
        open_paren: has_parentheses.then(|| "(".to_string()),
        open_paren_metadata,
        close_paren: has_parentheses.then(|| ")".to_string()),
        close_paren_metadata,
        body_kind,
        body_open_delimiter,
        body_open_delimiter_metadata,
        body_close_delimiter,
        body_close_delimiter_metadata,
        body_start,
        body_end,
        body_end_line,
        body_open_line,
        unparsed_body_source: None,
    })
}

pub(super) fn build_token_metadata(token: &Token) -> Box<WordMetadata> {
    Box::new(build_word_metadata(0, &token.value, &token.raw))
}

fn delimiter_metadata(delimiter: &str) -> Box<WordMetadata> {
    Box::new(build_word_metadata(0, delimiter, delimiter))
}

pub(super) fn parse_function_command_sequence_body(
    tokens: &[Token],
    start: usize,
    diagnostic_text: Option<&std::rc::Rc<str>>,
    source_line_offset: usize,
) -> Option<(Vec<CommandNode>, usize)> {
    let end = match tokens.get(start)?.value.as_str() {
        "[[" => matching_function_conditional_end(tokens, start)?,
        "if" => matching_function_if_end(tokens, start)?,
        "while" | "until" => matching_function_loop_end(tokens, start)?,
        _ => return None,
    };
    Some((
        parse_function_body(&tokens[start..=end], diagnostic_text, source_line_offset),
        end + 1,
    ))
}

fn matching_function_conditional_end(tokens: &[Token], start: usize) -> Option<usize> {
    (start..tokens.len()).find(|&index| tokens[index].raw == "]]")
}

fn matching_function_if_end(tokens: &[Token], start: usize) -> Option<usize> {
    let mut depth = 0usize;
    for index in start..tokens.len() {
        let boundary = index == start || command_boundary_keyword_allowed(tokens, index);
        if boundary && is_keyword(tokens, index, "if") {
            depth += 1;
        } else if boundary && is_keyword(tokens, index, "fi") {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(index);
            }
        }
    }
    None
}

fn matching_function_loop_end(tokens: &[Token], start: usize) -> Option<usize> {
    let mut depth = 0usize;
    for index in start..tokens.len() {
        let boundary = index == start || command_boundary_keyword_allowed(tokens, index);
        if boundary
            && (is_keyword(tokens, index, "for")
                || is_keyword(tokens, index, "while")
                || is_keyword(tokens, index, "until")
                || is_keyword(tokens, index, "select"))
        {
            depth += 1;
        } else if boundary && is_keyword(tokens, index, "done") {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(index);
            }
        }
    }
    None
}

pub(super) fn parse_function_compound_body(
    tokens: &[Token],
    start: usize,
    diagnostic_text: Option<&std::rc::Rc<str>>,
    source_line_offset: usize,
) -> Option<(CommandNode, usize)> {
    if let Some(parsed) = parse_arithmetic_command(tokens, start) {
        return Some(parsed);
    }

    match tokens.get(start)?.value.as_str() {
        // No "time" arm: a function body is a compound command
        // (parse.y function_body), and `time' opens a PIPELINE, not a
        // compound — GNU rejects every `f() time ...' at the `time'
        // itself, whatever follows (`time echo', `time { ...; }',
        // `time if ...' all name `time'). Returning None lets the
        // caller's offender arm name it (rubash#2747).
        "time" => None,
        "for" => parse_for_command(tokens, start, None, 0),
        "if" => parse_if_command_standalone(tokens, start, None, 0),
        "while" | "until" => parse_loop_command(tokens, start, None, 0)
            .map(|(command, next, _unclaimed)| (command, next)),
        "case" => parse_case_command(tokens, start, None, 0),
        "select" => parse_select_command(tokens, start, None, 0),
        "coproc" => parse_coproc_command(tokens, start),
        "[[" => parse_conditional_command(tokens, start, diagnostic_text, source_line_offset),
        _ => None,
    }
}

pub(in crate::parser) fn parse_parenthesized_function_body(
    tokens: &[Token],
    start: usize,
    diagnostic_text: Option<&std::rc::Rc<str>>,
    source_line_offset: usize,
) -> Option<(Vec<CommandNode>, usize)> {
    if !is_keyword(tokens, start, "(") {
        return None;
    }

    let mut depth = 1usize;
    let mut case_depth = 0usize;
    let mut i = start + 1;
    while i < tokens.len() {
        let boundary = i == start + 1 || command_boundary_keyword_allowed(tokens, i);
        if boundary && is_keyword(tokens, i, "case") {
            case_depth += 1;
        } else if (boundary || follows_case_in_keyword(tokens, i)) && is_case_end_keyword(tokens, i)
        {
            // `esac` right after the case's `in` closes the empty case
            // (parse.y:3428-3441 special_case_tokens) so `f() ( case x in
            // esac )` ends at its own `)` (rubash#336).
            case_depth = case_depth.saturating_sub(1);
        } else if case_depth == 0 && is_keyword(tokens, i, "(") {
            depth += 1;
        } else if case_depth == 0 && is_keyword(tokens, i, ")") {
            depth -= 1;
            if depth == 0 {
                break;
            }
        }
        i += 1;
    }
    if i >= tokens.len() {
        return None;
    }

    // GNU parse.y:1097: a subshell function body is `'(' compound_list
    // ')'`, and compound_list must contain a command — `f() ( )` is a
    // syntax error near `)'`, exactly like the bare `( )` handled in
    // parse_subshell_command (rubash#221). Without this the empty body
    // defined the function silently (rubash#1310). The error node rides
    // as the body so finish_function_command's find_body_parse_error
    // surfaces it in place of the definition.
    if let Some(error) = empty_compound_body_error_node(tokens, start + 1, i) {
        return Some((vec![error], i));
    }

    let mut body = parse_function_body(&tokens[start + 1..i], diagnostic_text, source_line_offset);
    if let Some(first) = body.first_mut() {
        first.subshell = true;
        // GNU execute_cmd.c:696 (SET_LINE_NUMBER(command->value.Subshell->line)):
        // a body subshell's own line is its CLOSING `)` — the whole body
        // runs under it as the ambient line_number, and the parent-side ERR
        // adjudication after wait_for (execute_cmd.c:769) reports it as
        // $LINENO. The flat `f() ( list )` region has no subshell node to
        // carry that line, so the opener command records the close line in
        // `subshell_end_line` (preserving `first.end_line` for the body
        // command's own parse-end line, e.g. a pipeline or `(( ))` opener;
        // rubash#720 form 2 / rubash#4096).
        let close_line = tokens.get(i).map(|token| token.position);
        first.subshell_end_line = close_line;
        if first.end_line.is_none() {
            first.end_line = close_line;
        }
    }
    if let Some(last) = body.last_mut() {
        last.subshell_end = true;
    }
    Some((body, i))
}

/// Reassemble a `!!' function name from the two Keyword `!' tokens that
/// rubash's lexer emits (GNU reads `!!' as a single WORD, so the function_def
/// grammar accepts `!! () { ...; }'; the executor rejects the name under
/// POSIX mode via err_invalidid). Returns (name, raw, next_token_index).
pub(super) fn bang_group_function_name(
    tokens: &[Token],
    start: usize,
) -> Option<(String, String, usize)> {
    if !tokens
        .get(start)
        .is_some_and(|token| token.kind == TokenKind::Keyword && token.value == "!")
        || !tokens
            .get(start + 1)
            .is_some_and(|token| token.kind == TokenKind::Keyword && token.value == "!")
    {
        return None;
    }
    let compact = tokens
        .get(start + 2)
        .is_some_and(|token| is_paren_operator(token, "()"));
    let separated = tokens
        .get(start + 2)
        .is_some_and(|token| is_paren_operator(token, "("))
        && tokens
            .get(start + 3)
            .is_some_and(|token| is_paren_operator(token, ")"));
    if !compact && !separated {
        return None;
    }
    Some(("!!".to_string(), "!!".to_string(), start + 2))
}

/// Reassemble a `<(...)' function name from the lexer's split tokens.
/// GNU's lexer reads `<(:)' as one WORD while scanning a word, so the
/// function_def grammar accepts `<(:) () { ...; }' as a definition whose
/// name is `<(:)' (later rejected by valid_function_word). rubash's lexer
/// emits `<` (RedirectIn) followed by a `( ... )` group, so when the group's
/// closing `)' is directly followed by `()', treat the whole `<(...)' as the
/// function name. Returns (name, raw, next_token_index).
pub(super) fn lt_group_function_name(
    tokens: &[Token],
    start: usize,
) -> Option<(String, String, usize)> {
    if tokens.get(start)?.kind != TokenKind::RedirectIn
        || tokens.get(start)?.value != "<"
        || !tokens
            .get(start + 1)
            .is_some_and(|token| is_paren_operator(token, "("))
    {
        return None;
    }
    let mut depth = 0usize;
    let mut index = start + 1;
    while index < tokens.len() {
        if is_paren_operator(&tokens[index], "(") {
            depth += 1;
        } else if is_paren_operator(&tokens[index], ")") {
            if depth == 1 {
                if tokens
                    .get(index + 1)
                    .is_some_and(|token| is_paren_operator(token, "("))
                    && tokens
                        .get(index + 2)
                        .is_some_and(|token| is_paren_operator(token, ")"))
                {
                    let name = tokens[start..=index]
                        .iter()
                        .map(|token| token.value.as_str())
                        .collect::<String>();
                    let name_raw = tokens[start..=index]
                        .iter()
                        .map(|token| token.raw.as_str())
                        .collect::<String>();
                    return Some((name, name_raw, index + 1));
                }
                return None;
            }
            depth -= 1;
        }
        index += 1;
    }
    None
}
