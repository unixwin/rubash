use super::*;

pub(in crate::executor) fn replace_parameter_pattern(
    value: &str,
    pattern: &str,
    replacement: &str,
    global: bool,
    nocase: bool,
    patsub_replacement: bool,
    extglob: bool,
) -> String {
    // rubash#1533: in a byte locale patsub scans BYTE positions (GNU
    // pat_subst walks the raw string): a match may start or end in the
    // middle of a multibyte character (`${v//?/x}` on 'héllo' under
    // LC_ALL=C replaces all six bytes, not five characters). Run the
    // whole substitution in unit space — both sides staged as match
    // units, where one unit is one byte — and convert the assembled
    // result back to canonical shell text at the end. The replacement
    // is output text, not a matched side: it is inserted verbatim and
    // survives the round trip (only byte-char units are folded back
    // to raw bytes; every other char re-encodes as itself).
    if super::conditional::pattern::sides_need_byte_locale_units(pattern, value) {
        let unit_value: String = super::conditional::pattern::stage_word_match_units(value, true)
            .into_iter()
            .collect();
        let unit_pattern: String =
            super::conditional::pattern::stage_pattern_match_units(pattern, true)
                .into_iter()
                .collect();
        let unit_output = replace_parameter_pattern_inner(
            &unit_value,
            &unit_pattern,
            replacement,
            global,
            nocase,
            patsub_replacement,
            extglob,
        );
        let raw = super::conditional::pattern::match_units_to_raw_bytes(&unit_output);
        return crate::executor::substitution_metadata::bytes_to_shell_text(&raw);
    }
    replace_parameter_pattern_inner(
        value,
        pattern,
        replacement,
        global,
        nocase,
        patsub_replacement,
        extglob,
    )
}

