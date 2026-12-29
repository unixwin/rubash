use super::super::*;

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
pub(in crate::parser::parse_loop) fn dangling_redirect_in_region(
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
        if let Some(node) = crate::parser::parse_loop::token_actions::missing_redirect_target_node(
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

pub(in crate::parser::parse_loop) fn compound_eof_error_node(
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
