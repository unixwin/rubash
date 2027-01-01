//! Array element quoting, shell meta checks, and ANSI-C escaping.

/// GNU subst.c:4807 dequote_string: strip every CTLESC carrier pair, keeping
/// the protected character (CTLESC + CTLESC yields a literal CTLESC byte,
/// matching GNU). A trailing lone CTLESC contributes nothing.
pub(in crate::executor) fn dequote_ctlesc_pairs(value: &str) -> String {
    if !value.contains(crate::executor::markers::CTLESC) {
        return value.to_string();
    }
    let mut output = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch == crate::executor::markers::CTLESC {
            if let Some(data) = chars.next() {
                output.push(data);
            }
        } else {
            output.push(ch);
        }
    }
    output
}

pub(in crate::executor) fn quote_array_value(value: &str) -> String {
    // perf rubash#680 (mapfile store-side): fast path for values that need
    // no escaping. GNU array.c:948-989 array_to_assign wraps every element
    // via ansic_quote only when ansic_shouldquote fires (strtrans.c:341)
    // and via sh_double_quote otherwise; sh_double_quote (shquote.c:134)
    // escapes only slashify_in_quotes (`\`$"\n`, syntax.h:26), so a
    // printable-ASCII value outside that set renders as `"value"` verbatim.
    // Whitelist-only (rubash#117): anything else falls through below.
    if quote_array_value_is_plain(value) {
        let mut out = String::with_capacity(value.len() + 2);
        out.push('"');
        out.push_str(value);
        out.push('"');
        return out;
    }
    // The element value reaching storage may still carry the lexer's
    // data-quote markers for $'...'-decoded quotes (U+E010/U+E011, the
    // CTLESC analog for the protection GNU gives decoded bytes via
    // sh_single_quote at parse.y:5566-5575). The markers exist so
    // intermediate quote removal can tell data quotes from syntax quotes;
    // the array cell holds the real character, exactly like GNU's
    // assign_compound_array_list stores the dequoted word bytes
    // (arrayfunc.c:700+). Restoring here — at the storage serialization
    // boundary — keeps the rendered \x1d(...) form printable verbatim by
    // declare -p (a bare marker inside "..." printed raw) while
    // decode_rendered_array_value still hands readers the real quote
    // (issue #109: `x=($'a"b')` then `declare -p x` printed the E011
    // carrier bytes instead of "a\"b").
    // E400-aware (rubash#840): a typed `$'\uE010'`/`$'\uE011'` arrives
    // as the escaped member of an E400 pair and is user data — only BARE
    // carriers restore; the pair stays transport for the read-back
    // boundary (cell/mirror parity).
    let value = crate::executor::markers::restore_bare_sentinels(
        value,
        &[
            (crate::executor::markers::ANSI_C_QUOTE_MARKER, "'"),
            (crate::executor::markers::ANSI_C_DQUOTE_MARKER, "\""),
        ],
    );
    // GNU expand_string_assignment (subst.c:4345-4353) ends every expanded
    // assignment RHS word with dequote_list -> dequote_string
    // (subst.c:4807), stripping the CTLESC carrier pairs that the walker
    // left on quoted glob characters before the value is bound. Testing
    // ansic_shouldquote on the transport text instead octal-escaped the
    // carriers themselves, so `local o=(-f -X "$x")` with x='!*.*' stored
    // $'\021!\021*...' and the carrier bytes resurfaced as data at every
    // later display of the element (rubash#145 `_filedir md` panic).
    // Strip the pairs at this same boundary. Genuine control-byte data
    // travels as U+E000 raw-byte marker pairs, never as a bare \x11, so
    // this pass cannot touch it.
    let value = dequote_ctlesc_pairs(&value);
    let value = value.as_str();
    // GNU array.c array_to_assign (947-989) / array_to_kvpair (895-945):
    // every element value goes through ansic_quote when it holds a
    // non-printing character (strtrans.c ansic_shouldquote, 341-361) and
    // through sh_double_quote otherwise. Printable non-ASCII stays in the
    // double-quoted form (ansic_wshouldquote passes it).
    // Storage transport safety (niubash#1312, UTF-8-locale face): the
    // serialized element is re-parsed at readback, so marker-zone text
    // must take the storage ansic form even when the locale deems the
    // decoded char printable. ansic_shouldquote resolves E400 pairs
    // before judging printability, so a literal U+E308 element passes
    // it under a UTF-8 locale and the sh_double_quote form below would
    // leave the pair raw inside "..."; the re-parse resolves the pair
    // to a bare U+E308 and claims it as the hoisted-backslash carrier,
    // storing a single backslash for the user's character. A non-UTF-8
    // locale already ansic-quotes the same value (every high-bit byte
    // forces quoting); this aligns the locales for storage only — the
    // declare/display faces keep the shared GNU rendering.
    if ansic_shouldquote(value)
        || value
            .chars()
            .any(crate::executor::markers::is_marker_zone_char)
    {
        return ansic_quote_impl(value, true);
    }

    format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('$', "\\$")
            .replace('\u{60}', "\\`")
    )
}

