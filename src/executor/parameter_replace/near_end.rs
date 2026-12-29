//! Removals that only look at one end of the value: a fixed-width pattern
//! (`${v#?}`, `${v%.[ch]}`) and a fixed-width body behind a star on the free
//! side (`${v#*/}`, `${v##*/}`, `${v%,*}`, `${v%%[:;]*}`). Units are decoded
//! as the scan reaches them and nothing is compiled, so the cost follows the
//! distance to the cut, not the length of the value.

use super::compiled::{raw_bytes_are_ascii, Anchor};
use crate::executor::conditional::pattern::{
    case_pattern_atom_matches, sides_need_byte_char_matching, stage_pattern_match_units,
    BYTE_CHAR_BASE,
};
use crate::executor::markers::{COMSUB_PAYLOAD_SENTINEL, CTLESC, LITERAL_CHAR_ESCAPE};
use crate::executor::parameter_decode::pattern_uses_extglob_syntax;
use crate::executor::substitution_metadata::{
    RAW_BYTE_MARKER_ESCAPE, RAW_BYTE_MARKER_FIRST, RAW_BYTE_MARKER_LAST,
};

/// Longest pattern held without allocating.
const INLINE: usize = 32;
/// Starts a star scan tries before the segment matcher, which memoizes each
/// atom, becomes the cheaper way to cover a long distance.
const BUDGET: usize = 64;

struct Side<'a> {
    value: &'a str,
    /// The pattern is staged to byte chars, so every C0 unit is too.
    staged: bool,
}

impl Side<'_> {
    fn unit(&self, ch: char) -> Option<char> {
        if ch == CTLESC {
            return None;
        }
        if (ch as u32) < 0x20 && (self.staged || !matches!(ch, '\t' | '\n')) {
            return char::from_u32(BYTE_CHAR_BASE + ch as u32);
        }
        Some(ch)
    }

    /// The unit starting at byte `at` and where it ends. `None` for a
    /// spelling only the general paths stage.
    fn next(&self, at: usize) -> Option<(char, usize)> {
        let mut chars = self.value[at..].chars();
        let ch = chars.next()?;
        let end = at + ch.len_utf8();
        if ch == LITERAL_CHAR_ESCAPE {
            let payload = chars.next()?;
            return Some((payload, end + payload.len_utf8()));
        }
        if ch as u32 == RAW_BYTE_MARKER_ESCAPE {
            return match chars.next() {
                Some(next) if next as u32 == RAW_BYTE_MARKER_ESCAPE => None,
                Some(next)
                    if (RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST).contains(&(next as u32)) =>
                {
                    let byte = next as u32 - RAW_BYTE_MARKER_FIRST;
                    Some((
                        char::from_u32(BYTE_CHAR_BASE + byte)?,
                        end + next.len_utf8(),
                    ))
                }
                _ => Some((ch, end)),
            };
        }
        if ch == COMSUB_PAYLOAD_SENTINEL {
            return None;
        }
        Some((self.unit(ch)?, end))
    }

    /// Where the unit ending at byte `end` starts. Pairs read forwards, so
    /// this answers only for chars that cannot belong to one.
    fn previous(&self, end: usize) -> Option<usize> {
        let mut chars = self.value[..end].chars();
        let ch = chars.next_back()?;
        let transport = |ch: char| (0xE000..=0xE4FF).contains(&(ch as u32));
        if transport(ch) || ch == CTLESC || chars.next_back().is_some_and(transport) {
            return None;
        }
        Some(end - ch.len_utf8())
    }
}

/// Where a match of the fixed-width `body` starting at `at` ends: `Some(None)`
/// when it does not match, `None` when the value needs a general path.
fn body_end(side: &Side, body: &[char], mut at: usize) -> Option<Option<usize>> {
    let mut atom = 0;
    while atom < body.len() {
        if at == side.value.len() {
            return Some(None);
        }
        let (unit, end) = side.next(at)?;
        let (matched, next) = case_pattern_atom_matches(body, atom, unit, true, false);
        if !matched {
            return Some(None);
        }
        atom = next;
        at = end;
    }
    Some(Some(at))
}

/// A printable ASCII char with no meaning of its own in a pattern.
fn is_plain(ch: char) -> bool {
    (ch.is_ascii_graphic() || ch == ' ')
        && !matches!(
            ch,
            '*' | '?' | '[' | ']' | '\\' | '+' | '@' | '!' | '(' | ')'
        )
}