fn replace_parameter_pattern_inner(
    value: &str,
    pattern: &str,
    replacement: &str,
    global: bool,
    nocase: bool,
    patsub_replacement: bool,
    extglob: bool,
) -> String {
    // GNU subst.c: parameter_brace_patsub:9440-9444 sets MATCH_EXPREP only
    // when the patsub_replacement shopt is on AND shouldexp_replacement
    // (subst.c:9150-9181) finds an unquoted `&`, `\\&`, or `\\\\` in the
    // expanded replacement. pat_subst then runs strcreplace per match.
    let expand_amp = patsub_replacement && shouldexp_replacement(replacement);
    let amp = |matched: &str| -> String {
        if expand_amp {
            expand_replacement_amp(matched, replacement)
        } else {
            replacement.to_string()
        }
    };

    // GNU parameter_brace_patsub (subst.c:9451-9465): with `//` the match
    // type is MATCH_ANY and a leading `#`/`%` is literal; only the
    // single-slash form anchors at the beginning (`#`) or end (`%`).
    if !global {
        if let Some(prefix_pattern) = pattern.strip_prefix('#') {
            return replace_parameter_prefix(value, prefix_pattern, &amp, nocase, extglob);
        }

        if let Some(suffix_pattern) = pattern.strip_prefix('%') {
            return replace_parameter_suffix(value, suffix_pattern, &amp, nocase, extglob);
        }
    }

    if pattern.is_empty() {
        // GNU pat_subst:9208-9229 handles a null pattern only when mtype is
        // MATCH_BEG (prefix REP) or MATCH_END (append REP); those anchored
        // cases are already handled above by replace_parameter_prefix/suffix.
        // For the unanchored MATCH_ANY case the main loop (pat_subst:9238)
        // calls match_pattern, whose match_upattern wraps the empty pattern
        // as `**` for the strmatch pre-check, but the per-position scan
        // (match_upattern:5397-5431) calls match_pattern_char with the
        // original empty pattern. match_pattern_char (gm_loop.c:44-68)
        // reads `*pat` as NUL, falls through to the `default` case, and
        // compares FOLD(*string) == FOLD(0) which is always false for a
        // non-empty string — so no position matches and the loop breaks
        // immediately, returning the value unchanged.
        return value.to_string();
    }

    // Bash's glob `*` also matches an empty parameter value. Handle this
    // before the replacement loop so an empty match cannot loop forever.
    // GNU pat_subst:9230-9232: an empty string with a matching pattern
    // yields the replacement with `&` expanding to the empty match.
    if value.is_empty() {
        if parameter_pattern_match(pattern, "", nocase, extglob) {
            return amp("");
        }
        return String::new();
    }

    if global && replacement.is_empty() {
        if let Some(class) = parse_negated_bracket_filter(pattern) {
            return value
                .chars()
                .filter(|ch| bracket_filter_matches(&class, *ch, nocase))
                .collect();
        }
    }

    if !pattern_contains_glob(pattern) {
        // `\x14` is the internal marker for a literal backslash decoded by
        // decode_parameter_pattern_quotes; plain string replacement must
        // match the real `\` character in the value.
        let owned_literal;
        let literal = if !pattern.contains(crate::executor::markers::DATA_BACKSLASH)
            && !pattern.contains(crate::executor::markers::PATTERN_LITERAL_BACKSLASH)
        {
            pattern
        } else {
            owned_literal = normalize_parameter_pattern_backslashes(pattern);
            owned_literal.as_str()
        };
        if !nocase && !value.contains(literal) {
            return value.to_string();
        }
        return replace_with_amp(value, literal, replacement, global, nocase, expand_amp);
    }

    // Single-`*` glob fast path (`pre*suf`, `pre*`, `*suf`) when case-sensitive,
    // gate-clean, and free of `?`/`[`/`\`/extglob: greedy leftmost-start /
    // rightmost-end match runs in O(n) with zero `Vec`/`HashSet` allocations.
    if !nocase
        && pattern_pair_gates_clean(pattern, value)
        && !(extglob && pattern_uses_extglob_syntax(pattern))
        && !pattern.bytes().any(|b| matches!(b, b'?' | b'[' | b'\\'))
    {
        match pattern.split_once('*') {
            Some((pre, suf)) if !suf.contains('*') && !(pre.is_empty() && suf.is_empty()) => {
                let matched_span = if pre.is_empty() {
                    value.rfind(suf).map(|pos| (0usize, pos + suf.len()))
                } else if let Some(start) = value.find(pre) {
                    if suf.is_empty() {
                        Some((start, value.len()))
                    } else {
                        let tail_start = start + pre.len();
                        value[tail_start..]
                            .rfind(suf)
                            .map(|rel| (start, tail_start + rel + suf.len()))
                    }
                } else {
                    None
                };
                return match matched_span {
                    None => value.to_string(),
                    Some((start, end)) => {
                        let rep = amp(&value[start..end]);
                        let mut out =
                            String::with_capacity(value.len() - (end - start) + rep.len());
                        out.push_str(&value[..start]);
                        out.push_str(&rep);
                        out.push_str(&value[end..]);
                        out
                    }
                };
            }
            _ => {}
        }
    }

    // A quoted backslash in a replacement pattern is a literal character,
    // not a glob escape. The pattern matcher (case_pattern_atom_matches)
    // already handles \x18 as a literal backslash, so preserve it instead
    // of converting to a real `\` which would be treated as a glob escape.
    // Convert \x14 (another internal backslash marker) to \x18 so the
    // matcher handles it uniformly.
    let pattern = pattern.replace(
        crate::executor::markers::DATA_BACKSLASH,
        crate::executor::markers::PATTERN_LITERAL_BACKSLASH_STR,
    );
    let pattern = pattern.as_str();
    // Candidate boundaries are MATCH units, not chars: a raw-byte marker
    // pair (U+E000 + payload) or a literal-char escape pair (U+E400 +
    // char) is one unit — the bound below counts pattern atoms in units,
    // so a boundary inside a pair would strand a lone marker half and,
    // worse, the pair itself (two chars) would never be tried as one
    // unit (rubash#3546: a carrier byte in [...] never matched because
    // bound 1 pruned the two-char pair slice). The `${v#pat}` /
    // `${v%pat}` removal walks already exclude these split points
    // (marker_pair_split_points, rubash#1261); the replace finders must
    // do the same, or the bound prune is unsound.
    let split_points = marker_pair_split_points(value);
    let indices: Vec<usize> = value
        .char_indices()
        .map(|(index, _)| index)
        .chain(std::iter::once(value.len()))
        .filter(|index| !split_points.contains(index))
        .collect();
    let mut output = String::new();
    let mut cursor = 0;

    // GNU pat_subst (subst.c:9238+): the scan runs over positions
    // [0, len) — a zero-length match at the very end does NOT earn a
    // replacement (`${w//*(a)/Q}` on `abac` is `QQbQQc`, no trailing Q);
    // the empty-VALUE case was handled above.
    while cursor < value.len() {
        let Some((start, end)) =
            find_parameter_pattern_match(value, pattern, cursor, &indices, nocase, extglob)
        else {
            output.push_str(&value[cursor..]);
            return output;
        };

        output.push_str(&value[cursor..start]);
        output.push_str(&amp(&value[start..end]));
        if end == start {
            // GNU pat_subst:9286-9304: on a zero-length match copy one
            // character so the scan advances past it. One character
            // here is one MATCH UNIT, not one char: a raw-byte marker
            // pair (U+E000 + payload) or a literal-char escape pair
            // (U+E400 + char) is a single unit, so copying one char
            // would copy only the pair's first half and strand the
            // cursor inside the pair — the scan then finds a phantom
            // zero-length match at the end position, and a value
            // ending in a pair gains one spurious trailing replacement
            // (rubash#3921). `indices` already holds the unit
            // boundaries (the #3920 finder table); advance to the
            // next one. A zero-length match at value.len() has no
            // next boundary, so there is nothing left to copy.
            match indices.iter().find(|index| **index > end) {
                Some(next) => {
                    output.push_str(&value[end..*next]);
                    cursor = *next;
                }
                None => return output,
            }
        } else {
            cursor = end;
        }

        if !global {
            output.push_str(&value[cursor..]);
            return output;
        }
    }

    output
}

