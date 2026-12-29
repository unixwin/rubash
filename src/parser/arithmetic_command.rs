use super::*;
use crate::lexer::{Token, TokenKind};

#[path = "arithmetic_command_helpers.rs"]
mod arithmetic_command_helpers;

pub(super) use arithmetic_command_helpers::{
    arithmetic_combined_operator, arithmetic_variables, finish_arithmetic_command,
    finish_compound_command, is_arithmetic_comparison_operator,
};
pub(crate) use arithmetic_command_helpers::{
    arithmetic_operators, is_arithmetic_assignment_operator,
};
use arithmetic_command_helpers::{
    arithmetic_raw_slice, arithmetic_token_value, set_arithmetic_command_words,
};

pub(super) fn parse_arithmetic_command(
    tokens: &[Token],
    start: usize,
) -> Option<(CommandNode, usize)> {
    let first = tokens.get(start)?.value.as_str();

    if let Some(inner) = first
        .strip_prefix("((")
        .and_then(|value| value.strip_suffix("))"))
    {
        let raw_inner = tokens[start]
            .raw
            .strip_prefix("((")
            .and_then(|value| value.strip_suffix("))"))
            .map(str::to_string);
        let mut command = CommandNode::new();
        command.line = tokens.get(start).map(|token| token.position);
        command.logical_line = tokens.get(start).map(|token| token.logical_line);
        // GNU parse.y:4976-4982 parse_arith_cmd keeps the matched-pair body
        // verbatim; the expression is whitespace-insensitive (expr.c), so
        // trim only the surrounding blanks for the structured word.
        set_arithmetic_command_words(&mut command, inner.trim().to_string(), raw_inner);
        return Some(finish_arithmetic_command(command, tokens, start + 1));
    }

    let mut i;
    let open_end;
    let mut parts = Vec::new();
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;
    if first == "((" {
        if !dparen_lexically_arithmetic(tokens, start) {
            return None;
        }
        i = start + 1;
        open_end = start + 1;
    } else if is_keyword(tokens, start, "(")
        && is_keyword(tokens, start + 1, "(")
        && tokens[start + 1].column == tokens[start].column + tokens[start].raw.len()
    {
        if !dparen_lexically_arithmetic(tokens, start) {
            return None;
        }
        i = start + 2;
        open_end = start + 2;
    } else {
        return None;
    }

    while i + 1 < tokens.len() {
        if paren_depth == 0 && bracket_depth == 0 && tokens[i].value == "))" {
            let mut command = CommandNode::new();
            command.line = tokens.get(start).map(|token| token.position);
            command.logical_line = tokens.get(start).map(|token| token.logical_line);
            let raw = arithmetic_raw_slice(tokens, open_end, Some(i));
            set_arithmetic_command_words(&mut command, parts.join(" "), Some(raw));
            return Some(finish_arithmetic_command(command, tokens, i + 1));
        }

        if paren_depth == 0
            && bracket_depth == 0
            && is_keyword(tokens, i, ")")
            && is_keyword(tokens, i + 1, ")")
        {
            let mut command = CommandNode::new();
            command.line = tokens.get(start).map(|token| token.position);
            command.logical_line = tokens.get(start).map(|token| token.logical_line);
            let raw = arithmetic_raw_slice(tokens, open_end, Some(i));
            set_arithmetic_command_words(&mut command, parts.join(" "), Some(raw));
            return Some(finish_arithmetic_command(command, tokens, i + 2));
        }

        if tokens[i].value == "[" {
            bracket_depth += 1;
            parts.push(arithmetic_token_value(&tokens[i]));
            i += 1;
            continue;
        }

        if tokens[i].value == "]" && bracket_depth > 0 {
            bracket_depth -= 1;
            parts.push(arithmetic_token_value(&tokens[i]));
            i += 1;
            continue;
        }

        if bracket_depth == 0 && is_keyword(tokens, i, "(") {
            paren_depth += 1;
            parts.push(arithmetic_token_value(&tokens[i]));
            i += 1;
            continue;
        }

        if bracket_depth == 0 && is_keyword(tokens, i, ")") && paren_depth > 0 {
            paren_depth -= 1;
            parts.push(arithmetic_token_value(&tokens[i]));
            i += 1;
            continue;
        }

        if let Some(combined) = arithmetic_combined_operator(&tokens[i], tokens.get(i + 1)) {
            parts.push(combined);
            i += 2;
            continue;
        }

        if tokens[i].kind == TokenKind::Semicolon {
            i += 1;
            continue;
        }

        parts.push(arithmetic_token_value(&tokens[i]));
        i += 1;
    }

    if parts.is_empty() {
        return None;
    }

    while i < tokens.len() && tokens[i].kind != TokenKind::Semicolon {
        parts.push(arithmetic_token_value(&tokens[i]));
        i += 1;
    }

    let mut command = CommandNode::new();
    command.line = tokens.get(start).map(|token| token.position);
    command.logical_line = tokens.get(start).map(|token| token.logical_line);
    let raw = arithmetic_raw_slice(tokens, open_end, None);
    set_arithmetic_command_words(&mut command, parts.join(" "), Some(raw));
    Some(finish_arithmetic_command(command, tokens, i))
}

