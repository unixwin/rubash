use super::super::*;

pub(in crate::lexer::continuation::residuals::comsub) fn skip_backtick_substitution(
    chars: &[char],
    mut index: usize,
) -> usize {
    index += 1;
    let mut escaped = false;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            index += 1;
            continue;
        }
        if ch == '`' {
            return index + 1;
        }
        index += 1;
    }
    index
}

/// Skip a `$((...))` expansion while checking its own parenthesis and quote
/// state. Arithmetic `#` is an operator-context character, not a shell
/// comment introducer.
pub(in crate::lexer::continuation::residuals::comsub) fn skip_arithmetic_substitution(
    chars: &[char],
    mut index: usize,
) -> Option<usize> {
    let mut depth = 0usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;

    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if ch == '\\' && !single {
            escaped = true;
            index += 1;
            continue;
        }
        if ch == '\'' && !double {
            single = !single;
            index += 1;
            continue;
        }
        if ch == '"' && !single {
            double = !double;
            index += 1;
            continue;
        }
        if !single && !double {
            if ch == '(' {
                depth += 1;
            } else if ch == ')' && depth > 0 {
                depth -= 1;
            } else if ch == ')' && chars.get(index + 1) == Some(&')') {
                return Some(index + 2);
            }
        }
        index += 1;
    }
    None
}

// ---------------------------------------------------------------------------
// perf9 (#292B family, third wave): the candidate-line TEXT scanners of
// stdin_source_text_needs_more, parked per appended group line.
//
// GNU anchor: parse.y:3557 read_token — a streaming reader that advances
// token by token and never re-scans consumed text. The group reader
// (script_driver.rs read_next_source_group) instead re-ran the FULL text
// scan battery over the whole accumulated `pending` group at every
// candidate line: has_unclosed_quotes, has_unclosed_command_substitution &&
// !command_substitutions_balanced, unclosed_array_subscript_line,
// unclosed_input_close_char_posix, and the function-body delimiters — an
// O(group^2) amplifier measured at 3.56 G chars per arm for GNU bash's own
// configure (24 753 lines): full `-n` 22.7 s vs GNU 5.3.0's 37 ms. The
// quotes and comsub residual machines above (perf8) cover the first two
// predicates; the machines below cover the remaining text scanners.
//
// Same discipline as the #292 family: each advance fn's arms are the
// oracle's arms, unchanged; every forward decision whose outcome depends on
// text past the current buffer end (a `$(` unit skip, a `${` span scan, an
// `esac)` case-pattern lookahead, a buffer-tail `${`/`$(`/`$'`/`\` whose
// two-character lookahead is not fully visible) parks at its position, so
// the next appended line re-derives exactly the decision the full scan of
// the longer buffer would make. The oracles in skip.rs stay authoritative
// and untouched (their callers unchanged); equivalence is enforced by the
// per-prefix + fuzz tests at the bottom of this file.
// ---------------------------------------------------------------------------

/// Mirror of skip.rs `skip_backtick_corrected` (verbatim; private there).
/// Prefix-monotone: `Some(end)` stops at its own closing backtick.
pub(in crate::lexer::continuation) fn skip_backtick_corrected_chars(
    chars: &[char],
    mut index: usize,
) -> Option<usize> {
    index += 1;
    while index < chars.len() {
        if chars[index] == '\\' {
            index += 2;
            continue;
        }
        if chars[index] == '`' {
            return Some(index + 1);
        }
        index += 1;
    }
    None
}

