//! Single-pass pattern substitution for plain (non-extglob) glob patterns.
//!
//! A glob without extglob groups is a list of fixed-width segments separated
//! by `*`, so the leftmost-longest match GNU pat_subst wants needs no
//! candidate-end trials: the first segment must match at the start, every
//! middle segment is taken at its leftmost occurrence and the final segment
//! at its rightmost one. The pattern is parsed once per expansion, the value
//! is decoded once, and one forward scan emits the result.

use std::ops::Range;

use crate::executor::conditional::pattern::{
    case_pattern_atom_matches, sides_need_byte_char_matching, stage_pattern_match_units,
    BYTE_CHAR_BASE,
};
use crate::executor::markers::{COMSUB_PAYLOAD_SENTINEL, CTLESC, LITERAL_CHAR_ESCAPE};
use crate::executor::substitution_metadata::{
    RAW_BYTE_MARKER_ESCAPE, RAW_BYTE_MARKER_FIRST, RAW_BYTE_MARKER_LAST,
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
        while at < pattern.len() {
            if pattern[at] == '*' {
                segments.push(first_atom..atoms.len());
                first_atom = atoms.len();
                at += 1;
                continue;
            }
            // The atom matcher owns the grammar: where an atom ends does not
            // depend on the unit it is offered.
            let (_, next) = case_pattern_atom_matches(&pattern, at, 'a', false, nocase);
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
        }
    }

    fn segment_matches_at(&mut self, segment: usize, units: &[char], start: usize) -> bool {
        let range = self.segments[segment].clone();
        if start + range.len() > units.len() {
            return false;
        }
        for (unit_index, atom) in (start..).zip(range) {
            let unit = units[unit_index];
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
                        unit_index + 1 == units.len(),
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

    /// `rightmost` caches the last occurrence of the final segment, which is
    /// the same for every start of one scan.
    fn longest_match(
        &mut self,
        units: &[char],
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

/// The matcher units of a value, with the byte offset of every unit boundary.
struct ValueUnits {
    units: Vec<char>,
    offsets: Vec<usize>,
    /// Some unit is the doubled `U+E000 U+E000` spelling of one U+E000.
    doubled_sentinel: bool,
}

/// One unit per transport pair or plain char, paired greedily exactly as
/// shell_text_to_raw_bytes and marker_pair_split_points do: a literal-char
/// escape and its payload, a doubled sentinel, or a sentinel followed by a
/// raw-byte payload (U+E001..=U+E100). A sentinel before anything else is a
/// data char on its own. `None` when the value carries a quoting or payload
/// spelling that only the slice matcher stages.
fn value_units(value: &str) -> Option<ValueUnits> {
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
        } else if (ch as u32) < 0x20 {
            char::from_u32(BYTE_CHAR_BASE + ch as u32)?
        } else {
            ch
        };
        units.push(unit);
    }
    offsets.push(value.len());
    Some(ValueUnits {
        units,
        offsets,
        doubled_sentinel,
    })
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
    let ValueUnits {
        units,
        offsets,
        doubled_sentinel,
    } = value_units(value)?;
    let pattern = if sides_need_byte_char_matching(pattern, value) {
        stage_pattern_match_units(pattern, false)
    } else {
        pattern.chars().collect()
    };
    // The pattern stager keeps a doubled sentinel as two atoms. A character
    // class must not see one either: the value holds an invalid byte, so GNU
    // matches bytes, and no byte of U+E000 is in any class.
    if doubled_sentinel
        && (pattern
            .iter()
            .any(|ch| *ch as u32 == RAW_BYTE_MARKER_ESCAPE)
            || pattern.windows(2).any(|pair| pair == ['[', ':']))
    {
        return None;
    }
    let mut glob = GlobSegments::compile(pattern, nocase);
    let mut rightmost = None;
    let mut output = String::new();
    let mut copied = 0;
    let mut cursor = 0;
    while cursor < units.len() {
        match glob.longest_match(&units, cursor, &mut rightmost) {
            Outcome::End(end) => {
                let (from, to) = (offsets[cursor], offsets[end]);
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
