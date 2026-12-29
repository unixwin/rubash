use crate::parser::QuoteKind;

pub(in crate::executor::conditional) fn contains_extglob_pattern(pattern: &str) -> bool {
    let bytes = pattern.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i + 1] == b'(' && matches!(bytes[i], b'@' | b'*' | b'+' | b'?' | b'!') {
            return true;
        }
        i += 1;
    }
    false
}

/// Whether the raw spelling of a `[[ == ]]` / `[[ != ]]` RHS carries an
/// extglob group operator in an unquoted span. GNU forces
/// `extended_glob = 1` for the conditional pattern test
/// (execute_cmd.c:4116-4118) and expands the RHS with mode 1
/// (execute_cmd.c:4068), so quoting inside a group only makes the quoted
/// characters literal — the group itself stays live, with or without
/// `shopt extglob`. The cooked pattern cannot carry this decision (a
/// fully quoted `"@(a)"` cooks to text shaped like a group), so the raw
/// spelling is scanned: nested expansion bodies, backslash escapes and
/// quoted spans are skipped as units, and only an operator character met
/// in the remaining unquoted text counts.
pub(in crate::executor::conditional) fn raw_rhs_has_unquoted_extglob_group(raw: &str) -> bool {
    if !contains_extglob_pattern(raw) {
        return false;
    }
    if !raw
        .as_bytes()
        .iter()
        .any(|&b| matches!(b, b'\\' | b'$' | b'\'' | b'"' | b'`'))
    {
        return true;
    }
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        if let Some(next) = crate::parser::pathname_pattern::skip_nested_expansion(&chars, index) {
            index = next;
            continue;
        }
        if chars[index] == '\\' {
            index += 2;
            continue;
        }
        if let Some((_, _, end)) = raw_quote_at(&chars, index) {
            index = end + 1;
            continue;
        }
        if matches!(chars[index], '@' | '*' | '+' | '?' | '!') && chars.get(index + 1) == Some(&'(')
        {
            return true;
        }
        index += 1;
    }
    false
}

pub(in crate::executor::conditional) fn raw_quote_at(
    chars: &[char],
    start: usize,
) -> Option<(QuoteKind, usize, usize)> {
    let (kind, opener_len, terminator) = match chars.get(start)? {
        '$' if chars.get(start + 1) == Some(&'\'') => (QuoteKind::AnsiC, 2, '\''),
        '$' if chars.get(start + 1) == Some(&'"') => (QuoteKind::Locale, 2, '"'),
        '\'' => (QuoteKind::Single, 1, '\''),
        '"' => (QuoteKind::Double, 1, '"'),
        _ => return None,
    };

    let mut index = start + opener_len;
    while index < chars.len() {
        // GNU parse.y skip_double_quoted (via parse_matched_pair,
        // parse.y:5416-5432): inside `"..."` a substitution unit owns its
        // own quoting — `$(` takes parse_comsub/parse_matched_pair, `${`
        // takes parse_matched_pair, and a backquote opens backquote mode
        // — so an inner `"` never ends the span. The case side's
        // quoted_case_pattern_end already skips these units (rubash#259);
        // without the skip here, `"$(echo "x")"` truncated at the inner
        // quote and the comsub looked unclosed (rubash#2981).
        if terminator == '"' {
            if let Some(next) = crate::parser::pathname_pattern::skip_nested_expansion(chars, index)
            {
                index = next;
                continue;
            }
        }
        if chars[index] == '\\' && terminator != '\'' {
            index += 2;
            continue;
        }
        if chars[index] == terminator {
            return Some((kind, opener_len, index));
        }
        index += 1;
    }

    None
}

/// pathexp.c:135 ere_char — POSIX ERE characters that must be
/// backslash-quoted to match themselves.
pub(in crate::executor::conditional) fn ere_char(c: char) -> bool {
    matches!(
        c,
        '.' | '[' | '\\' | '(' | ')' | '*' | '+' | '?' | '{' | '|' | '^' | '$'
    )
}

