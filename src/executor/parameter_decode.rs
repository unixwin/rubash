use super::*;

pub(in crate::executor) fn normalize_single_element_array_assignment(
    value: &str,
) -> Option<String> {
    let inner = value.strip_prefix('(')?.strip_suffix(')')?;
    Some(format!("({})", strip_matching_quotes(inner.trim())))
}

pub(in crate::executor) fn strip_matching_quotes(value: &str) -> &str {
    if value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')))
    {
        &value[1..value.len() - 1]
    } else {
        value
    }
}

pub(in crate::executor) fn strip_wrapping_subshell_group(source: &str) -> Option<&str> {
    let inner = source.strip_prefix('(')?.strip_suffix(')')?;
    let mut depth = 0usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    for (index, ch) in source.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && !single {
            escaped = true;
            continue;
        }
        match ch {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '(' if !single && !double => depth += 1,
            ')' if !single && !double => {
                depth = depth.checked_sub(1)?;
                if depth == 0 && index + ch.len_utf8() != source.len() {
                    return None;
                }
            }
            _ => {}
        }
    }
    (depth == 0).then_some(inner.trim())
}

#[derive(Clone, Copy)]
pub(in crate::executor) enum MatchLength {
    Shortest,
    Longest,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::executor) enum PatternRemoval {
    ShortestPrefix,
    LongestPrefix,
    ShortestSuffix,
    LongestSuffix,
}

pub(in crate::executor) fn parse_indirect_pattern_removal(
    name: &str,
) -> Option<(&str, &str, PatternRemoval)> {
    for (operator, operation) in [
        ("##", PatternRemoval::LongestPrefix),
        ("%%", PatternRemoval::LongestSuffix),
        ("#", PatternRemoval::ShortestPrefix),
        ("%", PatternRemoval::ShortestSuffix),
    ] {
        if let Some((left, pattern)) = name.split_once(operator) {
            // A `/` in the left operand means this is actually a
            // `${var/pat/repl}` pattern substitution whose pattern begins
            // with the `#`/`%` anchor (GNU subst.c pat_subst reads `#`/`%`
            // after `/` as the match-anchor, not a removal operator):
            // `${a[@]/#/x}` prepends `x`, it does not remove a prefix.
            if !left.is_empty() && !left.contains('/') {
                return Some((left, pattern, operation));
            }
        }
    }
    None
}

/// Byte offsets that fall between the two halves of a marker pair:
/// a raw-byte marker (U+E000 + payload U+E001..=U+E100, or U+E000 +
/// U+E000 for a literal sentinel) or a literal-char escape (U+E400 +
/// any char). Both encodings are single units — the pattern matcher
/// flattens each pair to one byte/char — so a removal boundary inside
/// a pair would strand a lone marker char in the result (rubash#1261:
/// `${v#?}` on a lone 0xFF byte left U+E100 behind instead of
/// stripping to empty). Mirrors the greedy pairing of
/// shell_text_to_raw_bytes.
pub(in crate::executor) fn marker_pair_split_points(value: &str) -> Vec<usize> {
    let has_raw = char::from_u32(crate::executor::markers::RAW_BYTE_MARKER_ESCAPE)
        .is_some_and(|sentinel| value.contains(sentinel));
    if !has_raw && !value.contains(crate::executor::markers::LITERAL_CHAR_ESCAPE) {
        return Vec::new();
    }
    let mut points = Vec::new();
    let mut chars = value.char_indices().peekable();
    while let Some((_, ch)) = chars.next() {
        let is_escape_lead =
            (ch as u32) == crate::executor::substitution_metadata::RAW_BYTE_MARKER_ESCAPE;
        let is_literal_lead = ch == crate::executor::markers::LITERAL_CHAR_ESCAPE;
        if !is_escape_lead && !is_literal_lead {
            continue;
        }
        let Some(&(next_index, next)) = chars.peek() else {
            break;
        };
        let paired = is_literal_lead
            || (next as u32) == crate::executor::substitution_metadata::RAW_BYTE_MARKER_ESCAPE
            || (crate::executor::substitution_metadata::RAW_BYTE_MARKER_FIRST
                ..=crate::executor::substitution_metadata::RAW_BYTE_MARKER_LAST)
                .contains(&(next as u32));
        if paired {
            points.push(next_index);
            chars.next();
        }
    }
    points
}

/// True when `value` contains no PUA marker bytes (`0xEE`) or `CTLESC` (`0x11`),
/// so every char (in UTF-8 mode) or every raw byte (in byte-locale mode) maps
/// 1-to-1 to a single match unit without multi-char marker collapsing.
fn str_is_direct_word_units(value: &str) -> bool {
    !value
        .bytes()
        .any(|b| b == 0xEE || b == crate::executor::markers::CTLESC as u8)
}

/// Normalize a pattern literal unit to the same representation used by staged
/// word units (`BYTE_CHAR_BASE + 0x20..=0x7F` folds to its ASCII char so
/// `PATTERN_LITERAL_BACKSLASH` -> `\u{E15C}` matches `'\\'` with `==`).
#[inline]
fn normalize_literal_unit(ch: char) -> char {
    let code = ch as u32;
    let base = super::conditional::pattern::BYTE_CHAR_BASE;
    if (base + 0x20..=base + 0x7F).contains(&code) {
        char::from_u32(code - base).unwrap_or(ch)
    } else {
        ch
    }
}

/// Classify a staged pattern into an ordered sequence of atoms so leading/trailing
/// wildcard `*` checks never mistake escaped `\*` or `CTLESC *` for a wildcard.
enum PatternAtom {
    Star,
    Literal(char),
    SingleAtom { start: usize, end: usize },
}

