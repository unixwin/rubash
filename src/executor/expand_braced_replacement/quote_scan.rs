use super::super::*;
use super::{
    PATSUB_QUOTED_AMP, PATSUB_QUOTED_BACKSLASH, PATSUB_QUOTED_VALUE_END, PATSUB_QUOTED_VALUE_START,
};
use crate::executor::markers::{CTLESC, DATA_DOLLAR};

/// Copy one literal replacement-content char into the marked transport
/// text (rubash#843). Registry-zone glyphs (U+E000..=U+E401) ride the E400
/// literal-char escape (#735 mechanism): bare, a user `$'\uE312'`-style
/// glyph — typed directly into the replacement or decoded inside a plain
/// `'...'` span — is indistinguishable from the pipeline's own PATSUB
/// markers, and finish_patsub_replacement consumes it (E312 rendered as
/// `&`, E310/E311 dropped, E313 as `\`). The raw-byte introducer E000 is
/// copied verbatim: it owns the raw-byte pair protocol, and an E400 prefix
/// would split a pair (the rubash#296 frozen-carrier class). Plain chars
/// pass through unchanged.
pub(super) fn push_replacement_literal(marked: &mut String, ch: char) {
    if ch as u32 == crate::executor::markers::RAW_BYTE_MARKER_ESCAPE {
        marked.push(ch);
        return;
    }
    crate::executor::markers::push_literal_char(marked, ch);
}

/// Copy an EXISTING literal-char escape pair at `chars[index]` verbatim
/// and return the index just past it, or None when no pair starts there.
///
/// The replacement text this file walks is transport text: script entry
/// escaping (substitution_metadata::bytes_to_script_text /
/// command_string_entry_text) has already E400-escaped every typed
/// marker-zone glyph in the source, so a glyph the user typed into the
/// replacement body arrives as a LITERAL_CHAR_ESCAPE pair. The per-char
/// literal arms would escape each half a second time (push_literal_char
/// prefixes the introducer AND the payload), and the output boundary's
/// single decode then leaves a stray U+E400 in front of the glyph
/// (rubash#1927: `${v/b/<U+E312>x}` printed U+E400 U+E312 x). An existing
/// pair is already-escaped user data — copy it as a unit, the same
/// verbatim rule push_single_quoted_replacement_char applies to decoded
/// ANSI-C text.
///
/// The E400 + E000 pair IS taken, like every other E400 pair: in
/// transport text an E400-first pair is always the literal-char escape
/// (a typed U+E000 user glyph, entry-escaped once), never the raw-byte
/// pair protocol — raw-byte pairs are E000-FIRST (E000 + E001..E100
/// payload) and cannot start with E400. Excluding E000 here made the
/// mark pass re-escape the pair (E400 -> E400 E400, E000 verbatim), so
/// a typed `${v/b/\u{E000}x}` replacement came out double-escaped
/// (rubash#1927: `literal_typed_e000_unchanged` printed U+E400 U+E000
/// x). A bare E000 (a genuine raw-byte introducer) still rides
/// push_replacement_literal's verbatim arm — this helper only fires on
/// E400-first pairs, so raw-byte pairs are untouched.
pub(super) fn push_existing_literal_pair(
    marked: &mut String,
    chars: &[char],
    index: usize,
) -> Option<usize> {
    if chars.get(index).copied() == Some(crate::executor::markers::LITERAL_CHAR_ESCAPE)
        && chars
            .get(index + 1)
            .is_some_and(|next| crate::executor::markers::is_marker_zone_char(*next))
    {
        marked.push(chars[index]);
        marked.push(chars[index + 1]);
        Some(index + 2)
    } else {
        None
    }
}

