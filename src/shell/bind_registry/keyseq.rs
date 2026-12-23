//! Key-sequence byte translation, canonicalization, and keymap-name helpers.

/// Byte identity of a written key sequence: the translated byte
/// sequence (rl_translate_keyseq, lib/readline/bind.c:516). GNU's
/// registry is keyed on bytes, not spellings — rl_generic_bind
/// (bind.c:383) translates before walking slots and
/// unbind_keyseq (builtins/bind.def:391) translates first too —
/// so "\C-u", "\C-U" and a raw 0x15 byte are one slot
/// (rubash#2606). Every identity comparison in this registry
/// (replace, removal, tombstone, slot match) goes through this
/// one function. The stored keyseq keeps the written form
/// verbatim: the tier-A bind view contract pins exactly that
/// split (niubash#863 GAP-3 — the view's keyseq field is the
/// written form, its bytes field this translation).
///
/// The translation runs on the DECODED byte string, never on the
/// transport text: a raw byte that reaches the builtin through
/// $'...' quoting rides the raw-byte marker pair protocol
/// (RAW_BYTE_MARKER_*, src/executor/markers.rs), so the written
/// form is first folded back to the bytes the script produced by
/// the protocol's one byte-domain decoder
/// ([`crate::executor::substitution_metadata::decode_raw_byte_markers`])
/// and the escape walk then runs on those bytes
/// ([`translate_keyseq_bytes`]). GNU's translator sees nothing
/// but bytes: a pair-carried 0x15 is byte 0x15, not the pair's
/// UTF-8 — comparing the pair's UTF-8 instead was the blind-
/// consumer shape that left the raw-byte spelling family in its
/// own slots (captain review of PR #3237). This is also the one
/// byte derivation the tier-A bind view's capture
/// (`BindView::capture`) reads for its `bytes` fields: registry
/// identity and view bytes are the same function, so the API
/// face can never leak the carrier pair's UTF-8 as a binding's
/// bytes while the registry itself slots the entry by the
/// folded byte (PR #3237 continuation).
pub(crate) fn keyseq_identity(written: &str) -> Vec<u8> {
    let folded =
        crate::executor::substitution_metadata::decode_raw_byte_markers(written.as_bytes());
    translate_keyseq_bytes(&folded)
}

/// rl_translate_keyseq (lib/readline/bind.c:516) over an already
/// decoded byte string: the same escape walk as
/// [`crate::builtins::bind::keyseq_bytes`], but on bytes, because
/// GNU's translator consumes the byte string the script's quoting
/// produced — a raw byte that happens to be 0x5C enters the walk
/// as an escape introducer exactly like a written backslash, and
/// a byte >= 0x80 stands as itself rather than as a UTF-8 lead
/// byte. Kept arm-for-arm parallel to `keyseq_bytes`; the two
/// agree on every input that carries no marker pairs.
fn translate_keyseq_bytes(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    // The base byte of a \C- or \M- argument: one byte, or an
    // escape pair when the base is itself backslash/quote (\C-\\).
    let read_base = |bytes: &[u8], i: &mut usize| -> u32 {
        match bytes.get(*i) {
            Some(b'\\') => {
                let base: u8 = match bytes.get(*i + 1) {
                    Some(b'\\') => 0x5c,
                    Some(b'"') => 0x22,
                    _ => 0x5c,
                };
                *i += 2;
                u32::from(base)
            }
            Some(&c) => {
                *i += 1;
                u32::from(c)
            }
            None => 0,
        }
    };
    while i < bytes.len() {
        let c = bytes[i];
        if c != b'\\' {
            out.push(c);
            i += 1;
            continue;
        }
        match bytes.get(i + 1) {
            Some(b'C') if bytes.get(i + 2) == Some(&b'-') => {
                i += 3;
                let base = read_base(bytes, &mut i);
                out.push(if base == u32::from(b'?') {
                    0x7f
                } else {
                    (base & 0x1f) as u8
                });
            }
            Some(b'M') if bytes.get(i + 2) == Some(&b'-') => {
                i += 3;
                let base = read_base(bytes, &mut i);
                out.push(0x1b);
                out.push(base as u8);
            }
            Some(b'e') => {
                out.push(0x1b);
                i += 2;
            }
            Some(b'd') => {
                out.push(0x7f);
                i += 2;
            }
            Some(b'\\') => {
                out.push(0x5c);
                i += 2;
            }
            Some(b'a') => {
                out.push(0x07);
                i += 2;
            }
            Some(b'b') => {
                out.push(0x08);
                i += 2;
            }
            Some(b'f') => {
                out.push(0x0c);
                i += 2;
            }
            Some(b'n') => {
                out.push(0x0a);
                i += 2;
            }
            Some(b'r') => {
                out.push(0x0d);
                i += 2;
            }
            Some(b't') => {
                out.push(0x09);
                i += 2;
            }
            Some(b'v') => {
                out.push(0x0b);
                i += 2;
            }
            Some(b'x') => {
                let hex = &bytes[(i + 2).min(bytes.len())..(i + 4).min(bytes.len())];
                let value = std::str::from_utf8(hex)
                    .ok()
                    .filter(|text| !text.is_empty())
                    .and_then(|text| u8::from_str_radix(text, 16).ok());
                match value {
                    Some(byte) => {
                        out.push(byte);
                        i += 2 + hex.len();
                    }
                    None => {
                        out.push(b'x');
                        i += 2;
                    }
                }
            }
            Some(&d) if d.is_ascii_digit() => {
                let digits = &bytes[i + 1..]
                    .iter()
                    .take(3)
                    .take_while(|d| d.is_ascii_digit())
                    .copied()
                    .collect::<Vec<u8>>();
                let value = std::str::from_utf8(digits)
                    .ok()
                    .and_then(|text| u32::from_str_radix(text, 8).ok());
                match value {
                    Some(value) => {
                        out.push(value as u8);
                        i += 1 + digits.len();
                    }
                    None => {
                        out.push(d);
                        i += 2;
                    }
                }
            }
            Some(&other) => {
                out.push(other);
                i += 2;
            }
            None => {
                out.push(0x5c);
                i += 1;
            }
        }
    }
    out
}

