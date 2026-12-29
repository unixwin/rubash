use super::super::*;
use crate::lexer::{Token, TokenKind};

/// Index just past the `esac` that closes the case command starting at
/// `start`, counting nested `case`/`esac` keyword pairs. Falls back to
/// the end of input when no closing `esac` exists (genuinely unterminated
/// case), preserving the historical consume-everything behavior there.
pub(super) fn case_command_end_index(tokens: &[Token], start: usize) -> usize {
    let mut depth = 0usize;
    let mut index = start;
    while index < tokens.len() {
        // rubash#1721: only structural `case'/`esac' count — a
        // keyword-spelled argument word inside a clause body
        // (`echo esac') is not the case's own keyword (GNU parse.y:
        // 3168 CHECK_FOR_RESERVED_WORD).
        if tokens[index].structural_keyword() && is_keyword(tokens, index, "case") {
            depth += 1;
        } else if tokens[index].structural_keyword() && is_keyword(tokens, index, "esac") {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return index + 1;
            }
        }
        index += 1;
    }
    tokens.len()
}

pub(in super::super) fn case_parse_error_message(_tokens: &[Token], _start: usize) -> &'static str {
    "unexpected token `esac'"
}
/// Physical input line of `tokens[index]` for a pattern-position error echo,
/// reconstructed from same-line token raws. Synthetic line-break separators
/// carry no source text and are skipped (GNU y.error echoes the line as
/// read, e.g. `y|' — not `y|;').
pub(super) fn pattern_error_line_text(tokens: &[Token], index: usize) -> String {
    let line = tokens[index].position;
    let mut start = index;
    while start > 0 && tokens[start - 1].position == line {
        start -= 1;
    }
    let mut text = String::new();
    let mut prev_end: Option<usize> = None;
    let mut first = true;
    for token in &tokens[start..] {
        if token.position != line {
            break;
        }
        if token.kind == TokenKind::Semicolon && token.line_break {
            continue;
        }
        // HereDocBody tokens carry no source text of this physical
        // line either: a real body lives on the following lines, and
        // the synthetic end-of-input body is a lone marker byte
        // (rubash#2687: blaming a `<<' in pattern position echoed a
        // trailing \x1f from that token).
        if token.kind == TokenKind::HereDocBody {
            continue;
        }
        // GNU y.error echoes the physical line verbatim (parse.y
        // report_syntax_error -> the saved shell_input_line), so keep the
        // original inter-token whitespace captured in `leading_ws` instead
        // of normalizing to single spaces (rubash#131 reproducer:
        // `  -?([a-z])+([0-9])) echo m ;;' keeps its two-space indent).
        if first {
            text.push_str(&token.leading_ws);
            first = false;
        } else if !token.leading_ws.is_empty() {
            text.push_str(&token.leading_ws);
        } else if let Some(end) = prev_end {
            if token.column > end {
                text.push(' ');
            }
        }
        text.push_str(&token.raw);
        prev_end = Some(token.column + token.raw.len());
    }
    text
}

/// The name GNU's report_syntax_error (parse.y:6833) gives the token
/// that arrived where the case grammar expected something else: a
/// line-break separator reports as `newline', a hard `;' as `;', a word
/// in its source form (quotes intact — error_token_from_token returns
/// the WORD's read text), anything else by its token value.
pub(super) fn case_offender_text(token: &Token) -> String {
    match token.kind {
        TokenKind::Semicolon => {
            if token.line_break {
                "newline".to_string()
            } else {
                ";".to_string()
            }
        }
        TokenKind::Word
        | TokenKind::Variable
        | TokenKind::Assignment
        | TokenKind::CommandSubst
        | TokenKind::BraceExpand => token.raw.clone(),
        _ => token.value.clone(),
    }
}

/// A `syntax error near unexpected token' node in this module's
/// established pattern-position encoding (NEAR spec + the physical
/// offending line), consuming the rest of the input like the sibling
/// pattern errors (`;' inside a pattern, rubash#1641's second `)').
pub(super) fn case_near_error_node(
    tokens: &[Token],
    start: usize,
    offender_index: usize,
) -> (CommandNode, usize) {
    let token = &tokens[offender_index];
    case_near_error_node_text(
        tokens,
        start,
        &case_offender_text(token),
        token.position,
        offender_index,
    )
}

