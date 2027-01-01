//! Cursor-based quote, backtick, ANSI-C, and braced-parameter helpers.

use super::*;

/// Cursor form of `copy_single_quoted_raw`: copy through the closing `'`.
pub(super) fn copy_single_quoted_raw_cursor(out: &mut String, rest: &str) -> usize {
    let bytes = rest.as_bytes();
    match bytes.iter().position(|&b| b == b'\'') {
        Some(pos) => {
            out.push_str(&rest[..=pos]);
            pos + 1
        }
        None => {
            out.push_str(rest);
            rest.len()
        }
    }
}

/// Cursor form of `copy_ansi_c_single_quoted_raw`: `\\` pairs are copied
/// through, an unescaped `'` closes.
pub(super) fn copy_ansi_c_single_quoted_raw_cursor(out: &mut String, rest: &str) -> usize {
    let bytes = rest.as_bytes();
    let mut idx = 0usize;
    let mut escaped = false;
    while idx < bytes.len() {
        let b = bytes[idx];
        if escaped {
            escaped = false;
            idx += 1;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            idx += 1;
            continue;
        }
        if b == b'\'' {
            idx += 1;
            break;
        }
        idx += 1;
    }
    out.push_str(&rest[..idx]);
    idx
}

/// Cursor form of `copy_double_quoted_raw`: copy through the closing `"`,
/// honoring `\\` pairs and nested `$(...)` bodies verbatim.
pub(super) fn copy_double_quoted_raw_cursor(out: &mut String, rest: &str) -> usize {
    let mut idx = 0usize;
    while let Some(ch) = rest[idx..].chars().next() {
        out.push(ch);
        idx += ch.len_utf8();
        match ch {
            '"' => return idx,
            '\\' => {
                if let Some(escaped) = rest[idx..].chars().next() {
                    out.push(escaped);
                    idx += escaped.len_utf8();
                }
            }
            '$' if rest.as_bytes().get(idx) == Some(&b'(') => {
                idx += 1;
                out.push('(');
                let consumed = copy_dollar_paren_body_raw_cursor(out, &rest[idx..]);
                idx = rest.len() - consumed.len();
            }
            '$' if rest.as_bytes().get(idx) == Some(&b'[') => {
                idx += 1;
                out.push('[');
                let (consumed, _cut) =
                    copy_dollar_bracket_body_raw_cursor(out, &rest[idx..], false);
                idx = rest.len() - consumed.len();
            }
            _ => {}
        }
    }
    idx
}

/// Cursor form of `copy_backtick_body_preserving_syntax` (rest just past the
/// opening backtick). Returns the remaining slice; the closing backtick is
/// pushed. `\`+newline (and `\`+CRLF) inside the body is elided — the one
/// place consumption is NOT verbatim, which is why this function returns the
/// remainder instead of letting callers measure `out`.
pub(super) fn copy_backtick_body_cursor<'a>(out: &mut String, rest: &'a str, dq: bool) -> &'a str {
    let bytes = rest.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        match bytes[idx] {
            b'`' => {
                out.push('`');
                return &rest[idx + 1..];
            }
            b'\\' => match bytes.get(idx + 1) {
                Some(&b'\n') => {
                    idx += 2;
                }
                // rubash#745: when the backtick sits inside a double-quoted
                // word, GNU has already consumed this escape while scanning
                // the double quotes (parse.y parse_matched_pair in the dquote
                // branch), so the body the backtick decoder sees holds a bare
                // `"`. rubash copied the body verbatim and left `\"` for the
                // backtick decoder, which keeps it — `recho "`echo \"x\"`"`
                // then printed the quotes as data.
                //
                // Only `"` is folded here: `\\` and `\$` reach the same
                // result either way (the backtick decoder strips them too),
                // while folding them twice would not.
                Some(&b'"') if dq => {
                    out.push('"');
                    idx += 2;
                }
                Some(&b'\r') if bytes.get(idx + 2) == Some(&b'\n') => {
                    idx += 3;
                }
                _ => {
                    // Backslash + following char (possibly multi-byte),
                    // pushed verbatim like the original.
                    let escaped = rest[idx + 1..].chars().next();
                    match escaped {
                        Some(ch) => {
                            out.push('\\');
                            out.push(ch);
                            idx += 1 + ch.len_utf8();
                        }
                        None => {
                            out.push('\\');
                            idx += 1;
                        }
                    }
                }
            },
            _ => {
                let start = idx;
                while idx < bytes.len() && bytes[idx] != b'`' && bytes[idx] != b'\\' {
                    idx += 1;
                }
                out.push_str(&rest[start..idx]);
            }
        }
    }
    &rest[idx..]
}

