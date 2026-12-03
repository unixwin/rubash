use super::*;
use crate::lexer::{Token, TokenKind};

use super::parse_loop::{command_is_pending_inversion, offending_line_text, ParseState};

pub(super) enum TokenAction {
    Advance,
    Continue,
    Break,
}

/// GNU parse.y:532 `redirection: '>' WORD` (likewise `<', `>>', `&>',
/// `2>' and the LESSLESS/`<<<' WORD rules): a redirection operator takes a
/// WORD target — fd-dup digits and `(`/`<(` process substitutions are the
/// earlier branch targets. When the token that follows the operator is one
/// that can never begin a target (an operator, a case terminator, a
/// subshell paren, or end-of-line), yacc reports
/// `syntax error near unexpected token `<tok>'' — and `newline' when the
/// operator is last on its line or at EOF (rubash#220: `foo >>|a`,
/// `foo &>|b`, `foo &>>|c`, `echo <->`, `echo <5-10>`; `>>|`/`&>>|` are
/// mksh operators GNU splits into operator + `|' + word).
/// Word-shaped reserved words (`in', `then', `}') ARE legal targets in GNU
/// and are deliberately left to their existing paths (None).
pub(super) fn missing_redirect_target_node(
    tokens: &[Token],
    index: usize,
    diagnostic_text: Option<&str>,
    line_offset: usize,
) -> Option<CommandNode> {
    let offending = |name: &str, line: usize| {
        let mut command = CommandNode::new();
        command.line = Some(line);
        command.insert_assignment(
            "__RUBASH_PARSE_ERROR_NEAR__".to_string(),
            format!(
                "{name}{}{line}",
                crate::executor::markers::PARSE_ERROR_FIELD_SEP
            ),
        );
        // GNU report_syntax_error (parse.y:6833) echoes the offending
        // input line via print_offending_line (parse.y:6814) in every
        // non-interactive `near unexpected token' report — the physical
        // line the OPERATOR sits on, taken from the source text because a
        // comment tail (parse.y:3630) never survives in token raws.
        command.insert_assignment(
            "__RUBASH_PARSE_SOURCE__".to_string(),
            offending_line_text(tokens, index, diagnostic_text, line_offset),
        );
        command
    };
    match tokens.get(index + 1) {
        None => Some(offending("newline", tokens[index].position)),
        Some(next) => match next.kind {
            TokenKind::Eof => Some(offending("newline", tokens[index].position)),
            // rubash#305: the operator is last on its delimiter line and a
            // here document was pending. GNU read_token's '\n' branch
            // (parse.y:3648-3654) gathers the bodies FIRST (3651) and only
            // then hands yacc the NEWLINE, so the offending token is
            // `newline' REPORTED at the post-gathering line (every body
            // line advanced line_number, make_cmd.c:580) while
            // print_offending_line still echoes the header line (the
            // primary reader's shell_input_line). The stream may hold
            // several bodies (`<<A <<B` gathers both); the line counter
            // ends at the LAST one's closing delimiter.
            TokenKind::HereDocBody => {
                let end_line = tokens[index + 1..]
                    .iter()
                    .take_while(|token| token.kind == TokenKind::HereDocBody)
                    .filter_map(|token| token.heredoc_end_line)
                    .max()
                    .unwrap_or(next.position);
                let mut command = offending("newline", end_line);
                // GNU gathers before yacc sees the NEWLINE, so an
                // EOF-unterminated gather has ALREADY warned
                // (make_cmd.c:626) by the time the syntax error prints —
                // carry the warnings on the error node for the executor
                // to emit first (same carrier as push_unclosed_paren_error).
                attach_pending_heredoc_eof_warnings(tokens, index, &mut command);
                Some(command)
            }
            TokenKind::Semicolon if next.line_break => {
                Some(offending("newline", tokens[index].position))
            }
            TokenKind::RedirectIn | TokenKind::RedirectOut
                // GNU read_token (parse.y:3794-3796): a `<`/`>` directly
                // followed by `(` is NOT an operator token — it is the
                // introducer of a process-substitution WORD, which is a
                // legal redirection target (`cat 2>& <(echo x)` parses and
                // fails at expansion time with `ambiguous redirect`,
                // redir.c:839-843; rubash#340). The scanner emits the `<`/
                // `>` and `(` as separate tokens; when they are adjacent
                // the pair is a procsub target, never a missing-target
                // syntax error.
                if !matches!(tokens.get(index + 2), Some(token) if token.kind == TokenKind::Keyword && token.value == "(") =>
            {
                Some(offending(&next.value, next.position))
            }
            TokenKind::Semicolon
            | TokenKind::Pipe
            | TokenKind::PipeErr
            | TokenKind::Background
            | TokenKind::And
            | TokenKind::Or
            | TokenKind::Append
            | TokenKind::RedirectErr
            | TokenKind::RedirectErrAppend
            | TokenKind::HereDoc
            | TokenKind::HereString => Some(offending(&next.value, next.position)),
            TokenKind::Keyword if matches!(next.value.as_str(), "(" | ")") => {
                Some(offending(&next.value, next.position))
            }
            TokenKind::Word
                if next.raw == next.value && matches!(next.value.as_str(), ";;" | ";&" | ";;&") =>
            {
                Some(offending(&next.value, next.position))
            }
            _ => None,
        },
    }
}

/// rubash#305: attach `here-document at line N delimited by end-of-file`
/// warnings for the bodies following the dangling redirect operator at
/// `index` (see the HereDocBody arm above). GNU make_here_document warns
/// DURING gathering (make_cmd.c:626) when read_secondary_line returns
/// NULL, i.e. before read_token ever returns the NEWLINE whose rejection
/// produces the syntax error — so the warnings print first. Delimiter
/// pairing mirrors push_unclosed_paren_error: every `<<` token queues the
/// following word, every HereDocBody dequeues one; bodies gathered before
/// the operator already paired theirs.
fn attach_pending_heredoc_eof_warnings(tokens: &[Token], index: usize, command: &mut CommandNode) {
    let mut pending_delimiters: std::collections::VecDeque<String> =
        std::collections::VecDeque::new();
    for (position, token) in tokens.iter().enumerate().take(index + 1) {
        if token.kind == TokenKind::HereDoc {
            let delimiter = tokens
                .get(position + 1)
                .map(|next| next.value.clone())
                .unwrap_or_default();
            pending_delimiters.push_back(delimiter);
        }
    }
    let mut warn_index = 0usize;
    for token in tokens[index + 1..]
        .iter()
        .take_while(|token| token.kind == TokenKind::HereDocBody)
    {
        let delimiter = pending_delimiters.pop_front().unwrap_or_default();
        let body = token
            .value
            .strip_prefix(crate::lexer::QUOTED_HEREDOC_MARKER)
            .unwrap_or(token.value.as_str());
        if !body.starts_with(crate::executor::markers::DATA_DOLLAR_STR) {
            continue;
        }
        let body_text = &body[crate::executor::markers::DATA_DOLLAR_STR.len()..];
        let gather_line = token.position;
        // An unterminated gather consumed the body lines it read and stops
        // at EOF on the last one (no closing-delimiter line). Prefer the
        // lexer's physical end line: an unquoted delimiter joins
        // `\<newline>` pairs while collecting, so the stored body can hold
        // fewer newlines than the physical lines consumed (rubash#1028).
        let warn_line = token
            .heredoc_end_line
            .unwrap_or_else(|| gather_line + body_text.lines().count());
        command.insert_assignment(
            format!("__RUBASH_PARSE_ERROR_HD_WARN_{warn_index}__"),
            format!(
                "{delimiter}{}{gather_line}{}{warn_line}",
                crate::executor::markers::PARSE_ERROR_FIELD_SEP,
                crate::executor::markers::PARSE_ERROR_FIELD_SEP
            ),
        );
        warn_index += 1;
    }
}

/// Install a `syntax error near unexpected token' node as the parse result
/// and abort the rest of the input, exactly as GNU's parser does (yyerror
/// then jumps to top level): commands already parsed from the same
/// physical line never run (`foo > | cat' runs nothing).
/// `pop_line` is the line the parse unit fails on — the OPERATOR's line,
/// not the reported error line: with a pending here document the report
/// line is the post-gathering line (parse.y:3651 + make_cmd.c:580), but
/// the never-to-run list is the whole logical line that carried the
/// operator (`echo before; echo x <<EOF>#c' runs NOTHING — the
/// newline-terminated list is one parse unit, rubash#305).
fn abort_parse_at_syntax_error(state: &mut ParseState, error: CommandNode, pop_line: usize) {
    while state
        .ast
        .commands
        .last()
        .is_some_and(|command| command.line == Some(pop_line))
    {
        state.ast.commands.pop();
    }
    state.current_cmd = error;
}

