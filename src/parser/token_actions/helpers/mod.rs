mod compound_assign;
pub(super) use compound_assign::{
    command_is_pending_pipeline_prefix, compound_assignment_position_ok,
    find_unquoted_ctrl_op_with_line, reject_compound_assignment_ctrl_op,
    reject_compound_assignment_position, valid_compound_assignment_lhs,
};

use super::*;

pub(super) fn collect_adjacent_process_substitution_word(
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

pub(super) fn collect_adjacent_assignment_process_substitution(
    tokens: &[Token],
    current: usize,
    assignment: &Token,
) -> Option<(String, String, usize)> {
    let next = tokens.get(current + 1)?;
    if next.column != assignment.column + assignment.raw.len() {
        return None;
    }
    collect_adjacent_process_substitution_word(tokens, current + 1)
}

pub(super) fn collect_split_array_element_assignment_word(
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
pub(super) fn parse_error_source_line(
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

pub(super) fn push_synthetic_process_substitution_word(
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

pub(super) fn replace_last_process_substitution_word(
    cmd: &mut CommandNode,
    value: &str,
    raw: &str,
) {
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

pub(super) fn process_substitution_is_adjacent_to_previous_word(
    tokens: &[Token],
    index: usize,
) -> bool {
    let Some(previous) = index
        .checked_sub(1)
        .and_then(|previous| tokens.get(previous))
    else {
        return false;
    };
    adjacent_word_token(previous) && tokens[index].column == previous.column + previous.raw.len()
}

pub(in crate::parser) fn collect_process_substitution_suffix(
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