/// Cursor form of `decode_ansi_c_span` (rest just past `$'`): collect the
/// escape-honoring span, decode it, push the carrier-escaped decode, and
/// return the remainder after the closing `'`.
pub(super) fn decode_ansi_c_span_cursor<'a>(out: &mut String, rest: &'a str) -> &'a str {
    let bytes = rest.as_bytes();
    let mut quoted = String::new();
    let mut escaped = false;
    let mut idx = 0usize;
    while idx < bytes.len() {
        let b = bytes[idx];
        if escaped {
            escaped = false;
            quoted.push('\\');
            if b < 0x80 {
                quoted.push(char::from(b));
                idx += 1;
            } else if let Some(ch) = rest[idx..].chars().next() {
                quoted.push(ch);
                idx += ch.len_utf8();
            } else {
                break;
            }
            continue;
        }
        if b == b'\\' {
            escaped = true;
            idx += 1;
            continue;
        }
        if b == b'\'' {
            idx += 1;
            break;
        }
        if b < 0x80 {
            quoted.push(char::from(b));
            idx += 1;
        } else if let Some(ch) = rest[idx..].chars().next() {
            quoted.push(ch);
            idx += ch.len_utf8();
        } else {
            break;
        }
    }
    if escaped {
        quoted.push('\\');
    }
    out.push_str(&escape_decoded_ansi_c_quotes(&decode_ansi_c_quoted(
        &quoted,
    )));
    &rest[idx..]
}

/// Cursor form of `copy_braced_parameter_unquoted` (rest at the `$`).
pub(crate) fn copy_braced_parameter_unquoted_cursor<'a>(
    out: &mut String,
    rest: &'a str,
) -> &'a str {
    copy_braced_parameter_inner_cursor(out, rest, false, false)
}

/// Cursor form of `copy_braced_parameter_after_dollar` (rest at the `$`).
pub(crate) fn copy_braced_parameter_after_dollar_cursor<'a>(
    out: &mut String,
    rest: &'a str,
    posix: bool,
) -> &'a str {
    copy_braced_parameter_inner_cursor(out, rest, true, posix)
}

