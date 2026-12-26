use super::is_assignment_carrier_byte;

/// Push a raw byte from an octal/hex escape. Bytes >= 0x80 are buffered for
/// possible UTF-8 multi-byte decoding (matching GNU's byte-level storage in a
/// UTF-8 locale). Bytes < 0x80 flush the buffer first, then go through
/// `push_ansi_c_byte` directly (carrier bytes get marker pairs, others become
/// plain chars).
pub(super) fn push_or_buffer_raw_byte(output: &mut String, buf: &mut Vec<u8>, byte: u32) {
    let byte = byte as u8;
    if byte >= 0x80 {
        buf.push(byte);
    } else {
        flush_raw_byte_buf(output, buf);
        push_ansi_c_byte(output, byte as u32);
    }
}

/// Flush the raw-byte buffer, attempting UTF-8 decoding. Valid UTF-8 sequences
/// become Unicode scalar chars (matching `u32cconv_utf8_text`'s char path, so
/// `$'\302\200'` and `printf '\U00000080'` produce the same internal String).
/// Invalid bytes become raw-byte marker pairs (matching `u32cconv_utf8_text`'s
/// marker path for 5/6-byte forms and lone continuation bytes).
pub(super) fn flush_raw_byte_buf(output: &mut String, buf: &mut Vec<u8>) {
    if buf.is_empty() {
        return;
    }
    let bytes = std::mem::take(buf);
    let mut start = 0;
    while start < bytes.len() {
        match std::str::from_utf8(&bytes[start..]) {
            Ok(s) => {
                output.push_str(s);
                break;
            }
            Err(e) => {
                let valid_len = e.valid_up_to();
                if valid_len > 0 {
                    if let Ok(s) = std::str::from_utf8(&bytes[start..start + valid_len]) {
                        output.push_str(s);
                    }
                }
                // The byte at valid_up_to is invalid — emit as marker pair.
                let invalid_byte = bytes[start + valid_len];
                output.push_str(
                    &crate::executor::substitution_metadata::encode_raw_byte_marker(invalid_byte),
                );
                start += valid_len + 1;
            }
        }
    }
}

pub(super) fn read_ansi_c_digits<I>(
    chars: &mut std::iter::Peekable<I>,
    radix: u32,
    max: usize,
) -> Option<u32>
where
    I: Iterator<Item = char>,
{
    let mut value = String::new();
    while value.len() < max {
        let Some(next) = chars.peek().copied() else {
            break;
        };
        if next.to_digit(radix).is_none() {
            break;
        }
        value.push(next);
        chars.next();
    }

    if value.is_empty() {
        None
    } else {
        u32::from_str_radix(&value, radix).ok()
    }
}

/// Read up to `max` hex digits, returning both the parsed value and the
/// raw digit string. Preserves partial reads so that `\u` followed by
/// fewer than 4 hex digits re-emits the consumed digits as literal text.
pub(super) fn read_ansi_c_digits_raw<I>(
    chars: &mut std::iter::Peekable<I>,
    radix: u32,
    max: usize,
) -> Option<(u32, String)>
where
    I: Iterator<Item = char>,
{
    let mut raw = String::new();
    while raw.len() < max {
        let Some(next) = chars.peek().copied() else {
            break;
        };
        if next.to_digit(radix).is_none() {
            break;
        }
        raw.push(next);
        chars.next();
    }
    if raw.is_empty() {
        None
    } else {
        u32::from_str_radix(&raw, radix).ok().map(|v| (v, raw))
    }
}

/// Push a `\u`/`\U` escape result into an ANSI-C output buffer.
/// Exact digit count is required for Unicode conversion; fewer digits
/// fall back to literal `\u` + the raw digits.
pub(super) fn push_unicode_ansi_c(output: &mut String, value: Option<(u32, String)>, prefix: &str) {
    match value {
        Some((codepoint, _raw)) => push_ansi_c_codepoint(output, codepoint),
        None => output.push_str(prefix),
    }
}

