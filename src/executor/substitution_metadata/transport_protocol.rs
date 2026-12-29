//! Byte-domain transport decoding, env conversion, and split-protocol helpers.

use super::super::decode::{bytes_to_shell_text, decode_raw_byte_markers_with_protocol, next_char};
#[cfg(not(unix))]
use super::super::decode_raw_byte_markers_to_byte_chars;
use super::super::{
    is_carrier_byte, RAW_BYTE_MARKER_ESCAPE, RAW_BYTE_MARKER_FIRST, RAW_BYTE_MARKER_LAST,
};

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
