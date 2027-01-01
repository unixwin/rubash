#[path = "extglob_scan.rs"]
mod extglob_scan;

pub(in crate::executor) use extglob_scan::extglob_group_end;
use extglob_scan::{any_extglob_alternative, is_plain_extglob_literal, plain_literal_matches};

use super::pattern::{
    extglob_match_literal, extglob_match_literal_nocase, sides_need_byte_char_matching,
    sides_need_byte_char_matching_staged, sides_need_byte_locale_units,
    sides_need_byte_locale_units_staged, stage_pattern_match_units, stage_word_match_units,
};

/// GNU lib/glob/sm_loop.c:862 EXTMATCH: a terminal @() consumes one
/// alternative, and ?() can also consume nothing. For literal alternatives
/// the matcher compares one char per unit even with nocasematch.
pub(in crate::executor) fn literal_extglob_widths(pattern: &str) -> Option<(usize, usize)> {
    with_str_chars(pattern, |chars| {
        let [op @ ('@' | '?'), '(', ..] = chars else {
            return None;
        };
        let end = extglob_group_end(chars, 1)?;
        if end + 1 != chars.len() {
            return None;
        }
        let mut min = if *op == '?' { 0 } else { usize::MAX };
        let mut max = 0;
        let complex = any_extglob_alternative(&chars[2..end], |alt| {
            if !is_plain_extglob_literal(alt) {
                return true;
            }
            min = min.min(alt.len());
            max = max.max(alt.len());
            false
        });
        (!complex).then_some((min, max))
    })
}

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
                    // sm_loop.c:875 EXTMATCH starts at s, not s+1. One
                    // alternative can match zero characters, as in @(x|).
                    extglob_try_inner_lengths_with_case(inner, word, w, 0, nocase, |len| {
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
                    // EXTMATCH:839-852 also allows an empty first match
                    // for +(). The star helper requires progress on repeats.
                    extglob_try_inner_lengths_with_case(inner, word, w, 0, nocase, |len| {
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
