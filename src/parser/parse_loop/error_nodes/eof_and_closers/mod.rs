//! EOF compound-opener diagnostics, mismatched-closer detection, and dangling-redirect helpers.

mod offenders;

pub(in crate::parser::parse_loop) use offenders::{if_frame_offender, loop_head_offender};

use super::*;

/// `if`/`while`/`until`/`for`/`select`/`case` opener whose closer never
/// arrives before end of input. GNU parse.y (yyerror EOF path,
/// parse.y:6890-6901) reports the innermost open compound via
/// compoundcmd_lineno: "unexpected end of file from `X' command on line N".
/// Callers have already confirmed the matching closer is absent from the
/// remaining stream, so `opener` is the outermost unclosed frame and
/// `region` still exposes any deeper nested opener.
pub(in crate::parser) fn unclosed_keyword_eof_node(
    tokens: &[Token],
    opener_index: usize,
    opener: &'static str,
    diagnostic_text: Option<&str>,
    line_offset: usize,
) -> CommandNode {
    let opener_line = tokens[opener_index].position;
    let region = &tokens[opener_index + 1..];
    // rubash#3405: a dangling redirection inside the compound is a
    // token-level verdict GNU's parse dies on before input ends
    // (`while true; do >' names `newline', not the `while' EOF form).
    // Foreign closers keep their existing caller-side routing
    // (first_mismatched_closer / the head-offender scans), so only the
    // dangling scan is consulted here.
    if let Some((_, node)) = dangling_redirect_in_region(region, diagnostic_text, line_offset) {
        return node;
    }
    let last_line = region
        .iter()
        .map(token_last_consumed_line)
        .max()
        .unwrap_or(opener_line);
    compound_eof_error_node(opener, opener_line, region, last_line, false)
}

/// GNU parse.y reserved-word grammar: while a keyword compound frame is
/// open, the only legal closer is that frame's own terminator. A
/// `fi`/`done`/`esac`/`}`/`)`/`;;`-family token arriving for a different
/// frame is a `syntax error near unexpected token 'X'` at that token, not
/// an EOF diagnostic (`if x; then y; done` reports `done`, not a missing
/// `fi`). Seeded with the opener being reported; returns the first
/// mismatched closer in `region`, or None when input truly ran out.
pub(in crate::parser) fn first_mismatched_closer(
    region: &[Token],
    opener: &'static str,
) -> Option<usize> {
    let mut stack: Vec<&'static str> = vec![opener];
    for (region_index, token) in region.iter().enumerate() {
        // rubash#1721: structural keywords only (see
        // Token::structural_keyword) — argument-position keyword words
        // neither open frames nor count as mismatched closers.
        if !token.structural_keyword() {
            continue;
        }
        let value = token.value.trim_end();
        // Same collapsed-`{` rule as innermost_unclosed_compound.
        if value.starts_with('{') {
            if !value.ends_with('}') {
                stack.push("{");
            }
            continue;
        }
        match value {
            "(" => stack.push("("),
            "if" => stack.push("if"),
            "for" | "while" | "until" | "select" => stack.push(match value {
                "for" => "for",
                "while" => "while",
                "until" => "until",
                _ => "select",
            }),
            "case" => stack.push("case"),
            ")" => {
                if matches!(stack.last(), Some(&"(")) {
                    stack.pop();
                } else if !token.case_pattern_close {
                    // niubash#482: `)`s that closed a case pattern list
                    // carry the lexer's case_pattern_close stamp (the
                    // PST_CASEPAT region); an unflagged `)` is a stray
                    // close — also inside a `case` BODY (GNU 5.3: `case x
                    // in\na) e\n)` reports `unexpected token `)'').
                    return Some(region_index);
                }
            }
            "fi" => {
                if matches!(stack.last(), Some(&"if")) {
                    stack.pop();
                } else {
                    return Some(region_index);
                }
            }
            "done" => {
                if matches!(stack.last(), Some(&"for" | &"while" | &"until" | &"select")) {
                    stack.pop();
                } else {
                    return Some(region_index);
                }
            }
            "esac" => {
                if matches!(stack.last(), Some(&"case")) {
                    stack.pop();
                } else {
                    return Some(region_index);
                }
            }
            "}" => {
                if matches!(stack.last(), Some(&"{")) {
                    stack.pop();
                } else {
                    return Some(region_index);
                }
            }
            ";;" | ";&" | ";;&" if !matches!(stack.last(), Some(&"case")) => {
                return Some(region_index);
            }
            _ => {}
        }
    }
    None
}

