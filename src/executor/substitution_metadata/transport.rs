//! Transport-escape folding and split-protocol encoding/decoding helpers.

use super::decode::{bytes_to_shell_text, decode_raw_byte_markers_with_protocol, next_char};
use super::{
    decode_raw_byte_markers_to_byte_chars, is_carrier_byte, RAW_BYTE_MARKER_ESCAPE,
    RAW_BYTE_MARKER_FIRST, RAW_BYTE_MARKER_LAST,
};

/// Fold carrier pairs in text that has been finalized as a NAME —
/// a filename, a lookup key, or a diagnostic naming one — back to
/// the raw chars / byte chars, through the boundary decoder above;
/// text with neither transport family passes through unchanged.
/// The gate is the shared double-family gate (rubash#3038): the
/// decoder folds BOTH the E400 literal-char escape pairs
/// (rubash#3040) and the U+E000 raw-byte marker pairs — gating on
/// the E400 introducer alone left every boundary below unfolded
/// whenever a name carried only a raw-byte pair, so a stored byte
/// (e.g. 0x1C from `$(printf 'a\034b')`) reached filesystem probes,
/// cache keys, and diagnostics as its pair spelling (rubash#3104,
/// the E000-domain counterpart of the rubash#3076 census). Every
/// name-consumption boundary routes through this one gate +
/// decoder: PATH and hash lookup keys, slash-name classification
/// probes, cd/pushd operands, exec diagnostics, source resolution,
/// test operands, glob patterns, history/bind/enable file
/// operands, the comsub cd fast path, redirect operand
/// finalization, and the `$(< file)` reader — so a stored pair of
/// either family can never reach a filesystem probe, a cache key,
/// or a diagnostic verbatim.
pub(crate) fn fold_literal_char_escapes(text: &str) -> String {
    if crate::executor::markers::contains_decodable_transport(text) {
        decode_raw_byte_markers_to_byte_chars(text)
    } else {
        text.to_string()
    }
}

/// Pathname-expansion twin of [`fold_literal_char_escapes`] for the glob
/// entry (`glob::pathname_expand_word_gated`). The pattern's literal
/// segments are filename text (rubash#3076), so an E400 pair and a
/// raw-byte pair for a byte that is NOT a transport carrier fold to the
/// char exactly as there — a raw 0xE9 must stay comparable with the `é`
/// of a real directory entry. A raw-byte pair for a CARRIER byte (the
/// set of [`is_carrier_byte`]) is spelled as the matcher's byte char
/// (U+E100+byte, `markers::BYTE_CHAR_BASE`) instead of the bare char.
///
/// The glob engine reads a bare CTLESC as "quote the next character"
/// (sm_loop.c:121-138). GNU's engine never meets that byte unprotected:
/// a raw CTLESC or CTLNUL in a word gets a CTLESC in front of it at read
/// time (parse.y:5695-5700 got_character), and shell_glob_filename hands
/// glob `\` + byte via quote_string_for_globbing (pathexp.c:449, 271-274)
/// — a literal no filename can contain. Folding the pair to the bare char
/// handed rubash's engine the unprotected byte and it quoted the character
/// after it: `[[:al<0x11>pha:]]` matched `x` once the class-name dequote
/// honored that quoting (rubash#2666). The byte char is one data unit the
/// engine compares against the name and never takes for quoting; no
/// Windows filename can contain a C0 byte, so the unit matches nothing,
/// the GNU outcome.
pub(crate) fn fold_glob_pattern_transport(text: &str) -> String {
    if !crate::executor::markers::contains_decodable_transport(text) {
        return text.to_string();
    }
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == crate::executor::markers::LITERAL_CHAR_ESCAPE {
            // E400 + c is the literal-char escape: emit c verbatim.
            match chars.next() {
                Some(next) => output.push(next),
                None => output.push(ch),
            }
            continue;
        }
        if ch as u32 != RAW_BYTE_MARKER_ESCAPE {
            output.push(ch);
            continue;
        }
        match chars.peek().copied() {
            Some(next) if next as u32 == RAW_BYTE_MARKER_ESCAPE => {
                // E000 E000 is an escaped literal U+E000 in user data.
                chars.next();
                output.push(ch);
            }
            Some(next)
                if (RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST).contains(&(next as u32)) =>
            {
                chars.next();
                let byte = next as u32 - RAW_BYTE_MARKER_FIRST;
                if is_carrier_byte(byte) {
                    // One data unit for the engine, never a quoting byte.
                    output.push(
                        char::from_u32(crate::executor::markers::BYTE_CHAR_BASE + byte)
                            .unwrap_or(ch),
                    );
                } else if let Some(decoded) = char::from_u32(byte) {
                    output.push(decoded);
                }
            }
            // E000 + <non-payload char> is user data, not a marker.
            Some(_) => output.push(ch),
            None => output.push(ch),
        }
    }
    output
}