/// `Some(None)`: the pattern does not match. `Some(Some(cut))`: the match
/// ends (prefix) or starts (suffix) at byte `cut`. `None`: not decided here.
fn find_cut(side: &Side, pattern: &[char], anchor: Anchor, longest: bool) -> Option<Option<usize>> {
    // Split into an optional leading star, a fixed-width body of `width`
    // atoms, and an optional trailing star.
    let (mut lead, mut trail, mut width) = (false, false, 0usize);
    let (mut from, mut to) = (0, 0);
    let mut at = 0;
    // GNU sm_loop.c:398 BRACKMATCH treats an unclosed '[' as a literal.
    // Beyond the final ']' each '[' consumes one unit. Avoid rescanning
    // that entire suffix for every opening bracket.
    let bracket_limit = pattern.iter().rposition(|&ch| ch == ']').unwrap_or(0);
    while at < pattern.len() {
        if pattern[at] == '*' {
            if width == 0 {
                lead = true;
                from = at + 1;
                to = from;
            } else {
                trail = true;
            }
            at += 1;
            continue;
        }
        if trail {
            return None;
        }
        let next = if pattern[at] == '[' && at >= bracket_limit {
            at + 1
        } else {
            case_pattern_atom_matches(pattern, at, 'a', false, false).1
        };
        width += 1;
        at = next;
        to = next;
    }
    let body = &pattern[from..to];
    let length = side.value.len();
    match (anchor, lead, trail) {
        (Anchor::Prefix, false, false) => body_end(side, body, 0),
        (Anchor::Suffix, false, false) => {
            let mut start = length;
            for _ in 0..width {
                if start == 0 {
                    return Some(None);
                }
                start = side.previous(start)?;
            }
            Some((body_end(side, body, start)? == Some(length)).then_some(start))
        }
        // The star is on the free side: the first start that matches wins,
        // searched from the end that gives the wanted match length.
        (Anchor::Prefix, true, false) | (Anchor::Suffix, false, true) => {
            let prefix = matches!(anchor, Anchor::Prefix);
            let forwards = prefix != longest;
            let mut start = if forwards { 0 } else { length };
            for _ in 0..BUDGET {
                if let Some(end) = body_end(side, body, start)? {
                    return Some(Some(if prefix { end } else { start }));
                }
                if forwards {
                    if start == length {
                        return Some(None);
                    }
                    start = side.next(start)?.1;
                } else {
                    if start == 0 {
                        return Some(None);
                    }
                    start = side.previous(start)?;
                }
            }
            None
        }
        _ => None,
    }
}

/// GNU subst.c:5124 remove_upattern / :5195 remove_wpattern. An ASCII
/// literal starts and ends on the same boundaries in either locale. With
/// a free star the first/last occurrence determines the cut, even when the
/// rest of the value is multibyte. CTLESC and the private-use transport
/// plane (UTF-8 lead byte EE) can hide or quote a unit, so leave those
/// values to the staged matcher.
fn remove_ascii(value: &str, pattern: &str, anchor: Anchor, longest: bool) -> Option<String> {
    let prefix = matches!(anchor, Anchor::Prefix);
    let free = if prefix {
        pattern.strip_prefix('*')
    } else {
        pattern.strip_suffix('*')
    };
    let body = free.unwrap_or(pattern);
    let literal = |ch: char| {
        is_plain(ch)
            || (ch.is_ascii_control() && !crate::lexer::ansi::is_assignment_carrier_byte(ch as u32))
    };
    let bytes = value.as_bytes();
    let forwards = prefix != longest;
    let plain_value = || memchr::memchr2(CTLESC as u8, 0xee, bytes).is_none();
    let (at, width) = if body.chars().all(literal) {
        if !plain_value() {
            return None;
        }
        if free.is_none() {
            let kept = if prefix {
                value.strip_prefix(body)
            } else {
                value.strip_suffix(body)
            };
            return Some(kept.unwrap_or(value).to_owned());
        }
        let at = match (body.as_bytes(), forwards) {
            ([byte], true) => memchr::memchr(*byte, bytes),
            ([byte], false) => memchr::memrchr(*byte, bytes),
            (_, true) => value.find(body),
            (_, false) => value.rfind(body),
        };
        (at, body.len())
    } else {
        // A small positive list of literal members is a byte set. Ranges,
        // negation, escapes and named classes stay with the atom parser.
        let [b'[', a, b, b']'] = *body.as_bytes() else {
            return None;
        };
        let member =
            |c: u8| c.is_ascii_graphic() && !matches!(c, b'!' | b'^' | b'-' | b'[' | b']' | b'\\');
        if free.is_none() || !member(a) || !member(b) || !plain_value() {
            return None;
        }
        let at = if forwards {
            memchr::memchr2(a, b, bytes)
        } else {
            memchr::memrchr2(a, b, bytes)
        };
        (at, 1)
    };
    Some(
        at.map_or(value, |i| {
            if prefix {
                &value[i + width..]
            } else {
                &value[..i]
            }
        })
        .to_owned(),
    )
}

