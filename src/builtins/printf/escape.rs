use std::fmt::Write as _;

use crate::executor::substitution_metadata::encode_raw_byte_marker;

/// Expand one backslash escape from the FORMAT string. Returns the expanded
/// text plus an optional bare builtin_error body (no shell prefix): GNU
/// printf.def tescape() reports `missing hex digit for \x` (and the \u/\U
/// analogue) through builtin_error without setting conversion_error, so the
/// diagnostic is stderr-only and the exit status stays 0.
pub(super) fn expand_format_escape<I>(
    chars: &mut std::iter::Peekable<I>,
) -> (String, Option<String>)
where
    I: Iterator<Item = char>,
{
    // GNU printf.def tescape: an unrecognized escape letter is NOT
    // consumed — the backslash is emitted and the letter is reprocessed
    // as ordinary format text, so `\%` leaves the `%` conversion live
    // (rubash#1262: `printf '<\%s>\n' 'a b'` printed `<\%s>` literally).
    // Only the recognized starters below consume their letter.
    match chars.peek().copied() {
        Some(
            'a'
            | 'b'
            | 'e'
            | 'E'
            | 'f'
            | 'n'
            | 'r'
            | 't'
            | 'v'
            | '\\'
            | '\''
            | '"'
            | '?'
            | 'x'
            | 'u'
            | 'U'
            | '0'..='7',
        ) => {}
        _ => return ("\\".to_string(), None),
    }
    match chars.next() {
        Some('a') => ("\x07".to_string(), None),
        Some('b') => ("\x08".to_string(), None),
        // \e and \f decode to carrier bytes (0x1b QUOTED_WORD_PREFIX, 0x0c):
        // as data they must be marker-tagged so no carrier consumer claims
        // them (unicode1.sub printf -v). Same contract as push_ansi_c_byte.
        Some('e') | Some('E') => (encode_raw_byte(0x1b), None),
        Some('f') => (encode_raw_byte(0x0c), None),
        Some('n') => ("\n".to_string(), None),
        Some('r') => ("\r".to_string(), None),
        Some('t') => ("\t".to_string(), None),
        Some('v') => ("\x0b".to_string(), None),
        Some('\\') => ("\\".to_string(), None),
        // GNU printf.def:1148-1158: \', \", \? in the format string are
        // recognized as escape sequences with backslash removal (sawc==0).
        Some('\'') => ("'".to_string(), None),
        Some('"') => ("\"".to_string(), None),
        Some('?') => ("?".to_string(), None),
        Some('x') => {
            // GNU printf.def:1108-1124 tescape: `\xNN` is a BYTE escape —
            // `*cp = evalue & 0xFF` — the raw byte, never a UTF-8 codepoint
            // encoding (rubash#540: `printf 'a\xe9b'` emits 61 e9 62).
            match read_escape_digits(chars, 16, 2) {
                Some(value) => (format_escape_byte(Some(value), ""), None),
                None => (
                    "\\x".to_string(),
                    Some("printf: missing hex digit for \\x".to_string()),
                ),
            }
        }
        Some('u') => format_unicode_escape(read_escape_digits(chars, 16, 4), "\\u", 'u'),
        Some('U') => format_unicode_escape(read_escape_digits(chars, 16, 8), "\\U", 'U'),
        // GNU printf.def tescape() octal: `temp = 2 + (!evalue && !!sawc)`.
        // In the FORMAT string sawc is NULL, so a leading-\0 escape takes at
        // most two more digits (three total); the fourth digit stays literal
        // (`printf '\0007'` emits NUL then `7`). The %b path passes sawc and
        // takes three more (see expand_percent_b).
        Some('0') => (
            format_escape_byte(read_escape_digits(chars, 8, 2).or(Some(0)), ""),
            None,
        ),
        Some(octal @ '1'..='7') => (
            format_escape_byte(read_prefixed_escape_digits(chars, octal, 8, 3), ""),
            None,
        ),
        Some(other) => (format!("\\{other}"), None),
        None => ("\\".to_string(), None),
    }
}