/// Physical input line containing `tokens[index]` — verbatim from the
/// original source when available (GNU parse.y y.error echoes the line as
/// read), else reconstructed from same-line token raws. `line_offset` is
/// the caller's line shift (`ParseLoopOptions::source_line_offset`), so
/// the line within `source` is `position - line_offset`.
pub(in crate::parser) fn offending_line_text(
    tokens: &[Token],
    index: usize,
    source: Option<&str>,
    line_offset: usize,
) -> String {
    if let Some(text) = source {
        if let Some(line) = tokens[index]
            .position
            .checked_sub(line_offset)
            .and_then(|line_in_text| source_line_by_number(text, line_in_text))
        {
            return line;
        }
    }
    let line = tokens[index].position;
    let mut start = index;
    while start > 0 && tokens[start - 1].position == line {
        start -= 1;
    }
    let mut text = tokens[start].raw.clone();
    let mut prev_end = tokens[start].column + tokens[start].raw.len();
    for token in &tokens[start + 1..] {
        if token.position != line {
            break;
        }
        // A line-break Semicolon is the physical NEWLINE (GNU read_token
        // returns a newline token), never source text on this line — echoing its
        // synthesized `;' raw appended a stray semicolon to the offending
        // line (`done;' for a bare `done' line, rubash#327 wording note).
        if token.kind == TokenKind::Semicolon && token.line_break {
            break;
        }
        if token.column > prev_end {
            text.push(' ');
        }
        text.push_str(&token.raw);
        prev_end = token.column + token.raw.len();
    }
    text
}

/// `syntax error near unexpected token 'X'` reported AT the line of X
/// with that physical input line echoed — the shape GNU's yyerror produces
/// when a closer arrives inside the wrong compound frame (`if x; then y;
/// done` reports `done` at done's line).
pub(in crate::parser) fn mismatched_closer_node(
    tokens: &[Token],
    bad_index: usize,
    diagnostic_text: Option<&str>,
    line_offset: usize,
) -> CommandNode {
    let bad = &tokens[bad_index];
    let mut command = CommandNode::new();
    command.line = Some(bad.position);
    command.insert_assignment(
        "__RUBASH_PARSE_ERROR_NEAR__".to_string(),
        format!(
            "{}{}{}",
            bad.value.trim_end(),
            PARSE_ERROR_FIELD_SEP,
            bad.position
        ),
    );
    command.insert_assignment(
        "__RUBASH_PARSE_SOURCE__".to_string(),
        offending_line_text(tokens, bad_index, diagnostic_text, line_offset),
    );
    command
}

/// The token-level verdict that preempts an unclosed compound's
/// end-of-file report, if the region carries one. GNU's
/// report_syntax_error (parse.y:6833) has two disjoint exits: at a
/// concrete token (current_token != 0, EOF_Reached == 0,
/// parse.y:6852-6865) it prints the near-token form, and only when
/// the parse survives to exhaustion does the EOF branch
/// (parse.y:6890-6901) report the open compound. A parse therefore
/// dies on the FIRST token-level error in the stream — between the
/// region's mismatched closer and its first dangling redirection,
/// whichever offending token comes earlier wins (rubash#3405).
pub(in crate::parser) fn preempting_token_error_node(
    region: &[Token],
    opener: &'static str,
    diagnostic_text: Option<&str>,
    line_offset: usize,
) -> Option<CommandNode> {
    let mismatched = first_mismatched_closer(region, opener);
    let dangling = dangling_redirect_in_region(region, diagnostic_text, line_offset);
    match (mismatched, dangling) {
        (Some(rel), Some((offending, _))) if offending > rel => Some(mismatched_closer_node(
            region,
            rel,
            diagnostic_text,
            line_offset,
        )),
        (_, Some((_, node))) => Some(node),
        (Some(rel), None) => Some(mismatched_closer_node(
            region,
            rel,
            diagnostic_text,
            line_offset,
        )),
        (None, None) => None,
    }
}

/// The first dangling redirection in `region`: a redirect operator
/// whose WORD operand never arrives (GNU parse.y:532 `redirection:
/// '>' WORD` and its sibling productions). report_syntax_error
/// (parse.y:6833) fires at the token that follows the operator — the
/// newline at end of input, a `;', a closer — DURING the parse, so
/// when input ends inside an unclosed compound whose region carries
/// such an operator, the near-token verdict precedes every
/// end-of-file report for the compound (parse.y:6890-6901 is only
/// reached when yyparse survives to EOF): `X() { (a)>` reports
/// `syntax error near unexpected token \`newline'', never the
/// unclosed-`{' EOF form (rubash#3405).
///
/// Returns the region index of the OFFENDING token (the operator's
/// successor, or the operator itself when it is the region's last
/// token) alongside the error node, so callers can order the verdict
/// against a mismatched closer in the same region — GNU's reader
/// meets whichever comes first in the token stream.
///
/// A continuation pending at end of input suppresses a candidate on
/// the region's last line: the newline that would offend was elided
/// by the trailing backslash and never reached the grammar
/// (`X() { (a)>\` at EOF keeps the compound-EOF report, the
/// rubash#3183-locked exception). A candidate on an earlier line
/// stands — its newline was real. An operator glued to a following
/// `(` is a process-substitution introducer, not a redirection
/// awaiting its operand (`echo <(x)` is a word, `echo > (x)` is the
/// error), so the glued pair is skipped.
pub(in super::super) fn dangling_redirect_in_region(
    region: &[Token],
    diagnostic_text: Option<&str>,
    line_offset: usize,
) -> Option<(usize, CommandNode)> {
    let continuation = region_ends_with_continuation(region);
    let last_line = region.iter().map(|token| token.position).max().unwrap_or(0);
    for (index, token) in region.iter().enumerate() {
        if !matches!(
            token.kind,
            TokenKind::RedirectIn
                | TokenKind::RedirectOut
                | TokenKind::Append
                | TokenKind::RedirectErr
                | TokenKind::RedirectErrAppend
                | TokenKind::HereDoc
                | TokenKind::HereString
        ) {
            continue;
        }
        if region.get(index + 1).is_some_and(|next| {
            next.kind == TokenKind::Keyword
                && next.value == "("
                && next.column == token.column + token.raw.len()
        }) {
            continue;
        }
        if continuation && token.position >= last_line {
            continue;
        }
        if let Some(node) = super::super::token_actions::missing_redirect_target_node(
            region,
            index,
            diagnostic_text,
            line_offset,
        ) {
            let offending = if index + 1 < region.len() {
                index + 1
            } else {
                index
            };
            return Some((offending, node));
        }
    }
    None
}

