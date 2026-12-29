//! Single-pass pattern substitution and removal for plain (non-extglob) glob
//! patterns.
//!
//! A glob without extglob groups is a list of fixed-width segments separated
//! by `*`, so the leftmost-longest match GNU pat_subst wants needs no
//! candidate-end trials: the first segment must match at the start, every
//! middle segment is taken at its leftmost occurrence and the final segment
//! at its rightmost one. The pattern is parsed once per expansion, the value
//! is decoded once, and one forward scan emits the result.

use std::ops::Range;

use crate::executor::conditional::pattern::{
    case_pattern_atom_matches, sides_need_byte_char_matching, sides_need_byte_locale_units,
    stage_pattern_match_units, BYTE_CHAR_BASE,
};
use crate::executor::markers::{COMSUB_PAYLOAD_SENTINEL, CTLESC, LITERAL_CHAR_ESCAPE};
use crate::executor::parameter_decode::pattern_uses_extglob_syntax;
use crate::executor::substitution_metadata::{
    bytes_to_shell_text, shell_text_to_raw_bytes, RAW_BYTE_MARKER_ESCAPE, RAW_BYTE_MARKER_FIRST,
    RAW_BYTE_MARKER_LAST,
};

const UNKNOWN: u8 = 0;
const HIT: u8 = 1;
const MISS: u8 = 2;

/// One matcher atom: its offset in the staged pattern and the memo of its
/// verdict for every ASCII unit (an atom's verdict depends only on the unit,
/// except for a lone trailing backslash, which also depends on position).
struct Atom {
    at: usize,
    positional: bool,
    ascii: [u8; 128],
}

struct GlobSegments {
    pattern: Vec<char>,
    atoms: Vec<Atom>,
    /// Atom ranges between the stars; a single range means no star at all.
    segments: Vec<Range<usize>>,
    nocase: bool,
    /// Every match ends its candidate word (prefix removal).
    ends_word: bool,
}

enum Outcome {
    /// Longest match from this start ends before the given unit.
    End(usize),
    /// Nothing matches at this start.
    Miss,
    /// Nothing matches at this start or at any later one.
    Exhausted,
}

impl GlobSegments {
    fn compile(pattern: Vec<char>, nocase: bool) -> Self {
        let mut atoms = Vec::new();
        let mut segments = Vec::new();
        let mut first_atom = 0;
        let mut at = 0;
        // GNU sm_loop.c:398 BRACKMATCH treats an unclosed '[' as a literal.
        // Beyond the final ']' each '[' consumes one unit. Avoid rescanning
        // that entire suffix for every opening bracket.
        let bracket_limit = pattern.iter().rposition(|&ch| ch == ']').unwrap_or(0);
        while at < pattern.len() {
            if pattern[at] == '*' {
                segments.push(first_atom..atoms.len());
                first_atom = atoms.len();
                at += 1;
                continue;
            }
            // The atom matcher owns the grammar: where an atom ends does not
            // depend on the unit it is offered.
            let next = if pattern[at] == '[' && at >= bracket_limit {
                at + 1
            } else {
                case_pattern_atom_matches(&pattern, at, 'a', false, nocase).1
            };
            atoms.push(Atom {
                at,
                positional: pattern[at] == '\\' && at + 1 == pattern.len(),
                ascii: [UNKNOWN; 128],
            });
            at = next;
        }
        segments.push(first_atom..atoms.len());
        Self {
            pattern,
            atoms,
            segments,
            nocase,
            ends_word: false,
        }
    }

    fn segment_matches_at(&mut self, segment: usize, units: &Units, start: usize) -> bool {
        let range = self.segments[segment].clone();
        if start + range.len() > units.len() {
            return false;
        }
        for (unit_index, atom) in (start..).zip(range) {
            let unit = units.get(unit_index);
            let atom = &mut self.atoms[atom];
            let slot = (unit.is_ascii() && !atom.positional).then_some(unit as usize);
            let matched = match slot.map(|slot| atom.ascii[slot]) {
                Some(HIT) => true,
                Some(MISS) => false,
                _ => {
                    let (matched, _) = case_pattern_atom_matches(
                        &self.pattern,
                        atom.at,
                        unit,
                        self.ends_word || unit_index + 1 == units.len(),
                        self.nocase,
                    );
                    if let Some(slot) = slot {
                        atom.ascii[slot] = if matched { HIT } else { MISS };
                    }
                    matched
                }
            };
            if !matched {
                return false;
            }
        }
        true
    }

