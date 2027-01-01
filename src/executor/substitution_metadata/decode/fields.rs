use super::super::*;
use super::bytes_to_shell_text;

#[allow(dead_code)]
pub(in crate::executor) fn split_expanded_fragments(
    fragments: &[ExpandedFragment],
    ifs: Option<&str>,
    policy: SubstitutionSplitPolicy,
) -> Vec<String> {
    // Field text accumulates as raw bytes and materializes through
    // bytes_to_shell_text at each boundary: fragment bytes are payload data
    // (substitution output may hold non-UTF-8 bytes), so widening each byte
    // with `byte as char` would Latin-1-encode multibyte literal text into
    // mojibake (niubash#92: "中文$(echo h)"$(echo x) printed ä¸­æ–‡hx).
    // Source-text fragments additionally record the byte positions of their
    // live CTLESC markers so materialization keeps them as marker chars
    // instead of owner-tagging them as payload data (rubash#187).
    let mut fields = Vec::new();
    let any_unquoted = fragments.iter().any(|fragment| !fragment.quoted);
    if policy == SubstitutionSplitPolicy::NoSplit {
        let mut bytes = Vec::new();
        let mut marker_positions = Vec::new();
        for fragment in fragments {
            if any_unquoted && fragment.quoted && !fragment.ctlesc_markers {
                for &byte in &fragment.bytes {
                    if is_glob_protect_byte(byte) {
                        marker_positions.push(bytes.len());
                        bytes.push(CTLESC_MARKER_BYTE);
                    }
                    bytes.push(byte);
                }
            } else {
                record_source_carrier_markers(fragment, bytes.len(), &mut marker_positions);
                bytes.extend(fragment.bytes.iter().copied());
            }
        }
        return vec![materialize_field_text(&bytes, &marker_positions)];
    }
    let ifs = ifs.unwrap_or(" \t\n");
    let whitespace: Vec<u8> = ifs
        .bytes()
        .filter(|byte| byte.is_ascii_whitespace())
        .collect();
    let non_whitespace: Vec<u8> = ifs
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    let mut current: Vec<u8> = Vec::new();
    let mut current_markers: Vec<usize> = Vec::new();
    let mut saw_unquoted = false;
    let mut pending_non_whitespace = false;
    for fragment in fragments {
        record_source_carrier_markers(fragment, current.len(), &mut current_markers);
        for byte in &fragment.bytes {
            let is_ifs = ifs.as_bytes().contains(byte);
            if fragment.splittable && !fragment.quoted && is_ifs {
                saw_unquoted = true;
                if non_whitespace.contains(byte) || !current.is_empty() {
                    let taken = std::mem::take(&mut current);
                    let taken_markers = std::mem::take(&mut current_markers);
                    fields.push(materialize_field_text(&taken, &taken_markers));
                    pending_non_whitespace = non_whitespace.contains(byte);
                }
                continue;
            }
            // IFS whitespace inside non-splittable (literal) fragments is
            // data, not a delimiter: only real expansion output is subject
            // to field splitting, so quoted literal text like "a b" must
            // keep its space (niubash#92 fragment path).
            if fragment.splittable && !fragment.quoted && whitespace.contains(byte) {
                continue;
            }
            if pending_non_whitespace && current.is_empty() {
                pending_non_whitespace = false;
            }
            if any_unquoted
                && fragment.quoted
                && !fragment.ctlesc_markers
                && is_glob_protect_byte(*byte)
            {
                current_markers.push(current.len());
                current.push(CTLESC_MARKER_BYTE);
            }
            current.push(*byte);
        }
    }
    if !current.is_empty() || !saw_unquoted {
        fields.push(materialize_field_text(&current, &current_markers));
    }
    fields
}

/// The byte a live CTLESC marker occupies inside source-text fragments.
pub(in crate::executor::substitution_metadata) const CTLESC_MARKER_BYTE: u8 =
    crate::executor::markers::CTLESC as u8;

/// Bytes in a quoted capture fragment that require CTLESC protection when
/// spliced alongside unquoted fragments (pathname expansion may run on the
/// assembled word; rubash#5586).
fn is_glob_protect_byte(byte: u8) -> bool {
    matches!(
        byte,
        b'*' | b'?' | b'[' | b']' | b'-' | b'@' | b'+' | b'!' | b'\\'
    )
}

/// Record the absolute positions of every live carrier-family byte of a
/// SOURCE-TEXT fragment appended at `base_len`.
///
/// rubash#354: GNU keeps a character that was quoted in the source word
/// (parse.y:5694-5706 got_escaped_character) riding through expansion with
/// its CTLESC protection (subst.c:11639-11673) and strips the protection
/// only at argv materialization (subst.c:4807 dequote_string), where the
/// character becomes literal data. Rubash's source-text carriers
/// (DATA_DQUOTE for `\"`, DATA_SQUOTE, DATA_BACKSLASH, ...) are the same
/// in-band port: they must reach the argv materializer
/// (materialize_expanded_command_word -> decode_word_position_carriers) as
/// LIVE carrier chars, not be owner-tagged as payload data. Owner-tagging
/// them here turned the marker pair into raw output bytes at the final
/// decode (`echo "\"$(echo x)\""` printed 0x18 0x78 0x18).
///
/// Capture fragments keep the payload owner-tagging (ctlesc_markers ==
/// false): a 0x18 byte that came OUT of a command substitution is data and
/// must reach the output boundary as that byte.
pub(in crate::executor::substitution_metadata) fn record_source_carrier_markers(
    fragment: &ExpandedFragment,
    base_len: usize,
    marker_positions: &mut Vec<usize>,
) {
    if !fragment.ctlesc_markers {
        return;
    }
    for (offset, byte) in fragment.bytes.iter().enumerate() {
        if is_carrier_byte(*byte as u32) {
            marker_positions.push(base_len + offset);
        }
    }
}

/// Materialize one accumulated field: bytes that are payload data go through
/// the bytes_to_shell_text owner-tagging, while bytes at `marker_positions`
/// (ascending) stay live carrier marker chars — the globber consumes them as
/// per-character quoting (glob.c udequote_pathname, 429-448) and argv
/// materialization strips them (dequote_string, subst.c:4807). This is the
/// rubash port of GNU keeping CTLESC-protected characters in the expansion
/// result until after pathname expansion (subst.c:11639-11673). A position
/// may hold any carrier-family byte (CTLESC, DATA_DQUOTE, DATA_BACKSLASH,
/// ... — rubash#354's source-text provenance set), and the original byte is
/// what stays live; every carrier byte is ASCII, so the `as char` widening
/// is exact.
pub(in crate::executor::substitution_metadata) fn materialize_field_text(
    bytes: &[u8],
    marker_positions: &[usize],
) -> String {
    if marker_positions.is_empty() {
        return bytes_to_shell_text(bytes);
    }
    let mut output = String::with_capacity(bytes.len());
    let mut run_start = 0usize;
    for &position in marker_positions {
        if position > run_start {
            output.push_str(&bytes_to_shell_text(&bytes[run_start..position]));
        }
        // Marker bytes are in-band PUA sentinels (ASCII-range carriers on
        // the wire), never UTF-8 continuation bytes — From<u8> states that
        // invariant instead of an unreviewed widening cast.
        output.push(char::from(bytes[position]));
        run_start = position + 1;
    }
    if run_start < bytes.len() {
        output.push_str(&bytes_to_shell_text(&bytes[run_start..]));
    }
    output
}
