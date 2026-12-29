//! Array-related functions for the executor module.
//!
//! Contains free functions and `Executor` methods for working with
//! indexed arrays, array storage, and array subscripts.

mod arith_writes;
mod executor;
mod mapfile;
mod plain_read;
mod storage;
pub(in crate::executor) use arith_writes::{
    apply_arith_element_writes, arith_begin_write, arith_cells_usable, arith_logged_element,
    arith_max_index, arith_note_foreign_write, arith_note_rebuilt, arith_write_element, ElementKey,
};

pub(super) use plain_read::{array_read_rhs, ArrayRead};

pub(super) use mapfile::split_mapfile_input;
pub(crate) use storage::{ansic_quote, ansic_shouldquote};
// rubash#616 (1a): typed-cell writers shared with builtins::declare and
// builtins::printf (executor/mod.rs re-exports them at crate visibility).
pub(super) use storage::{
    append_assoc_element_segment, append_indexed_element_segment, append_indexed_mirror_segments,
    append_indexed_tail_segments, array_indices, array_store_enabled, array_values,
    clean_negative_literal_subscript, decode_rendered_array_value, format_indexed_array_storage,
    format_indexed_array_values, indexed_array_entries, is_array_storage, is_marked_array_var,
    normalize_array_expanded_value, parse_array_integer_subscript, parse_array_numeric_subscript,
    parse_array_subscript, parse_expanded_array_subscript, quote_array_value,
    remove_assoc_mirror_segment, remove_indexed_mirror_segment, resolve_indexed_array_subscript,
    resolve_indexed_subscript_in, skipsubscript_close, store_indexed_array,
    store_indexed_array_state, sync_typed_assoc_array, sync_typed_indexed_array,
    sync_typed_indexed_element, upsert_typed_assoc_element, AssocElementUpsert,
};
pub(crate) use storage::{
    array_value_at, drop_typed_assoc_array, drop_typed_indexed_array, indexed_array_entries_cached,
    indexed_array_segment, replace_typed_indexed_array, sync_typed_assoc_storage,
    sync_typed_indexed_storage,
};

use std::collections::{BTreeMap, HashMap};
use std::hash::BuildHasher;

use super::assignment_expansion::decode_compound_expansion_carriers;
use super::{
    apply_parameter_case_mod, assoc_value_at, eval_conditional_arith_value, is_marked_var,
    is_shell_name, parse_indirect_pattern_removal, parse_parameter_case_mod,
    parse_parameter_replacement, parse_parameter_transform, remove_parameter_pattern,
    split_indexed_tagged_token, split_storage_words, unquote_storage_value, Executor,
    ParameterTransform, ARRAY_FIELD_SPLIT_MARKER, ASSOC_VARS, CAPCASE_VARS, LOWERCASE_VARS,
    UPPERCASE_VARS,
};
use crate::executor::markers::{DATA_DOLLAR, STORAGE_WORD_PREFIX};
use crate::lexer::remove_shell_quotes;
use crate::CommandNode;

pub(super) fn is_array_element_assignment_word(word: &str) -> bool {
    let Some((left, _)) = word.split_once('=') else {
        return false;
    };
    let left = left.strip_suffix('+').unwrap_or(left);
    let Some((name, index)) = left.split_once('[') else {
        return false;
    };
    if !is_shell_name(name) {
        return false;
    }
    // GNU skipsubscript (subst.c:2186 -> skip_matched_pair subst.c:2086):
    // the subscript closes at the `]` that returns the bracket count to
    // zero; nested `[` increments it, and quotes, escapes, backticks,
    // `$(...)` and `${...}` hide their contents. `declare m["foo[bar"]=v`
    // expands to `m[foo[bar]=v`, whose nested `[` leaves the subscript
    // unterminated — GNU reports `not a valid identifier` — while
    // `a[foo]bar]=v` has subscript `foo` and a `bar]` suffix that makes
    // the word not an assignment at all (GNU: command not found).
    let bytes = index.as_bytes();
    let mut depth = 0usize;
    let mut single = false;
    let mut double = false;
    let mut index_pos = 0usize;
    while index_pos < bytes.len() {
        let ch = bytes[index_pos];
        if ch == b'\\' && !single {
            index_pos += 2;
            continue;
        }
        if single {
            if ch == b'\'' {
                single = false;
            }
            index_pos += 1;
            continue;
        }
        if double {
            if ch == b'"' {
                double = false;
            }
            index_pos += 1;
            continue;
        }
        match ch {
            b'\'' => single = true,
            b'"' => double = true,
            b'`' => {
                index_pos += 1;
                while index_pos < bytes.len() && bytes[index_pos] != b'`' {
                    index_pos += if bytes[index_pos] == b'\\' { 2 } else { 1 };
                }
            }
            b'$' if bytes.get(index_pos + 1) == Some(&b'(')
                || bytes.get(index_pos + 1) == Some(&b'{') =>
            {
                index_pos = skip_dollar_pair(bytes, index_pos + 1);
                continue;
            }
            b'[' => depth += 1,
            b']' if depth == 0 => return index_pos == bytes.len() - 1,
            b']' => depth -= 1,
            _ => {}
        }
        index_pos += 1;
    }
    false
}

/// Whether `cmd.words[index]` is an array-element assignment word.
/// The parser's `array_element_assignments` nodes are authoritative — they
/// were built with quote-aware raw scanning, so a subscript containing a
/// quoted `]` (`A["]"]=v`, cooked `A[]]=v`) is recognized even though the
/// de-quoted text no longer shows the real delimiter. The cooked-text scan
/// remains as a fallback for synthetic commands built without parser
/// metadata.
pub(super) fn command_word_is_array_element_assignment(cmd: &CommandNode, index: usize) -> bool {
    if cmd
        .array_element_assignments
        .iter()
        .any(|assignment| assignment.word_index == Some(index))
    {
        return true;
    }
    cmd.words
        .get(index)
        .is_some_and(|word| is_array_element_assignment_word(word))
}

/// Skip a `$(`/`${` body starting at the delimiter (`(`/`{`) position,
/// tracking nested delimiters, quotes, escapes and backticks
/// (skip_matched_pair handling of `$(...)`/`${...}`).
fn skip_dollar_pair(bytes: &[u8], open_pos: usize) -> usize {
    let (open, close) = if bytes[open_pos] == b'(' {
        (b'(', b')')
    } else {
        (b'{', b'}')
    };
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    let mut index = open_pos + 1;
    while index < bytes.len() {
        let ch = bytes[index];
        if ch == b'\\' && !single {
            index += 2;
            continue;
        }
        if single {
            if ch == b'\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        if double {
            if ch == b'"' {
                double = false;
            }
            index += 1;
            continue;
        }
        match ch {
            b'\'' => single = true,
            b'"' => double = true,
            b'`' => {
                index += 1;
                while index < bytes.len() && bytes[index] != b'`' {
                    index += if bytes[index] == b'\\' { 2 } else { 1 };
                }
            }
            _ if ch == open => depth += 1,
            _ if ch == close => {
                depth -= 1;
                if depth == 0 {
                    return index + 1;
                }
            }
            _ => {}
        }
        index += 1;
    }
    bytes.len()
}

pub(super) fn append_scalar_value(current: &str, value: &str) -> String {
    let mut output = current.to_string();
    output.push_str(value);
    output
}

fn is_ifs_whitespace(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n')
}

/// Logical character unit in shell transport text: an `E400`-escaped
/// registry-zone PUA character (`LITERAL_CHAR_ESCAPE` + payload) rides as a
/// single 2-char unit so IFS splitting neither splits on the introducer nor
/// treats an escaped PUA delimiter as two consecutive delimiters (rubash#4913).
#[derive(Clone, Copy, PartialEq, Eq)]
enum IfsUnit {
    Plain(char),
    Escaped(char),
}

fn next_ifs_unit(chars: &[char], index: usize) -> (IfsUnit, usize) {
    if chars[index] == crate::executor::markers::LITERAL_CHAR_ESCAPE && index + 1 < chars.len() {
        (IfsUnit::Escaped(chars[index + 1]), 2)
    } else {
        (IfsUnit::Plain(chars[index]), 1)
    }
}

fn push_ifs_unit(out: &mut String, unit: IfsUnit) {
    match unit {
        IfsUnit::Plain(ch) => out.push(ch),
        IfsUnit::Escaped(ch) => {
            out.push(crate::executor::markers::LITERAL_CHAR_ESCAPE);
            out.push(ch);
        }
    }
}

fn parse_ifs_units(ifs: &str) -> Vec<IfsUnit> {
    let chars: Vec<char> = ifs.chars().collect();
    let mut units = Vec::with_capacity(chars.len());
    let mut index = 0;
    while index < chars.len() {
        let (unit, step) = next_ifs_unit(&chars, index);
        units.push(unit);
        index += step;
    }
    units
}

fn is_unit_ifs_whitespace(unit: IfsUnit) -> bool {
    matches!(unit, IfsUnit::Plain(ch) if is_ifs_whitespace(ch))
}

fn first_ifs_separator(ifs: Option<&str>) -> String {
    let Some(ifs) = ifs else {
        return " ".to_string();
    };
    let mut chars = ifs.chars();
    match chars.next() {
        Some(ch) if ch == crate::executor::markers::LITERAL_CHAR_ESCAPE => match chars.next() {
            Some(escaped) => {
                let mut sep = String::with_capacity(ch.len_utf8() + escaped.len_utf8());
                sep.push(ch);
                sep.push(escaped);
                sep
            }
            None => ch.to_string(),
        },
        Some(ch) => ch.to_string(),
        None => " ".to_string(),
    }
}

