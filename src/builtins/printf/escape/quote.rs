/// GNU shquote.c:95 sh_single_quote(): wrap in `'...'`, embedding a
/// literal `'` as `'\''`. The single-character string `'` collapses to
/// `\'`. Selected by printf's altform flag (`%#q`, printf.def:699).
fn single_shell_quote(value: &str) -> String {
    if value == "'" {
        return "\\'".to_string();
    }
    if !value.as_bytes().contains(&b'\'') {
        let mut quoted = String::with_capacity(value.len() + 2);
        quoted.push('\'');
        quoted.push_str(value);
        quoted.push('\'');
        return quoted;
    }
    let mut quoted = String::with_capacity(value.len() + 6);
    quoted.push('\'');
    for ch in value.chars() {
        quoted.push(ch);
        if ch == '\'' {
            quoted.push_str("\\''");
        }
    }
    quoted.push('\'');
    quoted
}

/// The glibc `iswprint` verdict under a UTF-8 locale (LC_ALL=C.utf8,
/// measured with a probe program against the locale's actual print
/// class): a C1 control (U+0080..=U+009F) is NOT printable, and neither
/// are the line/paragraph separators U+2028/U+2029, while format
/// characters (U+200B, U+00AD, U+FEFF), spaces (U+00A0, U+3000), PUA
/// and every normal graphic character ARE. Rust's `char::is_control()`
/// covers the C0+C1 Cc category; the two separator codepoints are the
/// glibc residual this model adds. Codepoints unassigned in the Unicode
/// allocation (U+0378, U+D7FF, U+10FFFF in the probe) are also
/// non-printing to glibc; this model treats them as printable — a
/// documented residual confined to unassigned codepoints, which no
/// assigned character's rendering depends on.
fn ansic_char_printable(ch: char, utf8_locale: bool) -> bool {
    if !ch.is_ascii() && !utf8_locale {
        // Under a non-UTF-8 locale every byte >= 0x80 is non-printing
        // (rubash#1464).
        return false;
    }
    !ch.is_control() && ch != '\u{2028}' && ch != '\u{2029}'
}

/// GNU printf.def:695-702 quoting decision for %q/%Q: empty -> `''`;
/// ansic_shouldquote (control characters / non-printable bytes) ->
/// ansic_quote ($'...'); altform (`%#q') -> sh_single_quote; otherwise
/// sh_backslash_quote with flags 3.
pub(in crate::builtins::printf) fn shell_quote_form(value: &str, altform: bool) -> String {
    if value.is_empty() {
        return "''".to_string();
    }

    // Raw-byte marker pairs (U+E000 + U+E0xx payload) carry bytes that do
    // not form printable characters. GNU printf %q renders such a value as
    // $'...' with one octal escape per non-printable byte (strtrans.c
    // ansic_quote over the byte string; unicode3.sub payload
    // $'5\247@3\231+...'). The marker chars themselves are private-use and
    // never is_control(), so they must be decoded before the quote decision.
    // rubash#1060: only a genuine E000+payload pair marks stored raw bytes;
    // a literal user U+E000 falls through to the char paths and renders
    // verbatim like any printable PUA char (GNU sh_backslash_quote).
    if value.is_ascii() {
        // Pure ASCII cannot contain U+E000 raw-byte marker pairs or multibyte
        // characters; only ASCII control bytes (< 0x20 or 0x7F) trigger $'...'.
        if value.as_bytes().iter().any(u8::is_ascii_control) {
            return ansi_c_shell_quote(value);
        }
        if altform {
            return single_shell_quote(value);
        }
        return backslash_quote(value);
    }

    if crate::executor::substitution_metadata::has_raw_byte_marker_pair(value) {
        let bytes =
            crate::executor::substitution_metadata::decode_raw_byte_markers(value.as_bytes());
        return ansi_c_shell_quote_bytes(&bytes);
    }

    // GNU printf.def:695-698: %q uses ansic_quote whenever
    // ansic_shouldquote (strtrans.c:341-361) fires — any character
    // non-printable IN THE LOCALE. Under a non-UTF-8 locale every byte
    // >= 0x80 is non-printing, so a value like café takes the $'...'
    // form with per-byte octal escapes under LC_ALL=C even though it
    // contains no control characters (rubash#1464).
    // rubash#3942: under a UTF-8 locale the print class is glibc's
    // iswprint (strtrans.c ansic_wshouldquote mbstowcs + iswprint walk),
    // so a C1 control or U+2028 in the value forces the $'...' form the
    // same way a C0 control does.
    let utf8_locale = crate::locale::is_multi_byte_active();
    if value
        .chars()
        .any(|ch| !ansic_char_printable(ch, utf8_locale))
    {
        return ansi_c_shell_quote(value);
    }

    if altform {
        return single_shell_quote(value);
    }

    // GNU shquote.c sh_backslash_quote with flags=3 (printf.def:702): the
    // default bstab table determines which characters get a backslash.
    // Additionally, `#` at the start of the string is backslash-quoted
    // (comment char), and `~` at the start or after `:` / `=` is
    // backslash-quoted (tilde expansion, flags & 1). Non-ASCII printable
    // characters are copied verbatim (shquote.c COPY_CHAR_P in the
    // HANDLE_MULTIBYTE branch).
    backslash_quote(value)
}

