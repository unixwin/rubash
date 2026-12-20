//! EOF compound-opener diagnostics, mismatched-closer detection, and dangling-redirect helpers.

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

/// The syntax-error token of a failed `while`/`until` head (rubash#2087):
/// the first token that cannot continue the condition compound_list —
/// either a closer owned by another frame (first_mismatched_closer,
/// seeded with the loop frame) or the first `done` at compound depth
/// zero, which arrived where the grammar requires `do` (the walk mirrors
/// find_loop_do's boundary-stack scan, so `done`s closing nested
/// constructs in the condition are skipped). None ⇒ every `done` in the
/// stream is nested and the input truly ended inside the condition.
pub(in super::super) fn loop_head_offender(
    tokens: &[Token],
    opener_index: usize,
    opener: &'static str,
) -> Option<usize> {
    // GNU parse.y:867-877: the condition is a compound_list, and a list
    // cannot BEGIN with a reserved word that starts no command — in
    // `while do done' the loop's own DO cannot double as the
    // condition's first token, and yyerror names `do' itself, where
    // the scans below would name the later `done' (rubash#2742).
    // Leading separators and `!'/`time' prefixes leave the head
    // position open; the first real token decides. (A first token
    // that starts a command — a word, a nested opener, a redirect —
    // ends the check: later `done's are the scans' business.)
    let mut head = opener_index + 1;
    loop {
        match tokens.get(head) {
            None => break,
            Some(token) if token.kind == TokenKind::Semicolon => head += 1,
            Some(token)
                if token.kind == TokenKind::Keyword
                    && matches!(token.value.as_str(), "!" | "time") =>
            {
                head += 1;
            }
            Some(token) => {
                if token.kind == TokenKind::Keyword
                    && command_boundary_keyword_allowed(tokens, head)
                    && matches!(
                        token.value.trim_end(),
                        "do" | "done" | "then" | "elif" | "else" | "fi" | "esac" | "}"
                    )
                {
                    return Some(head);
                }
                break;
            }
        }
    }
    let mismatched = first_mismatched_closer(&tokens[opener_index + 1..], opener)
        .map(|rel| opener_index + 1 + rel);
    let mut stack = Vec::new();
    let mut depth_zero_done = None;
    let mut index = opener_index + 1;
    while index < tokens.len() {
        if stack.is_empty()
            && command_boundary_keyword_allowed(tokens, index)
            && is_keyword(tokens, index, "done")
        {
            depth_zero_done = Some(index);
            break;
        }
        update_compound_boundary_stack(tokens, index, &mut stack);
        index += 1;
    }
    match (mismatched, depth_zero_done) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, done) => done,
    }
}

