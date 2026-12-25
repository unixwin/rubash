//! Typed command-substitution capture metadata.
//!
//! This is the first owner-scoped boundary corresponding to GNU Bash
//! subst.c::read_comsub. Payload bytes remain data; lexical context is kept
//! separately instead of being encoded in global C0 sentinels.
//!
//! Raw bytes travel as U+E000 sentinel + payload-char marker pairs; literal
//! chars that collide with the registry zone (U+E000..=U+E3FF, and the
//! escape introducer U+E400 itself) are E400-prefixed at entry, so
//! private-use text (prompt glyphs such as U+E0A0) can never collide with
//! the marker space and survives every encode/decode round trip byte-exact.

mod decode;
#[cfg(test)]
mod tests;
mod transport;

pub(crate) use decode::bytes_to_assignment_shell_text;
pub(crate) use decode::bytes_to_script_text;
pub(crate) use decode::bytes_to_shell_text;
pub(crate) use decode::command_string_entry_text;
pub(crate) use decode::entry_encode_value_text;
pub(crate) use decode::escape_marker_zone_chars;
pub(crate) use decode::escape_marker_zone_chars_for_display;
use decode::{materialize_field_text, CTLESC_MARKER_BYTE};
pub(in crate::executor) use decode::{
    scan_substitution_spans, split_expanded_fragments, split_raw_word_fragments, SubstitutionSpan,
};
pub(crate) use transport::{
    decode_raw_byte_markers, decode_split_value_with_protocol, encode_split_field_with_protocol,
    env_value_to_os_string, fold_glob_pattern_transport, fold_literal_char_escapes,
    transport_name_spelling_bytes, SplitByteOrigin,
};
#[cfg(unix)]
pub(crate) use transport::{env_entry_c_bytes, folded_name_to_path_bytes};

use crate::executor::command_subst_helpers::trim_capture_terminator_bytes;

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::executor) enum SubstitutionQuoteContext {
    Unquoted,
    DoubleQuoted,
    HereDocument,
}
/// Sentinel introducing a raw-byte marker pair.
pub(crate) use crate::executor::markers::RAW_BYTE_MARKER_ESCAPE;
/// First marker payload char, encoding raw byte 0x00.
pub(crate) use crate::executor::markers::RAW_BYTE_MARKER_FIRST;
/// Last marker payload char, encoding raw byte 0xff.
pub(crate) use crate::executor::markers::RAW_BYTE_MARKER_LAST;

/// Build the two-char raw-byte marker (sentinel + payload char) for a byte.
pub(crate) fn encode_raw_byte_marker(byte: u8) -> String {
    let mut output = String::new();
    push_raw_byte_marker(&mut output, byte);
    output
}