pub(super) fn handle_token(tokens: &[Token], i: &mut usize, state: &mut ParseState) -> TokenAction {
    let token = &tokens[*i];
    match token.kind {
        TokenKind::Word
        | TokenKind::Variable
        | TokenKind::CommandSubst
        | TokenKind::BraceExpand => {
            state.current_cmd.subshell |= state.in_subshell;
            note_command_line(&mut state.current_cmd, token);
            // GNU read_token_word (parse.y:5821-5843): a `{varname}` word
            // immediately followed by a redirection operator is a
            // REDIR_WORD claimed by the redirect (fd_var), never a command
            // word — `{fd}</dev/null exec` runs `exec`, not `{fd}`.
            if !command_is_open_conditional(&state.current_cmd)
                && tokens.get(*i + 1).is_some_and(|next| {
                    matches!(
                        next.kind,
                        TokenKind::RedirectIn
                            | TokenKind::RedirectOut
                            | TokenKind::Append
                            | TokenKind::HereDoc
                            | TokenKind::HereString
                    )
                })
                && redirect_fd_var_prefix(tokens, *i + 1).is_some()
            {
                return TokenAction::Advance;
            }
            if token.value.starts_with('{')
                && token.value.contains(';')
                && !token.value.contains('}')
            {
                state.current_cmd.insert_assignment(
                    "__RUBASH_PARSE_ERROR__".to_string(),
                    "unexpected end of file".to_string(),
                );
            }
            if let Some((value, raw, next_i)) =
                collect_adjacent_process_substitution_word(tokens, *i)
            {
                push_synthetic_process_substitution_word(
                    &mut state.current_cmd,
                    &value,
                    &raw,
                    tokens[next_i].end_position,
                );
                *i = next_i;
            } else if state.current_cmd.words.is_empty() {
                if let Some((value, raw, next_i)) =
                    collect_split_array_element_assignment_word(tokens, *i)
                {
                    push_synthetic_process_substitution_word(
                        &mut state.current_cmd,
                        &value,
                        &raw,
                        tokens[next_i].end_position,
                    );
                    *i = next_i;
                } else {
                    push_command_word(&mut state.current_cmd, token);
                }
            } else if token.raw.contains("=(") && token.raw.ends_with(')') {
                // GNU parse.y read_token_word: `=(` only opens a compound
                // assignment when the `=` follows a valid assignment LHS --
                // `$(( a=(1+2) ))` keeps `=(` inside the arithmetic word and
                // must never reach the position check.
                let compound_candidate = token
                    .raw
                    .split_once('=')
                    .is_some_and(|(lhs, _)| valid_compound_assignment_lhs(lhs));
                if compound_candidate && !compound_assignment_position_ok(&state.current_cmd) {
                    return reject_compound_assignment_position(tokens, i, state, token);
                }
                // Atomic compound operand after a command word (declare -a
                // e=(...) ): the lexer keeps name=(...) whole and de-quotes
                // the value, which would destroy element quote grouping
                // before the declare builtin sees it. Preserve the raw RHS
                // behind the compound marker like the Assignment path does.
                if let Some((lhs, rhs)) = token.raw.split_once('=') {
                    if valid_compound_assignment_lhs(lhs) {
                        let word = format!(
                            "{lhs}={}{}",
                            crate::executor::types::COMPOUND_ASSIGNMENT_MARKER,
                            rhs
                        );
                        let word_index = state.current_cmd.words.len();
                        note_time_prefix_first_element(
                            &mut state.current_cmd,
                            &token.value,
                            &token.raw,
                            &token.kind,
                            token.end_position,
                        );
                        state
                            .current_cmd
                            .word_metadata
                            .push(build_word_metadata(word_index, &word, &token.raw));
                        state.current_cmd.words.push(word);
                        state.current_cmd.word_kinds.push(TokenKind::Word);
                    } else {
                        push_command_word(&mut state.current_cmd, token);
                    }
                } else {
                    push_command_word(&mut state.current_cmd, token);
                }
            } else {
                push_command_word(&mut state.current_cmd, token);
            }
        }
        TokenKind::Assignment => {
            state.current_cmd.subshell |= state.in_subshell;
            note_command_line(&mut state.current_cmd, token);
            // `name= ( ... )` with an EMPTY value is not a compound
            // assignment — GNU rejects the separated `(` there (the `=(`
            // adjacency is what makes `name=(list)` a compound array
            // assignment; rubash#221). But a NON-EMPTY value followed by
            // `(` is GNU's assignment-prefix + subshell shape
            // (`x=1 (cmd)`, audit corpus niubash#452: oh-my-bash cli.bash
            // `x=plugin::@(disable|enable|load)` is GNU-accepted and can
            // only parse that way), so only the empty-value form is
            // rejected here.
            if state.current_cmd.words.is_empty()
                && tokens
                    .get(*i + 1)
                    .is_some_and(|next| next.kind == TokenKind::Keyword && next.value == "(")
                && !token.raw.ends_with("=(")
                && token
                    .value
                    .rsplit_once('=')
                    .is_some_and(|(_, value)| value.is_empty())
            {
                state.current_cmd.insert_assignment(
                    "__RUBASH_PARSE_ERROR__".to_string(),
                    "unexpected token `('".to_string(),
                );
            }
            if let Some(pos) = token.value.find('=') {
                if state.current_cmd.words.is_empty() {
                    let var_name = token.value[..pos].to_string();
                    let mut var_value = token.value[pos + 1..].to_string();
                    let mut raw_assignment_value = token
                        .raw
                        .split_once('=')
                        .map(|(_, raw)| raw.to_string())
                        .unwrap_or_else(|| var_value.clone());
                    // Bash only treats `name=(...)` as a compound array
                    // assignment when the `(` is adjacent to `=`. The lexer
                    // marks that with a trailing `(` on the raw; `a= (1 2)`
                    // (space) stays a plain assignment and is a syntax error.
                    if token.compound_unclosed {
                        // rubash#413: the lexer's word scan ended at end of
                        // input with the compound list still open (the
                        // element-leading `[...]` subscript arm of
                        // read_token_word, parse.y:5635-5651, can swallow the
                        // `)` that would have closed it, e.g. `x=([)]`).
                        // GNU parse_compound_assignment's clean-EOF arm
                        // (parse.y:7140-7152) reports
                        // "unexpected EOF while looking for matching `)'"
                        // with EXECUTION_FAILURE (exit 1) and never stores
                        // the truncated list.
                        state.current_cmd.insert_assignment(
                            "__RUBASH_PARSE_ERROR_EOF_PAREN__".to_string(),
                            "unexpected EOF while looking for matching `)'".to_string(),
                        );
                    } else if var_value.is_empty() && token.raw.ends_with("=(") {
                        if let Some((compound_value, next_i)) =
                            collect_compound_assignment(tokens, *i)
                        {
                            if let Some(compound_assignment) = compound_assignment_from_word(
                                &token.value,
                                compound_value.clone(),
                                None,
                            ) {
                                state
                                    .current_cmd
                                    .compound_assignments
                                    .push(compound_assignment);
                            }
                            var_value = format!(
                                "{}{}",
                                crate::executor::types::COMPOUND_ASSIGNMENT_MARKER,
                                compound_value
                            );
                            *i = next_i;
                        } else {
                            // The adjacent `(` of a compound array assignment
                            // was never closed before EOF (parse.y:
                            // "unexpected EOF while looking for matching `)'",
                            // reported with status 1 and no source echo).
                            state.current_cmd.insert_assignment(
                                "__RUBASH_PARSE_ERROR_EOF_PAREN__".to_string(),
                                "unexpected EOF while looking for matching `)'".to_string(),
                            );
                        }
                    } else if token.raw.ends_with(')') && token.raw.contains("=(") {
                        // Atomic name=(...) captured whole by the lexer.
                        // next_token consumes the first name character
                        // before skip_word runs, so compound_assignment_start
                        // sees "b=" for a two-character name and keeps the
                        // word atomic while a one-character name splits and
                        // takes the raw-preserving collector above. Preserve
                        // the raw RHS verbatim behind the compound marker
                        // exactly like the Word path does; token.value has
                        // already de-quoted the element grouping the
                        // assoc/array pair parser needs (assoc.tests
                        // wheat=([six]=6 [foo bar]="qux qix")).
                        if let Some((lhs, rhs)) = token.raw.split_once('=') {
                            if valid_compound_assignment_lhs(lhs) && rhs.starts_with('(') {
                                if let Some((op, op_at)) =
                                    find_unquoted_ctrl_op(rhs, token.extglob_gate)
                                {
                                    // `rhs` starts right after the first
                                    // `=`, so its byte `op_at` sits at
                                    // `lhs.len() + 1 + op_at` in the raw.
                                    let (payload, source) = compound_syntax_error_report(
                                        state,
                                        token,
                                        lhs.len() + 1 + op_at,
                                        &op,
                                    );
                                    state.current_cmd.insert_assignment(
                                        "__RUBASH_COMPOUND_SYNTAX_ERROR__".to_string(),
                                        payload,
                                    );
                                    state.current_cmd.insert_assignment(
                                        "__RUBASH_PARSE_SOURCE__".to_string(),
                                        source,
                                    );
                                } else {
                                    var_value = format!(
                                        "{}{}",
                                        crate::executor::types::COMPOUND_ASSIGNMENT_MARKER,
                                        rhs
                                    );
                                }
                            }
                        }
                    }
                    if let Some((value, raw, next_i)) =
                        collect_adjacent_assignment_process_substitution(tokens, *i, token)
                    {
                        var_value.push_str(&value);
                        raw_assignment_value.push_str(&raw);
                        *i = next_i;
                    }
                    let assignment_name = var_name.strip_suffix('+').unwrap_or(&var_name);
                    // wt44/parse4: only the kinds with live consumers are
                    // recorded for assignment RHS values (see
                    // WordMetadata::new); command-substitution and
                    // word-quote records had zero readers (the executor
                    // parses comsub bodies itself at execution).
                    record_extglob_patterns_for_assignment(
                        &mut state.current_cmd,
                        assignment_name,
                        &var_value,
                        &raw_assignment_value,
                        None,
                        token.extglob_gate,
                    );
                    state.current_cmd.insert_assignment_with_raw(
                        var_name,
                        var_value,
                        raw_assignment_value,
                    );
                } else {
                    let mut word = token.value.clone();
                    let raw_word = token.raw.clone();
                    let mut atomic_compound_attached = false;
                    if raw_word.ends_with(')') && raw_word.contains("=(") {
                        let compound_candidate = raw_word
                            .split_once('=')
                            .is_some_and(|(lhs, _)| valid_compound_assignment_lhs(lhs));
                        if compound_candidate
                            && !compound_assignment_position_ok(&state.current_cmd)
                        {
                            return reject_compound_assignment_position(tokens, i, state, token);
                        }
                        // Atomic compound (the lexer keeps name=(...) whole
                        // through whitespace and metacharacters, GNU
                        // read_token_word): mark it and preserve the raw
                        // right-hand side verbatim so element quote grouping
                        // survives into the array storage, exactly like the
                        // split-form path below.
                        if let Some((lhs, rhs)) = raw_word.split_once('=') {
                            if valid_compound_assignment_lhs(lhs) {
                                word = format!(
                                    "{lhs}={}",
                                    crate::executor::types::COMPOUND_ASSIGNMENT_MARKER
                                );
                                word.push_str(rhs);
                                atomic_compound_attached = true;
                            }
                        }
                        // Split-form compound operand after a command word
                        // (declare -a e=( ... )): the lexer ends the word at
                        // the open paren; reassemble the compound through the
                        // quote-preserving collector so element quote
                        // grouping survives into the declare builtin, exactly
                        // like the first-word assignment path above.
                        //
                        // Only for genuinely split words: for an atomic
                        // token the raw RHS above is already verbatim, and
                        // the collector's quote re-joining would re-escape
                        // the element grouping the pair parser needs
                        // (assoc.tests: myarray=(["a]=test1;#a"]="123")).
                        if !atomic_compound_attached {
                            if let Some((compound_value, next_i)) =
                                collect_compound_assignment(tokens, *i)
                            {
                                if let Some((lhs, _)) = raw_word.split_once('=') {
                                    word = format!(
                                        "{lhs}={}{}",
                                        crate::executor::types::COMPOUND_ASSIGNMENT_MARKER,
                                        compound_value
                                    );
                                    *i = next_i;
                                }
                            }
                        }
                    } else if raw_word.ends_with(")'")
                        && raw_word.contains("='(")
                        && state.current_cmd.words.first().is_some_and(|command| {
                            matches!(command.as_str(), "declare" | "typeset" | "local")
                        })
                        && state.current_cmd.words.iter().take(4).any(|argument| {
                            (argument.starts_with('-') || argument.starts_with('+'))
                                && argument.chars().any(|flag| flag == 'a' || flag == 'A')
                        })
                    {
                        // Whole-single-quoted compound operand
                        // (declare -a d='(...)'): mark the value so the
                        // executor keeps it verbatim; the token value already
                        // has the inner element quotes preserved.
                        if let Some((lhs, raw_rhs)) = raw_word.split_once('=') {
                            if valid_compound_assignment_lhs(lhs)
                                && raw_rhs.starts_with("'(")
                                && raw_rhs.ends_with(")'")
                            {
                                // token.value carries the single-quoted body
                                // with the lexer's carriers intact (\x1f for
                                // `$`, \x18 for `"`, ...), so word expansion
                                // leaves it verbatim. GNU defers the compound
                                // expansion to declare_builtin ->
                                // expand_compound_array_assignment
                                // (arrayfunc.c:557) — after earlier operands
                                // have bound — so `declare -a a=('x') d='($a)'
                                // must still see the unexpanded `$a` here. The
                                // \x03 lead-in inside the parens marks the
                                // carriers as deferred SYNTAX (the builtin
                                // decodes them back to real chars and expands)
                                // rather than escape-produced data.
                                let inner = token
                                    .value
                                    .split_once('=')
                                    .map(|(_, value)| value)
                                    .unwrap_or_else(|| &raw_rhs[1..raw_rhs.len() - 1]);
                                // The protected value may lead with the
                                // sq-protection tag (\x1c); keep it and mark
                                // the compound body after it.
                                let (tag, body) = inner
                                    .strip_prefix(crate::executor::markers::IFS_GLUE)
                                    .map(|body| (crate::executor::markers::IFS_GLUE_STR, body))
                                    .unwrap_or(("", inner));
                                let deferred = body
                                    .strip_prefix('(')
                                    .map(|rest| {
                                        format!(
                                            "{tag}({}{rest}",
                                            crate::executor::markers::DEFERRED_COMPOUND_BODY
                                        )
                                    })
                                    .unwrap_or_else(|| inner.to_string());
                                word = format!(
                                    "{lhs}={}{}",
                                    crate::executor::types::COMPOUND_ASSIGNMENT_MARKER,
                                    deferred
                                );
                            }
                        }
                    } else if word.ends_with('=') {
                        if let Some((compound_value, next_i)) =
                            collect_compound_assignment(tokens, *i)
                        {
                            let lhs = token.value.strip_suffix('=').unwrap_or(&token.value);
                            let compound_candidate = valid_compound_assignment_lhs(lhs);
                            if compound_candidate
                                && !compound_assignment_position_ok(&state.current_cmd)
                            {
                                return reject_compound_assignment_position(
                                    tokens, i, state, token,
                                );
                            }
                            if let Some(compound_assignment) = compound_assignment_from_word(
                                &token.value,
                                compound_value.clone(),
                                Some(state.current_cmd.words.len()),
                            ) {
                                state
                                    .current_cmd
                                    .compound_assignments
                                    .push(compound_assignment);
                            }
                            word.push_str(crate::executor::types::COMPOUND_ASSIGNMENT_MARKER);
                            word.push_str(&compound_value);
                            *i = next_i;
                        }
                    }
                    let word_index = state.current_cmd.words.len();
                    if let Some((assignment_name, value)) = word.split_once('=') {
                        // wt44/parse4: see the sibling assignment arm — only
                        // live-consumer kinds are recorded.
                        let raw_assignment_value = raw_word
                            .split_once('=')
                            .map(|(_, raw)| raw)
                            .unwrap_or(value);
                        record_extglob_patterns_for_assignment(
                            &mut state.current_cmd,
                            assignment_name.strip_suffix('+').unwrap_or(assignment_name),
                            value,
                            raw_assignment_value,
                            Some(word_index),
                            token.extglob_gate,
                        );
                    }
                    note_time_prefix_first_element(
                        &mut state.current_cmd,
                        &token.value,
                        &token.raw,
                        &token.kind,
                        token.end_position,
                    );
                    state
                        .current_cmd
                        .word_metadata
                        .push(build_word_metadata(word_index, &word, &raw_word));
                    state.current_cmd.words.push(word);
                    state.current_cmd.word_kinds.push(TokenKind::Word);
                }
            }
        }
        TokenKind::Pipe | TokenKind::PipeErr => {
            if command_is_open_conditional(&state.current_cmd) {
                push_command_word(&mut state.current_cmd, token);
            } else if command_is_empty(&state.current_cmd) {
                // GNU parse.y:1471 `pipeline: pipeline '|' newline_list
                // pipeline` — `|` only ever follows a pipeline, never sits
                // in command-start position. `foo &| bar`, `| foo`,
                // `foo | | bar` and the case-body `a ;| b` are all
                // `syntax error near unexpected token `|'' (rubash#220;
                // `&|` and `;|` are mksh operators GNU rejects).
                let mut error = CommandNode::new();
                error.line = Some(token.position);
                error.insert_assignment(
                    "__RUBASH_PARSE_ERROR_NEAR__".to_string(),
                    format!(
                        "|{}{}",
                        crate::executor::markers::PARSE_ERROR_FIELD_SEP,
                        token.position
                    ),
                );
                // GNU report_syntax_error echoes the offending line in
                // every non-interactive near-token report (parse.y:6814);
                // without the source assignment the executor's NEAR arm
                // cannot echo it (rubash#1140: `echo hi | | echo there`
                // lost the line echo the `|;' shape already had).
                error.insert_assignment(
                    "__RUBASH_PARSE_SOURCE__".to_string(),
                    super::parse_loop::offending_line_text(
                        tokens,
                        *i,
                        state.diagnostic_text.as_deref(),
                        state.source_line_offset,
                    ),
                );
                abort_parse_at_syntax_error(state, error, tokens[*i].position);
                return TokenAction::Break;
            } else {
                // Save current command with pipe flag
                state.current_cmd.subshell |= state.in_subshell;
                // rubash#3028: the connector token is this stage's last
                // token; its line is the stage's parse-end line. The
                // dangling-pipeline EOF fold anchors its carrier on it
                // (GNU reports the end-of-input line: the last token's
                // physical line + 1 — a connector reached via a
                // continuation sits on the later line).
                state.current_cmd.end_line = Some(token.position);
                state.current_cmd.pipe = Some(if token.kind == TokenKind::PipeErr {
                    2
                } else {
                    1
                });
                state
                    .ast
                    .commands
                    .push(std::mem::take(&mut state.current_cmd));
            }
        }
        TokenKind::Semicolon => {
            // Command separator. The lexer folds newline separators into
            // this kind with `line_break` set; GNU's list grammar keeps
            // the connector char on the connection node (parse.y:1264-
            // 1290), and print_cmd.c:288-320 reprints it distinctly in
            // comsub mode — stamp it on the flushed command (rubash#2500).
            state.current_cmd.subshell |= state.in_subshell;
            if !command_is_empty(&state.current_cmd) {
                let mut command = std::mem::take(&mut state.current_cmd);
                command.separator_newline = token.line_break;
                state.ast.commands.push(command);
            }
        }
        TokenKind::RedirectIn => {
            if command_is_open_conditional(&state.current_cmd) {
                push_command_word(&mut state.current_cmd, token);
            } else {
                note_command_line(&mut state.current_cmd, token);
                let fd = redirect_operator_fd(&token.value).or_else(|| {
                    take_adjacent_redirect_fd_prefix(&mut state.current_cmd, tokens, *i)
                });
                let fd_var = redirect_fd_var_prefix(tokens, *i);
                if let Some((mut process_substitution, next_i)) =
                    process_substitution_redirect_target(tokens, *i)
                {
                    process_substitution.redirect_fd = fd;
                    let target = process_substitution.target.clone();
                    state
                        .current_cmd
                        .process_substitutions
                        .push(process_substitution);
                    let redirect =
                        redirect_node_with_fd_var(&token.value, fd, fd_var, &target, false, false);
                    state.current_cmd.redirects.push(redirect.clone());
                    // `{var}` redirects allocate a fresh descriptor (GNU
                    // redir.c redir_varassign) — never the fd-0 mirror.
                    if redirect.fd_var.is_none() && redirect.fd.unwrap_or(0) == 0 {
                        state.current_cmd.redirect_in = Some(Box::new(redirect));
                    }
                    // rubash#3053: procsub target correction — the
                    // target token is the closing `)` (see
                    // redirect_assign.rs for the model).
                    correct_first_word_end_for_redirect_target(
                        &mut state.current_cmd,
                        &tokens[next_i],
                    );
                    *i = next_i;
                } else if let Some((mut process_substitution, next_i)) =
                    process_substitution_word_target(tokens, *i)
                {
                    let (suffix, suffix_raw, joined_i) =
                        collect_process_substitution_suffix(tokens, next_i);
                    if process_substitution_is_adjacent_to_previous_word(tokens, *i)
                        && !state.current_cmd.words.is_empty()
                    {
                        let value = format!(
                            "{}{}{}",
                            state.current_cmd.words.last().cloned().unwrap_or_default(),
                            process_substitution.target,
                            suffix
                        );
                        let raw = format!(
                            "{}{}{}",
                            state
                                .current_cmd
                                .word_metadata
                                .last()
                                .map(|metadata| metadata.raw.as_str())
                                .unwrap_or_else(|| state
                                    .current_cmd
                                    .words
                                    .last()
                                    .map(String::as_str)
                                    .unwrap_or_default()),
                            process_substitution.target,
                            suffix_raw
                        );
                        replace_last_process_substitution_word(
                            &mut state.current_cmd,
                            &value,
                            &raw,
                        );
                        *i = joined_i;
                    } else if let Some((value, raw, joined_i)) =
                        collect_adjacent_process_substitution_word(tokens, *i)
                    {
                        push_synthetic_process_substitution_word(
                            &mut state.current_cmd,
                            &value,
                            &raw,
                            tokens[joined_i].end_position,
                        );
                        *i = joined_i;
                    } else {
                        // rubash#2802: every word intake pairs the word
                        // with its metadata (push_command_word, the
                        // compound-operand arm, the replace arm above) —
                        // the words/word_metadata index alignment is the
                        // invariant index-based consumers read by (the
                        // respawn serializer in command_text.rs). This
                        // arm pushed the word alone, so the serializer
                        // matched no metadata for the procsub word (nor
                        // for any word after it) and single-quoted it
                        // as literal data: async/coproc respawns ran
                        // `cat '<(echo via)'`. Assemble the word the
                        // replace arm's way — span plus glued suffix,
                        // one word (GNU parse.y:5305 read_token_word
                        // builds the word in one pass) — with its
                        // metadata, and consume the suffix tokens.
                        let word_index = state.current_cmd.words.len();
                        process_substitution.word_index = Some(word_index);
                        let value = format!("{}{}", process_substitution.target, suffix);
                        let raw = format!("{}{}", process_substitution.target, suffix_raw);
                        state
                            .current_cmd
                            .process_substitutions
                            .push(process_substitution);
                        note_time_prefix_first_element(
                            &mut state.current_cmd,
                            &value,
                            &raw,
                            &TokenKind::Word,
                            tokens[joined_i].end_position,
                        );
                        state
                            .current_cmd
                            .word_metadata
                            .push(build_word_metadata(word_index, &value, &raw));
                        state.current_cmd.words.push(value);
                        state.current_cmd.word_kinds.push(TokenKind::Word);
                        *i = joined_i;
                    }
                } else if *i + 1 < tokens.len() && is_redirect_target_token(&tokens[*i + 1]) {
                    let (dup_value, dup_raw) =
                        dup_close_target(&mut state.current_cmd, &token.value, &tokens[*i + 1]);
                    let redirect = redirect_node_with_fd_var_raw(
                        &token.value,
                        fd,
                        fd_var,
                        &input_redirect_target(&token.value, &dup_value),
                        &input_redirect_target(&token.value, &dup_raw),
                        false,
                        false,
                    );
                    state.current_cmd.redirects.push(redirect.clone());
                    if redirect.fd_var.is_none() && redirect.fd.unwrap_or(0) == 0 {
                        state.current_cmd.redirect_in = Some(Box::new(redirect));
                    }
                    correct_first_word_end_for_redirect_target(
                        &mut state.current_cmd,
                        &tokens[*i + 1],
                    );
                    *i += 1;
                } else if let Some(error) = missing_redirect_target_node(
                    tokens,
                    *i,
                    state.diagnostic_text.as_deref(),
                    state.source_line_offset,
                ) {
                    abort_parse_at_syntax_error(state, error, tokens[*i].position);
                    return TokenAction::Break;
                }
            }
        }
        TokenKind::RedirectOut => {
            if command_is_open_conditional(&state.current_cmd) {
                push_command_word(&mut state.current_cmd, token);
            } else {
                note_command_line(&mut state.current_cmd, token);
                if let Some(next_i) = assign_redirect_out_target(tokens, *i, &mut state.current_cmd)
                {
                    *i = next_i;
                } else if let Some(error) = missing_redirect_target_node(
                    tokens,
                    *i,
                    state.diagnostic_text.as_deref(),
                    state.source_line_offset,
                ) {
                    abort_parse_at_syntax_error(state, error, tokens[*i].position);
                    return TokenAction::Break;
                }
            }
        }
        TokenKind::Append => {
            note_command_line(&mut state.current_cmd, token);
            if let Some(next_i) = assign_append_target(tokens, *i, &mut state.current_cmd) {
                *i = next_i;
            } else if let Some(error) = missing_redirect_target_node(
                tokens,
                *i,
                state.diagnostic_text.as_deref(),
                state.source_line_offset,
            ) {
                abort_parse_at_syntax_error(state, error, tokens[*i].position);
                return TokenAction::Break;
            }
        }
        TokenKind::RedirectErr => {
            note_command_line(&mut state.current_cmd, token);
            if let Some((mut process_substitution, next_i)) =
                stderr_process_substitution_redirect_target(tokens, *i)
                    .or_else(|| input_process_substitution_after_err_redirect(tokens, *i))
            {
                process_substitution.redirect_fd = Some(2);
                let target = process_substitution.target.clone();
                state
                    .current_cmd
                    .process_substitutions
                    .push(process_substitution);
                let redirect =
                    redirect_node(&token.value, Some(2), &target, false, token.value == "2>|");
                state.current_cmd.redirects.push(redirect.clone());
                state.current_cmd.redirect_err = Some(Box::new(redirect));
                correct_first_word_end_for_redirect_target(&mut state.current_cmd, &tokens[next_i]);
                *i = next_i;
            } else if let Some(next_i) =
                assign_redirect_err_target(tokens, *i, &mut state.current_cmd)
            {
                *i = next_i;
            } else if let Some(error) = missing_redirect_target_node(
                tokens,
                *i,
                state.diagnostic_text.as_deref(),
                state.source_line_offset,
            ) {
                abort_parse_at_syntax_error(state, error, tokens[*i].position);
                return TokenAction::Break;
            }
        }
        TokenKind::RedirectErrAppend => {
            note_command_line(&mut state.current_cmd, token);
            if let Some((mut process_substitution, next_i)) =
                stderr_process_substitution_redirect_target(tokens, *i)
                    .or_else(|| input_process_substitution_after_err_redirect(tokens, *i))
            {
                process_substitution.redirect_fd = Some(2);
                let target = process_substitution.target.clone();
                state
                    .current_cmd
                    .process_substitutions
                    .push(process_substitution);
                let redirect = redirect_node(&token.value, Some(2), &target, true, false);
                state.current_cmd.redirects.push(redirect.clone());
                state.current_cmd.redirect_err_append = Some(Box::new(redirect));
                correct_first_word_end_for_redirect_target(&mut state.current_cmd, &tokens[next_i]);
                *i = next_i;
            } else if let Some(next_i) =
                assign_redirect_err_append_target(tokens, *i, &mut state.current_cmd)
            {
                *i = next_i;
            } else if let Some(error) = missing_redirect_target_node(
                tokens,
                *i,
                state.diagnostic_text.as_deref(),
                state.source_line_offset,
            ) {
                abort_parse_at_syntax_error(state, error, tokens[*i].position);
                return TokenAction::Break;
            }
        }
        TokenKind::HereDoc => {
            note_command_line(&mut state.current_cmd, token);
            // GNU parse.y:561 `redirection: ... LESSLESS WORD` — the
            // delimiter is a WORD. Word-shaped reserved words (`esac`,
            // `in`, ...) read as WORDs in target position (GNU probe:
            // `cat << esac` parses), so the shared target predicate admits
            // them; `('/`)' operator keywords stay rejected. Operator tokens
            // are syntax errors (`cat << ;;` => near `;;', rubash#220).
            if *i + 1 < tokens.len() && is_redirect_target_token(&tokens[*i + 1]) {
                // GNU parse.y read_token_word() (got_token): a digit token
                // is a NUMBER only when the character that ENDED it is `<`
                // or `>` — the grammar's `NUMBER LESS_LESS WORD`
                // (parse.y:629) therefore engages only for the fused
                // spelling. A whitespace-terminated digit word is a plain
                // WORD argument (`echo 3 <<X` prints `3`), so the fd
                // re-fusion must pass the same column-adjacency test as
                // every other redirection arm; the unchecked pop swallowed
                // the argument (rubash#2467).
                let fd = redirect_operator_fd(&token.value).or_else(|| {
                    take_adjacent_redirect_fd_prefix(&mut state.current_cmd, tokens, *i)
                });
                let delimiter_token = &tokens[*i + 1];
                let delimiter = delimiter_token.value.clone();
                state
                    .current_cmd
                    .redirects
                    .push(redirect_node_with_fd_var_raw(
                        &token.value,
                        fd,
                        redirect_fd_var_prefix(tokens, *i),
                        &delimiter,
                        &delimiter_token.raw,
                        false,
                        false,
                    ));
                state.current_cmd.heredoc_redirects.push(heredoc_redirect(
                    &token.value,
                    delimiter_token,
                    fd,
                    redirect_fd_var_prefix(tokens, *i),
                ));
                if fd.is_none() {
                    // GNU stores `here_doc_eof` dequoted (make_cmd.c
                    // string_quote_removal); no carrier bytes may leak
                    // into the `wanted `%s'` warning text.
                    state.current_cmd.heredoc_delimiter =
                        Some(super::redirections::heredoc_delimiter_text(&delimiter));
                }
                correct_first_word_end_for_redirect_target(&mut state.current_cmd, delimiter_token);
                *i += 1;
            } else if let Some(error) = missing_redirect_target_node(
                tokens,
                *i,
                state.diagnostic_text.as_deref(),
                state.source_line_offset,
            ) {
                abort_parse_at_syntax_error(state, error, tokens[*i].position);
                return TokenAction::Break;
            }
        }
        TokenKind::HereString => {
            note_command_line(&mut state.current_cmd, token);
            if let Some((process_substitution, next_i)) =
                any_process_substitution_word_target(tokens, *i + 1)
            {
                assign_here_string_process_substitution(
                    &mut state.current_cmd,
                    &token.value,
                    process_substitution,
                    redirect_fd_var_prefix(tokens, *i),
                );
                correct_first_word_end_for_redirect_target(&mut state.current_cmd, &tokens[next_i]);
                *i = next_i;
            } else if *i + 1 < tokens.len() && is_redirect_target_token(&tokens[*i + 1]) {
                // GNU parse.y:664 `redirection: LESS_LESS_LESS WORD` — the
                // herestring operand is a WORD, so word-shaped reserved words
                // (`in`, `then`, `{`, ...) are operand text, not keywords
                // (CHECK_FOR_RESERVED_WORD parse.y:3170 +
                // reserved_word_acceptable parse.y:5899 — a redirect operator
                // is not an accepting position). Shared predicate with the
                // other redirect-target sites (issue #248).
                assign_here_string_redirect_raw(
                    &mut state.current_cmd,
                    &token.value,
                    &tokens[*i + 1].value,
                    &tokens[*i + 1].raw,
                    redirect_fd_var_prefix(tokens, *i),
                );
                correct_first_word_end_for_redirect_target(&mut state.current_cmd, &tokens[*i + 1]);
                *i += 1;
            } else if let Some(error) = missing_redirect_target_node(
                tokens,
                *i,
                state.diagnostic_text.as_deref(),
                state.source_line_offset,
            ) {
                abort_parse_at_syntax_error(state, error, tokens[*i].position);
                return TokenAction::Break;
            }
        }
        TokenKind::HereDocBody => {
            note_command_line(&mut state.current_cmd, token);
            assign_heredoc_body(
                &mut state.current_cmd,
                &mut state.ast,
                &mut state.heredoc_caller_frames,
                &mut state.heredoc_frames,
                token.value.clone(),
                token.position,
                token.heredoc_end_line,
            );
        }
        TokenKind::And | TokenKind::Or => {
            if command_is_open_conditional(&state.current_cmd) {
                push_command_word(&mut state.current_cmd, token);
            } else if command_is_empty(&state.current_cmd) {
                // A list cannot BEGIN with a connector: GNU yyerror
                // names the connector at its own line and echoes that
                // line (parse.y:6727 -> report_syntax_error,
                // parse.y:6833). The shared unexpected-token producer
                // carries both (and discards the in-progress list the
                // error aborts); the hand-rolled node here stamped no
                // line and no source, so a line-leading `&&' blamed
                // the previous line and dropped the echo (rubash#2739).
                super::parse_loop::push_unexpected_token_error(state, tokens, *i);
            } else {
                // TODO(parse.y/execute_cmd.c): This preserves the AND-OR
                // list connector on simple commands. Full Bash grammar needs
                // a list AST with compound commands and proper precedence.
                state.current_cmd.subshell |= state.in_subshell;
                // rubash#3028: same parse-end stamp as the Pipe arm —
                // the dangling and-or EOF fold anchors on it.
                state.current_cmd.end_line = Some(token.position);
                state.current_cmd.and_or = Some(token.kind == TokenKind::And);
                state
                    .ast
                    .commands
                    .push(std::mem::take(&mut state.current_cmd));
            }
        }
        TokenKind::Background => {
            // TODO(parse.y/jobs.c): Bash starts the preceding pipeline
            // asynchronously and returns immediately. Until job control is
            // represented, keep `&` as a command terminator so redirections
            // apply to the command instead of treating `&` as an argument.
            state.current_cmd.subshell |= state.in_subshell;
            state.current_cmd.background = true;
            state
                .ast
                .commands
                .push(std::mem::take(&mut state.current_cmd));
        }
        TokenKind::Keyword => {
            if command_is_open_conditional(&state.current_cmd)
                && matches!(token.value.as_str(), "(" | ")")
            {
                push_command_word(&mut state.current_cmd, token);
                *i += 1;
                return TokenAction::Continue;
            }

            if token.value == "!"
                && command_is_empty(&state.current_cmd)
                && state
                    .ast
                    .commands
                    .last()
                    .is_some_and(|last| last.pipe.is_some())
            {
                // GNU parse.y:1408-1413: `pipeline_command: ... | BANG
                // pipeline_command` — BANG may only prefix a whole
                // pipeline_command, never follow `|` inside a
                // pipe_sequence (`true | ! true` is `syntax error near
                // unexpected token `!'`, rubash#360). The Pipe action
                // pushed the previous stage with its pipe flag set, so a
                // pending pipe on the last command marks this position.
                // The current command must also be EMPTY: a standalone
                // `!` is the BANG token only in command position, and
                // once this stage has consumed anything — a word
                // (`time ! cat`: `!` is time's argument, 127), an
                // assignment or a redirection (`x=1 ! cat`, `>f ! cat`:
                // `!` is the command NAME, 127) — GNU reads it as an
                // ordinary word (rubash#1840). command_is_empty is
                // exactly that nothing-consumed predicate.
                let mut error = CommandNode::new();
                error.line = Some(token.position);
                error.insert_assignment(
                    "__RUBASH_PARSE_ERROR_NEAR__".to_string(),
                    format!(
                        "!{}{}",
                        crate::executor::markers::PARSE_ERROR_FIELD_SEP,
                        token.position
                    ),
                );
                // GNU report_syntax_error echoes the offending line in
                // every non-interactive near-token report (parse.y:6814);
                // without the source assignment the executor's NEAR arm
                // cannot echo it (rubash#3647: `echo hi | ! true` lost
                // the line echo the `|'-after-`|' shape already had).
                error.insert_assignment(
                    "__RUBASH_PARSE_SOURCE__".to_string(),
                    super::parse_loop::offending_line_text(
                        tokens,
                        *i,
                        state.diagnostic_text.as_deref(),
                        state.source_line_offset,
                    ),
                );
                abort_parse_at_syntax_error(state, error, tokens[*i].position);
                return TokenAction::Break;
            }
            if token.value == "!"
                && (command_is_empty(&state.current_cmd)
                    || command_is_pending_inversion(&state.current_cmd))
            {
                // GNU parse.y:1410-1413 `pipeline_command: BANG
                // pipeline_command' is right-recursive and toggles
                // CMD_INVERT_RETURN (`$2->flags ^= CMD_INVERT_RETURN'), so
                // any run of BANG prefixes may precede a pipeline — and the
                // pipeline_command underneath can itself be a compound
                // (`! ! case x in ... esac' is legal). Accept the toggle
                // while the current command holds ONLY a pending inversion,
                // so a second `!' toggles back off instead of degrading
                // into a `!' word argument (which then steals command
                // position from a following `case' — rubash#257).
                state.current_cmd.inverted = !state.current_cmd.inverted;
                note_command_line(&mut state.current_cmd, token);
                *i += 1;
                return TokenAction::Continue;
            }

            if command_is_pending_pipeline_prefix(state)
                && matches!(
                    token.value.as_str(),
                    "then" | "do" | "else" | "elif" | "fi" | "done" | "esac" | "in"
                )
            {
                // GNU parse.y:469-482 (`error '\n'` → YYABORT when not
                // interactive): the grammar rejects the reserved word and
                // the reader STOPS — no later token of the same input is
                // parsed, and the remaining script lines never run
                // (`echo a | fi` then `echo ok` runs nothing, rc 2 — WSL
                // GNU 5.3.0 probes m5/m6). The canonical abort (pop the
                // in-progress pipeline stages, echo the verbatim offending
                // line) also fixes the report being overridden by the next
                // token (`echo a | fi )` named `)' instead of `fi',
                // rubash#390 e02 family).
                super::parse_loop::push_unexpected_token_error(state, tokens, *i);
                return TokenAction::Break;
            }

            if token.value == "(" && command_is_empty(&state.current_cmd) {
                state.in_subshell = true;
                *i += 1;
                return TokenAction::Continue;
            }

            if token.value == "}" && command_is_pending_pipeline_prefix(state) {
                // GNU parse.y: `}' is a reserved word, and at command position
                // with no open brace group it is a fatal syntax error. That
                // holds behind a pending `!' too: a lone `}' is never a valid
                // command word after BANG (`! }`, `! } { }`, `{ ! } }` are all
                // `syntax error near unexpected token `}'`, rc 2 -- rubash#3648).
                // Before this the `!` arm had already toggled `inverted`, so
                // command_is_empty was false and the `}' fell through to word
                // handling, ran as a command name, and the `!' flipped the
                // not-found failure to rc 0. A group-closing `}' never reaches
                // this arm (parse_brace_group_command consumes it), and a
                // second `!' toggles the inversion back off, so `! ! }` was
                // already an error via the empty arm. A
                // leftover `}' is exactly what parse_matched_pair's
                // P_FIRSTCLOSE|P_DOLBRACE scan leaves behind when a bare `{`
                // does not nest inside `${...}` (parse.y:3974-3980), e.g. the
                // trailing `; }' of `xx=${ f() { x; }; }' (comsub2.tests:45).
                // GNU parses a complete command list before executing any of
                // it, so the syntax error suppresses the commands already
                // parsed on this line (probe: `echo ok; }` must not print
                // `ok`); commands on earlier lines still ran.
                let error_line = token.position;
                while state
                    .ast
                    .commands
                    .last()
                    .is_some_and(|command| command.line == Some(error_line))
                {
                    state.ast.commands.pop();
                }
                note_command_line(&mut state.current_cmd, token);
                state.current_cmd.insert_assignment(
                    "__RUBASH_PARSE_ERROR__".to_string(),
                    format!("unexpected token `{}`", token.value),
                );
                if let Some(source) = parse_error_source_line(
                    tokens,
                    *i,
                    state.diagnostic_text.as_deref(),
                    state.source_line_offset,
                ) {
                    state
                        .current_cmd
                        .insert_assignment("__RUBASH_PARSE_SOURCE__".to_string(), source);
                }
                state
                    .ast
                    .commands
                    .push(std::mem::take(&mut state.current_cmd));
                *i += 1;
                return TokenAction::Continue;
            }

            if token.value == "(" && !command_is_empty(&state.current_cmd) {
                // GNU parse.y:1054 `function_def: WORD '(' ')' newline_list
                // function_body'. The LALR parser shifts a `(' after EXACTLY
                // ONE WORD at command position as a function-head candidate —
                // a pending `!' inversion still allows the shift (GNU
                // `! +(a|b)' errors at `a'), while an assignment or
                // redirection prefix already committed the parse to
                // simple_command (GNU `x=1 y=2 +(a|b)' and `>f (a)' error at
                // the `(' itself). Only `)' may follow the shifted `('; any
                // other token is the yacc error. With two or more words the
                // grammar has no `(' production at all — the error names the
                // `(' itself. yyerror aborts the rest of the input
                // (parse.y:6724 → report_syntax_error parse.y:6833), so the
                // FIRST error is the reported one: `echo +(a|b)' with the
                // extglob gate closed names `(', not the later stray `)'
                // (rubash#332). A line break or end of input right after the
                // shifted `(' is GNU's virtual `newline' token.
                let shifted_function_head = lone_word_function_head_candidate(&state.current_cmd);
                // GNU names the virtual `newline' token when the shift
                // fails at end of input or a line break (`eval 'echo (''
                // probe p14), the next token's own text otherwise (`echo
                // (hi' -> `hi', p21).
                let (offender, name_override) = if shifted_function_head {
                    match tokens.get(*i + 1) {
                        None => (*i, Some("newline")),
                        Some(next) if next.kind == TokenKind::Eof => (*i, Some("newline")),
                        Some(next) if next.kind == TokenKind::Keyword && next.value == ")" => {
                            (*i, None)
                        }
                        Some(next) => (*i + 1, next.line_break.then_some("newline")),
                    }
                } else {
                    (*i, None)
                };
                // rubash#565 (merged with the #563 C4b tuple classifier): the
                // shifted `(' is the token stream's LAST token (or only an Eof
                // sentinel follows). The lexer emits no terminator for a
                // script's final line, but GNU's reader still hands yacc the
                // physical line's NEWLINE token — the function_def production
                // shifted the `(' expecting `)' and rejects THAT token:
                // `syntax error near unexpected token `newline'' with
                // print_offending_line of the `(' line (parse.y:1054 via
                // read_token's parse.y:3774-3790 classification; WSL GNU
                // 5.3.0 probes: `[ (` NL, `f (` NL, `echo (` NL and
                // `bash -c '[ ('` all name `newline`, never `('). The
                // `None'/Eof arms of the classifier above are that
                // classification.
                super::parse_loop::push_unexpected_token_error_named(
                    state,
                    tokens,
                    offender,
                    name_override,
                );
                return TokenAction::Break;
            }

            if token.value == ")" && state.in_subshell {
                if command_is_empty(&state.current_cmd) {
                    if let Some(command) = state.ast.commands.last_mut() {
                        command.subshell_end = true;
                    }
                } else {
                    state.current_cmd.subshell = true;
                    state.current_cmd.subshell_end = true;
                }
                state.in_subshell = false;
                *i += 1;
                // Collect trailing redirections after ) like brace groups do.
                if command_is_empty(&state.current_cmd) {
                    if let Some(command) = state.ast.commands.last_mut() {
                        collect_trailing_redirections(tokens, &mut *i, command);
                    }
                } else {
                    collect_trailing_redirections(tokens, &mut *i, &mut state.current_cmd);
                }
                return TokenAction::Continue;
            }

            // TODO(parse.y): Reserved words are only reserved in specific
            // parser states. If an ordinary command has already started,
            // keep the token text so alias expansion can reparse it later.
            if matches!(token.value.as_str(), "{" | "}") && !command_is_empty(&state.current_cmd) {
                note_command_line(&mut state.current_cmd, token);
                push_command_word(&mut state.current_cmd, token);
                return TokenAction::Advance;
            }

            if !matches!(token.value.as_str(), "(" | ")" | "{" | "}") {
                note_command_line(&mut state.current_cmd, token);
                push_command_word(&mut state.current_cmd, token);
            }
        }
        TokenKind::Eof => {
            return TokenAction::Break;
        }
    }
    TokenAction::Advance
}

