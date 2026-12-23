//! Raw-byte marker decoding, field materialization, and span skippers.

use super::*;

pub(super) fn decode_raw_byte_markers_with_protocol(
    bytes: &[u8],
) -> (Vec<u8>, Vec<SplitByteOrigin>) {
    let mut output = Vec::with_capacity(bytes.len());
    let mut origins = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        let Some((ch, char_len)) = next_char(bytes, index) else {
            output.push(bytes[index]);
            origins.push(SplitByteOrigin::Data);
            index += 1;
            continue;
        };
        if ch == crate::executor::markers::LITERAL_CHAR_ESCAPE {
            // E400 + c is the literal-char escape: emit c verbatim — it
            // is data even when c is itself a carrier char.
            match next_char(bytes, index + char_len) {
                Some((_, next_len)) => {
                    output.extend_from_slice(&bytes[index + char_len..index + char_len + next_len]);
                    origins.resize(output.len(), SplitByteOrigin::Data);
                    index += char_len + next_len;
                }
                None => {
                    output.extend_from_slice(&bytes[index..index + char_len]);
                    origins.resize(output.len(), SplitByteOrigin::Data);
                    index += char_len;
                }
            }
            continue;
        }
        if ch == crate::executor::markers::QUOTED_NULL_MARKER {
            output.push(0);
            origins.push(SplitByteOrigin::QuotedNull);
            index += char_len;
            continue;
        }
        if ch as u32 != RAW_BYTE_MARKER_ESCAPE {
            let origin = if ch == crate::executor::markers::IFS_GLUE {
                SplitByteOrigin::Glue
            } else if (ch as u32) < 0x80 && is_carrier_byte(ch as u32) {
                SplitByteOrigin::BareCarrier
            } else {
                SplitByteOrigin::Data
            };
            output.extend_from_slice(&bytes[index..index + char_len]);
            origins.resize(output.len(), origin);
            index += char_len;
            continue;
        }
        match next_char(bytes, index + char_len) {
            Some((next_ch, next_len)) if next_ch as u32 == RAW_BYTE_MARKER_ESCAPE => {
                output.extend_from_slice(&bytes[index..index + char_len]);
                origins.resize(output.len(), SplitByteOrigin::Data);
                index += char_len + next_len;
            }
            Some((next_ch, next_len))
                if (RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST).contains(&(next_ch as u32)) =>
            {
                output.push((next_ch as u32 - RAW_BYTE_MARKER_FIRST) as u8);
                origins.push(SplitByteOrigin::Data);
                index += char_len + next_len;
            }
            // E000 + <non-payload char> is user data, not a marker: a
            // literal U+E000 that reached the boundary unescaped
            // (rubash#1060). Emit the E000 bytes; the next char decodes
            // on its own.
            Some(_) => {
                output.extend_from_slice(&bytes[index..index + char_len]);
                origins.resize(output.len(), SplitByteOrigin::Data);
                index += char_len;
            }
            _ => {
                output.extend_from_slice(&bytes[index..index + char_len]);
                origins.resize(output.len(), SplitByteOrigin::Data);
                index += char_len;
            }
        }
    }
    (output, origins)
}

pub(super) fn next_char(bytes: &[u8], index: usize) -> Option<(char, usize)> {
    if index >= bytes.len() {
        return None;
    }
    let len = utf8_sequence_len(bytes[index])?;
    if index + len > bytes.len() {
        return None;
    }
    let chunk = std::str::from_utf8(&bytes[index..index + len]).ok()?;
    Some((chunk.chars().next()?, len))
}

pub(super) fn utf8_sequence_len(lead: u8) -> Option<usize> {
    match lead {
        0x00..=0x7f => Some(1),
        0xc2..=0xdf => Some(2),
        0xe0..=0xef => Some(3),
        0xf0..=0xf4 => Some(4),
        _ => None,
    }
}
pub(crate) fn bytes_to_assignment_shell_text(bytes: &[u8]) -> String {
    // bytes_to_shell_text already marker-tags every carrier byte
    // (is_carrier_byte covers 0x0c/0x11/0x13 plus the whole 0x14..=0x1f
    // block), so the storage-domain encoding is the general encoding.
    bytes_to_shell_text(bytes)
}

