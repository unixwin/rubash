//! Word-scanning and quoting helpers for parameter error pre-scans.

use super::*;

/// Recognize `=` / `:=` whose parameter name is a bare special parameter
/// (`!`, `@`, `*`). GNU subst.c parameter_brace_expand treats these like
/// positional parameters for the assignment operators (subst.c:10404 reports
/// "$%s: cannot assign in this way" for them); plain variable names and
/// numeric positionals are handled by parse_parameter_assignment_operator.
pub(super) fn parse_special_assignment_operator(inner: &str) -> Option<(&str, bool)> {
    if let Some((name, _)) = inner.split_once(":=") {
        if matches!(name, "!" | "@" | "*") {
            return Some((name, true));
        }
    }
    if let Some((name, _)) = inner.split_once('=') {
        if matches!(name, "!" | "@" | "*") {
            return Some((name, false));
        }
    }
    None
}

/// Split a leading `name[subscript]` array-element reference out of a
/// `${...}` parameter body, returning `(base_name, subscript)`; text after
/// the closing `]` (an operator suffix) is ignored because GNU
/// parameter_brace_expand evaluates the subscript before the operator.
/// Nested subscripts are left to the real evaluator.
pub(super) fn split_leading_array_ref(name: &str) -> Option<(&str, &str)> {
    let open = name.find('[')?;
    let base = &name[..open];
    if !is_shell_name(base) {
        return None;
    }
    // The closing `]` is skipsubscript's (subst.c:2186, flags 0 — the
    // shared scan in arrays/storage.rs): a quoted `]` inside the
    // subscript (`m['x]y']`) is data, not the closer (rubash#2605
    // round 3; the naive first-`]` hunt split the key at `'x`).
    let close = skipsubscript_close(name.as_bytes(), open)?;
    let subscript = &name[open + 1..close];
    if subscript.contains('[') {
        return None;
    }
    Some((base, subscript))
}

/// The subscript text of the leading `name[...]` reference of a
/// `${...}` parameter body, if it has one; text after the closing
/// `]` (an operator suffix) is ignored because GNU
/// parameter_brace_expand evaluates the subscript before the
/// operator. Unlike `split_leading_array_ref`, a subscript that
/// itself contains `[` (a nested subscript) is kept — the closing
/// `]` is skipsubscript's, which nests brackets and treats
/// `${...}` units as indivisible. An optional `!` (indirect) or
/// `#` (length) prefix is skipped: both forms still expand the
/// subscript during the fetch.
pub(super) fn leading_reference_subscript(inner: &str) -> Option<&str> {
    let body = inner.strip_prefix(['!', '#']).unwrap_or(inner);
    let open = body.find('[')?;
    let head = &body[..open];
    // GNU arrayfunc.c:1297-1313 `tokenize_array_reference` requires
    // the base before `[` to pass `valid_identifier` — a digit base
    // (`${1[...]}`) or a special-parameter base (`${@[0]}`) is a bad
    // substitution, not a reference whose subscript is expanded, so
    // only an identifier base descends (the malformed arm owns the
    // rest and the real expansion reports it).
    if !is_shell_name(head) {
        return None;
    }
    let close = skipsubscript_close(body.as_bytes(), open)?;
    Some(&body[open + 1..close])
}

