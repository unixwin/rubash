//! Split-protocol provenance encoding and decoding helpers.

use super::super::decode::{bytes_to_shell_text, decode_raw_byte_markers_with_protocol};
use super::super::is_carrier_byte;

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
