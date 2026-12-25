//! Unclosed-compound stack and EOF line-tracking helpers for parser error nodes.

use super::*;

/// The innermost still-open compound in `region`, modelling GNU's
/// compoundcmd_lineno stack (parse.y:344-358): `(` `{` if for while until
/// select case push; their closers pop only a matching top, so a `)` inside
/// an unclosed `case` pattern list never pops a subshell.
pub(super) fn innermost_unclosed_compound(region: &[Token]) -> Option<(String, usize)> {
    let mut stack: Vec<(&'static str, usize)> = Vec::new();
    for token in region {
        // rubash#1721: structural keywords only (see
        // Token::structural_keyword) — an argument-position keyword
        // word (`command -vkb if' in a case clause) is not an open
        // compound and must not be named as the unclosed one.
        if !token.structural_keyword() {
            continue;
        }
        let value = token.value.trim_end();
        // A collapsed `{...}` keyword token is a complete group; a `{`-token
        // that does not end with `}` swallowed the rest of the input and is
        // by construction the innermost opener.
        if value.starts_with('{') {
            if !value.ends_with('}') {
                stack.push(("{", token.position));
            }
            continue;
        }
        match value {
            "(" => stack.push(("(", token.position)),
            ")" => {
                if matches!(stack.last(), Some(("(", _))) {
                    stack.pop();
                }
            }
            "if" => stack.push(("if", token.position)),
            "fi" => {
                if matches!(stack.last(), Some(("if", _))) {
                    stack.pop();
                }
            }
            "for" | "while" | "until" | "select" => {
                stack.push((
                    match value {
                        "for" => "for",
                        "while" => "while",
                        "until" => "until",
                        _ => "select",
                    },
                    token.position,
                ));
            }
            "done" => {
                if matches!(
                    stack.last(),
                    Some(("for" | "while" | "until" | "select", _))
                ) {
                    stack.pop();
                }
            }
            "case" => stack.push(("case", token.position)),
            "esac" => {
                if matches!(stack.last(), Some(("case", _))) {
                    stack.pop();
                }
            }
            _ => {}
        }
    }
    stack
        .last()
        .map(|(name, line)| ((*name).to_string(), *line))
}

/// GNU parse.y:6890-6901 EOF reporting for an unclosed `{` group (plain
/// `{ cmd` or a function body `name() { cmd`): "unexpected end of file from
/// `X' command on line N" names the INNERMOST unclosed compound, and pending
/// heredocs already warned during the parse (make_cmd.c:626).
///
/// `brace_index` points at either a bare `{` keyword token (body is the
/// following tokens) or a collapsed `{ ...` keyword token the lexer emitted
/// when an unclosed group swallowed the rest of the input — the swallowed
/// text is retokenized so inner compounds and heredocs are still seen.
pub(in crate::parser) fn unclosed_brace_eof_node(
    tokens: &[Token],
    brace_index: usize,
    diagnostic_text: Option<&str>,
    line_offset: usize,
) -> CommandNode {
    let brace = &tokens[brace_index];
    let brace_line = brace.position;
    let inner_text = brace
        .value
        .strip_prefix('{')
        .filter(|_| brace.value.trim_end() != "{")
        .unwrap_or("");

    // Region tokens for the innermost-compound and heredoc scans, mapped to
    // absolute script lines.
    let region_owned;
    let region: &[Token] = if inner_text.is_empty() {
        &tokens[brace_index + 1..]
    } else {
        // rubash#1544: folded-body re-lex under the fold pass's posix
        // mode, locked (see Token::posix_gate).
        let mut inner = crate::lexer::tokenize_locked_body(inner_text, brace.posix_gate);
        for token in inner.iter_mut() {
            token.position = token.position + brace_line - 1;
            // rubash#3028: the end line shifts in lockstep (it defaults
            // to the fragment-relative position, like `position`).
            token.end_position = token.end_position + brace_line - 1;
            // rubash#3605: the heredoc gather end line too.
            token.heredoc_end_line = token.heredoc_end_line.map(|line| line + brace_line - 1);
        }
        region_owned = inner;
        &region_owned
    };

    // GNU reports the error at line_number once EOF is reached: one past the
    // last physical line, plus one more when a trailing unquoted backslash
    // forced a continuation read that hit EOF (eval `X() { (a)>\'`).
    let last_line = if inner_text.is_empty() {
        region
            .iter()
            .map(token_last_consumed_line)
            .max()
            .unwrap_or(brace_line)
    } else {
        // The swallowed text IS the consumed tail: a final `\n' completes
        // its line rather than starting a new one.
        brace_line
            + inner_text
                .matches('\n')
                .count()
                .saturating_sub(usize::from(inner_text.ends_with('\n')))
    };
    let continuation = if inner_text.is_empty() {
        false
    } else {
        inner_text.trim_end_matches([' ', '\t']).ends_with('\\')
    };
    // niubash#482: a stray closer inside the never-closed `{` is GNU's
    // `syntax error near unexpected token `X'' at that token — the same
    // foreign-closer verdict the if/loop EOF arms already report — not
    // the end-of-file diagnostic (`{ echo c\n)` names `)', not the EOF).
    // rubash#3405: a dangling redirection in the region is the same
    // class of token-level verdict; the earlier offending token wins.
    if let Some(node) = preempting_token_error_node(region, "{", diagnostic_text, line_offset) {
        return node;
    }
    compound_eof_error_node("{", brace_line, region, last_line, continuation)
}

/// `name() (` with no closing `)`: the same EOF reporting names the `(`.
pub(in crate::parser) fn unclosed_paren_eof_node(
    tokens: &[Token],
    paren_index: usize,
    diagnostic_text: Option<&str>,
    line_offset: usize,
) -> CommandNode {
    let paren_line = tokens[paren_index].position;
    let region = &tokens[paren_index + 1..];
    // Same foreign-closer family as the `{` arm: `fi`/`}`/`;;` reaching an
    // open `(` is a mismatched-closer diagnostic, not EOF (niubash#482);
    // a dangling redirection preempts by the same token order
    // (rubash#3405).
    if let Some(node) = preempting_token_error_node(region, "(", diagnostic_text, line_offset) {
        return node;
    }
    let last_line = region
        .iter()
        .map(token_last_consumed_line)
        .max()
        .unwrap_or(paren_line);
    compound_eof_error_node("(", paren_line, region, last_line, false)
}

/// The last physical input line a region token consumed. `position` is
/// only the token's first line: a line-break `;' that swallowed a `\n\n'
/// tail ends at `end_position` (the physical line of its last byte), and
/// a heredoc body's gather ran to `heredoc_end_line` even though its
/// `position` stays at the `<<' line to feed the `at line N' warning
/// (rubash#3605). GNU's EOF report counts every physical line the reader
/// consumed before the failed fetch — parse.y:2504's per-line bump plus
/// the final exhaustion read — so the last consumed line is the max over
/// all three stamps.
pub(super) fn token_last_consumed_line(token: &Token) -> usize {
    token
        .position
        .max(token.end_position)
        .max(token.heredoc_end_line.unwrap_or(0))
}

pub(super) fn eof_line_extra(last_line: usize, continuation: bool) -> usize {
    last_line + 1 + usize::from(continuation)
}

/// Whether the token region ends with a continuation pending at end of
/// input: the last token's raw ends in an odd run of backslashes (the
/// lexer surfaces a dangling `\` as its own token or as a word tail).
/// Heredoc bodies are literal text — a trailing backslash there is
/// data the reader never treats as a continuation.
pub(super) fn region_ends_with_continuation(region: &[Token]) -> bool {
    let Some(last) = region.last() else {
        return false;
    };
    if last.kind == TokenKind::HereDocBody {
        return false;
    }
    let trailing = last
        .raw
        .bytes()
        .rev()
        .take_while(|byte| *byte == b'\\')
        .count();
    trailing % 2 == 1
}
