use super::*;

/// GNU parse.y:6890-6901: reaching EOF inside an unclosed `(` compound
/// command reports "unexpected end of file from `(' command on line N" from
/// the compoundcmd_lineno stack, not the generic near-EOF message.  Heredocs
/// still pending inside the failed region already issued their
/// "delimited by end-of-file" warnings during the parse (make_cmd.c:626), so
/// the details are carried to the executor on the error node.
pub(in super::super) fn push_unclosed_paren_error(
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