fn collect_adjacent_process_substitution_word(
    tokens: &[Token],
    start: usize,
) -> Option<(String, String, usize)> {
    // Provably-empty admission (rubash#117 whitelist discipline): the
    // builder below only returns a value when one of the walked tokens IS a
    // `<(...)`/`>(...)` fragment, and every production
    // `any_process_substitution_word_target` can find requires such a
    // token. Walk the same adjacency run WITHOUT building the two output
    // strings first: the previous code appended every adjacent word's
    // value/raw into two fresh Strings on every ordinary word
    // (`echo value_1` did it twice) only to throw them away when no
    // process substitution was found. GNU parse.y:5305 read_token_word
    // assembles a word in one pass and only a `<(`/`>(` span takes the
    // process-substitution route, so the early answer is the same.
    if !adjacent_run_has_process_substitution(tokens, start) {
        return None;
    }
    let mut index = start;
    let mut end = tokens.get(start)?.column;
    let mut value = String::new();
    let mut raw = String::new();
    let mut saw_process_substitution = false;

    while let Some(token) = tokens.get(index) {
        if !value.is_empty() && token.column != end {
            break;
        }

        if let Some((process_substitution, next_i)) =
            any_process_substitution_word_target(tokens, index)
        {
            value.push_str(&process_substitution.target);
            raw.push_str(&process_substitution.target);
            saw_process_substitution = true;
            let close = tokens.get(next_i)?;
            end = close.column + close.raw.len();
            index = next_i + 1;
            continue;
        }

        if adjacent_word_token(token) {
            value.push_str(&token.value);
            raw.push_str(&token.raw);
            end = token.column + token.raw.len();
            index += 1;
            continue;
        }

        break;
    }

    (saw_process_substitution && index > start).then_some((value, raw, index - 1))
}