/// The removal, when it can be decided from one end of the value.
pub(in crate::executor) fn remove_near_end(
    value: &str,
    pattern: &str,
    anchor: Anchor,
    longest: bool,
    extglob: bool,
) -> Option<String> {
    if let Some(kept) = remove_ascii(value, pattern, anchor, longest) {
        return Some(kept);
    }
    if extglob && pattern.contains('(') && pattern_uses_extglob_syntax(pattern) {
        return None;
    }
    // A byte locale cuts non-ASCII text between bytes (rubash#1533).
    if !crate::locale::is_utf8() && !(value.is_ascii() && pattern.is_ascii()) {
        return None;
    }
    let staged = sides_need_byte_char_matching(pattern, "");
    let side = Side { value, staged };
    let mut inline = ['\0'; INLINE];
    let heap: Vec<char>;
    let pattern: &[char] = if staged {
        if !raw_bytes_are_ascii(pattern) {
            return None;
        }
        heap = stage_pattern_match_units(pattern, false);
        &heap
    } else {
        let mut count = 0;
        for ch in pattern.chars() {
            *inline.get_mut(count)? = ch;
            count += 1;
        }
        &inline[..count]
    };
    let kept = match find_cut(&side, pattern, anchor, longest)? {
        None => value,
        Some(cut) => match anchor {
            Anchor::Prefix => &value[cut..],
            Anchor::Suffix => &value[..cut],
        },
    };
    Some(kept.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distant_delimiters_use_byte_search_in_both_directions() {
        // Pin dispatch as well as results without a wall-clock threshold.
        let pad = "é".to_owned() + &"a".repeat(40_000);
        for (body, first, last) in [
            (":", ":", ":"),
            ("[:;]", ";", ":"),
            ("\n", "\n", "\n"),
            ("\x01", "\x01", "\x01"),
        ] {
            let value = format!("{pad}{first}mid{last}tail");
            let prefix = format!("*{body}");
            let suffix = format!("{body}*");
            for (pattern, anchor, longest, expected) in [
                (&prefix, Anchor::Prefix, false, format!("mid{last}tail")),
                (&prefix, Anchor::Prefix, true, "tail".to_owned()),
                (&suffix, Anchor::Suffix, false, format!("{pad}{first}mid")),
                (&suffix, Anchor::Suffix, true, pad.clone()),
            ] {
                assert_eq!(
                    remove_ascii(&value, pattern, anchor, longest),
                    Some(expected)
                );
            }
        }
        assert_eq!(
            remove_ascii(&pad, "Q", Anchor::Suffix, false),
            Some(pad.clone())
        );
    }

    #[test]
    fn transport_and_pattern_syntax_stay_with_the_matcher() {
        let raw_colon = crate::executor::markers::encode_raw_byte_marker(b':');
        for value in [
            format!("a{CTLESC}:b"),
            format!("a{raw_colon}b"),
            format!("a{LITERAL_CHAR_ESCAPE}:b"),
        ] {
            assert_eq!(remove_ascii(&value, "*:", Anchor::Prefix, false), None);
        }
        for pattern in [
            "*[!a]",
            "*[^a]",
            "*[a-z]",
            "*[[:alpha:]]",
            "*?",
            r"*\*",
            "*(a)",
        ] {
            assert_eq!(remove_ascii("é:a", pattern, Anchor::Prefix, false), None);
        }
    }
}