/// shquote.c sh_contains_shell_metas (376-407): returns 1 if the string
/// contains shell metacharacters that force quoting of a bare word.
/// Whitelist for the `quote_array_value` fast path: non-empty ASCII that is
/// printable (so strtrans.c:341 `ansic_shouldquote` stays false) and holds
/// none of the sh_double_quote escapes (shquote.c:134 over
/// slashify_in_quotes, syntax.h:26). Markers/CTLESC/non-ASCII fail the byte
/// test and fall through to the full path.
pub(super) fn quote_array_value_is_plain(value: &str) -> bool {
    !value.is_empty()
        && value.bytes().all(|b| {
            matches!(
                b,
                b'0'..=b'9'
                    | b'A'..=b'Z'
                    | b'a'..=b'z'
                    | b' '
                    | b'_'
                    | b'-'
                    | b'+'
                    | b'.'
                    | b'/'
                    | b','
                    | b':'
                    | b'='
            )
        })
}

pub(in crate::executor) fn sh_contains_shell_metas(value: &str) -> bool {
    let bytes = value.as_bytes();
    for (index, &b) in bytes.iter().enumerate() {
        match b {
            b' ' | b'\t' | b'\n' | b'\'' | b'"' | b'\\' | b'|' | b'&' | b';' | b'(' | b')'
            | b'<' | b'>' | b'!' | b'{' | b'}' | b'*' | b'[' | b'?' | b']' | b'^' | b'$' | b'`' => {
                return true
            }
            b'~' if index == 0 || matches!(bytes[index - 1], b'=' | b':') => return true,
            b'#' if index == 0 => return true,
            _ => {}
        }
    }
    false
}

/// assoc.c assoc_to_assign key rule (429-437): `$'...'` for keys holding
/// non-printing characters (ansic_shouldquote), `sh_double_quote` for keys
/// with shell metas, `sh_double_quote` for a bare `*` or `@` key
/// (ALL_ELEMENT_SUB), otherwise the bare key.
pub(in crate::executor) fn quote_assoc_display_key(key: &str) -> String {
    if ansic_shouldquote(key) {
        return ansic_quote(key);
    }
    if sh_contains_shell_metas(key) {
        return format!(
            "\"{}\"",
            key.replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('$', "\\$")
                .replace('\u{60}', "\\`")
        );
    }
    if key.len() == 1 && matches!(key, "*" | "@") {
        return format!("\"{key}\"");
    }
    key.to_string()
}

/// strtrans.c ansic_shouldquote (341-361): dollar-single-quote quoting is
/// value holds a non-printing byte. High-bit bytes follow the UTF-8-locale
/// multibyte path (351-354): a printable decoded character is fine, an
/// undecodable or non-printing one forces quoting.
pub(crate) fn ansic_shouldquote(value: &str) -> bool {
    // strtrans.c ansic_shouldquote (341-361) tests the raw byte stream;
    // raw-byte markers (U+E000 series) must decode first or a stored
    // non-printing byte reads as a printable PUA wide char.
    let bytes = crate::executor::substitution_metadata::shell_text_to_raw_bytes(value);
    // R8: one locale read per walk, not per decoded character.
    let utf8 = crate::locale::is_utf8();
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte < 0x80 {
            if !is_print_byte(byte) {
                return true;
            }
            index += 1;
            continue;
        }
        match decode_utf8_char(&bytes[index..]) {
            // The multibyte pass-through is the UTF-8-locale branch of
            // strtrans.c:351-354; under a non-UTF-8 locale (LC_ALL=C)
            // every high-bit byte is non-printing and forces quoting
            // (rubash#1464).
            Some(ch) if utf8 && is_printable_wide(ch) => index += ch.len_utf8(),
            _ => return true,
        }
    }
    false
}

/// strtrans.c ansic_quote (230-308): the $'...' form with the named C
/// escapes, backslash and single-quote escaped, printable bytes (and whole
/// printable UTF-8 characters under a UTF-8 locale, 266-282) literal, and
/// every other byte as a three-digit octal escape (291-294).
pub(crate) fn ansic_quote(value: &str) -> String {
    ansic_quote_impl(value, false)
}