    /// Leftmost (or rightmost) start in `from..=to` where `segment` matches.
    fn find_segment(
        &mut self,
        segment: usize,
        units: &Units,
        from: usize,
        to: usize,
        rightmost: bool,
    ) -> Option<usize> {
        if from > to {
            return None;
        }
        let mut starts = from..=to;
        if rightmost {
            starts.rfind(|at| self.segment_matches_at(segment, units, *at))
        } else {
            starts.find(|at| self.segment_matches_at(segment, units, *at))
        }
    }

    /// End of the shortest or longest prefix of `units` the pattern matches.
    fn prefix_end(&mut self, units: &Units, longest: bool) -> Option<usize> {
        // A prefix candidate ends where the match ends, so the atom that
        // depends on being last always is.
        self.ends_word = true;
        if !self.segment_matches_at(0, units, 0) {
            return None;
        }
        let mut position = self.segments[0].len();
        let last = self.segments.len() - 1;
        if last == 0 {
            return Some(position);
        }
        for segment in 1..last {
            let width = self.segments[segment].len();
            if width > 0 {
                let to = units.len().checked_sub(width)?;
                position = self.find_segment(segment, units, position, to, false)? + width;
            }
        }
        let width = self.segments[last].len();
        if width == 0 {
            return Some(if longest { units.len() } else { position });
        }
        let to = units.len().checked_sub(width)?;
        Some(self.find_segment(last, units, position, to, longest)? + width)
    }

    /// Start of the shortest or longest suffix of `units` the pattern matches.
    fn suffix_start(&mut self, units: &Units, longest: bool) -> Option<usize> {
        let last = self.segments.len() - 1;
        let mut limit = units.len().checked_sub(self.segments[last].len())?;
        if !self.segment_matches_at(last, units, limit) {
            return None;
        }
        if last == 0 {
            return Some(limit);
        }
        for segment in (1..last).rev() {
            let width = self.segments[segment].len();
            if width > 0 {
                let to = limit.checked_sub(width)?;
                limit = self.find_segment(segment, units, 0, to, true)?;
            }
        }
        let width = self.segments[0].len();
        if width == 0 {
            return Some(if longest { 0 } else { limit });
        }
        let to = limit.checked_sub(width)?;
        self.find_segment(0, units, 0, to, !longest)
    }

    /// `rightmost` caches the last occurrence of the final segment, which is
    /// the same for every start of one scan.
    fn longest_match(
        &mut self,
        units: &Units,
        start: usize,
        rightmost: &mut Option<Option<usize>>,
    ) -> Outcome {
        if !self.segment_matches_at(0, units, start) {
            return Outcome::Miss;
        }
        let mut position = start + self.segments[0].len();
        let last = self.segments.len() - 1;
        if last == 0 {
            return Outcome::End(position);
        }
        for segment in 1..last {
            let width = self.segments[segment].len();
            if width == 0 {
                continue;
            }
            let Some(found) =
                (position..units.len()).find(|at| self.segment_matches_at(segment, units, *at))
            else {
                return Outcome::Exhausted;
            };
            position = found + width;
        }
        let width = self.segments[last].len();
        if width == 0 {
            return Outcome::End(units.len());
        }
        let found = *rightmost.get_or_insert_with(|| {
            (0..units.len())
                .rev()
                .find(|at| self.segment_matches_at(last, units, *at))
        });
        match found {
            Some(at) if at >= position => Outcome::End(at + width),
            _ => Outcome::Exhausted,
        }
    }
}

/// A value's matcher units. Bytes (an ASCII value, or the raw bytes of a
/// byte locale) are read in place, so a removal
/// that matches early costs no decoding of the rest.
enum Units<'a> {
    Ascii { bytes: &'a [u8], staged: bool },
    Decoded(Vec<char>),
}

