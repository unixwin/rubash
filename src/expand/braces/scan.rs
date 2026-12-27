use super::*;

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

/// Index just past the matching close brace of the ${ at `start` (which
/// points at the $). Tracks brace nesting while staying inside quoted
/// spans, mirroring subst.c extract_dollar_brace_string's search.
fn skip_dollar_brace_body(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 2;
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    while i < bytes.len() {
        let ch = bytes[i];
        if ch == b'\\' && !single {
            i += 2;
            continue;
        }
        if ch == b'\'' && !double {
            single = !single;
        } else if ch == b'"' && !single {
            double = !double;
        } else if !single && !double {
            if ch == b'{' {
                depth += 1;
            } else if ch == b'}' {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
        }
        i += 1;
    }
    bytes.len()
}

/// Index just past the backquote closing the `` ` `` at `start`
/// (string_extract's `` ` `` terminator honoring only `\x` escapes,
/// subst.c:791-844), or None when no closing backquote exists. The
/// Option distinguishes a pair whose close is the last byte from an
/// unclosed open — expand_word_internal's bare-backquote compatibility
/// test (`sindex - 1 == t_index`, subst.c:11574-11576) needs that.
fn skip_backtick_body(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'`' {
            return Some(i + 1);
        }
        i += 1;
    }
    None
}