fn format_unicode_escape(value: Option<u32>, prefix: &str, kind: char) -> (String, Option<String>) {
    match value {
        Some(codepoint) => (unicode_escape_text(codepoint), None),
        None => (
            prefix.to_string(),
            Some(format!("printf: missing unicode digit for \\{kind}")),
        ),
    }
}

fn format_escape_byte(value: Option<u32>, fallback: &str) -> String {
    value
        .map(|byte| encode_raw_byte(byte as u8))
        .unwrap_or_else(|| fallback.to_string())
}

#[inline]
fn push_raw_byte(output: &mut String, byte: u8) {
    // ASCII bytes that collide with text-layer carriers must travel as
    // raw-byte marker pairs (same rule as push_ansi_c_byte in
    // lexer/ansi.rs): printf '\x15' emits byte 0x15, and a bare char 0x15
    // would be claimed by the PROTECTED_BACKSLASH restore.
    if byte.is_ascii() && !crate::lexer::ansi::is_assignment_carrier_byte(byte as u32) {
        output.push(char::from(byte));
    } else {
        output.push_str(&encode_raw_byte_marker(byte));
    }
}

fn encode_raw_byte(byte: u8) -> String {
    let mut out = String::with_capacity(4);
    push_raw_byte(&mut out, byte);
    out
}

pub(super) fn raw_bytes(value: &str) -> Vec<u8> {
    crate::executor::substitution_metadata::shell_text_to_raw_bytes(value)
}

/// Expand a `%b` argument. Returns the expanded text, whether a `\c` escape
/// stopped the output, and an optional bare builtin_error body for the
/// missing-digit diagnostics (GNU tescape: builtin_error only, exit status
/// unaffected).
pub(super) fn expand_percent_b(value: &str) -> (String, bool, Option<String>) {
    // Fast path: plain %b argument without any backslash escape.
    if !value.as_bytes().contains(&b'\\') {
        return (value.to_string(), false, None);
    }

    let mut output = String::with_capacity(value.len());
    let mut rest = value;
    let mut stop_output = false;
    let mut diagnostic = None;

    while let Some(bs) = rest.as_bytes().iter().position(|&b| b == b'\\') {
        if bs > 0 {
            output.push_str(&rest[..bs]);
        }
        let after_bs = &rest[bs + 1..];
        let mut chars = after_bs.chars();
        let Some(esc) = chars.next() else {
            output.push('\\');
            rest = "";
            break;
        };
        let mut tail = chars.as_str();
        match esc {
            'c' => {
                stop_output = true;
                rest = "";
                break;
            }
            'a' => output.push('\x07'),
            'b' => output.push('\x08'),
            'e' | 'E' => push_raw_byte(&mut output, 0x1b),
            'f' => push_raw_byte(&mut output, 0x0c),
            'n' => output.push('\n'),
            'r' => output.push('\r'),
            't' => output.push('\t'),
            'v' => output.push('\x0b'),
            '\\' => output.push('\\'),
            'x' => {
                // GNU printf.def:1108-1124 tescape: `\xNN` is a BYTE escape
                // (`*cp = evalue & 0xFF`), shared by the %b operand path —
                // raw bytes, never a UTF-8 codepoint encoding (rubash#540).
                match read_escape_digits_str(&mut tail, 16, 2) {
                    Some(byte) => push_raw_byte(&mut output, byte as u8),
                    None => {
                        if diagnostic.is_none() {
                            diagnostic = Some("printf: missing hex digit for \\x".to_string());
                        }
                        output.push_str("\\x");
                    }
                }
            }
            'u' => {
                let (expanded, missing) =
                    format_unicode_escape(read_escape_digits_str(&mut tail, 16, 4), "\\u", 'u');
                if missing.is_some() && diagnostic.is_none() {
                    diagnostic = missing;
                }
                output.push_str(&expanded);
            }
            'U' => {
                let (expanded, missing) =
                    format_unicode_escape(read_escape_digits_str(&mut tail, 16, 8), "\\U", 'U');
                if missing.is_some() && diagnostic.is_none() {
                    diagnostic = missing;
                }
                output.push_str(&expanded);
            }
            // GNU printf.def tescape with sawc != NULL: a leading-0 octal
            // escape consumes up to three MORE digits (four total), so
            // %b '\0007' is a single BEL.
            '0' => {
                let byte = read_escape_digits_str(&mut tail, 8, 3).unwrap_or(0);
                push_raw_byte(&mut output, byte as u8);
            }
            octal @ '1'..='7' => {
                let mut acc = (octal as u32) - ('0' as u32);
                if let Some((extra, digits)) = read_escape_digits_str_with_count(&mut tail, 8, 2) {
                    acc = (acc << (3 * digits)) | extra;
                }
                push_raw_byte(&mut output, acc as u8);
            }
            // GNU printf.def:1148-1158 + default: \', \", \? and all
            // unrecognized escapes in %b keep the backslash (sawc!=0).
            other => {
                output.push('\\');
                output.push(other);
            }
        }
        rest = tail;
    }

    if !stop_output && !rest.is_empty() {
        output.push_str(rest);
    }

    (output, stop_output, diagnostic)
}