/// Case sensitivity wrapper for pattern-substitution matching. GNU applies
/// FNMATCH_IGNCASE in match_upattern (subst.c:5382) whenever nocasematch is
/// set, making ${var/pat/rep} case-insensitive (bash 4.3+; new-exp8.sub).
fn parameter_pattern_match(pattern: &str, word: &str, nocase: bool, extglob: bool) -> bool {
    if extglob && pattern_uses_extglob_syntax(pattern) {
        if nocase {
            return super::conditional::extglob_case_pattern_matches_nocase(pattern, word);
        }
        return super::conditional::extglob_case_pattern_matches(pattern, word);
    }
    if nocase {
        case_pattern_matches_nocase(pattern, word)
    } else {
        case_pattern_matches(pattern, word)
    }
}

/// Prechecked twin of [`parameter_pattern_match`] for the finders below:
/// the caller has evaluated both byte gates once for the whole
/// (pattern, value) pair and they do not fire, and every candidate is a
/// char-boundary slice of that same value, so the per-candidate gate
/// re-evaluation inside the case matchers could only repeat the same
/// negative verdict at O(candidate length) per boundary — on a
/// multi-thousand-char value with an anchored pattern (`${v/#seg/…}`,
/// `${v/%gz/…}`) that re-scan was the dominant cost of the expansion.
fn parameter_pattern_match_prechecked(
    pattern: &str,
    word: &str,
    nocase: bool,
    extglob: bool,
) -> bool {
    if extglob && pattern_uses_extglob_syntax(pattern) {
        if nocase {
            return super::conditional::extglob_case_pattern_matches_nocase(pattern, word);
        }
        return super::conditional::extglob_case_pattern_matches(pattern, word);
    }
    super::conditional::pattern::case_pattern_matches_prechecked(pattern, word, nocase)
}

/// One-time gate verdict for a (pattern, value) pair whose char-boundary
/// slices are about to be matched one by one: both byte gates are
/// containment predicates, so a gate-clean pair stays clean for every
/// slice (see case_pattern_matches_prechecked).
fn pattern_pair_gates_clean(pattern: &str, value: &str) -> bool {
    !super::conditional::pattern::sides_need_byte_char_matching(pattern, value)
        && !super::conditional::pattern::sides_need_byte_locale_units(pattern, value)
}