/// GNU u32cconv (lib/sh/unicode.c:239-262): on a 4-byte-wchar_t platform the
/// conversion is wctomb for every value <= 0x7fffffff, so UTF-8 output uses
/// the mathematical UTF-8 form even for surrogate code points (wctomb
/// encodes U+D800 as ED A0 80) and for the 5/6-byte forms above 0x10ffff
/// (printf '\U00200000' -> F8 88 80 80 80, '\U7000002c' -> FD B0 80 80 80
/// AC under GNU bash 5.3.0). Values above 0x7fffffff fail the conversion
/// and produce no output. Bytes that cannot be carried as UTF-8 scalars
/// (surrogate encodings, the 5/6-byte forms) travel as raw-byte marker
/// pairs; printable scalar results stay as plain chars.
pub(crate) fn u32cconv_utf8_text(value: u32) -> String {
    // A representable Unicode scalar (everything except the surrogate
    // range) travels as its own char: glob2.sub uses IFS=$'\u3b1' and the
    // IFS splitter must see exactly one delimiter char, not a marker-pair
    // byte sequence. Only values with no char form need the raw-byte
    // marker carrier.
    //
    // Control characters that are assignment carrier bytes (0x0c, 0x11,
    // 0x13, 0x14, 0x16, 0x17, 0x18, 0x1a, 0x1b, 0x1c, 0x1d, 0x1f) must
    // be encoded as raw-byte markers to match the ANSI-C lexer's
    // push_ansi_c_byte encoding. Without this, `printf -v r '\U00000013'`
    // stores raw char \x13, but `$'\023'` stores a marker pair — they
    // compare unequal (unicode1.sub: EChar != RChar) and `$r` expansion
    // strips the raw char (len=0, %q='').
    if let Some(ch) = char::from_u32(value) {
        if value <= 0x7f && ch.is_control() && crate::lexer::ansi::is_assignment_carrier_byte(value)
        {
            return encode_raw_byte_marker(value as u8);
        }
        return String::from(ch);
    }
    if value > 0x7fff_ffff {
        return String::new();
    }
    let length = if value < 0x800 {
        2
    } else if value < 0x1_0000 {
        3
    } else if value < 0x20_0000 {
        4
    } else if value < 0x400_0000 {
        5
    } else {
        6
    };
    let first_mask: u32 = match length {
        2 => 0xc0,
        3 => 0xe0,
        4 => 0xf0,
        5 => 0xf8,
        _ => 0xfc,
    };
    let first_shift = 6 * (length - 1);
    let mut output = String::new();
    push_u32cconv_byte(&mut output, first_mask | (value >> first_shift));
    let mut shift = first_shift;
    while shift >= 6 {
        shift -= 6;
        push_u32cconv_byte(&mut output, 0x80 | ((value >> shift) & 0x3f));
    }
    output
}

pub(super) fn push_u32cconv_byte(output: &mut String, byte: u32) {
    output.push_str(&encode_raw_byte_marker(byte as u8));
}

/// True when `value` holds a genuine raw-byte marker pair: E000 followed
/// by a payload char (E001..=E100). A lone E000, a doubled E000 (the
/// literal-char escape), and E000 before any other char are all user data
/// — `$'\uE000'` is printable PUA text, not a marker (rubash#1060). Quote
/// gates that route to the byte-octal form (`$'\201'`) must use this test,
/// not `value.contains(E000)`, or a literal E000 is misquoted/dropped.
pub(crate) fn has_raw_byte_marker_pair(value: &str) -> bool {
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch as u32 == RAW_BYTE_MARKER_ESCAPE
            && chars.next().is_some_and(|next| {
                (RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST).contains(&(next as u32))
            })
        {
            return true;
        }
    }
    false
}

pub(super) fn push_raw_byte_marker(output: &mut String, byte: u8) {
    if let (Some(esc), Some(marker)) = (
        char::from_u32(RAW_BYTE_MARKER_ESCAPE),
        char::from_u32(RAW_BYTE_MARKER_FIRST + byte as u32),
    ) {
        output.push(esc);
        output.push(marker);
    }
}

/// Escape literal registry-zone chars with the E000 literal-char prefix so
/// decoders can tell payload chars apart from marker introducers
/// (E000 doubles; other zone chars get one prefix).
pub(super) fn push_escaped_text_with_carriers(output: &mut String, text: &str) {
    // Only a carrier control byte or a registry-zone char (U+E000..=U+E401,
    // UTF-8 lead byte 0xEE) is rewritten, so the runs between them are
    // copied whole: every byte of a `$(<file)` comes through here twice.
    output.reserve(text.len());
    let mut rest = text;
    while let Some(at) = rest
        .bytes()
        .position(|byte| byte == 0xee || (byte < 0x20 && is_carrier_byte(u32::from(byte))))
    {
        output.push_str(&rest[..at]);
        let mut chars = rest[at..].chars();
        if let Some(ch) = chars.next() {
            if ch.is_ascii() {
                push_raw_byte_marker(output, ch as u8);
            } else {
                crate::executor::markers::push_literal_char(output, ch);
            }
        }
        rest = chars.as_str();
    }
    output.push_str(rest);
}

