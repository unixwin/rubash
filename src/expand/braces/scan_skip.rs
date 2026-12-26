/// Index just past the matching close brace of the ${ at `start` (which
/// points at the $). Tracks brace nesting while staying inside quoted
/// spans, mirroring subst.c extract_dollar_brace_string's search.
pub(super) fn skip_dollar_brace_body(bytes: &[u8], start: usize) -> usize {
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
pub(super) fn skip_backtick_body(bytes: &[u8], start: usize) -> Option<usize> {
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
pub(super) fn skip_dollar_paren_body(bytes: &[u8], start: usize) -> usize {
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
pub(super) fn skip_single_quoted(bytes: &[u8], start: usize) -> usize {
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
pub(super) fn skip_plain_single_quoted(bytes: &[u8], start: usize) -> usize {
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
pub(super) fn skip_plain_double_quoted(bytes: &[u8], start: usize) -> usize {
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
pub(super) fn skip_dollar_brace_body_expansion(bytes: &[u8], start: usize) -> usize {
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
