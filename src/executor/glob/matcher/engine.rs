//! Core `gmatch` / `extmatch` pathname component pattern matching engine.

use super::*;

/// Port of sm_loop.c GMATCH (strmatch) for one pathname component: pattern and
/// name are char slices; `guard` carries the leading-dot rule, which only
/// bites at the very start of the name (sm_loop.c conditions on `n == string`)
/// except for the `!` negation guard, which the C code applies at the current
/// match start whenever the flags are still in effect.
pub(in super::super) fn gmatch(
    pattern: &[char],
    p: usize,
    name: &[char],
    n: usize,
    extglob: bool,
    guard: DotMode,
    nocase: bool,
) -> bool {
    let mut p = p;
    let mut n = n;
    let mut guard = guard;
    let mut star_p: Option<usize> = None;
    let mut star_n: usize = 0;

    loop {
        if p >= pattern.len() {
            if n == name.len() {
                return true;
            }
            if let Some(sp) = star_p {
                if star_n < name.len() {
                    star_n += 1;
                    n = star_n;
                    p = sp;
                    continue;
                }
            }
            return false;
        }
        let c = pattern[p];
        // EXTMATCH dispatch (sm_loop.c:85-93): the leading-dot flags survive
        // only while matching at the very start of the name.
        if extglob && extglob_at(pattern, p) {
            let local_guard = if n == 0 { guard } else { DotMode::Off };
            if extmatch(c, pattern, p + 1, name, n, local_guard, extglob, nocase) {
                return true;
            }
            if let Some(sp) = star_p {
                if star_n < name.len() {
                    star_n += 1;
                    n = star_n;
                    p = sp;
                    continue;
                }
            }
            return false;
        }
        let matched = match c {
            '?' => {
                if let Some(&sc) = name.get(n) {
                    if (guard == DotMode::Period && n == 0 && sc == '.')
                        || (guard == DotMode::DotDot && n == 0 && sdot_or_dotdot_at(name, 0))
                    {
                        false
                    } else {
                        p += 1;
                        n += 1;
                        true
                    }
                } else {
                    false
                }
            }
            '*' => {
                if (guard == DotMode::Period && n == 0 && name.first() == Some(&'.'))
                    || (guard == DotMode::DotDot && n == 0 && sdot_or_dotdot_at(name, 0))
                {
                    false
                } else {
                    let star_start = p;
                    while p < pattern.len() && pattern[p] == '*' {
                        p += 1;
                    }
                    if p == pattern.len() {
                        return true;
                    }
                    // sm_loop.c:206-224: a run of stars directly followed by `(`
                    // forms the `*(...)` extglob operator (zero or more
                    // occurrences of the group). With several stars the earlier
                    // ones stay wildcards: sm_loop.c:277-312 backtracks the first
                    // star while the last star acts as the operator
                    // (`ab**(e|f)` matches abcdef: `*` eats `cd`, `*(e|f)` `ef`).
                    if pattern[p] == '(' {
                        if p - 1 == star_start {
                            let local_guard = if n == 0 { guard } else { DotMode::Off };
                            if extmatch('*', pattern, p + 1, name, n, local_guard, extglob, nocase)
                            {
                                return true;
                            }
                        } else {
                            for split in n..=name.len() {
                                if extmatch(
                                    '*',
                                    pattern,
                                    p + 1,
                                    name,
                                    split,
                                    DotMode::Off,
                                    extglob,
                                    nocase,
                                ) {
                                    return true;
                                }
                            }
                        }
                        false
                    } else {
                        // sm_loop.c:306: record iterative star anchor and drop
                        // the leading-dot flags; the guards were already applied above.
                        star_p = Some(p);
                        star_n = n;
                        guard = DotMode::Off;
                        true
                    }
                }
            }
            '\\' | CTLESC => {
                // Backslash escape / quoted character: the next pattern
                // character is a literal (sm_loop.c:121-138).
                let Some(&lit) = pattern.get(p + 1) else {
                    return false;
                };
                if let Some(&sc) = name.get(n) {
                    if chars_match(lit, sc, nocase) {
                        p += 2;
                        n += 1;
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
            '[' => {
                if let Some(&sc) = name.get(n) {
                    match super::conditional::case_bracket_expression_matches_with_case(
                        pattern,
                        p,
                        Some(sc),
                        nocase,
                    ) {
                        Some((true, next)) => {
                            p = next;
                            n += 1;
                            true
                        }
                        Some((false, _)) => false,
                        None => {
                            // Unterminated bracket: `[` is a literal character
                            // (glob.tests ok 32).
                            if chars_match('[', sc, nocase) {
                                p += 1;
                                n += 1;
                                true
                            } else {
                                false
                            }
                        }
                    }
                } else {
                    false
                }
            }
            lit => {
                if let Some(&sc) = name.get(n) {
                    if chars_match(lit, sc, nocase) {
                        p += 1;
                        n += 1;
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
        };
        if !matched {
            if let Some(sp) = star_p {
                if star_n < name.len() {
                    star_n += 1;
                    n = star_n;
                    p = sp;
                    continue;
                }
            }
            return false;
        }
    }
}

/// Port of sm_loop.c EXTMATCH for one extglob group. `paren` is the index of
/// the group's `(`; the operator is at `paren - 1`.
// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
fn extmatch(
    op: char,
    pattern: &[char],
    paren: usize,
    name: &[char],
    s: usize,
    guard: DotMode,
    extglob: bool,
    nocase: bool,
) -> bool {
    let Some(close) = patscan_group_end(pattern, paren) else {
        return false;
    };
    let body = &pattern[paren + 1..close];
    let rest = close + 1;
    let alternatives_storage = split_top_alternatives(body);
    extmatch_with_alts(
        op,
        pattern,
        rest,
        alternatives_storage.as_slice(),
        name,
        s,
        guard,
        extglob,
        nocase,
    )
}

#[allow(clippy::too_many_arguments)]
fn extmatch_with_alts(
    op: char,
    pattern: &[char],
    rest: usize,
    alternatives: &[&[char]],
    name: &[char],
    s: usize,
    guard: DotMode,
    extglob: bool,
    nocase: bool,
) -> bool {
    // sm_loop.c:876: when nothing follows the group, the group must match the
    // whole remainder, so the split loop starts at the end.
    let rest_empty = rest >= pattern.len();

    let rest_matches =
        |srest: usize, xg: DotMode| gmatch(pattern, rest, name, srest, extglob, xg, nocase);
    let alt_matches =
        |alt: &[char], srest: usize| alt_matches_slice(alt, name, s, srest, extglob, guard, nocase);
    // sm_loop.c xflags: the leading-dot flags are dropped once the match
    // position has moved past the string start.
    let xflags = |srest: usize| if srest > s { DotMode::Off } else { guard };

    match op {
        '+' | '*' => {
            // sm_loop.c:830: `*()` first tries zero occurrences.
            if op == '*' && rest_matches(s, guard) {
                return true;
            }
            for srest in s..=name.len() {
                if alternatives.iter().any(|alt| alt_matches(alt, srest))
                    && (rest_matches(srest, xflags(srest))
                        || (srest != s
                            && extmatch_with_alts(
                                op,
                                pattern,
                                rest,
                                alternatives,
                                name,
                                srest,
                                xflags(srest),
                                extglob,
                                nocase,
                            )))
                {
                    return true;
                }
            }
            false
        }
        '?' | '@' => {
            // sm_loop.c:867: `?()` first tries zero occurrences.
            if op == '?' && rest_matches(s, guard) {
                return true;
            }
            let start = if rest_empty { name.len() } else { s };
            for srest in start..=name.len() {
                for alt in alternatives {
                    if alt_matches(alt, srest) && rest_matches(srest, xflags(srest)) {
                        return true;
                    }
                }
            }
            false
        }
        '!' => {
            for srest in s..=name.len() {
                let m1 = alternatives.iter().any(|alt| alt_matches(alt, srest));
                if !m1 {
                    // sm_loop.c:904-911: when nothing matched and the string
                    // starts with a dot (or is `.`/`..` under FNM_DOTDOT), the
                    // negation must not produce a match.
                    if guard == DotMode::Period && name.get(s) == Some(&'.') {
                        return false;
                    }
                    if guard == DotMode::DotDot && sdot_or_dotdot_at(name, s) {
                        return false;
                    }
                    if rest_matches(srest, xflags(srest)) {
                        return true;
                    }
                }
            }
            false
        }
        _ => false,
    }
}

/// Match the alternative `alt` against name[s..srest] (sm_loop.c:843/881: the
/// sub-pattern is matched against a prefix of the remaining string, with the
/// current flags — the leading-dot guard included). The guard's position
/// conditions refer to the sub-match start, which is position 0 of the slice.
fn alt_matches_slice(
    alt: &[char],
    name: &[char],
    s: usize,
    srest: usize,
    extglob: bool,
    guard: DotMode,
    nocase: bool,
) -> bool {
    // Match the sub-slice in place: gmatch only reads name[0..len], so
    // passing &name[s..srest] at offset 0 is identical to matching a copied
    // prefix buffer (sm_loop.c:843/881) with no per-split allocation.
    gmatch(alt, 0, &name[s..srest], 0, extglob, guard, nocase)
}

#[inline]
fn chars_match(pattern: char, candidate: char, nocase: bool) -> bool {
    if pattern.is_ascii() && candidate.is_ascii() {
        return if nocase {
            pattern.eq_ignore_ascii_case(&candidate)
        } else {
            pattern == candidate
        };
    }
    // Byte-chars (U+E100+byte, a carried raw byte) compare as their byte
    // value (rubash#729 — glob.c matches raw bytes; sm_loop.c GLOBCHAR is
    // compared byte-wise). PUA marker codepoints exceed 0xFF and can never
    // equal a carried byte, so #735 E400-escaped user data stays data.
    let base = crate::executor::markers::BYTE_CHAR_BASE;
    let pattern_byte = (pattern as u32)
        .checked_sub(base)
        .filter(|offset| *offset < 0x100);
    let candidate_byte = (candidate as u32)
        .checked_sub(base)
        .filter(|offset| *offset < 0x100);
    if let (Some(p), Some(c)) = (pattern_byte, candidate_byte) {
        return p == c;
    }
    if let Some(p) = pattern_byte {
        return p == candidate as u32;
    }
    if let Some(c) = candidate_byte {
        // Only an ASCII literal can name the same byte (GNU compares
        // bytes; a multibyte literal like U+00E9 is bytes C3 A9 in GNU and
        // never equals a lone carried 0xE9).
        return pattern.is_ascii() && pattern as u32 == c;
    }
    if nocase {
        crate::locale::simple_case_lower(pattern) == crate::locale::simple_case_lower(candidate)
    } else {
        pattern == candidate
    }
}
