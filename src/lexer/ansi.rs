/// C0 bytes the assignment walker uses as data-quote carriers
/// (U+0014 backslash, U+0017 quote, U+001A backtick, U+001F dollar). A byte
/// with one of these values that came out of ANSI-C decoding is DATA, not a
/// carrier, and must be tagged so the carrier restore cannot claim it.
pub(crate) fn is_assignment_carrier_byte(byte: u32) -> bool {
    // U+000C form feed and U+0013 are not quote carriers, but they are
    // control bytes that StorageWordIter's is_ascii_whitespace splitter
    // (0x0c) and PARAM_NAME_END_MARKER (0x13) would otherwise claim,
    // so they take the same owner-tagged carrier as the C0 quote bytes.
    // unicode1.sub [0x000c]=$'\f' and [0x0013]=$'\023' both collapsed to
    // empty elements without this.
    // U+0018 is the double-quote sentinel used by embedded-parameter
    // expansion; U+001C is the protected-whitespace / alternate-word
    // marker. Both must be tagged so the expansion walker treats them as
    // data, not markers (exp1.sub $'\c\\\001' and $'\034').
    // U+001D is the array-storage sentinel (declare/storage.rs, arrays/storage.rs);
    // a decoded \c] (0x1d) must be tagged so it is not misinterpreted as an
    // array marker prefix (nquote5.sub $'\c[\c\\\c]\c^\c_\c?').
    // U+001B is the quoted-tilde marker prefix (lexer/word.rs);
    // a decoded \c[ (0x1b, ESC) must be tagged so it is not misinterpreted
    // as a tilde marker (nquote5.sub $'\c[').
    // 0x0c is a plain data byte (the former PATSUB_QUOTED_VALUE_END carrier
    // moved to U+E311); it stays encoded so user \f input never collides
    // with residual text-layer consumers.
    // The tagged set must cover every text-layer carrier byte so a decoded
    // data byte can never be claimed by a carrier consumer. This is the same
    // set bytes_to_assignment_shell_text (substitution_metadata.rs) stores:
    // {0x0c, CTLESC(0x11), PARAM_NAME_END_MARKER(0x13)} plus the whole
    // 0x14..=0x1f carrier block — including PROTECTED_BACKSLASH(0x15),
    // PROTECTED_LITERAL_BACKSLASH(0x19), and SUBSCRIPT_CARRIER /
    // PARSE_ERROR_FIELD_SEP / HEREDOC_WARNED_BODY_PREFIX(0x1e). An
    // incomplete list is what made $'\025'/$'\031'/$'\036' decode to a raw
    // char that the backslash/subscript restores then mangled
    // (unicode1.sub U+00000015/U+00000019/U+0000001E).
    use crate::executor::markers::{CTLESC, PARAM_NAME_END_MARKER};
    [0x0c, CTLESC as u32, PARAM_NAME_END_MARKER as u32].contains(&byte)
        || (0x14..=0x1f).contains(&byte)
}

/// Literal-source carrier set for the #3816 dequote-entry tagging
/// (`push_tagged_source_char` / `push_tagged_source_span` and the
/// fast-path / single-quote guards that feed them): the
/// `is_assignment_carrier_byte` set EXCEPT U+001B (ESC).
///
/// ESC is owned by niubash#200, not by this tagging: a word-initial raw
/// ESC is tagged by `tag_word_initial_raw_esc` (lexer/word.rs) and a
/// mid-word raw ESC stays verbatim, because `strip_prefix` consumers
/// only ever claim a word-initial ESC. Tagging ESC here as well would
/// double-tag the word-initial one (the lib tests count exactly one
/// E000 per word) and tag the mid-word one (which must stay a raw
/// 0x1b). ESC is not in #3816's damaged set (0x11, 0x13, 0x14, 0x16,
/// 0x17, 0x18, 0x1a, 0x1c, 0x1d, 0x1f), so excluding it keeps the
/// #3816 pins green.
///
/// This predicate is ONLY for literal source bytes at dequote entry.
/// The ANSI-C decoder (`push_ansi_c_byte`) and the byte-conversion
/// paths (substitution_metadata, read_helpers, printf, mapfile) keep
/// using `is_assignment_carrier_byte` — a decoded 0x1b IS data there
/// and must still be tagged.
pub(crate) fn is_literal_source_carrier_byte(byte: u32) -> bool {
    byte != 0x1b && is_assignment_carrier_byte(byte)
}

