use super::*;

/// The parse-error node for a `coproc' with no shell_command after it
/// (rubash#2746): GNU blames the following token — a line break or end
/// of input is `newline', anything else is the token itself. Consumption
/// mirrors coproc_bang_error (through the next command separator).
pub(super) fn coproc_missing_command_error(
    tokens: &[Token],
    start: usize,
    bad: usize,
) -> (CommandNode, usize) {
    let (blame, blame_position, source_index) = match tokens.get(bad) {
        None => ("newline".to_string(), tokens[start].position, start),
        Some(token) if token.kind == TokenKind::Eof => {
            ("newline".to_string(), tokens[start].position, start)
        }
        Some(token) if token.kind == TokenKind::Semicolon && token.line_break => {
            ("newline".to_string(), token.position, bad)
        }
        Some(token) => (near_blame_text(token), token.position, bad),
    };
    let mut command = CommandNode::new();
    command.line = tokens.get(start).map(|t| t.position);
    command.logical_line = tokens.get(start).map(|t| t.logical_line);
    command.insert_assignment(
        "__RUBASH_PARSE_ERROR_NEAR__".to_string(),
        format!(
            "{blame}{}{}",
            crate::executor::markers::PARSE_ERROR_FIELD_SEP,
            blame_position
        ),
    );
    command.insert_assignment(
        "__RUBASH_PARSE_SOURCE__".to_string(),
        offending_line_text(tokens, source_index, None, 0),
    );
    let mut end = bad.min(tokens.len());
    while end < tokens.len() && tokens[end].kind != TokenKind::Semicolon {
        end += 1;
    }
    finish_coproc_command(command, tokens, end)
}

/// The parse-error node GNU reports for a `!` where the coproc
/// grammar admits no pipeline modifier (body position, or second
/// word of the simple command). The executor reports it as
/// `syntax error near unexpected token `!'` and aborts with
/// status 2. The rest of the offending construct (up to the next
/// command boundary) is swallowed so parsing resumes cleanly at
/// the next command.
/// A1 F06: the error node for a function definition offered as a coproc
/// body — same __RUBASH_PARSE_ERROR_NEAR__ plumbing as coproc_bang_error,
/// blaming the `)` of the `()` pair (GNU's blamed token for the unnamed
/// spelling).
pub(super) fn coproc_funcdef_error(
    tokens: &[Token],
    start: usize,
    paren: usize,
) -> (CommandNode, usize) {
    let mut command = CommandNode::new();
    command.line = tokens.get(start).map(|t| t.position);
    command.logical_line = tokens.get(start).map(|t| t.logical_line);
    command.insert_assignment(
        "__RUBASH_PARSE_ERROR_NEAR__".to_string(),
        format!(
            "){}{}",
            crate::executor::markers::PARSE_ERROR_FIELD_SEP,
            tokens[paren].position,
        ),
    );
    command.insert_assignment(
        "__RUBASH_PARSE_SOURCE__".to_string(),
        offending_line_text(tokens, paren, None, 0),
    );
    let mut end = paren;
    while end < tokens.len() && tokens[end].kind != TokenKind::Semicolon {
        end += 1;
    }
    finish_coproc_command(command, tokens, end)
}

/// rubash#2890: the error node for an EMPTY brace-group coproc body
/// (`coproc { }`, `coproc NAME { }`). GNU's compound_list (parse.y:1262)
/// requires a non-empty list, so the parse fails at the closing `}' —
/// same __RUBASH_PARSE_ERROR_NEAR__ plumbing as coproc_funcdef_error,
/// blaming the `}' token (for the folded single-token spelling, the
/// brace-group token itself). Consumption ends just past the `}'.
pub(super) fn coproc_empty_brace_body_error(
    tokens: &[Token],
    start: usize,
    close: usize,
) -> (CommandNode, usize) {
    let mut command = CommandNode::new();
    command.line = tokens.get(start).map(|t| t.position);
    command.logical_line = tokens.get(start).map(|t| t.logical_line);
    command.insert_assignment(
        "__RUBASH_PARSE_ERROR_NEAR__".to_string(),
        format!(
            "}}{}{}",
            crate::executor::markers::PARSE_ERROR_FIELD_SEP,
            tokens[close].position,
        ),
    );
    command.insert_assignment(
        "__RUBASH_PARSE_SOURCE__".to_string(),
        offending_line_text(tokens, close, None, 0),
    );
    finish_coproc_command(command, tokens, close + 1)
}

pub(super) fn coproc_bang_error(
    tokens: &[Token],
    start: usize,
    bang: usize,
) -> (CommandNode, usize) {
    let mut command = CommandNode::new();
    command.line = tokens.get(start).map(|t| t.position);
    command.logical_line = tokens.get(start).map(|t| t.logical_line);
    command.insert_assignment(
        "__RUBASH_PARSE_ERROR_NEAR__".to_string(),
        format!(
            "!{}{}",
            crate::executor::markers::PARSE_ERROR_FIELD_SEP,
            tokens[bang].position,
        ),
    );
    command.insert_assignment(
        "__RUBASH_PARSE_SOURCE__".to_string(),
        offending_line_text(tokens, bang, None, 0),
    );
    let mut end = bang;
    while end < tokens.len() && tokens[end].kind != TokenKind::Semicolon {
        end += 1;
    }
    finish_coproc_command(command, tokens, end)
}