// \x1c marks whitespace that was quoted/escaped inside a `${var-word}`
// style alternate: GNU removes the quotes but keeps such whitespace out of
// field splitting (posixexp2 37). The marker is consumed here and the
// protected char becomes plain field data.
fn split_ifs_whitespace(value: &str, ifs: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == crate::executor::markers::IFS_GLUE {
            if let Some(protected) = chars.next() {
                current.push(protected);
            }
            continue;
        }
        if ifs.contains(ch) {
            if !current.is_empty() {
                fields.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        fields.push(current);
    }
    fields
}

fn split_mixed_ifs(value: &str, ifs: &str, list: bool) -> Vec<String> {
    let chars = value.chars().collect::<Vec<_>>();
    let ifs_units = parse_ifs_units(ifs);
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut index = 0;

    while index < chars.len() {
        if chars[index] == crate::executor::markers::IFS_GLUE {
            index += 1;
            if index < chars.len() {
                let (unit, step) = next_ifs_unit(&chars, index);
                push_ifs_unit(&mut current, unit);
                index += step;
            }
            continue;
        }
        let (unit, step) = next_ifs_unit(&chars, index);
        if !ifs_units.contains(&unit) {
            push_ifs_unit(&mut current, unit);
            index += step;
            continue;
        }

        if is_unit_ifs_whitespace(unit) {
            let leading_list = list && index == 0;
            while index < chars.len() {
                let (ws_unit, ws_step) = next_ifs_unit(&chars, index);
                if ifs_units.contains(&ws_unit) && is_unit_ifs_whitespace(ws_unit) {
                    index += ws_step;
                } else {
                    break;
                }
            }
            if index < chars.len() {
                let (next_unit, next_step) = next_ifs_unit(&chars, index);
                if !is_unit_ifs_whitespace(next_unit) && ifs_units.contains(&next_unit) {
                    // subst.c:3241 list_string advances only one byte here.
                    // Count payload bytes, excluding any transport escape.
                    // Only scalar splitting trims leading whitespace.
                    if !current.is_empty() || leading_list {
                        if !current.is_empty() {
                            fields.push(std::mem::take(&mut current));
                        }
                        let (IfsUnit::Plain(ch) | IfsUnit::Escaped(ch)) = next_unit;
                        fields.resize_with(fields.len() + ch.len_utf8() - 1, String::new);
                        index += next_step;
                    }
                    continue;
                }
            }
            if !current.is_empty() {
                fields.push(std::mem::take(&mut current));
            }
            continue;
        }

        fields.push(std::mem::take(&mut current));
        index += step;
        while index < chars.len() {
            let (ws_unit, ws_step) = next_ifs_unit(&chars, index);
            if ifs_units.contains(&ws_unit) && is_unit_ifs_whitespace(ws_unit) {
                index += ws_step;
            } else {
                break;
            }
        }
    }

    if !current.is_empty() {
        fields.push(current);
    }
    fields
}

/// IFS splitting when the value or IFS contains raw-byte markers.
///
/// GNU `subst.c:1148-1250` (`string_extract_verbatim`) walks the string
/// byte-by-byte, uses `mbrtowc` to identify multibyte character boundaries,
/// and checks each complete character against the IFS character list via
/// `wcschr`. A multibyte character like `€` (U+20AC, bytes E2 82 AC) is
/// never split even if one of its bytes appears in IFS.
///
/// Rubash stores bytes >= 0x80 as U+E000 + U+E0xx marker pairs inside Rust
/// Strings. This function decodes both sides to raw bytes, walks the value
/// respecting UTF-8 character boundaries, and re-encodes the result.
fn field_split_with_raw_byte_markers(value: &str, ifs: &str, list: bool) -> Vec<String> {
    use crate::executor::substitution_metadata::{
        decode_raw_byte_markers, decode_split_value_with_protocol,
        encode_split_field_with_protocol, SplitByteOrigin, RAW_BYTE_MARKER_ESCAPE,
    };

    // Decode both sides to raw bytes while keeping bare-protocol provenance
    // (`Glue` for bare IFS_GLUE, `BareCarrier` for bare CTLESC/protocol chars,
    // `Data` for pair-encoded payload bytes — rubash#3004, rubash#4276).
    let (value_bytes, value_origins) = decode_split_value_with_protocol(value);
    let ifs_bytes =
        if char::from_u32(RAW_BYTE_MARKER_ESCAPE).is_some_and(|sentinel| ifs.contains(sentinel)) {
            decode_raw_byte_markers(ifs.as_bytes())
        } else {
            ifs.as_bytes().to_vec()
        };

    // Build the IFS character list: each entry is a byte sequence for one
    // IFS character (1 byte for ASCII, 1-4 bytes for UTF-8 multibyte).
    let ifs_chars = split_into_chars(&ifs_bytes);
    let ifs_is_whitespace =
        |bytes: &[u8]| bytes.len() == 1 && matches!(bytes[0], b' ' | b'\t' | b'\n');

    let mut fields: Vec<(Vec<u8>, Vec<SplitByteOrigin>)> = Vec::new();
    let mut current_bytes: Vec<u8> = Vec::new();
    let mut current_origins: Vec<SplitByteOrigin> = Vec::new();
    let mut index = 0;

    while index < value_bytes.len() {
        // IFS_GLUE protection marker: next byte is literal data, not a
        // separator. Only a byte the transport carried as a BARE marker
        // char is protocol (`Glue`); a pair-payload 0x1C is `Data` and
        // falls through to the ordinary IFS/data handling below (rubash#3004).
        if value_origins[index] == SplitByteOrigin::Glue {
            index += 1;
            if index < value_bytes.len() {
                current_bytes.push(value_bytes[index]);
                let next_origin = if value_origins[index] == SplitByteOrigin::QuotedNull {
                    SplitByteOrigin::QuotedNull
                } else {
                    SplitByteOrigin::Data
                };
                current_origins.push(next_origin);
                index += 1;
            }
            continue;
        }
        // Live protocol carrier (e.g. bare CTLESC \x11 from quoted glob
        // protection): never an IFS separator, and keeps BareCarrier origin
        // so re-encoding emits it bare for downstream glob/dequote (rubash#4276).
        if matches!(
            value_origins[index],
            SplitByteOrigin::BareCarrier | SplitByteOrigin::QuotedNull
        ) {
            current_bytes.push(value_bytes[index]);
            current_origins.push(value_origins[index]);
            index += 1;
            continue;
        }

        // Try to parse a UTF-8 character starting here.
        let char_len = utf8_char_len(&value_bytes[index..]);
        let char_bytes = &value_bytes[index..index + char_len];

        // Check if this character matches any IFS character.
        let matched_ifs = ifs_chars.iter().find(|ifs_char| {
            ifs_char.len() == char_bytes.len() && ifs_char.as_slice() == char_bytes
        });

        if let Some(matched) = matched_ifs {
            let whitespace = ifs_is_whitespace(matched);
            let had_word = !current_bytes.is_empty();
            let leading_list = list && index == 0;
            if had_word || !whitespace {
                fields.push((
                    std::mem::take(&mut current_bytes),
                    std::mem::take(&mut current_origins),
                ));
            }
            index += char_len;
            // subst.c:3224-3248 list_string skips adjacent IFS whitespace
            // after either kind of separator. Only a whitespace delimiter
            // after a word also absorbs one byte of a following separator.
            while index < value_bytes.len()
                && value_origins[index] == SplitByteOrigin::Data
                && ifs_is_whitespace(&value_bytes[index..=index])
                && ifs_bytes.contains(&value_bytes[index])
            {
                index += 1;
            }
            if whitespace
                && (had_word || leading_list)
                && value_origins.get(index) == Some(&SplitByteOrigin::Data)
            {
                let len = utf8_char_len(&value_bytes[index..]);
                let next = &value_bytes[index..index + len];
                if ifs_chars.iter().any(|sep| sep.as_slice() == next) {
                    fields.resize_with(fields.len() + len - 1, Default::default);
                    index += len;
                }
            }
            continue;
        }

        // Not a separator: add this character to the current field.
        current_bytes.extend_from_slice(char_bytes);
        current_origins.extend_from_slice(&value_origins[index..index + char_len]);
        index += char_len;
    }

    fields.push((current_bytes, current_origins));

    // Drop trailing empty field from a trailing non-whitespace separator.
    if fields.last().is_some_and(|(f, _)| f.is_empty()) && fields.len() > 1 {
        fields.pop();
    }

    fields
        .into_iter()
        .map(|(bytes, origins)| encode_split_field_with_protocol(&bytes, &origins))
        .collect()
}

/// IFS splitting under single-byte locale semantics (rubash#2819): the
/// byte-domain twin of the char-domain branches in
/// field_split_values_with_ifs. Value and IFS are decoded to bytes with
/// glue provenance exactly as in field_split_with_raw_byte_markers,
/// separator membership is per BYTE (GNU's ifs_cmap when
/// MB_CUR_MAX == 1), the three field shapes (whitespace-only / mixed /
/// non-whitespace) mirror their char-domain counterparts step for step,
/// and fields are re-encoded to storage text — a field whose bytes form
/// valid UTF-8 re-forms its characters, a split multibyte character
/// stays as raw-byte markers. Re-encoding goes through the canonical
/// storage encoder (substitution_metadata::bytes_to_shell_text), the
/// same one field_split_with_raw_byte_markers uses since
/// rubash#3103/#3115: carrier bytes are pair-tagged again rather than
/// emitted bare, so a field's data bytes are never re-read as protocol
/// by char-domain consumers downstream.
fn field_split_values_with_ifs_bytes(value: &str, ifs: &str) -> Vec<String> {
    use crate::executor::substitution_metadata::{
        decode_raw_byte_markers, decode_split_value_with_protocol,
        encode_split_field_with_protocol, SplitByteOrigin, RAW_BYTE_MARKER_ESCAPE,
    };

    let (value_bytes, value_origins) = decode_split_value_with_protocol(value);
    let ifs_bytes =
        if char::from_u32(RAW_BYTE_MARKER_ESCAPE).is_some_and(|sentinel| ifs.contains(sentinel)) {
            decode_raw_byte_markers(ifs.as_bytes())
        } else {
            ifs.as_bytes().to_vec()
        };

    let mut ifs_set = [false; 256];
    for byte in &ifs_bytes {
        ifs_set[*byte as usize] = true;
    }
    let is_ws_byte = |byte: u8| matches!(byte, b' ' | b'\t' | b'\n');
    let ifs_has_ws = ifs_bytes.iter().any(|byte| is_ws_byte(*byte));
    let ifs_all_ws = !ifs_bytes.is_empty() && ifs_bytes.iter().all(|byte| is_ws_byte(*byte));

    let mut fields: Vec<(Vec<u8>, Vec<SplitByteOrigin>)> = Vec::new();
    let mut current: Vec<u8> = Vec::new();
    let mut current_origins: Vec<SplitByteOrigin> = Vec::new();
    let mut index = 0;
    // Consume a glue marker (`Glue`) or live protocol carrier (`BareCarrier`)
    // at `index`: neither is ever an IFS separator.
    macro_rules! take_protocol {
        () => {
            if value_origins[index] == SplitByteOrigin::Glue {
                index += 1;
                if index < value_bytes.len() {
                    current.push(value_bytes[index]);
                    let next_origin = if value_origins[index] == SplitByteOrigin::QuotedNull {
                        SplitByteOrigin::QuotedNull
                    } else {
                        SplitByteOrigin::Data
                    };
                    current_origins.push(next_origin);
                    index += 1;
                }
                true
            } else if matches!(
                value_origins[index],
                SplitByteOrigin::BareCarrier | SplitByteOrigin::QuotedNull
            ) {
                current.push(value_bytes[index]);
                current_origins.push(value_origins[index]);
                index += 1;
                true
            } else {
                false
            }
        };
    }

    if ifs_all_ws {
        while index < value_bytes.len() {
            if take_protocol!() {
                continue;
            }
            let byte = value_bytes[index];
            if ifs_set[byte as usize] {
                if !current.is_empty() {
                    fields.push((
                        std::mem::take(&mut current),
                        std::mem::take(&mut current_origins),
                    ));
                }
            } else {
                current.push(byte);
                current_origins.push(SplitByteOrigin::Data);
            }
            index += 1;
        }
        if !current.is_empty() {
            fields.push((current, current_origins));
        }
    } else if ifs_has_ws {
        while index < value_bytes.len() {
            if take_protocol!() {
                continue;
            }
            let byte = value_bytes[index];
            if !ifs_set[byte as usize] {
                current.push(byte);
                current_origins.push(SplitByteOrigin::Data);
                index += 1;
                continue;
            }
            if is_ws_byte(byte) {
                while index < value_bytes.len()
                    && value_origins[index] == SplitByteOrigin::Data
                    && ifs_set[value_bytes[index] as usize]
                    && is_ws_byte(value_bytes[index])
                {
                    index += 1;
                }
                if index < value_bytes.len()
                    && value_origins[index] == SplitByteOrigin::Data
                    && !is_ws_byte(value_bytes[index])
                    && ifs_set[value_bytes[index] as usize]
                {
                    continue;
                }
                if !current.is_empty() {
                    fields.push((
                        std::mem::take(&mut current),
                        std::mem::take(&mut current_origins),
                    ));
                }
                continue;
            }
            fields.push((
                std::mem::take(&mut current),
                std::mem::take(&mut current_origins),
            ));
            index += 1;
            while index < value_bytes.len()
                && value_origins[index] == SplitByteOrigin::Data
                && ifs_set[value_bytes[index] as usize]
                && is_ws_byte(value_bytes[index])
            {
                index += 1;
            }
        }
        if !current.is_empty() {
            fields.push((current, current_origins));
        }
    } else {
        while index < value_bytes.len() {
            if take_protocol!() {
                continue;
            }
            let byte = value_bytes[index];
            if ifs_set[byte as usize] {
                fields.push((
                    std::mem::take(&mut current),
                    std::mem::take(&mut current_origins),
                ));
                index += 1;
                continue;
            }
            current.push(byte);
            current_origins.push(SplitByteOrigin::Data);
            index += 1;
        }
        fields.push((current, current_origins));
        if fields.last().is_some_and(|(field, _)| field.is_empty()) && fields.len() > 1 {
            fields.pop();
        }
    }

    fields
        .into_iter()
        .map(|(bytes, origins)| encode_split_field_with_protocol(&bytes, &origins))
        .collect()
}

/// Split a byte sequence into individual characters (UTF-8 aware).
/// Invalid UTF-8 bytes are treated as single-byte characters.
fn split_into_chars(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut chars = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        let len = utf8_char_len(&bytes[index..]);
        chars.push(bytes[index..index + len].to_vec());
        index += len;
    }
    chars
}

