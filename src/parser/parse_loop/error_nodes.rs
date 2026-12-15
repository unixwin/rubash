use super::super::*;
use super::{source_line_by_number, ParseState};
use crate::executor::markers::{DATA_DOLLAR, PARSE_ERROR_FIELD_SEP};
use crate::lexer::{Token, TokenKind};

pub(super) fn separator_lacks_preceding_command(
    tokens: &[Token],
    index: usize,
    floor: usize,
) -> bool {
    if index <= floor {
        return true;
    }
    match index.checked_sub(1) {
        None => true,
        Some(prev) => matches!(
            tokens[prev].kind,
            TokenKind::Semicolon
                | TokenKind::Background
                | TokenKind::Pipe
                | TokenKind::PipeErr
                | TokenKind::And
                | TokenKind::Or
                | TokenKind::RedirectIn
                | TokenKind::RedirectOut
                | TokenKind::RedirectErr
                | TokenKind::RedirectErrAppend
                | TokenKind::Append
                | TokenKind::HereDoc
                | TokenKind::HereString
        ),
    }
}

/// GNU parse.y reports `syntax error near unexpected token `X'' on the
/// offending token and echoes only that input line (yyerror + the current
/// input line), aborting the rest of the input.
pub(in crate::parser) fn push_unexpected_token_error(
    state: &mut ParseState,
    tokens: &[Token],
    i: usize,
) {
    push_unexpected_token_error_named(state, tokens, i, None);
}

/// Core of `push_unexpected_token_error`, reading the diagnostic context
/// from `ParseState` (`diagnostic_text`/`source_line_offset` are copied
/// from `ParseLoopOptions` at state init and never mutated), with an
/// explicit display name for the offending token — GNU names the virtual
/// `newline' token where its grammar expected `)' right after a shifted
/// function-head `(' (parse.y:1054 `WORD '(' ')'; `echo (' at end of input
/// reports `newline', not `(').
pub(in crate::parser) fn push_unexpected_token_error_named(
    state: &mut ParseState,
    tokens: &[Token],
    i: usize,
    name_override: Option<&str>,
) {
    // GNU reports the yacc token: the lexer keeps a whole `{ ...; }' brace
    // group in one token, but the grammar token is just `{'.
    let token_text = name_override.unwrap_or_else(|| {
        if tokens[i].value.starts_with('{') {
            "{"
        } else if tokens[i].kind == TokenKind::Keyword
            && tokens[i].value.starts_with("((")
            && tokens[i].value.ends_with("))")
        {
            // GNU's ARITH_CMD token string IS the arithmetic body:
            // parse_arith_cmd (parse.y:4963) stores the matched-pair
            // content as the token's word, so the error names the body —
            // `((1)) (( 2 + 3 ))' names ` 2 + 3 ', `((1)) ((x=1))' names
            // `x=1' — never the scanner's whole folded `((…))' text
            // (rubash#3204). The parse_dparen fold branch is the only
            // producer of a Keyword token with this value shape.
            &tokens[i].value[2..tokens[i].value.len() - 2]
        } else {
            tokens[i].value.as_str()
        }
    });
    state.current_cmd.insert_assignment(
        "__RUBASH_PARSE_ERROR__".to_string(),
        format!("unexpected token `{token_text}'"),
    );
    // GNU's parser aborts the input line at the error, so commands already
    // parsed from the same line never run (`{ a; } { b; }' does not run
    // `a').  Drop the trailing commands parsed from the offending line.
    // rubash#1481: "the same line" is the same PARSE UNIT — a compound
    // command spanning several physical lines is one command of the unit
    // whose terminator the offending token failed to be, so a command
    // whose span ENDS on the error line (a multi-line `if' whose `fi'
    // shares the line with the trailing word) is discarded too, even
    // though its start line is earlier. GNU parse.y shifts the whole
    // compound before yyerror, so its body never executes.
    let error_line = tokens[i].position;
    while state.ast.commands.last().is_some_and(|command| {
        command.line == Some(error_line)
            || command.line.is_some_and(|start| {
                start < error_line && command.end_line.is_some_and(|end| end >= error_line)
            })
            // rubash#385: the failed command may SPAN lines — the pipeline
            // whose first stage opened on an earlier line (`case x in\n
            // esac|y) ...`: yyerror discards the whole in-progress command,
            // so a stage still awaiting its continuation (pipe/and_or
            // linkage flag set) belongs to the discarded command whatever
            // its line. The flag is only ever set on a NON-final stage
            // (the stage after `|'/`&&' has not arrived), so completed
            // pipelines and and-or lists are never popped by this arm.
            || command.pipe.is_some()
            || command.and_or.is_some()
    }) {
        state.ast.commands.pop();
    }
    // GNU echoes only the offending input line, from its first
    // token, not the rest of the file (parse.y:6813-6824
    // print_offending_line prints the current `shell_input_line').
    // With the original text available (script driver, eval reparse)
    // echo that line verbatim; token reconstruction cannot recover the
    // original spacing. Token positions are absolute script LINES and
    // `source_line_offset` is the line shift the caller applied
    // (script_driver.rs `token.position += line_offset`), so the line
    // within the text is `position - offset`, 1-based — never a byte
    // offset (rubash#204: the old byte-offset read reported line N's
    // number with line 1's text).
    let verbatim = state.diagnostic_text.as_ref().and_then(|text| {
        let line_in_text = tokens[i].position.checked_sub(state.source_line_offset)?;
        source_line_by_number(text, line_in_text)
    });
    let source = verbatim.unwrap_or_else(|| {
        let line_number = tokens[i].position;
        let mut line_start = i;
        while line_start > state.section_token_start
            && tokens[line_start - 1].position == line_number
        {
            line_start -= 1;
        }
        let mut joined = tokens[line_start].raw.clone();
        for token in tokens[line_start + 1..].iter() {
            if token.position != line_number {
                break;
            }
            joined.push(' ');
            joined.push_str(&token.raw);
        }
        joined
    });
    state
        .current_cmd
        .insert_assignment("__RUBASH_PARSE_SOURCE__".to_string(), source);
    state.current_cmd.line = Some(error_line);
    state
        .ast
        .commands
        .push(std::mem::take(&mut state.current_cmd));
}