pub(super) fn is_carrier_byte(byte: u32) -> bool {
    // Same canonical tagged set as is_assignment_carrier_byte
    // (lexer/ansi.rs) and bytes_to_assignment_shell_text: {0x0c, 0x11, 0x13}
    // plus the whole 0x14..=0x1f carrier block. A raw byte in this range is
    // always user data here — bytes_to_shell_text converts bytes to text —
    // so it must be marker-tagged before any carrier consumer can claim it.
    crate::lexer::ansi::is_assignment_carrier_byte(byte)
}

pub(in crate::executor) struct SubstitutionOutput {
    pub(in crate::executor) bytes: Vec<u8>,
    pub(in crate::executor) status: i32,
    pub(in crate::executor) context: SubstitutionQuoteContext,
    /// True when the captured output contained NUL bytes that readback
    /// discarded — GNU subst.c read_comsub warns once per such
    /// substitution (`warning: command substitution: ignored null byte
    /// in input`); the executor readback call sites emit it (rubash#1280).
    pub(in crate::executor) dropped_nul_bytes: bool,
}

impl SubstitutionOutput {
    pub(in crate::executor) fn readback(
        mut bytes: Vec<u8>,
        status: i32,
        context: SubstitutionQuoteContext,
    ) -> Self {
        // GNU read_comsub discards NUL bytes while reading the child pipe.
        let dropped_nul_bytes = bytes.contains(&0);
        bytes.retain(|byte| *byte != 0);
        // Trailing line terminator(s), CRLF-aware: see
        // trim_capture_terminator_bytes and niubash #120.
        trim_capture_terminator_bytes(&mut bytes);
        Self {
            bytes,
            status,
            context,
            dropped_nul_bytes,
        }
    }

    /// Construct stdin text that merely crosses the same raw-byte boundary as
    /// a capture. This is deliberately not `readback`: GNU make_cmd.c:622-624
    /// copies each here-document body line with its newline into the document,
    /// and redir.c:348-404 heredoc_expand/heredoc_write writes that document
    /// verbatim (only r_reading_string appends a newline at redir.c:391-397).
    /// Applying command-substitution capture trimming here erases interior
    /// record boundaries when several stdin-producing commands concatenate.
    pub(in crate::executor) fn stdin_body(
        bytes: Vec<u8>,
        status: i32,
        context: SubstitutionQuoteContext,
    ) -> Self {
        Self {
            bytes,
            status,
            context,
            dropped_nul_bytes: false,
        }
    }

    pub(in crate::executor) fn text_lossy(&self) -> String {
        bytes_to_shell_text(&self.bytes)
    }

    /// Materialize assignment values without colliding with legacy C0 metadata.
    ///
    /// `\x14..\x1f` are still used by parser/assignment adapters, so a raw
    /// command-substitution byte in that range must use the owner-tagged byte
    /// marker before entering the legacy scalar map.
    pub(in crate::executor) fn assignment_text(&self) -> String {
        bytes_to_assignment_shell_text(&self.bytes)
    }