/// The allocation-free pre-pass of
/// [`collect_adjacent_process_substitution_word`]: report whether the
/// adjacency run starting at `start` contains a process-substitution
/// target. The walk mirrors the builder's loop exactly (same adjacency
/// test, same `adjacent_word_token` continuation, same `end` tracking),
/// only without the `value`/`raw` accumulation.
fn adjacent_run_has_process_substitution(tokens: &[Token], start: usize) -> bool {
    let mut index = start;
    let mut end = match tokens.get(start) {
        Some(token) => token.column,
        None => return false,
    };
    let mut started = false;
    while let Some(token) = tokens.get(index) {
        if started && token.column != end {
            return false;
        }
        if let Some((substitution, next_i)) = any_process_substitution_word_target(tokens, index) {
            if !substitution.target.is_empty() {
                started = true;
            }
            let Some(close) = tokens.get(next_i) else {
                return true;
            };
            end = close.column + close.raw.len();
            index = next_i + 1;
            continue;
        }
        if adjacent_word_token(token) {
            if !token.value.is_empty() {
                started = true;
            }
            end = token.column + token.raw.len();
            index += 1;
            continue;
        }
        break;
    }
    false
}

fn collect_adjacent_assignment_process_substitution<'a>(
    tokens: &'a [Token],
    current: usize,
    assignment: &Token,
) -> Option<(String, String, usize)> {
    let next = tokens.get(current + 1)?;
    if next.column != assignment.column + assignment.raw.len() {
        return None;
    }
    collect_adjacent_process_substitution_word(tokens, current + 1)
}

