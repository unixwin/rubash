use super::super::parse_loop::{
    compound_body_parse_error, run_inline_section, ParseState, SectionOutcome, SectionStop,
};
use super::super::*;
use crate::lexer::Token;

pub(super) fn build_keyword_metadata(token: &Token) -> Box<WordMetadata> {
    Box::new(build_word_metadata(0, &token.value, &token.raw))
}

pub(super) fn condition_terminator_before(tokens: &[Token], then_index: usize) -> Option<String> {
    tokens
        .get(then_index.saturating_sub(1))
        .filter(|token| token.kind == crate::lexer::TokenKind::Semicolon)
        .map(|token| token.value.clone())
}

pub(super) fn condition_terminator_metadata_before(
    tokens: &[Token],
    then_index: usize,
) -> Option<Box<WordMetadata>> {
    tokens
        .get(then_index.saturating_sub(1))
        .filter(|token| token.kind == crate::lexer::TokenKind::Semicolon)
        .map(build_keyword_metadata)
}

pub(super) fn find_if_then(tokens: &[Token], start: usize) -> Option<usize> {
    let mut stack = Vec::new();
    let mut index = start;
    while index < tokens.len() {
        if stack.is_empty()
            && command_boundary_keyword_allowed(tokens, index)
            && is_keyword(tokens, index, "then")
        {
            return Some(index);
        }
        update_compound_boundary_stack(tokens, index, &mut stack);
        index += 1;
    }
    None
}

/// One `then`/`elif`/`else` body, parsed inline by the shared command
/// loop stopped at the section closers (`fi`/`done`/`esac` by value,
/// `elif`/`else` by keyword; `then` aborts the construct). GNU anchor:
/// parse.y:1037-1054 — the body is a compound_list shifted from the live
/// token stream, never re-scanned.
pub(super) fn parse_if_section_inline(
    tokens: &[Token],
    start: usize,
    state: &mut ParseState,
) -> Option<(Vec<CommandNode>, usize)> {
    match run_inline_section(tokens, state, start, SectionStop::IfBody) {
        SectionOutcome::Ended { body, index } => Some((non_empty_body(body), index)),
        // `then` where a body command was expected: the scanner's
        // return-None abort.
        SectionOutcome::AbortedThen => None,
        // EOF inside the section: the scanner's tokens.get(index)? -> None.
        SectionOutcome::Eof => None,
        // The body errored before its closer; recover the boundary the
        // slice scanner found (cold path — error sections are rare, and
        // the enclosing parse discards the construct via
        // compound_body_parse_error anyway).
        SectionOutcome::Errored { body } => {
            let body = non_empty_body(body);
            match scan_if_section_end(tokens, start) {
                Some(index) => Some((body, index)),
                // The scanner cannot place a boundary (input ran out,
                // or a `then' aborts its walk), but the body already
                // carries the parse error GNU's yyerror fired at — the
                // first offending token in stream order. Discarding it
                // let the caller's resync blame another token
                // (rubash#3184). Surface the body at end-of-input; the
                // caller returns the latched error itself.
                None if body
                    .iter()
                    .any(|command| compound_body_parse_error(command).is_some()) =>
                {
                    Some((body, tokens.len()))
                }
                None => None,
            }
        }
    }
}

/// The old parse_if_section boundary scan, kept only for the errored-body
/// fallback: finds where the section's closer sits regardless of the
/// parse error inside.
pub(super) fn scan_if_section_end(tokens: &[Token], start: usize) -> Option<usize> {
    let mut stack = Vec::new();
    let mut index = start;
    while index < tokens.len() {
        if stack.is_empty()
            && command_boundary_keyword_allowed(tokens, index)
            && matches!(tokens[index].value.as_str(), "fi" | "done" | "esac")
        {
            break;
        }
        if stack.is_empty()
            && command_boundary_keyword_allowed(tokens, index)
            && is_keyword(tokens, index, "then")
        {
            return None;
        }
        if stack.is_empty()
            && command_boundary_keyword_allowed(tokens, index)
            && (is_keyword(tokens, index, "elif") || is_keyword(tokens, index, "else"))
        {
            break;
        }
        update_compound_boundary_stack(tokens, index, &mut stack);
        index += 1;
    }

    tokens.get(index)?;
    Some(index)
}

pub(super) fn non_empty_body(body: Vec<CommandNode>) -> Vec<CommandNode> {
    body.into_iter()
        .filter(|command| !command_is_empty(command))
        .collect()
}
