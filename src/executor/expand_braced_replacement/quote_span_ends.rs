use super::super::super::*;
use crate::executor::markers::CTLESC;

/// End index (exclusive) of the `$`-expression starting at `start`.
pub(super) fn dollar_expression_end(chars: &[char], start: usize) -> usize {
    match chars.get(start + 1) {
        None => start + 1,
        Some('{') => braced_replacement_body_end(chars, start + 1),
        Some('(') => dollar_paren_end(chars, start + 1),
        Some('[') => dollar_bracket_end(chars, start + 1),
        Some(c) if is_shell_name_start(*c) => {
            let mut end = start + 1;
            while chars.get(end).is_some_and(|ch| is_shell_name_char(*ch)) {
                end += 1;
            }
            end
        }
        Some(c) if c.is_ascii_digit() => start + 2,
        Some('#' | '@' | '*' | '$' | '!' | '?' | '-') => start + 2,
        Some(_) => start + 1,
    }
}

/// End index of a `${...}` body opened at `open` (the `{`), honoring
/// quotes, backslash escapes, and nested `${` depth.
fn braced_replacement_body_end(chars: &[char], open: usize) -> usize {
    let mut depth = 1usize;
    let mut index = open + 1;
    let mut in_single = false;
    let mut in_double = false;
    while index < chars.len() {
        let ch = chars[index];
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            index += 1;
            continue;
        }
        match ch {
            '\\' => index += 2,
            '\'' => {
                in_single = true;
                index += 1;
            }
            '"' => {
                in_double = !in_double;
                index += 1;
            }
            '$' if chars.get(index + 1) == Some(&'{') => {
                depth += 1;
                index += 2;
            }
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return index + 1;
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    chars.len()
}

/// End index of a `$(...)` body opened at `open` (the `(`), honoring
/// quotes and nested parens.
fn dollar_paren_end(chars: &[char], open: usize) -> usize {
    let mut depth = 1usize;
    let mut index = open + 1;
    let mut in_single = false;
    let mut in_double = false;
    while index < chars.len() {
        let ch = chars[index];
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            index += 1;
            continue;
        }
        match ch {
            '\\' => index += 2,
            '\'' => {
                in_single = true;
                index += 1;
            }
            '"' => {
                in_double = !in_double;
                index += 1;
            }
            '`' => index = backtick_replacement_span_end(chars, index),
            '(' => {
                depth += 1;
                index += 1;
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return index + 1;
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    chars.len()
}

/// End index of a `$[...]` body opened at `open` (the `[`). The span rule
/// is GNU's extraction machine (subst.c:1361 extract_delimited_string via
/// subst.c:1301 extract_arithmetic_subst), not plain bracket counting: a
/// backslash or CTLESC passes the next character, quote/backquote units
/// are skipped whole, and nested `[` / `$[` openers nest (rubash#2374).
/// An unterminated span runs to the end of input.
fn dollar_bracket_end(chars: &[char], open: usize) -> usize {
    let mut depth = 1usize;
    let mut index = open + 1;
    while index < chars.len() {
        match chars[index] {
            // subst.c:1420-1425: backslash/CTLESC pass the next char.
            // DATA_BACKSLASH does not pass: it is one already-quoted
            // backslash unit, so the char after it delimits freely —
            // the same reading the shared collector makes, so the two
            // scans agree on where the span ends (rubash#2374).
            '\\' | CTLESC => index += 2,
            '\'' | crate::executor::markers::DATA_SQUOTE => {
                index += 1;
                while index < chars.len()
                    && chars[index] != '\''
                    && chars[index] != crate::executor::markers::DATA_SQUOTE
                {
                    index += 1;
                }
                if index < chars.len() {
                    index += 1;
                }
            }
            '"'
            | '`'
            | crate::executor::markers::DATA_DQUOTE
            | crate::executor::markers::DATA_BACKTICK => {
                let closers: &[char] =
                    if matches!(chars[index], '`' | crate::executor::markers::DATA_BACKTICK) {
                        &['`', crate::executor::markers::DATA_BACKTICK]
                    } else {
                        &['"', crate::executor::markers::DATA_DQUOTE]
                    };
                index += 1;
                while index < chars.len() {
                    match chars[index] {
                        '\\' | CTLESC => index += 2,
                        ch if closers.contains(&ch) => {
                            index += 1;
                            break;
                        }
                        _ => index += 1,
                    }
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
                    return index + 1;
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    chars.len()
}

/// End index of a backtick command substitution starting at `start`.
pub(in crate::executor::expand_braced_replacement) fn backtick_replacement_span_end(
    chars: &[char],
    start: usize,
) -> usize {
    let mut index = start + 1;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            '`' => return index + 1,
            _ => index += 1,
        }
    }
    chars.len()
}

/// Drop E400/E000 escape pairs (lead + following char) so the finish-pass
/// leak probe sees only LIVE markers: since rubash#843 an escaped marker
/// codepoint in the output is restored user data (`${v/b/$'\uE312'}` emits
/// U+E312), not a decode failure. A trailing lead with no payload is
/// skipped with the pair.
#[cfg(debug_assertions)]
pub(in crate::executor::expand_braced_replacement) fn strip_escape_pairs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == crate::executor::markers::LITERAL_CHAR_ESCAPE
            || ch as u32 == crate::executor::markers::RAW_BYTE_MARKER_ESCAPE
        {
            chars.next();
            continue;
        }
        out.push(ch);
    }
    out
}