pub(super) fn case_near_error_node_text(
    tokens: &[Token],
    start: usize,
    token_text: &str,
    line: usize,
    source_index: usize,
) -> (CommandNode, usize) {
    let mut command = CommandNode::new();
    command.line = tokens.get(start).map(|token| token.position);
    command.logical_line = tokens.get(start).map(|token| token.logical_line);
    command.insert_assignment(
        "__RUBASH_PARSE_ERROR_NEAR__".to_string(),
        format!(
            "{}{}{}",
            token_text,
            crate::executor::markers::PARSE_ERROR_FIELD_SEP,
            line
        ),
    );
    command.insert_assignment(
        "__RUBASH_PARSE_SOURCE__".to_string(),
        pattern_error_line_text(tokens, source_index),
    );
    finish_compound_command(command, tokens, tokens.len())
}

pub(super) fn build_keyword_metadata(token: &Token) -> Box<WordMetadata> {
    Box::new(build_word_metadata(0, &token.value, &token.raw))
}

/// The pattern-position syntax-error node (GNU parse.y pattern_list,
/// parse.y:1225-1236): blame `blame_text` at `blame_index`, echo the
/// offending line, and consume only through this case's `esac` so
/// commands after the case stay separate units. Same channel as the
/// extglob `(' and stray-`)' arms above (rubash#1641).
pub(super) fn case_pattern_error_node(
    tokens: &[Token],
    start: usize,
    blame_index: usize,
    blame_text: &str,
) -> (CommandNode, usize) {
    let mut command = CommandNode::new();
    command.line = tokens.get(start).map(|token| token.position);
    command.logical_line = tokens.get(start).map(|token| token.logical_line);
    command.insert_assignment(
        "__RUBASH_PARSE_ERROR_NEAR__".to_string(),
        format!(
            "{}{}{}",
            blame_text,
            crate::executor::markers::PARSE_ERROR_FIELD_SEP,
            tokens[blame_index].position
        ),
    );
    command.insert_assignment(
        "__RUBASH_PARSE_SOURCE__".to_string(),
        pattern_error_line_text(tokens, blame_index),
    );
    finish_compound_command(command, tokens, case_command_end_index(tokens, start))
}

/// Collect a process-substitution word starting at the redirect token
/// `tokens[index]` (`<`/`>` directly followed by a glued `('), as
/// verbatim pattern text. GNU reads `<(...)' as ONE word in pattern
/// position — it is expanded like any pattern word, never a
/// redirection (parse.y pattern_list admits WORD; the reader's
/// process-substitution scan makes the group part of the word).
/// Returns the verbatim text and the index of the closing `)' token.
pub(super) fn collect_pattern_procsub(tokens: &[Token], index: usize) -> Option<(String, usize)> {
    let open = tokens.get(index + 1)?;
    if !is_keyword(tokens, index + 1, "(") || !open.leading_ws.is_empty() {
        return None;
    }
    let mut depth = 0usize;
    let mut end = None;
    for (offset, _token) in tokens[index + 1..].iter().enumerate() {
        if is_keyword(tokens, index + 1 + offset, "(") {
            depth += 1;
        } else if is_keyword(tokens, index + 1 + offset, ")") {
            depth -= 1;
            if depth == 0 {
                end = Some(index + 1 + offset);
                break;
            }
        }
    }
    let end = end?;
    let mut text = tokens[index].raw.clone();
    for token in &tokens[index + 1..=end] {
        text.push_str(&token.leading_ws);
        text.push_str(&token.raw);
    }
    Some((text, end))
}

pub(super) fn collect_case_word(tokens: &[Token], index: usize) -> Option<(String, String, usize)> {
    if let Some((word, next_i)) = collect_compound_word_value(tokens, index) {
        let raw = if next_i == index + 1 {
            tokens[index].raw.clone()
        } else {
            word.clone()
        };
        // The lexer protects quoted glob operators with an internal marker so
        // matching can distinguish them from active pattern syntax. That
        // marker is not part of the parser's public structured text.
        return Some((strip_case_quote_markers(&word), raw, next_i));
    }

    tokens
        .get(index)
        .filter(|token| token.kind == TokenKind::Keyword)
        .map(|token| (token.value.clone(), token.raw.clone(), index + 1))
}

