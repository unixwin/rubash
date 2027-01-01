mod mirror_sync;
mod quoting;

use mirror_sync::push_indexed_segment;
pub(in crate::executor) use mirror_sync::{
    append_assoc_element_segment, append_indexed_element_segment, append_indexed_mirror_segments,
    append_indexed_tail_segments, array_store_enabled, remove_assoc_mirror_segment,
    remove_indexed_mirror_segment, store_indexed_array_state,
};
pub(crate) use mirror_sync::{
    drop_typed_assoc_array, drop_typed_indexed_array, replace_typed_indexed_array,
    sync_typed_assoc_array, sync_typed_assoc_storage, sync_typed_indexed_array,
    sync_typed_indexed_element, sync_typed_indexed_storage, upsert_typed_assoc_element,
    AssocElementUpsert,
};
#[cfg(test)]
use mirror_sync::{find_bytes, find_segments, quote_state};
use quoting::quote_array_value_is_plain;
pub(crate) use quoting::{ansic_quote, ansic_shouldquote};
pub(in crate::executor) use quoting::{quote_array_value, quote_assoc_display_key};

use std::collections::BTreeMap;

#[cfg(test)]
use crate::executor::markers::ANSI_C_QUOTE_MARKER;
#[cfg(test)]
use crate::executor::markers::LITERAL_CHAR_ESCAPE;
use crate::executor::markers::STORAGE_WORD_PREFIX;
use crate::executor::markers::STORAGE_WORD_PREFIX_STR;
use crate::executor::{
    mark_env_name, split_storage_words, unquote_storage_value, unquote_stored_element_value,
    ARRAY_VARS,
};
use crate::shell::var_table::ElementEdit;

pub(in crate::executor) fn normalize_array_expanded_value(value: String) -> String {
    // GNU array.c: array element values are stored and retrieved verbatim.
    // A previous version special-cased values containing only backslashes
    // and double quotes (e.g. a single `"`), converting them to `""`.
    // This corrupted values like [0x0022]=\" which stores a literal `"`
    // (unicode1.sub C_UTF_8 array). The roundtrip must be identity.
    value
}

pub(in crate::executor) fn array_values(value: &str) -> Vec<String> {
    // TODO(array.c/assoc.c/subst.c): This is a lossy representation used while
    // arrays are still stored in the scalar variable table.
    if value.starts_with(STORAGE_WORD_PREFIX) {
        return indexed_array_entries_cached(value)
            .values()
            .cloned()
            .collect();
    }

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

    if inner.is_empty() {
        return Vec::new();
    }

    split_storage_words(inner)
        .map(|part| {
            let value = part
                .split_once('=')
                .map(|(_, value)| value)
                .map(unquote_stored_element_value)
                .unwrap_or_else(|| unquote_stored_element_value(&part));
            normalize_array_expanded_value(value)
        })
        .collect()
}

pub(in crate::executor) fn indexed_array_entries(value: &str) -> BTreeMap<usize, String> {
    indexed_array_entries_cached(value).as_ref().clone()
}

thread_local! {
    static INDEXED_PARSE_CACHE: std::cell::RefCell<
        rustc_hash::FxHashMap<String, std::sync::Arc<BTreeMap<usize, String>>>,
    > = std::cell::RefCell::new(rustc_hash::FxHashMap::default());
}

/// Content-addressed memo of `indexed_array_entries_uncached`, same
/// discipline as the assoc parse memo in assignment_helpers.rs: the cache
/// key IS the exact storage string, so a hit requires the live value to be
/// byte-identical to the parsed one — a stale parse cannot be served.
/// Writers feed their render back through `format_indexed_array_storage`,
/// so a run of `a[i]=v` assignments over a growing array parses once
/// instead of once per element write (GNU array.c:516 array_insert is an
/// O(1) linked-list append; the string representation made each write
/// re-scan the whole array, O(n^2) per fill loop, ~70x GNU on the OMB
/// element-write shape).
pub(crate) fn indexed_array_entries_cached(value: &str) -> std::sync::Arc<BTreeMap<usize, String>> {
    if let Some(hit) = INDEXED_PARSE_CACHE.with(|cache| cache.borrow().get(value).cloned()) {
        return hit;
    }
    let parsed = std::sync::Arc::new(indexed_array_entries_uncached(value));
    INDEXED_PARSE_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= 128 {
            cache.clear();
        }
        cache.insert(value.to_string(), std::sync::Arc::clone(&parsed));
    });
    parsed
}

