//! Word-level arithmetic-probe, glob-meta, and nonlocal-span masking helpers.

/// Bodies of the `$((...))` arithmetic expansions in `word` that a
/// pure probe may evaluate: parens are balance-matched the way
/// parse.y:3877 parse_matched_pair matches an arithmetic span, and
/// bodies containing a command substitution are excluded (evaluating
/// them would run the substitution — a side effect a probe must not
/// have; subst.c:7143 command_substitute runs as the walk reaches it).
pub(in crate::executor::parameter_errors) fn speculative_arithmetic_bodies(
    word: &str,
) -> Vec<String> {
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
pub(in crate::executor::parameter_errors) fn mask_nonlocal_expansion_spans(word: &str) -> String {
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