fn normalize_parameter_pattern_backslashes(pattern: &str) -> String {
    // The passes rewrite the internal backslash markers only; a pattern
    // carrying none of them is already normalized, so skip the allocating
    // replace passes (rubash#608).
    if !pattern.contains(crate::executor::markers::DATA_BACKSLASH)
        && !pattern.contains(crate::executor::markers::PATTERN_LITERAL_BACKSLASH)
    {
        return pattern.to_string();
    }
    // Each marker denotes ONE literal backslash: the pattern decoder
    // already consumed the source-level escape pair (`\\` in the source
    // becomes a single marker), so the conversion to real backslash text
    // for the plain-string search is strictly one-for-one. Two adjacent
    // markers are two literal backslashes (source `\\\\`), NOT an escape
    // pair — collapsing them halved the pattern, so `${x//\\\\/@}` on
    // `a\\b\c` replaced every single backslash instead of each pair
    // (rubash#3963; GNU pat_subst matches the pair).
    pattern.replace(
        [
            crate::executor::markers::DATA_BACKSLASH,
            crate::executor::markers::PATTERN_LITERAL_BACKSLASH,
        ],
        "\\",
    )
}

pub(in crate::executor) fn replace_parameter_prefix(
    value: &str,
    pattern: &str,
    amp: &dyn Fn(&str) -> String,
    nocase: bool,
    extglob: bool,
) -> String {
    let Some(end) = find_parameter_prefix_match(value, pattern, nocase, extglob) else {
        return value.to_string();
    };
    format!("{}{}", amp(&value[..end]), &value[end..])
}

pub(in crate::executor) fn replace_parameter_suffix(
    value: &str,
    pattern: &str,
    amp: &dyn Fn(&str) -> String,
    nocase: bool,
    extglob: bool,
) -> String {
    let Some(start) = find_parameter_suffix_match(value, pattern, nocase, extglob) else {
        return value.to_string();
    };
    format!("{}{}", &value[..start], amp(&value[start..]))
}

pub(super) fn pattern_contains_glob(pattern: &str) -> bool {
    // GNU pat_subst (subst.c:9238) routes EVERY pattern through
    // match_pattern/match_upattern — there is no literal fast path. The
    // literal shortcut here is admitted only for patterns that cannot
    // carry operator meaning: the basic glob set plus the ksh extglob
    // operator groups (`@(`, `!(`, `+(`, `*(`, `?(` — FNM_EXTMATCH when
    // the extglob option is on, literal characters otherwise, which the
    // compiled matcher also answers correctly with extglob off). Without
    // the extglob shapes `${v/@(abc)/X}` took the literal path and never
    // substituted (rubash#349).
    pattern
        .chars()
        .any(|ch| matches!(ch, '*' | '?' | '[' | '\\'))
        || pattern_uses_extglob_syntax(pattern)
}

pub(in crate::executor) fn find_parameter_prefix_match(
    value: &str,
    pattern: &str,
    nocase: bool,
    extglob: bool,
) -> Option<usize> {
    if pattern.is_empty() {
        return Some(0);
    }

    let prechecked = pattern_pair_gates_clean(pattern, value);
    if prechecked && !pattern_contains_glob(pattern) {
        if !nocase {
            return value.starts_with(pattern).then_some(pattern.len());
        }
        if value.is_ascii() && pattern.is_ascii() {
            return (value.len() >= pattern.len()
                && value.as_bytes()[..pattern.len()].eq_ignore_ascii_case(pattern.as_bytes()))
            .then_some(pattern.len());
        }
    }
    let candidate_matches = |word: &str| {
        if prechecked {
            parameter_pattern_match_prechecked(pattern, word, nocase, extglob)
        } else {
            parameter_pattern_match(pattern, word, nocase, extglob)
        }
    };
    // A star-free pattern matches at most pattern_match_length_bound
    // MATCH UNITS (the invariant find_parameter_pattern_match
    // documents), so candidate ends past that unit distance cannot
    // match and are not tested; extglob groups change the match width,
    // so the prune is disabled for extglob patterns, exactly as in the
    // scanning finder. The walk below counts positions in `indices`,
    // so `indices` must hold unit boundaries only — a raw-byte marker
    // pair is one unit spanning two chars (rubash#3546, same split
    // exclusion as the removal walks).
    let bound = if extglob && pattern_uses_extglob_syntax(pattern) {
        None
    } else {
        pattern_match_length_bound(pattern)
    };
    let split_points = marker_pair_split_points(value);
    let indices: Vec<usize> = value
        .char_indices()
        .map(|(index, _)| index)
        .chain(std::iter::once(value.len()))
        .filter(|index| !split_points.contains(index))
        .collect();
    indices
        .iter()
        .enumerate()
        .rev()
        .filter(|(pos, _)| bound.is_none_or(|bound| *pos <= bound))
        .find(|(_, end)| candidate_matches(&value[..**end]))
        .map(|(_, end)| *end)
}