/// Cursor form of `copy_braced_parameter_inner` (rest at the `$`). The
/// `${...}` unit is copied verbatim; only the consumption accounting changes
/// (bytes consumed instead of chars counted).
fn copy_braced_parameter_inner_cursor<'a>(
    out: &mut String,
    rest: &'a str,
    outer_double_quote: bool,
    posix: bool,
) -> &'a str {
    // rubash#2772: a double-quoted unit re-derived under a read-time
    // extquote-off pin gets its WORD-region `$'...'` spans rewritten to
    // literal carriers before the verbatim copy below can freeze the
    // translated form in.
    if let Some((rewritten, byte_len)) = extquote_off_braced_rewrite(rest, outer_double_quote) {
        out.push_str(&rewritten);
        return &rest[byte_len..];
    }
    out.push('$');
    let rest = &rest[1..]; // past '$'
    if !rest.starts_with('{') {
        return rest; // unreachable from the dispatchers; keeps parity
    }
    let remaining = &rest[1..]; // past '{'
    if braced_body_contains_ansi_c(remaining) {
        return copy_braced_parameter_with_ansi_c_cursor(out, rest);
    }
    let mut wrapped = String::with_capacity(rest.len() + 1);
    wrapped.push('$');
    wrapped.push_str(rest);
    let context = BraceContext {
        outer_double_quote,
        posix,
        replacement_context: false,
        initial_state: DolbraceState::Param,
    };
    if let Some(scan) = scan_braced_parameter(&wrapped, context) {
        // Original counts consumed CHARS of `wrapped[..scan.end]` minus the
        // synthetic '$' and re-pushes them; the same bytes are `rest[..take]`.
        let take = scan.end.saturating_sub(1).min(rest.len());
        // The body is SOURCE text handed to the expansion stage as
        // transport without passing through the dequote walk, so the
        // walk's entry contract applies here (rubash#3816): a literal
        // byte that collides with a transport carrier is owner-tagged as
        // a raw-byte marker pair instead of riding bare. GNU read_token_word
        // routes every character of the body through got_character
        // (parse.y:5695-5700), which puts a CTLESC in front of a raw
        // CTLESC/CTLNUL byte for the same reason: the byte is data and
        // must never be read as the quoting it collides with.
        crate::lexer::ansi::push_tagged_source_span(out, &rest[..take]);
        return &rest[take..];
    }
    // Fallback: byte walk with nested `${` tracking, pushing verbatim.
    out.push('{');
    let bytes = rest.as_bytes();
    let mut idx = 1usize; // past '{'
    let mut depth = 1usize;
    while let Some(ch) = rest[idx..].chars().next() {
        crate::lexer::ansi::push_tagged_source_char(out, ch);
        idx += ch.len_utf8();
        if ch == '$' && bytes.get(idx) == Some(&b'{') {
            out.push('{');
            idx += 1;
            depth += 1;
            continue;
        }
        if ch == '}' {
            // Plain subtraction like the original fallback loop.
            depth -= 1;
            if depth == 0 {
                break;
            }
        }
    }
    &rest[idx..]
}

/// Cursor form of `copy_braced_parameter_with_ansi_c` (rest at the `{`).
fn copy_braced_parameter_with_ansi_c_cursor<'a>(out: &mut String, rest: &'a str) -> &'a str {
    out.push('{');
    let bytes = rest.as_bytes();
    let mut idx = 1usize; // past '{'
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    while let Some(ch) = rest[idx..].chars().next() {
        // Same verbatim-source entry contract as the scan path above
        // (rubash#3816 owner-tagging of literal carrier bytes).
        crate::lexer::ansi::push_tagged_source_char(out, ch);
        idx += ch.len_utf8();
        if ch == '$' && bytes.get(idx) == Some(&b'$') && !single && !double {
            out.push('$');
            idx += 1;
            continue;
        }
        // $'...' ANSI-C quoting: consume to the closing ' (honoring \').
        if ch == '$' && bytes.get(idx) == Some(&b'\'') && !single && !double {
            out.push('\'');
            idx += 1;
            let mut escaped = false;
            while let Some(sub) = rest[idx..].chars().next() {
                crate::lexer::ansi::push_tagged_source_char(out, sub);
                idx += sub.len_utf8();
                if escaped {
                    escaped = false;
                    continue;
                }
                if sub == '\\' {
                    escaped = true;
                    continue;
                }
                if sub == '\'' {
                    break;
                }
            }
            continue;
        }
        // Backslash escaping (not in single quotes)
        if ch == '\\' && !single {
            if let Some(escaped) = rest[idx..].chars().next() {
                crate::lexer::ansi::push_tagged_source_char(out, escaped);
                idx += escaped.len_utf8();
            }
            continue;
        }
        if ch == '\'' && !double {
            single = !single;
            continue;
        }
        if ch == '"' && !single {
            double = !double;
            continue;
        }
        if ch == '$' && bytes.get(idx) == Some(&b'{') && !single && !double {
            out.push('{');
            idx += 1;
            depth += 1;
            continue;
        }
        if ch == '}' && !single && !double {
            // Plain subtraction like the original.
            depth -= 1;
            if depth == 0 {
                break;
            }
        }
    }
    &rest[idx..]
}