pub(in super::super) fn compound_eof_error_node(
    opener: &str,
    open_line: usize,
    region: &[Token],
    last_line: usize,
    continuation_hint: bool,
) -> CommandNode {
    // GNU's reader counts one more line when input ends with a
    // continuation pending: shell_getc's string-input exhaustion bumps
    // line_number before the EOF report (parse.y:2504 region), so EVERY
    // compound-EOF arm reports last_line + 2 when the final token is a
    // dangling backslash, not just the collapsed-brace arm that used to
    // compute this from its swallowed text (rubash#3183: `if true;
    // then \', `g() { \' and `( \' all gain the line). The brace arm's
    // text-derived signal survives as the hint; the region's last token
    // is the general evidence (an odd trailing backslash run — an
    // escaped `\\' is data, not a continuation).
    let continuation = continuation_hint || region_ends_with_continuation(region);
    let eof_line = eof_line_extra(last_line, continuation);
    let (name, name_line) =
        innermost_unclosed_compound(region).unwrap_or_else(|| (opener.to_string(), open_line));

    // Heredocs still pending when EOF hit already warned during the GNU
    // parse: pair `<<` delimiters with body tokens exactly like the subshell
    // path, and warn for a `<<` whose body read never even produced a token.
    let mut pending_delimiters: std::collections::VecDeque<(String, usize)> =
        std::collections::VecDeque::new();
    let mut warned: Vec<(String, usize, usize)> = Vec::new();
    for (index, token) in region.iter().enumerate() {
        if token.kind == TokenKind::HereDoc {
            let delimiter = region
                .get(index + 1)
                .map(|next| next.value.clone())
                .unwrap_or_default();
            pending_delimiters.push_back((delimiter, token.position));
            continue;
        }
        if token.kind != TokenKind::HereDocBody {
            continue;
        }
        let (delimiter, _here_line) = pending_delimiters.pop_front().unwrap_or_default();
        let gather_line = token.position;
        let body = token
            .value
            .strip_prefix(crate::lexer::QUOTED_HEREDOC_MARKER)
            .unwrap_or(token.value.as_str());
        let unterminated = body.starts_with(DATA_DOLLAR);
        let body = body
            .strip_prefix(DATA_DOLLAR)
            .or_else(|| body.strip_prefix(crate::executor::markers::HEREDOC_WARNED_BODY_PREFIX))
            .unwrap_or(body);
        let body_lines = body.lines().count();
        // Prefer the lexer's physical end line: an unquoted delimiter joins
        // `\<newline>` pairs while collecting, so stored newlines can
        // undercount the physical lines consumed (rubash#1028).
        let consumed_last = token
            .heredoc_end_line
            .unwrap_or_else(|| gather_line + body_lines + usize::from(!unterminated));
        if unterminated {
            warned.push((delimiter, gather_line, consumed_last));
        }
    }
    // A `<<` with no body token at all gathered at the last input line and
    // warned there (GNU make_cmd.c gather at EOF: `f() { cat <<EOF` warns
    // "at line 4" at prefix line 4).
    for (delimiter, here_line) in pending_delimiters {
        warned.push((
            delimiter,
            last_line.max(here_line),
            last_line.max(here_line),
        ));
    }

    let mut command = CommandNode::new();
    command.line = Some(open_line);
    command.insert_assignment(
        "__RUBASH_PARSE_ERROR__".to_string(),
        "unexpected end of file".to_string(),
    );
    command.insert_assignment(
        "__RUBASH_PARSE_ERROR_EOF_COMPOUND__".to_string(),
        format!("{name}{PARSE_ERROR_FIELD_SEP}{name_line}{PARSE_ERROR_FIELD_SEP}{eof_line}"),
    );
    for (warn_index, (delimiter, at_line, warn_line)) in warned.iter().enumerate() {
        command.insert_assignment(
            format!("__RUBASH_PARSE_ERROR_HD_WARN_{warn_index}__"),
            format!(
                "{delimiter}{PARSE_ERROR_FIELD_SEP}{at_line}{PARSE_ERROR_FIELD_SEP}{warn_line}"
            ),
        );
    }
    command
}