pub(in crate::executor) fn find_parameter_suffix_match(
    value: &str,
    pattern: &str,
    nocase: bool,
    extglob: bool,
) -> Option<usize> {
    if pattern.is_empty() {
        return Some(value.len());
    }

    let prechecked = pattern_pair_gates_clean(pattern, value);
    if prechecked && !pattern_contains_glob(pattern) {
        if !nocase {
            return value
                .ends_with(pattern)
                .then_some(value.len() - pattern.len());
        }
        if value.is_ascii() && pattern.is_ascii() {
            return (value.len() >= pattern.len()
                && value.as_bytes()[value.len() - pattern.len()..]
                    .eq_ignore_ascii_case(pattern.as_bytes()))
            .then_some(value.len() - pattern.len());
        }
    }
    let candidate_matches = |word: &str| {
        if prechecked {
            parameter_pattern_match_prechecked(pattern, word, nocase, extglob)
        } else {
            parameter_pattern_match(pattern, word, nocase, extglob)
        }
    };
    // Bound prune, twin of find_parameter_prefix_match: a star-free
    // pattern matches at most pattern_match_length_bound match units,
    // so candidate starts whose suffix is longer than the bound cannot
    // match; disabled for extglob patterns. `indices` holds unit
    // boundaries only (rubash#3546, same split exclusion as the
    // removal walks), so `total - pos` counts units.
    let bound = if extglob && pattern_uses_extglob_syntax(pattern) {
        None
    } else {
        pattern_match_length_bound(pattern)
    };
    let split_points = marker_pair_split_points(value);
    let indices: Vec<usize> = value
        .char_indices()
        .map(|(index, _)| index)
        .chain(std::iter::once(value.len()))
        .filter(|index| !split_points.contains(index))
        .collect();
    let total = indices.len() - 1;
    indices
        .iter()
        .enumerate()
        .filter(|(pos, _)| bound.is_none_or(|bound| total - *pos <= bound))
        .find(|(_, start)| candidate_matches(&value[**start..]))
        .map(|(_, start)| *start)
}

pub(in crate::executor) fn find_parameter_pattern_match(
    value: &str,
    pattern: &str,
    cursor: usize,
    indices: &[usize],
    nocase: bool,
    extglob: bool,
) -> Option<(usize, usize)> {
    let start_index = indices.iter().position(|index| *index >= cursor)?;

    // The byte gates are evaluated once for the whole (pattern, value)
    // pair; every candidate below is a char-boundary slice of the value,
    // so the verdict cannot change per candidate (see
    // case_pattern_matches_prechecked).
    let prechecked = pattern_pair_gates_clean(pattern, value);
    let candidate_matches = |word: &str| {
        if prechecked {
            parameter_pattern_match_prechecked(pattern, word, nocase, extglob)
        } else {
            parameter_pattern_match(pattern, word, nocase, extglob)
        }
    };

    // GNU strmatch scans per position with the pattern itself, so a
    // bracket-class pattern over a long value stays linear. The descending
    // longest-first end scan here tries O(n) *failing* candidate ends per
    // start position, which is O(n^3) on new-exp8.sub's ~13k-char value
    // (deletion with pat3=[[:alnum:]_] costs ~1e9 char comparisons in the
    // debug build -> multi-minute hang where GNU finishes instantly).
    // Restrict the candidate ends with two pattern-shape facts, both of
    // which preserve exact leftmost-longest match semantics:
    //   1. A pattern without a star can match at most BOUND match units
    //      (one per ? / bracket / escaped / literal atom), so ends beyond
    //      start + BOUND units are pruned (`indices` holds unit
    //      boundaries only — rubash#3546 — so the index delta from
    //      `start` counts units, not chars).
    //   2. With a star, the match must still END with the literal text
    //      after the last star (when that tail is wildcard-free), so only
    //      byte offsets directly following an occurrence of the tail can
    //      be match ends. A tail that never occurs in the value means no
    //      match can exist anywhere.
    // The bound/tail prunes assume glob-shape atoms; extglob groups change
    // both the match width and what follows the last `*` (which may be a
    // group operator), so disable them for extglob patterns.
    let extglob_pattern = extglob && pattern_uses_extglob_syntax(pattern);
    let bound = if extglob_pattern {
        None
    } else {
        pattern_match_length_bound(pattern)
    };
    // The literal-tail prune uses case-sensitive substring matching, so skip
    // it when `nocasematch` is enabled (rubash#4857).
    let tail_ends = if extglob_pattern || nocase {
        None
    } else {
        pattern_literal_tail_ends(pattern, value)
    };
    // GNU sm_loop.c:121-135: a pattern whose last char is an unquoted `\`
    // can only match a `\` that is the LAST character of the whole string
    // (`p == pe && sc == '\\' && n+1 == se`). The per-substring matcher sees
    // each candidate end as its own `se`, so a lone trailing `\` must also
    // restrict candidates to those ending at value's end.
    let ends_at_value_end = !extglob_pattern && pattern_ends_with_lone_backslash(pattern);

    for (start_pos, start) in indices[start_index..].iter().enumerate() {
        // Candidate ends include `start` itself: a pattern that can match
        // the empty string (`*(...)`, `?(...)`, `*`) matches zero-length
        // at this position, and GNU pat_subst replaces that empty match
        // (subst.c:9238 match loop; rubash#1091). It is tried first so
        // the ascending scan still ends with the LONGEST match.
        let ends = &indices[start_index + start_pos..];
        let mut best: Option<usize> = None;
        for (end_rel, end) in ends.iter().enumerate() {
            if let Some(bound) = bound {
                if end_rel > bound {
                    break;
                }
            }
            if let Some(allowed) = &tail_ends {
                if !allowed.contains(end) {
                    continue;
                }
            }
            if ends_at_value_end && *end != value.len() {
                continue;
            }
            if candidate_matches(&value[*start..*end]) {
                best = Some(*end);
            }
        }
        if let Some(end) = best {
            return Some((*start, end));
        }
    }

    None
}