/// Copy a char from a single-quoted replacement span: `$` and backticks are
/// literal (no expansion inside single quotes), `&` and backslash become
/// quoted replacement data.
///
/// `decoded_ansi_c` marks content that already went through the canonical
/// ANSI-C decoder (push_ansi_c_replacement_span): its zone glyphs arrive
/// E400-escaped and its bytes as raw-byte pairs, so those ride `other`
/// verbatim — re-escaping would double-encode the pair (the decode
/// boundary restores it exactly once).
pub(super) fn push_single_quoted_replacement_char(
    marked: &mut String,
    ch: char,
    decoded_ansi_c: bool,
) {
    match ch {
        '&' => marked.push(PATSUB_QUOTED_AMP),
        '\\' | crate::executor::markers::DATA_BACKSLASH => marked.push(PATSUB_QUOTED_BACKSLASH),
        '$' => marked.push(DATA_DOLLAR),
        '`' => marked.push(crate::executor::markers::DATA_BACKTICK),
        // Decoded quote data must survive the expander, which drops a bare
        // quote as an unclosed span.
        '\'' | crate::executor::markers::DATA_SQUOTE => {
            marked.push(crate::executor::markers::DATA_SQUOTE)
        }
        '"' | crate::executor::markers::DATA_DQUOTE => {
            marked.push(crate::executor::markers::DATA_DQUOTE)
        }
        other if decoded_ansi_c => marked.push(other),
        other => push_replacement_literal(marked, other),
    }
}

/// Copy one char of a double-quoted replacement span; returns the next
/// index. Backslashes escape only `$`, backtick, `"`, and `\`; every
/// other backslash is a literal, quoted backslash.
pub(super) fn push_double_quoted_replacement_char(
    marked: &mut String,
    chars: &[char],
    index: usize,
) -> usize {
    // rubash#1927: keep an existing escape pair whole.
    if let Some(next) = push_existing_literal_pair(marked, chars, index) {
        return next;
    }
    match chars[index] {
        '\\' => match chars.get(index + 1) {
            Some('$') => {
                let end = dollar_expression_end(chars, index + 1);
                marked.push(PATSUB_QUOTED_VALUE_START);
                marked.extend(chars[index + 1..end].iter());
                marked.push(PATSUB_QUOTED_VALUE_END);
                end
            }
            Some('`') => {
                marked.push('`');
                index + 2
            }
            Some('"') => {
                marked.push(crate::executor::markers::DATA_DQUOTE);
                index + 2
            }
            Some('\\') | Some(&crate::executor::markers::DATA_BACKSLASH) => {
                marked.push(PATSUB_QUOTED_BACKSLASH);
                index + 2
            }
            Some(other) => {
                marked.push(PATSUB_QUOTED_BACKSLASH);
                // rubash#1927: a pair after the backslash rides whole.
                if let Some(next) = push_existing_literal_pair(marked, chars, index + 1) {
                    return next;
                }
                match *other {
                    // Quote data inside a double-quoted replacement span must
                    // reach the expander protected (GNU subst.c
                    // string_extract_double_quoted keeps \' literally; a bare
                    // quote here would be eaten as a span delimiter).
                    '\'' | crate::executor::markers::DATA_SQUOTE => {
                        marked.push(crate::executor::markers::DATA_SQUOTE)
                    }
                    '&' => marked.push(PATSUB_QUOTED_AMP),
                    other => push_replacement_literal(marked, other),
                }
                index + 2
            }
            None => {
                marked.push(PATSUB_QUOTED_BACKSLASH);
                index + 1
            }
        },
        '$' => push_replacement_dollar(marked, chars, index, true),
        '&' => {
            // Inside double quotes `&` is quoted replacement data.
            marked.push(PATSUB_QUOTED_AMP);
            index + 1
        }
        '`' => {
            let end = backtick_replacement_span_end(chars, index);
            marked.extend(chars[index..end].iter());
            end
        }
        crate::executor::markers::DATA_BACKSLASH => {
            marked.push(PATSUB_QUOTED_BACKSLASH);
            index + 1
        }
        crate::executor::markers::DATA_SQUOTE => {
            marked.push(crate::executor::markers::DATA_SQUOTE);
            index + 1
        }
        crate::executor::markers::DATA_DQUOTE => {
            marked.push(crate::executor::markers::DATA_DQUOTE);
            index + 1
        }
        '\'' => {
            // Quote data inside a double-quoted replacement span: protect it
            // from the expander, which drops a bare quote as a span
            // delimiter (GNU keeps dquoted ' as literal data).
            marked.push(crate::executor::markers::DATA_SQUOTE);
            index + 1
        }
        other => {
            push_replacement_literal(marked, other);
            index + 1
        }
    }
}

