use super::pattern::{
    extglob_match_literal, extglob_match_literal_nocase, sides_need_byte_char_matching,
    sides_need_byte_char_matching_staged, sides_need_byte_locale_units,
    sides_need_byte_locale_units_staged, stage_pattern_match_units, stage_word_match_units,
};

pub(crate) fn extglob_case_pattern_matches(pattern: &str, word: &str) -> bool {
    // Byte-spelling gate first (same invariant as case_pattern_matches): a
    // comsub payload sentinel or raw-byte marker pair must normalize to the
    // byte-char before matching, or the staged raw chars verdict the
    // transport spelling (`shopt -s extglob; [[ $v == a$(printf '\001')c ]]`
    // and `+(a$(printf '\001')c)` alike — rubash#729).
    // rubash#1533: byte-locale units gate joins the spelling gate.
    let byte_locale = sides_need_byte_locale_units(pattern, word);
    if byte_locale || sides_need_byte_char_matching(pattern, word) {
        let pattern = stage_pattern_match_units(pattern, byte_locale);
        let word = stage_word_match_units(word, byte_locale);
        return extglob_matches_at_with_case(&pattern, 0, &word, 0, false);
    }
    with_str_chars(pattern, |pat_chars| {
        with_str_chars(word, |word_chars| {
            extglob_matches_at(pat_chars, 0, word_chars, 0)
        })
    })
}

pub(in crate::executor) fn extglob_case_pattern_matches_nocase(pattern: &str, word: &str) -> bool {
    // Byte-spelling gate first (see extglob_case_pattern_matches).
    // rubash#1533: byte-locale units gate joins it.
    let byte_locale = sides_need_byte_locale_units(pattern, word);
    if byte_locale || sides_need_byte_char_matching(pattern, word) {
        let pattern = stage_pattern_match_units(pattern, byte_locale);
        let word = stage_word_match_units(word, byte_locale);
        return extglob_matches_at_with_case(&pattern, 0, &word, 0, true);
    }
    with_str_chars(pattern, |pat_chars| {
        with_str_chars(word, |word_chars| {
            extglob_matches_at_with_case(pat_chars, 0, word_chars, 0, true)
        })
    })
}

/// Word-hoisted twin of [`extglob_case_pattern_matches`]: stages only the
/// per-arm pattern side per call and reuses the caller-staged `word_chars`
/// (see `case_pattern_matches_with_word_chars`; GNU `execute_cmd.c:3736`
/// `strmatch` reuses the single expanded `word` for every arm).
pub(crate) fn extglob_case_pattern_matches_with_word_chars(
    pattern: &str,
    word_chars: &[char],
) -> bool {
    // Byte-spelling gate first: the staged chars cannot decode marker
    // spellings, so re-materialize the word text only when the gate fires.
    if sides_need_byte_char_matching_staged(pattern, word_chars)
        || sides_need_byte_locale_units_staged(pattern, word_chars)
    {
        let word: String = word_chars.iter().collect();
        return extglob_case_pattern_matches(pattern, &word);
    }
    with_str_chars(pattern, |pattern_chars| {
        extglob_matches_at(pattern_chars, 0, word_chars, 0)
    })
}

/// Nocase twin of [`extglob_case_pattern_matches_with_word_chars`].
pub(in crate::executor) fn extglob_case_pattern_matches_nocase_with_word_chars(
    pattern: &str,
    word_chars: &[char],
) -> bool {
    // Byte-spelling gate first (see the non-nocase twin above).
    if sides_need_byte_char_matching_staged(pattern, word_chars)
        || sides_need_byte_locale_units_staged(pattern, word_chars)
    {
        let word: String = word_chars.iter().collect();
        return extglob_case_pattern_matches_nocase(pattern, &word);
    }
    with_str_chars(pattern, |pattern_chars| {
        extglob_matches_at_with_case(pattern_chars, 0, word_chars, 0, true)
    })
}