fn collect_split_array_element_assignment_word(
    tokens: &[Token],
    start: usize,
) -> Option<(String, String, usize)> {
    let first = tokens.get(start)?;
    if !adjacent_word_token(first) || !first.value.contains('[') || first.value.contains(']') {
        return None;
    }

    let mut value = first.value.clone();
    let mut raw = first.raw.clone();
    let mut end = first.column + first.raw.len();
    let mut index = start + 1;
    while let Some(token) = tokens.get(index) {
        if token.line_break || !adjacent_word_token(token) {
            break;
        }
        let gap = token.column.saturating_sub(end);
        if gap == 0 {
            value.push(' ');
            raw.push(' ');
        } else {
            value.push_str(&" ".repeat(gap));
            raw.push_str(&" ".repeat(gap));
        }
        value.push_str(&token.value);
        raw.push_str(&token.raw);
        end = token.column + token.raw.len();
        if array_element_assignment_from_word(&value, &raw).is_some() {
            return Some((value, raw, index));
        }
        index += 1;
    }

    None
}

/// The physical input line of `tokens[index]` for a `syntax error near
/// unexpected token' node. GNU parse.y:6813-6826 print_offending_line echoes
/// the current `shell_input_line` verbatim (only trailing newlines stripped,
/// leading whitespace kept), so when the original text is available slice
/// that line by the token's script line; the token join below is the
/// no-source fallback and cannot recover the original spacing (rubash#285:
/// `{ :; } }' used to echo a reconstructed `:; }').
fn parse_error_source_line(
    tokens: &[Token],
    index: usize,
    diagnostic_text: Option<&str>,
    source_line_offset: usize,
) -> Option<String> {
    tokens.get(index)?;
    if let Some(text) = diagnostic_text {
        if let Some(line) = tokens[index]
            .position
            .checked_sub(source_line_offset)
            .and_then(|line_in_text| super::parse_loop::source_line_by_number(text, line_in_text))
        {
            return Some(line);
        }
    }
    let mut start = index;
    while start > 0 {
        let previous = &tokens[start - 1];
        if previous.line_break || previous.kind == TokenKind::HereDocBody {
            break;
        }
        start -= 1;
    }

    let mut source = String::new();
    let mut previous_kind = None;
    for token in tokens.iter().skip(start) {
        if token.kind == TokenKind::HereDocBody || (!source.is_empty() && token.line_break) {
            break;
        }
        append_parse_source_token(&mut source, previous_kind.as_ref(), token);
        previous_kind = Some(token.kind.clone());
        if token.line_break {
            break;
        }
    }

    let source = source.trim().to_string();
    (!source.is_empty()).then_some(source)
}