/// The parse of a storage string holding one rendered segment, bypassing the
/// memo (one-element view patches must not fill it).
pub(crate) fn indexed_array_segment(value: &str) -> BTreeMap<usize, String> {
    indexed_array_entries_uncached(value)
}

fn indexed_array_entries_uncached(value: &str) -> BTreeMap<usize, String> {
    if let Some(rendered) = value.strip_prefix(STORAGE_WORD_PREFIX) {
        return rendered_array_entries(rendered);
    }

    array_values(value).into_iter().enumerate().collect()
}

pub(in crate::executor) fn array_indices(value: &str) -> Vec<String> {
    indexed_array_entries_cached(value)
        .keys()
        .map(usize::to_string)
        .collect()
}

pub(crate) fn array_value_at(value: &str, index: usize) -> Option<String> {
    indexed_array_entries_cached(value)
        .get(&index)
        .map(|value| normalize_array_expanded_value(value.clone()))
}

pub(in crate::executor) fn resolve_indexed_array_subscript(
    value: &str,
    index: i128,
) -> Option<usize> {
    if index >= 0 {
        return usize::try_from(index).ok();
    }

    resolve_indexed_subscript_in(&indexed_array_entries_cached(value), index)
}

/// `resolve_indexed_array_subscript` for a caller that already holds the
/// parsed entries: a negative index counts back from `array_max_index` + 1
/// (arrayfunc.c:1581).
pub(in crate::executor) fn resolve_indexed_subscript_in(
    entries: &BTreeMap<usize, String>,
    index: i128,
) -> Option<usize> {
    if index >= 0 {
        return usize::try_from(index).ok();
    }

    let max_index = entries.keys().next_back().copied()?;
    let resolved = i128::try_from(max_index)
        .ok()?
        .checked_add(1)?
        .checked_add(index)?;
    usize::try_from(resolved).ok()
}

pub(in crate::executor) fn parse_array_integer_subscript(name: &str) -> Option<(&str, i128)> {
    let (array_name, subscript) = parse_array_subscript(name)?;
    let index = subscript.parse::<i128>().ok()?;
    Some((array_name, index))
}

pub(in crate::executor) fn parse_array_numeric_subscript(name: &str) -> Option<(&str, usize)> {
    let (array_name, subscript) = parse_array_subscript(name)?;
    let index = subscript.parse::<usize>().ok()?;
    Some((array_name, index))
}

/// A clean negative-literal subscript (`-N`, nothing else): the raw text is
/// exactly `-` followed by `[1-9][0-9]*` and parses as `i64`.
///
/// GNU arrayfunc.c:1581 normalizes a negative indexed subscript as
/// `array_max_index + 1 + ind`, so a literal needs no evalexp — but only a
/// literal with this exact shape is value-identical to its parse. A leading
/// zero would be octal under shell arithmetic (`-08` is an evalexp operand
/// error, not -8; `-0` is element 0, not `max + 1`), and any whitespace,
/// quote, sign repetition or expansion (`- 1`, `'-1'`, `--1`, `-$i`) must
/// keep the full expand+evalexp pipeline with its diagnostics. Whitelist
/// admission: anything rejected here rides the slow path unchanged.
pub(in crate::executor) fn clean_negative_literal_subscript(key: &str) -> Option<i64> {
    let digits = key.strip_prefix('-')?;
    if !matches!(digits.as_bytes().first(), Some(b'1'..=b'9')) {
        return None;
    }
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    key.parse::<i64>().ok()
}