fn classify_staged_pattern_atoms(pat: &[char]) -> Option<Vec<PatternAtom>> {
    let mut atoms = Vec::with_capacity(pat.len());
    let mut i = 0;
    while i < pat.len() {
        match pat[i] {
            '*' => {
                atoms.push(PatternAtom::Star);
                i += 1;
            }
            crate::executor::markers::PATTERN_LITERAL_BACKSLASH => {
                atoms.push(PatternAtom::Literal('\\'));
                i += 1;
            }
            crate::executor::markers::CTLESC if i + 1 < pat.len() => {
                atoms.push(PatternAtom::Literal(normalize_literal_unit(pat[i + 1])));
                i += 2;
            }
            '\\' if i + 1 < pat.len() => {
                atoms.push(PatternAtom::Literal(normalize_literal_unit(pat[i + 1])));
                i += 2;
            }
            // Trailing unescaped `\` depends on `is_last_word_char`; leave to
            // the general matcher.
            '\\' => return None,
            '?' => {
                atoms.push(PatternAtom::SingleAtom {
                    start: i,
                    end: i + 1,
                });
                i += 1;
            }
            '[' => {
                // Fast paths only use a SingleAtom in `*<SingleAtom>` or
                // `<SingleAtom>*`; if any non-Star atom preceded `[`, no atom
                // fast path can apply, so skip bracket parsing entirely.
                if atoms.iter().any(|a| !matches!(a, PatternAtom::Star)) {
                    return None;
                }
                let (_, next) = super::conditional::pattern::case_pattern_atom_matches(
                    pat, i, 'a', false, false,
                );
                if next == i + 1 {
                    // Unclosed `[` cannot close anywhere in the remainder of
                    // `pat`; bail out so adversarial inputs with many unclosed
                    // `[` do not rescan the tail quadratically.
                    return None;
                }
                atoms.push(PatternAtom::SingleAtom {
                    start: i,
                    end: next,
                });
                i = next;
            }
            ch => {
                atoms.push(PatternAtom::Literal(normalize_literal_unit(ch)));
                i += 1;
            }
        }
    }
    Some(atoms)
}

fn atoms_to_literal(atoms: &[PatternAtom]) -> Option<Vec<char>> {
    let mut out = Vec::with_capacity(atoms.len());
    for atom in atoms {
        match *atom {
            PatternAtom::Literal(ch) => out.push(ch),
            _ => return None,
        }
    }
    Some(out)
}

/// rubash#4649: find the winning prefix-removal unit boundary on already-staged
/// `(pat, val)` unit slices, using O(n) scans for literal, `*<lit>`, and
/// `*<single-atom>` patterns, and a zero-allocation hoisted matcher otherwise.
fn find_prefix_removal_unit_end(pat: &[char], val: &[char], length: MatchLength) -> Option<usize> {
    if let Some(atoms) = classify_staged_pattern_atoms(pat) {
        if let Some(lit) = atoms_to_literal(&atoms) {
            return val.starts_with(&lit).then_some(lit.len());
        }
        if matches!(atoms.first(), Some(PatternAtom::Star)) {
            let first_non_star = atoms
                .iter()
                .position(|a| !matches!(a, PatternAtom::Star))
                .unwrap_or(atoms.len());
            let tail = &atoms[first_non_star..];
            if let Some(lit) = atoms_to_literal(tail) {
                if lit.is_empty() {
                    return Some(match length {
                        MatchLength::Shortest => 0,
                        MatchLength::Longest => val.len(),
                    });
                }
                if lit.len() > val.len() {
                    return None;
                }
                let max_start = val.len() - lit.len();
                let pos = match length {
                    MatchLength::Shortest => {
                        (0..=max_start).find(|&i| val[i..i + lit.len()] == lit[..])
                    }
                    MatchLength::Longest => (0..=max_start)
                        .rev()
                        .find(|&i| val[i..i + lit.len()] == lit[..]),
                };
                return pos.map(|i| i + lit.len());
            }
            if let [PatternAtom::SingleAtom { start, end }] = tail {
                let atom_pat = &pat[*start..*end];
                let pos = match length {
                    MatchLength::Shortest => (0..val.len()).find(|&i| {
                        super::conditional::pattern::case_pattern_atom_matches(
                            atom_pat, 0, val[i], true, false,
                        )
                        .0
                    }),
                    MatchLength::Longest => (0..val.len()).rev().find(|&i| {
                        super::conditional::pattern::case_pattern_atom_matches(
                            atom_pat, 0, val[i], true, false,
                        )
                        .0
                    }),
                };
                return pos.map(|i| i + 1);
            }
        }
    }
    match length {
        MatchLength::Shortest => (0..=val.len()).find(|&end| {
            super::conditional::pattern::case_pattern_matches_at_with_case(
                pat,
                0,
                &val[..end],
                0,
                false,
            )
        }),
        MatchLength::Longest => (0..=val.len()).rev().find(|&end| {
            super::conditional::pattern::case_pattern_matches_at_with_case(
                pat,
                0,
                &val[..end],
                0,
                false,
            )
        }),
    }
}