/// Index just past the matching close paren of the $( at `start` (which
/// points at the $). Tracks parenthesis nesting while staying inside
/// single- and double-quoted spans, mirroring parse.y parse_comsub's
/// matching-paren search. A backquote group is its own quote state
/// (parse.y:3877 parse_matched_pair's grouping branch does not parse
/// constructs inside a backquote body, so a quote inside it is ordinary
/// text): track it like `skip_compound_subscript_span` does, so an
/// unbalanced `"` inside `` `...` `` cannot leak into the paren count
/// (rubash#3435: `{$(echo `echo "q`),x}` must still brace-expand).
fn skip_dollar_paren_body(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 2;
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    let mut in_backtick = false;
    while i < bytes.len() {
        let ch = bytes[i];
        if ch == b'\\' && !single {
            i += 2;
            continue;
        }
        if ch == b'\'' && !double && !in_backtick {
            single = !single;
        } else if ch == b'"' && !single && !in_backtick {
            double = !double;
        } else if ch == b'`' && !single {
            in_backtick = !in_backtick;
        } else if !single && !double && !in_backtick {
            if ch == b'(' {
                depth += 1;
            } else if ch == b')' {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
        }
        i += 1;
    }
    bytes.len()
}

/// Index just past the closing single quote starting at `start`.
/// This is the `$'...'` ANSI-C unit skip: backslash escapes ARE real
/// there, so `\x` advances two bytes.
fn skip_single_quoted(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'\'' {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

/// Index just past the closing quote of the plain `'...'` span opening
/// at `start` (bytes[start] == '\''). Unlike the `$'...'` unit above, a
/// backslash inside a plain single-quoted span has NO escaping power
/// (GNU braces.c brace_gobbler pass_next applies only in unquoted,
/// double-quote and backquote state), so the span ends at the next `'`
/// byte-for-byte (rubash#4195).
fn skip_plain_single_quoted(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while i < bytes.len() && bytes[i] != b'\'' {
        i += 1;
    }
    if i < bytes.len() {
        i + 1
    } else {
        bytes.len()
    }
}

/// Index just past the closing quote of the `"..."` span opening at
/// `start` (bytes[start] == '"'). Inside double quotes a backslash DOES
/// set pass_next, so `\"` is data and never the closer.
fn skip_plain_double_quoted(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

/// Index just past the `}` closing the `${` at `start` (which points at
/// the `$`), or end when unclosed — the backquote-aware twin of
/// `skip_dollar_brace_body`: GNU delimits the parameter body through
/// extract_dollar_brace_string -> extract_delimited_string
/// (subst.c:1361), which passes `` `...` `` bodies, `'...'` and `"..."`
/// spans through verbatim (subst.c:1469-1486), so a `}` or `{` inside
/// any of those units is data. A backquote group is its own quote
/// state: a quote inside it is ordinary text.
fn skip_dollar_brace_body_expansion(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 2;
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    let mut in_backtick = false;
    while i < bytes.len() {
        let ch = bytes[i];
        if ch == b'\\' && !single {
            i += 2;
            continue;
        }
        if ch == b'\'' && !double && !in_backtick {
            single = !single;
        } else if ch == b'"' && !single && !in_backtick {
            double = !double;
        } else if ch == b'`' && !single {
            in_backtick = !in_backtick;
        } else if !single && !double && !in_backtick {
            if ch == b'{' {
                depth += 1;
            } else if ch == b'}' {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
        }
        i += 1;
    }
    bytes.len()
}

/// Byte index in `text` of the backquote GNU's expansion scan would
/// reject, if any — the product-level port of `expand_word_internal`'s
/// `` ` `` case (subst.c:11568-11593). brace_expand_word_list hands
/// every brace product to expansion as a fresh word (subst.c:12750-
/// 12763 -> make_word_flags, make_cmd.c:101); the expansion scan then
/// string_extracts from a raw backquote to its closing backquote
/// honoring ONLY backslash escapes (string_extract, subst.c:791 — a
/// quote byte inside a backquote body is ordinary text). SX_REQMATCH
/// turns an unclosed backquote into the expansion failure
/// `bad substitution: no closing "`" in …` — expand_word_error, which
/// abandons the whole word list (subst.c:13093-13110
/// exp_jump_to_top_level(DISCARD)) — UNLESS the backquote is the word's
/// last character, which passes through as literal data for backwards
/// compatibility ("bare instances of `", subst.c:11574-11576).
///
/// The scan mirrors expand_word_internal's top-level cases for every
/// byte that changes where a backquote is seen:
/// - `\x` quotes x — never opens a construct.
/// - `'...'` is one quoted unit; an unclosed `'` swallows the rest of
///   the word as quoted data (string_extract_single_quoted), so a
///   backquote inside single quotes is never reached.
/// - `"..."` keeps backquotes live: string_extract_double_quoted hands
///   the quoted content to a recursive expand_word_internal
///   (subst.c:11692-11724) where the same `` ` `` case applies, and a
///   `"` cannot close while a backquote span is open. An unclosed
///   inner backquote therefore reports the same tail-to-end-of-word
///   the recursive call's string+t_index shows.
/// - `$(...)`, `${...}`, `$'...'` and `<(...)`/`>(...)` are extracted
///   atomically by their own cases (extract_delimited_string passes
///   `` ` `` bodies through verbatim, subst.c:1469-1474); a backquote
///   inside belongs to that body's own parse, never this scan.
///
/// Data-carrier bytes (DATA_DOLLAR, the PUA quote sentinels) are
/// literal text here — none of them opens a construct for this scan.
pub(crate) fn unclosed_backquote_index(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'\'' => {
                // Plain single quote: everything to the next `'` (or to
                // the end of the word) is quoted data.
                {
                    let offset = bytes[i + 1..].iter().position(|&b| b == b'\'')?;
                    i += offset + 2
                }
            }
            b'"' => match double_quoted_unclosed_backquote(bytes, i + 1) {
                DoubleQuotedScan::Closed(end) => i = end,
                DoubleQuotedScan::Unclosed => return None,
                DoubleQuotedScan::Backquote(at) => return Some(at),
            },
            b'`' => match skip_backtick_body(bytes, i) {
                Some(close) => i = close,
                // Bare trailing backquote: literal data (subst.c:11574).
                None if i + 1 == bytes.len() => i += 1,
                None => return Some(i),
            },
            b'$' if i + 1 < bytes.len() && bytes[i + 1] == b'(' => {
                i = skip_dollar_paren_body(bytes, i);
            }
            b'$' if i + 1 < bytes.len() && bytes[i + 1] == b'{' => {
                i = skip_dollar_brace_body_expansion(bytes, i);
            }
            b'$' if i + 1 < bytes.len() && bytes[i + 1] == b'\'' => {
                i = skip_single_quoted(bytes, i + 1);
            }
            b'<' | b'>' if i + 1 < bytes.len() && bytes[i + 1] == b'(' => {
                i = skip_dollar_paren_body(bytes, i);
            }
            _ => i += 1,
        }
    }
    None
}

/// Result of scanning the inside of a `"..."` span for the
/// `unclosed_backquote_index` port.
enum DoubleQuotedScan {
    /// Index just past the closing `"`.
    Closed(usize),
    /// The `"` never closed; the rest of the word is quoted content and
    /// no unclosed backquote was seen inside it.
    Unclosed,
    /// Byte index of a backquote the recursive expansion scan of the
    /// quoted content would reject.
    Backquote(usize),
}

/// Scan the inside of a `"..."` span (starting just past the opening
/// `"` at `open`) for `unclosed_backquote_index`. Mirrors
/// string_extract_double_quoted's discipline (subst.c:846+): `\x` skips
/// x, a `"` outside an open `` ` `` span closes, and `` ` `` bodies are
/// their own unit — inside the double-quoted content a single quote is
/// ordinary data (subst.c:11882-11886) but `$`/`(`, `${` and backquote
/// expansions are live.
fn double_quoted_unclosed_backquote(bytes: &[u8], open: usize) -> DoubleQuotedScan {
    let mut i = open;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return DoubleQuotedScan::Closed(i + 1),
            b'`' => match skip_backtick_body(bytes, i) {
                Some(close) => i = close,
                None if i + 1 == bytes.len() => i += 1,
                None => return DoubleQuotedScan::Backquote(i),
            },
            b'$' if i + 1 < bytes.len() && bytes[i + 1] == b'(' => {
                i = skip_dollar_paren_body(bytes, i);
            }
            b'$' if i + 1 < bytes.len() && bytes[i + 1] == b'{' => {
                i = skip_dollar_brace_body_expansion(bytes, i);
            }
            _ => i += 1,
        }
    }
    DoubleQuotedScan::Unclosed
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