/// Return the length (in bytes) of the UTF-8 character starting at the
/// beginning of `bytes`. Invalid bytes are treated as 1-byte characters.
fn utf8_char_len(bytes: &[u8]) -> usize {
    if bytes.is_empty() {
        return 0;
    }
    let first = bytes[0];
    if first < 0x80 {
        1
    } else if first & 0xE0 == 0xC0 {
        2.min(bytes.len())
    } else if first & 0xF0 == 0xE0 {
        3.min(bytes.len())
    } else if first & 0xF8 == 0xF0 {
        4.min(bytes.len())
    } else {
        1
    }
}

pub(super) fn field_split_values_with_ifs(value: &str, ifs: Option<&str>) -> Vec<String> {
    split_expansion(value, ifs, false)
}

// subst.c:12154 expand_word_internal passes quoted=1 to list_string
// for joined lists, suppressing its initial whitespace trim.
fn split_expansion(value: &str, ifs: Option<&str>, list: bool) -> Vec<String> {
    // GNU word splitting (subst.c:12377 word_split) of an empty expansion
    // result yields NO field, whatever IFS holds: the trailing-field
    // emission below is driven by consumed delimiters, and an empty
    // string contains none (rubash#1715: `IFS=:; v=''; for x in $v`
    // must iterate zero times). The whitespace and empty-IFS branches
    // already encode this; the non-whitespace and raw-byte-marker
    // branches manufactured one empty field from the unconditional
    // final push.
    if value.is_empty() {
        return Vec::new();
    }
    // GNU W_SPLITSPACE (command.h:79 → subst.c:11535 accumulate →
    // subst.c:12103-12107): an unquoted $*/$@ piece produced while IFS was
    // set-but-null marks the whole word to split on spaces — " " whenever
    // IFS is set at split time (a mid-word ${IFS:=...} bind does not move
    // the charset), " \t\n" when unset — instead of the current IFS value.
    if crate::executor::markers::contains_split_on_spaces_sentinel(value) {
        let cleaned = crate::executor::markers::strip_split_on_spaces_sentinel(value);
        let charset = if ifs.is_some() { " " } else { " \t\n" };
        return field_split_values_with_ifs(&cleaned, Some(charset));
    }
    let Some(ifs) = ifs else {
        return split_ifs_whitespace(value, " \t\n");
    };
    if ifs.is_empty() {
        // An empty IFS disables field splitting, not empty-field removal:
        // GNU expand_word_list_internal (subst.c:13219) contributes no
        // field at all for an unquoted expansion that produces nothing
        // (`IFS='' ; for v in 1 a $x` iterates twice when x is unset).
        // The word still goes through GNU's final dequote
        // (subst.c:4807 dequote_string), so the IFS_GLUE / ANSI_C_IFS_GUARD
        // protection pairs — which only a running splitter consumes —
        // must be stripped here rather than leak into the emitted field
        // (`IFS=''; X='X Y'; recho ${0+ "$X" }` is ` X Y `, never
        // ` X\x1c Y `).
        return if value.is_empty() {
            Vec::new()
        } else {
            vec![crate::executor::markers::strip_ansi_c_ifs_guard(
                &value.replace(crate::executor::markers::IFS_GLUE, ""),
            )]
        };
    }

    // Bash defines IFS whitespace narrowly as space, tab, and newline.
    // Other Unicode whitespace remains data unless explicitly listed in IFS.
    if ifs == " \t\n" {
        return split_ifs_whitespace(value, ifs);
    }

    // rubash#2819: under a single-byte locale GNU's separator membership
    // is per byte — string_extract_verbatim (subst.c:1148) matches whole
    // characters via wcschr only in a multibyte locale; with
    // MB_CUR_MAX == 1 membership is the per-byte ifs_cmap setifs builds,
    // so a multibyte IFS character separates on EACH of its bytes. The
    // branches above are locale-invariant (unset/empty IFS, default
    // whitespace IFS: no byte >= 0x80 can equal 0x20/0x09/0x0A). Route
    // every other single-byte-locale split to the byte-domain twin; the
    // multibyte-locale paths below are untouched.
    if !crate::locale::is_multi_byte_active() {
        return field_split_values_with_ifs_bytes(value, ifs);
    }

    // When the value or IFS contains raw-byte markers (multibyte chars
    // stored as U+E000 + U+E0xx pairs), char-level `ifs.contains(ch)` would
    // falsely match the marker sentinel. Decode to bytes and split at the
    // byte level while respecting UTF-8 character boundaries, matching GNU
    // subst.c:1210-1240 (mbrtowc + wcschr against the IFS wchar list).
    if char::from_u32(crate::executor::substitution_metadata::RAW_BYTE_MARKER_ESCAPE)
        .is_some_and(|sentinel| value.contains(sentinel) || ifs.contains(sentinel))
    {
        return field_split_with_raw_byte_markers(value, ifs, list);
    }

    if ifs.chars().all(is_ifs_whitespace) {
        return split_ifs_whitespace(value, ifs);
    }

    if ifs.chars().any(is_ifs_whitespace) {
        return split_mixed_ifs(value, ifs, list);
    }

    // Non-whitespace IFS: every separator produces a field. Bash keeps leading
    // and internal empty fields (`IFS=:; set -- :a::b`) and drops only the
    // final empty field produced by a trailing delimiter.
    // \x1c marks literal IFS characters that must not be split (GNU CTLESC:
    // literal word characters are marked during expansion, only expansion
    // results are eligible for IFS splitting).
    let chars: Vec<char> = value.chars().collect();
    let ifs_units = parse_ifs_units(ifs);
    let mut fields: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == crate::executor::markers::IFS_GLUE {
            // Protected literal character — add next logical unit to current field
            index += 1;
            if index < chars.len() {
                let (unit, step) = next_ifs_unit(&chars, index);
                push_ifs_unit(&mut current, unit);
                index += step;
            }
            continue;
        }
        let (unit, step) = next_ifs_unit(&chars, index);
        if ifs_units.contains(&unit) {
            fields.push(std::mem::take(&mut current));
            index += step;
            continue;
        }
        push_ifs_unit(&mut current, unit);
        index += step;
    }
    fields.push(current);
    if fields.last().is_some_and(|field| field.is_empty()) && fields.len() > 1 {
        fields.pop();
    }
    fields
}

pub(super) fn field_split_array_values_with_ifs(
    values: Vec<String>,
    ifs: Option<&str>,
) -> Vec<String> {
    // GNU hands the element list to the standard field splitter as ONE
    // string joined with the first IFS character (the model
    // string_list_dollar_at documents at subst.c:2957 and that
    // field_split_positional_values_with_ifs already implements for
    // $@): junction empties then fall out of the single-string rules.
    // Splitting each element independently and concatenating miscounts
    // exactly at the junctions (rubash#1714): a delimiter-only element
    // `:` under IFS=: must contribute TWO empty fields (it is two
    // adjacent separators in the joined string), an empty element
    // between neighbors contributes one, and a leading empty element
    // survives while a trailing one drops.
    if ifs.is_some_and(|ifs| ifs.is_empty()) {
        // Null IFS: no field splitting — one word per element, but an
        // entirely empty element contributes no field at all (measured
        // GNU 5.3.20: `IFS=''; arr=('' x); set -- ${arr[@]}` -> 1 word).
        return values
            .into_iter()
            .filter(|value| !value.is_empty())
            .collect();
    }
    let separator = first_ifs_separator(ifs);
    let joined = values.join(&separator);
    split_expansion(&joined, ifs, true)
}

