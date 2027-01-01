//! Delimiter decoding and byte/character matching helpers for `read`.

use super::*;

/// GNU read.def takes `-d` as the first *byte* of the option word
/// (`delim = (unsigned char)*optarg`). Decode raw-byte markers so
/// `$'\200'` yields byte 0x80; `char::from` keeps `delimiter as u8`
/// byte-compare sites working unchanged.
pub(in crate::executor) fn read_delimiter_char(word: &str) -> char {
    let bytes = substitution_metadata::shell_text_to_raw_bytes(word);
    // Perf (read dossier H5): an empty word (`-d ''`) or an ASCII first
    // byte is the same delimiter in every locale — the multibyte branch
    // below decodes it to the very same char — so the locale lookup
    // (several environment reads per call, once per `read` command) is
    // skipped for it.
    match bytes.first() {
        None => return '\0',
        Some(&first) if first < 0x80 => return char::from(first),
        Some(_) => {}
    }
    // GNU builtins/read.def: the -d delimiter is the first CHARACTER of
    // the argument (read_builtin decodes it with the locale's multibyte
    // rules, and zread compares decoded characters via read_mbchar). In a
    // multibyte locale `-d é` is the character é, not its first byte 0xC3:
    // taking byte 0 made the delimiter U+00C3, which neither the literal
    // text nor the marker-pair needle in the buffered FUNCTION_STDIN
    // mirror ever matches — a builtin producer's `read -d é` read to EOF
    // (rubash#1062). Single-byte locales (and words that are not valid
    // UTF-8, e.g. -d $'\xff') keep the first-byte rule.
    if crate::locale::is_multi_byte() {
        if let Ok(text) = std::str::from_utf8(&bytes) {
            if let Some(ch) = text.chars().next() {
                return ch;
            }
        }
    }
    bytes.first().copied().map(char::from).unwrap_or('\0')
}

/// The delimiter needle inside buffered shell text: raw bytes live in text
/// as marker pairs, so a >=0x80 delimiter matches its encoded pair. Carrier
/// bytes (0x0c, 0x11, 0x13, 0x14..=0x1f) are stored the same way once the
/// record has been normalized by `tag_read_carrier_text`, so `-d $'\x1b'`
/// matches the tagged record too.
pub(in crate::executor) fn read_delimiter_needle(delimiter: char) -> String {
    let code = delimiter as u32;
    if code >= 0x80 || crate::lexer::ansi::is_assignment_carrier_byte(code) {
        // The needle must be the marker form of the delimiter's bytes AS
        // THEY APPEAR IN THE STREAM: a multibyte delimiter travels as its
        // UTF-8 byte sequence, not as its codepoint truncated to one byte
        // (the old `[code as u8]` form made `read -d é` over a pipe never
        // register the delimiter, so the read reported EOF failure even
        // though the value was split correctly — rubash#1062).
        let mut buf = [0u8; 4];
        substitution_metadata::bytes_to_shell_text(delimiter.encode_utf8(&mut buf).as_bytes())
    } else {
        delimiter.to_string()
    }
}

/// The single-byte marker form of a byte-locale delimiter: a delimiter
/// char in U+0080..=U+00FF stands for ONE raw stream byte (GNU
/// builtins/read.def:385 takes the first byte of the `-d` word), and
/// that byte travels in shell text as the single marker pair
/// `bytes_to_shell_text(&[byte])` — not as the marker pairs of the
/// char's UTF-8 encoding (the `read_delimiter_needle` form). A
/// text-domain scan that never tests this form never sees the
/// delimiter: the read runs to EOF and the record is lost
/// (rubash#2662).
///
/// rubash#3943: the byte is the `-d` WORD's first raw byte whenever the
/// caller holds it — a widened byte word and a typed Latin-1 char widen
/// to the same char, but GNU compares the word's byte (`-d é` keys on
/// 0xC3, `-d $'\xe9'` keys on 0xE9), never the char's codepoint.
/// Without the word the codepoint byte stays the derivation (byte-locale
/// delimiters, serves that never see the option word).
pub(in crate::executor) fn read_delimiter_single_form(
    delimiter: char,
    word_first_byte: Option<u8>,
) -> Option<String> {
    let code = delimiter as u32;
    if !(0x80..=0xFF).contains(&code) {
        return None;
    }
    let byte = word_first_byte.unwrap_or(code as u8);
    Some(substitution_metadata::bytes_to_shell_text(&[byte]))
}

/// Byte length of the delimiter form matching at the START of `text`:
/// the needle (tagged / multibyte transport form), the single-byte
/// form, or the literal char. The forms are mutually exclusive at any
/// one position (their first units differ), so the check order only
/// preserves the needle priority the split chains historically gave
/// it; callers precompute `needle` and `single` once per scan.
pub(in crate::executor) fn read_delimiter_match_len(
    text: &str,
    needle: &str,
    single: Option<&str>,
    delimiter: char,
) -> Option<usize> {
    if text.starts_with(needle) {
        return Some(needle.len());
    }
    if let Some(form) = single {
        if text.starts_with(form) {
            return Some(form.len());
        }
    }
    text.starts_with(delimiter).then(|| delimiter.len_utf8())
}

/// The stream byte a `read` record scan terminates on. GNU
/// builtins/read.def:385 takes the FIRST BYTE of the `-d` word and
/// read.def:834 compares it against raw stream bytes, in every locale.
/// In a byte locale `read_delimiter_char` already widened that byte to
/// U+0000..=U+00FF, so the byte is the char itself; in a multibyte
/// locale the delimiter is a character (rubash#1062) and the operative
/// byte is the first byte of its UTF-8 encoding — the byte read_mbchar
/// consumption keys on. (A byte-derived word that is not valid UTF-8,
/// e.g. `-d $'\351'` inside a multibyte locale, is indistinguishable
/// from the same widened char at this layer; the whole
/// read_delimiter_char contract carries that conflation.)
///
/// rubash#3944: the conflation is resolved by
/// [`read_delimiter_first_byte`] — callers holding the `-d` word pass
/// its byte directly and this derivation stays only for serves that
/// never see the option word.
pub(in crate::executor) fn delimiter_stream_byte(delimiter: char, multi_byte: bool) -> u8 {
    if multi_byte {
        let mut buf = [0u8; 4];
        delimiter.encode_utf8(&mut buf).as_bytes()[0]
    } else {
        delimiter as u8
    }
}

/// rubash#3944: the `-d` option word's FIRST RAW BYTE — GNU
/// builtins/read.def:385 `delim = (unsigned char)*list_optarg`, the
/// byte the record scan compares stream unit-start bytes against
/// (read.def:834), in every locale. The widened delimiter char loses
/// this for a lone-byte word (`-d $'\377'` widens to U+00FF whose
/// UTF-8 encoding starts with 0xC3); the raw word carries it.
pub(in crate::executor) fn read_delimiter_first_byte(word: &str) -> u8 {
    substitution_metadata::shell_text_to_raw_bytes(word)
        .first()
        .copied()
        .unwrap_or(0)
}