/// rubash#4649: suffix twin of [`find_prefix_removal_unit_end`].
fn find_suffix_removal_unit_start(
    pat: &[char],
    val: &[char],
    length: MatchLength,
) -> Option<usize> {
    if let Some(atoms) = classify_staged_pattern_atoms(pat) {
        if let Some(lit) = atoms_to_literal(&atoms) {
            return val.ends_with(&lit).then(|| val.len() - lit.len());
        }
        if matches!(atoms.last(), Some(PatternAtom::Star)) {
            let last_non_star = atoms
                .iter()
                .rposition(|a| !matches!(a, PatternAtom::Star))
                .map_or(0, |idx| idx + 1);
            let head = &atoms[..last_non_star];
            if let Some(lit) = atoms_to_literal(head) {
                if lit.is_empty() {
                    return Some(match length {
                        MatchLength::Shortest => val.len(),
                        MatchLength::Longest => 0,
                    });
                }
                if lit.len() > val.len() {
                    return None;
                }
                let max_start = val.len() - lit.len();
                return match length {
                    MatchLength::Shortest => (0..=max_start)
                        .rev()
                        .find(|&i| val[i..i + lit.len()] == lit[..]),
                    MatchLength::Longest => {
                        (0..=max_start).find(|&i| val[i..i + lit.len()] == lit[..])
                    }
                };
            }
            if let [PatternAtom::SingleAtom { start, end }] = head {
                let atom_pat = &pat[*start..*end];
                return match length {
                    MatchLength::Shortest => (0..val.len()).rev().find(|&i| {
                        super::conditional::pattern::case_pattern_atom_matches(
                            atom_pat,
                            0,
                            val[i],
                            i + 1 == val.len(),
                            false,
                        )
                        .0
                    }),
                    MatchLength::Longest => (0..val.len()).find(|&i| {
                        super::conditional::pattern::case_pattern_atom_matches(
                            atom_pat,
                            0,
                            val[i],
                            i + 1 == val.len(),
                            false,
                        )
                        .0
                    }),
                };
            }
        }
    }
    match length {
        MatchLength::Shortest => (0..=val.len()).rev().find(|&start| {
            super::conditional::pattern::case_pattern_matches_at_with_case(
                pat,
                0,
                &val[start..],
                0,
                false,
            )
        }),
        MatchLength::Longest => (0..=val.len()).find(|&start| {
            super::conditional::pattern::case_pattern_matches_at_with_case(
                pat,
                0,
                &val[start..],
                0,
                false,
            )
        }),
    }
}

/// Build direct 1-to-1 char units + byte-offset table for `value` when
/// `str_is_direct_word_units(value)` holds.
fn direct_char_units_and_offsets(value: &str, needs_byte_char: bool) -> (Vec<char>, Vec<usize>) {
    let base = super::conditional::pattern::BYTE_CHAR_BASE;
    let mut units = Vec::with_capacity(value.len());
    let mut offsets = Vec::with_capacity(value.len() + 1);
    for (byte_idx, ch) in value.char_indices() {
        offsets.push(byte_idx);
        if needs_byte_char && (ch as u32) < 0x20 {
            units.push(char::from_u32(base + ch as u32).unwrap_or(ch));
        } else {
            units.push(ch);
        }
    }
    offsets.push(value.len());
    (units, offsets)
}

pub(in crate::executor) fn remove_matching_prefix(
    value: &str,
    pattern: &str,
    length: MatchLength,
    extglob: bool,
) -> String {
    // rubash#1533: in a byte locale the candidate boundaries are byte
    // positions, not char boundaries — a match may end mid-character
    // (`${v#h?}` under LC_ALL=C leaves the trailing byte of é), so the
    // raw-byte walk owns the search whenever either side carries
    // non-ASCII text, exactly as it already does for marker spellings.
    if pattern_has_raw_byte_markers(pattern)
        || super::conditional::pattern::sides_need_byte_locale_units(pattern, value)
    {
        return remove_matching_prefix_bytes(value, pattern, length, extglob);
    }
    // Plain-literal pattern (rubash#608): string equality is the only
    // verdict removal_pattern_matches can return for this class (see
    // literal_pattern_equality in conditional/pattern.rs), so the
    // single candidate of exactly the pattern's byte length decides
    // both match lengths — the literal case of the matches-nowhere
    // short-circuit GNU documents for match_upattern (subst.c). The
    // byte-spelling gate is applied first, exactly as
    // removal_pattern_matches applies it ahead of the matcher; a
    // candidate end that would split a marker pair is rejected just
    // as the walk below rejects it, and a non-boundary byte length
    // cannot match (the walk only ever tests char boundaries).
    if super::conditional::pattern::pattern_is_plain_literal(pattern)
        && !super::conditional::pattern::sides_need_byte_char_matching(pattern, value)
    {
        let end = pattern.len();
        let matched = end <= value.len()
            && value.is_char_boundary(end)
            && !marker_pair_split_points(value).contains(&end)
            && &value[..end] == pattern;
        return if matched {
            value[end..].to_string()
        } else {
            value.to_string()
        };
    }
    // GNU subst.c:5124 remove_upattern tests prefix ends in order.
    // With exactly one leading star and a plain tail, the only possible
    // ends are right after an occurrence of that tail. rfind includes
    // overlapping occurrences, and an empty tail handles a bare star.
    let prechecked = removal_pair_gates_clean(pattern, value);
    if let Some(tail) = pattern.strip_prefix('*') {
        if prechecked
            && value.is_ascii()
            && super::conditional::pattern::pattern_is_plain_literal(tail)
        {
            let at = match length {
                MatchLength::Shortest => value.find(tail),
                MatchLength::Longest => value.rfind(tail),
            };
            return at.map_or(value, |i| &value[i + tail.len()..]).to_owned();
        }
    }
    // rubash#4649: hoist staging of `pattern` and `value` once outside the
    // boundary loop for non-extglob patterns whenever `value` has no marker
    // pairs (`0xEE` / `CTLESC`), unlocking O(n) scans for newlines, control
    // chars, bracket expressions, and non-ASCII text.
    if !(extglob && pattern_uses_extglob_syntax(pattern)) && str_is_direct_word_units(value) {
        let needs_byte_char = !prechecked;
        let pat_units = if needs_byte_char {
            super::conditional::pattern::stage_pattern_match_units(pattern, false)
        } else {
            pattern.chars().collect()
        };
        let (val_units, offsets) = direct_char_units_and_offsets(value, needs_byte_char);
        return match find_prefix_removal_unit_end(&pat_units, &val_units, length) {
            Some(unit_end) => value[offsets[unit_end]..].to_string(),
            None => value.to_string(),
        };
    }
    // Char boundaries plus the end offset, in one pass without staging a
    // Vec (rubash#281): the old `collect::<Vec<usize>>` + `Box<dyn
    // Iterator>` pair was two allocations per removal call, paid once per
    // candidate boundary in the loop below. CharIndices/Chain are
    // DoubleEndedIterators, so the Longest walk is the same reversed
    // order the collected Vec produced. Boundaries that would split a
    // marker pair are not candidates (marker_pair_split_points).
    let split_points = marker_pair_split_points(value);
    let candidate_matches = |word: &str| {
        if prechecked {
            removal_pattern_matches_prechecked(pattern, word, extglob)
        } else {
            removal_pattern_matches(pattern, word, extglob)
        }
    };
    let mut indices = value
        .char_indices()
        .map(|(index, _)| index)
        .chain(std::iter::once(value.len()))
        .filter(|index| !split_points.contains(index));
    let matched = match length {
        MatchLength::Shortest => indices
            .find(|&end| candidate_matches(&value[..end]))
            .map(|end| value[end..].to_string()),
        MatchLength::Longest => indices
            .rev()
            .find(|&end| candidate_matches(&value[..end]))
            .map(|end| value[end..].to_string()),
    };
    matched.unwrap_or_else(|| value.to_string())
}