/// Split a bare array reference `name[subscript]` into its parts.
///
/// GNU arrayfunc.c:1290-1333 tokenize_array_reference (via valid_array_reference):
/// the subscript ends at the `]` that closes the FIRST `[` — found with
/// skipsubscript/skip_matched_pair (arrayfunc.c:1318; subst.c:2083-2186:
/// brackets nest, a backslash protects the next char, and quoted spans,
/// backquote spans and `$(...)` / `${...}` constructs are skipped as
/// units) — and the reference is only valid when
/// that `]` is the LAST character (`t[len+1] != '\0'` fails, arrayfunc.c:1322)
/// and the subscript is non-empty (`len == 1` fails, arrayfunc.c:1322).
/// A body like `arr[0]#[\'\"]` (bats-preprocess
/// `${BASH_REMATCH[1]#[\'\"]}`) is therefore NOT an array reference — its
/// name ends at the operator `#` (subst.c:9807 string_extract with the
/// `#%^,:-=?+/@}` delimiter set skips the well-formed `[0]` and stops at
/// `#`), so the residue belongs to the pattern-removal operator, not the
/// subscript. The old `split_once('[')`+`strip_suffix(']')` accepted any
/// tail that happened to end in `]` and fed `0]#[\'\"` to arithmetic.
pub(in crate::executor) fn parse_array_subscript(name: &str) -> Option<(&str, &str)> {
    let (array_name, rest) = name.split_once('[')?;
    // skipsubscript (subst.c:2189) is skip_matched_pair with FLAGS & 1 == 0
    // (subst.c:2083-2186): the hunt for the balance-0 `]` treats a
    // backslash pair, a backquote span, a single- or double-quoted span,
    // and a `$(...)` / `${...}` construct as indivisible units, so a `]`
    // inside one of them is data, never the closer (`m['x]y']`,
    // `m[$(echo 'x]y')]`). The previous scan counted only backslash pairs
    // and bracket depth, so a quoted `]` ended the subscript early and the
    // whole reference fell through to `bad substitution`.
    let close = skip_subscript_close(rest.as_bytes())?;
    if close != rest.len() - 1 || close == 0 {
        // Closing `]` must end the reference; `[]` is not a valid
        // non-associative subscript (arrayfunc.c:1322 len == 1).
        return None;
    }
    Some((array_name, &rest[..close]))
}

/// Index of the `]` closing a subscript whose text starts at `bytes[0]`
/// (just past the opening `[`), per skip_matched_pair (subst.c:2083-2186)
/// with FLAGS & 1 == 0. Returns None when no balance-0 `]` exists.
fn skip_subscript_close(bytes: &[u8]) -> Option<usize> {
    skip_matched_pair_end(bytes, 0, b'[', b']').map(|end| end - 1)
}

/// Index of the `]` closing the subscript opened at `bytes[open]`
/// (`bytes[open] == b'['`), per skipsubscript (subst.c:2186) =
/// skip_matched_pair with FLAGS & 1 == 0 (subst.c:2086-2177). This is
/// THE shared scan for every raw-text subscript reader in the
/// expansion path — GNU has exactly one function for the job and
/// calls it from string_extract (subst.c:816, SX_VARNAME),
/// valid_array_reference (arrayfunc.c:1318 via
/// tokenize_array_reference), expand_array_subscript (subst.c:11129)
/// and general.c:480 assignment() — so a `]` inside a quoted span, a
/// backquote span or a `$(...)` / `${...}` construct is data at every
/// one of those readers, never the closer (rubash#2605 round 3: the
/// `${m['x]y']}` readers each kept a private quote-blind scan and the
/// reference died at whichever reader ran first). Returns None when
/// no balance-0 `]` exists.
pub(in crate::executor) fn skipsubscript_close(bytes: &[u8], open: usize) -> Option<usize> {
    if bytes.get(open) != Some(&b'[') {
        return None;
    }
    skip_matched_pair_end(bytes, open + 1, b'[', b']').map(|end| end - 1)
}