/// Storage-serialization variant of [`ansic_quote`]: with
/// `octal_escape_zone`, a registry-zone char is octal-escaped byte by
/// byte even under a UTF-8 locale, where the display form emits the
/// printable wide char raw. The array storage form is re-parsed at
/// readback, and a raw zone char inside either quoting form is
/// indistinguishable from a live carrier there (niubash#1312: a
/// literal U+E308 element came back as a single backslash). Values
/// without zone chars serialize identically under both variants.
fn ansic_quote_impl(value: &str, octal_escape_zone: bool) -> String {
    // strtrans.c ansic_quote (230-308) walks the raw byte stream; decode
    // raw-byte markers first (same boundary as ansic_quote_with_markers in
    // execution_misc.rs) so stored non-printing bytes render as octal.
    let bytes = crate::executor::substitution_metadata::shell_text_to_raw_bytes(value);
    let mut out = String::with_capacity(4 * bytes.len() + 4);
    // R8: one locale read per walk, not per decoded character.
    let utf8 = crate::locale::is_utf8();
    out.push_str("$'");
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        match byte {
            0x1b => {
                out.push_str("\\E");
                index += 1;
            }
            0x07 => {
                out.push_str("\\a");
                index += 1;
            }
            0x08 => {
                out.push_str("\\b");
                index += 1;
            }
            0x09 => {
                out.push_str("\\t");
                index += 1;
            }
            0x0a => {
                out.push_str("\\n");
                index += 1;
            }
            0x0b => {
                out.push_str("\\v");
                index += 1;
            }
            0x0c => {
                out.push_str("\\f");
                index += 1;
            }
            0x0d => {
                out.push_str("\\r");
                index += 1;
            }
            b'\\' => {
                out.push_str("\\\\");
                index += 1;
            }
            b'\'' => {
                out.push_str("\\'");
                index += 1;
            }
            0x20..=0x7e => {
                out.push(byte as char);
                index += 1;
            }
            _ if byte >= 0x80 => match decode_utf8_char(&bytes[index..]) {
                // Whole-character literal output is the UTF-8-locale
                // branch (strtrans.c:266-282); under a non-UTF-8 locale
                // each high-bit byte falls to the octal arm below, one
                // byte at a time (rubash#1464).
                Some(ch)
                    if utf8
                        && is_printable_wide(ch)
                        && !(octal_escape_zone
                            && crate::executor::markers::is_marker_zone_char(ch)) =>
                {
                    out.push(ch);
                    index += ch.len_utf8();
                }
                _ => {
                    push_octal_escape(&mut out, byte);
                    index += 1;
                }
            },
            _ => {
                push_octal_escape(&mut out, byte);
                index += 1;
            }
        }
    }
    out.push('\'');
    out
}

fn push_octal_escape(out: &mut String, byte: u8) {
    out.push('\\');
    out.push((b'0' + ((byte >> 6) & 0o7)) as char);
    out.push((b'0' + ((byte >> 3) & 0o7)) as char);
    out.push((b'0' + (byte & 0o7)) as char);
}

/// strtrans.c ISPRINT for single-byte characters.
fn is_print_byte(byte: u8) -> bool {
    (0x20..=0x7e).contains(&byte)
}

/// strtrans.c iswprint under a UTF-8 locale (ansic_wshouldquote's
/// mbstowcs + iswprint walk, strtrans.c:312-336): glibc's print class is
/// the complement of its cntrl table — category Cc plus the
/// line/paragraph separators U+2028/U+2029 are non-printing
/// (locale.rs is_glibc_cntrl, the model printf's ansic_char_printable
/// verified against the glibc oracle for rubash#3942), while Cf format
/// characters (U+200B, U+00AD, U+FEFF) print. Rust's is_control() alone
/// misses the two separators (rubash#3946).
fn is_printable_wide(ch: char) -> bool {
    !crate::locale::is_glibc_cntrl(ch)
}

/// Decode one UTF-8 character at the slice start; None for an invalid or
/// truncated sequence (the mbrtowc MB_INVALIDCH/MB_NULLWCH cases).
fn decode_utf8_char(bytes: &[u8]) -> Option<char> {
    let len = match bytes.first()? {
        0x00..=0x7f => 1,
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return None,
    };
    if bytes.len() < len {
        return None;
    }
    std::str::from_utf8(&bytes[..len])
        .ok()
        .and_then(|s| s.chars().next())
}