pub(in crate::executor) fn remove_matching_suffix(
    value: &str,
    pattern: &str,
    length: MatchLength,
    extglob: bool,
) -> String {
    // rubash#1533: byte-locale candidates are byte positions (see
    // remove_matching_prefix).
    if pattern_has_raw_byte_markers(pattern)
        || super::conditional::pattern::sides_need_byte_locale_units(pattern, value)
    {
        return remove_matching_suffix_bytes(value, pattern, length, extglob);
    }
    // Plain-literal suffix (rubash#608): mirror of the prefix fast
    // path above — the only candidate is the suffix of exactly the
    // pattern's byte length, for both match lengths.
    if super::conditional::pattern::pattern_is_plain_literal(pattern)
        && !super::conditional::pattern::sides_need_byte_char_matching(pattern, value)
    {
        let matched = value.len() >= pattern.len() && {
            let start = value.len() - pattern.len();
            value.is_char_boundary(start)
                && !marker_pair_split_points(value).contains(&start)
                && &value[start..] == pattern
        };
        return if matched {
            value[..value.len() - pattern.len()].to_string()
        } else {
            value.to_string()
        };
    }
    // The suffix version searches starts in the opposite order. Keep the
    // general matcher for quoted operators, extglobs and byte spellings.
    let prechecked = removal_pair_gates_clean(pattern, value);
    if let Some(head) = pattern.strip_suffix('*') {
        if prechecked
            && value.is_ascii()
            && super::conditional::pattern::pattern_is_plain_literal(head)
        {
            let at = match length {
                MatchLength::Shortest => value.rfind(head),
                MatchLength::Longest => value.find(head),
            };
            return at.map_or(value, |i| &value[..i]).to_owned();
        }
    }
    // rubash#4649: hoist staging of `pattern` and `value` once outside the
    // boundary loop for non-extglob patterns whenever `value` has no marker
    // pairs (`0xEE` / `CTLESC`).
    if !(extglob && pattern_uses_extglob_syntax(pattern)) && str_is_direct_word_units(value) {
        let needs_byte_char = !prechecked;
        let pat_units = if needs_byte_char {
            super::conditional::pattern::stage_pattern_match_units(pattern, false)
        } else {
            pattern.chars().collect()
        };
        let (val_units, offsets) = direct_char_units_and_offsets(value, needs_byte_char);
        return match find_suffix_removal_unit_start(&pat_units, &val_units, length) {
            Some(unit_start) => value[..offsets[unit_start]].to_string(),
            None => value.to_string(),
        };
    }
    // Same allocation-free boundary walk as remove_matching_prefix above,
    // with the same marker-pair split exclusion (rubash#1261: the `%`
    // form stranded the U+E000 sentinel half).
    let split_points = marker_pair_split_points(value);
    let candidate_matches = |word: &str| {
        if prechecked {
            removal_pattern_matches_prechecked(pattern, word, extglob)
        } else {
            removal_pattern_matches(pattern, word, extglob)
        }
    };
    let mut indices = value
        .char_indices()
        .map(|(index, _)| index)
        .chain(std::iter::once(value.len()))
        .filter(|index| !split_points.contains(index));
    let matched = match length {
        MatchLength::Shortest => indices
            .rev()
            .find(|&start| candidate_matches(&value[start..]))
            .map(|start| value[..start].to_string()),
        MatchLength::Longest => indices
            .find(|&start| candidate_matches(&value[start..]))
            .map(|start| value[..start].to_string()),
    };
    matched.unwrap_or_else(|| value.to_string())
}

/// Check if the pattern contains raw-byte marker sentinels (U+E000).
fn pattern_has_raw_byte_markers(pattern: &str) -> bool {
    let raw = char::from_u32(crate::executor::substitution_metadata::RAW_BYTE_MARKER_ESCAPE);
    raw.is_some_and(|sentinel| pattern.contains(sentinel))
}

