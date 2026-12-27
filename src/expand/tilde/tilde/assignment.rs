use super::{passwd_home_for_user, special_tilde_expansion, tilde_home, QUOTED_ASSIGNMENT_VALUE};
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

pub fn expand_assignment_tilde_value<S: BuildHasher>(
    value: &str,
    env_vars: &HashMap<String, String, S>,
    expand_after_colon: bool,
) -> String {
    if !expand_after_colon {
        return expand_tilde_segment(value, env_vars);
    }

    assignment_tilde_segments(value)
        .into_iter()
        .map(|segment| expand_tilde_segment(segment, env_vars))
        .collect::<Vec<_>>()
        .join(":")
}

/// The rewalk-safe twin of [`expand_assignment_value`], for callers
/// that feed the tilde-expanded value through a SECOND expansion walk
/// (the two-pass assignment expanders). GNU runs the tilde pass
/// INSIDE the one word walk and joins the result as a quoted string
/// (subst.c:11497-11512 expand_word_internal case '~' +
/// subst.c:11862 add_quoted_string), so resolved tilde text is never
/// rescanned for `$`, backticks or escapes. A two-pass rewrite that
/// substitutes the resolved text into the string the walker then
/// scans breaks that invariant — a `$x` inside $HOME was
/// parameter-expanded a second time (rubash#2651). Here each
/// segment's RESOLVED PREFIX is carrier-encoded as data
/// ([`protect_assignment_tilde_result`]) while the segment's raw
/// tail — the original text after the tilde prefix — stays live for
/// the walker, the same split the word path makes with
/// `tilde_prefix_split` + `expand_word(remainder)`.
pub fn expand_assignment_value_protected<S: BuildHasher>(
    value: &str,
    env_vars: &HashMap<String, String, S>,
) -> String {
    let value = strip_assignment_quote_marker(value);
    if !assignment_value_needs_tilde_expansion(value, true) {
        return value.to_string();
    }
    assignment_tilde_segments(value)
        .into_iter()
        .map(|segment| expand_tilde_segment_protected(segment, env_vars))
        .collect::<Vec<_>>()
        .join(":")
}

fn expand_tilde_segment_protected<S: BuildHasher>(
    segment: &str,
    env_vars: &HashMap<String, String, S>,
) -> String {
    let Some(rest) = segment.strip_prefix('~') else {
        return segment.to_string();
    };

    if rest.is_empty() || rest.starts_with('/') {
        // Same $HOME glue as expand_tilde_segment (tilde.c:304-317):
        // the resolved home is protected, the `/...` tail stays live.
        return match tilde_home(env_vars) {
            Some(home) => format!("{}{}", protect_assignment_tilde_result(&home), rest),
            None => segment.to_string(),
        };
    }

    // Special prefixes (`~+`, `~-`, `~N`): the expansion replaces the
    // head (up to the first `/`); resolve the head alone so its tail
    // keeps the original text's liveness.
    if let Some(expanded) = special_tilde_expansion(segment, env_vars) {
        return match expanded {
            Some(_) => {
                let (head, tail) = match segment.find('/') {
                    Some(index) => (&segment[..index], &segment[index..]),
                    None => (segment, ""),
                };
                match special_tilde_expansion(head, env_vars) {
                    Some(Some(value)) => {
                        format!("{}{}", protect_assignment_tilde_result(&value), tail)
                    }
                    _ => segment.to_string(),
                }
            }
            None => segment.to_string(),
        };
    }

    let (user, tail) = match rest.find('/') {
        Some(index) => (&rest[..index], Some(&rest[index..])),
        None => (rest, None),
    };
    match passwd_home_for_user(user, env_vars) {
        Some(home) => format!(
            "{}{}",
            protect_assignment_tilde_result(&home),
            tail.unwrap_or("")
        ),
        None => segment.to_string(),
    }
}

/// Encode a resolved tilde prefix so a subsequent expansion walk
/// treats every byte as data: `$`, backtick and backslash take the
/// DATA carriers the walkers restore verbatim, quotes take the DATA
/// quote carriers (a raw quote would flip the walker's quote state),
/// and glob metacharacters take CTLESC, the glob layer's data mark,
/// which the assignment pipeline's dequote strips like any quoted
/// glob mark from the lexer. This is add_quoted_string's guarantee
/// (subst.c:11862) expressed in the carrier set a rewalk honors;
/// [`protect_tilde_prefix`] covers only the output-side subset
/// (IFS + glob) because its prefix never re-enters a walker.
fn protect_assignment_tilde_result(value: &str) -> String {
    let mut output = String::with_capacity(value.len() + 4);
    for ch in value.chars() {
        match ch {
            '$' => output.push(crate::executor::markers::DATA_DOLLAR),
            '`' => output.push(crate::executor::markers::DATA_BACKTICK),
            '\\' => output.push(crate::executor::markers::DATA_BACKSLASH),
            '"' => output.push(crate::executor::markers::DATA_DQUOTE),
            '\'' => output.push(crate::executor::markers::DATA_SQUOTE),
            '*' | '?' | '[' => {
                output.push(crate::executor::markers::CTLESC);
                output.push(ch);
            }
            _ => output.push(ch),
        }
    }
    output
}

pub(crate) fn expand_tilde_segment<S: BuildHasher>(
    segment: &str,
    env_vars: &HashMap<String, String, S>,
) -> String {
    let Some(rest) = segment.strip_prefix('~') else {
        return segment.to_string();
    };

    if rest.is_empty() || rest.starts_with('/') {
        // GNU glue_prefix_and_suffix (tilde.c:304-317): the $HOME prefix
        // glues even when it is the empty string — `HOME=; a=~/x` binds
        // "/x", not the verbatim word. Only a missing fallback (no HOME and
        // no passwd stand-in) leaves the segment verbatim.
        return match tilde_home(env_vars) {
            Some(home) => format!("{home}{rest}"),
            None => segment.to_string(),
        };
    }

    // GNU general.c:1120 bash_special_tilde_expansions: an assignment
    // segment takes the same special prefixes as a plain word
    // (`x=~+1`, `PATH=~-0:$PATH`, `v=~+1:~-1`).
    if let Some(expanded) = special_tilde_expansion(segment, env_vars) {
        return match expanded {
            Some(value) => value,
            None => segment.to_string(),
        };
    }

    // GNU lib/tilde/tilde.c:361-410: `~user[/rest]` resolves through
    // getpwnam. Within an assignment segment the user name ends at `/`
    // (the PATH-style `:` split already happened in
    // expand_assignment_tilde_value); an unresolvable user keeps the
    // segment verbatim.
    let (user, tail) = match rest.find('/') {
        Some(index) => (&rest[..index], Some(&rest[index..])),
        None => (rest, None),
    };
    match passwd_home_for_user(user, env_vars) {
        Some(home) => match tail {
            Some(tail) => format!("{home}{tail}"),
            None => home,
        },
        None => segment.to_string(),
    }
}