/// GNU parse.y if-compound grammar over a *failed* `if` parse: tracks the
/// `if` frame's position and returns the region index of the first token
/// the grammar rejects at its position (`if then; fi` → `then`, `if x; fi`
/// → `fi`, `if x; then y; done` → `done`), skipping nested compound
/// interiors. Phase keywords (`then`/`elif`/`else`/`fi`) are legal only
/// after a `;` separator and only when the current phase already saw a
/// command — that is exactly the condition GNU's list/term rules require.
/// None ⇒ input truly ended inside the `if` (an EOF error).
pub(in super::super) fn if_frame_offender(region: &[Token]) -> Option<usize> {
    let mut stack: Vec<&'static str> = vec!["if"];
    let mut in_condition = true;
    let mut expect_command = true;
    let mut phase_has_command = false;
    for (index, token) in region.iter().enumerate() {
        if stack.len() == 1 && token.kind == TokenKind::Semicolon {
            if expect_command {
                // GNU parse.y linebreak: newline_list folds any run of
                // newlines between list terms — `if x\n\ny\nthen` is
                // legal, and a comment-only line contributes nothing but
                // its newline. Only a literal `;` with no command before
                // it offends (`if ;`, `if x; ;`).
                if token.line_break {
                    continue;
                }
                return Some(index); // `if ;`, `if x; ;`, `if x; then ;`
            }
            expect_command = true;
            continue;
        }
        if token.kind == TokenKind::Keyword {
            let value = token.value.trim_end();
            // A folded arithmetic command is a COMMAND, never a phase
            // keyword: the parse_dparen fold keeps the whole `((…))' in
            // a single Keyword token (the same shape
            // push_unexpected_token_error_named special-cases for
            // rubash#3204), and GNU's grammar accepts it wherever a
            // command is accepted (parse.y:1203 arith_command). The
            // phase-keyword legality check below would otherwise blame
            // it as the offender — `if ((1))' at EOF named `((1))'
            // instead of the `if' EOF report (rubash#3184). At our own
            // frame level it plays the word token's role: the phase's
            // command.
            if token.value.starts_with("((") && token.value.ends_with("))") {
                if stack.len() == 1 {
                    expect_command = false;
                    phase_has_command = true;
                }
                continue;
            }
            // A compound command opener at our own frame level starts a
            // command (`if (x); fi` ⇒ the missing `then` blames `fi`).
            if stack.len() == 1 {
                match value {
                    "(" | "if" | "for" | "while" | "until" | "select" | "case" => {
                        expect_command = false;
                        phase_has_command = true;
                    }
                    _ => {}
                }
            }
            if value.starts_with('{') {
                if stack.len() == 1 {
                    expect_command = false;
                    phase_has_command = true;
                }
                if !value.ends_with('}') {
                    stack.push("{");
                }
                continue;
            }
            match value {
                "(" => {
                    stack.push("(");
                    continue;
                }
                "if" => {
                    stack.push("if");
                    continue;
                }
                "for" | "while" | "until" | "select" => {
                    stack.push(match value {
                        "for" => "for",
                        "while" => "while",
                        "until" => "until",
                        _ => "select",
                    });
                    continue;
                }
                "case" => {
                    stack.push("case");
                    continue;
                }
                _ => {}
            }
            // Closers pop matching nested frames; our own `fi` is itself
            // the offender because this parse already failed (GNU rejects
            // the `fi` that arrives while the structure is still broken).
            match value {
                ")" => {
                    if matches!(stack.last(), Some(&"(")) {
                        stack.pop();
                    } else if !matches!(stack.last(), Some(&"case")) {
                        return Some(index);
                    }
                    continue;
                }
                "fi" => {
                    if stack.len() > 1 && matches!(stack.last(), Some(&"if")) {
                        stack.pop();
                    } else {
                        return Some(index);
                    }
                    continue;
                }
                "done" => {
                    if matches!(stack.last(), Some(&"for" | &"while" | &"until" | &"select")) {
                        stack.pop();
                    } else {
                        return Some(index);
                    }
                    continue;
                }
                "esac" => {
                    if matches!(stack.last(), Some(&"case")) {
                        stack.pop();
                    } else {
                        return Some(index);
                    }
                    continue;
                }
                "}" => {
                    if matches!(stack.last(), Some(&"{")) {
                        stack.pop();
                    } else {
                        return Some(index);
                    }
                    continue;
                }
                ";;" | ";&" | ";;&" => {
                    if !matches!(stack.last(), Some(&"case")) {
                        return Some(index);
                    }
                    continue;
                }
                _ => {}
            }
            if stack.len() != 1 {
                continue;
            }
            // Command-position modifiers GNU accepts before a command word.
            if matches!(value, "time" | "!") {
                expect_command = false;
                phase_has_command = true;
                continue;
            }
            if expect_command {
                // A phase keyword is legal after `;` only when the phase
                // already contains a command; every other keyword here is
                // the offender.
                let legal = match value {
                    "then" => in_condition && phase_has_command,
                    "elif" | "else" => !in_condition && phase_has_command,
                    _ => false,
                };
                if !legal {
                    return Some(index);
                }
            } else {
                // Argument position: a reserved word carries force only
                // where a command is expected (GNU parse.y
                // CHECK_FOR_RESERVED_WORD, parse.y:3168) — after a
                // command word it is an ordinary argument, so the
                // condition of `if true then echo hi; fi' is the single
                // command `true then echo hi' and the failure surfaces
                // at the `fi' that arrived where THEN was expected
                // (rubash#2741). The phase state does not change.
                continue;
            }
            match value {
                "then" => in_condition = false,
                "elif" => in_condition = true,
                _ => {}
            }
            expect_command = true;
            phase_has_command = false;
            continue;
        }
        if stack.len() == 1 {
            expect_command = false;
            phase_has_command = true;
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