/// Byte port of skip_matched_pair (subst.c:2083-2186), FLAGS & 1 == 0:
/// starting just past an opening delimiter at depth 1, return the index
/// just past the matching `close`. Nested `open`/`close` pairs adjust the
/// depth; a backslash protects the next byte; backquote, single-quoted and
/// double-quoted spans and `$(...)` / `${...}` constructs are skipped as
/// units (their delimiters are data). Byte-wise scanning is exact here:
/// every delimiter is ASCII, and UTF-8 continuation bytes never alias
/// ASCII. None when the text ends before the balance-0 close.
fn skip_matched_pair_end(bytes: &[u8], mut index: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 1usize;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'`' => index = skip_backquote_end(bytes, index + 1)?,
            b'\'' => index = skip_single_quoted_end(bytes, index + 1)?,
            b'"' => index = skip_double_quoted_end(bytes, index + 1)?,
            b'$' if matches!(bytes.get(index + 1), Some(b'(') | Some(b'{')) => {
                let (nested_open, nested_close) = if bytes[index + 1] == b'(' {
                    (b'(', b')')
                } else {
                    (b'{', b'}')
                };
                index = skip_matched_pair_end(bytes, index + 2, nested_open, nested_close)?;
            }
            byte if byte == open => {
                depth += 1;
                index += 1;
            }
            byte if byte == close => {
                depth -= 1;
                index += 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => index += 1,
        }
    }
    None
}

/// Index just past the closing backquote of a span whose text starts at
/// `index` (just past the opening backquote); a backslash protects the
/// next byte (skip_matched_pair's backq state, subst.c:2113-2120).
fn skip_backquote_end(bytes: &[u8], mut index: usize) -> Option<usize> {
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'`' => return Some(index + 1),
            _ => index += 1,
        }
    }
    None
}

/// Index just past the closing `'` of a span whose text starts at `index`
/// (just past the opening quote); single quotes admit no escapes
/// (skip_single_quoted, subst.c:1952).
fn skip_single_quoted_end(bytes: &[u8], mut index: usize) -> Option<usize> {
    while index < bytes.len() {
        if bytes[index] == b'\'' {
            return Some(index + 1);
        }
        index += 1;
    }
    None
}

/// Index just past the closing `"` of a span whose text starts at `index`
/// (just past the opening quote). Inside double quotes a backslash
/// protects the next byte and backquote / `$(...)` / `${...}` constructs
/// nest as units (skip_double_quoted, subst.c:1981).
fn skip_double_quoted_end(bytes: &[u8], mut index: usize) -> Option<usize> {
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'`' => index = skip_backquote_end(bytes, index + 1)?,
            b'"' => return Some(index + 1),
            b'$' if matches!(bytes.get(index + 1), Some(b'(') | Some(b'{')) => {
                let (nested_open, nested_close) = if bytes[index + 1] == b'(' {
                    (b'(', b')')
                } else {
                    (b'{', b'}')
                };
                index = skip_matched_pair_end(bytes, index + 2, nested_open, nested_close)?;
            }
            _ => index += 1,
        }
    }
    None
}