pub(super) fn strip_case_quote_markers(value: &str) -> String {
    value.replace(crate::executor::markers::CTLESC, "")
}

pub(super) fn case_pattern_nodes(
    patterns: &[String],
    raw_patterns: &[String],
    clause_index: usize,
) -> Vec<CasePattern> {
    patterns
        .iter()
        .enumerate()
        .map(|(pattern_index, pattern)| {
            let raw_pattern = raw_patterns
                .get(pattern_index)
                .cloned()
                .unwrap_or_else(|| pattern.clone());
            CasePattern::new_with_raw(pattern.clone(), raw_pattern, clause_index, pattern_index)
        })
        .collect()
}

/// Check if a pattern string ends with an extglob operator character before (
pub(in super::super) fn ends_with_extglob_operator(pattern: &str) -> bool {
    pattern
        .chars()
        .last()
        .is_some_and(|ch| matches!(ch, '@' | '*' | '+' | '?' | '!'))
}

/// Collect a full extglob pattern from tokens, starting at the current position.
/// The current token should be a word ending with an extglob operator (e.g., "foo+"),
/// and the next token should be "(".
/// Returns the complete extglob pattern string.
/// After return, `i` points to the last token consumed (the closing ")").
pub(in super::super) fn collect_extglob_pattern(tokens: &[Token], i: &mut usize) -> String {
    let mut pattern = tokens[*i].value.clone();
    *i += 1;

    // Consume the "("
    if *i < tokens.len() && is_keyword(tokens, *i, "(") {
        pattern.push('(');
        *i += 1;

        // Collect until matching ")"
        let mut depth = 1i32;
        while *i < tokens.len() && depth > 0 {
            match tokens[*i].kind {
                TokenKind::Keyword if tokens[*i].value == "(" => {
                    depth += 1;
                    pattern.push('(');
                }
                TokenKind::Keyword if tokens[*i].value == ")" => {
                    depth -= 1;
                    pattern.push(')');
                    if depth == 0 {
                        break;
                    }
                }
                TokenKind::Pipe => {
                    pattern.push('|');
                }
                _ => {
                    pattern.push_str(&tokens[*i].value);
                }
            }
            *i += 1;
        }
    }

    pattern
}

/// Collect a full extglob pattern from tokens when the current token is `!` (Keyword).
/// The next token should be "(".
/// Returns the complete extglob pattern string (e.g., "!(a|b)").
/// After return, `i` points to the closing ")" token.
pub(in super::super) fn collect_extglob_pattern_from_bang(
    tokens: &[Token],
    i: &mut usize,
) -> String {
    let mut pattern = "!".to_string();
    *i += 1; // skip the `!`

    // Consume the "("
    if *i < tokens.len() && is_keyword(tokens, *i, "(") {
        pattern.push('(');
        *i += 1;

        // Collect until matching ")"
        let mut depth = 1i32;
        while *i < tokens.len() && depth > 0 {
            match tokens[*i].kind {
                TokenKind::Keyword if tokens[*i].value == "(" => {
                    depth += 1;
                    pattern.push('(');
                }
                TokenKind::Keyword if tokens[*i].value == ")" => {
                    depth -= 1;
                    pattern.push(')');
                    if depth == 0 {
                        break;
                    }
                }
                TokenKind::Pipe => {
                    pattern.push('|');
                }
                _ => {
                    pattern.push_str(&tokens[*i].value);
                }
            }
            *i += 1;
        }
    }

    pattern
}

