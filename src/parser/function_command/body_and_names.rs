use super::*;

#[path = "body_and_names/parse_and_names.rs"]
mod parse_and_names;
pub(in crate::parser) use parse_and_names::parse_parenthesized_function_body;
pub(super) use parse_and_names::{
    bang_group_function_name, lt_group_function_name, parse_function_command_sequence_body,
    parse_function_compound_body,
};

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
