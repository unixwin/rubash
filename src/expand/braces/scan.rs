use super::*;

#[path = "scan_skip.rs"]
mod scan_skip;

#[path = "scan_backquote.rs"]
mod scan_backquote;
pub(crate) use scan_backquote::unclosed_backquote_index;

use scan_skip::{
    skip_backtick_body, skip_dollar_brace_body, skip_dollar_paren_body, skip_plain_double_quoted,
    skip_plain_single_quoted, skip_single_quoted,
};

pub(super) fn find_first_valid_brace(text: &str) -> Option<(usize, usize, i32)> {
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut escaped = false;

    while i < bytes.len() {
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if bytes[i] == b'\\' {
            escaped = true;
            i += 1;
            continue;
        }
        // Assignment-storage DATA quotes ride as the PUA sentinels
        // E301 (') / E302 (") because the lexer already de-quoted the word
        // (markers.rs ASSIGN_DATA_SQUOTE / ASSIGN_DATA_DQUOTE). GNU
        // braces.c:189-193 brace_gobbler opens quoted state on those
        // characters in the RAW word and skips everything until the same
        // character closes it — a comma or brace inside a quoted brace
        // member never splits (`a=({","})` stays one literal element). The
        // sentinels carry exactly that quote through rubash's stored form,
        // so the scanner must honor them as quote openers the same way.
        if let Some(carrier) = data_quote_carrier_at(bytes, i) {
            i = skip_data_quote_carrier(bytes, i, carrier);
            continue;
        }
        // Skip quoted strings. One shared quote-state rule (GNU
        // braces.c brace_gobbler pass_next): a backslash escapes the
        // next byte in unquoted, double-quote and backquote state
        // ONLY — inside single quotes it is plain data, so the next
        // `'` always closes the span. The old single-quote skip below
        // consumed the byte after a `\` inside '...', swallowing the
        // closing quote of `'\'` and running the span away
        // (rubash#4195).
        if bytes[i] == b'\'' {
            i = skip_plain_single_quoted(bytes, i);
            continue;
        }
        if bytes[i] == b'"' {
            i = skip_plain_double_quoted(bytes, i);
            continue;
        }
        // GNU bash runs brace expansion on the word itself; the text of a
        // command substitution is a separate parse unit and the outer shell
        // must not split braces inside it (parse.y read_token_word hands the
        // $()/backtick body to parse_comsub, never to brace_expand). Skip
        // the whole substitution body here.
        if bytes[i] == b'`' {
            i = skip_backtick_body(bytes, i).unwrap_or(bytes.len());
            continue;
        }
        if (bytes[i] == b'<' || bytes[i] == b'>') && i + 1 < bytes.len() && bytes[i + 1] == b'(' {
            i = skip_dollar_paren_body(bytes, i);
            continue;
        }
        if is_dollar_or_carrier(bytes[i]) {
            if i + 1 < bytes.len() && bytes[i + 1] == b'(' {
                i = skip_dollar_paren_body(bytes, i);
                continue;
            }
            if bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                // $'...' ANSI-C quoting: the single quote opens a quoted
                // unit, not a quoting state toggle for later bytes.
                i = skip_single_quoted(bytes, i + 1);
                continue;
            }
            if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                // Skip the whole ${...} parameter body: its closing brace is
                // part of the expansion (subst.c extract_dollar_brace_string),
                // never the closing brace of an enclosing brace group, and a
                // comma inside it (foo{bar,${var}.}) does not split. The
                // DATA_DOLLAR carrier form (cooked word) is the same body.
                i = skip_dollar_brace_body(bytes, i);
                continue;
            }
        }
        if bytes[i] != b'{' {
            i += 1;
            continue;
        }
        // Bash ignores a brace opener at a word boundary when it is followed
        // by whitespace or a closing brace; this keeps `{ a,b}` literal.
        let preceded_by_whitespace = i == 0 || bytes[i - 1].is_ascii_whitespace();
        let followed_by_whitespace_or_close =
            i + 1 >= bytes.len() || bytes[i + 1].is_ascii_whitespace() || bytes[i + 1] == b'}';
        if preceded_by_whitespace && followed_by_whitespace_or_close {
            i += 1;
            continue;
        }
        // Skip ${...} parameter expansions (and the DATA_DOLLAR carrier
        // form of the same opener in cooked words).
        if i > 0 && is_dollar_or_carrier(bytes[i - 1]) {
            i += 1;
            continue;
        }

        let inner_start = i + 1;
        let mut depth = 1u32;
        let mut j = inner_start;
        let mut has_comma = false;
        let mut has_double_dot = false;
        let mut j_escaped = false;
        let mut j_single = false;
        let mut j_double = false;

        while j < bytes.len() && depth > 0 {
            if j_escaped {
                j_escaped = false;
                j += 1;
                continue;
            }
            if bytes[j] == b'\'' && !j_double {
                j_single = !j_single;
                j += 1;
                continue;
            }
            if bytes[j] == b'"' && !j_single {
                j_double = !j_double;
                j += 1;
                continue;
            }
            if let Some(carrier) = data_quote_carrier_at(bytes, j) {
                // GNU braces.c brace_gobbler: inside quote state only the
                // same quote character closes it; the other quote kind is
                // data and never opens nested state. The hoisted E307
                // single-quote delimiter toggles the same `'` state.
                if carrier == DQUOTE_CARRIER && !j_single {
                    j_double = !j_double;
                } else if (carrier == SQUOTE_CARRIER || carrier == HOISTED_SQUOTE_CARRIER)
                    && !j_double
                {
                    j_single = !j_single;
                }
                j += carrier.len();
                continue;
            }
            if j_single || j_double {
                // Same pass_next asymmetry as the top-level scan: in
                // double-quote state a backslash escapes the next byte
                // (so `\"` is data, never the closer — rubash#4195
                // `{"\"",b}`), in single-quote state it is data itself
                // and the following `'` still closes the span.
                if j_double && bytes[j] == b'\\' {
                    j += 1;
                }
                j += 1;
                continue;
            }
            match bytes[j] {
                b'\\' => {
                    j_escaped = true;
                    j += 1;
                    continue;
                }
                c if is_dollar_or_carrier(c) && j + 1 < bytes.len() && bytes[j + 1] == b'{' => {
                    j = skip_dollar_brace_body(bytes, j);
                    continue;
                }
                c if is_dollar_or_carrier(c) && j + 1 < bytes.len() && bytes[j + 1] == b'(' => {
                    j = skip_dollar_paren_body(bytes, j);
                    continue;
                }
                b'$' if j + 1 < bytes.len() && bytes[j + 1] == b'\'' => {
                    // $'...' ANSI-C unit, same as the top-level scan
                    // and split_brace_commas: without this arm the
                    // unit's quotes toggled j_single one by one and its
                    // comma was read in the wrong state (rubash#4195:
                    // the `{$'\'',b}` group was lost).
                    j = skip_single_quoted(bytes, j + 1);
                    continue;
                }
                b'<' | b'>' if j + 1 < bytes.len() && bytes[j + 1] == b'(' => {
                    j = skip_dollar_paren_body(bytes, j);
                    continue;
                }
                b'`' => {
                    j = skip_backtick_body(bytes, j).unwrap_or(bytes.len());
                    continue;
                }
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                b',' if depth == 1 => has_comma = true,
                b'.' if depth == 1 && j + 1 < bytes.len() && bytes[j + 1] == b'.' => {
                    has_double_dot = true;
                }
                _ => {}
            }
            j += 1;
        }

        if depth != 0 {
            i += 1;
            continue;
        }

        let inner = &text[inner_start..j];
        let etype = if has_comma {
            BRACE_COMMA
        } else if has_double_dot {
            BRACE_SEQ
        } else {
            0 // BRACE_NONE
        };
        if etype == 0 {
            i += 1;
            continue;
        }
        if etype == BRACE_SEQ && !valid_seqterm(inner) {
            // GNU valid_seqterm check: skip invalid sequence brace
            i += 1;
            continue;
        }
        return Some((i, j, etype));
    }
    None
}

