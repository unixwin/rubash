use super::*;

pub(super) fn skip_backtick_substitution(chars: &[char], mut index: usize) -> usize {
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
pub(super) fn skip_arithmetic_substitution(chars: &[char], mut index: usize) -> Option<usize> {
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
fn update_command_substitution_case_depth_corrected_ex(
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

/// Mirror of skip.rs `skip_parenthesized_unit_corrected` (the corrected
/// case-depth unit skipper; verbatim arms) reporting whether the closure is
/// *decided* by this buffer. A closure whose internal `esac)` case-pattern
/// lookahead (or a nested unit's closure) ran off the buffer end
/// undecided can move on a longer buffer, so checkpoint callers must park
/// at the `$(` instead of trusting the jump; every other internal decision
/// is prefix-monotone. skip.rs's original stays the authoritative oracle.
pub(in crate::lexer::continuation) fn skip_parenthesized_unit_corrected_ex(
    chars: &[char],
    open: usize,
) -> Option<(usize, bool)> {
    let mut depth = 0usize;
    let mut index = open;
    let mut single = false;
    let mut double = false;
    let mut case_depth = 0usize;
    let mut word = String::new();
    let mut word_boundary = true;
    let mut current_word_boundary = true;
    let mut parameter_depth = 0usize;
    // rubash#380: pattern-list region bit (parse.y:29 PST_CASEPAT).
    let mut case_pattern_region = false;
    // `case WORD in' chain tracker (GNU special_case_tokens,
    // parse.y:3369-3386 + 3433-3441) — see the corrected case-depth update.
    let mut case_in_stage = 0u8;
    // rubash#2784: pattern-content witness — mirror of the skip.rs
    // oracle's (see skip_parenthesized_unit_corrected): no pattern
    // seen since the current list was armed means a `)` closes this
    // unit for the body parser instead of reading as case syntax
    // (GNU parse_comsub, parse.y:4451).
    let mut case_pattern_seen = false;
    // rubash#3307: per-pattern content bookkeeping — mirror of the
    // gate/parser arm's locals in dollar_command_substitution
    // (#3303): whether the armed pattern region has seen pattern
    // content since the current list was armed (reset at `|` and at
    // a freshly armed region), the pattern-paren nesting depth, and
    // whether a pattern-list opener is still available.
    let mut case_pattern_content = false;
    let mut case_pattern_paren_depth = 0usize;
    let mut case_pattern_opener_available = true;
    let mut case_pattern_region_seen = false;
    // rubash#3307: opener parens still awaiting their closer. The unit
    // scan carries no delimiter stack, so a `(` that takes the opener
    // branch owns the next `)` the way the gate's pushed `(` delimiter
    // does (`(a|)` stays held, exactly as the gate leaves it). Unlike
    // the paren depth it is never reset by a `|` or by a region re-arm,
    // only consumed by a `)`.
    let mut case_pattern_opener_depth = 0usize;
    // GNU read_token (parse.y:3630-3643): `#` introduces a comment only at
    // a token boundary — after whitespace, a separator (`;&|()<>`), or at
    // the start. `word.is_empty()` alone is wrong: `$`, quotes and other
    // non-alphanumeric word characters never reach `word`, so `$(echo $#)`
    // and `$(echo 'a'#b)` would misread `#` as a comment.
    let mut token_boundary = true;
    let mut undecided = false;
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
        // Skip heredoc body so its `)` chars stay opaque.
        // GNU parse.y read_token: `<<<` is the here-string redirection
        // operator (LESS_LESS_LESS) whose operand is the next ordinary
        // word — there is no body to skip, and the comsub's `)` after the
        // word still closes the substitution (`$(cat <<< hi)`). Check it
        // BEFORE the `<<` heredoc arm (rubash#168).
        if ch == '<' && chars.get(index + 1) == Some(&'<') && chars.get(index + 2) == Some(&'<') {
            index += 3;
            token_boundary = true;
            continue;
        }
        if ch == '<' && chars.get(index + 1) == Some(&'<') && chars.get(index + 2) != Some(&'<') {
            let (next, _closes) =
                crate::lexer::heredoc_scan::skip_heredoc_in_chars_with_closure(chars, index);
            index = next;
            // A heredoc terminator ends on its own line, so the next
            // character begins a fresh token.
            token_boundary = true;
            continue;
        }
        // `parameter_depth` keeps `${#x}` text out of the comment rule.
        if ch == '#' && token_boundary && parameter_depth == 0 {
            while index + 1 < chars.len() && chars[index + 1] != '\n' {
                index += 1;
            }
            word.clear();
            word_boundary = true;
            current_word_boundary = true;
            token_boundary = true;
            index += 1;
            continue;
        }
        if ch == '$' && chars.get(index + 1) == Some(&'{') {
            parameter_depth += 1;
            token_boundary = false;
            index += 2;
            continue;
        }
        if ch == '}' && parameter_depth > 0 {
            parameter_depth -= 1;
            token_boundary = false;
            index += 1;
            continue;
        }
        // The suffix is consulted ONLY by the corrected case-depth update's
        // `esac` arm — and that scan returns (false, false) without reading
        // the suffix unless the terminating char is `)` or `|` (mirror of
        // the skip.rs materialization rule; see
        // case_pattern_starts_with_esac_rest_chars). The rubash#380
        // previous-token witness additionally needs the buffer at EVERY
        // `esac` completion (a `(&[], usize::MAX)` sentinel stays possible
        // for other shapes).
        let lookahead: (&[char], usize) = if word == "esac" || ch == ';' {
            (chars, index)
        } else {
            (&[], usize::MAX)
        };
        // rubash#3307: pre-update snapshots for the close arm's
        // reclassification predicate (mirror of the gate's snapshot idiom
        // in unclosed_input_close_char_posix).
        let region_before = case_pattern_region;
        let content_before = case_pattern_content;
        let opener_depth_before = case_pattern_opener_depth;
        update_command_substitution_case_depth_corrected_ex(
            ch,
            false,
            false,
            &mut word,
            &mut case_depth,
            &mut word_boundary,
            &mut current_word_boundary,
            lookahead,
            &mut case_in_stage,
            &mut undecided,
            &mut case_pattern_region,
        );
        // rubash#3307: per-pattern content bookkeeping (mirror of the
        // gate/parser arm's advance in dollar_command_substitution): a
        // freshly armed region starts empty; `|` starts a fresh pattern;
        // a pattern-list opener consumes the opener without setting
        // content; any other char in the region is pattern content. The
        // `)` arms consume a pending paren/opener instead of setting
        // content, so the close arm below judges by the snapshots above.
        if case_pattern_region {
            if !case_pattern_region_seen {
                case_pattern_content = false;
                case_pattern_paren_depth = 0;
                case_pattern_opener_available = true;
                case_pattern_region_seen = true;
            }
        } else {
            case_pattern_region_seen = false;
        }
        if case_depth > 0 && region_before {
            match ch {
                '(' => {
                    if case_pattern_paren_depth == 0
                        && !case_pattern_content
                        && case_pattern_opener_available
                    {
                        case_pattern_opener_available = false;
                        case_pattern_opener_depth += 1;
                    } else {
                        case_pattern_paren_depth += 1;
                        case_pattern_content = true;
                    }
                }
                '|' if case_pattern_paren_depth == 0 => {
                    case_pattern_content = false;
                    case_pattern_opener_available = true;
                }
                ')' if case_pattern_paren_depth > 0 => {
                    case_pattern_paren_depth -= 1;
                }
                ')' if case_pattern_opener_depth > 0 => {
                    case_pattern_opener_depth -= 1;
                }
                '&' => {
                    // `;&` is a clause terminator, not pattern content.
                    if chars.get(index.wrapping_sub(1)) != Some(&';') {
                        case_pattern_content = true;
                    }
                }
                ';' => {}
                ch if ch.is_whitespace() => {}
                _ => case_pattern_content = true,
            }
        }
        // rubash#2784 pattern-content witness (mirror of the oracle's
        // advance in skip.rs).
        if case_depth == 0
            || (ch == ';'
                && chars
                    .get(index + 1)
                    .is_some_and(|next| *next == ';' || *next == '&')
                && case_pattern_region)
        {
            case_pattern_seen = false;
        } else if case_in_stage == 3
            && case_pattern_region
            && (!word.is_empty() || (!ch.is_whitespace() && ch != ')'))
        {
            case_pattern_seen = true;
        }
        match ch {
            // ANSI-C `$'...'` (parse.y:5476-5480 → parse_matched_pair
            // P_ALLOWESC): `\'` inside is an escaped quote, not the close —
            // a plain `'` toggle truncates `$(...$'a\')b'...)` at `')`.
            '$' if chars.get(index + 1) == Some(&'$') => {
                index += 2;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                index += 2;
                while index < chars.len() {
                    match chars[index] {
                        '\\' => index += 1,
                        '\'' => break,
                        _ => {}
                    }
                    index += 1;
                }
            }
            '\'' => single = true,
            '"' => double = true,
            // GNU read_token_word (parse.y:5377-5397): outside quotes a
            // backslash quotes the next character — it can never act as a
            // paren delimiter, so `$(echo \)` does not close the
            // substitution (comsub-posix.tests:42). The quoted character is
            // word text (a placeholder, since `c\ase` is not `case`), so a
            // following `#` stays mid-word (`\;#` in comsub1.sub); a quoted
            // newline is a line continuation, not word content.
            '\\' => {
                if chars.get(index + 1).is_some_and(|next| *next != '\n') {
                    word.push('\u{1}');
                }
                token_boundary = false;
                index += 2;
                continue;
            }
            '`' => {
                if let Some(end) = skip_backtick_corrected_chars(chars, index) {
                    index = end;
                    token_boundary = false;
                    continue;
                }
            }
            '$' if chars.get(index + 1) == Some(&'$') => {
                index += 2;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                index += 2;
                while index < chars.len() {
                    if chars[index] == '\\' {
                        index += 2;
                        continue;
                    }
                    if chars[index] == '\'' {
                        index += 1;
                        break;
                    }
                    index += 1;
                }
                token_boundary = false;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                if chars.get(index + 2) == Some(&'(') {
                    if let Some(end) = skip_arith_substitution_corrected_chars(chars, index + 3) {
                        index = end;
                        token_boundary = false;
                        continue;
                    }
                } else if let Some((end, inner_decided)) =
                    skip_parenthesized_unit_corrected_ex(chars, index + 1)
                {
                    // A nested unit that closed undecidedly can move on a
                    // longer buffer, which moves this unit's resume point:
                    // propagate the undecided signal so the caller parks.
                    if !inner_decided {
                        undecided = true;
                    }
                    index = end;
                    token_boundary = false;
                    continue;
                }
            }
            '(' if case_depth == 0 => depth += 1,
            // rubash#2784: a `)` while a case preamble is unfinished
            // closes this unit (mirror of the skip.rs oracle arm).
            // rubash#3307: or while the armed pattern region has no
            // content yet (the gate's reclassification predicate); a
            // pending opener owns the `)` instead.
            ')' if (case_depth == 0
                || matches!(case_in_stage, 1 | 2)
                || (case_in_stage == 3 && !case_pattern_seen)
                || (region_before && !content_before))
                && opener_depth_before == 0 =>
            {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some((index + 1, !undecided));
                }
            }
            _ => {}
        }
        token_boundary =
            ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
        index += 1;
    }
    None
}