/// pathexp.c:212 quote_string_for_globbing under QGLOB_REGEXP|QGLOB_CTLESC.
/// `marked` pairs each expanded character with a quoted flag standing in
/// for a CTLESC prefix:
/// - quoted ere_char -> `\c`; any other quoted char -> `c` bare
///   (pathexp.c:243-259).
/// - unquoted `[` opens a bracket expression whose members are scanned
///   with the bracket rules: a quoted member emits bare, `[:.:]`,
///   `[=.=]`, `[...]` spans are recognized, and an unterminated bracket
///   rescans the `[` as an ordinary character (pathexp.c:275-360).
/// - an unquoted backslash (e.g. from variable expansion) passes through
///   untouched (pathexp.c:390-393).
pub(in crate::executor::conditional) fn quote_marked_chars_for_regexp(
    marked: &[(char, bool)],
) -> String {
    fn unquoted(marked: &[(char, bool)], j: usize, c: char) -> bool {
        marked.get(j).is_some_and(|&(mc, q)| !q && mc == c)
    }
    let mut out = String::new();
    let mut i = 0usize;
    'outer: while i < marked.len() {
        let (c, quoted) = marked[i];
        if quoted {
            if ere_char(c) {
                out.push('\\');
            }
            out.push(c);
            i += 1;
            continue;
        }
        if c == '[' {
            out.push('[');
            let save_out = out.len();
            let mut j = i + 1;
            let save_i = j;
            let mut cclass = false;
            let mut equiv = false;
            let mut collsym = false;
            let mut c = marked.get(j).copied();
            j += 1;
            if c == Some(('^', false)) {
                out.push('^');
                c = marked.get(j).copied();
                j += 1;
            }
            if c == Some((']', false)) {
                out.push(']');
                c = marked.get(j).copied();
                j += 1;
            }
            let mut terminated = false;
            let mut abort = false;
            loop {
                let Some((cc, q)) = c else {
                    // c == 0 as the first member: GNU goto endpat — the
                    // pattern simply ends (leaving the stray `[`).
                    abort = true;
                    break;
                };
                if q {
                    // CTLESC <member>: emit the member bare.
                    out.push(cc);
                } else if cc == '[' && unquoted(marked, j, ':') {
                    out.push('[');
                    out.push(':');
                    j += 1;
                    cclass = true;
                } else if cclass && cc == ':' && unquoted(marked, j, ']') {
                    out.push(':');
                    out.push(']');
                    j += 1;
                    cclass = false;
                } else if cc == '[' && unquoted(marked, j, '=') {
                    out.push('[');
                    out.push('=');
                    j += 1;
                    if unquoted(marked, j, ']') {
                        out.push(']');
                        j += 1;
                    }
                    equiv = true;
                } else if equiv && cc == '=' && unquoted(marked, j, ']') {
                    out.push('=');
                    out.push(']');
                    j += 1;
                    equiv = false;
                } else if cc == '[' && unquoted(marked, j, '.') {
                    out.push('[');
                    out.push('.');
                    j += 1;
                    if unquoted(marked, j, ']') {
                        out.push(']');
                        j += 1;
                    }
                    collsym = true;
                } else if collsym && cc == '.' && unquoted(marked, j, ']') {
                    out.push('.');
                    out.push(']');
                    j += 1;
                    collsym = false;
                } else {
                    out.push(cc);
                }
                c = marked.get(j).copied();
                j += 1;
                match c {
                    Some((']', false)) => {
                        terminated = true;
                        break;
                    }
                    None => break,
                    _ => {}
                }
            }
            if abort {
                break 'outer;
            }
            if !terminated {
                // Rescan without the bracket interpretation: the `[`
                // stays emitted and its members are reprocessed through
                // the ordinary quoting rules.
                out.truncate(save_out);
                i = save_i;
                continue 'outer;
            }
            out.push(']');
            i = j;
            continue 'outer;
        }
        // Ordinary character (including an unquoted `\`, which is data
        // in ERE quoting mode).
        out.push(c);
        i += 1;
    }
    out
}