/// Byte-level prefix removal for patterns containing raw-byte markers or
/// byte-locale non-ASCII text.
/// GNU subst.c operates on bytes, so we iterate over byte positions, not
/// char boundaries (intl3.sub: ${euro##*$o202} removes bytes E2 82 from
/// the 3-byte UTF-8 Euro sign, leaving byte AC).
fn remove_matching_prefix_bytes(
    value: &str,
    pattern: &str,
    length: MatchLength,
    extglob: bool,
) -> String {
    let value_bytes = crate::executor::substitution_metadata::shell_text_to_raw_bytes(value);
    // rubash#4649: in a byte locale (e.g. LC_ALL=C) without PUA markers on the
    // value, every raw byte maps 1-to-1 to a staged byte-locale unit, avoiding
    // O(n^2) `bytes_to_shell_text` + `Vec<char>` rebuilds per boundary.
    if !crate::locale::is_utf8()
        && !(extglob && pattern_uses_extglob_syntax(pattern))
        && str_is_direct_word_units(value)
    {
        let pat_units = super::conditional::pattern::stage_pattern_match_units(pattern, true);
        let base = super::conditional::pattern::BYTE_CHAR_BASE;
        let val_units: Vec<char> = value_bytes
            .iter()
            .map(|&b| {
                if !(0x20..0x80).contains(&b) {
                    char::from_u32(base + u32::from(b)).unwrap_or(char::REPLACEMENT_CHARACTER)
                } else {
                    char::from(b)
                }
            })
            .collect();
        return match find_prefix_removal_unit_end(&pat_units, &val_units, length) {
            Some(end) => {
                crate::executor::substitution_metadata::bytes_to_shell_text(&value_bytes[end..])
            }
            None => value.to_string(),
        };
    }
    let iter: Box<dyn Iterator<Item = usize>> = match length {
        MatchLength::Shortest => Box::new(0..=value_bytes.len()),
        MatchLength::Longest => Box::new((0..=value_bytes.len()).rev()),
    };
    for end in iter {
        let prefix =
            crate::executor::substitution_metadata::bytes_to_shell_text(&value_bytes[..end]);
        if removal_pattern_matches(pattern, &prefix, extglob) {
            return crate::executor::substitution_metadata::bytes_to_shell_text(
                &value_bytes[end..],
            );
        }
    }
    value.to_string()
}

/// Byte-level suffix removal for patterns containing raw-byte markers or
/// byte-locale non-ASCII text.
fn remove_matching_suffix_bytes(
    value: &str,
    pattern: &str,
    length: MatchLength,
    extglob: bool,
) -> String {
    let value_bytes = crate::executor::substitution_metadata::shell_text_to_raw_bytes(value);
    if !crate::locale::is_utf8()
        && !(extglob && pattern_uses_extglob_syntax(pattern))
        && str_is_direct_word_units(value)
    {
        let pat_units = super::conditional::pattern::stage_pattern_match_units(pattern, true);
        let base = super::conditional::pattern::BYTE_CHAR_BASE;
        let val_units: Vec<char> = value_bytes
            .iter()
            .map(|&b| {
                if !(0x20..0x80).contains(&b) {
                    char::from_u32(base + u32::from(b)).unwrap_or(char::REPLACEMENT_CHARACTER)
                } else {
                    char::from(b)
                }
            })
            .collect();
        return match find_suffix_removal_unit_start(&pat_units, &val_units, length) {
            Some(start) => {
                crate::executor::substitution_metadata::bytes_to_shell_text(&value_bytes[..start])
            }
            None => value.to_string(),
        };
    }
    let iter: Box<dyn Iterator<Item = usize>> = match length {
        MatchLength::Shortest => Box::new((0..=value_bytes.len()).rev()),
        MatchLength::Longest => Box::new(0..=value_bytes.len()),
    };
    for start in iter {
        let suffix =
            crate::executor::substitution_metadata::bytes_to_shell_text(&value_bytes[start..]);
        if removal_pattern_matches(pattern, &suffix, extglob) {
            return crate::executor::substitution_metadata::bytes_to_shell_text(
                &value_bytes[..start],
            );
        }
    }
    value.to_string()
}

pub(in crate::executor) fn remove_parameter_pattern(
    value: &str,
    pattern: &str,
    operation: PatternRemoval,
    extglob: bool,
) -> String {
    match operation {
        PatternRemoval::ShortestPrefix => {
            remove_matching_prefix(value, pattern, MatchLength::Shortest, extglob)
        }
        PatternRemoval::LongestPrefix => {
            remove_matching_prefix(value, pattern, MatchLength::Longest, extglob)
        }
        PatternRemoval::ShortestSuffix => {
            remove_matching_suffix(value, pattern, MatchLength::Shortest, extglob)
        }
        PatternRemoval::LongestSuffix => {
            remove_matching_suffix(value, pattern, MatchLength::Longest, extglob)
        }
    }
}

/// True when the pattern contains an extglob operator `+(`/`*(`/`?(`/`@(`/
/// `!(` outside a backslash escape.
pub(in crate::executor) fn pattern_uses_extglob_syntax(pattern: &str) -> bool {
    let chars: Vec<char> = pattern.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        match chars[index] {
            '\\' => {
                index += 2;
                continue;
            }
            '+' | '*' | '?' | '@' | '!' if chars.get(index + 1) == Some(&'(') => {
                return true;
            }
            _ => {}
        }
        index += 1;
    }
    false
}

/// GNU subst.c matches removal patterns with FNM_EXTMATCH when extglob is
/// enabled (match_upattern); otherwise the pattern is an ordinary glob.
fn removal_pattern_matches(pattern: &str, word: &str, extglob: bool) -> bool {
    if extglob && pattern_uses_extglob_syntax(pattern) {
        super::conditional::extglob_case_pattern_matches(pattern, word)
    } else {
        case_pattern_matches(pattern, word)
    }
}

/// Prechecked twin of [`removal_pattern_matches`] for the removal walks:
/// the caller has evaluated both byte gates once for the whole
/// (pattern, value) pair and they do not fire, and every candidate the
/// walk tests is a char-boundary slice of that same value (the walk
/// itself excludes marker-pair split points), so the per-candidate gate
/// re-evaluation inside case_pattern_matches could only repeat the same
/// negative verdict at O(candidate length) per boundary. On a
/// multi-thousand-char value with the match at the far end of the scan
/// (`${v%%.*}`) that re-scan was the dominant cost of the expansion.
fn removal_pattern_matches_prechecked(pattern: &str, word: &str, extglob: bool) -> bool {
    if extglob && pattern_uses_extglob_syntax(pattern) {
        super::conditional::extglob_case_pattern_matches(pattern, word)
    } else {
        super::conditional::pattern::case_pattern_matches_prechecked(pattern, word, false)
    }
}