/// True when `pattern` ends with an unescaped `\` — an odd-length trailing
/// run of raw backslashes. CTLESC-quoted or PATTERN_LITERAL_BACKSLASH chars
/// are already-marked literals and never count.
fn pattern_ends_with_lone_backslash(pattern: &str) -> bool {
    let mut count = 0usize;
    for ch in pattern.chars().rev() {
        if ch == '\\' {
            count += 1;
        } else {
            break;
        }
    }
    count % 2 == 1
}

/// Maximum number of match units a pattern without a star can match, or
/// `None` when the pattern contains a star (unbounded). One unit is one
/// matcher atom: a bracket expression, `?`, an escaped character or a
/// literal — and on the value side a raw-byte marker pair counts once
/// (rubash#3546), so callers must compare this bound against
/// unit-boundary walks, never raw char positions.
fn pattern_match_length_bound(pattern: &str) -> Option<usize> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut bound = 0usize;
    let mut index = 0;
    while index < chars.len() {
        match chars[index] {
            '*' => return None,
            '?' => {
                bound += 1;
                index += 1;
            }
            '[' => {
                let mut close = index + 1;
                if close < chars.len() && (chars[close] == '!' || chars[close] == '^') {
                    close += 1;
                }
                if close < chars.len() && chars[close] == ']' {
                    close += 1;
                }
                while close < chars.len() && chars[close] != ']' {
                    close += 1;
                }
                bound += 1;
                index = if close < chars.len() {
                    close + 1
                } else {
                    index + 1
                };
            }
            '\\' => {
                bound += 1;
                index += 2;
            }
            _ => {
                bound += 1;
                index += 1;
            }
        }
    }
    Some(bound)
}

/// Byte offsets `end` where the value up to `end` ends with the pattern's
/// literal tail (the wildcard-free text after the last star), or `None`
/// when the pattern has no usable literal tail. An empty set means the
/// tail never occurs in the value, so no match exists at all.
fn pattern_literal_tail_ends(
    pattern: &str,
    value: &str,
) -> Option<std::collections::HashSet<usize>> {
    let tail = pattern.rsplit_once('*')?.1;
    if tail.is_empty()
        || tail
            .chars()
            .any(|ch| matches!(ch, '?' | '*' | '[' | ']' | '\\'))
    {
        return None;
    }
    let tail = normalize_parameter_pattern_backslashes(tail);
    if tail.is_empty() {
        return None;
    }
    let mut ends = std::collections::HashSet::new();
    let mut search = 0usize;
    while let Some(found) = value.get(search..).and_then(|s| s.find(&tail)) {
        let match_start = search + found;
        let end = match_start + tail.len();
        ends.insert(end);
        let step = value
            .get(match_start..)
            .and_then(|s| s.chars().next())
            .map_or(1, char::len_utf8);
        search = match_start + step;
    }
    Some(ends)
}