fn append_parse_source_token(source: &mut String, previous: Option<&TokenKind>, token: &Token) {
    if token.raw.is_empty() {
        return;
    }
    if !source.is_empty() && parse_source_needs_space(previous, &token.kind) {
        source.push(' ');
    }
    source.push_str(&token.raw);
}

fn parse_source_needs_space(previous: Option<&TokenKind>, current: &TokenKind) -> bool {
    if previous.is_none() {
        return false;
    }
    if matches!(
        current,
        TokenKind::Semicolon | TokenKind::Background | TokenKind::Pipe | TokenKind::PipeErr
    ) {
        return false;
    }
    if matches!(
        previous,
        Some(
            TokenKind::HereDoc
                | TokenKind::HereString
                | TokenKind::RedirectIn
                | TokenKind::RedirectOut
                | TokenKind::Append
                | TokenKind::RedirectErr
                | TokenKind::RedirectErrAppend
        )
    ) {
        return false;
    }
    true
}

fn adjacent_word_token(token: &Token) -> bool {
    matches!(
        token.kind,
        TokenKind::Word | TokenKind::Variable | TokenKind::CommandSubst | TokenKind::BraceExpand
    )
}

fn push_synthetic_process_substitution_word(
    cmd: &mut CommandNode,
    value: &str,
    raw: &str,
    end_line: usize,
) {
    let mut token = Token::new_with_raw(TokenKind::Word, value, raw, 0);
    // rubash#3053: the assembled word's end line is its last
    // fragment's — push_command_word's first-element accounting
    // (including the post-`time`-prefix candidate) reads it from
    // the token, and the synthetic token has no source position of
    // its own.
    token.end_position = end_line;
    push_command_word(cmd, &token);
    if let Some(metadata) = cmd.word_metadata.last() {
        cmd.process_substitutions
            .extend(metadata.process_substitutions.iter().cloned());
    }
}

fn replace_last_process_substitution_word(cmd: &mut CommandNode, value: &str, raw: &str) {
    let Some(word_index) = cmd.words.len().checked_sub(1) else {
        return;
    };
    cmd.words[word_index] = value.to_string();
    if let Some(kind) = cmd.word_kinds.get_mut(word_index) {
        *kind = TokenKind::Word;
    }
    let metadata = build_word_metadata(word_index, value, raw);
    cmd.process_substitutions
        .extend(metadata.process_substitutions.iter().cloned());
    if let Some(slot) = cmd.word_metadata.get_mut(word_index) {
        *slot = metadata;
    } else {
        cmd.word_metadata.push(metadata);
    }
}

fn process_substitution_is_adjacent_to_previous_word(tokens: &[Token], index: usize) -> bool {
    let Some(previous) = index
        .checked_sub(1)
        .and_then(|previous| tokens.get(previous))
    else {
        return false;
    };
    adjacent_word_token(previous) && tokens[index].column == previous.column + previous.raw.len()
}

pub(super) fn collect_process_substitution_suffix(
    tokens: &[Token],
    close_index: usize,
) -> (String, String, usize) {
    let Some(close) = tokens.get(close_index) else {
        return (String::new(), String::new(), close_index);
    };
    let mut value = String::new();
    let mut raw = String::new();
    let mut end = close.column + close.raw.len();
    let mut index = close_index + 1;

    while let Some(token) = tokens.get(index) {
        if token.column != end || !adjacent_word_token(token) {
            break;
        }
        value.push_str(&token.value);
        raw.push_str(&token.raw);
        end = token.column + token.raw.len();
        index += 1;
    }

    (value, raw, index.saturating_sub(1))
}

/// GNU parse.y:5791-5810 + builtins/mkbuiltins.c:157 assignment_builtins:
/// a `=(` inside a command word only lexes as a compound assignment where
/// an assignment statement is acceptable (PST_ASSIGNOK) — command position
/// (every preceding word is an assignment), after an assignment builtin
/// (alias/declare/export/local/readonly/typeset), or after eval/let.
/// Elsewhere the `(` is an unexpected token, e.g.
/// `printf "%s\n" -a a=(a 'b  c')` (array1.sub:1).
///
/// rubash#1786: the words judged are the TIMED command's own. GNU's
/// grammar derives the timed command from pipeline_command
/// (parse.y:1416 `timespec pipeline_command`), so the simple command
/// inside starts in pristine command position; a recorded `time` head
/// (with its operand window, and any nested `time` heads behind it) is
/// the timespec's, not the simple command's, and is skipped before the
/// per-word rule runs — making the timed and untimed verdicts identical
/// by construction. Only a head recorded as the reserved word strips:
/// a plain-word `time` head (quoted, or reclassified by the lexer) is
/// a command name and fails the rule like any other command word.
fn compound_assignment_position_ok(command: &CommandNode) -> bool {
    let words = &command.words[time_prefix_word_count(command)..];
    for word in words {
        let is_assignment_word = word
            .split_once('=')
            .is_some_and(|(lhs, _)| valid_compound_assignment_lhs(lhs));
        if !is_assignment_word {
            return matches!(
                word.as_str(),
                "alias" | "declare" | "export" | "local" | "readonly" | "typeset" | "eval" | "let"
            );
        }
    }
    true
}

/// The number of leading words of `command` consumed by recorded
/// `time` timespec heads (each head's operand window included, nested
/// heads iterated). Zero when the head is a plain word, when no `time`
/// head is present, or when a recorded non-keyword kind vetoes the
/// head — the same recorded-classification gates
/// `time_prefix_from_command` applies before folding.
fn time_prefix_word_count(command: &CommandNode) -> usize {
    // rubash#1355: an assignment word recorded BEFORE the head makes
    // the head a command name, not the keyword — nothing strips.
    // Behind a genuine head, the timed command's own leading words
    // are not yet classified at this point (they still sit in the
    // word list), so the recorded assignment channels are empty
    // exactly when every recorded assignment precedes the head.
    // This is the same refusal set time_prefix_from_command applies
    // before folding.
    if !command.assignments.is_empty()
        || !command.compound_assignments.is_empty()
        || !command.array_element_assignments.is_empty()
    {
        return 0;
    }
    if command.time_head_plain_word {
        return 0;
    }
    let aligned_kinds = command.word_kinds.len() == command.words.len();
    let aligned_metadata = if command.word_metadata.len() == command.words.len() {
        Some(command.word_metadata.as_slice())
    } else {
        None
    };
    let mut start = 0;
    while command.words.get(start).map(String::as_str) == Some("time")
        && (!aligned_kinds || command.word_kinds.get(start) == Some(&TokenKind::Keyword))
    {
        let scan = super::parse_loop::scan_time_prefix_words(
            &command.words[start..],
            aligned_metadata.map(|entries| &entries[start..]),
        );
        start += scan.next;
    }
    start
}

/// Whether `state.current_cmd` has not yet started a command — it is
/// either empty or holds only `pipeline_command` prefixes (`!` negation
/// and/or `time` `timespec` heads with their `-p`/`--`/`!` operands,
/// provided `time` did not follow a pipe).
///
/// In GNU `parse.y`, `pipeline_command` derives `BANG pipeline_command`,
/// `timespec pipeline_command`, or `pipeline`, so a reserved word
/// (`then`, `do`, `else`, `elif`, `fi`, `done`, `esac`, `}`) immediately
/// following `!` or `time` is still in reserved-word position and is a
/// syntax error rather than a command name (rubash#3648, rubash#3833).
fn command_is_pending_pipeline_prefix(state: &ParseState) -> bool {
    let cmd = &state.current_cmd;
    if command_is_empty(cmd) || command_is_pending_inversion(cmd) {
        return true;
    }
    let prefix_count = time_prefix_word_count(cmd);
    if prefix_count == 0 || prefix_count != cmd.words.len() {
        return false;
    }
    // GNU parse.y:3286 `time_command_acceptable`: `time` after `|` is an
    // ordinary command word, not a `timespec` prefix.
    if state
        .ast
        .commands
        .last()
        .is_some_and(|last| last.pipe.is_some())
    {
        return false;
    }
    let mut bare = cmd.clone();
    bare.inverted = false;
    bare.words.clear();
    command_is_empty(&bare)
}