pub(crate) fn bytes_to_shell_text(bytes: &[u8]) -> String {
    let mut output = String::new();
    let mut remaining = bytes;
    while !remaining.is_empty() {
        match std::str::from_utf8(remaining) {
            Ok(text) => {
                push_escaped_text_with_carriers(&mut output, text);
                break;
            }
            Err(error) => {
                let valid = error.valid_up_to();
                push_escaped_text_with_carriers(
                    &mut output,
                    std::str::from_utf8(&remaining[..valid]).unwrap_or_default(),
                );
                push_raw_byte_marker(&mut output, remaining[valid]);
                remaining = &remaining[valid + 1..];
            }
        }
    }
    output
}

/// Script-entry byte decoding. GNU shell.c reads script files as raw bytes
/// with no encoding gate — general.c:718 check_binary_file (ELF magic /
/// NUL within the first line, two when `#!`) is the only rejection — so a
/// script carrying ISO-8859/CJK stray bytes runs normally (rubash#132).
/// Unlike `bytes_to_shell_text` this leaves valid UTF-8 untouched (no
/// carrier escaping: script bytes like form feed must keep whatever lexer
/// meaning they already have) and rides each byte of an invalid sequence
/// as a raw-byte marker pair, so the output boundary
/// (`decode_raw_byte_markers`, e.g. echo) restores the original byte.
///
/// One entry-side escape DOES apply to valid UTF-8 spans (rubash#856): a
/// literal marker-zone char (U+E000..=U+E401 — RAW_BYTE_MARKER_ESCAPE,
/// raw-byte payloads, the E301.. registry block, LITERAL_CHAR_ESCAPE
/// itself) is user data per the #296 ownership contract but is
/// indistinguishable from a stray marker introducer at every later decode
/// boundary — `v="a<U+E000>b"` stored `ab` and `${v//a/ZZ}` emitted `ZZb`
/// where GNU 5.3.0 keeps the PUA glyph verbatim. Those chars can only be
/// told apart from live markers at THIS boundary (script bytes are fresh
/// source — transport text never enters through file reads), so they are
/// E400-escaped here exactly like `push_escaped_text_with_carriers` does
/// for the stdin path (`read_unbuffered_line`).
///
/// The `-c` operand has its own entry escaping — see
/// `command_string_entry_text` below (rubash#948), applied in
/// `run_command_string_with_init` (main.rs). The boundary, in words:
/// the respawn exclusion is a DOUBLE-ESCAPE exclusion only, not an
/// all-`-c` exclusion. A respawned `&`/coproc child (`RESPAWNED_CHILD`,
/// the `__RUBASH_SHELL_PID` / `__RUBASH_COPROC_CHILD` env markers,
/// including the `__RUBASH_CMD_FILE` file-transport variant) receives
/// serialized AST source (compound_exec `bash_command_source_text`) whose
/// words already carry transport spelling (E400 pairs and raw-byte
/// markers); re-escaping that text would prefix already-escaped pairs
/// again, so the respawned arm skips entry escaping entirely. Every other
/// `-c` string is fresh source — the same class as a script file or
/// stdin — and is escaped, with the one nuance that an existing
/// `E400` + zone-char pair is protocol emitted by a rubash parent's argv
/// materialization and is preserved rather than re-escaped.
pub(crate) fn bytes_to_script_text(bytes: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        if !text.contains(crate::executor::markers::is_marker_zone_char) {
            // Zero-change fast path: every currently-runnable script decodes
            // to exactly the String String::from_utf8 produced.
            return text.to_string();
        }
        return escape_marker_zone_chars(text);
    }
    let mut output = String::new();
    let mut remaining = bytes;
    while !remaining.is_empty() {
        match std::str::from_utf8(remaining) {
            Ok(text) => {
                push_marker_zone_escaped(&mut output, text);
                break;
            }
            Err(error) => {
                let valid = error.valid_up_to();
                push_marker_zone_escaped(
                    &mut output,
                    std::str::from_utf8(&remaining[..valid]).unwrap_or_default(),
                );
                push_raw_byte_marker(&mut output, remaining[valid]);
                remaining = &remaining[valid + 1..];
            }
        }
    }
    output
}