/// Push one literal source character into transport text, owner-tagging
/// it as a raw-byte marker pair (E000 + E001+byte) when it collides with
/// an assignment carrier byte (rubash#3816).
///
/// A literal C0 byte inside a quoted (or unquoted) word is user data, but
/// it is byte-identical to one of the C0 carriers (markers.rs), so a bare
/// copy lets downstream decoders claim it as protocol: the assignment
/// boundary drops CTLESC pairs and IFS_GLUE, the walker tail restores
/// DATA_* carriers to the characters they denote, and
/// decode_to_visible_text decodes the rest — `V='<0x14>'` stored a
/// backslash, `V='<0x11>'` stored nothing. The ANSI-C decoder already
/// tags its decoded bytes this way (push_ansi_c_byte); the dequote paths
/// below are the same entry contract applied to literal source bytes
/// (the registry's user_reachable rule: the entry point producing
/// transport text MUST re-encode the byte). The output boundary restores
/// the pair to the literal byte, so the tagging is behavior-preserving
/// for bytes no consumer claims (0x15/0x19/0x1e/0x0c included) and
/// byte-exact for the ones they do.
///
/// ESC (0x1b) is deliberately NOT tagged here — see
/// `is_literal_source_carrier_byte`: niubash#200 owns ESC (word-initial
/// tagged by `tag_word_initial_raw_esc`, mid-word verbatim).
///
/// This is deliberately NOT markers::push_literal_char: that is the E400
/// escape for literal PUA-zone chars, a different protocol family with
/// its own entry rules (#735/#840) — this helper only covers the C0
/// carrier set above.
pub(crate) fn push_tagged_source_char(out: &mut String, ch: char) {
    if is_literal_source_carrier_byte(ch as u32) {
        out.push_str(&crate::executor::substitution_metadata::encode_raw_byte_marker(ch as u8));
    } else {
        out.push(ch);
    }
}

/// Span form of [`push_tagged_source_char`]: bulk-copy the span when it
/// holds no carrier byte (the hot path — the overwhelming majority of
/// spans), otherwise fall back to the per-character tagging walk so a
/// carrier byte embedded in literal text can never ride bare into
/// transport. A UTF-8 multi-byte char never triggers the slow path: its
/// bytes are all >= 0x80, outside the carrier set.
pub(crate) fn push_tagged_source_span(out: &mut String, span: &str) {
    if !span
        .bytes()
        .any(|b| is_literal_source_carrier_byte(b as u32))
    {
        out.push_str(span);
        return;
    }
    for ch in span.chars() {
        push_tagged_source_char(out, ch);
    }
}

/// Owned form of [`push_tagged_source_span`] for the producers that copy
/// SOURCE text into transport text outside the dequote walk (a pattern
/// builder's unquoted segment, the case parser's raw pattern word, the
/// glob engine's source re-encoding). They hand the expansion engine text
/// that was never dequoted, so the entry contract above applies to them
/// exactly as it does to the walk: the span comes back with every literal
/// carrier byte owner-tagged as a raw-byte marker pair, unchanged when it
/// holds none.
pub(crate) fn tag_literal_source_span(span: &str) -> String {
    let mut out = String::with_capacity(span.len());
    push_tagged_source_span(&mut out, span);
    out
}

