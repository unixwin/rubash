//! Digit-run parsers and locale-aware `\u`/`\U` encoders for `printf` escapes.

use std::fmt::Write as _;

#[inline]
pub(super) fn read_escape_digits_str_with_count(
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
pub(super) fn read_escape_digits_str(tail: &mut &str, radix: u32, max: usize) -> Option<u32> {
    read_escape_digits_str_with_count(tail, radix, max).map(|(v, _)| v)
}

#[inline]
pub(super) fn read_prefixed_escape_digits<I>(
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
pub(super) fn read_escape_digits<I>(
    chars: &mut std::iter::Peekable<I>,
    radix: u32,
    max: usize,
) -> Option<u32>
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
pub(super) fn unicode_escape_text(codepoint: u32) -> String {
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