/// Convert a name finalized by [`fold_literal_char_escapes`] to the
/// filesystem byte spelling: byte chars (U+0000..=U+00FF) emit their
/// single byte; every other char emits its UTF-8 encoding. GNU passes
/// the name bytes verbatim to open(2) (redir.c:298 redirection_expand
/// returns the string do_redirection_internal opens; findcmd.c:623
/// walks PATH with the name bytes), so a folded U+009C must reach the
/// disk as 0x9C, not re-encoded as UTF-8 C2 9C (rubash#3104 p23).
///
/// Callers must only route names that went through folding here: a
/// genuine Latin-1 char (e.g. U+00E9 `é`) in a folded name is
/// indistinguishable from the byte char for 0xE9 and would emit the
/// single byte. Names that never carried transport skip the fold
/// entirely, so a pure-UTF-8 name never reaches this conversion
/// (guarded by the transport flag at each call site).
#[cfg(unix)]
pub(crate) fn folded_name_to_path_bytes(text: &str) -> Vec<u8> {
    let mut output = Vec::with_capacity(text.len());
    for ch in text.chars() {
        let cp = ch as u32;
        if cp <= 0xFF {
            output.push(cp as u8);
        } else {
            let mut buf = [0; 4];
            output.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
        }
    }
    output
}

/// Byte-spelling twin of [`decode_raw_byte_markers_to_byte_chars`]:
/// the same pair walk over a name that still carries its transport
/// pairs, but emitting the filesystem bytes directly — a raw-byte
/// marker pair emits its single byte, an E400 literal-char pair emits
/// the escaped char's UTF-8 encoding, and every other char emits its
/// own UTF-8 encoding. Folding first and converting afterwards (the
/// [`folded_name_to_path_bytes`] route) cannot tell a folded byte
/// char from a genuine char of the same code point, so a name mixing
/// both — genuine `é` beside a raw byte 0x9C (rubash#3218) — misspells
/// the genuine char as the single byte 0xE9; computing the spelling
/// while the pairs are still present keeps each char's provenance.
/// Callers pass the word-position-decoded text — the same input
/// [`fold_literal_char_escapes`] receives at the filename boundary.
pub(crate) fn transport_name_spelling_bytes(text: &str) -> Vec<u8> {
    if !crate::executor::markers::contains_decodable_transport(text) {
        return text.as_bytes().to_vec();
    }
    let mut output = Vec::with_capacity(text.len());
    let mut buf = [0; 4];
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == crate::executor::markers::LITERAL_CHAR_ESCAPE {
            // E400 + c is the literal-char escape: c is genuine data.
            match chars.next() {
                Some(next) => output.extend_from_slice(next.encode_utf8(&mut buf).as_bytes()),
                None => output.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes()),
            }
            continue;
        }
        if ch as u32 != RAW_BYTE_MARKER_ESCAPE {
            output.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            continue;
        }
        match chars.peek().copied() {
            Some(next) if next as u32 == RAW_BYTE_MARKER_ESCAPE => {
                // E000 E000 is an escaped literal U+E000 in user data.
                chars.next();
                output.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            }
            Some(next)
                if (RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST).contains(&(next as u32)) =>
            {
                chars.next();
                output.push((next as u32 - RAW_BYTE_MARKER_FIRST) as u8);
            }
            // E000 + <non-payload char> is user data, not a marker: a
            // literal U+E000 that reached the boundary unescaped
            // (rubash#1060). Emit it and leave `next` for the loop.
            Some(_) => output.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes()),
            None => output.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes()),
        }
    }
    output
}