impl Units<'_> {
    fn len(&self) -> usize {
        match self {
            Units::Ascii { bytes, .. } => bytes.len(),
            Units::Decoded(units) => units.len(),
        }
    }

    #[inline]
    fn get(&self, index: usize) -> char {
        match self {
            Units::Ascii { bytes, staged } => {
                let byte = bytes[index];
                match char::from_u32(BYTE_CHAR_BASE + u32::from(byte)) {
                    Some(unit) if (*staged && byte < 0x20) || byte >= 0x80 => unit,
                    _ => char::from(byte),
                }
            }
            Units::Decoded(units) => units[index],
        }
    }
}

/// The matcher units of a value, with the byte offset of every unit boundary.
struct ValueUnits<'a> {
    units: Units<'a>,
    /// Byte offset of every unit boundary; `None` when unit and byte indices
    /// coincide (an ASCII value).
    offsets: Option<Vec<usize>>,
    /// Some unit is the doubled `U+E000 U+E000` spelling of one U+E000.
    doubled_sentinel: bool,
}

/// One unit per transport pair or plain char, paired greedily exactly as
/// shell_text_to_raw_bytes and marker_pair_split_points do: a literal-char
/// escape and its payload, a doubled sentinel, or a sentinel followed by a
/// raw-byte payload (U+E001..=U+E100). A sentinel before anything else is a
/// data char on its own. `None` when the value carries a quoting or payload
/// spelling that only the slice matcher stages.
fn value_units(value: &str, staged: bool) -> Option<ValueUnits<'_>> {
    if value.is_ascii() {
        // An ASCII value holds no marker pair, so the byte scan is exact.
        let bytes = value.as_bytes();
        if bytes.iter().any(|&byte| char::from(byte) == CTLESC) {
            return None;
        }
        return Some(ValueUnits {
            units: Units::Ascii { bytes, staged },
            offsets: None,
            doubled_sentinel: false,
        });
    }
    let mut units = Vec::with_capacity(value.len());
    let mut offsets = Vec::with_capacity(value.len() + 1);
    let mut doubled_sentinel = false;
    let mut chars = value.char_indices().peekable();
    while let Some((offset, ch)) = chars.next() {
        offsets.push(offset);
        let unit = if ch == LITERAL_CHAR_ESCAPE {
            chars.next().map_or(ch, |(_, payload)| payload)
        } else if ch as u32 == RAW_BYTE_MARKER_ESCAPE {
            match chars.peek().map(|&(_, next)| next as u32) {
                Some(RAW_BYTE_MARKER_ESCAPE) => {
                    chars.next();
                    doubled_sentinel = true;
                    ch
                }
                Some(next @ RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST) => {
                    chars.next();
                    char::from_u32(BYTE_CHAR_BASE + next - RAW_BYTE_MARKER_FIRST)?
                }
                _ => ch,
            }
        } else if matches!(ch, COMSUB_PAYLOAD_SENTINEL | CTLESC) {
            return None;
        } else if staged && (ch as u32) < 0x20 {
            char::from_u32(BYTE_CHAR_BASE + ch as u32)?
        } else {
            ch
        };
        units.push(unit);
    }
    offsets.push(value.len());
    Some(ValueUnits {
        units: Units::Decoded(units),
        offsets: Some(offsets),
        doubled_sentinel,
    })
}

impl ValueUnits<'_> {
    fn offset(&self, unit: usize) -> usize {
        self.offsets.as_ref().map_or(unit, |offsets| offsets[unit])
    }
}

/// The value's units and the pattern chars to match them with. `None` means
/// the pair needs the slice matcher.
fn staged_pair<'a>(value: &'a str, pattern: &str) -> Option<(ValueUnits<'a>, Vec<char>)> {
    let staged = sides_need_byte_char_matching(pattern, value);
    let value = value_units(value, staged)?;
    let pattern = if staged {
        stage_pattern_match_units(pattern, false)
    } else {
        pattern.chars().collect()
    };
    // The pattern stager keeps a doubled sentinel as two atoms. A character
    // class must not see one either: the value holds an invalid byte, so GNU
    // matches bytes, and no byte of U+E000 is in any class.
    if value.doubled_sentinel
        && (pattern
            .iter()
            .any(|ch| *ch as u32 == RAW_BYTE_MARKER_ESCAPE)
            || pattern.windows(2).any(|pair| pair == ['[', ':']))
    {
        return None;
    }
    Some((value, pattern))
}