/// One-time gate verdict for a (pattern, value) pair in the char-boundary
/// removal walks: both byte gates are containment predicates, so a
/// gate-clean pair stays clean for every char-boundary slice of the
/// value (see case_pattern_matches_prechecked). The byte-locale gate is
/// already known negative on entry to the walks (it routes to the
/// raw-byte walks above); it is re-checked here so the helper stays
/// correct if the routing above it ever changes.
fn removal_pair_gates_clean(pattern: &str, value: &str) -> bool {
    !super::conditional::pattern::sides_need_byte_char_matching(pattern, value)
        && !super::conditional::pattern::sides_need_byte_locale_units(pattern, value)
}

pub(in crate::executor) fn decode_parameter_pattern_quotes(pattern: &str) -> String {
    decode_parameter_pattern_quotes_impl(pattern, true)
}

/// Case-pattern variant (rubash#2428): the input is text an expansion
/// already PRODUCED. Quoting is a read-time property only (parse.y
/// CTLESC marking); an expansion result carries no quoting, and GNU
/// performs no quote removal on case patterns (execute_cmd.c:3733-3736),
/// so quote characters arriving from a value are ordinary data — the
/// glob characters next to them stay live (`p='"*"'; case '"xb"' in
/// $p)` matches). Decoding the expanded text with the source-quote
/// rules literal-marked those globs away. Source-level quote syntax
/// never reaches this decoder from the case paths (any raw quote routes
/// the pattern to the quote-aware segment walk, whose segments split at
/// the quotes), so the `'`, `"` and `$'`/`$"` forms are copied as data;
/// the backslash arm and the DATA_SQUOTE carrier arm keep their shared
/// meaning (a `\` in a value still quotes the next character for the
/// matcher, exactly as quote_aware_glob_rhs treats `[[ == ]]` RHS data).
pub(in crate::executor) fn decode_case_pattern_expansion(pattern: &str) -> String {
    decode_parameter_pattern_quotes_impl(pattern, false)
}

fn decode_parameter_pattern_quotes_impl(pattern: &str, source_quotes: bool) -> String {
    let mut output = String::new();
    let chars = pattern.chars().collect::<Vec<_>>();
    let mut index = 0;
    while index < chars.len() {
        if source_quotes && chars[index] == '$' && chars.get(index + 1) == Some(&'\'') {
            index += 2;
            let mut quoted = String::new();
            let mut escaped = false;
            while index < chars.len() {
                let ch = chars[index];
                index += 1;
                if escaped {
                    quoted.push('\\');
                    quoted.push(ch);
                    escaped = false;
                    continue;
                }
                if ch == '\\' {
                    escaped = true;
                    continue;
                }
                if ch == '\'' {
                    break;
                }
                quoted.push(ch);
            }
            if escaped {
                quoted.push('\\');
            }
            push_literal_pattern_str(&mut output, &decode_ansi_c_escapes(&quoted));
            continue;
        }

        if source_quotes && chars[index] == '$' && chars.get(index + 1) == Some(&'"') {
            index += 2;
            while index < chars.len() {
                let ch = chars[index];
                index += 1;
                if ch == '"' {
                    break;
                }
                if ch == '\\' {
                    if let Some(escaped @ ('\\' | '"' | '$' | '`' | '\n')) =
                        chars.get(index).copied()
                    {
                        index += 1;
                        if escaped != '\n' {
                            push_literal_pattern_char(&mut output, escaped);
                        }
                        continue;
                    }
                }
                push_quoted_pattern_char(&mut output, ch);
            }
            continue;
        }

        match chars[index] {
            crate::executor::markers::DATA_SQUOTE => {
                output.push('\'');
                index += 1;
            }
            '\'' => {
                if !source_quotes {
                    // Data from an expansion result (rubash#2428).
                    output.push('\'');
                    index += 1;
                } else if let Some(close_offset) =
                    chars[index + 1..].iter().position(|ch| *ch == '\'')
                {
                    let close = index + 1 + close_offset;
                    for ch in &chars[index + 1..close] {
                        push_literal_pattern_char(&mut output, *ch);
                    }
                    index = close + 1;
                } else {
                    output.push('\'');
                    index += 1;
                }
            }
            '"' => {
                if !source_quotes {
                    // Data from an expansion result (rubash#2428).
                    output.push('"');
                    index += 1;
                    continue;
                }
                if !chars[index + 1..].contains(&'"') {
                    output.push('"');
                    index += 1;
                    continue;
                }
                index += 1;
                while index < chars.len() {
                    let ch = chars[index];
                    index += 1;
                    if ch == '"' {
                        break;
                    }
                    if ch == '\\' {
                        if let Some(escaped @ ('\\' | '"' | '$' | '`' | '\n')) =
                            chars.get(index).copied()
                        {
                            index += 1;
                            if escaped != '\n' {
                                push_literal_pattern_char(&mut output, escaped);
                            }
                            continue;
                        }
                    }
                    push_quoted_pattern_char(&mut output, ch);
                }
                // Mark the end of the double-quoted section so the embedded
                // parameter expander terminates any `$var` name at the
                // closing quote (e.g. `"$v"a` expands `$v` then appends `a`,
                // rather than treating `$va` as a single variable name).
                output.push(crate::lexer::PARAM_NAME_END_MARKER);
            }
            '\\' => {
                if let Some(ch) = chars.get(index + 1) {
                    if *ch == '\\' {
                        output.push(crate::executor::markers::DATA_DQUOTE);
                    } else {
                        push_literal_pattern_char(&mut output, *ch);
                    }
                    index += 2;
                } else {
                    // Trailing backslash is a literal backslash in a pattern
                    // (`${P#\}` matches a single `\`), not a dropped char.
                    output.push(crate::executor::markers::DATA_DQUOTE);
                    index += 1;
                }
            }
            ch => {
                output.push(ch);
                index += 1;
            }
        }
    }
    output
}