/// Cursor form of `remove_double_quoted_into` (rest just inside the opening
/// `"`; returns the remainder just past the closing `"` or, if unterminated,
/// an empty slice). Trigger bytes inside double quotes: `"`, `$`, `\`, `'`,
/// the glob set `* ? [ ] - @ + !`, and `` ` `` when backtick bodies must be
/// preserved.
pub(crate) fn remove_double_quoted_into_cursor<'a>(
    out: &mut String,
    rest: &'a str,
    preserve_backticks: bool,
    posix: bool,
) -> (&'a str, bool) {
    let mut rest = rest;
    let mut pending_name = false;
    // rubash#2227: a `$[...]` span cut by this segment's closing quote
    // must let the caller re-emit the opening `"` (the segment becomes
    // GNU's expansion-level string, subst.c:11692-11723).
    let mut segment_cut = false;
    while !rest.is_empty() {
        let first = rest.as_bytes()[0];
        if first == b'$' {
            match rest.as_bytes().get(1) {
                Some(&b'(') => {
                    pending_name = false;
                    rest = copy_dollar_paren_substitution_cursor(&mut *out, rest);
                    continue;
                }
                Some(&b'{') => {
                    pending_name = false;
                    rest = copy_braced_parameter_after_dollar_cursor(&mut *out, rest, posix);
                    continue;
                }
                Some(&b'[') => {
                    pending_name = false;
                    let (next, cut) = copy_dollar_bracket_arithmetic_cursor(&mut *out, rest);
                    rest = next;
                    segment_cut |= cut;
                    continue;
                }
                Some(&b @ (b'?' | b'$' | b'!' | b'#' | b'-' | b'@' | b'*' | b'0'..=b'9')) => {
                    pending_name = false;
                    out.push('$');
                    out.push(char::from(b));
                    rest = &rest[2..];
                    continue;
                }
                _ => {}
            }
            // `$` with a name-start follower arms pending_name and pushes the
            // `$` raw; any other follower is a literal dollar that travels as
            // DATA_DOLLAR (GNU parse.y skip_double_quoted: `$` not starting
            // an expansion is literal).
            if rest
                .as_bytes()
                .get(1)
                .is_some_and(|&b| q22_name_start_byte(b))
            {
                pending_name = true;
                out.push('$');
                rest = &rest[1..];
            } else {
                pending_name = false;
                out.push(DATA_DOLLAR);
                rest = &rest[1..];
            }
            continue;
        }
        match first {
            b'"' => {
                if pending_name {
                    out.push(PARAM_NAME_END_MARKER);
                }
                return (&rest[1..], segment_cut);
            }
            b'`' if preserve_backticks => {
                pending_name = false;
                out.push('`');
                rest = copy_backtick_body_cursor(&mut *out, &rest[1..], true);
            }
            b'\\' => {
                pending_name = false;
                match rest.as_bytes().get(1) {
                    Some(&b @ (b'\\' | b'"' | b'$' | b'`' | b'\n')) => {
                        rest = &rest[2..];
                        if b != b'\n' {
                            match b {
                                b'$' => out.push(DATA_DOLLAR),
                                b'`' => out.push(crate::executor::markers::DATA_BACKTICK),
                                b'\\' => out.push(crate::executor::markers::DATA_BACKSLASH),
                                // De-escaped `"` travels as the data-double-
                                // quote marker (see the original's comment).
                                _ => out.push(crate::executor::markers::DATA_DQUOTE),
                            }
                        }
                    }
                    _ => {
                        out.push('\\');
                        rest = &rest[1..];
                    }
                }
            }
            b'\'' => {
                pending_name = false;
                out.push(crate::executor::markers::DATA_SQUOTE);
                rest = &rest[1..];
            }
            // rubash#4126: `]` and `-` are glob-significant inside a
            // bracket expression (closer / range operator), so a quoted
            // one must carry the same CTLESC literal mark as the rest of
            // the set — left bare, `[a"]"b]` closed at the quoted `]`
            // and `[a"-"z]` read the quoted `-` as a range.
            b @ (b'*' | b'?' | b'[' | b']' | b'-' | b'@' | b'+' | b'!') => {
                pending_name = false;
                out.push(crate::executor::markers::CTLESC);
                out.push(char::from(b));
                rest = &rest[1..];
            }
            _ => {
                // Trigger-free span inside the quotes. `pending_name` can
                // only be armed at the `$` handled above; a span continues it
                // through name bytes and breaks it at the first other byte.
                let bytes = rest.as_bytes();
                let mut idx = 0usize;
                while idx < bytes.len() {
                    let b = bytes[idx];
                    if matches!(
                        b,
                        b'"' | b'$'
                            | b'\\'
                            | b'\''
                            | b'*'
                            | b'?'
                            | b'['
                            | b']'
                            | b'-'
                            | b'@'
                            | b'+'
                            | b'!'
                    ) || (preserve_backticks && b == b'`')
                    {
                        break;
                    }
                    idx += 1;
                }
                if pending_name {
                    let name_run = bytes[..idx]
                        .iter()
                        .position(|&b| !q22_name_byte(b))
                        .unwrap_or(idx);
                    if name_run < idx {
                        pending_name = false;
                    }
                }
                // rubash#3816: tag literal carrier bytes in the span as
                // raw-byte marker pairs (see ansi::push_tagged_source_span).
                crate::lexer::ansi::push_tagged_source_span(&mut *out, &rest[..idx]);
                rest = &rest[idx..];
            }
        }
    }
    (rest, segment_cut)
}