pub(super) fn push_ansi_c_codepoint(output: &mut String, value: u32) {
    // Values with the top bit set (>= 0x80000000) produce NOTHING in every
    // locale (rubash#1465): lib/sh/unicode.c u32cconv reaches wctomb only
    // for `c <= 0x7fffffff`, and its u32toutf8 length table tops out below
    // 0x80000000 (`wc < 0x080000000` is the widest, 6-byte, class), so the
    // conversion yields zero bytes before the locale split is even
    // consulted — `$'\UFFFFFFFF'` and `$'a\U80000000b'` lose the escape
    // entirely. This drop must precede the #353 locale gate below, which
    // would otherwise keep the escape literal under LC_ALL=C.
    if value >= 0x8000_0000 {
        return;
    }
    // The band between the Unicode maximum and the sign bit
    // (U+110000..=U+7FFFFFFF, rubash#3947) needs no special case: GNU
    // strtrans.c:161-181 -> unicode.c:239 u32cconv -> unicode.c:154
    // u32toutf8 encodes it as the historic 4/5/6-byte UTF-8 forms under
    // a UTF-8 locale (U+110000 -> F4 90 80 80, U+200000 -> F8 88 80 80
    // 80, U+7FFFFFFF -> FD BF BF BF BF BF — verified against WSL GNU
    // Bash 5.3.x script-file probes), while the non-UTF-8 branch of the
    // locale gate below re-emits the escape literally through the same
    // u32tocesc fallback the rest of the band uses. u32cconv_utf8_text
    // carries these values as raw-byte marker pairs — the same
    // transport the surrogate CESU-8 encodings already use — so they
    // decode back to the exact GNU bytes at the output boundary.
    // (The earlier #1606 hold kept this band literal in every locale;
    // that predated the UTF-8-locale probes and contradicted GNU there.)
    // GNU strtrans.c:161-181 decodes $'\uNNNN'/'\UNNNNNNNN' through the same
    // u32cconv as printf (lib/sh/unicode.c:239): wctomb on a 4-byte-wchar_t
    // UTF-8 platform encodes every value <= 0x7fffffff, including surrogates
    // (ED A0 80) and the 5/6-byte forms; larger values produce nothing.
    //
    // Locale gate (rubash#353): strtrans.c:174 translates values <= 0x7f
    // directly (ASCII needs no conversion), everything else goes through
    // u32cconv, whose non-UTF-8-locale fallback is u32tocesc
    // (unicode.c:141: `\u%04X` / `\U%08X`, ISO C99 escape with UPPERCASE
    // hex) — under `LC_ALL=C` GNU keeps `$'\u00e9'` as the six literal
    // characters `\u00E9`. The locale name is read dynamically (see
    // locale::ansi_lex_locale_name: a re-derivation under a line's
    // read-time locale pins it), so an `export LC_ALL=...` earlier in the
    // script is honored at the word's GNU read time.
    // The gate asks the ONE shared locale decision
    // (locale::locale_name_selects_utf8, the same predicate behind the
    // `${#var}` length face): a non-UTF-8 decision closes it — and that
    // includes the no-locale-variables case, where setlocale(LC_ALL, "")
    // falls back to the C locale (locale.c set_default_locale), so
    // `$'\uE301'` stays the six literal characters and `${#x}` counts 6,
    // exactly as GNU does (rubash#1837; this gate used to treat an empty
    // locale name as platform-default UTF-8 while the length face
    // treated it as C, so the two faces disagreed in that environment).
    let non_utf8_locale =
        !crate::locale::locale_name_selects_utf8(&crate::locale::ansi_lex_locale_name());
    if value > 0x7f && non_utf8_locale {
        if value < 0x1_0000 {
            output.push_str(&format!("\\u{value:04X}"));
        } else {
            output.push_str(&format!("\\U{value:08X}"));
        }
        return;
    }
    let decoded = crate::executor::substitution_metadata::u32cconv_utf8_text(value);
    // Registry-zone chars (U+E000..=U+E3FF) are user-reachable here —
    // $'\uE314' is real data, but the same codepoint is a transport guard.
    // E000-escape them at this entry so the decode boundary restores the
    // char instead of reading it as a marker (governance 3.1 user_reachable
    // rule; the E1xx byte-pair/UTF-8 mixed-decoding ambiguity).
    //
    // rubash#1234: that protection applies ONLY when `decoded` is the
    // genuine scalar char itself. For non-scalar values (surrogates,
    // > U+10FFFF) and carrier-control values, u32cconv_utf8_text returns
    // RAW-BYTE marker pairs — the transport form every single-layer
    // decoder (echo's decode_raw_byte_markers, pipeline serialization)
    // already restores to bytes, exactly like the `\x` byte path below.
    // Running those pairs through push_literal_char demoted them to
    // literal PUA text (U+E400-prefixed), which only printf's two-layer
    // accessor unwrapped again; echo/pipelines then emitted the marker
    // chars themselves as UTF-8 garbage. Push the pair form verbatim so
    // `\u`/`\U` raw bytes are indistinguishable from `\x` raw bytes.
    let is_genuine_scalar = match char::from_u32(value) {
        Some(ch) => decoded == String::from(ch),
        None => false,
    };
    if is_genuine_scalar {
        for ch in decoded.chars() {
            crate::executor::markers::push_literal_char(output, ch);
        }
    } else {
        output.push_str(&decoded);
    }
}

/// GNU strtrans.c ansicstr: `\xHH` and octal escapes emit one RAW byte
/// (`c &= 0xFF; *r++ = c;`) -- they never go through locale conversion, so
/// values >= 0x80 are single bytes, not UTF-8 encodings (nquote4.tests
/// `$'ab\x{cd}e'` -> `ab\xcd e`). Rubash words are Rust Strings, so bytes
/// >= 0x80 travel as the owner-tagged U+E000 raw-byte marker pair and are
/// > decoded exactly once at the output boundary
/// > (write_buffered_builtin_output / pipeline materialization).
///
/// A decoded control byte that collides with one of the assignment walker's
/// C0 carriers must be tagged the same way. `$'\037'` is a genuine U+001F
/// data byte, but U+001F is also how the lexer stores a literal `$` inside a
/// single-quoted word (`'$$'` -> 1f 1f). Both reach the assignment expander
/// as the same bytes with the same `\x1c` quoted prefix, so no downstream
/// pass can tell them apart by inspection -- verified by dumping the value
/// at expand_assignment_value_inner, where `a='$$'` and `x=$'\037'` are
/// byte-identical (`1c 1f 1f` vs `1c 1f`). Restoring the carrier is correct
/// for the single-quote case and corrupts the ANSI-C case; tagging the
/// decoded byte keeps the two distinguishable so the carrier restore can
/// run unconditionally. GNU stores 24 24 for `'$$'` (real dollars), so the
/// restore is what makes rubash's storage bytes match GNU's.
pub(super) fn push_ansi_c_byte(output: &mut String, byte: u32) {
    if byte < 0x80 {
        if let Some(ch) = char::from_u32(byte) {
            if is_assignment_carrier_byte(byte) {
                output.push_str(
                    &crate::executor::substitution_metadata::encode_raw_byte_marker(byte as u8),
                );
            } else {
                output.push(ch);
            }
        }
    } else {
        output
            .push_str(&crate::executor::substitution_metadata::encode_raw_byte_marker(byte as u8));
    }
}