/// Decode marker characters embedded in an otherwise byte-oriented output.
///
/// Echo can receive shell text from a read record, but it also emits raw
/// bytes for -e octal and hexadecimal escapes. Decode the reserved UTF-8
/// encoding in-place so those already-raw bytes remain untouched.
pub(crate) fn decode_raw_byte_markers(bytes: &[u8]) -> Vec<u8> {
    // Fast path (rubash#4350): every transformation below triggers
    // only on the U+E000 raw-byte escape or the U+E400 literal-char
    // escape, whose UTF-8 encodings both begin with byte 0xEE -- and
    // 0xEE occurs in UTF-8 only as a lead byte, so a value with no
    // 0xEE byte anywhere contains neither escape and decodes to
    // itself. (A stray non-UTF-8 0xEE still takes the slow path and
    // is copied verbatim there, exactly as before.)
    if !bytes.contains(&0xEE) {
        return bytes.to_vec();
    }
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        let Some((ch, char_len)) = next_char(bytes, index) else {
            output.push(bytes[index]);
            index += 1;
            continue;
        };
        if ch == crate::executor::markers::LITERAL_CHAR_ESCAPE {
            // E400 + c is the literal-char escape: emit c verbatim.
            match next_char(bytes, index + char_len) {
                Some((_, next_len)) => {
                    output.extend_from_slice(&bytes[index + char_len..index + char_len + next_len]);
                    index += char_len + next_len;
                }
                None => {
                    output.extend_from_slice(&bytes[index..index + char_len]);
                    index += char_len;
                }
            }
            continue;
        }
        if ch as u32 != RAW_BYTE_MARKER_ESCAPE {
            output.extend_from_slice(&bytes[index..index + char_len]);
            index += char_len;
            continue;
        }
        match next_char(bytes, index + char_len) {
            Some((next_ch, next_len)) if next_ch as u32 == RAW_BYTE_MARKER_ESCAPE => {
                output.extend_from_slice(&bytes[index..index + char_len]);
                index += char_len + next_len;
            }
            Some((next_ch, next_len))
                if (RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST).contains(&(next_ch as u32)) =>
            {
                output.push((next_ch as u32 - RAW_BYTE_MARKER_FIRST) as u8);
                index += char_len + next_len;
            }
            // E000 + <non-payload char> is user data, not a marker: a
            // literal U+E000 that reached the boundary unescaped (rubash
            // #1060). Emit the E000 bytes; the next char decodes on its own.
            Some(_) => {
                output.extend_from_slice(&bytes[index..index + char_len]);
                index += char_len;
            }
            _ => {
                output.extend_from_slice(&bytes[index..index + char_len]);
                index += char_len;
            }
        }
    }
    output
}

/// Convert an internal shell env value (which may contain U+E000 raw-byte
/// marker pairs and U+E400 literal-char escapes) into an `OsString` for
/// `std::process::Command::env`.
///
/// On Unix (`#[cfg(unix)]`), `OsString::from_vec` preserves every decoded byte
/// (`0x80..=0xFF`, e.g. `0xFF`) verbatim in `execve`'s `envp` without
/// widening to UTF-8 `U+00FF` (`0xC3 0xBF`). On Windows (`#[cfg(not(unix))]`),
/// `CreateProcessW` requires UTF-16 `OsString`, so raw bytes map to byte chars
/// (`U+0080..=U+00FF`).
pub(crate) fn env_value_to_os_string(value: &str) -> std::ffi::OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec(decode_raw_byte_markers(value.as_bytes()))
    }
    #[cfg(not(unix))]
    {
        std::ffi::OsString::from(decode_raw_byte_markers_to_byte_chars(value))
    }
}

