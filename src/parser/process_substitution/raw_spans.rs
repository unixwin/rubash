use super::targets::process_substitution_source;
use super::{backquote_group_end, dollar_group_end};

/// Index of the `)` closing a process-substitution group whose `(` is at
/// `open` (just past the introducer). Mirrors the nesting/quote rules of
/// skip_procsub_paren (parser/token_actions.rs) — GNU parse_matched_pair.
pub(super) fn embedded_procsub_close(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 1i32;
    let mut index = open;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    while index < chars.len() && depth > 0 {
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
        if !single && ch == '`' {
            // A backquote unit is opaque at this span's level
            // (backquote_group_end, the lexer's own backquote walker
            // from PR #3351): its interior — an unmatched `(` or a
            // quote that would corrupt this walker's quote state —
            // belongs to the inner command text, never to this
            // span's paren depth (GNU parse.y:3877
            // parse_matched_pair consumes nested quote units whole
            // via the shellquote arm; subst.c:1311
            // extract_process_subst -> xparse_dolparen (parse.y:4686)
            // re-parses the body with the real parser, rubash#3354).
            // The gate is `!single` only, like the sibling scans in
            // this file: a backquote group stays active inside
            // double quotes. An unclosed group falls through to the
            // plain walk below.
            if let Some(end) = backquote_group_end(chars, index) {
                index = end;
                continue;
            }
        }
        if !single && !double {
            if ch == '(' {
                depth += 1;
            } else if ch == ')' {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
        }
        index += 1;
    }
    None
}

/// Byte range of the next UNQUOTED `<(`/`>(` span in `text` at or after
/// byte offset `from` whose operator matches `operator` and whose body
/// re-prints to `source` under `process_substitution_source` — i.e. the
/// span the metadata entry (operator, source) describes. GNU
/// extract_process_subst (subst.c:1311) pulls the span VERBATIM out of
/// the word string; the metadata target is a token-join RE-PRINT
/// (`>&2` comes back as `>& 2`) that need not occur in the word at all,
/// so a caller splicing by the target string silently misses the span
/// (rubash#1561). The re-print comparison is the identity check: a span
/// whose body tokenizes to a different re-print is a different
/// substitution and is passed over. Quote/escape tracking mirrors
/// `embedded_process_substitutions_in_raw` (parse.y:3877
/// parse_matched_pair rules via `embedded_procsub_close`); the walk
/// starts at the top of the word so the quote state at `from` is exact.
pub(crate) fn verbatim_process_substitution_span(
    text: &str,
    from: usize,
    operator: &str,
    source: &str,
) -> Option<(usize, usize)> {
    let want = operator.chars().next()?;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let plain: Vec<char> = chars.iter().map(|(_, ch)| *ch).collect();
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    while index < chars.len() {
        let (byte, ch) = chars[index];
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
        if !single && !double && ch == '$' {
            // Same opacity rule as the extraction scan
            // (dollar_group_end): a span inside a `$(`/`${`/`$[` unit
            // belongs to the inner construct, not to this word.
            if let Some(end) = dollar_group_end(&plain, index) {
                index = end;
                continue;
            }
        }
        if !single && ch == '`' {
            // Same opacity rule as the extraction scan
            // (backquote_group_end): a span inside a backquote unit
            // belongs to the inner command text, not to this word.
            if let Some(end) = backquote_group_end(&plain, index) {
                index = end;
                continue;
            }
        }
        if !single
            && !double
            && ch == want
            && byte >= from
            && chars.get(index + 1).is_some_and(|(_, next)| *next == '(')
        {
            if let Some(end) = embedded_procsub_close(&plain, index + 2) {
                let body: String = plain[index + 2..end].iter().collect();
                if process_substitution_source(&crate::lexer::tokenize(&body)) == source {
                    let end_byte = chars[end].0 + 1;
                    return Some((byte, end_byte));
                }
            }
        }
        index += 1;
    }
    None
}

/// Whether the raw word text contains a process-substitution opener that is
/// unquoted at its position. Mirrors GNU subst.c:11349-11378
/// (`expand_word_internal` cases '<' and '>'): a `<(`/`>(` inside single or
/// double quotes (or a here-document) is data — `add_character` — while an
/// unquoted one is extracted by `extract_process_subst` (subst.c:1311) and
/// executed by `process_substitute` (subst.c:6362).
pub(crate) fn raw_word_has_unquoted_process_substitution(raw: &str) -> bool {
    // Whitelist admission (rubash#117 discipline): the DFA below only
    // reports `<(`/`>(` outside quotes. Without either byte pair no arm
    // can fire, so skip the char-collect + scan. A present pair runs the
    // full quote-aware scan unchanged.
    if !raw.contains("<(") && !raw.contains(">(") {
        return false;
    }
    let chars = raw.chars().collect::<Vec<_>>();
    let mut index = 0usize;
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
        if !single && !double && ch == '$' {
            // A `$(`/`${`/`$[` unit is opaque at this word's level
            // (dollar_group_end): a `<(`/`>(` inside one — e.g. the
            // comparison in `$(( 4>(2+3) ))` — is not this word's
            // process substitution.
            if let Some(end) = dollar_group_end(&chars, index) {
                index = end;
                continue;
            }
        }
        if !single && ch == '`' {
            // A backquote unit is opaque at this word's level
            // (backquote_group_end): a `<(`/`>(` inside one — e.g. a
            // process substitution in a backquoted pipeline — is not
            // this word's process substitution.
            if let Some(end) = backquote_group_end(&chars, index) {
                index = end;
                continue;
            }
        }
        if !single && !double && matches!(ch, '<' | '>') && chars.get(index + 1) == Some(&'(') {
            return true;
        }
        index += 1;
    }
    false
}