/// `-c` operand entry escaping (rubash#948). A user-supplied command string
/// is fresh source — the same class as a script file or stdin — so literal
/// marker-zone chars must be E400-escaped before the lexer sees them or they
/// are read as live protocol (`rubash -c 'echo "x<U+E319>41;y"'` decoded the
/// payload and printed `xAy`; stdin/script faces were already covered by
/// `bytes_to_script_text`/`bytes_to_shell_text`).
///
/// Unlike script files, `-c` text can already be PARTIALLY transport-spelled:
/// a rubash parent's argv materialization keeps `E400` + zone-char pairs
/// verbatim when it launches another `rubash -c`, so an existing
/// `LITERAL_CHAR_ESCAPE` + `is_marker_zone_char` pair here is protocol, not
/// user data, and is copied unchanged. Re-escaping it would double-encode
/// (E400+E400, E400+zone) and leak the pair into output. A lone typed
/// `U+E400` still gets the literal escape — the `-c` channel's documented
/// ambiguous seam, since transport text is indistinguishable from user data
/// at this boundary. Whole-operand transport spelling (respawned `&`/coproc
/// children, `RESPAWNED_CHILD`) is skipped entirely at the call site in
/// `run_command_string_with_init` — this escaping is idempotent only within
/// one text, it does not make already-spelled respawn source safe to
/// re-escape.
pub(crate) fn command_string_entry_text(command: &str) -> String {
    use crate::executor::markers::{is_marker_zone_char, LITERAL_CHAR_ESCAPE};
    if !command.chars().any(is_marker_zone_char) {
        return command.to_string();
    }
    let mut output = String::with_capacity(command.len());
    let mut chars = command.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == LITERAL_CHAR_ESCAPE && chars.peek().is_some_and(|next| is_marker_zone_char(*next))
        {
            output.push(ch);
            if let Some(next) = chars.next() {
                output.push(next);
            }
        } else {
            crate::executor::markers::push_literal_char(&mut output, ch);
        }
    }
    output
}

/// Value-entry encoding for text that arrives as DATA (not source):
/// the stored spelling every other value channel produces — stdin
/// lines, `read` input, and comsub assignment RHS all enter through
/// `bytes_to_shell_text`, whose valid-text arm is exactly this escape.
/// Environment import (rubash#2884) was the one entry that skipped it;
/// `env_helpers::entry_encode_imported_env` routes imported user
/// values here. Fast path: text with no marker-zone char and no
/// carrier byte is already in stored spelling.
pub(crate) fn entry_encode_value_text(text: &str) -> String {
    if !text.chars().any(|ch| {
        crate::executor::markers::is_marker_zone_char(ch)
            || (ch as u32) < 0x80 && is_carrier_byte(ch as u32)
    }) {
        return text.to_string();
    }
    let mut output = String::with_capacity(text.len());
    push_escaped_text_with_carriers(&mut output, text);
    output
}

/// E400-escape every marker-zone char in `text` (script-source literal
/// boundary — see `bytes_to_script_text`).
pub(super) fn push_marker_zone_escaped(output: &mut String, text: &str) {
    for ch in text.chars() {
        crate::executor::markers::push_literal_char(output, ch);
    }
}

pub(crate) fn escape_marker_zone_chars(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    push_marker_zone_escaped(&mut output, text);
    output
}