pub(super) fn split_brace_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0u32;
    let mut start = 0;
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut escaped = false;
    // GNU braces.c:638 brace_gobbler searches for splitting commas outside
    // quoted spans (`'...'`, `"..."`, `` `...` ``) and command/parameter
    // substitution units (`$(...)`, `<(...)`, `>(...)`, `${...}`, `$'...'`),
    // so a comma or unmatched quote inside those units does not split or
    // poison the outer brace group.
    let mut single = false;
    let mut double = false;
    let mut backtick = false;
    while i < bytes.len() {
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if backtick {
            if bytes[i] == b'\\' {
                escaped = true;
            } else if bytes[i] == b'`' {
                backtick = false;
            }
            i += 1;
            continue;
        }
        match bytes[i] {
            // A backslash sets the escape state only outside single
            // quotes (GNU pass_next); inside '...' it is data, so the
            // closing quote of an amble like `'\'` still toggles the
            // state shut (rubash#4195).
            b'\\' if !single => {
                escaped = true;
                i += 1;
                continue;
            }
            b'\'' if !double => single = !single,
            b'"' if !single => double = !double,
            b'`' if !single && !double => backtick = true,
            // Data-quote sentinels (markers.rs E301/E302) and the hoisted
            // single-quote delimiter (E307) are the stored form of the
            // quotes GNU braces.c skips while splitting commas
            // (braces.c:712-734 quoted-state handling in brace_gobbler).
            // Only the same carrier kind toggles its state; the other kind
            // is data inside the active quote.
            b'\xEE' if data_quote_carrier_at(bytes, i).is_some() => {
                match data_quote_carrier_at(bytes, i) {
                    Some(DQUOTE_CARRIER) if !single => double = !double,
                    Some(SQUOTE_CARRIER) | Some(HOISTED_SQUOTE_CARRIER) if !double => {
                        single = !single
                    }
                    _ => {}
                }
                i += DQUOTE_CARRIER.len();
                continue;
            }
            c if !single
                && !double
                && is_dollar_or_carrier(c)
                && i + 1 < bytes.len()
                && bytes[i + 1] == b'(' =>
            {
                i = skip_dollar_paren_body(bytes, i);
                continue;
            }
            b'<' | b'>' if !single && !double && i + 1 < bytes.len() && bytes[i + 1] == b'(' => {
                i = skip_dollar_paren_body(bytes, i);
                continue;
            }
            c if !single
                && !double
                && is_dollar_or_carrier(c)
                && i + 1 < bytes.len()
                && bytes[i + 1] == b'{' =>
            {
                i = skip_dollar_brace_body(bytes, i);
                continue;
            }
            b'$' if !single && !double && i + 1 < bytes.len() && bytes[i + 1] == b'\'' => {
                i = skip_single_quoted(bytes, i + 1);
                continue;
            }
            b'{' if !single && !double => depth += 1,
            b'}' if !single && !double => depth = depth.saturating_sub(1),
            b',' if depth == 0 && !single && !double => {
                parts.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    parts.push(&s[start..]);
    parts
}