/// End of a clause body: the index where the body token span stops,
/// plus the index of a stray pattern-close `)` met on the way, if any
/// (rubash#1656). A body is a compound_list (parse.y:1262); at its top
/// level an unquoted `)` owns no construct — subshell/function parens
/// balance in `paren_depth`, nested compounds ride the boundary
/// stack, pattern regions ride the stack's case sentinels — so a `)`
/// that arrives with both empty can only be the NEXT clause's pattern
/// close, reached because the current clause's terminator is missing
/// or invalid (`a) echo A;\;& b) ...`: `\;&` is a word plus `&`, not
/// SEMI_AND). GNU parse.y:1237-1256 case_clause_sequence admits only
/// a terminator or ESAC there and reports a syntax error at that `)`.
pub(in super::super) fn case_body_end(
    tokens: &[Token],
    mut index: usize,
) -> (usize, Option<usize>) {
    let mut stack = Vec::new();
    let mut paren_depth = 0usize;
    // rubash#3031: whether the walk sits at a command position of the
    // clause's compound_list (parse.y:1262) — at body start, or just
    // after a top-level separator/joiner. A list operator met there has
    // no command on its left, so it cannot continue the grammar: it is
    // the token GNU's yyerror names (`case i in 1) a;| 2) ...' names
    // the `|', not the next clause's pattern close the stray-`)` walk
    // below used to reach). Tracked only at the flat level: nested
    // compounds ride `stack`, subshell parens ride `paren_depth`, and
    // the token that OPENED such a construct already counts as the
    // command a following joiner continues.
    let mut at_command_start = true;
    while index < tokens.len() {
        if stack.is_empty()
            && (is_case_terminator(tokens, index)
                || (command_boundary_keyword_allowed(tokens, index)
                    && is_keyword(tokens, index, "esac")))
        {
            break;
        }

        // GNU parse.y:1237 case_clause_sequence: a clause terminator
        // cannot reduce a pending do-list. Report the current token
        // (parse.y:6833 report_syntax_error) before scanning to esac.
        if stack.last() == Some(&"done") && is_case_terminator(tokens, index) {
            return (index, Some(index));
        }
        let flat = stack.is_empty() && paren_depth == 0;
        // GNU compound_list (parse.y:1262) has no production for a reserved
        // word that starts no command, so at a command position `in',
        // `done', `fi', `then', `else', `elif', `do' or `esac' is the token
        // yyerror names — `case x in x) in esac' reports `in', never the
        // `esac' a boundary scan would otherwise reach (`in' is the one
        // member of reserved_word_acceptable's complement that is not
        // itself a boundary predecessor, parse.y:5899-5937, so the `esac'
        // check above cannot see it). The clause-body slice parser applies
        // the same rule, but only after this walk finds the body end; a
        // command-position offender ends the body HERE so the caller
        // reports the first bad token instead of a later `;;'/`esac'/`)'/
        // `newline'. structural_keyword() keeps argument-position
        // same-spellings (`echo done fi') out — they are res_pos=false.
        if flat
            && at_command_start
            && tokens[index].structural_keyword()
            && matches!(
                tokens[index].value.as_str(),
                "then" | "do" | "else" | "elif" | "fi" | "done" | "esac" | "in"
            )
        {
            return (index, Some(index));
        }
        if flat
            && at_command_start
            && matches!(
                tokens[index].kind,
                TokenKind::Pipe
                    | TokenKind::PipeErr
                    | TokenKind::And
                    | TokenKind::Or
                    | TokenKind::Background
            )
        {
            return (index, Some(index));
        }

        if tokens[index].kind == TokenKind::Keyword && is_unquoted_operator(&tokens[index], ")") {
            if paren_depth == 0 && stack.is_empty() {
                return (index, Some(index));
            }
            paren_depth = paren_depth.saturating_sub(1);
        } else if tokens[index].kind == TokenKind::Keyword
            && is_unquoted_operator(&tokens[index], "(")
        {
            paren_depth += 1;
        }

        if flat {
            // Separators and joiners alike leave the list expecting a
            // command (a joiner with no following command is the same
            // error one token later); every other token is command
            // material and ends the position.
            at_command_start = matches!(
                tokens[index].kind,
                TokenKind::Semicolon
                    | TokenKind::And
                    | TokenKind::Or
                    | TokenKind::Pipe
                    | TokenKind::PipeErr
                    | TokenKind::Background
            );
        }

        update_compound_boundary_stack(tokens, index, &mut stack);
        index += 1;
    }

    (index, None)
}

pub(in super::super) fn is_case_terminator(tokens: &[Token], index: usize) -> bool {
    case_terminator(tokens, index).is_some()
}

pub(in super::super) fn case_terminator(tokens: &[Token], index: usize) -> Option<CaseTerminator> {
    let token = tokens.get(index)?;
    if token.kind != TokenKind::Word {
        return None;
    }

    match token.raw.as_str() {
        ";;" => Some(CaseTerminator::Break),
        ";&" => Some(CaseTerminator::FallThrough),
        ";;&" => Some(CaseTerminator::TestNext),
        _ => None,
    }
}