pub(super) fn push_parse_error_until(
    state: &mut ParseState,
    tokens: &[Token],
    start: usize,
    terminator: &str,
    message: &str,
) -> usize {
    state
        .current_cmd
        .insert_assignment("__RUBASH_PARSE_ERROR__".to_string(), message.to_string());
    let mut next_i = start + 1;
    while tokens.get(next_i).is_some() {
        let is_terminator = is_keyword(tokens, next_i, terminator);
        next_i += 1;
        if is_terminator {
            break;
        }
    }
    state
        .ast
        .commands
        .push(std::mem::take(&mut state.current_cmd));
    next_i
}

/// GNU parse.y:6890-6901: reaching EOF inside an unclosed `(` compound
/// command reports "unexpected end of file from `(' command on line N" from
/// the compoundcmd_lineno stack, not the generic near-EOF message.  Heredocs
/// still pending inside the failed region already issued their
/// "delimited by end-of-file" warnings during the parse (make_cmd.c:626), so
/// the details are carried to the executor on the error node.
pub(super) fn push_unclosed_paren_error(
    state: &mut ParseState,
    tokens: &[Token],
    start: usize,
) -> usize {
    // A `(` entered with a live prefix — assignments (`x=1 (a`) or a
    // redirection — is NOT a command-position compound: GNU's yacc shift
    // fails at the `(' itself when the group never closes (`syntax error
    // near unexpected token `('` + source echo, q-series probes, issue
    // #516), while a command-position `(` keeps the EOF report below.
    if !command_is_empty(&state.current_cmd) {
        push_unexpected_token_error(state, tokens, start);
        return start + 1;
    }
    let paren_line = tokens.get(start).map(|token| token.position).unwrap_or(1);
    // rubash#413: GNU's parser dies at the FIRST offending event inside the
    // unclosed `(`, not at EOF. Two such events precede the pure-EOF report
    // of parse.y:6892-6901 ("unexpected end of file from `(' command"):
    //
    //   (a) a word whose compound-assignment list never closed —
    //       parse_compound_assignment's clean-EOF arm (parse.y:7140-7152)
    //       reports `unexpected EOF while looking for matching `)'' at the
    //       list's open line and exits 1 (`(x=([)]`, `(( x=([))] ))`);
    //   (b) a command word directly after a nested subshell's closing `)` —
    //       the grammar's compound_list requires a separator between
    //       commands (parse.y:1097 subshell → parse.y:1252-1279
    //       compound_list), so the parser rejects the word:
    //       "syntax error near unexpected token `X'" plus the offending
    //       line echo (`((X=([a]))]`, `( (echo hi) x`).
    //
    // Scan left to right; the earliest event owns the diagnostic.
    // rubash#3405: a dangling redirection inside the unclosed `(` is the
    // same token-level verdict the keyword-EOF arms already report via
    // `dangling_redirect_in_region` (parse.y:532 `redirection: '>' WORD`
    // + parse.y:6833 report_syntax_error): the operator's successor —
    // `newline' at end of input, a closer, ... — is the first offending
    // token, and it preempts the pure-EOF report exactly when it precedes
    // every #413 event below. The scan returns whichever event its token
    // position reaches first, so the dangling candidate is consulted at
    // the top of each iteration by absolute token index.
    let (dangling_at, mut dangling_node) = match dangling_redirect_in_region(
        &tokens[start + 1..],
        state.diagnostic_text.as_deref(),
        state.source_line_offset,
    ) {
        Some((offending, node)) => (Some(start + 1 + offending), Some(node)),
        None => (None, None),
    };
    {
        let mut depth = 1usize;
        let mut scan = start + 1;
        while scan < tokens.len() {
            if dangling_at == Some(scan) {
                if let Some(node) = dangling_node.take() {
                    state.ast.commands.push(node);
                }
                return tokens.len();
            }
            let token = &tokens[scan];
            if token.compound_unclosed {
                state.current_cmd.line = Some(token.position);
                state.current_cmd.insert_assignment(
                    "__RUBASH_PARSE_ERROR_EOF_PAREN__".to_string(),
                    "unexpected EOF while looking for matching `)'".to_string(),
                );
                state
                    .ast
                    .commands
                    .push(std::mem::take(&mut state.current_cmd));
                return tokens.len();
            }
            if token.kind == TokenKind::Keyword && token.value == "(" {
                depth += 1;
            } else if token.kind == TokenKind::Keyword && token.value == ")" {
                if depth > 1 {
                    depth -= 1;
                    if let Some(next) = tokens.get(scan + 1) {
                        if matches!(next.kind, TokenKind::Word | TokenKind::Assignment) {
                            let mut command = CommandNode::new();
                            command.line = Some(next.position);
                            command.insert_assignment(
                                "__RUBASH_PARSE_ERROR_NEAR__".to_string(),
                                format!(
                                    "{raw}{PARSE_ERROR_FIELD_SEP}{}",
                                    next.position,
                                    raw = next.raw
                                ),
                            );
                            command.insert_assignment(
                                "__RUBASH_PARSE_SOURCE__".to_string(),
                                offending_line_text(
                                    tokens,
                                    scan + 1,
                                    state.diagnostic_text.as_deref(),
                                    state.source_line_offset,
                                ),
                            );
                            state.current_cmd = command;
                            state
                                .ast
                                .commands
                                .push(std::mem::take(&mut state.current_cmd));
                            return tokens.len();
                        }
                    }
                } else {
                    depth = depth.saturating_sub(1);
                }
            }
            scan += 1;
        }
    }
    // Pair each HereDocBody token with its `<<` delimiter word in emission
    // order: each `<<` pushes the following word and each body pops it.
    // The queue is fed from the whole token stream so a `<<` seen before
    // the `(` (e.g. `cat <<EOF && (`) still pairs its deferred body.
    let mut pending_delimiters: std::collections::VecDeque<String> =
        std::collections::VecDeque::new();
    let mut warned: Vec<(String, usize, usize)> = Vec::new();
    let mut last_line = paren_line;
    for (index, token) in tokens.iter().enumerate() {
        if token.kind == TokenKind::HereDoc {
            let delimiter = tokens
                .get(index + 1)
                .map(|next| next.value.clone())
                .unwrap_or_default();
            pending_delimiters.push_back(delimiter);
            continue;
        }
        if token.kind != TokenKind::HereDocBody {
            if index > start {
                last_line = last_line.max(token_last_consumed_line(token));
            }
            continue;
        }
        let delimiter = pending_delimiters.pop_front().unwrap_or_default();
        if index <= start {
            continue;
        }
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
        // A terminated or delimiter-prefixed `)` body also consumed the
        // delimiter line; an unterminated body ended at EOF on its last
        // body line. Prefer the lexer's physical end line: an unquoted
        // delimiter joins `\<newline>` pairs while collecting, so stored
        // newlines can undercount the physical lines consumed (rubash#1028).
        let consumed_last = token
            .heredoc_end_line
            .unwrap_or_else(|| gather_line + body_lines + usize::from(!unterminated));
        last_line = last_line.max(consumed_last);
        if unterminated {
            warned.push((delimiter, gather_line, consumed_last));
        }
    }
    let eof_line = last_line + 1;
    state.current_cmd.line = state.current_cmd.line.or(Some(paren_line));
    state.current_cmd.insert_assignment(
        "__RUBASH_PARSE_ERROR__".to_string(),
        "unexpected end of file".to_string(),
    );
    state.current_cmd.insert_assignment(
        "__RUBASH_PARSE_ERROR_EOF_SUBSHELL__".to_string(),
        format!("{paren_line}{PARSE_ERROR_FIELD_SEP}{eof_line}"),
    );
    for (warn_index, (delimiter, at_line, warn_line)) in warned.iter().enumerate() {
        state.current_cmd.insert_assignment(
            format!("__RUBASH_PARSE_ERROR_HD_WARN_{warn_index}__"),
            format!(
                "{delimiter}{PARSE_ERROR_FIELD_SEP}{at_line}{PARSE_ERROR_FIELD_SEP}{warn_line}"
            ),
        );
    }
    state
        .ast
        .commands
        .push(std::mem::take(&mut state.current_cmd));
    tokens.len()
}

