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
/// Bodies of the `$((...))` arithmetic expansions in `word` that a
/// pure probe may evaluate: parens are balance-matched the way
/// parse.y:3877 parse_matched_pair matches an arithmetic span, and
/// bodies containing a command substitution are excluded (evaluating
/// them would run the substitution — a side effect a probe must not
/// have; subst.c:7143 command_substitute runs as the walk reaches it).
pub(super) fn speculative_arithmetic_bodies(word: &str) -> Vec<String> {
    let bytes = word.as_bytes();
    let mut bodies = Vec::new();
    let mut i = 0usize;
    while i + 2 < bytes.len() {
        if bytes[i] == b'$' && bytes[i + 1] == b'(' && bytes[i + 2] == b'(' {
            let mut depth = 0i32;
            let mut j = i + 1;
            let mut end = None;
            while j < bytes.len() {
                match bytes[j] {
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            end = Some(j);
                            break;
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            let Some(end) = end else { break };
            if end >= i + 4 {
                let body = &word[i + 3..end - 1];
                if !body.contains("$(") && !body.contains('`') {
                    bodies.push(body.to_string());
                }
            }
            i = end + 1;
        } else {
            i += 1;
        }
    }
    bodies
}

/// True when `word` (raw source text when available) carries a glob
/// metacharacter outside any quoting — the failglob risk shape. A
/// quoted metachar is a false hit, which only costs the concurrent
/// fast path its admission.
pub(in crate::executor) fn word_has_unquoted_glob_meta(word: &str) -> bool {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for ch in word.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if !in_single => escaped = true,
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '*' | '?' | '[' if !in_single && !in_double => return true,
            _ => {}
        }
    }
    false
}

/// Blank out (position-preserving) the spans of `word` whose `${...}`
/// fragments are NOT expansions of the current shell: `$( )` command
/// substitutions and backtick substitutions (their fragments belong to
/// the substitution child, subst.c:7143 command_substitute) and
/// single-quoted regions (no expansion at all). `$(( ))` arithmetic is
/// NOT masked — its fragments expand in the current shell. Used by the
/// parameter-assignment pre-scan (rubash#1542).
pub(super) fn mask_nonlocal_expansion_spans(word: &str) -> String {
    let chars: Vec<char> = word.chars().collect();
    let mut out: Vec<char> = chars.clone();
    let mut index = 0usize;
    let mut in_double = false;
    while index < chars.len() {
        match chars[index] {
            '\\' => {
                index += 2;
                continue;
            }
            '"' => {
                in_double = !in_double;
                index += 1;
            }
            '\'' if !in_double => {
                // Single-quoted region: blank through the closing quote.
                let start = index;
                index += 1;
                while index < chars.len() && chars[index] != '\'' {
                    index += 1;
                }
                let end = (index + 1).min(chars.len());
                for slot in &mut out[start..end] {
                    *slot = ' ';
                }
                index = end;
            }
            '`' => {
                let start = index;
                index += 1;
                while index < chars.len() && chars[index] != '`' {
                    if chars[index] == '\\' {
                        index += 1;
                    }
                    index += 1;
                }
                let end = (index + 1).min(chars.len());
                for slot in &mut out[start..end] {
                    *slot = ' ';
                }
                index = end;
            }
            '$' if chars.get(index + 1) == Some(&'(') && chars.get(index + 2) != Some(&'(') => {
                if let Some(end) =
                    crate::lexer::skip_parenthesized_unit_corrected(&chars, index + 1)
                {
                    for slot in &mut out[index..end] {
                        *slot = ' ';
                    }
                    index = end;
                } else {
                    index += 1;
                }
            }
            _ => {
                index += 1;
            }
        }
    }
    out.into_iter().collect()
}