pub(in crate::lexer) fn remove_shell_quotes_outside_backticks(raw: &str) -> String {
    let mut out = String::new();
    let mut chars = raw.chars().peekable();
    let mut pending_name = false;

    while let Some(ch) = chars.next() {
        match ch {
            '`' => {
                pending_name = false;
                out.push(ch);
                copy_backtick_body_preserving_syntax(&mut out, &mut chars);
            }
            '$' if chars.peek() == Some(&'$') => {
                if pending_name {
                    out.push(PARAM_NAME_END_MARKER);
                }
                pending_name = false;
                chars.next();
                out.push_str("$$");
            }
            '$' if chars.peek() == Some(&'"') => {
                pending_name = false;
                chars.next();
                let seg_out_start = out.chars().count();
                if remove_double_quoted_into(&mut out, &mut chars, true, false) {
                    reopen_doomed_segment(&mut out, seg_out_start);
                }
            }
            '$' if chars.peek() == Some(&'{') => {
                pending_name = false;
                copy_braced_parameter_unquoted(&mut out, &mut chars);
            }
            '$' if chars.peek() == Some(&'\'') => {
                pending_name = false;
                chars.next();
                // GNU parse.y:5546-5558 read_token_word: `$'` hands the span
                // to parse_matched_pair (parse.y:3877) with P_ALLOWESC, so
                // `\'` does not close the string and a backtick inside the
                // span is an ordinary character — never a command-substitution
                // opener. Without this arm the `'` after `$` fell into the
                // plain single-quote case below, which does not honor the
                // escape: `\'` closed the span early, the surviving raw
                // backtick then tripped the executor's unclosed-`$(` gate
                // ("unexpected EOF while looking for matching `)' —
                // rubash#215) and, without a backtick, left a live `$` that
                // the assignment expander read as a parameter name
                // (`x=$'a`b'` stored `b`).
                out.push_str(&decode_ansi_c_span(&mut chars));
            }
            '\'' => {
                if pending_name {
                    out.push(PARAM_NAME_END_MARKER);
                }
                pending_name = false;
                // GNU parse.y:5366-5398 read_token_word: `\'` consumes the
                // escaped quote without opening quote state, so the next `'`
                // starts a fresh single-quoted span (parse.y:5419-5437), and
                // inside that span subst.c:11882-11886 never consults the
                // command-substitution scanner — every byte is quoted data.
                // Since this function already strips the `'` delimiters, the
                // expansion-trigger bytes must travel as the walker's data
                // carriers (the protect_fully_single_quoted_assignment
                // convention, classification.rs) or the assignment expander
                // re-reads `x='a'\''`b`'` as `a'` plus a live `` `b` ``
                // substitution and executes `b` (rubash#144).
                for quoted in chars.by_ref() {
                    if quoted == '\'' {
                        break;
                    }
                    match quoted {
                        '$' => out.push(DATA_DOLLAR),
                        '`' => out.push(crate::executor::markers::DATA_BACKTICK),
                        '"' => out.push(crate::executor::markers::DATA_DQUOTE),
                        // rubash#3816: a literal control byte inside the
                        // quotes is user data — tag it as a raw-byte
                        // marker pair so no downstream decoder can claim
                        // it as the carrier it collides with. ESC (0x1b)
                        // is excluded: niubash#200 owns it (word-initial
                        // tagged by tag_word_initial_raw_esc, mid-word
                        // verbatim).
                        quoted
                            if crate::lexer::ansi::is_literal_source_carrier_byte(
                                quoted as u32,
                            ) =>
                        {
                            crate::lexer::ansi::push_tagged_source_char(&mut out, quoted);
                        }
                        _ => out.push(quoted),
                    }
                }
            }
            '"' => {
                if pending_name {
                    out.push(PARAM_NAME_END_MARKER);
                }
                pending_name = false;
                let seg_out_start = out.chars().count();
                if remove_double_quoted_into(&mut out, &mut chars, true, false) {
                    reopen_doomed_segment(&mut out, seg_out_start);
                }
            }
            '\\' => {
                if pending_name {
                    out.push(PARAM_NAME_END_MARKER);
                }
                pending_name = false;
                let Some(escaped) = chars.next() else {
                    out.push(ch);
                    continue;
                };
                if escaped == '$' {
                    out.push(DATA_DOLLAR);
                } else if escaped == '\'' {
                    out.push(crate::executor::markers::DATA_SQUOTE);
                } else if escaped == '"' {
                    out.push(crate::executor::markers::DATA_DQUOTE);
                } else if escaped == '\\' {
                    out.push(crate::executor::markers::DATA_BACKSLASH);
                } else if escaped == '`' {
                    out.push(crate::executor::markers::DATA_BACKTICK);
                } else {
                    // rubash#3816: a backslash-escaped control byte is
                    // literal data — tag it as a raw-byte marker pair.
                    crate::lexer::ansi::push_tagged_source_char(&mut out, escaped);
                }
            }
            _ => {
                if ch == '$' {
                    pending_name = chars
                        .peek()
                        .is_some_and(|next| is_lexer_shell_name_start(*next));
                } else if !(pending_name && is_lexer_shell_name_char(ch)) {
                    pending_name = false;
                }
                // rubash#3816: a literal control byte in the unquoted word
                // is user data — tag it as a raw-byte marker pair.
                crate::lexer::ansi::push_tagged_source_char(&mut out, ch);
            }
        }
    }

    out
}

pub(in crate::lexer) fn normalize_backtick_command_substitution(raw: &str) -> String {
    let mut chars = raw.chars().peekable();
    if chars.next() != Some('`') {
        return raw.to_string();
    }
    let mut out = String::from("`");
    copy_backtick_body_preserving_syntax(&mut out, &mut chars);
    out.extend(chars);
    out
}