/// Substitute a non-empty, non-extglob `pattern` over a non-empty `value`.
/// `None` means the value needs the slice-by-slice matcher instead.
pub(super) fn replace_plain_glob(
    value: &str,
    pattern: &str,
    replacement: &dyn Fn(&str) -> String,
    global: bool,
    nocase: bool,
) -> Option<String> {
    let (value_units, pattern) = staged_pair(value, pattern)?;
    let units = &value_units.units;
    let mut glob = GlobSegments::compile(pattern, nocase);
    let mut rightmost = None;
    let mut output = String::new();
    let mut copied = 0;
    let mut cursor = 0;
    while cursor < units.len() {
        match glob.longest_match(units, cursor, &mut rightmost) {
            Outcome::End(end) => {
                let (from, to) = (value_units.offset(cursor), value_units.offset(end));
                output.push_str(&value[copied..from]);
                output.push_str(&replacement(&value[from..to]));
                copied = to;
                cursor = end;
                if !global {
                    break;
                }
            }
            Outcome::Miss => cursor += 1,
            Outcome::Exhausted => break,
        }
    }
    output.push_str(&value[copied..]);
    Some(output)
}

/// Which end of the value a removal pattern is anchored to.
#[derive(Clone, Copy)]
pub(in crate::executor) enum Anchor {
    Prefix,
    Suffix,
}

/// Whether every raw-byte marker in `pattern` carries an ASCII byte. Such a
/// pattern cannot match part of a multibyte character, so char units serve.
/// A doubled sentinel (a literal U+E000) is no such marker: what follows it may
/// be the second half of a pair with any byte.
pub(super) fn raw_bytes_are_ascii(pattern: &str) -> bool {
    let mut chars = pattern.chars();
    while let Some(ch) = chars.next() {
        if ch as u32 == RAW_BYTE_MARKER_ESCAPE
            && !chars.next().is_some_and(|next| {
                (RAW_BYTE_MARKER_FIRST..RAW_BYTE_MARKER_FIRST + 0x80).contains(&(next as u32))
            })
        {
            return false;
        }
    }
    true
}

/// Rewrite literal-char escape pairs (`LITERAL_CHAR_ESCAPE` + payload) into
/// raw-byte marker pairs before `stage_pattern_match_units` strips the escape,
/// so a literal PUA codepoint in `BYTE_CHAR_BASE..BYTE_CHAR_BASE + 0x100`
/// expands to its UTF-8 bytes rather than colliding with an encoded byte unit.
fn expand_literal_escapes_for_byte_locale(pattern: &str) -> std::borrow::Cow<'_, str> {
    if !pattern.chars().any(|ch| ch == LITERAL_CHAR_ESCAPE) {
        return std::borrow::Cow::Borrowed(pattern);
    }
    let mut out = String::with_capacity(pattern.len());
    let mut chars = pattern.chars();
    let mut encoded = [0u8; 4];
    while let Some(ch) = chars.next() {
        if ch == LITERAL_CHAR_ESCAPE {
            if let Some(payload) = chars.next() {
                if payload.is_ascii() {
                    if (payload as u32) >= 0x20 {
                        out.push(CTLESC);
                    }
                    out.push(payload);
                } else {
                    for &byte in payload.encode_utf8(&mut encoded).as_bytes() {
                        if let (Some(esc), Some(bch)) = (
                            char::from_u32(RAW_BYTE_MARKER_ESCAPE),
                            char::from_u32(RAW_BYTE_MARKER_FIRST + u32::from(byte)),
                        ) {
                            out.push(esc);
                            out.push(bch);
                        }
                    }
                }
            } else {
                out.push(ch);
            }
        } else {
            out.push(ch);
        }
    }
    std::borrow::Cow::Owned(out)
}

/// Whether staging `pattern` would lose which characters are literal: one of the
/// byte-char range stored without an escape (`$'\356\204\243'`) reads as the
/// byte that byte-char carries, and a doubled sentinel as two U+E000.
fn byte_units_are_ambiguous(pattern: &str) -> bool {
    let mut chars = pattern.chars().map(u32::from).peekable();
    while let Some(ch) = chars.next() {
        if ch == RAW_BYTE_MARKER_ESCAPE {
            match chars.peek() {
                Some(&RAW_BYTE_MARKER_ESCAPE) => return true,
                Some(RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST) => {
                    chars.next();
                }
                _ => {}
            }
        } else if (BYTE_CHAR_BASE..BYTE_CHAR_BASE + 0x100).contains(&ch) {
            return true;
        }
    }
    false
}