pub(super) fn field_split_positional_values_with_ifs(
    values: Vec<String>,
    ifs: Option<&str>,
) -> Vec<String> {
    // GNU subst.c:2957 string_list_dollar_at: an UNQUOTED `$@`/`$*` joins
    // the parameters into ONE string using the first IFS character (a space
    // when IFS is unset) and hands that string to the standard field
    // splitter. The joined-string model is what makes the empty-field rules
    // fall out: an empty parameter between neighbors is just two adjacent
    // separators, yielding exactly one empty field; trailing empty fields
    // drop like any IFS split; a lone empty parameter joins to "" and
    // expands to zero fields. Probes 2026-09-27 (GNU 5.3.0): `set -- a ""
    // b; set -- $@` -> 3 fields [a][][b]; `set -- a ""` -> 1; `set -- ""
    // ""` -> 0; IFS=,: `set -- "a:" "" ":b"` -> 5 [a][][][][b].
    if ifs.is_some_and(|ifs| ifs.is_empty()) {
        // Posix interp 888 (IFS null): no field splitting — one word per
        // parameter (callers already special-case the plain `$*`/`${*}`
        // spellings the same way), but an entirely empty parameter
        // contributes no word (rubash#1714; measured GNU 5.3.20:
        // `IFS=''; set -- '' x ' y '; set -- $@` -> 2 words [x][ y ]).
        return values
            .into_iter()
            .filter(|value| !value.is_empty())
            .collect();
    }
    let separator = first_ifs_separator(ifs);
    let joined = values.join(&separator);
    split_expansion(&joined, ifs, true)
}

pub(super) fn word_is_unquoted_array_list_expansion(word: &str) -> bool {
    if word.starts_with('"') || word.starts_with('\'') || word.starts_with(STORAGE_WORD_PREFIX) {
        return false;
    }

    let Some(inner) = crate::executor::parameter_ops::whole_word_braced_parameter_body(word) else {
        return false;
    };
    let name = inner.split_once(':').map_or(inner, |(name, _)| name);
    let name = parse_parameter_transform(name)
        .map(|(name, _)| name)
        .or_else(|| parse_indirect_pattern_removal(name).map(|(name, _, _)| name))
        .or_else(|| parse_parameter_replacement(name).map(|(name, _, _, _)| name))
        .or_else(|| parse_parameter_case_mod(name).map(|(name, _, _)| name))
        .unwrap_or(name);
    name.ends_with("[@]") || name.ends_with("[*]")
}

/// GNU arrayfunc.c:557 expand_compound_array_assignment sends every
/// non-W_NOGLOB element word of a compound array assignment through the real
/// pathname expansion (subst.c glob_vector / unquoted_glob_pattern_p rules):
/// nullglob removes an unmatched word, failglob aborts the whole
/// assignment, and slash-bearing patterns match path components. The
/// previous hand-rolled `read_dir(".")` matcher returned `None` on no
/// match, so callers stored the literal pattern and nullglob could never
/// empty a list (niubash #121).
pub(super) fn pathname_expand_array_token<S: BuildHasher>(
    token: &str,
    env_vars: &HashMap<String, String, S>,
    cwd: &std::path::Path,
) -> crate::executor::glob::PathnameExpansion {
    crate::executor::glob::pathname_expand_word(token, env_vars, cwd, &[])
}

/// GNU arrayfunc.c quote_array_assignment_chars (arrayfunc.c:1107+) marks
/// `[subscript]=value` / `[subscript]+=value` compound words W_NOGLOB: they
/// are assignment words, not pathname patterns, so `[0]=nope-*` keeps its
/// literal element even under nullglob/failglob. Field-split products are
/// plain words again and do glob (array19.sub stores "[2]=2]" literally as
/// an element, not an assignment), so callers only consult this for the
/// original token.
fn token_is_subscript_assignment(token: &str) -> bool {
    if let Some((left, _)) = token.split_once('=') {
        if array_assignment_has_subscript(left) {
            return true;
        }
    }
    if let Some((left, _)) = token.split_once("+=") {
        if array_assignment_has_subscript(left) {
            return true;
        }
    }
    false
}

