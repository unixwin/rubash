use crate::executor::markers::{CTLESC, DATA_BACKTICK, DATA_DQUOTE, DATA_SQUOTE};

/// subst.c:1361 extract_delimited_string via subst.c:1301
/// extract_arithmetic_subst: a backslash or CTLESC passes the next byte
/// (it can neither delimit nor nest), single/double-quoted and backquote
/// units are skipped whole, and nested `[` / `$[` openers nest. Returns
/// None when the span is unterminated. The byte scan is safe: every
/// sentinel is ASCII and UTF-8 continuation bytes (>= 0x80) never match.
pub(super) fn dollar_bracket_body_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut index = start;
    while index < bytes.len() {
        match bytes[index] {
            // subst.c:1420-1425: a backslash or CTLESC passes the next
            // byte. DATA_BACKSLASH (0x14) does NOT pass: it is one
            // already-quoted backslash unit (a collapsed `\\` pair),
            // so the byte after it delimits freely (rubash#2374).
            b'\\' | 0x11 => index += 2,
            b'\'' | 0x17 => {
                index += 1;
                // The closer may be spelled raw or as DATA_SQUOTE.
                while index < bytes.len() && bytes[index] != b'\'' && bytes[index] != 0x17 {
                    index += 1;
                }
                if index >= bytes.len() {
                    return None;
                }
                index += 1;
            }
            b'"' | b'`' | 0x18 | 0x1a => {
                // The closer may wear the family's data spelling
                // (DATA_DQUOTE 0x18 / DATA_BACKTICK 0x1a).
                let closers: &[u8] = match bytes[index] {
                    b'`' | 0x1a => &[b'`', 0x1a],
                    _ => &[b'"', 0x18],
                };
                index += 1;
                let mut closed = false;
                while index < bytes.len() {
                    match bytes[index] {
                        b'\\' | 0x11 => index += 2,
                        byte if closers.contains(&byte) => {
                            index += 1;
                            closed = true;
                            break;
                        }
                        _ => index += 1,
                    }
                }
                if !closed {
                    return None;
                }
            }
            b'$' if bytes.get(index + 1) == Some(&b'[') => {
                depth += 1;
                index += 2;
            }
            b'[' => {
                depth += 1;
                index += 1;
            }
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index + 1);
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    None
}

/// Skip a quote unit starting at `open` in a byte slice (index just
/// past the closer, or bytes.len() when unterminated). The closer may
/// wear the family's data spelling; backslash passes apply only where
/// the quoted syntax has escapes (not in single quotes).
fn skip_quote_unit_bytes(
    bytes: &[u8],
    open: usize,
    closers: &[u8],
    backslash_passes: bool,
) -> usize {
    let mut index = open + 1;
    while index < bytes.len() {
        if backslash_passes && matches!(bytes[index], b'\\' | 0x11) {
            index += 2;
            continue;
        }
        if closers.contains(&bytes[index]) {
            return index + 1;
        }
        index += 1;
    }
    bytes.len()
}

fn skip_paren_unit_bytes(bytes: &[u8], open: usize) -> usize {
    let mut depth = 1usize;
    let mut index = open + 1;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' | 0x11 => index += 2,
            b'\'' | 0x17 => index = skip_quote_unit_bytes(bytes, index, &[b'\'', 0x17], false),
            b'"' | 0x18 => index = skip_quote_unit_bytes(bytes, index, &[b'"', 0x18], true),
            b'`' | 0x1a => index = skip_quote_unit_bytes(bytes, index, &[b'`', 0x1a], true),
            b'(' => {
                depth += 1;
                index += 1;
            }
            b')' => {
                depth -= 1;
                index += 1;
                if depth == 0 {
                    return index;
                }
            }
            _ => index += 1,
        }
    }
    bytes.len()
}

fn skip_braced_unit_bytes(bytes: &[u8], open: usize) -> usize {
    let mut depth = 1usize;
    let mut index = open + 1;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' | 0x11 => index += 2,
            b'\'' | 0x17 => index = skip_quote_unit_bytes(bytes, index, &[b'\'', 0x17], false),
            b'"' | 0x18 => index = skip_quote_unit_bytes(bytes, index, &[b'"', 0x18], true),
            b'`' | 0x1a => index = skip_quote_unit_bytes(bytes, index, &[b'`', 0x1a], true),
            b'{' => {
                depth += 1;
                index += 1;
            }
            b'}' => {
                depth -= 1;
                index += 1;
                if depth == 0 {
                    return index;
                }
            }
            _ => index += 1,
        }
    }
    bytes.len()
}