/// Tokenize an array reference in ALREADY-EXPANDED operand text (the `-v' /
/// `printf -v' / `unset' operand rewrites). GNU's cond_expand_word ends in
/// dequote_list, which only strips CTLESC pairs (subst.c:4807
/// dequote_string) — a `"' around a `$var' still brackets the subscript
/// when test.c's flag-0 skipsubscript runs, so GNU's scan sees balanced
/// quotes. The rubash operand is fully dequoted, so an expansion-produced
/// quote is DATA indistinguishable from syntax; a quote-active scan would
/// swallow its `]' (`assoc["]' with value `"' — quotearray1.sub mytest
/// '"'). Scan with quote state off — skip_matched_pair's flags&1 mode
/// for text "after expansion has been performed" (subst.c:2080-2086):
/// backslash pairs and bracket depth only.
pub(in crate::executor) fn parse_expanded_array_subscript(name: &str) -> Option<(&str, &str)> {
    let open = name.find('[')?;
    let bytes = name.as_bytes();
    let mut depth = 1usize;
    let mut index = open + 1;
    let mut close = None;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 1,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(index);
                    break;
                }
            }
            _ => {}
        }
        index += 1;
    }
    let close = close?;
    if close != bytes.len() - 1 || close == open + 1 {
        return None;
    }
    Some((&name[..open], &name[open + 1..close]))
}

/// GNU array.c:948 array_to_assign appends quoted indexed elements
/// in order. Both dense and sparse writers already own the final map.
/// Render it once into the destination, using the same quoting as +=.
pub(in crate::executor) fn format_indexed_array_storage(
    entries: BTreeMap<usize, String>,
) -> String {
    let mut storage = String::with_capacity(3 + entries.len() * 12);
    storage.push(STORAGE_WORD_PREFIX);
    storage.push('(');
    for (ordinal, (&index, value)) in entries.iter().enumerate() {
        if ordinal != 0 {
            storage.push(' ');
        }
        push_indexed_segment(&mut storage, index, value);
    }
    storage.push(')');
    feed_indexed_parse_cache(&storage, &std::sync::Arc::new(entries));
    storage
}

pub(in crate::executor) fn format_indexed_array_values(values: Vec<String>) -> String {
    format_indexed_array_storage(values.into_iter().enumerate().collect())
}

fn feed_indexed_parse_cache(storage: &str, entries: &std::sync::Arc<BTreeMap<usize, String>>) {
    INDEXED_PARSE_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= 128 {
            cache.clear();
        }
        cache.insert(storage.to_string(), std::sync::Arc::clone(entries));
    });
}

pub(in crate::executor) fn store_indexed_array(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    values: Vec<String>,
) {
    env_vars.insert(name.to_string(), format_indexed_array_values(values));
    mark_env_name(env_vars, ARRAY_VARS, name);
}

pub(in crate::executor) fn is_array_storage(value: &str) -> bool {
    value.starts_with('(') && value.ends_with(')') || value.starts_with(STORAGE_WORD_PREFIX)
}

pub(in crate::executor) fn is_marked_array_var(
    env_vars: &crate::shell::var_table::VarTable,
    name: &str,
) -> bool {
    // Structured flags, not the serialized string: writers stopped
    // maintaining the string per mark (#916 follow-up). ASSOC counts as
    // array-like here (same contract as before).
    use crate::executor::types::{ARRAY_VARS, ASSOC_VARS};
    env_vars.is_marked(ARRAY_VARS, name) || env_vars.is_marked(ASSOC_VARS, name)
}

pub(super) fn rendered_array_values(value: &str) -> Vec<String> {
    // Storage can contain an ordered prefix followed by overwrites.
    // Order the borrowed slices first so each live value is decoded just
    // once, even when the last entry replaces an earlier index. See
    // array.c:516 array_insert (replacement preserves index order).
    let mut items: Vec<_> = rendered_array_items(value).collect();
    if !items.is_sorted_by(|a, b| a.0 < b.0) {
        // Stable sort keeps writes to the same index in source order.
        items.sort_by_key(|&(index, _)| index);
        items.dedup_by(|later, earlier| {
            if earlier.0 != later.0 {
                return false;
            }
            // dedup_by drops its first argument. Keep the last write.
            earlier.1 = later.1;
            true
        });
    }
    items
        .into_iter()
        .map(|(_, raw)| decode_rendered_array_value(raw))
        .collect()
}

fn rendered_array_entries(value: &str) -> BTreeMap<usize, String> {
    rendered_array_items(value)
        .map(|(index, raw)| (index, decode_rendered_array_value(raw)))
        .collect()
}