/// The pattern as one unit per byte, for matching against raw value bytes:
/// a literal private-use character is as many bytes as any other text.
/// `None` when staging would confuse such a character with a byte.
fn byte_pattern_units(pattern: &str) -> Option<Vec<char>> {
    let expanded = expand_literal_escapes_for_byte_locale(pattern);
    if byte_units_are_ambiguous(&expanded) {
        return None;
    }
    let mut units = Vec::new();
    for ch in stage_pattern_match_units(expanded.as_ref(), false) {
        let code = ch as u32;
        if code < 0x80 || (BYTE_CHAR_BASE..BYTE_CHAR_BASE + 0x100).contains(&code) {
            units.push(ch);
        } else {
            let mut encoded = [0; 4];
            for &byte in ch.encode_utf8(&mut encoded).as_bytes() {
                units.push(char::from_u32(BYTE_CHAR_BASE + u32::from(byte))?);
            }
        }
    }
    Some(units)
}

/// `${v#pat}` / `${v%pat}` and their longest-match forms for a non-extglob
/// pattern: the matching end (or start) is computed from the segments instead
/// of running the matcher on every candidate slice. GNU removal ignores
/// nocasematch. `None` means the pair needs the slice matcher.
pub(in crate::executor) fn remove_plain_glob(
    value: &str,
    pattern: &str,
    anchor: Anchor,
    longest: bool,
    extglob: bool,
) -> Option<String> {
    if extglob && pattern_uses_extglob_syntax(pattern) {
        return None;
    }
    let raw_pattern = pattern
        .chars()
        .any(|ch| ch as u32 == RAW_BYTE_MARKER_ESCAPE);
    // rubash#1533: a byte locale matches and cuts at byte positions.
    if !crate::locale::is_utf8() && (raw_pattern || sides_need_byte_locale_units(pattern, value)) {
        let bytes = shell_text_to_raw_bytes(value);
        let units = Units::Ascii {
            bytes: &bytes,
            staged: true,
        };
        let pattern = byte_pattern_units(pattern)?;
        let Some(cut) = removal_cut(pattern, &units, anchor, longest) else {
            return Some(value.to_string());
        };
        return Some(bytes_to_shell_text(match anchor {
            Anchor::Prefix => &bytes[cut..],
            Anchor::Suffix => &bytes[..cut],
        }));
    }
    if raw_pattern && !raw_bytes_are_ascii(pattern) {
        return None;
    }
    let (value_units, pattern) = staged_pair(value, pattern)?;
    // A doubled sentinel may stand for one or two characters of the source
    // (rubash#856 family); removal leaves such values to the slice matcher.
    if value_units.doubled_sentinel {
        return None;
    }
    let Some(cut) = removal_cut(pattern, &value_units.units, anchor, longest) else {
        return Some(value.to_string());
    };
    let cut = value_units.offset(cut);
    Some(match anchor {
        Anchor::Prefix => value[cut..].to_string(),
        Anchor::Suffix => value[..cut].to_string(),
    })
}

/// The unit index where the kept text begins (prefix) or ends (suffix), or
/// `None` when the pattern does not match there.
fn removal_cut(pattern: Vec<char>, units: &Units, anchor: Anchor, longest: bool) -> Option<usize> {
    let mut glob = GlobSegments::compile(pattern, false);
    match anchor {
        Anchor::Prefix => glob.prefix_end(units, longest),
        Anchor::Suffix => glob.suffix_start(units, longest),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_pattern_units_preserves_literal_escaped_pua_bytes() {
        let pua = char::from_u32(BYTE_CHAR_BASE + 0x23).unwrap();
        let pattern = format!("é{LITERAL_CHAR_ESCAPE}{pua}");
        let units = byte_pattern_units(&pattern).expect("byte pattern units");
        let literal = format!("é{pua}");
        let expected: Vec<char> = literal
            .as_bytes()
            .iter()
            .map(|&b| char::from_u32(BYTE_CHAR_BASE + u32::from(b)).unwrap())
            .collect();
        assert_eq!(units, expected);
    }
}