    /// Convert capture metadata into an expansion fragment without decoding payload bytes.
    pub(in crate::executor) fn into_fragment(self) -> ExpandedFragment {
        let quoted = !matches!(self.context, SubstitutionQuoteContext::Unquoted);
        ExpandedFragment {
            bytes: self.bytes,
            quoted,
            splittable: !quoted,
            ctlesc_markers: false,
        }
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::executor) enum SubstitutionSplitPolicy {
    Split,
    NoSplit,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::executor) struct ExpandedFragment {
    pub(in crate::executor) bytes: Vec<u8>,
    pub(in crate::executor) quoted: bool,
    pub(in crate::executor) splittable: bool,
    /// Source-text provenance: the fragment's 0x11 bytes are live CTLESC
    /// markers, not data. GNU expand_word_internal copies characters that
    /// were quoted in the source word into the expansion result with a
    /// CTLESC prefix (subst.c:11639-11673, `SCOPY_CHAR_I (twochars,
    /// CTLESC, c, ...)`); those markers ride through the splice until the
    /// globber (glob.c udequote_pathname, 429-448) treats the protected
    /// characters as literals, and argv materialization strips them the
    /// way dequote_string (subst.c:4807) does. Capture bytes from a
    /// command substitution are payload data — a literal 0x11 byte in
    /// `$(printf '\x11')` output has no marker meaning — so only
    /// source-text fragments raise this flag (rubash#187: the mixed word
    /// `pre"a*"$(echo hi)post` froze its quoted-span marker into argv).
    pub(in crate::executor) ctlesc_markers: bool,
}

impl ExpandedFragment {
    #[allow(dead_code)]
    pub(in crate::executor) fn literal(text: &str, quoted: bool) -> Self {
        Self {
            bytes: text.as_bytes().to_vec(),
            quoted,
            splittable: false,
            ctlesc_markers: true,
        }
    }

    #[allow(dead_code)]
    pub(in crate::executor) fn expanded(text: &str, quoted: bool) -> Self {
        Self {
            bytes: text.as_bytes().to_vec(),
            quoted,
            splittable: true,
            ctlesc_markers: false,
        }
    }
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(in crate::executor) struct ExpandedWord {
    pub(in crate::executor) fragments: Vec<ExpandedFragment>,
    pub(in crate::executor) status: Option<i32>,
}

impl ExpandedWord {
    #[allow(dead_code)]
    pub(in crate::executor) fn append_literal(&mut self, text: &str, quoted: bool) {
        self.fragments.push(ExpandedFragment::literal(text, quoted));
    }

    /// Append the output of the parameter walker (storage-domain shell text,
    /// transport carriers intact) as a PAYLOAD fragment.
    ///
    /// GNU symmetry anchor: expansion output appended in a quoted word goes
    /// through quote_string (subst.c:4773, reached from the add_quoted_string
    /// label at subst.c:11862), which CTLESC-escapes every character of the
    /// value uniformly, and the assignment store boundary strips those pairs
    /// again with dequote_string (subst.c:4807). No class of expansion-output
    /// character is "frozen" mid-encode. The source-text provenance that
    /// E400-wraps registry-zone chars (LITERAL_CHAR_ESCAPE, the parse.y:5694
    /// got_character CTLESC-add port) applies only to word text from the
    /// lexer — walker output is payload, so its raw-byte marker pairs
    /// (U+E000+U+E0xx) must decode to their bytes here; materialization
    /// re-tags carrier bytes as pairs, keeping the round trip that the final
    /// output boundary (echo/printf) decodes exactly once. Passing walker
    /// output through append_literal instead E400-escaped the pair chars as
    /// user literals and froze them into storage (rubash#296:
    /// a="${v}$(true)" stored literal U+E000 U+E01C instead of the ESC byte).
    pub(in crate::executor) fn append_expanded_shell_text(&mut self, text: &str, quoted: bool) {
        let bytes = shell_text_to_raw_bytes(text);
        self.fragments.push(ExpandedFragment {
            bytes,
            quoted,
            splittable: false,
            ctlesc_markers: false,
        });
    }

    #[allow(dead_code)]
    pub(in crate::executor) fn append_substitution(&mut self, output: SubstitutionOutput) {
        self.status = Some(output.status);
        self.fragments.push(output.into_fragment());
    }

    #[allow(dead_code)]
    pub(in crate::executor) fn split(
        &self,
        ifs: Option<&str>,
        policy: SubstitutionSplitPolicy,
    ) -> Vec<String> {
        split_expanded_fragments(&self.fragments, ifs, policy)
    }