pub(crate) fn decode_ansi_c_quoted(value: &str) -> String {
    let mut output = String::new();
    let mut chars = value.chars().peekable();
    // Buffer for consecutive raw bytes >= 0x80 emitted by octal/hex escapes.
    // GNU ansicstr (lib/sh/strtrans.c:130 `c &= 0xFF; *r++ = c;`) stores each
    // escape as a single raw byte; in a UTF-8 locale, consecutive raw bytes
    // that form a valid UTF-8 sequence are stored as those bytes and compare
    // equal to the same bytes produced by printf '\UNNNNNNNN' (u32cconv →
    // wctomb). Rubash words are Rust Strings (UTF-8), so we decode the
    // buffered bytes as UTF-8 when the sequence is interrupted or at end of
    // input: valid UTF-8 becomes Unicode scalar chars (matching
    // u32cconv_utf8_text's char path), invalid bytes become raw-byte marker
    // pairs (matching u32cconv_utf8_text's marker path for 5/6-byte forms
    // and surrogate encodings that have no Rust char form).
    let mut raw_byte_buf: Vec<u8> = Vec::new();

    while let Some(ch) = chars.next() {
        if ch != '\\' {
            flush_raw_byte_buf(&mut output, &mut raw_byte_buf);
            output.push(ch);
            continue;
        }

        match chars.next() {
            Some('a') => {
                flush_raw_byte_buf(&mut output, &mut raw_byte_buf);
                output.push('\x07');
            }
            Some('b') => {
                flush_raw_byte_buf(&mut output, &mut raw_byte_buf);
                output.push('\x08');
            }
            Some('e') | Some('E') => {
                flush_raw_byte_buf(&mut output, &mut raw_byte_buf);
                push_ansi_c_byte(&mut output, 0x1b);
            }
            Some('f') => {
                flush_raw_byte_buf(&mut output, &mut raw_byte_buf);
                push_ansi_c_byte(&mut output, 0x0c);
            }
            Some('n') => {
                flush_raw_byte_buf(&mut output, &mut raw_byte_buf);
                output.push('\n');
            }
            Some('r') => {
                flush_raw_byte_buf(&mut output, &mut raw_byte_buf);
                output.push('\r');
            }
            Some('t') => {
                flush_raw_byte_buf(&mut output, &mut raw_byte_buf);
                output.push('\t');
            }
            Some('v') => {
                flush_raw_byte_buf(&mut output, &mut raw_byte_buf);
                output.push('\x0b');
            }
            Some('\\') => {
                flush_raw_byte_buf(&mut output, &mut raw_byte_buf);
                output.push('\\');
            }
            Some('\'') => {
                flush_raw_byte_buf(&mut output, &mut raw_byte_buf);
                output.push('\'');
            }
            Some('"') => {
                flush_raw_byte_buf(&mut output, &mut raw_byte_buf);
                output.push('"');
            }
            Some('?') => {
                flush_raw_byte_buf(&mut output, &mut raw_byte_buf);
                output.push('?');
            }
            Some('x') => {
                if chars.peek().copied() == Some('{') {
                    // ksh93/bash backslash x open-brace form (lib/sh/strtrans.c): consume
                    // hex digits until a non-xdigit or close-brace, cap at 0xFF.
                    // backslash x open-brace close-brace yields NUL.
                    chars.next();
                    let mut value = String::new();
                    while let Some(next) = chars.peek().copied() {
                        if next == '}' || next.to_digit(16).is_none() {
                            break;
                        }
                        value.push(next);
                        chars.next();
                    }
                    if chars.peek().copied() == Some('}') {
                        chars.next();
                    }
                    if value.is_empty() {
                        flush_raw_byte_buf(&mut output, &mut raw_byte_buf);
                        output.push('\0');
                    } else {
                        let parsed = u32::from_str_radix(&value, 16).unwrap_or(0) & 0xFF;
                        push_or_buffer_raw_byte(&mut output, &mut raw_byte_buf, parsed);
                    }
                } else if let Some(value) = read_ansi_c_digits(&mut chars, 16, 2) {
                    push_or_buffer_raw_byte(&mut output, &mut raw_byte_buf, value & 0xFF);
                } else {
                    flush_raw_byte_buf(&mut output, &mut raw_byte_buf);
                    output.push('\\');
                    output.push('x');
                }
            }
            Some(octal @ '0'..='7') => {
                let mut value = octal.to_digit(8).unwrap_or(0);
                for _ in 0..2 {
                    let Some(next) = chars.peek().copied() else {
                        break;
                    };
                    let Some(digit) = next.to_digit(8) else {
                        break;
                    };
                    value = value * 8 + digit;
                    chars.next();
                }
                push_or_buffer_raw_byte(&mut output, &mut raw_byte_buf, value & 0xFF);
            }
            Some(c) if c.is_ascii_digit() => {
                flush_raw_byte_buf(&mut output, &mut raw_byte_buf);
                output.push('\\');
                output.push(c);
            }
            Some('u') => {
                // GNU strtrans.c ansicstr requires exactly 4 hex digits
                // for \uNNNN; a short run is literal \u followed by digits.
                flush_raw_byte_buf(&mut output, &mut raw_byte_buf);
                push_unicode_ansi_c(
                    &mut output,
                    read_ansi_c_digits_raw(&mut chars, 16, 4),
                    "\\u",
                );
            }
            Some('U') => {
                flush_raw_byte_buf(&mut output, &mut raw_byte_buf);
                push_unicode_ansi_c(
                    &mut output,
                    read_ansi_c_digits_raw(&mut chars, 16, 8),
                    "\\U",
                );
            }
            Some('c') => {
                // GNU chartypes.h TOCTRL: \c? → 0x7f (DEL), otherwise
                // TOUPPER(c) & 0x1f.  An omitted operand (end of string)
                // passes \c through literally (strtrans.c ansic_quote).
                // Posix requires $'\c\\' to do backslash escaping: if the
                // operand is `\` and the next character is also `\`,
                // consume the second backslash (strtrans.c ansicstr 203-204).
                flush_raw_byte_buf(&mut output, &mut raw_byte_buf);
                if let Some(c) = chars.next() {
                    let operand = if c == '\\' && chars.peek() == Some(&'\\') {
                        chars.next();
                        '\\'
                    } else {
                        c
                    };
                    let value = if operand == '?' {
                        0x7f
                    } else {
                        (operand.to_ascii_uppercase() as u32) & 0x1f
                    };
                    push_ansi_c_byte(&mut output, value);
                } else {
                    output.push('\\');
                    output.push('c');
                }
            }
            None => {
                flush_raw_byte_buf(&mut output, &mut raw_byte_buf);
                output.push('\\');
            }
            Some(other) => {
                flush_raw_byte_buf(&mut output, &mut raw_byte_buf);
                output.push('\\');
                output.push(other);
            }
        }
    }
    flush_raw_byte_buf(&mut output, &mut raw_byte_buf);

    // GNU Bash stores words as NUL-terminated C strings, so a NUL byte inside a
    // dollar-single-quote ANSI-C string ends the word: everything from the
    // first NUL onward is dropped (e.g. $'ab\x{}cd' becomes ab). Truncate to
    // match that semantics.
    if let Some(nul) = output.find('\0') {
        output.truncate(nul);
    }

    output
}

/// Push a raw byte from an octal/hex escape. Bytes >= 0x80 are buffered for
/// possible UTF-8 multi-byte decoding (matching GNU's byte-level storage in a
/// UTF-8 locale). Bytes < 0x80 flush the buffer first, then go through
/// `push_ansi_c_byte` directly (carrier bytes get marker pairs, others become
/// plain chars).
fn push_or_buffer_raw_byte(output: &mut String, buf: &mut Vec<u8>, byte: u32) {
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
fn flush_raw_byte_buf(output: &mut String, buf: &mut Vec<u8>) {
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

fn read_ansi_c_digits<I>(chars: &mut std::iter::Peekable<I>, radix: u32, max: usize) -> Option<u32>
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
fn read_ansi_c_digits_raw<I>(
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
fn push_unicode_ansi_c(output: &mut String, value: Option<(u32, String)>, prefix: &str) {
    match value {
        Some((codepoint, _raw)) => push_ansi_c_codepoint(output, codepoint),
        None => output.push_str(prefix),
    }
}

fn push_ansi_c_codepoint(output: &mut String, value: u32) {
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
fn push_ansi_c_byte(output: &mut String, byte: u32) {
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