/// Build the `NAME=VALUE` byte vector for a Unix `execve` `envp` entry,
/// decoding raw-byte marker pairs into verbatim bytes (rubash#3965).
#[cfg(unix)]
pub(crate) fn env_entry_c_bytes(name: &str, value: &str) -> Vec<u8> {
    let decoded = decode_raw_byte_markers(value.as_bytes());
    let mut bytes = Vec::with_capacity(name.len() + 1 + decoded.len());
    bytes.extend_from_slice(name.as_bytes());
    bytes.push(b'=');
    bytes.extend_from_slice(&decoded);
    bytes
}

/// Provenance of a decoded byte in field-splitting transport text.
///
/// A bare C0 carrier in transport (`0x1c` IFS_GLUE or another carrier byte such
/// as `0x11` CTLESC) is live protocol and must stay distinct from user payload
/// bytes of the same numeric value (which arrive pair-encoded via `E000+E0xx` or
/// `E400+c`):
/// - `Data`: user payload byte; re-encoded through [`bytes_to_shell_text`] so
///   data bytes in the carrier range are pair-tagged again.
/// - `Glue`: bare `IFS_GLUE` (`0x1c`); consumed by the field splitter to protect
///   the following byte.
/// - `BareCarrier`: any other bare carrier byte (e.g. `CTLESC` `0x11` from
///   quoted glob protection); never treated as an IFS delimiter and emitted bare
///   on re-encoding so downstream glob/dequote passes still see live protocol
///   (rubash#3004, rubash#4276).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SplitByteOrigin {
    Data,
    Glue,
    BareCarrier,
    QuotedNull,
}

/// Decode transport text for byte-domain field splitting with per-byte protocol
/// provenance ([`SplitByteOrigin`]), handling both raw-byte-marker / `E400`
/// strings and plain transport strings.
pub(crate) fn decode_split_value_with_protocol(value: &str) -> (Vec<u8>, Vec<SplitByteOrigin>) {
    if crate::executor::markers::contains_decodable_transport(value)
        || crate::executor::markers::contains_bare_sentinel(
            value,
            crate::executor::markers::QUOTED_NULL_MARKER,
        )
    {
        return decode_raw_byte_markers_with_protocol(value.as_bytes());
    }
    let bytes = value.as_bytes();
    let origins = bytes
        .iter()
        .map(|&byte| {
            if byte == crate::executor::markers::IFS_GLUE as u8 {
                SplitByteOrigin::Glue
            } else if byte < 0x80 && is_carrier_byte(u32::from(byte)) {
                SplitByteOrigin::BareCarrier
            } else {
                SplitByteOrigin::Data
            }
        })
        .collect();
    (bytes.to_vec(), origins)
}

/// Re-encode a split byte field back to transport text preserving protocol
/// provenance: `Data` runs pass through [`bytes_to_shell_text`] (pair-tagging
/// payload carrier bytes), while `BareCarrier` bytes (such as live `CTLESC`)
/// are emitted bare so downstream glob/dequote consumers recognize them.
pub(crate) fn encode_split_field_with_protocol(
    bytes: &[u8],
    origins: &[SplitByteOrigin],
) -> String {
    let mut output = String::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if origins[index] == SplitByteOrigin::BareCarrier {
            output.push(char::from(bytes[index]));
            index += 1;
            continue;
        }
        if origins[index] == SplitByteOrigin::QuotedNull {
            output.push(crate::executor::markers::QUOTED_NULL_MARKER);
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len()
            && !matches!(
                origins[index],
                SplitByteOrigin::BareCarrier | SplitByteOrigin::QuotedNull
            )
        {
            index += 1;
        }
        output.push_str(&bytes_to_shell_text(&bytes[start..index]));
    }
    output
}