/// Display-boundary spelling for a decoded (visible) value (rubash#3921
/// rework): re-spell as transport text ONLY when the downstream flush
/// decode will run. `declare -p` output leaves the shell through the
/// stdout flush, whose decode (`decode_raw_byte_marker_bytes`) runs only
/// when the chunk contains a bare U+E000 — otherwise it returns the chunk
/// unchanged. Feeding transport text unconditionally (the PR's blanket
/// escape) is correct only when the visible text contains U+E000: then the
/// flush decodes the pairs exactly once and the glyphs round-trip. When
/// the visible text has no U+E000 the flush never decodes, so the E400
/// introducers leak verbatim in front of every glyph (rubash#2884/#824/
/// #843: `declare -p` showed `U+E400 U+E301` for a stored `U+E301`).
/// With no U+E000 the visible text is already the final spelling — feed
/// it as-is (the pre-PR behaviour, which the flush leaves untouched).
pub(crate) fn escape_marker_zone_chars_for_display(visible: &str) -> String {
    if visible
        .chars()
        .any(|ch| ch as u32 == crate::executor::markers::RAW_BYTE_MARKER_ESCAPE)
    {
        escape_marker_zone_chars(visible)
    } else {
        visible.to_string()
    }
}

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
    if policy == SubstitutionSplitPolicy::NoSplit {
        let mut bytes = Vec::new();
        let mut marker_positions = Vec::new();
        for fragment in fragments {
            record_source_carrier_markers(fragment, bytes.len(), &mut marker_positions);
            bytes.extend(fragment.bytes.iter().copied());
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
            current.push(*byte);
        }
    }
    if !current.is_empty() || !saw_unquoted {
        fields.push(materialize_field_text(&current, &current_markers));
    }
    fields
}