/// GNU shquote.c `sh_backslash_quote` with `flags = 3` (the `printf %q`
/// call site at printf.def:702). The default `bstab` table marks which
/// characters receive a backslash; `flags & 1` additionally quotes `~` at
/// the start of the word or after `:` / `=`, and `#` at the start is always
/// quoted as a comment character.
fn backslash_quote(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len());
    let mut prev: Option<char> = None;
    for ch in value.chars() {
        if needs_backslash(ch, prev) {
            quoted.push('\\');
        }
        quoted.push(ch);
        prev = Some(ch);
    }
    quoted
}

#[inline]
fn needs_backslash(ch: char, prev: Option<char>) -> bool {
    if !ch.is_ascii() {
        // GNU sh_backslash_quote: multibyte characters are copied verbatim
        // (shquote.c COPY_CHAR_P in the HANDLE_MULTIBYTE branch).
        return false;
    }
    if bstab_needs_quote(ch) {
        return true;
    }
    // shquote.c: `#` at the start of the string is a comment char.
    if ch == '#' {
        return prev.is_none();
    }
    // shquote.c flags & 1: `~` at the start or after `:` / `=` is special.
    if ch == '~' {
        return matches!(prev, None | Some(':' | '='));
    }
    false
}

/// GNU shquote.c `bstab` table: characters that always receive a backslash.
/// Control characters (TAB, NL) are listed for fidelity to the C source but
/// are caught earlier by the `is_control()` ansic_shouldquote gate.
fn bstab_needs_quote(ch: char) -> bool {
    matches!(
        ch,
        '\t' | '\n'
            | ' '
            | '!'
            | '"'
            | '$'
            | '&'
            | '\''
            | '('
            | ')'
            | '*'
            | ','
            | ';'
            | '<'
            | '>'
            | '?'
            | '['
            | '\\'
            | ']'
            | '^'
            | '`'
            | '{'
            | '|'
            | '}'
    )
}

/// GNU strtrans.c ansic_quote over the raw byte string (printf %q of a
/// value whose bytes do not form printable characters): named escapes for
/// the C0 specials, verbatim printable runs (valid multibyte sequences
/// included), and one 3-digit octal escape per non-printable or invalid
/// byte, walking one byte at a time exactly like utf8_mbstrlen.
#[inline]
fn push_octal_escape(quoted: &mut String, byte: u8) {
    let buf = [
        b'\\',
        b'0' + (byte >> 6),
        b'0' + ((byte >> 3) & 7),
        b'0' + (byte & 7),
    ];
    // SAFETY: `buf` is strictly ASCII (`\` and `'0'..='7'`).
    if let Ok(s) = std::str::from_utf8(&buf) {
        quoted.push_str(s);
    }
}

fn ansi_c_shell_quote_bytes(bytes: &[u8]) -> String {
    let mut quoted = String::with_capacity(bytes.len() + 8);
    quoted.push_str("$'");
    let utf8 = crate::locale::is_multi_byte_active();
    let mut rest: &[u8] = bytes;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(text) => {
                push_ansic_escaped_chars(&mut quoted, text.chars(), utf8);
                break;
            }
            Err(error) => {
                let valid = error.valid_up_to();
                if let Ok(text) = std::str::from_utf8(&rest[..valid]) {
                    push_ansic_escaped_chars(&mut quoted, text.chars(), utf8);
                }
                push_octal_escape(&mut quoted, rest[valid]);
                rest = &rest[valid + 1..];
            }
        }
    }
    quoted.push('\'');
    quoted
}

fn push_ansic_escaped_chars(quoted: &mut String, chars: impl Iterator<Item = char>, utf8: bool) {
    for ch in chars {
        match ch {
            '\\' => quoted.push_str("\\\\"),
            '\'' => quoted.push_str("\\'"),
            '\x07' => quoted.push_str("\\a"),
            '\x08' => quoted.push_str("\\b"),
            crate::executor::markers::QUOTED_WORD_PREFIX => quoted.push_str("\\E"),
            '\x0c' => quoted.push_str("\\f"),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            '\x0b' => quoted.push_str("\\v"),
            ch if ch.is_ascii_control() => push_octal_escape(quoted, ch as u8),
            // strtrans.c ansic_quote copies a whole character verbatim
            // only on the UTF-8-locale multibyte branch (266-282); under
            // a non-UTF-8 locale its bytes are escaped one at a time
            // (rubash#1464).
            ch if !ch.is_ascii() && !utf8 => {
                let mut buffer = [0u8; 4];
                for &byte in ch.encode_utf8(&mut buffer).as_bytes() {
                    push_octal_escape(quoted, byte);
                }
            }
            // rubash#3942: a VALID multibyte character is copied verbatim
            // only when it is printable (strtrans.c ansic_quote's
            // iswprint branch) — a non-printing one (C1 controls,
            // U+2028/U+2029) falls through to the octal escape of each of
            // its bytes, exactly like the invalid-byte path.
            ch if !ch.is_ascii() && !ansic_char_printable(ch, utf8) => {
                let mut buffer = [0u8; 4];
                for &byte in ch.encode_utf8(&mut buffer).as_bytes() {
                    push_octal_escape(quoted, byte);
                }
            }
            ch => quoted.push(ch),
        }
    }
}

fn ansi_c_shell_quote(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 6);
    quoted.push_str("$'");
    // R8: one locale read per walk, not per character.
    let utf8 = crate::locale::is_multi_byte_active();
    push_ansic_escaped_chars(&mut quoted, value.chars(), utf8);
    quoted.push('\'');
    quoted
}
