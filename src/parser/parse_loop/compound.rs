use super::*;

// GNU parse.y:867,893,979: each DONE reduces only the innermost
// loop. On a failed parse, a nested loop's DONE is no evidence that
// the outer production can finish (report_syntax_error, parse.y:6899).
fn has_loop_closer(tokens: &[Token], opener: usize) -> bool {
    let mut stack = Vec::new();
    for i in opener + 1..tokens.len() {
        if stack.is_empty()
            && is_keyword(tokens, i, "done")
            && command_boundary_keyword_allowed(tokens, i)
        {
            return true;
        }
        update_compound_boundary_stack(tokens, i, &mut stack);
    }
    false
}

pub(super) fn try_parse_compound_start(
    tokens: &[Token],
    i: usize,
    state: &mut ParseState,
) -> Option<usize> {
    let token = &tokens[i];

    if token.kind == TokenKind::Keyword
        && token.value == "time"
        && command_allows_compound_start(&state.current_cmd)
    {
        if let Some((time_cmd, next_i)) = parse_time_prefixed_compound_command(tokens, i) {
            push_compound_command(state, time_cmd);
            return Some(next_i);
        }
    }

    if token.kind == TokenKind::Keyword
        && token.value == "if"
        && command_allows_compound_start(&state.current_cmd)
    {
        if let Some((if_cmd, next_i)) = parse_if_command(tokens, i, state) {
            push_compound_command(state, if_cmd);
            return Some(next_i);
        }

        // GNU parse.y if-compound grammar: the offender is the first
        // keyword the grammar rejects at its position (`if then; fi` →
        // `then`, `if x; fi` → `fi`, `if x; then y; done` → `done`); absent
        // that, input ended inside the command ("from `if' command on
        // line N").
        let mut command = match if_frame_offender(&tokens[i + 1..]) {
            Some(rel) => mismatched_closer_node(
                tokens,
                i + 1 + rel,
                state.diagnostic_text.as_deref(),
                state.source_line_offset,
            ),
            None => unclosed_keyword_eof_node(
                tokens,
                i,
                "if",
                state.diagnostic_text.as_deref(),
                state.source_line_offset,
            ),
        };
        // GNU parse.y: line_number at EOF is PHYSICAL — every newline
        // read advances it, including comment-only and blank trailing
        // lines that produce no tokens (rubash#135: `if {[catch {` plus
        // comment lines reports the last physical line + 1, not the last
        // token line + 1). GNU reads a final newline even when the input
        // lacks one (an EOL-less `if {` still reports line 2), so the
        // EOF line is newline-count + 1 unconditionally.
        if let Some(text) = state.diagnostic_text.as_deref() {
            let physical_eof = state.source_line_offset
                + text.chars().filter(|c| *c == '\n').count()
                + usize::from(!text.ends_with('\n'))
                + 1;
            for (name, value) in command.assignments.iter_mut() {
                if name == "__RUBASH_PARSE_ERROR_EOF_COMPOUND__" {
                    let mut fields = value.split(PARSE_ERROR_FIELD_SEP);
                    let compound = fields.next().unwrap_or("if").to_string();
                    let open_line = fields.next().unwrap_or("1").to_string();
                    *value = format!(
                        "{compound}{PARSE_ERROR_FIELD_SEP}{open_line}{PARSE_ERROR_FIELD_SEP}{physical_eof}"
                    );
                }
            }
        }
        // Keep the original token stream available to the executor.  Bash
        // expands aliases while parsing, so an alias such as `f=fi` can
        // close this compound command even though the first parse did not
        // see `fi`. The parse-error node still makes genuinely malformed
        // input fail after the alias reparse misses.
        command.insert_assignment(
            "__RUBASH_PARSE_SOURCE_SPAN__".to_string(),
            tokens[i..]
                .iter()
                .map(|token| token.raw.as_str())
                .collect::<Vec<_>>()
                .join(" "),
        );
        state.current_cmd = command;
        state
            .ast
            .commands
            .push(std::mem::take(&mut state.current_cmd));
        return Some(tokens.len());
    }

    if token.kind == TokenKind::Keyword
        && matches!(token.value.as_str(), "while" | "until")
        && command_allows_compound_start(&state.current_cmd)
    {
        if let Some((loop_cmd, next_i, unclaimed)) = parse_loop_command(
            tokens,
            i,
            state.diagnostic_text.as_ref(),
            state.source_line_offset,
        ) {
            // rubash#2682: heredoc bodies the loop handed back pair with
            // commands read before the loop on the same logical line —
            // claim them against the live state before the loop node is
            // installed (GNU gathered them at the header line's newline,
            // parse.y:3648-3654).
            for body in unclaimed {
                assign_heredoc_body(
                    &mut state.current_cmd,
                    &mut state.ast,
                    &mut state.heredoc_caller_frames,
                    &mut state.heredoc_frames,
                    body.body,
                    body.gather_line,
                    body.end_line,
                );
            }
            push_compound_command(state, loop_cmd);
            return Some(next_i);
        }

        let opener: &'static str = if token.value == "while" {
            "while"
        } else {
            "until"
        };
        // No matching `done`: input either ended
        // inside the loop ("from `while' command on line N") or a foreign
        // closer aborted it ("near unexpected token `X'").
        if !has_loop_closer(tokens, i) {
            let command = match first_mismatched_closer(&tokens[i + 1..], opener) {
                None => unclosed_keyword_eof_node(
                    tokens,
                    i,
                    opener,
                    state.diagnostic_text.as_deref(),
                    state.source_line_offset,
                ),
                Some(rel) => mismatched_closer_node(
                    tokens,
                    i + 1 + rel,
                    state.diagnostic_text.as_deref(),
                    state.source_line_offset,
                ),
            };
            state.current_cmd = command;
            state
                .ast
                .commands
                .push(std::mem::take(&mut state.current_cmd));
            return Some(tokens.len());
        }

        // GNU parse.y:867-877 (`WHILE compound_list DO compound_list
        // DONE` / UNTIL twin): the condition list runs until `do` at a
        // command position, so the syntax-error token is the first token
        // that cannot continue it — a closer owned by another frame, or
        // the `done` that arrived where `do` was expected (rubash#2087:
        // `while true\ndone` blames `done`, never the missing `do`;
        // `while true; fi; done` blames `fi`). A stream whose only
        // `done`s sit inside nested constructs never left the condition
        // — that is the EOF shape, not a near-token error.
        let offender = loop_head_offender(tokens, i, opener);
        let command = match offender {
            Some(bad_index) => mismatched_closer_node(
                tokens,
                bad_index,
                state.diagnostic_text.as_deref(),
                state.source_line_offset,
            ),
            None => unclosed_keyword_eof_node(
                tokens,
                i,
                opener,
                state.diagnostic_text.as_deref(),
                state.source_line_offset,
            ),
        };
        state.current_cmd = command;
        state
            .ast
            .commands
            .push(std::mem::take(&mut state.current_cmd));
        if offender.is_none() {
            return Some(tokens.len());
        }
        let mut next_i = i + 1;
        while tokens.get(next_i).is_some() {
            let is_done = is_keyword(tokens, next_i, "done");
            next_i += 1;
            if is_done {
                break;
            }
        }
        return Some(next_i);
    }

    if token.kind == TokenKind::Keyword
        && token.value == "for"
        && command_allows_compound_start(&state.current_cmd)
    {
        if let Some((for_cmd, next_i)) = parse_for_command(
            tokens,
            i,
            state.diagnostic_text.as_ref(),
            state.source_line_offset,
        ) {
            push_compound_command(state, for_cmd);
            return Some(next_i);
        }
        let arithmetic_for_marker = tokens.get(i + 1).is_some_and(|next| next.value == "((")
            || (tokens.get(i + 1).is_some_and(|next| next.value == "(")
                && tokens.get(i + 2).is_some_and(|next| next.value == "("));
        if arithmetic_for_marker {
            let open = i + if tokens.get(i + 1).is_some_and(|t| t.value == "((") {
                2
            } else {
                3
            };
            let mut semicolons = 0u32;
            let mut depth = 0i32;
            let mut close = open;
            let mut close_span = 0usize;
            let mut header_closed = false;
            let mut single_paren_close = false;
            for j in open..tokens.len() {
                let t = &tokens[j];
                let op = |v: &str| super::is_unquoted_operator(t, v);
                let next_op = |v: &str| {
                    tokens
                        .get(j + 1)
                        .is_some_and(|n| super::is_unquoted_operator(n, v))
                };
                if op("((") || (op("(") && next_op("(")) {
                    depth += 1;
                } else if op("))") || (op(")") && next_op(")")) {
                    if depth == 0 {
                        close = j;
                        close_span = if op("))") { 1 } else { 2 };
                        header_closed = true;
                        break;
                    }
                    depth -= 1;
                } else if op("(") {
                    // A lone `(' inside the header is one nesting
                    // level of the same matched pair (parse_matched_pair
                    // counts single parens, parse.y:3877).
                    depth += 1;
                } else if op(")") {
                    if depth == 0 {
                        // The matched pair closed at a SINGLE `)':
                        // parse_arith_cmd (parse.y:4957) then reads one
                        // more character, finds it is not the second
                        // `)', and parse_dparen's FOR arm fails the read
                        // (parse.y:4900s) — a read-time syntax error,
                        // reported by report_syntax_error's
                        // error_token_from_text fallback (parse.y:6772),
                        // whatever the header's sections or the
                        // following text look like (rubash#2781: the
                        // shape used to route to the EOF form when the
                        // sections were incomplete — `for ((i=0;)' —
                        // and to header validation when they were
                        // complete; GNU gives the short from-text form
                        // for both). The EOF form below is only for a
                        // header no `)' ever reaches.
                        close = j;
                        close_span = 1;
                        single_paren_close = true;
                        break;
                    }
                    depth -= 1;
                } else if depth == 0 && t.kind == TokenKind::Semicolon {
                    // Section count for the closed-header validation
                    // below (its `;' unexpected vs arithmetic-required
                    // choice); the single-paren arm above does not
                    // consult it — GNU's from-text report is the same
                    // whatever the sections look like.
                    semicolons += 1;
                }
            }
            if single_paren_close {
                // report_syntax_error's from-text fallback (parse.y:6874-
                // 6885): the stored message is the backticked token
                // itself, which the shared renderer prints after
                // `syntax error near ' — NOT the `unexpected token'
                // wording, which belongs to the grammar-token branch
                // (parse.y:6856). The same-line pop mirrors
                // push_unexpected_token_error_named: yyerror aborts the
                // whole input line.
                let near = arith_for_single_paren_near(state, tokens, close);
                let error_line = tokens[close].position;
                while state
                    .ast
                    .commands
                    .last()
                    .is_some_and(|command| command.line == Some(error_line))
                {
                    state.ast.commands.pop();
                }
                state.current_cmd.line = Some(error_line);
                state
                    .current_cmd
                    .insert_assignment("__RUBASH_PARSE_ERROR__".to_string(), format!("`{near}'"));
                state.current_cmd.insert_assignment(
                    "__RUBASH_PARSE_SOURCE__".to_string(),
                    offending_line_text(
                        tokens,
                        close,
                        state.diagnostic_text.as_deref(),
                        state.source_line_offset,
                    ),
                );
                state
                    .ast
                    .commands
                    .push(std::mem::take(&mut state.current_cmd));
                return Some(tokens.len());
            }
            if !header_closed {
                // GNU parse_matched_pair (parse.y:3877) scans the header
                // for its closing `)' and hits end of input: the report
                // is "unexpected EOF while looking for matching `)'" at
                // the line the scan started (parse.y:3908-3915,
                // start_lineno) — never the header-validation error the
                // old fallback manufactured here (rubash#2749 face a:
                // `for ((i=0;i<3;i++' named the header's own text).
                let opener_start = if open >= 2 && tokens[open - 2].value == "(" {
                    open - 2
                } else {
                    open - 1
                };
                state.current_cmd.line = tokens.get(opener_start).map(|token| token.position);
                state.current_cmd.logical_line =
                    tokens.get(opener_start).map(|token| token.logical_line);
                state.current_cmd.insert_assignment(
                    "__RUBASH_PARSE_ERROR__".to_string(),
                    "unexpected EOF while looking for matching `)'".to_string(),
                );
                state
                    .ast
                    .commands
                    .push(std::mem::take(&mut state.current_cmd));
                return Some(tokens.len());
            }
            // The header closed. GNU validates the header text only when
            // the for_command REDUCES (at DONE), so what follows the
            // header decides the report (rubash#2749 faces b/c): a token
            // that cannot continue the construct is the yyerror token
            // even when the header itself is malformed (`for
            // ((i=0;i<3)) extra' names `extra'); end of input before
            // DONE is the compound-EOF report; only a construct that
            // completes through DONE earns the header-validation error
            // below.
            let after_header = close + close_span;
            match arith_for_continuation(tokens, after_header) {
                ArithForContinuation::Offender(index) => {
                    push_unexpected_token_error(state, tokens, index);
                    return Some(index + 1);
                }
                ArithForContinuation::EndOfInput => {
                    let command = unclosed_keyword_eof_node(
                        tokens,
                        i,
                        "for",
                        state.diagnostic_text.as_deref(),
                        state.source_line_offset,
                    );
                    state.current_cmd = command;
                    state
                        .ast
                        .commands
                        .push(std::mem::take(&mut state.current_cmd));
                    return Some(tokens.len());
                }
                ArithForContinuation::Complete => {}
            }
            // GNU parse.y report_syntax_error echoes the offending text
            // VERBATIM (`((i=0; i<3))', arith_for_command error path) — no
            // space normalization, no trim (issue #522). Rebuild from the
            // token stream: each token's leading_ws is the whitespace that
            // preceded it in the source, so leading_ws+raw walks reproduce
            // the original characters between `((` and `))` byte-for-byte.
            let opener_start = if open >= 2 && tokens[open - 2].value == "(" {
                open - 2
            } else {
                open - 1
            };
            let mut source = String::new();
            if let Some(opener) = tokens.get(opener_start) {
                source.push_str(&opener.raw);
            }
            // The closer may be one `))` token or two `)` tokens
            // (make_cmd.c accepts both spellings); the verbatim echo ends at
            // the second paren either way.
            let source_end = if tokens.get(close).is_some_and(|t| t.value == ")") {
                close + 1
            } else {
                close
            };
            for token in tokens.iter().take(source_end + 1).skip(opener_start + 1) {
                source.push_str(&token.leading_ws);
                source.push_str(&token.raw);
            }
            let error_msg = if semicolons < 2 {
                "syntax error: arithmetic expression required".to_string()
            } else {
                "syntax error: `;' unexpected".to_string()
            };
            // GNU error.c:300-316 parser_error cites the offending line; the
            // error node's line drives the `line N:` prefix at the report
            // site (report_command_parse_error).
            state.current_cmd.line = Some(tokens[i].position);
            state.current_cmd.logical_line = Some(tokens[i].logical_line);
            state
                .current_cmd
                .insert_assignment("__RUBASH_PARSE_ERROR__".to_string(), error_msg);
            state
                .current_cmd
                .insert_assignment("__RUBASH_PARSE_SOURCE__".to_string(), source);
            state
                .ast
                .commands
                .push(std::mem::take(&mut state.current_cmd));
            return Some(i + 1);
        }

        // GNU parse.y: the `for' grammar has no single-paren production
        // after the reserved word (the arith-for opener needs `((' and is
        // handled above), so `for()' and `for (' shift-fail at the `(':
        // `syntax error near unexpected token `('` + source echo at that
        // token (issue #516) — never an unterminated-`for' EOF report.
        if tokens
            .get(i + 1)
            .is_some_and(|next| next.kind == TokenKind::Keyword && next.value == "(")
        {
            push_unexpected_token_error(state, tokens, i + 1);
            return Some(i + 2);
        }

        // No matching `done`: input either ended inside
        // the `for` body ("from `for' command on line N") or a foreign
        // closer aborted it ("near unexpected token `X'").
        if !has_loop_closer(tokens, i) {
            let command = match first_mismatched_closer(&tokens[i + 1..], "for") {
                None => unclosed_keyword_eof_node(
                    tokens,
                    i,
                    "for",
                    state.diagnostic_text.as_deref(),
                    state.source_line_offset,
                ),
                Some(rel) => mismatched_closer_node(
                    tokens,
                    i + 1 + rel,
                    state.diagnostic_text.as_deref(),
                    state.source_line_offset,
                ),
            };
            state.current_cmd = command;
            state
                .ast
                .commands
                .push(std::mem::take(&mut state.current_cmd));
            return Some(tokens.len());
        }
    }

    if ((token.kind == TokenKind::Word)
        // rubash#462: GNU's lexer folds an unquoted expansion into the
        // function-name WORD, and a word that IS only an expansion still
        // lexes as its own token kind (`$x' -> Variable, `$( ... )' ->
        // CommandSubst). function_def: WORD '(' ')' admits those, with the
        // expanded name rejected at definition time (valid_function_word).
        || (token.kind == TokenKind::Variable)
        || (token.kind == TokenKind::CommandSubst)
        || (token.kind == TokenKind::Keyword && token.value == "function")
        || (token.kind == TokenKind::RedirectIn && matches!(token.value.as_str(), "<" | ">"))
        || (token.kind == TokenKind::Keyword && token.value == "!"))
        && command_allows_compound_start(&state.current_cmd)
    {
        if let Some((function_cmd, next_i)) = parse_function_command_with_diagnostic(
            tokens,
            i,
            state.diagnostic_text.as_ref(),
            state.source_line_offset,
        ) {
            push_compound_command(state, function_cmd);
            return Some(next_i);
        }
    }

    if token.kind == TokenKind::Keyword
        && token.value == "case"
        && command_allows_compound_start(&state.current_cmd)
    {
        if let Some((case_cmd, next_i)) = parse_case_command(
            tokens,
            i,
            state.diagnostic_text.as_ref(),
            state.source_line_offset,
        ) {
            push_compound_command(state, case_cmd);
            return Some(next_i);
        }
        // GNU parse.y case grammar: when `esac` never arrives the failure
        // splits by WHERE the token stream stopped. Input ending inside a
        // clause list (`case x in a) q;;`, or the empty list `case x in`)
        // reports "unexpected end of file from `case' command on line N".
        // A word that starts a pattern but is followed by something that
        // is not `)` reports that token (`case x in a b` -> `b`), or
        // `newline` when the line ends inside the pattern (`case x in a`).
        let rest = &tokens[i + 1..];
        let esac_absent = !rest
            .iter()
            .any(|t| t.kind == TokenKind::Keyword && t.value == "esac");
        if esac_absent {
            let tail_start = rest
                .iter()
                .position(|t| t.value == "in")
                .map(|p| p + 1)
                .unwrap_or(0);
            // A line break after `in` is legal case syntax (GNU's
            // linebreak production) — the lexer emits it as a Semicolon,
            // which is not a clause-position error.
            let semicolons = rest[tail_start..]
                .iter()
                .take_while(|t| t.kind == TokenKind::Semicolon)
                .count();
            let tail_start = tail_start + semicolons;
            let tail = &rest[tail_start..];
            let clause_prefix = tail
                .iter()
                .any(|t| matches!(t.value.as_str(), ")" | ";;" | ";&" | ";;&"));
            let command = match tail.first() {
                // `case x in` + EOF: the empty clause list is legal - only
                // `esac` is missing.
                None => Some(unclosed_keyword_eof_node(
                    tokens,
                    i,
                    "case",
                    state.diagnostic_text.as_deref(),
                    state.source_line_offset,
                )),
                Some(first) if first.kind == TokenKind::Word && !clause_prefix => {
                    match tail.get(1) {
                        // `case x in a` EOF - GNU blames the virtual
                        // `newline` token where `)` was expected.
                        None => {
                            let mut command = CommandNode::new();
                            command.line = Some(first.position);
                            command.insert_assignment(
                                "__RUBASH_PARSE_ERROR_NEAR__".to_string(),
                                format!("newline{PARSE_ERROR_FIELD_SEP}{}", first.position),
                            );
                            command.insert_assignment(
                                "__RUBASH_PARSE_SOURCE__".to_string(),
                                offending_line_text(
                                    tokens,
                                    i + 1 + tail_start,
                                    state.diagnostic_text.as_deref(),
                                    state.source_line_offset,
                                ),
                            );
                            Some(command)
                        }
                        // `a |` continues the pattern - still inside the
                        // clause list at EOF.
                        Some(next) if next.value == "|" => Some(unclosed_keyword_eof_node(
                            tokens,
                            i,
                            "case",
                            state.diagnostic_text.as_deref(),
                            state.source_line_offset,
                        )),
                        Some(_) => Some(mismatched_closer_node(
                            tokens,
                            i + 1 + tail_start + 1,
                            state.diagnostic_text.as_deref(),
                            state.source_line_offset,
                        )),
                    }
                }
                Some(_) if clause_prefix => Some(match first_mismatched_closer(rest, "case") {
                    None => unclosed_keyword_eof_node(
                        tokens,
                        i,
                        "case",
                        state.diagnostic_text.as_deref(),
                        state.source_line_offset,
                    ),
                    Some(rel) => mismatched_closer_node(
                        tokens,
                        i + 1 + rel,
                        state.diagnostic_text.as_deref(),
                        state.source_line_offset,
                    ),
                }),
                _ => None,
            };
            if let Some(command) = command {
                state.current_cmd = command;
                state
                    .ast
                    .commands
                    .push(std::mem::take(&mut state.current_cmd));
                return Some(tokens.len());
            }
        }
        return Some(push_parse_error_until(
            state,
            tokens,
            i,
            "esac",
            case_parse_error_message(tokens, i),
        ));
    }

    if token.kind == TokenKind::Keyword
        && token.value == "select"
        && command_allows_compound_start(&state.current_cmd)
    {
        if let Some((select_cmd, next_i)) = parse_select_command(
            tokens,
            i,
            state.diagnostic_text.as_ref(),
            state.source_line_offset,
        ) {
            push_compound_command(state, select_cmd);
            return Some(next_i);
        }

        // Same unclosed-at-EOF rule as `for`: no matching `done` means
        // input ended inside the `select` body or a foreign closer ended it.
        if !has_loop_closer(tokens, i) {
            let command = match first_mismatched_closer(&tokens[i + 1..], "select") {
                None => unclosed_keyword_eof_node(
                    tokens,
                    i,
                    "select",
                    state.diagnostic_text.as_deref(),
                    state.source_line_offset,
                ),
                Some(rel) => mismatched_closer_node(
                    tokens,
                    i + 1 + rel,
                    state.diagnostic_text.as_deref(),
                    state.source_line_offset,
                ),
            };
            state.current_cmd = command;
            state
                .ast
                .commands
                .push(std::mem::take(&mut state.current_cmd));
            return Some(tokens.len());
        }
    }

    if token.kind == TokenKind::Keyword
        && token.value == "coproc"
        && command_allows_compound_start(&state.current_cmd)
    {
        if let Some((coproc_cmd, next_i)) = parse_coproc_command(tokens, i) {
            push_compound_command(state, coproc_cmd);
            return Some(next_i);
        }
    }

    if command_allows_compound_start(&state.current_cmd)
        && ((token.kind == TokenKind::Keyword && token.value == "(")
            || (token.value.starts_with("((") && token.raw == token.value))
    {
        if let Some((arith_cmd, next_i)) = parse_arithmetic_command(tokens, i) {
            push_compound_command(state, arith_cmd);
            return Some(next_i);
        }
    }

    // rubash#3557: `[[` opens a conditional only unquoted — a `'[['` word
    // is a command name (parse.y:3667 read_token emits `[[` as COND only
    // for unquoted text).
    if command_allows_compound_start(&state.current_cmd) && super::is_unquoted_operator(token, "[[")
    {
        if let Some((conditional_cmd, next_i)) = parse_conditional_command(
            tokens,
            i,
            state.diagnostic_text.as_ref(),
            state.source_line_offset,
        ) {
            push_compound_command(state, conditional_cmd);
            return Some(next_i);
        }
        // Unclosed `[[`: GNU's cond parser (parse.y cond_term/cond_error)
        // consumes the remaining tokens and reports the first offending
        // token or the `unexpected EOF while looking for `]]'' diagnostic.
        let (command, next_i) = conditional_eof_error_command(
            tokens,
            i,
            state.diagnostic_text.as_ref(),
            state.source_line_offset,
        );
        state.current_cmd = command;
        state
            .ast
            .commands
            .push(std::mem::take(&mut state.current_cmd));
        return Some(next_i);
    }

    if command_allows_compound_start(&state.current_cmd)
        && token.kind == TokenKind::Keyword
        && token.value == "("
    {
        if let Some((subshell_cmd, next_i)) = parse_subshell_command(
            tokens,
            i,
            state.diagnostic_text.as_ref(),
            state.source_line_offset,
        ) {
            push_compound_command(state, subshell_cmd);
            return Some(next_i);
        }
        return Some(push_unclosed_paren_error(state, tokens, i));
    }

    if command_accepts_embedded_arithmetic_command(&state.current_cmd)
        && ((token.kind == TokenKind::Keyword && token.value == "(")
            || (token.value.starts_with("((") && token.raw == token.value))
    {
        if let Some((arith_cmd, next_i)) = parse_arithmetic_command(tokens, i) {
            note_command_line(&mut state.current_cmd, token);
            state.current_cmd.words.extend(arith_cmd.words);
            state.current_cmd.and_or = arith_cmd.and_or;
            state
                .ast
                .commands
                .push(std::mem::take(&mut state.current_cmd));
            return Some(next_i);
        }
    }

    if command_allows_compound_start(&state.current_cmd) {
        if let Some((brace_cmd, next_i)) = parse_brace_group_command(
            tokens,
            i,
            state.diagnostic_text.as_ref(),
            state.source_line_offset,
        ) {
            push_compound_command(state, brace_cmd);
            return Some(next_i);
        }
        // rubash#3557 (parse.y:3667 read_token): quoted `{` is a WORD —
        // `{ : command not found`, never a group opener; only unquoted
        // `{` (Word raw==value or a collapsed `{...;` Keyword) may demand
        // the `}` closer here.
        if is_unquoted_operator(token, "{")
            || (token.value.starts_with('{')
                && token.value.contains(';')
                && !token.value.contains('}')
                && (token.kind == TokenKind::Keyword || token.raw == token.value))
        {
            return Some(push_parse_error_until(
                state,
                tokens,
                i,
                "}",
                "unexpected end of file",
            ));
        }
    }

    None
}