/// The byte a live CTLESC marker occupies inside source-text fragments.
pub(super) const CTLESC_MARKER_BYTE: u8 = crate::executor::markers::CTLESC as u8;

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
pub(super) fn record_source_carrier_markers(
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
pub(super) fn materialize_field_text(bytes: &[u8], marker_positions: &[usize]) -> String {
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

#[allow(dead_code)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::executor) struct SubstitutionSpan {
    pub(in crate::executor) start: usize,
    pub(in crate::executor) end: usize,
    pub(in crate::executor) context: SubstitutionQuoteContext,
}

#[allow(dead_code)]
pub(in crate::executor) fn scan_substitution_spans(raw: &str) -> Vec<SubstitutionSpan> {
    // Whitelist admission (rubash#117 discipline): a span can only open on
    // `$(` or a backtick (the quote arms below only skip). With neither
    // byte present the scan provably finds nothing, so skip the
    // char-collect + DFA and the caller's fragment Vec stays empty-cost.
    // A present byte only runs the full scan — a false admission costs
    // speed, never a missed span.
    if !raw.contains("$(") && !raw.contains('`') {
        return Vec::new();
    }
    let chars: Vec<(usize, char)> = raw.char_indices().collect();
    let mut spans = Vec::new();
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    while index < chars.len() {
        let (offset, ch) = chars[index];
        if ch == '\\' && !single {
            index += 2;
            continue;
        }
        if ch == '\'' && !double {
            single = !single;
            index += 1;
            continue;
        }
        if ch == '"' && !single {
            double = !double;
            index += 1;
            continue;
        }
        let dollar_paren = ch == '$'
            && chars.get(index + 1).is_some_and(|(_, next)| *next == '(')
            && chars.get(index + 2).is_none_or(|(_, next)| *next != '(');
        let backtick = ch == char::from(96);
        if !single && (dollar_paren || backtick) {
            let start = offset;
            let context = if double {
                SubstitutionQuoteContext::DoubleQuoted
            } else {
                SubstitutionQuoteContext::Unquoted
            };
            let mut depth = if dollar_paren { 1usize } else { 0usize };
            let mut cursor = index + if dollar_paren { 2 } else { 1 };
            let mut inner_single = false;
            let mut inner_double = false;
            // Track `case ... esac` pattern lists inside the span: a pattern
            // clause's `)` (`case 1 in 1) echo;; esac`) must not close the
            // substitution. Same word-boundary rules as the lexer's comsub
            // scanner (lexer/skip.rs) and the embedded walker.
            let mut inner_case_depth = 0usize;
            let mut inner_word = String::new();
            let mut inner_word_boundary = true;
            let mut inner_current_word_boundary = true;
            // `case WORD in' chain tracker (GNU special_case_tokens,
            // parse.y:3369-3386 + 3433-3441) — see embedded_mutations
            // update_command_substitution_case_depth (rubash#284).
            let mut inner_case_in_stage = 0u8;
            // PST_CASEPAT port (rubash#380).
            let mut inner_case_pattern_region = false;
            // rubash#380: previous significant unquoted char fed to the
            // case word machine (the `esac` previous-token witness,
            // parse.y:3181/3183).
            let mut inner_prev_sig: Option<char> = None;
            // GNU read_token (parse.y:3630-3643): `#` opens a comment only
            // at a token boundary — after whitespace, a separator, or the
            // body start. The comment runs to end of line and its text
            // never reaches token recognition, so a `)` inside it does not
            // close the span (issue #513).
            let mut inner_token_boundary = true;
            // rubash#3605: paren depth of a `$(` nested inside the case
            // context (`$(case $(w) in e) ...`) — arm-for-arm with the
            // parser extractor (nested_case_subst).
            let mut inner_nested_case_subst = 0usize;
            while cursor < chars.len() {
                let (_, inner) = chars[cursor];
                if inner == '\\' && !inner_single {
                    cursor += 2;
                    inner_token_boundary = false;
                    continue;
                }
                if backtick && inner == char::from(96) && !inner_single && !inner_double {
                    spans.push(SubstitutionSpan {
                        start,
                        end: chars[cursor].0 + 1,
                        context,
                    });
                    index = cursor + 1;
                    break;
                }
                if dollar_paren {
                    // GNU parse_comsub (parse.y:4451) parses the `$(...)`
                    // body as a command stream, so a nested backquote
                    // substitution is its own command-substitution unit.
                    // Quote state inside that nested unit must not leak into
                    // the outer paren matcher: in
                    // `$(echo `echo "x`; echo world)` the unbalanced `"` is
                    // diagnosed by the inner backquote parse, while the outer
                    // `)` still closes its substitution. Skip the backquote
                    // body as a unit for span-boundary scanning.
                    if inner == char::from(96) && !inner_single {
                        cursor += 1;
                        let mut backtick_escaped = false;
                        while cursor < chars.len() {
                            let c = chars[cursor].1;
                            cursor += 1;
                            if backtick_escaped {
                                backtick_escaped = false;
                            } else if c == '\\' {
                                backtick_escaped = true;
                            } else if c == char::from(96) {
                                break;
                            }
                        }
                        inner_word.clear();
                        inner_word_boundary = false;
                        inner_current_word_boundary = false;
                        inner_token_boundary = false;
                        continue;
                    }
                    if inner == '#' && !inner_single && !inner_double && inner_token_boundary {
                        while cursor < chars.len() && chars[cursor].1 != '\n' {
                            cursor += 1;
                        }
                        inner_word.clear();
                        inner_word_boundary = true;
                        inner_current_word_boundary = true;
                        inner_token_boundary = true;
                        continue;
                    }
                    crate::executor::embedded_mutations::update_command_substitution_case_depth_region(
                        inner,
                        inner_single,
                        inner_double,
                        &mut inner_word,
                        &mut inner_case_depth,
                        &mut inner_word_boundary,
                        &mut inner_current_word_boundary,
                        &raw[chars[cursor].0 + inner.len_utf8()..],
                        &mut inner_case_in_stage,
                        &mut inner_case_pattern_region,
                        inner_prev_sig,
                    );
                    if !inner_single && !inner_double && crate::lexer::esac_prev_token_char(inner) {
                        inner_prev_sig = Some(inner);
                    }
                    // Heredoc bodies are literal data for substitution-span
                    // matching: parse.y gather_here_documents reads the whole
                    // body before the parser looks at the next token, so a `)`
                    // inside the body must not close the substitution. Mirrors
                    // lexer/skip.rs skip_heredoc_in_command_substitution and
                    // parser skip_command_substitution_heredoc.
                    if !inner_single
                        && !inner_double
                        && inner == '<'
                        && chars.get(cursor + 1).is_some_and(|&(_, next)| next == '<')
                        && chars.get(cursor + 2).is_none_or(|&(_, next)| next != '<')
                    {
                        if let Some(next_cursor) =
                            skip_command_substitution_heredoc_body(&chars, cursor)
                        {
                            cursor = next_cursor;
                            continue;
                        }
                    }
                    // ANSI-C `$'...'` inside the body (parse.y
                    // xparse_dolparen keeps it a quoted region): `\'` is an
                    // escaped quote, so it must not toggle `inner_single`,
                    // and a `)` inside is body text. The plain `'`
                    // toggle below would end the region early at `\'`,
                    // letting `')` close the span (`$(echo $'a\')b')`).
                    if !inner_single
                        && !inner_double
                        && inner == '$'
                        && chars.get(cursor + 1).is_some_and(|&(_, next)| next == '\'')
                    {
                        cursor += 2;
                        let mut ansi_escaped = false;
                        while cursor < chars.len() {
                            let c = chars[cursor].1;
                            cursor += 1;
                            if ansi_escaped {
                                ansi_escaped = false;
                            } else if c == '\\' {
                                ansi_escaped = true;
                            } else if c == '\'' {
                                break;
                            }
                        }
                        inner_word.clear();
                        inner_word_boundary = false;
                        inner_token_boundary = false;
                        continue;
                    }
                    if inner == '\'' && !inner_double {
                        inner_single = !inner_single;
                    }
                    // Inside double quotes, `$(...)` is a nested command
                    // substitution (GNU parse.y `xparse_dolparen` / subst.c
                    // `extract_command_substitution`): a `"` inside the nested
                    // `$(...)` does NOT close the outer double quote.  Skip the
                    // nested `$(...)` as a unit *before* the `"` toggle below so
                    // the outer `inner_double` state is preserved.
                    if inner_double
                        && inner == '$'
                        && chars.get(cursor + 1).is_some_and(|(_, next)| *next == '(')
                        && chars.get(cursor + 2).is_none_or(|(_, next)| *next != '(')
                    {
                        if let Some(next_cursor) = skip_nested_dollar_paren_in_span(&chars, cursor)
                        {
                            cursor = next_cursor;
                            continue;
                        }
                    }
                    if inner == '"' && !inner_single {
                        inner_double = !inner_double;
                    }
                    if !inner_single
                        && !inner_double
                        && inner == '$'
                        && chars.get(cursor + 1).is_some_and(|(_, next)| *next == '(')
                    {
                        depth += 1;
                        if inner_case_depth > 0 {
                            inner_nested_case_subst += 1;
                        }
                        // rubash#3605: the `(` of `$(` is a token boundary
                        // for the case word machine (a reserved word may
                        // follow, parse.y:4451 parse_comsub reads the body
                        // as fresh input). Skipping it left word_boundary
                        // false, so `$(case` never armed the tracker and the
                        // pattern `)` closed this span one `)` early
                        // (`$(echo $(case w in e) x;; esac))`).
                        crate::executor::embedded_mutations::update_command_substitution_case_depth_region(
                            '(',
                            inner_single,
                            inner_double,
                            &mut inner_word,
                            &mut inner_case_depth,
                            &mut inner_word_boundary,
                            &mut inner_current_word_boundary,
                            &raw[chars[cursor].0 + inner.len_utf8() + '('.len_utf8()..],
                            &mut inner_case_in_stage,
                            &mut inner_case_pattern_region,
                            inner_prev_sig,
                        );
                        if crate::lexer::esac_prev_token_char('(') {
                            inner_prev_sig = Some('(');
                        }
                        cursor += 2;
                        inner_token_boundary = false;
                        continue;
                    }
                    // GNU parse.y:3952-3956 parse_matched_pair: a `)` closes
                    // only after count reaches zero, and EVERY unquoted `(`
                    // nests (`ch == open` -> count++, no `$` prefix required)
                    // — parse_comsub (parse.y:4451) parses `$(printf "%b"
                    // @(hugo))` with the extglob group's `(` counted, so
                    // hugo's `)` does not close the substitution. Counting
                    // only `$(`-introduced parens truncated the span at the
                    // first inner `)` and the fragment expander ran
                    // `printf "%b" @(hugo` as the body (printf.tests line
                    // 359 red gate).
                    if !inner_single
                        && !inner_double
                        && inner == '('
                        && (inner_case_depth == 0 || inner_nested_case_subst > 0)
                    {
                        depth += 1;
                        if inner_nested_case_subst > 0 {
                            inner_nested_case_subst += 1;
                        }
                    }
                    if !inner_single
                        && !inner_double
                        && inner == ')'
                        && (inner_case_depth == 0 || inner_nested_case_subst > 0)
                    {
                        depth = depth.saturating_sub(1);
                        inner_nested_case_subst = inner_nested_case_subst.saturating_sub(1);
                        if depth == 0 {
                            spans.push(SubstitutionSpan {
                                start,
                                end: chars[cursor].0 + 1,
                                context,
                            });
                            index = cursor + 1;
                            break;
                        }
                    }
                    // The boundary tracks what the live body tokenizer sees:
                    // quote-delimited bytes are word text.
                    if !inner_single && !inner_double {
                        inner_token_boundary = inner.is_whitespace()
                            || matches!(inner, ';' | '&' | '|' | '(' | ')' | '<' | '>');
                    }
                }
                cursor += 1;
            }
            if index <= cursor {
                index = cursor;
            }
            continue;
        }
        index += 1;
    }
    spans
}

/// Skip a nested `$(...)` command substitution that appears inside double
/// quotes within a command-substitution span, returning the character index
/// just past the matching `)`.
///
/// The nested `$(...)` has its own independent quote state: a `"` inside it
/// does not affect the caller's `inner_double` flag.  This mirrors GNU
/// `xparse_dolparen` (parse.y) and `extract_command_substitution` (subst.c),
/// where the parser tracks quote state independently inside each nested
/// substitution.
pub(super) fn skip_nested_dollar_paren_in_span(
    chars: &[(usize, char)],
    start: usize,
) -> Option<usize> {
    let mut depth = 1usize;
    let mut cursor = start + 2; // skip `$(``
    let mut single = false;
    let mut double = false;
    while cursor < chars.len() {
        let (_, ch) = chars[cursor];
        if ch == '\\' && !single {
            cursor += 2;
            continue;
        }
        // ANSI-C `$'...'` inside the nested body: `\'` is an escaped quote,
        // not the close (parse.y:5476-5480 -> parse_matched_pair
        // P_ALLOWESC); the plain `'` toggle below would end the region
        // early at `\'` and a following `)` would close the span.
        if !single
            && !double
            && ch == '$'
            && chars.get(cursor + 1).is_some_and(|(_, next)| *next == '\'')
        {
            cursor += 2;
            let mut ansi_escaped = false;
            while cursor < chars.len() {
                let c = chars[cursor].1;
                cursor += 1;
                if ansi_escaped {
                    ansi_escaped = false;
                } else if c == '\\' {
                    ansi_escaped = true;
                } else if c == '\'' {
                    break;
                }
            }
            continue;
        }
        if ch == '\'' && !double {
            single = !single;
            cursor += 1;
            continue;
        }
        if ch == '"' && !single {
            double = !double;
            cursor += 1;
            continue;
        }
        // Recursively skip nested `$(...)` inside double quotes so a `"`
        // inside it does not toggle our `double` flag.
        if double
            && ch == '$'
            && chars.get(cursor + 1).is_some_and(|(_, next)| *next == '(')
            && chars.get(cursor + 2).is_none_or(|(_, next)| *next != '(')
        {
            if let Some(next_cursor) = skip_nested_dollar_paren_in_span(chars, cursor) {
                cursor = next_cursor;
                continue;
            }
        }
        if !single
            && !double
            && ch == '$'
            && chars.get(cursor + 1).is_some_and(|(_, next)| *next == '(')
            && chars.get(cursor + 2).is_none_or(|(_, next)| *next != '(')
        {
            depth += 1;
            cursor += 2;
            continue;
        }
        if !single && !double && ch == '(' {
            depth += 1;
        }
        if !single && !double && ch == ')' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(cursor + 1);
            }
        }
        cursor += 1;
    }
    None
}