#[inline]
fn read_escape_digits_str_with_count(
    tail: &mut &str,
    radix: u32,
    max: usize,
) -> Option<(u32, usize)> {
    let bytes = tail.as_bytes();
    let mut acc: u32 = 0;
    let mut count = 0usize;
    while count < max && count < bytes.len() {
        let d = match bytes[count] {
            b'0'..=b'9' => u32::from(bytes[count] - b'0'),
            b'a'..=b'f' => u32::from(bytes[count] - b'a' + 10),
            b'A'..=b'F' => u32::from(bytes[count] - b'A' + 10),
            _ => break,
        };
        if d >= radix {
            break;
        }
        acc = acc.checked_mul(radix)?.checked_add(d)?;
        count += 1;
    }
    if count == 0 {
        None
    } else {
        *tail = &tail[count..];
        Some((acc, count))
    }
}

#[inline]
fn read_escape_digits_str(tail: &mut &str, radix: u32, max: usize) -> Option<u32> {
    read_escape_digits_str_with_count(tail, radix, max).map(|(v, _)| v)
}

#[inline]
fn read_prefixed_escape_digits<I>(
    chars: &mut std::iter::Peekable<I>,
    first: char,
    radix: u32,
    max: usize,
) -> Option<u32>
where
    I: Iterator<Item = char>,
{
    let mut acc = first.to_digit(radix)?;
    let mut count = 1usize;
    while count < max {
        let Some(ch) = chars.peek().copied() else {
            break;
        };
        let Some(digit) = ch.to_digit(radix) else {
            break;
        };
        chars.next();
        acc = acc.checked_mul(radix)?.checked_add(digit)?;
        count += 1;
    }
    Some(acc)
}

#[inline]
fn read_escape_digits<I>(chars: &mut std::iter::Peekable<I>, radix: u32, max: usize) -> Option<u32>
where
    I: Iterator<Item = char>,
{
    let mut acc: u32 = 0;
    let mut count = 0usize;
    while count < max {
        let Some(ch) = chars.peek().copied() else {
            break;
        };
        let Some(digit) = ch.to_digit(radix) else {
            break;
        };
        chars.next();
        acc = acc.checked_mul(radix)?.checked_add(digit)?;
        count += 1;
    }
    (count > 0).then_some(acc)
}

