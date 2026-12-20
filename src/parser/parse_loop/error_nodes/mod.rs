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

mod eof_and_closers;
pub(super) use eof_and_closers::{
    compound_eof_error_node, dangling_redirect_in_region, if_frame_offender, loop_head_offender,
};
pub(in crate::parser) use eof_and_closers::{
    first_mismatched_closer, mismatched_closer_node, offending_line_text,
    preempting_token_error_node, unclosed_keyword_eof_node,
};
