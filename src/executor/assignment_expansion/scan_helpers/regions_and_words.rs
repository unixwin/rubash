use super::*;

#[path = "regions_and_words/compound_words.rs"]
mod compound_words;
pub(in crate::executor) use compound_words::split_compound_element_words;

/// Byte ranges `[start, end)` of every top-level `${...}` braced-parameter
/// region in `value` (closing `}` inclusive), skipping single-quoted text and
/// whole command-substitution bodies — the same `${` + matching_parameter_brace
/// walk the `:=` pre-scan uses (apply_parameter_assignment_expansions_in_word).
/// A `${` without a matching `}` is left unrecorded (the walker reports it).
pub(in super::super) fn top_level_braced_parameter_regions(
    value: &str,
    spans: &[crate::executor::substitution_metadata::SubstitutionSpan],
) -> Vec<(usize, usize)> {
    let span_ends_by_start: std::collections::HashMap<usize, usize> =
        spans.iter().map(|span| (span.start, span.end)).collect();
    let bytes = value.as_bytes();
    let mut regions = Vec::new();
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    while index < bytes.len() {
        let ch = bytes[index];
        if ch == b'\\' && !single {
            index += 2;
            continue;
        }
        if ch == b'\'' && !double {
            single = !single;
            index += 1;
            continue;
        }
        if ch == b'"' && !single {
            double = !double;
            index += 1;
            continue;
        }
        if single {
            index += 1;
            continue;
        }
        if let Some(&span_end) = span_ends_by_start.get(&index) {
            index = span_end;
            continue;
        }
        if ch == b'$' && bytes.get(index + 1) == Some(&b'{') {
            let body_start = index + 2;
            if let Some(end) = matching_parameter_brace(&value[body_start..]) {
                regions.push((index, body_start + end + 1));
                index = body_start + end + 1;
                continue;
            }
        }
        index += 1;
    }
    regions
}

/// Byte ranges `[start, end)` of every top-level arithmetic region
/// (`$((...))` / `$[...]`, closing delimiter inclusive) in `value` —
/// the sibling of `top_level_braced_parameter_regions` for the other
/// expansion unit GNU keeps whole (subst.c:10862 chk_arithsub ->
/// expand_arith_string -> evalexp). The walk mirrors the braced one
/// (backslash, quote state, whole command-substitution spans skipped);
/// each region's end is measured by the embedded walker's own
/// extraction collectors, so the extent is the extraction the
/// evaluator itself performs, not a second scanner. A `$((` that
/// GNU's chk_arithsub verdict calls a command substitution
/// (dollar_double_paren_is_arithmetic == false) is not a region, and
/// an unclosed unit is left unrecorded (the walker reports it).
pub(in super::super) fn top_level_arithmetic_regions(
    value: &str,
    spans: &[crate::executor::substitution_metadata::SubstitutionSpan],
) -> Vec<(usize, usize)> {
    let span_ends_by_start: std::collections::HashMap<usize, usize> =
        spans.iter().map(|span| (span.start, span.end)).collect();
    let bytes = value.as_bytes();
    let mut regions = Vec::new();
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    while index < bytes.len() {
        let ch = bytes[index];
        if ch == b'\\' && !single {
            index += 2;
            continue;
        }
        if ch == b'\'' && !double {
            single = !single;
            index += 1;
            continue;
        }
        if ch == b'"' && !single {
            double = !double;
            index += 1;
            continue;
        }
        if single {
            index += 1;
            continue;
        }
        if let Some(&span_end) = span_ends_by_start.get(&index) {
            index = span_end;
            continue;
        }
        if ch == b'$'
            && ((bytes.get(index + 1) == Some(&b'(')
                && bytes.get(index + 2) == Some(&b'(')
                && crate::lexer::dollar_double_paren_is_arithmetic(&value[index + 1..]))
                || bytes.get(index + 1) == Some(&b'['))
        {
            if let Some(end) = arithmetic_region_end(value, index) {
                regions.push((index, end));
                index = end;
                continue;
            }
        }
        index += 1;
    }
    regions
}

/// End byte (exclusive) of the arithmetic unit opening at `start`
/// (`$((` or `$[`), measured by running the embedded walker's own
/// extraction collectors over the tail and counting what they leave
/// unconsumed. `None` when the unit never closes.
fn arithmetic_region_end(value: &str, start: usize) -> Option<usize> {
    let tail = &value[start..];
    let mut chars = tail.chars().peekable();
    let closed = if tail.starts_with("$((") {
        chars.next();
        chars.next();
        chars.next();
        crate::executor::embedded_mutations::collect_dollar_paren_arithmetic_expansion(&mut chars).1
    } else if tail.starts_with("$[") {
        chars.next();
        chars.next();
        crate::executor::embedded_mutations::collect_dollar_bracket_arithmetic_expansion(
            &mut chars, false,
        )
        .1
    } else {
        return None;
    };
    if !closed {
        return None;
    }
    let remaining: usize = chars.map(|ch| ch.len_utf8()).sum();
    Some(start + tail.len() - remaining)
}