/// (start, length) of the first compound-element assignment operator
/// (`=' or `+=') that GNU would recognize, as BYTE offsets into `token`:
/// read_token_word builds each element with the quote-aware `[...]'
/// subscript span (parse.y:5635-5651, parse_matched_pair P_ARRAYSUB), so
/// an `=' INSIDE that span or inside quotes is word data
/// (`[ "a]=b" ]' is one plain element — the old plain split_once misread
/// it as subscript ` "a' and the storage silently dropped it, rubash#391).
/// Hoisted quote sentinels (E307/E302) count as quotes.
fn compound_element_operator_offset(token: &str) -> Option<(usize, usize)> {
    let dq: char = crate::executor::markers::ASSIGN_DATA_DQUOTE;
    let sq: char = crate::executor::markers::ASSIGN_HOISTED_SQUOTE;
    let chars: Vec<char> = token.chars().collect();
    let shadow: Vec<char> = chars
        .iter()
        .map(|c| match c {
            c if *c == sq => '\'',
            c if *c == dq => '"',
            other => *other,
        })
        .collect();
    // Byte offset of each char index (the sentinels differ in width from
    // the quotes they shadow).
    let mut byte_offsets = Vec::with_capacity(chars.len() + 1);
    let mut acc = 0usize;
    for c in &chars {
        byte_offsets.push(acc);
        acc += c.len_utf8();
    }
    byte_offsets.push(acc);
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut index = 0usize;
    // A leading subscript span: the operator can only sit after its closer.
    if shadow.first() == Some(&'[') {
        if let Some(end) = crate::lexer::arraysub_span_len(&shadow) {
            index = end;
        }
    }
    while index < shadow.len() {
        let ch = shadow[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        match ch {
            '\\' if !single => escaped = true,
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '+' if !single && !double && shadow.get(index + 1) == Some(&'=') => {
                return Some((byte_offsets[index], "+=".len()));
            }
            '=' if !single && !double => {
                return Some((byte_offsets[index], "=".len()));
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// Restores the lexer carrier bytes (\x14 backslash, \x17 single quote,
/// \x18 double quote, \x1f `$`, \x1a backtick, ANSI-C quote markers) that
/// survive into raw assignment tokens, after operator-level quote removal
/// has consumed the structural quotes (niubash #103 follow-up).
fn restore_quote_carriers(value: &str) -> String {
    // The ANSI-C markers are registry-zone sentinels: a typed
    // `$'\uE010'`/`$'\uE011'` arrives as the escaped member of an E400
    // pair and is user data, so only BARE carriers restore and the pair
    // rides through verbatim for the boundary decode (rubash#840). C0
    // carriers stay plain replaces — typed C0 bytes never arrive bare
    // (they ride raw-byte marker pairs).
    crate::executor::markers::restore_bare_sentinels(
        &value
            .replace(DATA_DOLLAR, "$")
            .replace(crate::executor::markers::DATA_BACKTICK, "`")
            .replace(crate::executor::markers::DATA_BACKSLASH, "\\")
            .replace(crate::executor::markers::DATA_SQUOTE, "'")
            .replace(crate::executor::markers::DATA_DQUOTE, "\""),
        &[
            (crate::executor::markers::ANSI_C_QUOTE_MARKER, "'"),
            (crate::executor::markers::ANSI_C_DQUOTE_MARKER, "\""),
        ],
    )
}

/// Exactly-once decode for a compound element that carries spliced command
/// substitution output. protect_command_substitution_output (execution_misc)
/// maps the output's `$` to DATA_DOLLAR, a backtick to DATA_BACKTICK and a
/// backslash to PROTECTED_BACKSLASH so the walker never re-interprets them;
/// GNU's equivalent (subst.c:6682 read_comsub + comsub_shouldquote:6643)
/// protects only CTLESC/CTLNUL because the spliced bytes are never re-run
/// through parameter expansion. At the storage boundary the carriers must
/// come back as real characters (variables.c:3536 assign_in_env copies the
/// word into the value cell verbatim), or the literal `$`/backtick/backslash
/// bytes vanish from the stored element (issue #249: COMPREPLY=($(compgen -P
/// "$ "...)) dropped the prefix `$`). Control bytes travel as
/// U+E319<hex>; sentinel payloads (rubash#840) and decode here too.
fn finalize_comsub_element(value: &str) -> String {
    crate::executor::execution_misc::decode_command_substitution_payload(
        &crate::executor::execution_misc::restore_command_substitution_output(value),
    )
}

/// rubash#616 (plan Phase 1c): the decoded result of a compound `( ... )`
/// value, WITHOUT the render. Separating the render from the decode lets an
/// append-only write grow the canonical mirror in place instead of
/// re-rendering the whole array — what GNU does: assign_compound_array_list
/// (arrayfunc.c:700) appends each element to the ARRAY object
/// (`array_insert`, array.c:516; `last_ind = array_max_index(a) + 1`,
/// arrayfunc.c:743) and never re-serialises it.
pub(super) struct IndexedAppendOutcome {
    /// The complete post-write element map — GNU's ARRAY object contents — or
    /// `None` when `appended` fully describes the write (a pure append, or
    /// any write over a structured cell) and the caller can apply it without
    /// ever building the map.
    pub entries: Option<BTreeMap<usize, String>>,
    /// The elements a canonical mirror must grow by, ascending: those above
    /// `old_max`, or every element written when `entries` is `None`.
    pub appended: Vec<(usize, String)>,
    /// True when `entries` is `None`: the new array differs from the old one
    /// only by `appended`.
    pub appended_only: bool,
    /// rubash#631: the first element header whose negative subscript resolved
    /// before the array start. GNU reports `<word>: bad array subscript` for
    /// it and stops the scan (arrayfunc.c:804-809), so the caller must still
    /// store the elements above (they were inserted before the failure) and
    /// then fail the assignment with status 1. `None` on every other path.
    pub bad_subscript: Option<String>,
}

/// The case attribute a compound element bind must apply to each element
/// value it writes (GNU make_array_variable_value, arrayfunc.c:166 ->
/// make_variable_value, variables.c:2970-2986). Elements already stored
/// were converted when THEY were bound and are never rewritten by an
/// append, so the conversion hangs off `IndexedDecodeBase::insert` — the
/// one choke point every element written by a compound call passes
/// through (rubash#1618: `a+=(...)` skipped the conversion entirely;
/// rubash#1619: capcase was missing from the same paths).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ElementCase {
    None,
    Upper,
    Lower,
    Capitalize,
}

impl ElementCase {
    fn of(env_vars: &crate::shell::var_table::VarTable, name: &str) -> Self {
        if is_marked_var(env_vars, UPPERCASE_VARS, name) {
            ElementCase::Upper
        } else if is_marked_var(env_vars, LOWERCASE_VARS, name) {
            ElementCase::Lower
        } else if is_marked_var(env_vars, CAPCASE_VARS, name) {
            ElementCase::Capitalize
        } else {
            ElementCase::None
        }
    }

    fn apply(&self, value: String) -> String {
        match self {
            ElementCase::Upper => crate::locale::simple_uppercase(&value),
            ElementCase::Lower => crate::locale::simple_lowercase(&value),
            ElementCase::Capitalize => super::variable_state::capitalize_value(&value),
            ElementCase::None => value,
        }
    }
}

/// rubash#616 (plan Phase 1c): the array contents the compound scan decodes
/// against. GNU edits the ARRAY object in place — assign_compound_array_list
/// (arrayfunc.c:700) inserts each element and `array_max_index` + 1 is the
/// append slot (arrayfunc.c:743) — and never rebuilds it from the serialised
/// form. rubash therefore seeds from the structured cell, whose 1a
/// "complete or absent" invariant makes it the same element set as the
/// rendered mirror (see `Variables::indexed_array_cell`), and holds this
/// call's writes in `mutations`. An append-only `a+=(...)` then costs
/// O(elements appended) instead of O(array): the full map is built only when
/// the caller actually needs a render.
struct IndexedDecodeBase<'a> {
    /// The structured cell (GNU's ARRAY object) when the array has one.
    cell: Option<&'a BTreeMap<i64, String>>,
    /// Fallback: the mirror's elements, parsed once, when there is no cell
    /// (a fresh array, or a route whose cell was dropped).
    parsed: BTreeMap<usize, String>,
    /// Writes made by THIS call; the last write to an index wins.
    mutations: BTreeMap<usize, String>,
    /// Case conversion for THIS call's writes (see `ElementCase`).
    case: ElementCase,
}

impl IndexedDecodeBase<'_> {
    /// Highest index present, this call's writes included — GNU
    /// `array_max_index` (array.h:30-41, read at arrayfunc.c:743).
    fn max(&self) -> Option<usize> {
        let base = match self.cell {
            Some(cell) => cell
                .keys()
                .next_back()
                .and_then(|index| usize::try_from(*index).ok()),
            None => self.parsed.keys().next_back().copied(),
        };
        base.max(self.mutations.keys().next_back().copied())
    }

    fn get(&self, index: usize) -> Option<&String> {
        if let Some(value) = self.mutations.get(&index) {
            return Some(value);
        }
        match self.cell {
            Some(cell) => cell.get(&i64::try_from(index).ok()?),
            None => self.parsed.get(&index),
        }
    }

    fn is_empty(&self) -> bool {
        self.mutations.is_empty()
            && match self.cell {
                Some(cell) => cell.is_empty(),
                None => self.parsed.is_empty(),
            }
    }

    fn insert(&mut self, index: usize, value: String) {
        let value = self.case.apply(value);
        self.mutations.insert(index, value);
    }

    /// The elements added strictly above `old_max`, ascending.
    fn appended_above(&self, old_max: Option<usize>) -> Vec<(usize, String)> {
        let start = match old_max {
            Some(max) => std::ops::Bound::Excluded(max),
            None => std::ops::Bound::Unbounded,
        };
        self.mutations
            .range((start, std::ops::Bound::Unbounded))
            .map(|(index, value)| (*index, value.clone()))
            .collect()
    }

    /// Fold this call's writes into the full element map (the render input).
    fn materialize(self) -> BTreeMap<usize, String> {
        let mut entries = match self.cell {
            Some(cell) => cell
                .iter()
                .filter_map(|(index, value)| {
                    usize::try_from(*index)
                        .ok()
                        .map(|index| (index, value.clone()))
                })
                .collect(),
            None => self.parsed,
        };
        entries.extend(self.mutations);
        entries
    }
}

/// True when `token` is a field-split transport word whose fields are all
/// final data: no glob, brace, subscript, escape or carrier character, so
/// quote removal, pathname expansion and marker decoding are each the
/// identity on every field and only the split itself is left to do.
fn is_inert_field_transport(token: &str, ifs: Option<&str>) -> bool {
    let Some(body) = token.strip_prefix(crate::executor::markers::ARRAY_FIELD_SPLIT_MARKER) else {
        return false;
    };
    // The boundary set of split_indexed_tagged_token.
    let boundaries = match ifs {
        Some(ifs) if !ifs.is_empty() => ifs,
        _ => " \t\n",
    };
    for (ordinal, chunk) in body
        .split(crate::executor::markers::COMPOUND_EXPANSION_WS_TAG)
        .enumerate()
    {
        let mut chars = chunk.chars();
        if ordinal > 0 && !chars.next().is_some_and(|next| boundaries.contains(next)) {
            return false;
        }
        let field = chars.as_str();
        if field.is_empty() {
            continue;
        }
        // compound_field_split_transport wraps every field with
        // quote_compound_field_value; only the verbatim `"..."` form counts.
        let Some(inner) = field
            .strip_prefix('"')
            .and_then(|field| field.strip_suffix('"'))
        else {
            return false;
        };
        let inert = inner.chars().all(|ch| match ch {
            '*' | '?' | '[' | ']' | '\\' | '\'' | '"' | '$' | '`' | '(' | ')' | '{' | '}' => false,
            // The private use area holds the carrier registry.
            other if (0xE000..=0xF8FF).contains(&u32::from(other)) => false,
            '\t' | '\n' => true,
            other => !other.is_control(),
        });
        if !inert {
            return false;
        }
    }
    true
}

/// GNU assign_compound_array_list (arrayfunc.c:700+): builds the indexed
/// element map for a compound `( ... )` value. `cell` is the target's
/// structured cell when it has one (Phase 1c seed) — pass `None` to decode
/// against the mirror `current` alone, exactly as before. `Err(pattern)`
/// reports a failglob pathname-expansion failure on one element word: GNU
/// expand_compound_array_assignment (arrayfunc.c:557) aborts the whole
/// assignment then, leaving the target's previous binding untouched.
// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
pub(super) fn append_array_value(
    current: &str,
    cell: Option<&BTreeMap<i64, String>>,
    value: &str,
    name: &str,
    integer: bool,
    ifs: Option<&str>,
    env_vars: &crate::shell::var_table::VarTable,
    cwd: &std::path::Path,
) -> Result<IndexedAppendOutcome, String> {
    // A replacement (a=(...)) starts with a known empty base. Its
    // ordered mutations already are the complete result (arrayfunc.c:700
    // assign_compound_array_list). Keep populated += on the delta path.
    let empty_base = cell.is_none() && current == "()";
    let mut entries = IndexedDecodeBase {
        cell,
        parsed: if cell.is_some() || empty_base {
            BTreeMap::new()
        } else {
            indexed_array_entries(current)
        },
        mutations: BTreeMap::new(),
        // GNU make_variable_value (variables.c:2920-2986): the integer
        // branch preempts the case branch, so a variable carrying both
        // evaluates and never case-converts.
        case: if integer {
            ElementCase::None
        } else {
            ElementCase::of(env_vars, name)
        },
    };
    let old_max = entries.max();
    // An integer array rewrites EVERY element in the post-pass below, so even
    // a pure append there can change existing values and must not take the
    // append-only path.
    let mut appended_only = !integer;
    let mut next_index = old_max.map(|index| index + 1).unwrap_or(0);
    // rubash#631: the first element header whose negative subscript resolved
    // before the array start. GNU reports `bad array subscript` for it and
    // stops the scan (arrayfunc.c:804-809), with the elements it already
    // inserted still in place, then fails the assignment.
    let mut bad_subscript: Option<String> = None;
    // Bash appends `arr+=str` (no parens) to arr[0] for any array, not just
    // integer arrays; `arr+=(x y)` appends new elements.
    let scalar_append = !value.starts_with('(');
    let brace_expand = crate::builtins::set::shell_option_enabled(env_vars, "braceexpand");
    if crate::executor::assignment_expansion::dbg_aav_enabled() {
        eprintln!("[AAV] value={value:?}");
    }
    // GNU arrayfunc.c:700 assign_compound_array_list starts at zero
    // for a replacement. With only ordinary words separated by spaces,
    // splitting, brace/glob expansion and dequoting are all identities.
    // Build the final map directly, without either intermediate token list.
    if empty_base && !integer && entries.case == ElementCase::None {
        if let Some(body) = value.strip_prefix('(').and_then(|v| v.strip_suffix(')')) {
            if body
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b" _.-".contains(&b))
            {
                for (index, field) in body.split_ascii_whitespace().enumerate() {
                    entries.insert(index, field.to_owned());
                }
                return Ok(IndexedAppendOutcome {
                    entries: Some(entries.mutations),
                    appended: Vec::new(),
                    appended_only: false,
                    bad_subscript: None,
                });
            }
        }
    }
    // An unquoted expansion's glued fields that hold nothing any later pass
    // acts on stay ONE token here and are stored straight from its slices
    // below, instead of being re-split and then re-scanned field by field.
    let mut tokens = Vec::new();
    for token in array_assignment_tokens(value) {
        if !scalar_append && is_inert_field_transport(&token, ifs) {
            tokens.push((true, token));
            continue;
        }
        for token in split_indexed_tagged_token(&token, ifs) {
            if brace_expand && !token.contains("${") && !token.contains('=') {
                let words = crate::expand::braces::expand_braces(&token);
                tokens.extend(words.into_iter().map(|token| (false, token)));
            } else {
                tokens.push((false, token));
            }
        }
    }
    let plain_compound = !scalar_append && !integer && entries.case == ElementCase::None;
    for (inert_fields, mut token) in tokens {
        if inert_fields {
            // Every chunk after the first starts with the separator that
            // followed its U+E309 tag.
            let body = &token[crate::executor::markers::ARRAY_FIELD_SPLIT_MARKER.len_utf8()..];
            for (ordinal, chunk) in body
                .split(crate::executor::markers::COMPOUND_EXPANSION_WS_TAG)
                .enumerate()
            {
                let mut chars = chunk.chars();
                if ordinal > 0 {
                    chars.next();
                }
                let field = chars.as_str();
                if !field.is_empty() {
                    // Drop the transport's surrounding quotes.
                    entries.insert(next_index, field[1..field.len() - 1].to_string());
                    next_index += 1;
                }
            }
            continue;
        }
        // Field and brace preprocessing is complete. For one whole quoted
        // literal without any shell operators or carriers, the only work
        // left by expand_compound_array_assignment (arrayfunc.c:557-610)
        // is removing the outer quotes. Reuse its owned buffer and bind
        // at the normal sequential index (assign_compound_array_list).
        // A scalar append already carries final data, including any quotes.
        if plain_compound && storage::plain_quoted_member(&token).is_some() {
            token.truncate(token.len() - 1);
            token.remove(0);
            entries.insert(next_index, token);
            next_index += 1;
            continue;
        }
        // A scalar append (`arr+=word`, no parens) is not a compound list
        // at all: GNU binds the one expanded word to element 0 verbatim
        // (expand_string_assignment, subst.c:4345 — no pathname expansion;
        // the [subscript]= element grammar exists only inside
        // assign_compound_array_list, arrayfunc.c:700, which is entered
        // solely for parenthesized values). There is no GNU `arr+=[sub]=v`
        // form — the bracket text is literal appendage. Scalar tokens
        // therefore skip both the glob branch and the element-operator
        // branch below and reach the element-0 append tail.
        // GNU ordering: quote_array_assignment_chars already marked
        // [subscript]=value words W_NOGLOB, so pathname expansion applies
        // only to ordinary element words (niubash #121).
        // Field-split and storage-marked tokens are not words yet: their
        // tag and quoting are serialization, so globbing them here matches
        // nothing and nullglob/failglob would drop the element. Their arms
        // below decode first and then glob.
        let transport =
            token.starts_with(ARRAY_FIELD_SPLIT_MARKER) || token.starts_with(STORAGE_WORD_PREFIX);
        if !scalar_append && !transport && !token_is_subscript_assignment(&token) {
            // GNU expand_compound_array_assignment (arrayfunc.c:574+610)
            // re-parses the element text, so its quote characters are
            // operators: quoted spans protect their own characters while
            // an unquoted glob segment still expands
            // (`arr=("dir"/*.txt)` stores the matches).
            let glob_word = crate::executor::glob::compound_element_glob_pattern(&token);
            match crate::executor::glob::pathname_expand_word(&glob_word, env_vars, cwd, &[]) {
                crate::executor::glob::PathnameExpansion::Matches(matches) => {
                    for value in matches {
                        entries.insert(next_index, value);
                        next_index += 1;
                    }
                    continue;
                }
                crate::executor::glob::PathnameExpansion::NoMatch => {}
                crate::executor::glob::PathnameExpansion::Fail(pattern) => {
                    return Err(pattern);
                }
            }
        }

        let element_operator = if scalar_append {
            None
        } else {
            compound_element_operator_offset(&token)
        };
        if let Some((op_start, op_len)) = element_operator {
            let left = &token[..op_start];
            let rhs = &token[op_start + op_len..];
            let resolved = array_assignment_index(left, entries.max(), env_vars);
            if let ArrayAssignmentIndex::NegativeOutOfRange = resolved {
                // GNU arrayfunc.c:804-809: `ind` is still below zero after
                // the count-back at :802-803 (or the array is empty, so
                // there is nothing to count back from), so err_badarraysub
                // reports the whole element word, `any_failed` is counted
                // and the scan breaks. The elements written above stay
                // stored (arrayfunc.c:768-772 inserts as it scans).
                bad_subscript = Some(token.clone());
                break;
            }
            if op_len == 2 {
                // `[sub]+=' append form.
                if let ArrayAssignmentIndex::Index(index) = resolved {
                    let current = entries.get(index).cloned().unwrap_or_default();
                    let rhs = finalize_comsub_element(&dequote_compound_element_rhs(rhs));
                    let value = if integer {
                        // GNU make_array_variable_value (arrayfunc.c:173-195) with
                        // ASS_APPEND: both operands go through make_variable_value
                        // → evalexp (variables.c:2920-2946), the full evaluator.
                        (eval_conditional_arith_value(&current, env_vars).unwrap_or(0)
                            + eval_conditional_arith_value(&rhs, env_vars).unwrap_or(0))
                        .to_string()
                    } else {
                        append_scalar_value(&current, &rhs)
                    };
                    if old_max.is_some_and(|max| index <= max) {
                        appended_only = false;
                    }
                    entries.insert(index, value);
                    next_index = index + 1;
                    continue;
                }
                if array_assignment_has_subscript(left) {
                    continue;
                }
            } else if let ArrayAssignmentIndex::Index(index) = resolved {
                let decoded = finalize_comsub_element(&dequote_compound_element_rhs(rhs));
                if old_max.is_some_and(|max| index <= max) {
                    appended_only = false;
                }
                entries.insert(index, decoded);
                next_index = index + 1;
                continue;
            } else if array_assignment_has_subscript(left) {
                continue;
            }
        }

        let command_subst_token = token.starts_with("\"$(") && token.ends_with('"');
        // A compound word quoted with EITHER quote family stays one element
        // ('a b' and "a b" each store a single element; only unquoted
        // whitespace splits). Mirrors the declare storage copy. The check
        // must be a real full-span scan, not starts_with+ends_with: GNU
        // dequote_string (subst.c:4807) removes EVERY quote pair, so a
        // mixed token like 'x'a"b"y' dequotes to xa"by — its first quote
        // closes mid-word and the tail is unquoted. Treating it as fully
        // quoted skipped quote removal and stored x'a"b"y' (issue #109
        // nested-quoting class).
        let quoted_token = token_is_fully_quoted(&token) && !command_subst_token;
        if let Some(token) = token.strip_prefix(ARRAY_FIELD_SPLIT_MARKER) {
            let token = unquote_storage_value(token);
            match pathname_expand_array_token(&token, env_vars, cwd) {
                crate::executor::glob::PathnameExpansion::Matches(matches) => {
                    for value in matches {
                        entries.insert(next_index, value);
                        next_index += 1;
                    }
                }
                crate::executor::glob::PathnameExpansion::NoMatch => {
                    entries.insert(
                        next_index,
                        finalize_comsub_element(&crate::executor::markers::dequote_ctlesc_pairs(
                            &token,
                        )),
                    );
                    next_index += 1;
                }
                crate::executor::glob::PathnameExpansion::Fail(pattern) => {
                    return Err(pattern);
                }
            }
            continue;
        }
        // GNU field splitting for compound assignment tokens: only
        // whitespace OUTSIDE quote pairs splits a field. `'a b'` is one
        // element, and so is `'a b'c` -- the quoted span continues the
        // same field after the closing quote (array6.sub
        // a2=(-iname 'abc -iname 'def) stores (-iname, "abc -iname def")).
        let split_needed = token_has_unquoted_whitespace(&token);
        // A token is "partially quoted" only if it contains an UNESCAPED
        // quote character. A `\"` from ANSI-C decoding ($'a"b') is data,
        // not a quote operator, so it must not trigger the
        // remove_shell_quotes path (issue #109: x=($'a"b') stored "ab"
        // instead of "a\"b").
        let partially_quoted = !quoted_token && has_unescaped_quote(&token);
        // GNU order (niubash #103 follow-up): quote removal on the raw
        // token, then restore the lexer carrier bytes, then unquote the
        // storage escaping. Unquoting first collapsed `x=(q\"q)` to `qq`
        // and left raw 0x18 carrier bytes in stored elements.
        //
        // scalar_append (`arr+=word`, no parens): the value arriving here
        // is the assignment pipeline's FINAL expansion result —
        // expand_string_assignment (subst.c:4345) already performed the one
        // dequote and the rubash#218 ASSIGN_EXPANSION_BACKSLASH restore
        // turned expansion backslashes back into real data bytes. GNU
        // appends that text to element 0 (variables.c assign_array_element
        // path) without any further quote removal, so a second
        // unquote_storage_value pass re-read the data backslashes as
        // escape syntax and ate them (`symbols+=$REPLY'⚡'` with
        // REPLY='\[\e[33m\]' stored `[e[33m]⚡`, rubash#288).
        // rubash#4195: a partially quoted element's quote removal is
        // the ONE dequote pass GNU performs (arrayfunc.c:610) — the
        // composition dequote_compound_element_rhs owns for [sub]=
        // elements (the rubash#288 fix for this same shape). The old
        // composition ran unquote_stored_element_value on top of the
        // remove_shell_quotes output: the dequote walk already
        // resolved every live escape, so each surviving `\` is
        // quoted-span data, and the second pass re-read it as escape
        // syntax and ate it (`a=('\''x)` stored `x`, not `\x`).
        let dequote_only = !scalar_append
            && partially_quoted
            && !(token.starts_with("$'") && token.ends_with('\''))
            && !token.starts_with(STORAGE_WORD_PREFIX);
        let token = if scalar_append {
            token
        } else if dequote_only {
            dequote_compound_element_rhs(&token)
        } else {
            token
        };
        let token = if scalar_append || dequote_only {
            token
        } else {
            // A whole-token `$'...'` here is the compound walker's own
            // serialization of an expansion result (or a storage-form
            // element): it is final data, so decode it plain instead of
            // through the transport arm that re-marks decoded blanks with
            // the U+E401 guard (rubash#1505).
            crate::executor::unquote_stored_element_value(&token)
        };
        // GNU dequote_string (subst.c:4807) strips the CTLESC pairs from
        // every word pathname expansion did not consume, so a stored
        // element keeps the quoted `*` as plain data (`("p"/"*z")` stores
        // `p/*z`, not a \x11 carrier pair).
        let token = crate::executor::markers::dequote_ctlesc_pairs(&token);
        if let Some(expanded_array) = token.strip_prefix(STORAGE_WORD_PREFIX) {
            for value in field_split_values_with_ifs(expanded_array, ifs) {
                match pathname_expand_array_token(&value, env_vars, cwd) {
                    crate::executor::glob::PathnameExpansion::Matches(matches) => {
                        for value in matches {
                            entries.insert(next_index, value);
                            next_index += 1;
                        }
                    }
                    crate::executor::glob::PathnameExpansion::NoMatch => {
                        entries.insert(
                            next_index,
                            finalize_comsub_element(
                                &crate::executor::markers::dequote_ctlesc_pairs(&value),
                            ),
                        );
                        next_index += 1;
                    }
                    crate::executor::glob::PathnameExpansion::Fail(pattern) => {
                        return Err(pattern);
                    }
                }
            }
            continue;
        }
        // GNU `arr+=word` (no parens) binds ONE scalar value to element 0
        // (variables.c assign_array_element): the word never field-splits —
        // split_needed applies to compound `(...)` element words only.
        if split_needed && !scalar_append {
            for value in field_split_values_with_ifs(&token, ifs) {
                entries.insert(
                    next_index,
                    finalize_comsub_element(&crate::executor::markers::dequote_ctlesc_pairs(
                        &value,
                    )),
                );
                next_index += 1;
            }
            continue;
        }
        if scalar_append && !entries.is_empty() {
            let current = entries.get(0).cloned().unwrap_or_default();
            let appended = if integer {
                // GNU make_variable_value ASS_APPEND (variables.c:2922):
                // both sides go through evalexp — the same full evaluator
                // the `[sub]+=` arm above uses (rubash#1617: the split('+')
                // evaluator stored 1 for `ia=(1); ia+='2*3'`).
                (eval_conditional_arith_value(&current, env_vars).unwrap_or(0)
                    + eval_conditional_arith_value(&token, env_vars).unwrap_or(0))
                .to_string()
            } else {
                append_scalar_value(&current, &finalize_comsub_element(&token))
            };
            // `arr+=word` rewrites element 0 — never an append.
            appended_only = false;
            entries.insert(0, appended);
        } else {
            entries.insert(next_index, finalize_comsub_element(&token));
            next_index += 1;
        }
    }

    if integer {
        // GNU arrayfunc.c:213 make_array_variable_value → variables.c:2920
        // make_variable_value: an integer-attributed variable evaluates every
        // assigned element with the FULL arithmetic evaluator (evalexp,
        // expr.c) — `declare -i y; y+=(2*3)` stores [1]="6". The naive
        // split('+') parser returned 0 for any `*`/`-`/`/` element. On a
        // fatal evaluation GNU jumps out and aborts the assignment; storing
        // the raw text (the ASS_NOLONGJMP `goto make_value' fallback,
        // variables.c:2928) is the non-fatal approximation used here.
        let mut entries = entries.materialize();
        for element in entries.values_mut() {
            if let Some(value) = eval_conditional_arith_value(element, env_vars) {
                *element = value.to_string();
            }
        }
        return Ok(IndexedAppendOutcome {
            entries: Some(entries),
            appended: Vec::new(),
            appended_only: false,
            bad_subscript,
        });
    }

    if empty_base {
        return Ok(IndexedAppendOutcome {
            entries: Some(entries.mutations),
            appended: Vec::new(),
            appended_only: false,
            bad_subscript,
        });
    }
    // Over a structured cell the writes alone describe the result, so the
    // caller can splice them into the string (or fold them into its parse of
    // it). A pure append needs no cell for that; an overwrite of parsed text
    // needs the full element map.
    let cell_backed = entries.cell.is_some();
    let (appended, entries) = if appended_only {
        (entries.appended_above(old_max), None)
    } else if cell_backed {
        (entries.appended_above(None), None)
    } else {
        (entries.appended_above(old_max), Some(entries.materialize()))
    };
    Ok(IndexedAppendOutcome {
        appended_only: entries.is_none(),
        entries,
        appended,
        bad_subscript,
    })
}

/// How a `[subscript]` element header resolved while scanning a compound
/// assignment list.
///
/// GNU assign_compound_array_list computes `ind` and then, when a negative
/// subscript still lands before the array start, reports `bad array
/// subscript`, counts a failure and STOPS the list (arrayfunc.c:804-809;
/// error.c:440 err_badarraysub prints arrayfunc.c:63 bash_badsub_errmsg).
/// The elements it already wrote stay in place — it inserts as it scans
/// (arrayfunc.c:768-772). Collapsing that into an `Option` conflated it with
/// "this word is not a subscript at all", so the element was dropped in
/// silence and the shell carried on (rubash#631).
#[derive(Clone, Copy)]
pub(super) enum ArrayAssignmentIndex {
    /// `[expr]` resolved to an absolute element index.
    Index(usize),
    /// `[expr]` evaluated to a negative index with no element behind it
    /// (or the array is empty, so there is nothing to count back from):
    /// GNU reports `bad array subscript` and stops the list.
    NegativeOutOfRange,
    /// No `[subscript]` header, or its arithmetic already failed and reported
    /// its own (fatal) diagnostic — nothing further is owed for this word.
    Unresolved,
}

pub(super) fn array_assignment_index(
    left: &str,
    max_index: Option<usize>,
    env_vars: &crate::shell::var_table::VarTable,
) -> ArrayAssignmentIndex {
    let Some(expression) = left
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
    else {
        return ArrayAssignmentIndex::Unresolved;
    };
    // GNU arrayfunc.c:1373-1377 array_expand_index clears
    // this_command_name around evalexp (rubash#3295).
    let index = {
        let _arith_label = crate::executor::arithmetic::arith_eval_label_scope(None);
        eval_conditional_arith_value(expression, env_vars)
    };
    let Some(index) = index else {
        return ArrayAssignmentIndex::Unresolved;
    };
    if index >= 0 {
        return match usize::try_from(index) {
            Ok(index) => ArrayAssignmentIndex::Index(index),
            Err(_) => ArrayAssignmentIndex::Unresolved,
        };
    }
    // A negative subscript is relative to the array's current highest index
    // (the callers pass `IndexedDecodeBase::max`), so this needs the max only
    // — never the whole element map. `array_max_index + 1 + ind`
    // (arrayfunc.c:802-803) still lands below zero when the index reaches
    // past the array start; with no max at all there is nothing to count back
    // from. Both are GNU's second `if (ind < 0)` at arrayfunc.c:804.
    let resolved = max_index
        .and_then(|max| i128::try_from(max).ok())
        .and_then(|max| max.checked_add(1))
        .and_then(|next| next.checked_add(index))
        .and_then(|resolved| usize::try_from(resolved).ok());
    match resolved {
        Some(index) => ArrayAssignmentIndex::Index(index),
        None => ArrayAssignmentIndex::NegativeOutOfRange,
    }
}

pub(super) fn array_assignment_has_subscript(left: &str) -> bool {
    left.strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .is_some()
}

/// Quote removal for a `[sub]=value` element's value side. This function is
/// the SINGLE owner of that removal: GNU performs exactly one
/// expand_words_no_vars pass over the raw compound word list
/// (arrayfunc.c:610 inside expand_compound_array_assignment:557), after
/// which assign_compound_array_list stores `val = w + len + 2`
/// (arrayfunc.c:839-842) verbatim — no second removal exists downstream.
/// The old composition ran unquote_storage_value ON TOP of
/// remove_shell_quotes output; a quoted element's backslashes (literal in
/// `'...'` per parse.y:5305 read_token_word; `\e`/`\[` kept both chars in
/// `"..."` per parse.y:5390-5393 + syntax.h:26 slashify_in_quotes) were
/// re-read as escape syntax and eaten (`A=([0]='\[\e[33m\]Z')` stored
/// `[e[33m]Z`, rubash#288).
/// pub(crate): the executor-side assoc kvpair loop (assignment_helpers
/// append_assoc_value) shares this dequote so an embedded `$'...'` span in
/// a mixed kvpair word (`var=( two ab$'\001'cd )`) decodes like an indexed
/// element instead of leaking its delimiters as data.
pub(crate) fn dequote_compound_element_rhs(rhs: &str) -> String {
    if has_unescaped_quote(rhs)
        && !(rhs.starts_with("$'") && rhs.ends_with('\''))
        && !rhs.starts_with(STORAGE_WORD_PREFIX)
    {
        // The raw element still carries quote syntax: one
        // remove_shell_quotes pass is the whole removal. The trailing
        // dequote drops the lexer's CTLESC sentinels before quoted glob
        // metacharacters (`[0]="*y"` stores `*y`, GNU dequote_string:4807
        // strips the pairs after globbing passes) and the
        // expansion-whitespace tags their whitespace as data.
        //
        // The walker's expansion-result carriers (E30D/E30A/E30B — GNU
        // subst.c:11862 add_quoted_string protection) decode only AFTER
        // the quote-removal pass so remove_shell_quotes never read their
        // backslashes as escape syntax (rubash#295: `H2=([0]=$X'Q')`
        // with X='\[\e[33m\]' stored `[e[33m]Q').
        // remove_shell_quotes can re-inject PARAM_NAME_END_MARKER where a
        // quote boundary terminates an unbraced `$name` (lexer quotes.rs
        // contract); storage never re-expands, so the transport-only
        // marker must not survive into the element value.
        decode_compound_expansion_carriers(&crate::executor::markers::restore_bare_sentinels(
            &crate::executor::markers::dequote_ctlesc_pairs(&restore_quote_carriers(
                &remove_shell_quotes(rhs),
            ))
            .replace(crate::executor::markers::IFS_GLUE, ""),
            &[(crate::executor::markers::COMPOUND_EXPANSION_WS_TAG, "")],
        ))
        .replace(crate::executor::markers::PARAM_NAME_END_MARKER, "")
    } else {
        // No quote syntax ($'...' whole words, bare values, or internal
        // storage forms): unquote_storage_value performs the one removal —
        // ANSI-C decoding for `$'...'` (issue #109) and the unquoted
        // `\x` -> x escape drop for bare text (parse.y:5368-5397).
        decode_compound_expansion_carriers(&crate::executor::unquote_stored_element_value(
            &crate::executor::markers::dequote_ctlesc_pairs(rhs),
        ))
    }
}

/// True when the token is exactly one quoted span: the opening quote's
/// matching close is the last character. GNU quote removal
/// (subst.c:4807 dequote_string -> dequote_escapes:4692) removes every
/// quote pair in the word, so `'x'a"b'y'` is NOT fully quoted — its first
/// `'` closes at index 2 and the rest is unquoted text. Inside `'` quotes
/// a backslash is literal; inside `"` it escapes the next char
/// (subst.c string_extract_double_quoted).
pub(super) fn token_is_fully_quoted(token: &str) -> bool {
    let mut chars = token.char_indices().peekable();
    let Some((_, quote @ ('\'' | '"'))) = chars.next() else {
        return false;
    };
    while let Some((index, ch)) = chars.next() {
        if quote == '"' && ch == '\\' {
            chars.next();
            continue;
        }
        if ch == quote {
            return index + ch.len_utf8() == token.len();
        }
    }
    false
}

/// True when the raw token has whitespace outside every quote pair (GNU
/// field splitting for compound assignment tokens): `'a b'` has none (one
/// field), `'a b'c d` does (split after the quoted span), and
/// `'a b'c` does not (the quoted span continues the same field).
fn token_has_unquoted_whitespace(token: &str) -> bool {
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    // extglob-group depth (rubash#389): read_token_word copies the matched
    // pair span into the word via strcpy (parse.y:5468-5475), so the group's
    // literal interior — spaces included — is word DATA, never a field
    // boundary; GNU never field-splits it (expand_words_no_vars splits only
    // expansion output). A `(` directly after an unquoted, unescaped pattern
    // operator `@ * + ? !` (syntax.h:90-92) opens such a group under the
    // gate.
    let extglob = crate::lexer::parse_extended_glob();
    let mut extglob_depth = 0usize;
    let mut prev_ch: Option<char> = None;
    let mut prev_escaped = false;
    // rubash#391: an element-LEADING `[` consumes its matched `[...]` span
    // the same way (parse.y:5635-5651, parse_matched_pair P_ARRAYSUB +
    // strcpy) — the span's interior is word data, so its spaces are not
    // field boundaries either (`[ empty ]` is ONE element that pathname
    // expansion owns). The hoisted quote sentinels (E307/E302,
    // expand_assignment_value_hoisting) count as quotes in the span walk.
    let dq: char = crate::executor::markers::ASSIGN_DATA_DQUOTE;
    let sq: char = crate::executor::markers::ASSIGN_HOISTED_SQUOTE;
    let chars: Vec<char> = token.chars().collect();
    let shadow: Vec<char> = chars
        .iter()
        .map(|c| match c {
            c if *c == sq => '\'',
            c if *c == dq => '"',
            other => *other,
        })
        .collect();
    let mut skip: Option<usize> = None;
    if !shadow.is_empty() && shadow[0] == '[' {
        if let Some(end) = crate::lexer::arraysub_span_len(&shadow) {
            skip = Some(end);
        }
    }
    let mut span_end = 0;
    for (index, (at, ch)) in token.char_indices().enumerate() {
        if let Some(end) = skip {
            if index < end {
                continue;
            }
        }
        if at < span_end {
            continue;
        }
        if escaped {
            escaped = false;
            prev_ch = Some(ch);
            prev_escaped = true;
            continue;
        }
        if extglob_depth > 0 {
            match ch {
                '\\' if !single => escaped = true,
                '\'' if !double => single = !single,
                '"' if !single => double = !double,
                '(' if !single && !double => extglob_depth += 1,
                ')' if !single && !double => extglob_depth -= 1,
                _ => {}
            }
            prev_ch = Some(ch);
            prev_escaped = false;
            continue;
        }
        match ch {
            '\\' if !single => escaped = true,
            // The spaces of a `$'...'` element are data.
            '$' if !single && !double => {
                if let Some(len) = crate::executor::assignment_helpers::storage_ansi_c_span_len(
                    &token[..at],
                    &token[at..],
                ) {
                    span_end = at + len;
                }
            }
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '(' if extglob
                && !single
                && !double
                && !prev_escaped
                && matches!(prev_ch, Some('@' | '*' | '+' | '?' | '!')) =>
            {
                extglob_depth += 1
            }
            c if c.is_whitespace() && !single && !double => return true,
            _ => {}
        }
        prev_ch = Some(ch);
        prev_escaped = false;
    }
    false
}

/// Check if the token contains an unescaped quote character (single or
/// double). A `\"` (backslash-escaped double quote) is data, not a quote
/// operator, so it does not count. This prevents `remove_shell_quotes`
/// from stripping data quotes that came from ANSI-C decoding (issue #109:
/// x=($'a"b') stored "ab" instead of "a\"b").
fn has_unescaped_quote(token: &str) -> bool {
    let mut escaped = false;
    for ch in token.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '\'' | '"' => return true,
            _ => {}
        }
    }
    false
}