/// Emit the GNU `syntax error near unexpected token `('` parse error for a
/// `=(` word in a position where assignments are not acceptable. GNU parses
/// the whole line before executing any of it (same as the `}` case above),
/// so commands already parsed on this line are suppressed.
fn reject_compound_assignment_position(
    tokens: &[Token],
    i: &mut usize,
    state: &mut ParseState,
    token: &Token,
) -> TokenAction {
    let error_line = token.position;
    while state
        .ast
        .commands
        .last()
        .is_some_and(|command| command.line == Some(error_line))
    {
        state.ast.commands.pop();
    }
    state.current_cmd.insert_assignment(
        "__RUBASH_PARSE_ERROR__".to_string(),
        "unexpected token `('".to_string(),
    );
    if let Some(source) = parse_error_source_line(
        tokens,
        *i,
        state.diagnostic_text.as_deref(),
        state.source_line_offset,
    ) {
        state
            .current_cmd
            .insert_assignment("__RUBASH_PARSE_SOURCE__".to_string(), source);
    }
    state
        .ast
        .commands
        .push(std::mem::take(&mut state.current_cmd));
    *i += 1;
    TokenAction::Continue
}

/// Name-side validator for atomic compound assignments: optional
/// `name[subscript]` head, then identifier rules (GNU arrayfunc.c).
/// GNU general.c:288 valid_identifier: the FIRST character must be a
/// legal starter (ASCII letter or `_`) — a digit-leading head such as
/// `9bad` is not a compound-assignment LHS (rubash#3186), so the word
/// stays plain and the builtin reports InvalidId on the flat word
/// instead of the compound arm leaking markers into the diagnostic.
fn valid_compound_assignment_lhs(lhs: &str) -> bool {
    // GNU general.c:519 assignment(): `name+=` is an assignment word (`+` is
    // valid only immediately before `=`), so `name+=(list)` opens a compound
    // assignment exactly like `name=(list)` — compound_assignment_start
    // (lexer/word.rs) applies the same single-trailing-`+` strip.
    let lhs = lhs.strip_suffix('+').unwrap_or(lhs);
    let head = if lhs.ends_with(']') {
        let Some(open) = lhs.rfind('[') else {
            return false;
        };
        let subscript = &lhs[open + 1..lhs.len() - 1];
        if subscript.contains('[') || subscript.contains(']') {
            return false;
        }
        &lhs[..open]
    } else {
        lhs
    };
    let bytes = head.as_bytes();
    !bytes.is_empty()
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
        && bytes.iter().any(|b| b.is_ascii_alphabetic() || *b == b'_')
}

/// Scan the raw text of a compound assignment value `( ... )` for an
/// unquoted control operator (&, |, ;, <, >) that GNU's
/// parse_compound_assignment rejects as a syntax error.
///
/// GNU parse_compound_assignment (parse.y:7140) uses read_token(READ)
/// to tokenize; `$(...)`, `${...}` and backtick command substitutions
/// are consumed as part of a WORD token, so control operators inside
/// them are NOT syntax errors at the compound-assignment level. This
/// scanner must skip those constructs the same way.
/// The token text GNU's yyerror names when read_token (parse.y
/// read_token's operator table) produces an operator at byte `i` of a
/// compound-assignment element: the FULL operator (`<>' / `>>' / `;&' /
/// `<<<' ...), never its first byte alone. A `<`/`>` immediately after
/// a word consisting solely of digits is read as the IO_NUMBER token
/// first (parse.y read_token's io_number production), so the digits are
/// the named token (`a=( 2> )` names `2'). `word_begin` is the byte
/// index where the current element word started.
fn ctrl_op_token_text(bytes: &[u8], i: usize, word_begin: usize) -> String {
    let c = bytes[i];
    if (c == b'<' || c == b'>')
        && i > word_begin
        && bytes[word_begin..i]
            .iter()
            .all(|byte| byte.is_ascii_digit())
    {
        return String::from_utf8_lossy(&bytes[word_begin..i]).into_owned();
    }
    let rest = &bytes[i..];
    let candidates: &[&[u8]] = match c {
        b'<' => &[b"<<-", b"<<<", b"<<", b"<&", b"<>"],
        b'>' => &[b">>", b">&", b">|"],
        b'&' => &[b"&>>", b"&>", b"&&"],
        b'|' => &[b"||", b"|&"],
        b';' => &[b";;&", b";;", b";&"],
        _ => &[],
    };
    for candidate in candidates {
        if rest.starts_with(candidate) {
            return String::from_utf8_lossy(candidate).into_owned();
        }
    }
    // `c` is one of the ASCII operator bytes matched above (or the
    // caller's `(`), so the one-byte slice is always valid UTF-8.
    std::str::from_utf8(&bytes[i..i + 1])
        .unwrap_or_default()
        .to_string()
}

/// rubash#4284: the report payload and echoed source of a compound-
/// assignment token error whose operator sits at byte `op_byte` of
/// `token.raw`. GNU's token loop (parse.y:7140-7158) reads the operator
/// through read_token on the operator's OWN physical line, so yyerror's
/// report_syntax_error names `line_number` at the operator
/// (parse.y:6861) and print_offending_line echoes that one physical
/// input line verbatim (parse.y:6814-6826, shell_input_line) — not the
/// assignment's first line, and not the whole multi-line list (a quote
/// or a newline inside the list carries the operator onto a later
/// line: `f=('a'"b"'c)<NL>printf '<%s>' ...` names line 2 and echoes the
/// `printf` line). The payload is `message SEP line`
/// (PARSE_ERROR_FIELD_SEP, the parse-error payload convention); the
/// source is the physical line sliced from the parse's original text,
/// or, without one, that line's share of the token raw.
fn compound_syntax_error_report(
    state: &ParseState,
    token: &Token,
    op_byte: usize,
    op: &str,
) -> (String, String) {
    let raw = token.raw.as_str();
    let error_line = compound_operator_physical_line(state, token, op_byte);
    let source = state
        .diagnostic_text
        .as_deref()
        .and_then(|text| {
            error_line
                .checked_sub(state.source_line_offset)
                .and_then(|line_in_text| {
                    super::parse_loop::source_line_by_number(text, line_in_text)
                })
        })
        .unwrap_or_else(|| {
            let start = raw[..op_byte].rfind('\n').map_or(0, |at| at + 1);
            let end = raw[op_byte..]
                .find('\n')
                .map_or(raw.len(), |at| op_byte + at);
            raw[start..end].to_string()
        });
    (
        format!(
            "unexpected token `{op}'{}{error_line}",
            crate::executor::markers::PARSE_ERROR_FIELD_SEP
        ),
        source,
    )
}

/// rubash#4284: the PHYSICAL line holding byte `op_byte` of `token.raw`.
/// GNU's shell_getc bumps line_number for every physical line it reads,
/// elided `\<newline>` continuations included (parse.y:2504/2846), but the
/// lexer drops those joins from the token text — only the token's start
/// and end lines (`position`, `end_position`, rubash#3028) still count
/// them. When the raw's own newlines already account for every line the
/// token spans, the prefix count is exact. Otherwise the elided joins are
/// located by walking the raw against the parse's physical source text in
/// lockstep from the token's start line: a source `\<newline>` the raw
/// does not carry is a crossed line. A walk that cannot match (an
/// alias-expanded token, no source text) keeps the prefix count.
fn compound_operator_physical_line(state: &ParseState, token: &Token, op_byte: usize) -> usize {
    let raw = token.raw.as_bytes();
    let counted = token.position + token.raw[..op_byte].matches('\n').count();
    if token.position + token.raw.matches('\n').count() >= token.end_position {
        return counted;
    }
    let Some(text) = state.diagnostic_text.as_deref() else {
        return counted;
    };
    let Some(first_line) = token.position.checked_sub(state.source_line_offset) else {
        return counted;
    };
    let line_start = if first_line <= 1 {
        0
    } else {
        match text.match_indices('\n').nth(first_line - 2) {
            Some((at, _)) => at + 1,
            None => return counted,
        }
    };
    let line_end = text[line_start..]
        .find('\n')
        .map_or(text.len(), |at| line_start + at);
    let source = text.as_bytes();
    let walk = |start: usize| -> Option<usize> {
        let (mut at, mut matched, mut crossed) = (start, 0usize, 0usize);
        while matched < op_byte {
            if source.get(at) == raw.get(matched) {
                if raw[matched] == b'\n' {
                    crossed += 1;
                }
                at += 1;
                matched += 1;
            } else if source.get(at) == Some(&b'\\') && source.get(at + 1) == Some(&b'\n') {
                at += 2;
                crossed += 1;
            } else {
                return None;
            }
        }
        // Joins directly before the operator are crossed too.
        while source.get(at) == Some(&b'\\') && source.get(at + 1) == Some(&b'\n') {
            at += 2;
            crossed += 1;
        }
        (source.get(at) == raw.get(op_byte)).then_some(crossed)
    };
    (line_start..line_end)
        .filter(|&start| source.get(start) == raw.first())
        .find_map(walk)
        .map_or(counted, |crossed| token.position + crossed)
}