/// Mirror of skip.rs `skip_arith_substitution_corrected` (verbatim; private
/// there). Prefix-monotone: the `))` close reads only two visible chars.
pub(in crate::lexer::continuation) fn skip_arith_substitution_corrected_chars(
    chars: &[char],
    mut index: usize,
) -> Option<usize> {
    let mut depth = 0usize;
    let mut single = false;
    let mut double = false;
    while index < chars.len() {
        let ch = chars[index];
        if single {
            if ch == '\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        if double {
            if ch == '\\' {
                index += 2;
                continue;
            }
            if ch == '"' {
                double = false;
            }
            index += 1;
            continue;
        }
        match ch {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '\\' => {
                index += 2;
                continue;
            }
            '(' => depth += 1,
            ')' if depth > 0 => depth -= 1,
            ')' if chars.get(index + 1) == Some(&')') => {
                return Some(index + 2);
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// Mirror of skip.rs `update_command_substitution_case_depth` (verbatim
/// arms) plus the `undecided` report: the `esac` arm's case-pattern
/// lookahead consulted text past the buffer end without concluding.
#[allow(clippy::too_many_arguments)]
pub(super) fn update_command_substitution_case_depth_corrected_ex(
    ch: char,
    single: bool,
    double: bool,
    word: &mut String,
    case_depth: &mut usize,
    word_boundary: &mut bool,
    current_word_boundary: &mut bool,
    lookahead: (&[char], usize),
    case_in_stage: &mut u8,
    _undecided: &mut bool,
    case_pattern_region: &mut bool,
) {
    if single || double {
        word.clear();
        *word_boundary = false;
        return;
    }

    if ch == '_' || ch.is_ascii_alphanumeric() {
        if word.is_empty() {
            *current_word_boundary = *word_boundary;
        }
        word.push(ch);
        return;
    }

    if word.is_empty() {
        if *case_depth > 0 {
            if ch == ')' && *case_pattern_region {
                // parse.y:3787-3788: `)` closes the pattern list.
                *case_pattern_region = false;
            } else if ch == ';'
                && lookahead
                    .0
                    .get(lookahead.1 + 1)
                    .is_some_and(|next| *next == ';' || *next == '&')
            {
                // parse.y:3710/3759: `;;`, `;&`, `;;&` start the next
                // pattern list.
                *case_pattern_region = true;
            }
            if *case_pattern_region && *case_in_stage == 3 && matches!(ch, '(' | '|') {
                *case_in_stage = 4;
            }
        }
        if command_substitution_separator_allows_reserved_word(ch) {
            *word_boundary = true;
        } else if !ch.is_whitespace() {
            *word_boundary = false;
        }
        return;
    }

    // The word completing while `case' awaits its subject IS the subject
    // (stage 1 -> 2); specific arms below may then rewrite the stage.
    let completing_after_case = *case_in_stage == 1;
    if completing_after_case {
        *case_in_stage = 2;
    }

    // parse.y:3177: inside PST_CASEPAT only ESAC may still be the keyword.
    let in_pattern_region = *case_pattern_region;
    let reserved_word_allows_next = match word.as_str() {
        "case" if *current_word_boundary && !in_pattern_region => {
            *case_depth += 1;
            *case_in_stage = 1;
            *case_pattern_region = false;
            false
        }

        "in" if *case_in_stage == 2 => {
            // GNU special_case_tokens rule 6 (parse.y:3369-3386): this `in'
            // follows the case subject, so it is the IN token even off a
            // reserved-word boundary (`in` after `case SUBJECT `).
            *case_in_stage = 3;
            // parse.y:3379/3396: the IN of a case arms the pattern region.
            *case_pattern_region = true;
            true
        }
        "esac" if *case_in_stage == 3 => {
            // GNU parse.y:3433-3441: `esac' directly after IN is ESAC —
            // the empty case `case WORD in esac'. Unconditional there, so
            // no case-pattern lookahead guard on this arm: the `)` right
            // after `esac` is a stray top-level token, exactly how GNU
            // reports `case x in esac) echo hi;; esac` (syntax error near
            // unexpected token `)', verified vs WSL GNU 5.3.0).
            *case_depth = case_depth.saturating_sub(1);
            *case_in_stage = 0;
            *case_pattern_region = false;
            true
        }
        "esac" if *current_word_boundary => {
            // P380FIX (captain diff): parse.y:3177-3186 — `esac' is
            // pattern text ONLY after a `|' or pattern-list `(' token
            // (backward previous-token test, whitespace-skipped); every
            // other boundary `esac' is the ESAC keyword. rubash#380.
            // The lazily-absent buffer (usize::MAX sentinel) reads as
            // "no pattern separator witnessed" → keyword, matching the
            // old forward fallback's answer for that shape.
            let word_start = lookahead.1.saturating_sub(word.chars().count());
            let mut back = word_start;
            while back > 0 && back <= lookahead.0.len() && lookahead.0[back - 1].is_whitespace() {
                back -= 1;
            }
            let prev_is_pattern_sep =
                back > 0 && back <= lookahead.0.len() && matches!(lookahead.0[back - 1], '|' | '(');
            if prev_is_pattern_sep {
                false
            } else {
                *case_depth = case_depth.saturating_sub(1);
                *case_in_stage = 0;
                *case_pattern_region = false;
                true
            }
        }
        "for" | "select" | "while" | "until" | "then" | "do" | "else" | "elif" | "in" | "fi"
        | "done"
            if *current_word_boundary && !in_pattern_region =>
        {
            *case_in_stage = 0;
            true
        }
        _ => {
            if !completing_after_case && *case_in_stage != 2 {
                *case_in_stage = 0;
            }
            false
        }
    };
    if *case_depth > 0 {
        if ch == ')' && *case_pattern_region {
            *case_pattern_region = false;
        } else if ch == ';'
            && lookahead
                .0
                .get(lookahead.1 + 1)
                .is_some_and(|next| *next == ';' || *next == '&')
        {
            *case_pattern_region = true;
        }
    }
    word.clear();
    *word_boundary =
        reserved_word_allows_next || command_substitution_separator_allows_reserved_word(ch);
}