/// The canonical written form of a key sequence: translate the
/// spelling to its byte identity ([`keyseq_identity`]) and render
/// the bytes back the way readline's dumpers do — per byte
/// through _rl_get_keyname (bind.c:2580): ESC renders `\e`, a
/// control byte or RUBOUT renders `\C-x` (lowercase, `?` for
/// RUBOUT), a byte in 128..=159 renders as `\2oo` and one in
/// 160..=255 as `\ooo` (the dumper's octal forms), `\\` and `\"`
/// take a backslash, and every other byte stands as its own
/// character. Presentation only: `bind -X`'s snapshot renders
/// entries through it (storage keeps the written form, see
/// [`keyseq_identity`]); two spellings are the same key sequence
/// exactly when their canonical forms are equal, because both
/// are functions of the one byte identity.
pub(crate) fn canonical_keyseq(written: &str) -> String {
    let mut out = String::new();
    for byte in keyseq_identity(written) {
        match byte {
            0x1b => out.push_str("\\e"),
            0x7f => out.push_str("\\C-?"),
            0x00..=0x1f => {
                out.push_str("\\C-");
                // _rl_get_keyname: the letter is _rl_to_lower of
                // UNCTRL(c) — the byte XOR 0x40 — and a letter that
                // is itself a backslash or a quote takes the
                // dumper's backslash prefix like any other byte
                // (byte 0x1c therefore renders "\C-\\").
                let letter = char::from(byte ^ 0x40).to_ascii_lowercase();
                if letter == '\\' || letter == '"' {
                    out.push('\\');
                }
                out.push(letter);
            }
            0x80..=0x9f => {
                // _rl_get_keyname's 128..=159 arm: "\2" followed by
                // the two low octal digits of (byte - 128).
                out.push_str("\\2");
                out.push(char::from(b'0' + (byte - 128) / 8));
                out.push(char::from(b'0' + (byte % 8)));
            }
            0xa0..=0xff => {
                // _rl_get_keyname's >= 160 arm: a three-digit octal
                // escape of the byte itself.
                out.push('\\');
                out.push(char::from(b'0' + ((byte >> 6) & 7)));
                out.push(char::from(b'0' + ((byte >> 3) & 7)));
                out.push(char::from(b'0' + (byte & 7)));
            }
            b'\\' => out.push_str("\\\\"),
            b'"' => out.push_str("\\\""),
            byte => out.push(char::from(byte)),
        }
    }
    out
}

/// The five keymaps with default tables, as selectors for
/// [`crate::builtins::bind::default_bindings_for_keymap`]. The first
/// names the emacs-standard table explicitly (it used to be `None`,
/// back when `None` resolved to emacs-standard unconditionally;
/// since rubash#2386 `None` resolves to the CURRENT keymap, the
/// all-keymaps unbind sweeps must name this table to record their
/// tombstones against the map they actually checked).
#[cfg(test)]
pub(super) const KEYMAP_TABLE_SELECTORS: [Option<&str>; 5] = [
    Some("emacs-standard"),
    Some("emacs-meta"),
    Some("emacs-ctlx"),
    Some("vi-insert"),
    Some("vi-movement"),
];

/// Listing order for invoking sequences: rl_invoking_keyseqs_in_map
/// scans a keymap's slots in translated-byte order with ANYOTHERKEY
/// (index 256) as the array's LAST slot, so a sequence that is a
/// strict prefix of another sorts AFTER the longer sequences
/// through it — the bare prefix carries the submap's fallback and
/// prints after the submap's own rows (GNU probe:
/// `bind 'Control-x: undo'` makes `bind -q undo` answer
/// `"\C-x\C-u", "\C-x", "\C-_"`). Modelled by comparing the
/// translated bytes with end-of-sequence counting as 256.
pub(crate) fn keyseq_scan_order(a: &str, b: &str) -> std::cmp::Ordering {
    let a = keyseq_identity(a);
    let b = keyseq_identity(b);
    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).map_or(256u32, |byte| u32::from(*byte));
        let y = b.get(i).map_or(256u32, |byte| u32::from(*byte));
        match x.cmp(&y) {
            std::cmp::Ordering::Equal => continue,
            order => return order,
        }
    }
    std::cmp::Ordering::Equal
}

/// Keymap aliases that are the same readline map (bind.def:37-40: vi,
/// vi-move and vi-command name the movement keymap; emacs and
/// emacs-standard the standard one).
pub(crate) fn normalize_keymap_name(name: &str) -> &str {
    match name {
        "emacs" => "emacs-standard",
        "vi" | "vi-move" | "vi-command" => "vi-movement",
        other => other,
    }
}

/// The `-m` names GNU accepts (bind.def:37-40). Anything else is
/// ``bind: `<name>': invalid keymap name`` (bind.def:253-257).
pub(crate) const KEYMAP_NAMES: &[&str] = &[
    "emacs",
    "emacs-standard",
    "emacs-meta",
    "emacs-ctlx",
    "vi",
    "vi-move",
    "vi-command",
    "vi-insert",
];