/// Emit an ANSI-C `$'...'` span starting at `index` (the `$`) as quoted
/// replacement data; returns the index after the closing quote.
///
/// The body decodes through the SAME canonical decoder as every other
/// `$'...'` context (lexer ansi.rs decode_ansi_c_quoted — the port of GNU
/// lib/sh/strtrans.c:51 ansicstr with its full escape table: \a \b \e \E
/// \f \n \r \t \v, octal \NNN, \xHH, \u/\U, \cX, quote escapes, and
/// backslash-preserving passthrough for unrecognized escapes). The
/// hand-rolled table here previously knew only \xHH, \' and \, so the
/// common C escapes stayed two-character literal text — `${s//,/$'\n'}` /
/// `$'\t'` stored backslash+n instead of a newline (rubash#323; GNU
/// subst.c:3950 expand_string_for_patsub hands the replacement through
/// expand_word_internal, whose $' handling calls ansicstr on the whole
/// table).
pub(super) fn push_ansi_c_replacement_span(
    marked: &mut String,
    chars: &[char],
    index: usize,
) -> usize {
    // Find the closing quote: a backslash escapes the next character
    // (parse_matched_pair semantics for $'...'), so \' and \ never
    // close the span.
    let mut cursor = index + 2; // skip $ and opening '
    let mut body = String::new();
    while cursor < chars.len() {
        let ch = chars[cursor];
        if ch == '\\' && cursor + 1 < chars.len() {
            body.push(ch);
            // rubash#1927: a typed glyph inside the span body arrives as an
            // entry-escaped pair — keep it whole in the body so the decode
            // below leaves the pair intact.
            if let Some(next) = push_existing_literal_pair(&mut body, chars, cursor + 1) {
                cursor = next;
                continue;
            }
            // rubash#843: a LITERAL registry-zone glyph typed inside the
            // span body rides the canonical decoder verbatim (only
            // `\u`-decoded codepoints get the E400 escape there). Escape it
            // at collection so the decoded output is pair-safe and the
            // finish pass never reads user data as a PATSUB marker.
            push_replacement_literal(&mut body, chars[cursor + 1]);
            cursor += 2;
            continue;
        }
        if ch == '\'' || ch == crate::executor::markers::DATA_SQUOTE {
            let decoded = crate::lexer::decode_ansi_c_quoted(&body);
            for decoded_char in decoded.chars() {
                push_single_quoted_replacement_char(marked, decoded_char, true);
            }
            return cursor + 1;
        }
        // rubash#1927: keep an existing escape pair whole in the body.
        if let Some(next) = push_existing_literal_pair(&mut body, chars, cursor) {
            cursor = next;
            continue;
        }
        push_replacement_literal(&mut body, ch);
        cursor += 1;
    }
    // Unterminated $' span: decode what is there (GNU parse_matched_pair
    // would report an unterminated quote; the caller's expander handles
    // that diagnostic) — keep the old fall-through behavior of emitting
    // the consumed text.
    let decoded = crate::lexer::decode_ansi_c_quoted(&body);
    for decoded_char in decoded.chars() {
        push_single_quoted_replacement_char(marked, decoded_char, true);
    }
    cursor
}

/// The compat <= 42 backslash rule (rubash#1109 item 1): a backslash
/// quotes only the quotable set (`& $ ` " ' \` — the escape is consumed
/// and the character becomes protected data); before any other character
/// the backslash itself is literal data and stays (`\n` -> `\n`).
pub(super) fn push_unquoted_escape_compat42(
    marked: &mut String,
    chars: &[char],
    index: usize,
) -> usize {
    match chars.get(index + 1) {
        Some('&') => {
            marked.push(PATSUB_QUOTED_AMP);
            index + 2
        }
        Some('$') => {
            marked.push(DATA_DOLLAR);
            index + 2
        }
        Some('`') => {
            marked.push(crate::executor::markers::DATA_BACKTICK);
            index + 2
        }
        Some('\'') | Some(&crate::executor::markers::DATA_SQUOTE) => {
            marked.push(crate::executor::markers::DATA_SQUOTE);
            index + 2
        }
        Some('"') | Some(&crate::executor::markers::DATA_DQUOTE) => {
            marked.push(crate::executor::markers::DATA_DQUOTE);
            index + 2
        }
        Some('\\') | Some(&crate::executor::markers::DATA_BACKSLASH) => {
            marked.push(PATSUB_QUOTED_BACKSLASH);
            index + 2
        }
        Some(other) => {
            marked.push(PATSUB_QUOTED_BACKSLASH);
            // rubash#1927: a pair after the backslash rides whole.
            if let Some(next) = push_existing_literal_pair(marked, chars, index + 1) {
                return next;
            }
            push_replacement_literal(marked, *other);
            index + 2
        }
        None => {
            marked.push(PATSUB_QUOTED_BACKSLASH);
            index + 1
        }
    }
}