pub(super) fn array_assignment_tokens(value: &str) -> Vec<String> {
    let Some(inner) = value
        .strip_prefix('(')
        .and_then(|value| value.strip_suffix(')'))
    else {
        return if value.is_empty() {
            Vec::new()
        } else {
            vec![value.to_string()]
        };
    };

    let tokens: Vec<String> = split_storage_words(inner).collect();
    tokens
}

pub(super) fn array_parameter_slice(
    value: &str,
    offset: isize,
    length: Option<usize>,
) -> Vec<String> {
    // GNU array_subrange (array.c:377-419) with the offset resolution from
    // subst.c:8432-8449: the offset is an ARRAY INDEX, not a position in the
    // value list. The slice is every element whose index >= start; unset
    // holes are skipped and empty-string elements still count toward the
    // length. A negative offset counts back from one past the maximum index
    // (subst.c:8446: len = array_max_index(a) + (*e1p < 0); *e1p += len),
    // and a start below the smallest index yields nothing.
    // The parse already owns an ordered map. Borrow it through the Arc and
    // only copy values actually selected by array_subrange (array.c:377).
    let entries = indexed_array_entries_cached(value);
    let start: i128 = if offset < 0 {
        let Some(&max_index) = entries.keys().next_back() else {
            return Vec::new();
        };
        max_index as i128 + 1 + offset as i128
    } else {
        offset as i128
    };
    let Ok(start) = usize::try_from(start) else {
        return Vec::new();
    };

    entries
        .range(start..)
        .take(length.unwrap_or(usize::MAX))
        .map(|(_, element)| element.clone())
        .collect()
}