/// The innermost still-open compound in `region`, modelling GNU's
/// compoundcmd_lineno stack (parse.y:344-358): `(` `{` if for while until
/// select case push; their closers pop only a matching top, so a `)` inside
/// an unclosed `case` pattern list never pops a subshell.
fn innermost_unclosed_compound(region: &[Token]) -> Option<(String, usize)> {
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
fn token_last_consumed_line(token: &Token) -> usize {
    token
        .position
        .max(token.end_position)
        .max(token.heredoc_end_line.unwrap_or(0))
}

fn eof_line_extra(last_line: usize, continuation: bool) -> usize {
    last_line + 1 + usize::from(continuation)
}

/// Whether the token region ends with a continuation pending at end of
/// input: the last token's raw ends in an odd run of backslashes (the
/// lexer surfaces a dangling `\` as its own token or as a word tail).
/// Heredoc bodies are literal text — a trailing backslash there is
/// data the reader never treats as a continuation.
fn region_ends_with_continuation(region: &[Token]) -> bool {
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

/// GNU error_token_from_text (parse.y:6772-6808): the token
/// report_syntax_error names when the grammar has no token text for
/// the failure — computed from the input line and the reader index
/// (the first character not yet consumed). The walk first steps back
/// over whitespace, fixes token_end one past the last character the
/// reader consumed, then walks back over non-break characters
/// (` \n\t;|&` are the breaks), landing ON the break character that
/// stops it — which therefore stays in the report when it is not
/// whitespace (`;' reports as `;', `;i<3)' keeps its leading `;').
/// One further character past the consumed run — the character AT
/// the reader index — joins the report through token_end when the
/// backward walk reaches it (the `(#' of `[[ a == (#i)bar]]').
pub(super) fn error_token_from_text(line: &str, index: usize) -> String {
    let t = line.as_bytes();
    let at = |i: usize| -> u8 { t.get(i).copied().unwrap_or(0) };
    let mut i = index.min(t.len());
    if i > 0 && at(i) == 0 {
        i -= 1;
    }
    while i > 0 && matches!(at(i), b' ' | b'\t' | b'\n') {
        i -= 1;
    }
    let token_end = if i > 0 { i + 1 } else { 0 };
    while i > 0 && !matches!(at(i), b' ' | b'\n' | b'\t' | b';' | b'|' | b'&') {
        i -= 1;
    }
    while i != token_end && matches!(at(i), b' ' | b'\t' | b'\n') {
        i += 1;
    }
    if token_end > 0 {
        String::from_utf8_lossy(&t[i..token_end]).into_owned()
    } else if i == 0 && token_end == 0 {
        // The one-character-token arm (parse.y:6800-6805).
        String::from_utf8_lossy(&t[..1.min(t.len())]).into_owned()
    } else {
        String::new()
    }
}

/// The near token GNU names for an arithmetic-`for' header whose
/// matched pair closed at a single `)' (rubash#2781): the reader
/// stopped just after that paren, so error_token_from_text runs over
/// the paren's line with the index one past it. The line text is the
/// parse's original input line when the caller carried it
/// (diagnostic_text), else the token reconstruction of that line —
/// the offset walk (leading_ws + raw per token of the line) must
/// agree with the chosen text at the paren byte; on disagreement the
/// reconstruction wins, since it is the text the offset was measured
/// against.
pub(super) fn arith_for_single_paren_near(
    state: &ParseState,
    tokens: &[Token],
    close: usize,
) -> String {
    let line_number = tokens[close].position;
    let mut rebuilt = String::new();
    let mut reader_index = 0usize;
    for (j, token) in tokens.iter().enumerate() {
        if token.position != line_number {
            continue;
        }
        rebuilt.push_str(&token.leading_ws);
        if j == close {
            reader_index = rebuilt.len() + token.raw.len();
        }
        rebuilt.push_str(&token.raw);
        if j == close {
            break;
        }
    }
    let line_text = state
        .diagnostic_text
        .as_ref()
        .and_then(|text| {
            line_number
                .checked_sub(state.source_line_offset)
                .and_then(|in_text| source_line_by_number(text, in_text))
        })
        .filter(|verbatim| {
            // The verbatim line must contain the close paren at the
            // measured index for the pair (text, index) to be sound.
            verbatim.as_bytes().get(reader_index.wrapping_sub(1)) == Some(&b')')
        })
        .unwrap_or(rebuilt);
    error_token_from_text(&line_text, reader_index)
}

/// How the input continues after a closed arithmetic-`for` header —
/// the discrimination GNU's reduction order imposes on the arith-for
/// fallback's report (rubash#2749): the header text is validated only
/// when the for_command reduces at DONE, so a token that cannot
/// continue the construct is the yyerror token, and end of input
/// before DONE is the compound-EOF report.
pub(super) enum ArithForContinuation {
    /// Index of the token that cannot continue the construct.
    Offender(usize),
    /// The stream ended before the construct completed.
    EndOfInput,
    /// `do ... done` completes the construct.
    Complete,
}

pub(super) fn arith_for_continuation(tokens: &[Token], mut index: usize) -> ArithForContinuation {
    // Between the header and DO the grammar admits a newline_list
    // (separators only); the first real token must be DO itself (which
    // may also directly abut the header: `for ((...)) do ...').
    while tokens
        .get(index)
        .is_some_and(|token| token.kind == TokenKind::Semicolon)
    {
        index += 1;
    }
    let Some(_) = tokens.get(index) else {
        return ArithForContinuation::EndOfInput;
    };
    if !(command_boundary_keyword_allowed(tokens, index) && is_keyword(tokens, index, "do")) {
        return ArithForContinuation::Offender(index);
    }
    // DO found: the construct completes only at its matching DONE —
    // nested compounds ride the boundary stack, exactly as the loop
    // body scanner walks them.
    let mut stack = Vec::new();
    let mut scan = index + 1;
    while scan < tokens.len() {
        if stack.is_empty()
            && command_boundary_keyword_allowed(tokens, scan)
            && is_keyword(tokens, scan, "done")
        {
            return ArithForContinuation::Complete;
        }
        super::super::update_compound_boundary_stack(tokens, scan, &mut stack);
        scan += 1;
    }
    ArithForContinuation::EndOfInput
}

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
            ";;" | ";&" | ";;&" => {
                if !matches!(stack.last(), Some(&"case")) {
                    return Some(region_index);
                }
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
pub(super) fn loop_head_offender(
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
pub(super) fn if_frame_offender(region: &[Token]) -> Option<usize> {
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
pub(super) fn dangling_redirect_in_region(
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

pub(super) fn compound_eof_error_node(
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