/// End of the double-quoted segment whose content starts at `start` in
/// a byte slice: the index of the segment-closing `"`, or bytes.len()
/// at EOF. GNU subst.c:1014 skip_double_quoted delimits the segment
/// BEFORE extraction runs on it: a backslash passes the next byte,
/// backquote units and $( ) / ${ } units are skipped whole, and
/// $[...] is NOT special — a quote after `$[` closes the segment.
/// That asymmetry is rubash#2441: extraction over the truncated
/// segment then finds no `]`.
pub(super) fn dquote_segment_end(bytes: &[u8], start: usize) -> usize {
    let mut index = start;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' | 0x11 => index += 2,
            b'`' | 0x1a => index = skip_quote_unit_bytes(bytes, index, &[b'`', 0x1a], true),
            b'$' if bytes.get(index + 1) == Some(&b'(') => {
                index = skip_paren_unit_bytes(bytes, index + 1);
            }
            b'$' if bytes.get(index + 1) == Some(&b'{') => {
                index = skip_braced_unit_bytes(bytes, index + 1);
            }
            b'"' => return index,
            _ => index += 1,
        }
    }
    bytes.len()
}

/// Char-slice form of `dollar_bracket_body_end` (same extraction
/// machine, subst.c:1361 via subst.c:1301).
pub(super) fn dollar_bracket_body_end_chars(chars: &[char], start: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut index = start;
    while index < chars.len() {
        match chars[index] {
            '\\' | CTLESC => index += 2,
            '\'' | DATA_SQUOTE => {
                index += 1;
                while index < chars.len() && chars[index] != '\'' && chars[index] != DATA_SQUOTE {
                    index += 1;
                }
                if index >= chars.len() {
                    return None;
                }
                index += 1;
            }
            '"' | '`' | DATA_DQUOTE | DATA_BACKTICK => {
                let closers: &[char] = match chars[index] {
                    '`' | DATA_BACKTICK => &['`', DATA_BACKTICK],
                    _ => &['"', DATA_DQUOTE],
                };
                index += 1;
                let mut closed = false;
                while index < chars.len() {
                    match chars[index] {
                        '\\' | CTLESC => index += 2,
                        ch if closers.contains(&ch) => {
                            index += 1;
                            closed = true;
                            break;
                        }
                        _ => index += 1,
                    }
                }
                if !closed {
                    return None;
                }
            }
            '$' if chars.get(index + 1) == Some(&'[') => {
                depth += 1;
                index += 2;
            }
            '[' => {
                depth += 1;
                index += 1;
            }
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index + 1);
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    None
}

pub(crate) fn skip_quote_unit_chars(
    chars: &[char],
    open: usize,
    closers: &[char],
    backslash_passes: bool,
) -> usize {
    let mut index = open + 1;
    while index < chars.len() {
        if backslash_passes && matches!(chars[index], '\\' | CTLESC) {
            index += 2;
            continue;
        }
        if closers.contains(&chars[index]) {
            return index + 1;
        }
        index += 1;
    }
    chars.len()
}

pub(crate) fn skip_paren_unit_chars(chars: &[char], open: usize) -> usize {
    let mut depth = 1usize;
    let mut index = open + 1;
    while index < chars.len() {
        match chars[index] {
            '\\' | CTLESC => index += 2,
            '\'' | DATA_SQUOTE => {
                index = skip_quote_unit_chars(chars, index, &['\'', DATA_SQUOTE], false)
            }
            '"' | DATA_DQUOTE => {
                index = skip_quote_unit_chars(chars, index, &['"', DATA_DQUOTE], true)
            }
            '`' | DATA_BACKTICK => {
                index = skip_quote_unit_chars(chars, index, &['`', DATA_BACKTICK], true)
            }
            '(' => {
                depth += 1;
                index += 1;
            }
            ')' => {
                depth -= 1;
                index += 1;
                if depth == 0 {
                    return index;
                }
            }
            _ => index += 1,
        }
    }
    chars.len()
}

pub(crate) fn skip_braced_unit_chars(chars: &[char], open: usize) -> usize {
    let mut depth = 1usize;
    let mut index = open + 1;
    while index < chars.len() {
        match chars[index] {
            '\\' | CTLESC => index += 2,
            '\'' | DATA_SQUOTE => {
                index = skip_quote_unit_chars(chars, index, &['\'', DATA_SQUOTE], false)
            }
            '"' | DATA_DQUOTE => {
                index = skip_quote_unit_chars(chars, index, &['"', DATA_DQUOTE], true)
            }
            '`' | DATA_BACKTICK => {
                index = skip_quote_unit_chars(chars, index, &['`', DATA_BACKTICK], true)
            }
            '{' => {
                depth += 1;
                index += 1;
            }
            '}' => {
                depth -= 1;
                index += 1;
                if depth == 0 {
                    return index;
                }
            }
            _ => index += 1,
        }
    }
    chars.len()
}

/// Char-slice form of `dquote_segment_end` (subst.c:1014
/// skip_double_quoted; see the byte form for the rules).
pub(super) fn dquote_segment_end_chars(chars: &[char], start: usize) -> usize {
    let mut index = start;
    while index < chars.len() {
        match chars[index] {
            '\\' | CTLESC => index += 2,
            '`' | DATA_BACKTICK => {
                index = skip_quote_unit_chars(chars, index, &['`', DATA_BACKTICK], true)
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = skip_paren_unit_chars(chars, index + 1);
            }
            '$' if chars.get(index + 1) == Some(&'{') => {
                index = skip_braced_unit_chars(chars, index + 1);
            }
            '"' => return index,
            _ => index += 1,
        }
    }
    chars.len()
}
