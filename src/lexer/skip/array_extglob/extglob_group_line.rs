//! Unclosed extglob group line scanner (`unclosed_extglob_group_line`).

use super::*;

/// rubash#3229: the unclosed-extglob-group EOF oracle — the line the
/// group opened on, when GNU read_token_word's matched-pair scan
/// owns the diagnostic. GNU parse.y:5466-5489: while
/// `extended_glob` is live, a PATTERN_CHAR (syntax.h:90-92)
/// immediately followed by `(` hands the whole group to
/// parse_matched_pair; EOF inside it reports `unexpected EOF while
/// looking for matching `)'' at the line the group opened
/// (parse.y:3901-3912, start_lineno) and exits 2. rubash's word
/// tokenizer folds a group into the word instead of failing, so no
/// other read-time scan can see this EOF: the close-char scan opens
/// no frame for a word-internal `(`, and the group text of a grouped
/// run may not even contain the `shopt` line that armed the gate.
///
/// The walk mirrors read_token_word over the whole input — quotes,
/// `$(...)`/`${...}`/backtick/`$[...]` units and heredoc bodies are
/// consumed whole, `[...]` subscript spans are data
/// (`arraysub_span_len`), balanced groups are consumed by
/// `skip_extglob_group_chars` — and returns the open line of the
/// first group whose pair never closes. The gate state starts from
/// `extglob_seed` (the caller's executed state, for grouped runs
/// whose `shopt` line is an earlier group) and follows bare `shopt`
/// commands inside the text through the `shopt_line_sets_extglob`
/// mirror, refreshed at command boundaries the way GNU's
/// incremental reader executes them.
///
/// Ownership boundaries — an earlier diagnostic family keeps its
/// verdict, so the walk does not claim:
/// - inside `[[ ... ]]`: pattern words there are the conditional
///   parser's (PST_EXTPAT), including their EOF shapes;
/// - inside a compound assignment: the close-char family's
///   array-list verdict owns the unclosed tail;
/// - when an unclosed quote, substitution or subscript is met
///   first: that construct's own EOF family reports it.
pub fn unclosed_extglob_group_line(input: &str, extglob_seed: bool) -> Option<usize> {
    // Fast reject: a group opens only at a glued PATTERN_CHAR + `(`
    // byte pair; with no pair in the text no group can be open.
    let bytes = input.as_bytes();
    let mut any_pair = false;
    for pair in bytes.windows(2) {
        if pair[1] == b'(' && matches!(pair[0], b'@' | b'*' | b'+' | b'?' | b'!') {
            any_pair = true;
            break;
        }
    }
    if !any_pair {
        return None;
    }
    let chars: Vec<char> = input.chars().collect();
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    let mut ansi_single = false;
    let mut escaped = false;
    let mut in_comment = false;
    // Command-position tracking (parse.y:5899 assignment_acceptable),
    // the same model as the subscript walk above.
    let mut command_position = true;
    let mut word = String::new();
    // Compound-assignment `name=( ... )` depth (PST_COMPASSIGN); at
    // element start a `[` opens a subscript with no identifier
    // prefix needed.
    let mut compassign_depth = 0usize;
    let mut element_start = false;
    let mut in_cond = false;
    let mut line = 1usize;
    let mut extglob = extglob_seed;
    let mut line_start = 0usize;
    let mut seg_start = 0usize;

    while index < chars.len() {
        let ch = chars[index];
        if in_comment {
            if ch != '\n' {
                index += 1;
                continue;
            }
            in_comment = false;
        }
        if escaped {
            escaped = false;
            // A quoted newline is a line continuation: the physical
            // line still advances, so a group opened after it is
            // attributed to its own line.
            if ch == '\n' {
                line += 1;
                line_start = index + 1;
                seg_start = index + 1;
            }
            index += 1;
            continue;
        }
        if ansi_single {
            if ch == '\\' {
                escaped = true;
            } else if ch == '\'' {
                ansi_single = false;
            } else if ch == '\n' {
                line += 1;
            }
            index += 1;
            continue;
        }
        if single {
            if ch == '\'' {
                single = false;
            } else if ch == '\n' {
                line += 1;
            }
            index += 1;
            continue;
        }
        if double {
            // Inside double quotes `$(...)`, `${...}` and `` `...` ``
            // stay grouping constructs with fresh quote state (the
            // subscript walk's double-quote arm, parse.y:4044-4051);
            // skip balanced units, anything else is literal handling.
            if ch == '$' && chars.get(index + 1) == Some(&'(') {
                if let Some(end) = skip_parenthesized_unit_corrected(&chars, index + 1) {
                    line += chars[index..end].iter().filter(|c| **c == '\n').count();
                    index = end;
                    continue;
                }
            } else if ch == '$' && chars.get(index + 1) == Some(&'{') {
                let (end, newlines, closed) = skip_braced_unit_scan(&chars, index + 1);
                if closed {
                    line += newlines;
                    index = end;
                    continue;
                }
            } else if ch == '`' {
                if let Some(end) = skip_backtick_corrected(&chars, index) {
                    line += chars[index..end].iter().filter(|c| **c == '\n').count();
                    index = end;
                    continue;
                }
            }
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                double = false;
            } else if ch == '\n' {
                line += 1;
            }
            index += 1;
            continue;
        }
        // Top-level heredoc: the body is raw text (make_cmd.c:512),
        // so its parens never feed this scan (the subscript walk's
        // heredoc arm).
        if ch == '<' && chars.get(index + 1) == Some(&'<') && chars.get(index + 2) != Some(&'<') {
            if let Some((next, _terminator_found)) =
                crate::lexer::heredoc_scan::skip_heredoc_top_level(&chars, index)
            {
                line += chars[index..next].iter().filter(|c| **c == '\n').count();
                command_position = true;
                word.clear();
                element_start = false;
                line_start = next;
                seg_start = next;
                index = next;
                continue;
            }
        }
        // `<<<` here-string (parse.y:3690-3706): one operator.
        if ch == '<' && chars.get(index + 1) == Some(&'<') && chars.get(index + 2) == Some(&'<') {
            index += 3;
            continue;
        }
        // A standalone `[[` word at a command position opens a
        // conditional command: pattern words inside are the
        // conditional parser's, so the walk only tracks the region
        // (a token-start `]]` ends it; a glued `]]` is word text,
        // exactly as GNU reads it).
        if ch == '['
            && !in_cond
            && word.is_empty()
            && command_position
            && chars.get(index + 1) == Some(&'[')
            && chars
                .get(index + 2)
                .is_none_or(|c| matches!(c, ' ' | '\t' | '\n' | ';' | '&' | '|'))
        {
            in_cond = true;
            command_position = false;
            index += 2;
            continue;
        }
        if ch == ']' && in_cond && word.is_empty() && chars.get(index + 1) == Some(&']') {
            in_cond = false;
            command_position = false;
            index += 2;
            continue;
        }
        // GNU parse.y:5466-5489 (read_token_word): while
        // `extended_glob` is live, a PATTERN_CHAR immediately
        // followed by `(` hands the whole balanced group to
        // parse_matched_pair. A balanced group is word data; an
        // unclosed one is the matched-pair EOF at the group's own
        // line — unless an outer family owns the tail (compound
        // assignment, above).
        if ch == '(' && extglob && !in_cond && word_ends_extglob_operator(&word) {
            match skip_extglob_group_chars(&chars, index) {
                Some(end) => {
                    line += chars[index..end].iter().filter(|c| **c == '\n').count();
                    index = end;
                    // The group is consumed: the word continues after
                    // it, and a following `(` needs its own operator.
                    word.push(')');
                    element_start = false;
                    continue;
                }
                None => {
                    if compassign_depth == 0 {
                        return Some(line);
                    }
                    return None;
                }
            }
        }
        match ch {
            '\\' => {
                escaped = true;
                word.clear();
                index += 1;
                continue;
            }
            '#' if word.is_empty() => {
                in_comment = true;
                index += 1;
                continue;
            }
            '\'' => {
                single = true;
                word.clear();
                index += 1;
                continue;
            }
            '"' => {
                double = true;
                word.clear();
                index += 1;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'$') => {
                index += 2;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                ansi_single = true;
                word.clear();
                index += 2;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'{') => {
                // parse_matched_pair ('{', '}') consumes the body at
                // the word level; an unclosed body is the close-char
                // family's `}' EOF, not this walk's claim.
                let (end, newlines, closed) = skip_braced_unit_scan(&chars, index + 1);
                if !closed {
                    return None;
                }
                line += newlines;
                index = end;
                word.clear();
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'[') => {
                // The `$[...]` legacy-arithmetic body is a grouping
                // scan of its own (parse.y:5527); its EOF belongs to
                // the dollar-bracket family.
                {
                    let end = dollar_word_group_len(&chars, index + 1, '[', ']')?;
                    line += chars[index..end].iter().filter(|c| **c == '\n').count();
                    index = end;
                    word.clear();
                    continue;
                }
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                // Command-substitution body: skip the balanced unit.
                // An unclosed one falls through as word text so a
                // group inside the body still meets the arm above —
                // the body's own word read owns that EOF.
                if let Some(end) = skip_parenthesized_unit_corrected(&chars, index + 1) {
                    line += chars[index..end].iter().filter(|c| **c == '\n').count();
                    index = end;
                    word.clear();
                    continue;
                }
            }
            '`' => {
                // Old-style substitution: skip the balanced unit; an
                // unclosed one is the backquote family's own EOF.
                {
                    let end = skip_backtick_corrected(&chars, index)?;
                    line += chars[index..end].iter().filter(|c| **c == '\n').count();
                    index = end;
                    word.clear();
                    continue;
                }
            }
            '\n' => {
                line += 1;
                command_position = true;
                word.clear();
                element_start = false;
                extglob = shopt_line_sets_extglob(&chars[line_start..index], extglob);
                line_start = index + 1;
                seg_start = index + 1;
                index += 1;
                continue;
            }
            ';' | '&' | '|' => {
                // A completed command at the boundary: GNU executes
                // it before reading the next, so a `shopt` flip in
                // the segment just ended applies from here on.
                extglob = shopt_line_sets_extglob(&chars[seg_start..index], extglob);
                seg_start = index + 1;
                command_position = true;
                word.clear();
                element_start = false;
                index += 1;
                continue;
            }
            '<' | '>' => {
                word.clear();
                index += 1;
                continue;
            }
            '{' | '}' => {
                command_position = true;
                word.clear();
                element_start = false;
                index += 1;
                continue;
            }
            '[' if (word_at_command_position(command_position, &word)
                || (compassign_depth > 0 && element_start && word.is_empty()))
                && !in_cond =>
            {
                // parse_matched_pair ('[', ']'): the span is word
                // data (parse.y:5635-5651). An unclosed span is the
                // subscript family's own EOF — do not claim.
                {
                    let len = arraysub_span_len(&chars[index..])?;
                    line += chars[index..index + len]
                        .iter()
                        .filter(|c| **c == '\n')
                        .count();
                    index += len;
                    word.clear();
                    element_start = false;
                    command_position = false;
                    continue;
                }
            }
            '(' => {
                // `name=(` opens a compound-assignment list; any
                // other `(` is a subshell/grouping whose body starts
                // a fresh command position.
                if word_is_assignment_list_opener(&word) {
                    compassign_depth += 1;
                    element_start = true;
                } else if compassign_depth > 0 {
                    compassign_depth += 1;
                } else {
                    command_position = true;
                }
                word.clear();
                index += 1;
                continue;
            }
            ')' => {
                if compassign_depth > 0 {
                    compassign_depth -= 1;
                } else {
                    command_position = true;
                }
                element_start = false;
                word.clear();
                index += 1;
                continue;
            }
            _ => {}
        }
        if ch.is_whitespace() {
            // `if`, `then`, `while`, ... keep the next word in
            // command position — but only when they themselves stood
            // at command position; a command word like `echo` ends
            // it (the subscript walk's whitespace rule).
            if !word.is_empty() {
                command_position = command_position && is_command_position_boundary(&word);
            }
            word.clear();
            if compassign_depth > 0 {
                element_start = true;
            }
            index += 1;
            continue;
        }
        word.push(ch);
        index += 1;
    }
    None
}