/// Advance past a here-document that appears inside a command-substitution
/// span. `cursor` is the character index of the first `<` of `<<`; returns
/// the character index just past the closing delimiter line.
///
/// Returns `None` when the header cannot be resolved (no delimiter word), in
/// which case the caller falls back to ordinary character-by-character
/// scanning.
pub(super) fn skip_command_substitution_heredoc_body(
    chars: &[(usize, char)],
    cursor: usize,
) -> Option<usize> {
    let mut header_end = cursor + 2;
    while header_end < chars.len() && chars[header_end].1 != '\n' {
        header_end += 1;
    }
    if header_end >= chars.len() {
        return None;
    }
    let header: String = chars[cursor + 2..header_end]
        .iter()
        .map(|&(_, ch)| ch)
        .collect();
    let strip_tabs = header.trim_start().starts_with('-');
    let trimmed = if strip_tabs {
        header.trim_start_matches([' ', '\t', '-'])
    } else {
        header.trim_start()
    };
    let raw_delimiter = trimmed.split_whitespace().next()?;
    let delimiter = raw_delimiter
        .trim_matches(['\'', '"'])
        .trim_start_matches('\\');
    if delimiter.is_empty() {
        return None;
    }

    let mut line_start = header_end + 1;
    while line_start <= chars.len() {
        let mut line_end = line_start;
        while line_end < chars.len() && chars[line_end].1 != '\n' {
            line_end += 1;
        }
        let line: String = chars[line_start..line_end]
            .iter()
            .map(|&(_, ch)| ch)
            .collect();
        let candidate = if strip_tabs {
            line.trim_start_matches('\t')
        } else {
            line.as_str()
        };
        if candidate == delimiter {
            return Some((line_end + (line_end < chars.len()) as usize).min(chars.len()));
        }
        // GNU make_cmd.c:602-611 (PST_EOFTOKEN): a body line that is the
        // delimiter followed by `)` closes the heredoc and that `)` then
        // closes the enclosing command substitution. Resume the span scan at
        // the `)` so the caller's paren check closes the substitution there.
        if candidate.strip_suffix(')') == Some(delimiter) {
            let stripped = line.chars().count() - candidate.chars().count();
            return Some((line_start + stripped + delimiter.chars().count()).min(chars.len()));
        }
        if line_end >= chars.len() {
            break;
        }
        line_start = line_end + 1;
    }
    Some(chars.len())
}

#[allow(dead_code)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::executor) struct RawWordFragment {
    pub(in crate::executor) text: String,
    pub(in crate::executor) substitution: bool,
    pub(in crate::executor) context: Option<SubstitutionQuoteContext>,
}

#[allow(dead_code)]
pub(in crate::executor) fn split_raw_word_fragments(raw: &str) -> Vec<RawWordFragment> {
    let spans = scan_substitution_spans(raw);
    if spans.is_empty() {
        return vec![RawWordFragment {
            text: raw.to_string(),
            substitution: false,
            context: None,
        }];
    }
    let mut fragments = Vec::new();
    let mut cursor = 0usize;
    for span in spans {
        if span.start > cursor {
            fragments.push(RawWordFragment {
                text: raw[cursor..span.start].to_string(),
                substitution: false,
                context: None,
            });
        }
        fragments.push(RawWordFragment {
            text: raw[span.start..span.end].to_string(),
            substitution: true,
            context: Some(span.context),
        });
        cursor = span.end;
    }
    if cursor < raw.len() {
        fragments.push(RawWordFragment {
            text: raw[cursor..].to_string(),
            substitution: false,
            context: None,
        });
    }
    fragments
}
