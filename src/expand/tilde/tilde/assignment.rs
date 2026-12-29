use super::QUOTED_ASSIGNMENT_VALUE;
use std::collections::HashMap;
use std::hash::BuildHasher;

pub fn expand_assignment_value<S: BuildHasher>(
    value: &str,
    env_vars: &HashMap<String, String, S>,
) -> String {
    let Some(value) = value.strip_prefix(QUOTED_ASSIGNMENT_VALUE) else {
        if !assignment_value_needs_tilde_expansion(value, true) {
            return value.to_string();
        }
        return expand_assignment_tilde_value(value, env_vars, true);
    };

    value.to_string()
}

pub fn strip_assignment_quote_marker(value: &str) -> &str {
    value.strip_prefix(QUOTED_ASSIGNMENT_VALUE).unwrap_or(value)
}

pub fn assignment_value_needs_tilde_expansion(value: &str, expand_after_colon: bool) -> bool {
    let value = strip_assignment_quote_marker(value);
    if !expand_after_colon {
        return value.starts_with('~');
    }
    if !value.contains('~') {
        return false;
    }
    // GNU expands every UNQUOTED `~` that starts an assignment value or
    // follows an UNQUOTED `:` — `~user` included (subst.c:11410-11460
    // internal_tilde tracking in expand_word_internal's W_ASSIGNMENT
    // walk). A `:` inside a quoted span does not arm a new segment, and
    // a segment that opens with a quote character has no tilde prefix to
    // expand (rubash#1463: `a=~/x:'q'` expands the first segment only,
    // `b='q':~/x` the second). The expansion pass itself keeps anything
    // the passwd lookup cannot resolve verbatim (the GNU
    // savestring(filename) fallback), so a generous predicate never
    // turns a `~user` assignment into a literal by accident.
    assignment_tilde_segments(value)
        .iter()
        .any(|segment| segment.starts_with('~'))
}

/// Split an assignment value at its UNQUOTED `:` boundaries for the
/// tilde pass. Quote state is tracked over every spelling a quote can
/// take by the time a value reaches this layer: the raw `'`/`"`
/// characters, the \x17/\x18 DATA carriers parameter_words substitutes
/// for quotes inside `${...}` words, and the assignment-hoist sentinels
/// (ASSIGN_DATA_SQUOTE / ASSIGN_DATA_DQUOTE / ASSIGN_HOISTED_SQUOTE).
/// A real backslash escapes the next character; `$(...)` and `` `...` ``
/// units are skipped whole (parse.y:4451 parse_comsub — their interiors,
/// colons included, belong to the inner parse). Segments keep their
/// quote characters: a segment-initial quote simply fails the `~`
/// prefix test, and a quote INSIDE a segment rides along into
/// expand_tilde_segment, whose user-name lookup then fails exactly like
/// GNU's (`a=~'q'` keeps `~'q'`, dequoted later to `~q`).
fn assignment_tilde_segments(value: &str) -> Vec<&str> {
    let chars: Vec<char> = value.chars().collect();
    let byte_offsets: Vec<usize> = value
        .char_indices()
        .map(|(offset, _)| offset)
        .chain([value.len()])
        .collect();
    let mut segments = Vec::new();
    let mut in_sq = false;
    let mut in_dq = false;
    let mut escaped = false;
    let mut start = 0usize;
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        match ch {
            '\\' if !in_sq => escaped = true,
            '\''
            | crate::executor::markers::DATA_SQUOTE
            | crate::executor::markers::ASSIGN_DATA_SQUOTE
            | crate::executor::markers::ASSIGN_HOISTED_SQUOTE
                if !in_dq =>
            {
                in_sq = !in_sq;
            }
            '"'
            | crate::executor::markers::DATA_DQUOTE
            | crate::executor::markers::ASSIGN_DATA_DQUOTE
                if !in_sq =>
            {
                in_dq = !in_dq;
            }
            '$' if !in_sq && !in_dq && chars.get(index + 1) == Some(&'(') => {
                index = crate::lexer::skip_parenthesized_unit_corrected(&chars, index + 1)
                    .unwrap_or(chars.len());
                continue;
            }
            '`' if !in_sq && !in_dq => {
                index += 1;
                while index < chars.len() {
                    let unit_ch = chars[index];
                    index += 1;
                    if unit_ch == '\\' && index < chars.len() {
                        index += 1;
                    } else if unit_ch == '`' {
                        break;
                    }
                }
                continue;
            }
            ':' if !in_sq && !in_dq => {
                segments.push(&value[byte_offsets[start]..byte_offsets[index]]);
                start = index + 1;
            }
            _ => {}
        }
        index += 1;
    }
    segments.push(&value[byte_offsets[start]..]);
    segments
}