#[inline]
fn with_str_chars<R>(s: &str, f: impl FnOnce(&[char]) -> R) -> R {
    const STACK_CAP: usize = 128;
    if s.len() <= STACK_CAP {
        let mut buf = ['\0'; STACK_CAP];
        let mut len = 0;
        for ch in s.chars() {
            buf[len] = ch;
            len += 1;
        }
        return f(&buf[..len]);
    }
    let owned: Vec<char> = s.chars().collect();
    f(&owned)
}

pub(in crate::executor) fn extglob_group_end(pattern: &[char], open_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open_idx;
    while i < pattern.len() {
        match pattern[i] {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            '[' => {
                // PATSCAN `case L('[')` (lib/glob/sm_loop.c:709-722): the
                // bracket's contents — any `(`/`)`/`|` included — are
                // opaque to the group scan until its closing `]`.
                i = extglob_bracket_scan_end(pattern, i);
            }
            // GNU PATSCAN `case L('\\')` (sm_loop.c:698-700): an escaped
            // character is one opaque unit — never a group delimiter.
            // Quoted characters inside a group reach this scan
            // CTLESC-protected (parse.y:5694-5706 got_escaped_character;
            // the case pattern is glob-quoted per execute_cmd.c:3724),
            // and CTLESC is this port's spelling of the same escape:
            // `CTLESC [` is a literal `[`, `CTLESC (` a literal `(`,
            // `CTLESC )` a literal `)`. Without the CTLESC arm a quoted
            // `[` opened the bracket half-scan and ran past the group
            // end, and a quoted `(`/`)` moved the depth, so `@("a[b")`
            // never found its `)` (rubash#3189).
            '\\' | crate::executor::markers::CTLESC if i + 1 < pattern.len() => {
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Advance past the bracket expression opened at `pattern[open] == '['`,
/// returning the index of its closing `]`, or `pattern.len()` when the
/// bracket never closes (GNU keeps bnest set through the end, which is
/// the same outcome for every caller). This is the PATSCAN `case L('[')`
/// half-scan (lib/glob/sm_loop.c:709-737): a `]` in first member
/// position (after an optional `!`/`^`) is a literal member, an escaped
/// character (`\`, and in this port CTLESC, plus the next char) is one
/// opaque unit, and a POSIX `[.`/`[:`/`[=` subbracket may hide a `]`
/// (PARSE_SUBBRACKET, sm_loop.c:383-394). GNU also aborts a subbracket
/// scan at `/` under FNM_PATHNAME; these matchers run in string-match
/// context (no FNM_PATHNAME), so `/` is data here.
fn extglob_bracket_scan_end(pattern: &[char], open: usize) -> usize {
    let mut i = open + 1;
    if i < pattern.len() && matches!(pattern[i], '!' | '^') {
        i += 1;
    }
    // `]` in first member position is a literal member (sm_loop.c:731,
    // `s != bfirst`).
    if i < pattern.len() && pattern[i] == ']' {
        i += 1;
    }
    while i < pattern.len() {
        match pattern[i] {
            ']' => return i,
            '\\' | crate::executor::markers::CTLESC if i + 1 < pattern.len() => i += 2,
            '[' if i + 1 < pattern.len() && matches!(pattern[i + 1], '.' | ':' | '=') => {
                match extglob_subbracket_end(pattern, i + 1) {
                    Some(close) => i = close + 1,
                    // GNU treats the `[` as an ordinary member when the
                    // subbracket is malformed (PARSE_SUBBRACKET NULL).
                    None => i += 1,
                }
            }
            _ => i += 1,
        }
    }
    i
}

/// PARSE_SUBBRACKET port (sm_loop.c:383-394): `type_idx` names the char
/// after the inner `[` (`.`, `:` or `=`). Returns the index of the
/// subbracket's closing `]` — the scan looks for `type`+`]`. A
/// collating symbol (`.` type) may itself contain `]`, so only `type`
/// + `]` ends it; the `:`/`=` types abort at a bare `]`.
fn extglob_subbracket_end(pattern: &[char], type_idx: usize) -> Option<usize> {
    let ty = pattern[type_idx];
    let mut i = type_idx + 1;
    while i < pattern.len() {
        if pattern[i] == ']' && ty != '.' {
            return None;
        }
        if pattern[i] == ty && i + 1 < pattern.len() && pattern[i + 1] == ']' {
            return Some(i + 1);
        }
        i += 1;
    }
    None
}

/// Extglob-aware recursive pattern matcher.
pub(in crate::executor) fn extglob_matches_at(
    pattern: &[char],
    p: usize,
    word: &[char],
    w: usize,
) -> bool {
    extglob_matches_at_with_case(pattern, p, word, w, false)
}

pub(in crate::executor) fn extglob_matches_at_with_case(
    pattern: &[char],
    p: usize,
    word: &[char],
    w: usize,
    nocase: bool,
) -> bool {
    if p == pattern.len() {
        return w == word.len();
    }

    // Detect extglob: op followed by '('
    if p + 1 < pattern.len()
        && pattern[p + 1] == '('
        && matches!(pattern[p], '*' | '?' | '+' | '@' | '!')
    {
        let op = pattern[p];
        if let Some(end) = extglob_group_end(pattern, p + 1) {
            let inner = &pattern[p + 2..end];
            let rest = end + 1;
            return match op {
                '@' => {
                    // Exactly one occurrence
                    extglob_try_inner_lengths_with_case(inner, word, w, 1, nocase, |len| {
                        extglob_matches_at_with_case(pattern, rest, word, w + len, nocase)
                    })
                }
                '?' => {
                    // Zero or one
                    extglob_matches_at_with_case(pattern, rest, word, w, nocase)
                        || extglob_try_inner_lengths_with_case(inner, word, w, 1, nocase, |len| {
                            extglob_matches_at_with_case(pattern, rest, word, w + len, nocase)
                        })
                }
                '*' => {
                    // Zero or more
                    extglob_match_star_at_with_case(inner, pattern, rest, word, w, nocase)
                }
                '+' => {
                    // One or more
                    extglob_try_inner_lengths_with_case(inner, word, w, 1, nocase, |len| {
                        extglob_match_star_at_with_case(inner, pattern, rest, word, w + len, nocase)
                    })
                }
                '!' => {
                    // Not matching: try every possible split where inner does NOT match
                    extglob_match_negation_at_with_case(inner, pattern, rest, word, w, nocase)
                }
                _ => false,
            };
        }
    }

    // Standard glob matching
    if nocase {
        extglob_match_literal_nocase(pattern, p, word, w)
    } else {
        extglob_match_literal(pattern, p, word, w)
    }
}

/// Whether `alt` contains only plain literal characters (no glob wildcards,
/// bracket expressions, escapes, or nested extglob groups), so it can only
/// match a slice of exact length `alt.len()`.
#[inline]
fn is_plain_extglob_literal(alt: &[char]) -> bool {
    !alt.iter().any(|&c| {
        matches!(
            c,
            '*' | '?' | '[' | '\\' | '(' | crate::executor::markers::CTLESC
        )
    })
}

#[inline]
fn plain_literal_matches(alt: &[char], slice: &[char], nocase: bool) -> bool {
    if alt.len() != slice.len() {
        return false;
    }
    if !nocase {
        return alt == slice;
    }
    alt.iter().zip(slice.iter()).all(|(&a, &b)| {
        if a == b {
            true
        } else if a.is_ascii() && b.is_ascii() {
            a.eq_ignore_ascii_case(&b)
        } else {
            a.to_lowercase().eq(b.to_lowercase())
        }
    })
}

/// Iterate each `|`-delimited alternative slice of an extglob inner pattern
/// without heap allocation, stopping early if `visit` returns `true`.
fn any_extglob_alternative(inner: &[char], mut visit: impl FnMut(&[char]) -> bool) -> bool {
    let mut seg_start = 0usize;
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < inner.len() {
        match inner[i] {
            // GNU lib/glob/sm_loop.c:676 PATSCAN skips `\` + char pairs
            // while scanning a patlist: an escaped character is never a
            // split point and never moves the paren depth (rubash#3231,
            // rubash#3189).
            '\\' | crate::executor::markers::CTLESC if i + 1 < inner.len() => {
                i += 2;
                continue;
            }
            // PATSCAN requires bnest == 0 for both the `|` split
            // (sm_loop.c:749-751) and paren counting (sm_loop.c:739-746).
            '[' => {
                let close = extglob_bracket_scan_end(inner, i);
                i = if close < inner.len() {
                    close + 1
                } else {
                    close
                };
                continue;
            }
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            '|' if depth == 0 => {
                if visit(&inner[seg_start..i]) {
                    return true;
                }
                seg_start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    // Keep empty alternatives: GNU PATSCAN splits `@(|foo)` into an empty
    // first alternative and `foo` (extglob3.tests `@(|foo)*`).
    visit(&inner[seg_start..])
}

/// Try matching inner pattern against word[w..w+len] for all valid lengths >= min_len,
/// calling `found` with the matched length. Returns true if any succeeds.
/// The inner pattern may contain `|` for alternation (e.g., `a|b`).
pub(in crate::executor) fn extglob_try_inner_lengths_with_case<F: Fn(usize) -> bool>(
    inner: &[char],
    word: &[char],
    w: usize,
    min_len: usize,
    nocase: bool,
    found: F,
) -> bool {
    let remaining = word.len() - w;
    any_extglob_alternative(inner, |alt| {
        if is_plain_extglob_literal(alt) {
            let len = alt.len();
            return len >= min_len
                && len <= remaining
                && plain_literal_matches(alt, &word[w..w + len], nocase)
                && found(len);
        }
        for len in min_len..=remaining {
            let slice = &word[w..w + len];
            if extglob_matches_at_with_case(alt, 0, slice, 0, nocase) && found(len) {
                return true;
            }
        }
        false
    })
}

/// Match zero or more occurrences of inner, then rest of pattern.
pub(in crate::executor) fn extglob_match_star_at_with_case(
    inner: &[char],
    pattern: &[char],
    rest: usize,
    word: &[char],
    w: usize,
    nocase: bool,
) -> bool {
    // Try zero occurrences first
    if extglob_matches_at_with_case(pattern, rest, word, w, nocase) {
        return true;
    }
    let remaining = word.len() - w;
    any_extglob_alternative(inner, |alt| {
        if is_plain_extglob_literal(alt) {
            let len = alt.len();
            return len >= 1
                && len <= remaining
                && plain_literal_matches(alt, &word[w..w + len], nocase)
                && extglob_match_star_at_with_case(inner, pattern, rest, word, w + len, nocase);
        }
        for len in 1..=remaining {
            if extglob_matches_at_with_case(alt, 0, &word[w..w + len], 0, nocase)
                && extglob_match_star_at_with_case(inner, pattern, rest, word, w + len, nocase)
            {
                return true;
            }
        }
        false
    })
}

/// Match negation: word at w must NOT match inner, then rest must match.
pub(in crate::executor) fn extglob_match_negation_at_with_case(
    inner: &[char],
    pattern: &[char],
    rest: usize,
    word: &[char],
    w: usize,
    nocase: bool,
) -> bool {
    // For negation, try every possible remainder; if inner doesn't match that prefix, check rest
    for split in w..=word.len() {
        let slice = &word[w..split];
        let any_alt_matches = any_extglob_alternative(inner, |alt| {
            if is_plain_extglob_literal(alt) {
                plain_literal_matches(alt, slice, nocase)
            } else {
                extglob_matches_at_with_case(alt, 0, slice, 0, nocase)
            }
        });
        if !any_alt_matches {
            // This part doesn't match any alternative - good for negation
            // Check if rest of pattern matches remaining word
            if extglob_matches_at_with_case(pattern, rest, word, split, nocase) {
                return true;
            }
        }
    }
    false
}