pub(in super::super) fn preserve_prompt_escapes(value: &str) -> String {
    const PROTECTED_PROMPT_ESCAPE: char = crate::executor::markers::PROMPT_ESCAPE_GUARD;
    let mut preserved = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(&next_ch @ ('!' | '#')) = chars.peek() {
                preserved.push(PROTECTED_PROMPT_ESCAPE);
                preserved.push(next_ch);
                chars.next();
                continue;
            }
        }
        preserved.push(ch);
    }
    // E400-aware restore (rubash#3016, same family as #735 and #840
    // divergence 3): a BARE guard is one this function just introduced
    // for `\!` / `\#` and maps back to `\`; an `E400 + E316` pair is
    // user data (typed `$'\uE316'`, E400-escaped at entry by
    // `push_literal_char`) and copies verbatim. The blind
    // `.replace(E316, "\\")` this supersedes read the escaped member of
    // a user pair as live protocol, consumed the E316, and left a stray
    // E400 that the output decoder folded to a backslash.
    crate::executor::markers::restore_bare_sentinels(&preserved, &[(PROTECTED_PROMPT_ESCAPE, "\\")])
}

/// Quote-aware rewrite of $"..." into "..." for assignment expansion
/// (GNU parse.y:4096). Only a `$` immediately followed by an opening double
/// quote is rewritten: the scan tracks single- and double-quoted spans so a
/// `$` inside them ("a$"x", '...$"...') keeps its literal meaning, and
/// backslash escapes are passed through untouched.
pub(in super::super) fn normalize_dollar_double_quotes(value: &str) -> std::borrow::Cow<'_, str> {
    let needs_rewrite = value
        .chars()
        .zip(value.chars().skip(1))
        .any(|(ch, next)| ch == '$' && next == '"');
    if !needs_rewrite {
        return std::borrow::Cow::Borrowed(value);
    }
    let mut output = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    while let Some(ch) = chars.next() {
        if escaped {
            output.push('\\');
            output.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '\'' if !in_double => {
                in_single = !in_single;
                output.push(ch);
            }
            '"' if !in_single => {
                in_double = !in_double;
                output.push(ch);
            }
            '$' if !in_single && !in_double && chars.peek() == Some(&'"') => {
                // Drop the locale-quote dollar; the quote stays.
            }
            _ => output.push(ch),
        }
    }
    std::borrow::Cow::Owned(output)
}

/// Remove CTLESC (\x11) sentinels the lexer inserts before quoted glob
/// metacharacters (*?[!@+). Mirrors glob.rs `dequote_pathname`: the \x11
/// is a marker, the following character is the data it protects.
pub(in super::super) fn dequote_ctlesc(value: &str) -> String {
    crate::executor::markers::dequote_ctlesc_pairs(value)
}

/// True when `word` still carries quote syntax at the WORD level. Raw
/// `'`/`"` characters inside `${...}`, `$(...)`, `$'...'`, or backtick
/// bodies belong to that expansion (the lexer keeps those bodies verbatim)
/// and do not count - GNU dequote_word only strips quote syntax the parser
/// placed on the original word.
pub(in super::super) fn word_level_quote_syntax(word: &str) -> bool {
    let bytes = word.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 1,
            b'\'' | b'"' => return true,
            b'`' => {
                index += 1;
                while index < bytes.len() && bytes[index] != b'`' {
                    index += if bytes[index] == b'\\' { 2 } else { 1 };
                }
            }
            b'$' => match bytes.get(index + 1) {
                Some(b'{') => match matching_parameter_brace(&word[index + 2..]) {
                    Some(close) => index += 2 + close,
                    None => index += 1,
                },
                Some(b'(') => {
                    let mut depth = 1usize;
                    index += 2;
                    while index < bytes.len() && depth > 0 {
                        match bytes[index] {
                            b'\\' => index += 1,
                            b'(' => depth += 1,
                            b')' => depth -= 1,
                            _ => {}
                        }
                        index += 1;
                    }
                    continue;
                }
                Some(b'\'') => {
                    index += 2;
                    while index < bytes.len() && bytes[index] != b'\'' {
                        index += if bytes[index] == b'\\' { 2 } else { 1 };
                    }
                }
                _ => {}
            },
            _ => {}
        }
        index += 1;
    }
    false
}