/// rubash#1463 route (b): rewrite the RAW assignment RHS, expanding only
/// the tilde prefixes that are unquoted in the raw text (at the value
/// start or right after an unquoted `:` — GNU subst.c:11410-11460
/// internal_tilde_assignment / tilde.c tilde_expand_word). The lexer
/// dequotes a pure assignment word before the executor sees it, leaving
/// only a whole-value QUOTED marker, so the per-segment quote state the
/// tilde decision needs survives solely in the raw RHS the parser kept
/// (`CommandNode::assignment_raws`). Returns the rewritten raw RHS when
/// at least one prefix expanded; `None` when nothing may change (the
/// caller then keeps the existing marker-suppressed behavior).
///
/// Safety rails: a prefix is rewritten only when it is plain text
/// (`~` plus `[A-Za-z0-9_.+-]*`, covering `~`, `~user`, `~+`/`-`/`~+N`)
/// up to `/`, an unquoted `:`, or the end of the RHS — `~$u` and quoted
/// or escaped prefixes stay verbatim (rubash#1417) — and only when the
/// resolved directory text carries no character the re-lexing of the
/// rewritten raw word could reinterpret (whitespace, quotes, `$`,
/// backslash, backtick).
pub fn expand_unquoted_tildes_in_raw_assignment_rhs<S: BuildHasher>(
    raw_rhs: &str,
    env_vars: &HashMap<String, String, S>,
) -> Option<String> {
    let chars: Vec<char> = raw_rhs.chars().collect();
    let mut out = String::with_capacity(raw_rhs.len());
    let mut index = 0usize;
    let mut changed = false;
    let mut segment_start = true;
    while index < chars.len() {
        let ch = chars[index];
        if segment_start && ch == '~' {
            // Probe = `~` plus plain name characters, stopping at `/`,
            // `:` or any byte that makes the prefix non-plain.
            let mut end = index + 1;
            while end < chars.len()
                && (chars[end].is_ascii_alphanumeric()
                    || matches!(chars[end], '_' | '.' | '+' | '-'))
            {
                end += 1;
            }
            let plain_prefix = end >= chars.len() || matches!(chars[end], '/' | ':');
            if plain_prefix {
                let probe: String = chars[index..end].iter().collect();
                let resolved = expand_tilde_segment(&probe, env_vars);
                if resolved != probe
                    && !resolved.chars().any(|c| {
                        c.is_whitespace() || matches!(c, '\'' | '"' | '\\' | '$' | '`' | '~')
                    })
                {
                    out.push_str(&resolved);
                    index = end;
                    changed = true;
                    segment_start = false;
                    continue;
                }
            }
            out.push(ch);
            index += 1;
            segment_start = false;
            continue;
        }
        segment_start = false;
        match ch {
            ':' => {
                out.push(ch);
                index += 1;
                segment_start = true;
            }
            '\\' => {
                out.push(ch);
                index += 1;
                if index < chars.len() {
                    out.push(chars[index]);
                    index += 1;
                }
            }
            '\'' => {
                // Single-quoted span (verbatim to the next `'`; backslash
                // is literal there) or ANSI-C span when the quote follows
                // a `$` (backslash escapes the next character there).
                let ansi_c = out.ends_with('$');
                out.push(ch);
                index += 1;
                while index < chars.len() {
                    let inner = chars[index];
                    out.push(inner);
                    index += 1;
                    if ansi_c && inner == '\\' && index < chars.len() {
                        out.push(chars[index]);
                        index += 1;
                    } else if inner == '\'' {
                        break;
                    }
                }
            }
            '"' | '`' => {
                let close = ch;
                out.push(ch);
                index += 1;
                while index < chars.len() {
                    let inner = chars[index];
                    out.push(inner);
                    index += 1;
                    if inner == '\\' && index < chars.len() {
                        out.push(chars[index]);
                        index += 1;
                    } else if inner == close {
                        break;
                    }
                }
            }
            '$' if chars.get(index + 1) == Some(&'(') || chars.get(index + 1) == Some(&'{') => {
                // Substitution unit: verbatim through its matching close
                // (quote- and nesting-aware enough for span skipping; a
                // `:` or `~` inside is the substitution's own grammar).
                let open = chars[index + 1];
                let close = if open == '(' { ')' } else { '}' };
                let mut depth = 0usize;
                while index < chars.len() {
                    let inner = chars[index];
                    out.push(inner);
                    index += 1;
                    match inner {
                        '\\' => {
                            if index < chars.len() {
                                out.push(chars[index]);
                                index += 1;
                            }
                        }
                        '\'' | '"' | '`' => {
                            let quote = inner;
                            while index < chars.len() {
                                let q = chars[index];
                                out.push(q);
                                index += 1;
                                if q == '\\' && index < chars.len() {
                                    out.push(chars[index]);
                                    index += 1;
                                } else if q == quote {
                                    break;
                                }
                            }
                        }
                        c if c == open => depth += 1,
                        c if c == close => {
                            depth = depth.saturating_sub(1);
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {
                out.push(ch);
                index += 1;
            }
        }
    }
    changed.then_some(out)
}

mod segment_expand;
pub(crate) use segment_expand::expand_tilde_segment;
pub use segment_expand::{expand_assignment_tilde_value, expand_assignment_value_protected};