/// A subscript that is a clean decimal integer literal (`-3`, `0`, `42`,
/// `+7`): evaluating it through evalexp reads no variable, draws no RNG
/// and writes nothing, so its value is decidable without evaluation.
/// Multi-digit forms with a leading zero are excluded — shell arithmetic
/// reads those as octal (`08` is an evalexp error), not as the decimal
/// value written here — as is anything carrying names, expansions or
/// operators (rubash#2527).
pub(super) fn clean_integer_literal_subscript(key: &str) -> Option<i128> {
    let key = key.trim();
    let (sign, digits) = match key.strip_prefix('-') {
        Some(rest) => (-1i128, rest),
        None => (1i128, key.strip_prefix('+').unwrap_or(key)),
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if digits.len() > 1 && digits.starts_with('0') {
        return None;
    }
    digits.parse::<i128>().ok().map(|value| sign * value)
}

/// Byte length of the parameter-reference portion of a `${...}` body,
/// mirroring GNU `subst.c:791 string_extract` with `SX_VARNAME` as called
/// from `parameter_brace_expand` (`subst.c:9807`, delimiter set
/// `#%^,:-=?+/@}`): the reference ends at the first unescaped operator
/// character, and a well-formed `[...]` subscript group is skipped as
/// part of the reference (`subst.c:812-818`, `skipsubscript` + the
/// `string[ni] == RBRACK` check). Brackets *after* the operator are
/// pattern/replacement text, never a subscript — `${line#[[:space:]]}`
/// references `line` (rubash#311), and `${a[5]#z}` references the
/// element `a[5]`, not an array named `a[5]#z`.
pub(super) fn parameter_reference_len(body: &str) -> usize {
    const OPERATOR_SET: &[u8] = b"#%^,:-=?+/@}";
    let bytes = body.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        let ch = bytes[index];
        if ch == b'\\' {
            if index + 1 < bytes.len() {
                index += 1;
            } else {
                break;
            }
        } else if ch == b'[' {
            // skipsubscript (subst.c:816): the shared flags-0 scan
            // (arrays/storage.rs `skipsubscript_close`) — quoted
            // spans, backquote spans and `$(...)` / `${...}`
            // constructs are units, so a quoted `]` (`m['x]y']`) does
            // not close the group early; an unterminated group leaves
            // the `[` as ordinary reference text (string[ni] != ']'
            // in string_extract, subst.c:817-818).
            if let Some(closed) = skipsubscript_close(bytes, index) {
                index = closed;
            }
        } else if OPERATOR_SET.contains(&ch) {
            break;
        }
        index += 1;
    }
    index
}

pub(super) fn next_quoted_parameter_expansion_start_in_context(
    text: &str,
    mut in_double: bool,
) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        let ch = bytes[index];
        match ch {
            b'\\' => {
                // Escaped pair: \$ / \` / \} never opens a span here.
                index += 2;
            }
            0x11 => {
                // Protected glob marker plus the guarded character.
                index += 2;
            }
            0x13 | 0x14 | 0x17 | 0x18 | 0x1a | 0x1f => {
                // Legacy data markers: literal data, never delimiters.
                index += 1;
            }
            b'\'' if !in_double => {
                index += 1;
                while index < bytes.len() && bytes[index] != b'\'' {
                    index += 1;
                }
                index += 1;
            }
            b'$' if bytes.get(index + 1) == Some(&b'\'') && !in_double => {
                // ANSI-C string: backslash escapes carry through the span.
                index += 2;
                while index < bytes.len() {
                    if bytes[index] == b'\\' {
                        index += 2;
                        continue;
                    }
                    if bytes[index] == b'\'' {
                        index += 1;
                        break;
                    }
                    index += 1;
                }
            }
            b'$' if bytes.get(index + 1) == Some(&b'{') => return Some(index),
            b'$' if bytes.get(index + 1) == Some(&b'(') => {
                // $(...) body: a separate command source with its own scan.
                index += 2;
                let mut depth = 1usize;
                let mut single = false;
                let mut double = false;
                while index < bytes.len() {
                    let current = bytes[index];
                    if current == b'\\' && !single {
                        index += 2;
                        continue;
                    }
                    match current {
                        b'\'' if !double => single = !single,
                        b'"' if !single => double = !double,
                        b'(' if !single && !double => depth += 1,
                        b')' if !single && !double => {
                            depth -= 1;
                            if depth == 0 {
                                index += 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                    index += 1;
                }
            }
            b'`' => {
                // Backtick body: the dequoter copies it verbatim, so its
                // `${` belongs to the inner command (quote.tests:117).
                index += 1;
                while index < bytes.len() {
                    if bytes[index] == b'\\' {
                        index += 2;
                        continue;
                    }
                    if bytes[index] == b'`' {
                        index += 1;
                        break;
                    }
                    index += 1;
                }
            }
            b'"' => {
                in_double = !in_double;
                index += 1;
            }
            _ => {
                index += 1;
            }
        }
    }
    None
}

#[path = "scan_masks.rs"]
mod scan_masks;

pub(in crate::executor) use scan_masks::word_has_unquoted_glob_meta;
pub(super) use scan_masks::{mask_nonlocal_expansion_spans, speculative_arithmetic_bodies};