/// Literal-context variant of push_quoted_pattern_char: single-quoted,
/// ANSI-C and backslash-escaped pattern text is inert for expansion (GNU
/// pat_expand honors the quoting), so `$`, `` ` `` and `"` are emitted in
/// escaped form -- the embedded expander turns `\$` / \` / `\"` into data
/// characters instead of opening a substitution or a quote span.
pub(in crate::executor) fn push_literal_pattern_str(output: &mut String, value: &str) {
    use crate::executor::markers::{COMSUB_PAYLOAD_SENTINEL, LITERAL_CHAR_ESCAPE};
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        // rubash#4653: preserve U+E400 literal-escape pairs and
        // `U+E319<hex><hex>;` comsub payload carriers intact so CTLESC is not
        // injected between the hex digits and `;` (which would prevent the
        // pattern matcher's `decode_payload_sentinels_to_pairs` from decoding
        // control bytes like `\001`).
        if ch == LITERAL_CHAR_ESCAPE {
            output.push(ch);
            if let Some(next) = chars.next() {
                output.push(next);
            }
            continue;
        }
        if ch == COMSUB_PAYLOAD_SENTINEL {
            let mut probe = chars.clone();
            if let (Some(high), Some(low), Some(';')) = (probe.next(), probe.next(), probe.next()) {
                if high.is_ascii_hexdigit() && low.is_ascii_hexdigit() {
                    output.push(ch);
                    output.push(high);
                    output.push(low);
                    output.push(';');
                    chars = probe;
                    continue;
                }
            }
        }
        push_literal_pattern_char(output, ch);
    }
}

fn push_literal_pattern_char(output: &mut String, ch: char) {
    match ch {
        '\'' | '"' | '$' | '`' => {
            output.push('\\');
            output.push(ch);
        }
        _ => push_quoted_pattern_char(output, ch),
    }
}

/// Mask `"..."` spans of a pattern word into `slots` before the shared
/// quote decoder runs. GNU subst.c expands substitutions inside a quoted
/// pattern span with quoting live, so the OUTPUT chars are quoted (CTLESC)
/// — `"$p"` with p='*' is a literal `*` pattern while unquoted `$p` stays a
/// wildcard. The shared embedded expander strips that context, so the span
/// content is expanded here and every output char is literal-marked; the
/// caller's slot-restore then splices the marked text back after decoding.
pub(in crate::executor) fn mask_quoted_pattern_spans(
    pattern: &str,
    exec: &Executor,
    slots: &mut Vec<String>,
) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0usize;
    let mut single = false;
    let mut masked = String::with_capacity(pattern.len());
    while i < chars.len() {
        let ch = chars[i];
        if single {
            masked.push(ch);
            if ch == '\'' {
                single = false;
            }
            i += 1;
            continue;
        }
        if ch == '\'' {
            single = true;
            masked.push(ch);
            i += 1;
            continue;
        }
        if ch == '\\' && i + 1 < chars.len() {
            masked.push(ch);
            masked.push(chars[i + 1]);
            i += 2;
            continue;
        }
        // A `$(...)` / `` `...` `` / `${...}` unit is expanded later by the
        // shared expander; a `"` inside it belongs to the substitution body,
        // not to the pattern quoting layer (parse.y parse_comsub nests the
        // context). Skip the unit so `$(printf "%s" \\)` keeps its inner
        // quotes out of this mask.
        if ch == '$' && chars.get(i + 1) == Some(&'(') {
            if let Some(end) = crate::lexer::skip_parenthesized_unit_corrected(&chars, i + 1) {
                masked.extend(chars[i..end].iter());
                i = end;
                continue;
            }
        }
        if ch == '$' && chars.get(i + 1) == Some(&'{') {
            let rest: String = chars[i + 2..].iter().collect();
            // rubash#4654: matching_parameter_brace returns a UTF-8 byte offset
            // into `rest`, whereas `chars` is indexed by Unicode scalar values.
            if let Some(end_chars) = crate::executor::parameter_ops::matching_parameter_brace(&rest)
                .and_then(|end| rest.get(..end))
                .map(|prefix| prefix.chars().count())
            {
                masked.extend(chars[i..i + 2 + end_chars + 1].iter());
                i += 2 + end_chars + 1;
                continue;
            }
        }
        if ch == '`' {
            masked.push(ch);
            i += 1;
            while i < chars.len() {
                let bt = chars[i];
                masked.push(bt);
                i += 1;
                if bt == '\\' && i < chars.len() {
                    masked.push(chars[i]);
                    i += 1;
                    continue;
                }
                if bt == '`' {
                    break;
                }
            }
            continue;
        }
        // `$"..."` locale strings expand exactly like `"..."` in the C
        // locale (subst.c: the dollar is part of the quote syntax); keep the
        // `$` inside the masked span instead of leaking it into the pattern.
        let dollar_locale = ch == '$' && chars.get(i + 1) == Some(&'"');
        if ch == '"' || dollar_locale {
            let mut j = i + if dollar_locale { 2 } else { 1 };
            let mut content = String::new();
            let mut closed = false;
            while j < chars.len() {
                let inner = chars[j];
                if inner == '\\' && j + 1 < chars.len() {
                    let next = chars[j + 1];
                    // Inside `"..."`, `\` quotes only `$`, `` ` ``, `"`,
                    // `\`, and newline (GNU subst.c
                    // string_extract_double_quoted); every other `\X` is
                    // literal backslash + X. The embedded expander PRESERVES
                    // backslash sequences verbatim (it does not collapse
                    // `\\`), so pushing the doubled form doubled the final
                    // marker output and the pattern failed to match
                    // (`${v#"C:\Users"}` — rubash#127): emit exactly one
                    // backslash per source backslash; the post-expansion
                    // marking turns it into the proven single-literal form.
                    // A `\\` pair is likewise ONE literal backslash.
                    match next {
                        '$' | '`' | '"' => {
                            content.push(inner);
                            content.push(next);
                        }
                        '\'' => {
                            content.push('\\');
                            content.push('\\');
                            content.push('\\');
                            content.push(next);
                        }
                        '\\' => {
                            content.push('\\');
                        }
                        _ => {
                            content.push('\\');
                            content.push(next);
                        }
                    }
                    j += 2;
                    continue;
                }
                // Inside `"..."`, a `$(...)` / `` `...` `` / `${...}` is a
                // nested substitution with its own quoting rules — a `"`
                // inside it does NOT close the outer quote (parse.y
                // parse_matched_pair + parse_comsub nest the contexts).
                // Skip each as a unit so `"$(printf "%s" \\)"` keeps the
                // inner `"%s"` quotes inside the comsub.
                if inner == '$' && chars.get(j + 1) == Some(&'(') {
                    if let Some(end) =
                        crate::lexer::skip_parenthesized_unit_corrected(&chars, j + 1)
                    {
                        content.extend(chars[j..end].iter());
                        j = end;
                        continue;
                    }
                }
                if inner == '$' && chars.get(j + 1) == Some(&'{') {
                    let rest: String = chars[j + 2..].iter().collect();
                    // rubash#4654: matching_parameter_brace returns a UTF-8 byte offset
                    // into `rest`, whereas `chars` is indexed by Unicode scalar values.
                    if let Some(end_chars) =
                        crate::executor::parameter_ops::matching_parameter_brace(&rest)
                            .and_then(|end| rest.get(..end))
                            .map(|prefix| prefix.chars().count())
                    {
                        content.extend(chars[j..j + 2 + end_chars + 1].iter());
                        j += 2 + end_chars + 1;
                        continue;
                    }
                }
                if inner == '`' {
                    content.push(inner);
                    j += 1;
                    while j < chars.len() {
                        let bt = chars[j];
                        content.push(bt);
                        j += 1;
                        if bt == '\\' && j < chars.len() {
                            content.push(chars[j]);
                            j += 1;
                            continue;
                        }
                        if bt == '`' {
                            break;
                        }
                    }
                    continue;
                }
                if inner == '"' {
                    closed = true;
                    j += 1;
                    break;
                }
                if inner == '\'' {
                    // Inside `"..."` a `'` is literal data (GNU
                    // string_extract_double_quoted keeps it verbatim); a
                    // bare `'` handed to the embedded expander would be
                    // eaten as an unclosed quote opener, so feed it the
                    // escaped form (`${t//"'"/X}` in quote1.sub).
                    content.push('\\');
                    content.push(inner);
                    j += 1;
                    continue;
                }
                content.push(inner);
                j += 1;
            }
            if !closed {
                masked.push('"');
                i += 1;
                continue;
            }
            let expanded =
                exec.expand_embedded_parameters_preserving_escaped_single_quotes(&content);
            let mut marked = String::new();
            push_literal_pattern_str(&mut marked, &expanded);
            slots.push(marked);
            masked.push(crate::executor::markers::IFS_GLUE);
            masked.push_str(&(slots.len() - 1).to_string());
            i = j;
            continue;
        }
        masked.push(ch);
        i += 1;
    }
    masked
}

