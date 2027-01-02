#[path = "ansi_encode.rs"]
mod ansi_encode;

use ansi_encode::{
    flush_raw_byte_buf, push_ansi_c_byte, push_or_buffer_raw_byte, push_unicode_ansi_c,
    read_ansi_c_digits, read_ansi_c_digits_raw,
};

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

fn decode_ansi_c_simple_fast(value: &str) -> Option<String> {
    let mut output = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(pos) = rest.as_bytes().iter().position(|&b| b == b'\\' || b == 0) {
        if rest.as_bytes()[pos] == 0 {
            return None;
        }
        output.push_str(&rest[..pos]);
        let after = rest.as_bytes().get(pos + 1).copied()?;
        let decoded = match after {
            b'a' => '\x07',
            b'b' => '\x08',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'v' => '\x0b',
            b'\\' => '\\',
            b'\'' => '\'',
            b'"' => '"',
            b'?' => '?',
            _ => return None,
        };
        output.push(decoded);
        rest = &rest[pos + 2..];
    }
    output.push_str(rest);
    Some(output)
}

pub(crate) fn decode_ansi_c_quoted(value: &str) -> String {
    if !value.as_bytes().contains(&b'\\') {
        return match value.as_bytes().iter().position(|&b| b == 0) {
            Some(nul) => value[..nul].to_string(),
            None => value.to_string(),
        };
    }
    if let Some(decoded) = decode_ansi_c_simple_fast(value) {
        return decoded;
    }
    let mut output = String::with_capacity(value.len());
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