/// The scanner only identifies boundaries. Preserve quotes and escapes in
/// the borrowed slice until the existing decoder handles them.
fn rendered_array_items(value: &str) -> impl Iterator<Item = (usize, &str)> {
    let inner = value
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or_default();
    let mut quote = None;
    let mut escaped = false;
    inner
        .split(move |ch: char| {
            if escaped {
                escaped = false;
            } else if let Some(open) = quote {
                if ch == '\\' {
                    escaped = true;
                } else if ch == open {
                    quote = None;
                }
            } else if ch == '"' || ch == '\'' {
                quote = Some(ch);
            } else {
                return ch.is_whitespace();
            }
            false
        })
        .filter_map(|part| {
            let (key, raw) = part.split_once('=')?;
            let index = key
                .trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<usize>()
                .ok()?;
            Some((index, raw))
        })
}

/// Inverse of the simple double-quoted form emitted by push_indexed_segment
/// (GNU array.c:948 array_to_assign). The entire member must be a single
/// pair of quotes around plain ASCII data. The writer's alphabet excludes
/// embedded quotes, escapes, expansions, glob operators and all carriers.
/// Empty double quotes represent one empty value.
pub(super) fn plain_quoted_member(token: &str) -> Option<&str> {
    let inner = token.strip_prefix('"')?.strip_suffix('"')?;
    (inner.is_empty() || quote_array_value_is_plain(inner)).then_some(inner)
}

/// Restore C escapes, octal bytes and quoted data at the read boundary.
pub(in crate::executor) fn decode_rendered_array_value(value: &str) -> String {
    if let Some(inner) = plain_quoted_member(value) {
        return inner.to_owned();
    }
    if let Some(inner) = value
        .strip_prefix("$'")
        .and_then(|value| value.strip_suffix('\''))
    {
        return decode_ansic_escapes(inner);
    }

    unquote_storage_value(value)
}

fn decode_ansic_escapes(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\' && index + 1 < bytes.len() {
            let escape = bytes[index + 1];
            index += 2;
            match escape {
                b'E' => out.push(0x1b),
                b'a' => out.push(0x07),
                b'b' => out.push(0x08),
                b't' => out.push(0x09),
                b'n' => out.push(0x0a),
                b'v' => out.push(0x0b),
                b'f' => out.push(0x0c),
                b'r' => out.push(0x0d),
                b'\\' => out.push(b'\\'),
                b'\'' => out.push(b'\''),
                b'0'..=b'7' => {
                    let mut decoded = (escape - b'0') as u32;
                    let mut digits = 1;
                    while digits < 3 && index < bytes.len() && matches!(bytes[index], b'0'..=b'7') {
                        decoded = decoded * 8 + (bytes[index] - b'0') as u32;
                        digits += 1;
                        index += 1;
                    }
                    out.push(decoded as u8);
                }
                other => {
                    out.push(b'\\');
                    out.push(other);
                }
            }
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    // The decoded byte stream may not be UTF-8 (`$'\200'`): non-UTF-8 bytes
    // re-encode as raw-byte markers so they round-trip verbatim instead of
    // degrading to U+FFFD (array9.sub `a[2]=$'\x80'`). Carrier-range bytes
    // (0x14..=0x1f: DATA_DQUOTE/QUOTED_WORD_PREFIX/IFS_GLUE/...) must enter
    // pair-encoded exactly like scalar assignment storage
    // (bytes_to_assignment_shell_text), otherwise `[ "${a[i]}" = "$x" ]`
    // compares a raw carrier byte against the pair-encoded form (intl.tests
    // unicode1.sub U+0018/U+001B/U+001C/U+001D).
    crate::executor::substitution_metadata::bytes_to_assignment_shell_text(&out)
}

#[cfg(test)]
#[path = "../storage_tests.rs"]
mod tests;