/// Format a `\u`/`\U` escape (format string).
///
/// Encode a parsed `\u`/`\U` code point under the active locale.
///
/// GNU printf.def walks the value through u32cconv() (lib/sh/unicode.c) with
/// the locale active. In a multibyte locale the result is the UTF-8 encoding
/// (`\u00FF` -> C3 BF under C.utf8). In a single-byte locale a value that does
/// not fit in one ASCII byte is re-emitted as a literal escape in canonical
/// form: `\u%04X` up to 0xFFFF, `\U%08X` above, so `\U000000FF` folds onto
/// `\u00FF` and `\U0001F600` stays `\U0001F600`. The canonical form is chosen
/// from the parsed value, not the digit run as typed, which is why a partial
/// `\uff` also becomes `\u00FF` (unicode2.sub, LC_CTYPE=C).
/// GNU printf.def:1132-1140 passes every value > 0x7F through u32cconv()
/// (lib/sh/unicode.c:239), which on a 4-byte-wchar_t platform (Linux/glibc
/// with __STDC_ISO_10646__) calls wctomb for all values <= 0x7FFFFFFF,
/// including the 5/6-byte UTF-8 forms above 0x10FFFF. There is no 0x10FFFF
/// cap in the C source. u32cconv_utf8_text handles the full range: valid
/// Unicode scalars become chars, 5/6-byte forms become marker pairs, and
/// values > 0x7FFFFFFF produce nothing (matching wctomb's -1 return).
fn unicode_escape_text(codepoint: u32) -> String {
    // rubash#2979: u32cconv converts in the shell's CURRENT locale —
    // ask the active (guard) locale, not the process environment.
    if codepoint <= 0x7F || crate::locale::is_multi_byte_active() {
        let text = crate::executor::substitution_metadata::u32cconv_utf8_text(codepoint);
        // rubash#3921 (D2): a genuine scalar in the marker zone
        // (U+E000..=U+E401) returns as a lone char, and the printf
        // output path runs `raw_bytes` (shell_text_to_raw_bytes) over
        // the segment — a lone U+E000 + payload pair folds to a NUL
        // byte. E400-escape a single-char result so raw_bytes restores
        // the char; multi-char results are raw-byte marker pairs (the
        // 5/6-byte forms, the control-carrier arm) and already are
        // transport, so they pass through untouched. Never touch
        // u32cconv_utf8_text itself — IFS needs the bare char there
        // (glob2.sub uses IFS=$'\u3b1').
        if text.chars().count() == 1 {
            return crate::executor::substitution_metadata::escape_marker_zone_chars(&text);
        }
        return text;
    }
    // Emit the escape literally: backslash + u/U + canonical hex. The
    // backslash is built from its code point so the format strings below stay
    // free of backslash escapes.
    let mut out = String::with_capacity(10);
    out.push(char::from(0x5c));
    if codepoint <= 0xFFFF {
        let _ = write!(out, "u{codepoint:04X}");
    } else {
        let _ = write!(out, "U{codepoint:08X}");
    }
    out
}

/// GNU shquote.c:95 sh_single_quote(): wrap in `'...'`, embedding a
/// literal `'` as `'\''`. The single-character string `'` collapses to
/// `\'`. Selected by printf's altform flag (`%#q`, printf.def:699).
pub(super) fn single_shell_quote(value: &str) -> String {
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
pub(super) fn shell_quote_form(value: &str, altform: bool) -> String {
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

#[cfg(test)]
mod zero_alloc_tests {
    use super::*;

    #[test]
    fn percent_b_and_shell_quote_fast_paths_match_gnu() {
        assert_eq!(
            expand_percent_b("plain_text"),
            ("plain_text".to_string(), false, None)
        );
        assert_eq!(
            expand_percent_b("a\\tb\\x41\\0101\\cignored"),
            ("a\tbAA".to_string(), true, None)
        );
        assert_eq!(
            expand_percent_b("bad\\x"),
            (
                "bad\\x".to_string(),
                false,
                Some("printf: missing hex digit for \\x".to_string())
            )
        );
        assert_eq!(shell_quote_form("plain_word", false), "plain_word");
        assert_eq!(shell_quote_form("#comment", false), "\\#comment");
        assert_eq!(shell_quote_form("a#b", false), "a#b");
        assert_eq!(shell_quote_form("~user", false), "\\~user");
        assert_eq!(
            shell_quote_form("PATH=~a:b~c=~d", false),
            "PATH=\\~a:b~c=\\~d"
        );
        assert_eq!(shell_quote_form("a b", true), "'a b'");
        assert_eq!(shell_quote_form("a'b", true), "'a'\\''b'");
        assert_eq!(shell_quote_form("a\nb\x01", false), "$'a\\nb\\001'");
    }
}