pub(super) fn slice_array_values(
    values: Vec<String>,
    offset: isize,
    length: Option<usize>,
) -> Vec<String> {
    let start = if offset < 0 {
        // GNU array slices: a negative offset counts back from the end and
        // one reaching past the start selects NOTHING — an out-of-range
        // negative offset is an empty slice, never a clamp to element 0
        // (rubash#4447: `${!y: -9:-1}` on y="arr[@]" printed the whole
        // array). Same rule as positional_parameter_substring's checked_sub.
        values
            .len()
            .checked_sub(offset.unsigned_abs())
            .unwrap_or(values.len())
    } else {
        offset as usize
    };

    values
        .into_iter()
        .skip(start)
        .take(length.unwrap_or(usize::MAX))
        .collect()
}

pub(super) fn is_noassign_bash_array(name: &str) -> bool {
    // GNU att_noassign carriers (variables.h:133 att_noassign 0x0004000):
    // FUNCNAME (variables.c:1839), GROUPS (variables.c:1886), BASH_ARGC
    // (variables.c:1889), BASH_ARGV (variables.c:1890), BASH_SOURCE
    // (variables.c:1892), BASH_LINENO (variables.c:1893). PIPESTATUS is
    // NOT one: variables.c:6299-6301 creates it with plain
    // make_new_array_variable, so binds to it are ordinary stores
    // (rubash#2369). src/builtins/declare/storage.rs carries a twin of
    // this table for the declare path — keep the name sets in sync.
    matches!(
        name,
        "BASH_ARGC" | "BASH_ARGV" | "BASH_LINENO" | "BASH_SOURCE" | "FUNCNAME" | "GROUPS"
    )
}