    #[allow(dead_code)]
    pub(in crate::executor) fn materialize_lossy_at_boundary(&self) -> String {
        let mut bytes = Vec::new();
        let mut marker_positions = Vec::new();
        for fragment in &self.fragments {
            if fragment.ctlesc_markers {
                for (offset, byte) in fragment.bytes.iter().enumerate() {
                    if *byte == CTLESC_MARKER_BYTE {
                        marker_positions.push(bytes.len() + offset);
                    }
                }
            }
            bytes.extend(fragment.bytes.iter().copied());
        }
        materialize_field_text(&bytes, &marker_positions)
    }
}

/// Read a file-backed input redirection target as shell text.
///
/// GNU redir.c opens input redirection targets and feeds raw bytes to the
/// reading owner (read builtin and descriptors duplicated from the entry).
/// Rubash stores virtual input records as String, so strict UTF-8 decoding
/// here either dropped the record entirely or aborted the whole redirect
/// when the file contained invalid sequences. Encode invalid bytes with the
/// owner-tagged RAW_BYTE_MARKER contract so downstream owners keep byte
/// provenance until their own output boundary decodes exactly once.
pub(crate) fn read_shell_input_file(path: impl AsRef<std::path::Path>) -> std::io::Result<String> {
    let bytes = std::fs::read(path)?;
    Ok(bytes_to_shell_text(&bytes))
}
/// Decode owner-tagged raw-byte markers back into real bytes.
///
/// This is the exact-once consumer boundary for byte sinks such as
/// child-process stdin writers and final pipeline output materialization.
/// Only sentinel-introduced marker pairs decode to bytes; every other code
/// point, including private-use glyphs, keeps its UTF-8 encoding.
pub(crate) fn shell_text_to_raw_bytes(text: &str) -> Vec<u8> {
    let mut output = Vec::with_capacity(text.len());
    let mut rest = text;
    // Every marker starts with a char whose UTF-8 lead byte is 0xEE (E000
    // and E400); the runs before one are their own bytes.
    while let Some(at) = rest.bytes().position(|byte| byte == 0xee) {
        output.extend_from_slice(&rest.as_bytes()[..at]);
        let mut chars = rest[at..].chars();
        let Some(ch) = chars.next() else {
            break;
        };
        // What follows this decode unit; a marker pair moves it on.
        rest = chars.as_str();
        let next = chars.next();
        let after_next = chars.as_str();
        if ch == crate::executor::markers::LITERAL_CHAR_ESCAPE {
            // E400 + c is the literal-char escape: emit c verbatim.
            if next.is_some() {
                rest = after_next;
            }
            let literal = next.unwrap_or(ch);
            let mut encoded = [0; 4];
            output.extend_from_slice(literal.encode_utf8(&mut encoded).as_bytes());
            continue;
        }
        if ch as u32 != RAW_BYTE_MARKER_ESCAPE {
            let mut encoded = [0; 4];
            output.extend_from_slice(ch.encode_utf8(&mut encoded).as_bytes());
            continue;
        }
        match next {
            Some(next) if next as u32 == RAW_BYTE_MARKER_ESCAPE => {
                rest = after_next;
                let mut encoded = [0; 4];
                output.extend_from_slice(ch.encode_utf8(&mut encoded).as_bytes());
            }
            Some(next)
                if (RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST).contains(&(next as u32)) =>
            {
                rest = after_next;
                output.push((next as u32 - RAW_BYTE_MARKER_FIRST) as u8);
            }
            // E000 + <non-payload char> is user data, not a marker: a
            // literal U+E000 that reached the boundary unescaped (rubash
            // #1060). GNU has no sentinel concept — the char is literal,
            // so emit it and let `next` be processed normally.
            Some(_) => {
                let mut encoded = [0; 4];
                output.extend_from_slice(ch.encode_utf8(&mut encoded).as_bytes());
            }
            _ => {
                let mut encoded = [0; 4];
                output.extend_from_slice(ch.encode_utf8(&mut encoded).as_bytes());
            }
        }
    }
    output.extend_from_slice(rest.as_bytes());
    output
}

/// Byte length of the longest prefix of `text` whose
/// [`shell_text_to_raw_bytes`] decoding is at most `raw_len` bytes,
/// cut only at a decode-unit boundary. This is the inverse accounting
/// for a consumer that read raw bytes off a shared descriptor: GNU
/// keeps one kernel offset for fd 0 (lib/sh/zread.c:99 zread reads
/// exactly the requested bytes), so a foreground external that read
/// `raw_len` bytes of the FUNCTION_STDIN remainder advances the
/// shell-text cursor by the transport length of those bytes — the
/// cursor is a byte index into the shell text, and a unit a child
/// stopped inside of (a multi-byte char read part-way) stays whole
/// for the next reader, the one place the transport model cannot
/// express GNU's mid-char resume.
pub(crate) fn shell_text_prefix_for_raw_len(text: &str, raw_len: usize) -> usize {
    let mut transport = 0usize;
    let mut raw = 0usize;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        // (transport bytes, raw bytes) of the decode unit starting at
        // `ch` — the same unit grammar shell_text_to_raw_bytes walks.
        let (unit_transport, unit_raw) = if ch == crate::executor::markers::LITERAL_CHAR_ESCAPE {
            match chars.peek().copied() {
                Some(next) => (ch.len_utf8() + next.len_utf8(), next.len_utf8()),
                None => (ch.len_utf8(), ch.len_utf8()),
            }
        } else if ch as u32 == RAW_BYTE_MARKER_ESCAPE {
            match chars.peek().copied() {
                Some(next) if next as u32 == RAW_BYTE_MARKER_ESCAPE => {
                    (ch.len_utf8() + next.len_utf8(), ch.len_utf8())
                }
                Some(next)
                    if (RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST).contains(&(next as u32)) =>
                {
                    (ch.len_utf8() + next.len_utf8(), 1)
                }
                _ => (ch.len_utf8(), ch.len_utf8()),
            }
        } else {
            (ch.len_utf8(), ch.len_utf8())
        };
        if raw + unit_raw > raw_len {
            break;
        }
        raw += unit_raw;
        transport += unit_transport;
        // Consume the unit's second char where the unit has one.
        if unit_transport > ch.len_utf8() {
            chars.next();
        }
    }
    transport
}

/// Decode owner-tagged raw-byte marker pairs into byte chars (WTF-8 style:
/// byte value == code point) for the Windows child-argv boundary.
///
/// GNU shell_execve (execute_cmd.c:6139) hands execve the raw word bytes, so
/// an invalid-UTF-8 byte such as 0xCD in `$'ab\xCD'` reaches the child as
/// that byte. Windows argv is UTF-16 (CreateProcessW), so raw byte-argv does
/// not exist; the documented contract here (rubash#141) is that each invalid
/// byte travels as its own code point (U+00CD for byte 0xCD) instead of the
/// internal transport marker pair — the previous behavior leaked the PUA
/// pair (U+E000 U+E0CE) verbatim into the child command line, which ANSI
/// children then re-encoded through the system codepage as GBK mojibake.
///
/// The LITERAL_CHAR_ESCAPE pair folds to its payload char, exactly as in
/// [`decode_raw_byte_markers`]: the pair is internal transport for a
/// typed registry-zone char, and the boundary carries the raw char
/// itself (rubash#2881).
pub(crate) fn decode_raw_byte_markers_to_byte_chars(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == crate::executor::markers::LITERAL_CHAR_ESCAPE {
            // E400 + c is the literal-char escape: emit c verbatim.
            // A trailing E400 is user data and stays E400.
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
                if let Some(decoded) = char::from_u32(next as u32 - RAW_BYTE_MARKER_FIRST) {
                    output.push(decoded);
                }
            }
            // E000 + <non-payload char> is user data, not a marker: a
            // literal U+E000 that reached the boundary unescaped (rubash
            // #1060). Emit it and leave `next` for the loop.
            Some(_) => output.push(ch),
            None => output.push(ch),
        }
    }
    output
}