fn push_quoted_pattern_char(output: &mut String, ch: char) {
    if ch == '\'' {
        // A decoded literal quote must survive the embedded-parameter
        // expander, which drops a bare quote as an unclosed span. Emit it
        // escaped; the expander turns \\' into data.
        output.push('\\');
        output.push('\'');
        return;
    }
    // rubash#4126: GNU quote_string (pathexp.c) CTLESC-quotes EVERY
    // character of a quoted pattern span, and escape_case_pattern_literal
    // already applies that full-marking model on the case path. Marking
    // only `* ? [ \` left the other pattern-significant characters bare
    // for the matcher to read as operators: a quoted `]` closed a
    // bracket expression early, a quoted `-` became a range, quoted
    // `!`/`^` became bracket negation, quoted `#`/`%` became patsub
    // anchors, and a quoted `+` opened an extglob group. Mark the whole
    // printable-ASCII range; control bytes and non-ASCII characters
    // keep the bare spelling (their data rides separate carriers).
    if ch.is_ascii_graphic() || ch == ' ' {
        output.push(crate::executor::markers::CTLESC);
    }
    output.push(ch);
}

#[cfg(test)]
mod removal_boundary_tests {
    use super::*;

    #[test]
    fn single_star_removal_agrees_with_full_boundary_search() {
        // GNU subst.c:5124 remove_upattern. Check all four search orders
        // against the general matcher, including overlaps and a bare star.
        for word in [
            "", "x", "aaa", "x/a/b.rs", "/usr/", "a*b", "a b", "a\nb", "abcabc",
        ] {
            for part in [
                "", "a", "aa", "abc", "/", "b", ".rs", " ", "?b", "[ab]", r"\*", "@(a|x)", "*",
            ] {
                for length in [MatchLength::Shortest, MatchLength::Longest] {
                    let prefix = format!("*{part}");
                    let suffix = format!("{part}*");
                    let at = |pattern: &str, left: bool| {
                        let mut offsets = (0..=word.len()).filter(|&i| {
                            let candidate = if left { &word[..i] } else { &word[i..] };
                            removal_pattern_matches(pattern, candidate, true)
                        });
                        if left == matches!(length, MatchLength::Shortest) {
                            offsets.next()
                        } else {
                            offsets.next_back()
                        }
                    };
                    assert_eq!(
                        remove_matching_prefix(word, &prefix, length, true),
                        at(&prefix, true).map_or(word, |i| &word[i..]),
                        "{word:?} {prefix:?}"
                    );
                    assert_eq!(
                        remove_matching_suffix(word, &suffix, length, true),
                        at(&suffix, false).map_or(word, |i| &word[..i]),
                        "{word:?} {suffix:?}"
                    );
                }
            }
        }
    }
}