#[derive(Clone, Copy)]
enum BracketFilterItem {
    Char(char),
    Range(char, char),
}

fn parse_negated_bracket_filter(pattern: &str) -> Option<Vec<BracketFilterItem>> {
    let inner = pattern
        .strip_prefix("[^")
        .or_else(|| pattern.strip_prefix("[!"))?
        .strip_suffix(']')?;
    if inner.is_empty() {
        return None;
    }

    let chars = inner.chars().collect::<Vec<_>>();
    let mut items = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if index + 2 < chars.len() && chars[index + 1] == '-' {
            items.push(BracketFilterItem::Range(chars[index], chars[index + 2]));
            index += 3;
        } else {
            items.push(BracketFilterItem::Char(chars[index]));
            index += 1;
        }
    }
    Some(items)
}

fn bracket_filter_matches(items: &[BracketFilterItem], ch: char, nocase: bool) -> bool {
    items.iter().any(|item| match *item {
        BracketFilterItem::Char(value) => {
            if nocase {
                value.to_lowercase().eq(ch.to_lowercase())
            } else {
                value == ch
            }
        }
        BracketFilterItem::Range(start, end) => start <= ch && ch <= end,
    })
}

mod transform_and_quote;
pub(in crate::executor) use transform_and_quote::{
    apply_parameter_transform, format_key_value_transform_part, invalid_at_transform_base,
    parse_parameter_transform, shell_reusable_quote, shell_single_quote_assignment_value,
    ParameterTransform,
};
use transform_and_quote::{expand_replacement_amp, replace_with_amp, shouldexp_replacement};

#[cfg(test)]
mod param_subst_miss_fastpath_tests {
    use super::replace_parameter_pattern;

    #[test]
    fn literal_and_anchored_misses_and_hits_match_gnu() {
        assert_eq!(
            replace_parameter_pattern("hello world", "zzz", "yyy", false, false, true, false),
            "hello world"
        );
        assert_eq!(
            replace_parameter_pattern("hello world", "zzz", "yyy", true, false, true, false),
            "hello world"
        );
        assert_eq!(
            replace_parameter_pattern("hello world", "#zzz", "yyy", false, false, true, false),
            "hello world"
        );
        assert_eq!(
            replace_parameter_pattern("hello world", "%zzz", "yyy", false, false, true, false),
            "hello world"
        );
        assert_eq!(
            replace_parameter_pattern("hello world", "#hello", "HI", false, false, true, false),
            "HI world"
        );
        assert_eq!(
            replace_parameter_pattern("hello world", "%world", "EARTH", false, false, true, false),
            "hello EARTH"
        );
        assert_eq!(
            replace_parameter_pattern("hello world", "#HELLO", "HI", false, true, true, false),
            "HI world"
        );
        assert_eq!(
            replace_parameter_pattern("hello world", "%WORLD", "EARTH", false, true, true, false),
            "hello EARTH"
        );
    }

    #[test]
    fn single_star_glob_handles_misses_and_greedy_hits() {
        assert_eq!(
            replace_parameter_pattern("hello world", "z*z", "X", false, false, true, false),
            "hello world"
        );
        assert_eq!(
            replace_parameter_pattern("a1b2a3b4", "a*b", "X", false, false, true, false),
            "X4"
        );
        assert_eq!(
            replace_parameter_pattern("a1b2a3b4", "a*b", "X", true, false, true, false),
            "X4"
        );
        assert_eq!(
            replace_parameter_pattern("1b2b3", "*b", "X", false, false, true, false),
            "X3"
        );
        assert_eq!(
            replace_parameter_pattern("hello", "l*", "X", false, false, true, false),
            "heX"
        );
        assert_eq!(
            replace_parameter_pattern("a", "a*a", "X", false, false, true, false),
            "a"
        );
        assert_eq!(
            replace_parameter_pattern("a1b2b", "a*b", "[&]", false, false, true, false),
            "[a1b2b]"
        );
    }
}