/// The first unquoted operator token of a compound-assignment value (see
/// the doc above `ctrl_op_token_text`), with the byte index in `value`
/// where the operator was read (the reported token text may be an
/// IO_NUMBER digit run starting earlier on the same line).
fn find_unquoted_ctrl_op(value: &str, extglob: bool) -> Option<(String, usize)> {
    let bytes = value.as_bytes();
    let mut i = 0;
    if i < bytes.len() && bytes[i] == b'(' {
        i += 1;
    }
    // Byte index where the current element word began (after the last
    // blank or the opening paren) — the io_number look-back in
    // ctrl_op_token_text reads the digit run from here.
    let mut word_begin = i;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut backtick_depth = 0i32;
    // GNU parse.y:3629-3642 read_token: a `#' at a token start comments out
    // the rest of the line, and parse.y:7131-7135 allows newlines inside a
    // compound assignment — so a comment line in `name=( ... )' never
    // reaches the parser and its `&'/`<'/... text cannot be a syntax error.
    let mut word_start = true;
    // The previous byte of the CURRENT element word (0 at word start) and
    // whether it was backslash-carried — the extglob group admission below
    // must see an UNESCAPED pattern operator immediately before the `('
    // (parse.y:5466 checks the live character, not the escaped-pair text).
    let mut prev_word_byte: u8 = 0;
    let mut prev_escaped = false;
    while i < bytes.len() {
        let c = bytes[i];
        if escaped {
            escaped = false;
            prev_escaped = true;
            prev_word_byte = c;
            word_start = false;
            i += 1;
            continue;
        }
        // Inside backticks, everything is literal until the closing `
        if backtick_depth > 0 {
            match c {
                b'\\' if !in_single => escaped = true,
                b'`' if !in_single && !in_double => backtick_depth -= 1,
                _ => {}
            }
            prev_word_byte = c;
            word_start = false;
            i += 1;
            continue;
        }
        match c {
            b'\\' if !in_single => {
                escaped = true;
            }
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'#' if !in_single && !in_double && word_start => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            // Skip $'...' ANSI-C single-quoted string (parse.y:5552-5576
            // read_token_word -> parse_matched_pair with P_ALLOWESC).
            b'$' if !in_single && !in_double && i + 1 < bytes.len() && bytes[i + 1] == b'\'' => {
                i = skip_ansi_single_quoted(bytes, i + 2);
                prev_word_byte = b'\'';
                word_start = false;
                continue;
            }
            // Skip $(...) command substitution — GNU read_token_word
            // consumes it as one unit; control operators inside are
            // part of the subshell, not the compound assignment.
            b'$' if !in_single && i + 1 < bytes.len() && bytes[i + 1] == b'(' => {
                i = skip_dollar_paren(bytes, i + 2);
                prev_word_byte = b')';
                word_start = false;
                continue;
            }
            // Skip ${...} parameter expansion — same reasoning.
            b'$' if !in_single && i + 1 < bytes.len() && bytes[i + 1] == b'{' => {
                i = skip_dollar_brace(bytes, i + 2);
                prev_word_byte = b'}';
                word_start = false;
                continue;
            }
            // Skip backtick command substitution.
            b'`' if !in_single && !in_double => {
                backtick_depth += 1;
            }
            // GNU parse.y:7140 parse_compound_assignment reads each element
            // through read_token; a `<('/`>(' process substitution is read
            // as part of the element WORD (read_token's redirection branch
            // at parse.y:3794-3796 hands `<`+`(` to the word scanner, and
            // read_token_word's shellexp arm at parse.y:5490-5524 consumes
            // the `(list)` body into the token), so `a=(<(echo e))` and
            // `a=(x<(echo e)y)` are legal elements (rubash#339). A `<`/`>`
            // NOT followed by `(` is still the redirection operator and the
            // compound loop's yyerror names it (`a=(<x)` -> `unexpected
            // token \`<'`, GNU-verified).
            b'<' | b'>'
                if !in_single
                    && !in_double
                    && bytes.get(i + 1) == Some(&b'(')
                    && let Some(end) = skip_procsub_paren(bytes, i + 2) =>
            {
                i = end;
                prev_word_byte = b')';
                word_start = false;
                continue;
            }
            // An element-LEADING `[` opens the subscript span GNU
            // read_token_word consumes with parse_matched_pair
            // (parse.y:5635-5651, P_ARRAYSUB): brackets nest, quotes and
            // backticks are units, and every other byte — parens
            // included — is span data, so `[(x)]=v` is a valid
            // associative element whose key is the literal `(x)`
            // (rubash#1346). Only the leading bracket gets the span;
            // a mid-word `[` is ordinary text and a following `(` still
            // hits the rejection below (rubash#360).
            b'[' if !in_single && !in_double && word_start => {
                i = skip_compound_subscript_span(bytes, i + 1);
                prev_word_byte = b']';
                prev_escaped = false;
                word_start = false;
                continue;
            }
            b'&' | b'|' | b';' | b'<' | b'>' if !in_single && !in_double => {
                return Some((ctrl_op_token_text(bytes, i, word_begin), i));
            }
            // GNU parse.y:7104-7160 parse_compound_assignment's element
            // loop accepts only WORD and ASSIGNMENT_WORD tokens: a `('
            // read at element position (or mid-word — read_token returns
            // it as its own token, ending the word) is the subshell
            // token and hits the loop's yyerror: `var=( (1 2) )`,
            // `var=(x(y z))` and `var=([2]=(3 4))` all report
            // `syntax error near unexpected token `('` (rubash#360).
            // Quoted `'('`/`"("` and escaped `\(` stay word content, and
            // `$(`/backtick/procsub bodies were consumed above.
            //
            // extglob admission (rubash#389): with the parse-time extglob
            // gate open, read_token_word (parse.y:5466, `extended_glob &&
            // PATTERN_CHAR (character)`) consumes the balanced group after
            // an unescaped `@ * + ? !` (syntax.h:90-92 PATTERN_CHAR) as
            // part of the element word via parse_matched_pair, so
            // `arr=(@(foo|bar) [name]=+(test|bench))` parses (GNU-verified:
            // the element stays one word, spaces inside `@(a | b)` included,
            // while `\@(`, `'@'(` and a bare `r(` still hit this rejection).
            b'(' if !in_single && !in_double => {
                let group_end = if extglob
                    && !prev_escaped
                    && matches!(prev_word_byte, b'@' | b'*' | b'+' | b'?' | b'!')
                {
                    skip_procsub_paren(bytes, i + 1)
                } else {
                    None
                };
                if let Some(end) = group_end {
                    i = end;
                    prev_word_byte = b')';
                    prev_escaped = false;
                    word_start = false;
                    continue;
                }
                return Some(("(".to_string(), i));
            }
            _ => {}
        }
        word_start = matches!(c, b' ' | b'\t' | b'\n' | b'\r');
        if word_start {
            word_begin = i + 1;
        }
        if !word_start {
            prev_word_byte = c;
        } else {
            prev_word_byte = 0;
        }
        prev_escaped = false;
        i += 1;
    }
    None
}

/// Skip from just after an element-leading `[` in a compound assignment
/// to the index just past the matching `]`. Mirrors the lexer's
/// Skip from just after `$'` to the matching `'`, honoring backslash escapes
/// inside ANSI-C single-quoted strings (GNU parse.y:5552-5576).
fn skip_ansi_single_quoted(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == b'\'' {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

/// skip_compound_element_subscript (parse.y:3906 parse_matched_pair
/// P_ARRAYSUB): `[`/`]` pairs nest, single/double quotes and backticks
/// are consumed as units, backslash escapes the next byte, and every
/// other byte (parens included) is span data. An unterminated span runs
/// to end of input; that family is diagnosed elsewhere.
fn skip_compound_subscript_span(bytes: &[u8], mut i: usize) -> usize {
    let mut depth = 1i32;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_backtick = false;
    let mut escaped = false;
    while i < bytes.len() && depth > 0 {
        let c = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        match c {
            b'\\' if !in_single => escaped = true,
            b'$' if !in_single
                && !in_double
                && !in_backtick
                && i + 1 < bytes.len()
                && bytes[i + 1] == b'\'' =>
            {
                i = skip_ansi_single_quoted(bytes, i + 2);
                continue;
            }
            b'\'' if !in_double && !in_backtick => in_single = !in_single,
            b'"' if !in_single && !in_backtick => in_double = !in_double,
            b'`' if !in_single => in_backtick = !in_backtick,
            b'[' if !in_single && !in_double && !in_backtick => depth += 1,
            b']' if !in_single && !in_double && !in_backtick => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    i
}

/// Skip from just after `$(` to the matching `)`, respecting nested
/// `$(...)`, `${...}`, quotes, and backticks.
fn skip_dollar_paren(bytes: &[u8], mut i: usize) -> usize {
    let mut depth = 1i32;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    while i < bytes.len() && depth > 0 {
        let c = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        match c {
            b'\\' if !in_single => escaped = true,
            b'$' if !in_single && !in_double && i + 1 < bytes.len() && bytes[i + 1] == b'\'' => {
                i = skip_ansi_single_quoted(bytes, i + 2);
                continue;
            }
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'$' if !in_single && i + 1 < bytes.len() && bytes[i + 1] == b'(' => {
                depth += 1;
                i += 1;
            }
            b')' if !in_single && !in_double => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    i
}

/// Index just past the closing backquote of the backquote command
/// substitution whose opening backquote sits at `tick` in `bytes` —
/// or None when the span never closes. Byte twin of the lexer's
/// `skip_backtick_corrected` (lexer/skip.rs), same rules: a
/// backslash carries the next byte, the first other backquote
/// closes. Used by skip_procsub_paren so a backquote group is
/// skipped whole (rubash#3354).
fn skip_backtick_bytes(bytes: &[u8], mut i: usize) -> Option<usize> {
    i += 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'`' {
            return Some(i + 1);
        }
        i += 1;
    }
    None
}

/// Skip from just after the `(` of a `<(`/`>(` process substitution to the
/// index just past the matching `)`. Quote/escape/nesting rules mirror
/// GNU parse_matched_pair (parse.y:3877) as invoked by the read_token_word
/// shellexp arm (parse.y:5490-5524). Returns `None` when the group never
/// closes (the caller then treats the `<`/`>` as an operator, matching the
/// yyerror a truncated word produces).
///
/// A backquote group is skipped whole (skip_backtick_bytes, the byte
/// twin of the lexer's skip_backtick_corrected): its interior — an
/// unmatched `(` or a quote that would corrupt this walker's quote
/// state — belongs to the inner command text, never to this span's
/// paren depth (rubash#3354; the char twin is embedded_procsub_close
/// in parser/process_substitution.rs).
fn skip_procsub_paren(bytes: &[u8], mut i: usize) -> Option<usize> {
    let mut depth = 1i32;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    while i < bytes.len() && depth > 0 {
        let c = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        match c {
            b'\\' if !in_single => escaped = true,
            b'$' if !in_single && !in_double && i + 1 < bytes.len() && bytes[i + 1] == b'\'' => {
                i = skip_ansi_single_quoted(bytes, i + 2);
                continue;
            }
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            // A backquote group is a unit at this span's level (see the
            // fn doc): skip it whole so its interior parens/quotes
            // never touch this walker's depth or quote state. The
            // gate is `!in_single` only — a backquote group stays
            // active inside double quotes. An unclosed group falls
            // through to the plain walk below.
            b'`' if !in_single && let Some(end) = skip_backtick_bytes(bytes, i) => {
                i = end;
                continue;
            }
            b'$' if !in_single
                && !in_double
                && i + 1 < bytes.len()
                && bytes[i + 1] == b'('
                && let Some(end) = skip_procsub_paren(bytes, i + 2) =>
            {
                i = end;
                continue;
            }
            b'(' if !in_single && !in_double => depth += 1,
            b')' if !in_single && !in_double => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    if depth == 0 {
        Some(i)
    } else {
        None
    }
}

/// Skip from just after `${` to the matching `}`, respecting nested
/// `${...}` and quotes.
fn skip_dollar_brace(bytes: &[u8], mut i: usize) -> usize {
    let mut depth = 1i32;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    while i < bytes.len() && depth > 0 {
        let c = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        match c {
            b'\\' if !in_single => escaped = true,
            b'$' if !in_single && !in_double && i + 1 < bytes.len() && bytes[i + 1] == b'\'' => {
                i = skip_ansi_single_quoted(bytes, i + 2);
                continue;
            }
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'{' if !in_single && !in_double => depth += 1,
            b'}' if !in_single && !in_double => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    i
}

#[cfg(test)]
mod ansi_quote_span_tests {
    #[test]
    fn compound_assignment_scans_ansi_single_quoted_metacharacters() {
        let mut session = crate::api::Session::builder().build().unwrap();
        let out = session
            .run_line(
                "f=($'\\'(' $'\\')' $'\\';' $'\\'|' $'\\'&' $'\\'<' $'\\'>') && \
                 [[ ${#f[@]} -eq 7 && ${f[0]} == \"'(\" && ${f[2]} == \"';\" && ${f[6]} == \"'>\" ]]",
            )
            .unwrap();
        assert_eq!(out.status, 0);
    }
}
