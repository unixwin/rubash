use super::super::*;
use crate::lexer::{Token, TokenKind};

pub(super) fn parse_select_body_commands(tokens: &[Token]) -> Vec<CommandNode> {
    parse(tokens)
        .commands
        .into_iter()
        .filter(|command| !command_is_empty(command))
        .collect()
}

pub(super) fn build_keyword_metadata(token: &Token) -> Box<WordMetadata> {
    Box::new(build_word_metadata(0, &token.value, &token.raw))
}

/// The `syntax error near unexpected token' node for a token that
/// breaks the `select` head's grammar at its position (rubash#2087) —
/// the same `__RUBASH_PARSE_ERROR_NEAR__` encoding as the `(`-in-list
/// node above: the spec carries the offending token and ITS line, the
/// source assignment echoes its physical line.
pub(super) fn head_unexpected_token_node(
    tokens: &[Token],
    start: usize,
    bad_index: usize,
    source: Option<&std::rc::Rc<str>>,
    source_line_offset: usize,
) -> (CommandNode, usize) {
    let token = &tokens[bad_index];
    let mut command = CommandNode::new();
    command.line = tokens.get(start).map(|token| token.position);
    command.insert_assignment(
        "__RUBASH_PARSE_ERROR_NEAR__".to_string(),
        format!(
            "{}{}{}",
            near_blame_text(token),
            crate::executor::markers::PARSE_ERROR_FIELD_SEP,
            token.position
        ),
    );
    command.insert_assignment(
        "__RUBASH_PARSE_SOURCE__".to_string(),
        super::super::parse_loop::offending_line_text(
            tokens,
            bad_index,
            source.map(|rc| &**rc),
            source_line_offset,
        ),
    );
    finish_compound_command(command, tokens, tokens.len())
}

pub(super) fn skip_newline_list(tokens: &[Token], mut index: usize) -> usize {
    while tokens
        .get(index)
        .is_some_and(|token| token.kind == TokenKind::Semicolon && token.line_break)
    {
        index += 1;
    }
    index
}

pub(super) fn select_brace_body_start(tokens: &[Token], index: usize) -> bool {
    tokens.get(index).is_some_and(|token| {
        (token.kind == TokenKind::Keyword
            && token.value.starts_with('{')
            && token.value.ends_with('}')
            && token.value.len() >= 2)
            || is_keyword(tokens, index, "{")
    })
}

pub(super) fn parse_select_brace_body(
    tokens: &[Token],
    index: usize,
) -> Option<(Vec<CommandNode>, usize)> {
    let token = tokens.get(index)?;
    if token.kind == TokenKind::Keyword
        && token.value.starts_with('{')
        && token.value.ends_with('}')
        && token.value.len() >= 2
    {
        let inner = token
            .value
            .trim_start_matches('{')
            .trim_end_matches('}')
            .trim();
        // rubash#1544: folded-body re-lex under the fold pass's posix
        // mode, locked (see Token::posix_gate).
        let body_tokens = crate::lexer::tokenize_locked_body(inner, token.posix_gate);
        return Some((parse_select_body_commands(&body_tokens), index + 1));
    }

    if !is_keyword(tokens, index, "{") {
        return None;
    }

    let i = matching_brace_group_end(tokens, index)?;

    Some((parse_select_body_commands(&tokens[index + 1..i]), i + 1))
}