/// Handle an unquoted backslash in a replacement: GNU quote removal
/// consumes the escape; `&` and backslash become quoted data markers,
/// `$`/quote/backtick become their literal protected forms.
pub(super) fn push_unquoted_escape(marked: &mut String, chars: &[char], index: usize) -> usize {
    match chars.get(index + 1) {
        Some('\'') | Some(&crate::executor::markers::DATA_SQUOTE) => {
            marked.push(crate::executor::markers::DATA_SQUOTE);
            index + 2
        }
        Some('"') | Some(&crate::executor::markers::DATA_DQUOTE) => {
            marked.push(crate::executor::markers::DATA_DQUOTE);
            index + 2
        }
        Some('\\') | Some(&crate::executor::markers::DATA_BACKSLASH) => {
            marked.push(PATSUB_QUOTED_BACKSLASH);
            index + 2
        }
        Some('&') => {
            marked.push(PATSUB_QUOTED_AMP);
            index + 2
        }
        Some('$') => {
            marked.push(DATA_DOLLAR);
            index + 2
        }
        Some('`') => {
            marked.push(crate::executor::markers::DATA_BACKTICK);
            index + 2
        }
        Some(_) => {
            // rubash#1927: a pair after the backslash rides whole.
            if let Some(next) = push_existing_literal_pair(marked, chars, index + 1) {
                return next;
            }
            push_replacement_literal(marked, chars[index + 1]);
            index + 2
        }
        None => {
            marked.push(PATSUB_QUOTED_BACKSLASH);
            index + 1
        }
    }
}

/// Emit the `$`-expression starting at `index`. Variable expansions inside
/// a double-quoted span are wrapped in quoted-value markers so their
/// results count as quoted replacement data (GNU CTLESC-quoting); unquoted
/// expansions pass through raw so their results stay active.
pub(super) fn push_replacement_dollar(
    marked: &mut String,
    chars: &[char],
    index: usize,
    quoted_value: bool,
) -> usize {
    let next = chars.get(index + 1).copied();
    let expands = match next {
        Some('{') | Some('(') | Some('[') => true,
        Some(c) => {
            is_shell_name_start(c)
                || c.is_ascii_digit()
                || matches!(c, '#' | '@' | '*' | '$' | '!' | '?' | '-')
        }
        None => false,
    };
    if !expands {
        // An unexpandable `$` stays literal next to the following char;
        // protect that char from being reinterpreted as quoting by the
        // expander.
        marked.push('$');
        return match chars.get(index + 1) {
            Some('\'') => {
                marked.push(crate::executor::markers::DATA_SQUOTE);
                index + 2
            }
            Some('"') => {
                marked.push(crate::executor::markers::DATA_DQUOTE);
                index + 2
            }
            Some('\\') | Some(&crate::executor::markers::DATA_BACKSLASH) => {
                push_unquoted_escape(marked, chars, index + 1)
            }
            Some('`') => {
                marked.push(crate::executor::markers::DATA_BACKTICK);
                index + 2
            }
            Some(other) => {
                // rubash#1927: a pair after the `$` rides whole.
                if let Some(next) = push_existing_literal_pair(marked, chars, index + 1) {
                    return next;
                }
                push_replacement_literal(marked, *other);
                index + 2
            }
            None => index + 1,
        };
    }
    let end = dollar_expression_end(chars, index);
    let value_expansion = !matches!(next, Some('(') | Some('['));
    if quoted_value && value_expansion {
        marked.push(PATSUB_QUOTED_VALUE_START);
        marked.extend(chars[index..end].iter());
        marked.push(PATSUB_QUOTED_VALUE_END);
    } else {
        marked.extend(chars[index..end].iter());
    }
    end
}

/// End index (exclusive) of the `$`-expression starting at `start`.
fn dollar_expression_end(chars: &[char], start: usize) -> usize {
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
pub(super) fn backtick_replacement_span_end(chars: &[char], start: usize) -> usize {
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
pub(super) fn strip_escape_pairs(text: &str) -> String {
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