// GNU parse.y parse_dparen: after `((`, bash matches the balanced parenthesis
// group opened by the second `(` (parse_matched_pair with P_ARITH) and then
// reads the next character.  The construct is an arithmetic command only when
// that character is `)`; otherwise the double parenthesis is a nested
// subshell and bash re-lexes from the outer `(`.  `start` addresses either a
// combined `((` token or an adjacent `(` `(` pair.
pub(super) fn dparen_lexically_arithmetic(tokens: &[Token], start: usize) -> bool {
    let combined_open = tokens.get(start).is_some_and(|token| token.value == "((");
    // rubash#413: the verdict is GNU's CHARACTER-level parse_matched_pair
    // scan (parse.y:4970 parse_arith_cmd → parse.y:3906), which counts every
    // unquoted `(`/`)` in the raw text — including parens the word layer
    // folded inside a `name=(...)` compound-assignment body. A token-level
    // paren count diverges exactly there: `(( x=([))] ))` folds
    // `x=([))] )` into one assignment word, hides the `)` that GNU's scan
    // counts (closing the group right before `]`), and misreads the
    // construct as arithmetic. Rebuild the character stream from the token
    // raws (the same reconstruction arithmetic_raw_slice performs) and scan
    // it with parse_matched_pair's P_ARITH rules: backslashes escape, quote
    // spans and `$(`/`${`/`$[` units are opaque (parse.y:4138-4186
    // parse_dollar_word), every other paren shifts the depth.
    let mut text = String::new();
    let body_start = if combined_open {
        // The combined `((...))` token's own raw already ends at `))`; the
        // verdict only matters for the split `(` `(` form, but keep the
        // combined shape sound: scan inside its raw body.
        if let Some(raw) = tokens.get(start).map(|token| token.raw.as_str()) {
            text.push_str(raw.strip_prefix("((").unwrap_or(raw));
        }
        start + 1
    } else {
        start + 2
    };
    for token in tokens.iter().skip(body_start) {
        text.push_str(&token.leading_ws);
        if token.kind == TokenKind::Semicolon && token.line_break {
            // A physical line break folded into a `;` token is a newline in
            // the char stream (parse_matched_pair reads across lines).
            text.push('\n');
        } else {
            text.push_str(&token.raw);
        }
    }
    let chars: Vec<char> = text.chars().collect();
    let mut depth = 1usize;
    let mut scan = 0usize;
    while scan < chars.len() {
        match chars[scan] {
            '\\' => scan += 1,
            '\'' => {
                scan += 1;
                while scan < chars.len() && chars[scan] != '\'' {
                    scan += 1;
                }
            }
            '"' => {
                scan += 1;
                while scan < chars.len() {
                    if chars[scan] == '\\' {
                        scan += 2;
                        continue;
                    }
                    if chars[scan] == '"' {
                        break;
                    }
                    scan += 1;
                }
            }
            '`' => {
                scan += 1;
                while scan < chars.len() {
                    if chars[scan] == '\\' {
                        scan += 2;
                        continue;
                    }
                    if chars[scan] == '`' {
                        break;
                    }
                    scan += 1;
                }
            }
            '$' if matches!(chars.get(scan + 1), Some('(' | '{' | '[')) => {
                let (open, close) = match chars[scan + 1] {
                    '(' => ('(', ')'),
                    '{' => ('{', '}'),
                    _ => ('[', ']'),
                };
                // Nested dollar-word: consumed as a unit by parse_dollar_word
                // (parse.y:4146-4186) — its interior never shifts this
                // group's depth. If it never closes, neither does the group.
                match crate::lexer::dollar_word_group_len(&chars, scan + 1, open, close) {
                    Some(end) => scan = end,
                    None => return false,
                }
            }
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    // parse.y:4976: the character immediately after the
                    // matched group decides — `)` means arithmetic, anything
                    // else the nested-subshell reinterpretation.
                    return chars.get(scan + 1) == Some(&')');
                }
            }
            _ => {}
        }
        scan += 1;
    }
    false
}