/// True when `name` still refers to a live `att_noassign` dynamic array:
/// the static carrier test above, keyed on the variable's actual state.
/// A name severed by `unset`, or preserved as an imported ordinary
/// scalar at startup (GNU `variables.c:1255-1277` / `1827-1841` returns
/// an existing imported cell without installing `att_noassign`), is NOT
/// live, so assignment/unset/local gates stand down for it
/// (rubash#4060). This helper is the single encoding of the live
/// verdict — gate sites call it rather than re-encoding the mark test.
pub(in crate::executor) fn is_live_noassign_bash_array(
    env_vars: &crate::shell::var_table::VarTable,
    name: &str,
) -> bool {
    let base = name.split('[').next().unwrap_or(name);
    is_noassign_bash_array(base) && !is_marked_var(env_vars, super::UNSET_DYNAMIC_VARS, base)
}

#[cfg(test)]
mod field_split_tests {
    use super::field_split_values_with_ifs;

    #[test]
    fn non_whitespace_ifs_keeps_leading_empty_fields() {
        assert_eq!(field_split_values_with_ifs(":", Some(":")), vec![""]);
        assert_eq!(field_split_values_with_ifs("::", Some(":")), vec!["", ""]);
        assert_eq!(field_split_values_with_ifs(":a:", Some(":")), vec!["", "a"]);
    }

    #[test]
    fn mixed_ifs_keeps_leading_empty_fields() {
        assert_eq!(field_split_values_with_ifs(" : ", Some(": ")), vec![""]);
        assert_eq!(field_split_values_with_ifs(": :", Some(": ")), vec!["", ""]);
    }

    #[test]
    fn custom_newline_ifs_preserves_spaces_inside_fields() {
        assert_eq!(
            field_split_values_with_ifs("a b\na c\nx z", Some("\n")),
            vec!["a b", "a c", "x z"]
        );
    }

    #[test]
    fn default_ifs_still_splits_shell_whitespace() {
        assert_eq!(
            field_split_values_with_ifs("a b\na c", Some(" \t\n")),
            vec!["a", "b", "a", "c"]
        );
    }

    #[test]
    fn custom_space_ifs_collapses_repeated_spaces() {
        assert_eq!(
            field_split_values_with_ifs("a  b", Some(" ")),
            vec!["a", "b"]
        );
    }

    #[test]
    fn custom_newline_ifs_keeps_spaces_in_fields() {
        assert_eq!(
            field_split_values_with_ifs("a  b\nc  d", Some("\n")),
            vec!["a  b", "c  d"]
        );
    }

    #[test]
    fn default_ifs_does_not_split_vertical_tab_or_form_feed() {
        assert_eq!(
            field_split_values_with_ifs("a\x0bb\x0cc", None),
            vec!["a\x0bb\x0cc"]
        );
        assert_eq!(
            field_split_values_with_ifs("a\x0bb\x0cc", Some(" \t\n")),
            vec!["a\x0bb\x0cc"]
        );
    }

    #[test]
    fn default_ifs_does_not_split_non_ascii_whitespace() {
        assert_eq!(
            field_split_values_with_ifs("a\u{00a0}b\u{2003}c", None),
            vec!["a\u{00a0}b\u{2003}c"]
        );
    }
}
