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
    if let Some(rendered) = value.strip_prefix(STORAGE_WORD_PREFIX) {
        return rendered_array_values(rendered);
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
    let cache = indexed_parse_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(hit) = cache.get(value) {
        return std::sync::Arc::clone(hit);
    }
    drop(cache);
    let parsed = std::sync::Arc::new(indexed_array_entries_uncached(value));
    let mut cache = indexed_parse_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if cache.len() >= 128 {
        cache.clear();
    }
    cache.insert(value.to_string(), std::sync::Arc::clone(&parsed));
    parsed
}

fn indexed_parse_cache() -> &'static std::sync::Mutex<
    std::collections::HashMap<String, std::sync::Arc<BTreeMap<usize, String>>>,
> {
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<
            std::collections::HashMap<String, std::sync::Arc<BTreeMap<usize, String>>>,
        >,
    > = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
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
    let mut cache = indexed_parse_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if cache.len() >= 128 {
        cache.clear();
    }
    cache.insert(storage.to_string(), std::sync::Arc::clone(entries));
}

pub(in crate::executor) fn store_indexed_array(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    values: Vec<String>,
) {
    env_vars.insert(name.to_string(), format_indexed_array_values(values));
    mark_env_name(env_vars, ARRAY_VARS, name);
}

/// rubash#616 (plan Phase 1a): structured-cell synchronization for indexed
/// arrays. `shell_state.variables` (`ShellValue::IndexedArray`) is the
/// O(1) truth `${#a[@]}` reads — GNU counts the ARRAY object directly
/// (subst.c:7533 `array_num_elements`, array.h:121 the `num_elements`
/// field) — while the rendered `env_vars` string stays the projection every
/// storage reader sees (dynamic_arrays.rs parameter_array_storage is
/// mirror-only). GNU has ONE owner (bind_variable writes the array cell,
/// array.c array_insert); the typed/mirror split is ours during the
/// typed-store migration, so every mirror write must either sync through
/// here or drop the structured cell — a stale typed entry must never
/// shadow the mirror.
///
/// `entries` always comes from the same `indexed_array_entries` parse the
/// mirror render uses, so the structured count equals the mirror-derived
/// count by construction. Keys are preserved (a sparse `a=([5]=x)` stays
/// `{5}`) — `replace_indexed_array` enumerates positionally.
pub(crate) fn sync_typed_indexed_array(
    store: &mut crate::shell::VariableStore,
    name: &str,
    entries: &BTreeMap<usize, String>,
) {
    let mapped = entries
        .iter()
        .map(|(index, value)| (i64::try_from(*index).unwrap_or(i64::MAX), value.clone()));
    if store.replace_indexed_array_entries(name, mapped).is_err() {
        // A readonly refusal would leave the structured cell older than the
        // mirror — drop it so reads fall back to the mirror projection.
        drop_typed_indexed_array(store, name);
    }
}

/// rubash#616 (1a): single-element extension of the structured cell for the
/// element-write hot path. Tries the in-place extension first (O(log n), GNU
/// array.c:516 `array_insert` appends to the ARRAY object) and falls back to
/// the full structured sync — which is also what drops a refused cell — when
/// the cell is missing, of another shape, readonly, or size-inconsistent.
/// `entries` is the caller's post-write parse of the mirror it is about to
/// render, so `entries.len()` is the expected structured size.
pub(crate) fn sync_typed_indexed_element(
    store: &mut crate::shell::VariableStore,
    name: &str,
    index: i64,
    value: &str,
    entries: &BTreeMap<usize, String>,
) {
    if !store.extend_indexed_element(name, index, value, entries.len()) {
        sync_typed_indexed_array(store, name, entries);
    }
}

/// rubash#616 (plan Phase 1c): extend a canonical indexed mirror in place by
/// exactly the segments `format_indexed_array_storage` would have appended for
/// each `(index, element)` pair, which the caller supplies in ascending index
/// order. The caller has verified the mirror is a `STORAGE_WORD_PREFIX(...)`
/// render with a trailing `)`, so when those pairs are the render's only
/// change the result is byte-identical to a full re-render (GNU array.c:516
/// `array_insert` appends to the ARRAY object and never re-serialises it;
/// `array_max_index` + 1 is the append slot, arrayfunc.c:743). Returns `false`
/// without touching the value when that precondition fails or there is
/// nothing to append.
pub(in crate::executor) fn append_indexed_mirror_segments<'a, I>(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    segments: I,
) -> bool
where
    I: IntoIterator<Item = (usize, &'a str)>,
{
    env_vars
        .get_mut(name)
        .is_some_and(|mirror| splice_indexed_segments(mirror, segments).is_some())
}

/// `append_indexed_mirror_segments` for elements past the array's last index,
/// keeping the canonical mark. `None`: use `append_indexed_element_segment`.
pub(in crate::executor) fn append_indexed_tail_segments<'a, I>(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    segments: I,
) -> Option<()>
where
    I: IntoIterator<Item = (usize, &'a str)>,
{
    env_vars.append_tail(name, |mirror| splice_indexed_segments(mirror, segments))
}

/// Appends `segments` to a canonical-shaped `mirror` and returns where the
/// new text starts, or `None` with the string untouched.
fn splice_indexed_segments<'a>(
    mirror: &mut String,
    segments: impl IntoIterator<Item = (usize, &'a str)>,
) -> Option<usize> {
    let mut segments = segments.into_iter();
    let (first_index, first_element) = segments.next()?;
    let prefix_len = STORAGE_WORD_PREFIX_STR.len();
    if !mirror.starts_with(STORAGE_WORD_PREFIX_STR)
        || !mirror.ends_with(')')
        || mirror.as_bytes().get(prefix_len) != Some(&b'(')
    {
        return None;
    }
    // Body emptiness must be judged by length, not by the last body byte: a
    // value may itself end in `(` (e.g. `a[0]='a('`), so `ends_with('(')`
    // would wrongly drop the separator.
    let need_separator = mirror.len() != prefix_len + 2;
    mirror.truncate(mirror.len() - 1);
    let start = mirror.len();
    if need_separator {
        mirror.push(' ');
    }
    push_indexed_segment(mirror, first_index, first_element);
    for (index, element) in segments {
        mirror.push(' ');
        push_indexed_segment(mirror, index, element);
    }
    mirror.push(')');
    Some(start)
}

/// `append_indexed_mirror_segments` for one element write, keeping the parsed
/// view in step. `replaced` says `index` was already bound.
pub(in crate::executor) fn append_indexed_element_segment(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    index: usize,
    element: &str,
    replaced: bool,
) -> bool {
    let mut segment = [STORAGE_WORD_PREFIX_STR, "("].concat();
    let start = segment.len();
    push_indexed_segment(&mut segment, index, element);
    segment.push(')');
    if env_vars.must_fold_before(name, &segment) {
        let folded = env_vars
            .get(name)
            .map(|mirror| format_indexed_array_storage(indexed_array_entries(mirror)));
        env_vars.insert(name.to_string(), folded.unwrap_or_default());
    }
    let change = ElementEdit::SetIndexed {
        segment: &segment,
        replaced,
    };
    env_vars.edit_element(name, change, |mirror| {
        if !mirror.ends_with(')') || !mirror.starts_with(&segment[..start]) {
            return false;
        }
        mirror.pop();
        if mirror.len() != start {
            mirror.push(' ');
        }
        mirror.push_str(&segment[start..]);
        true
    })
}

/// The assoc counterpart: `assoc_storage_append_element` with the parsed view
/// kept in step.
pub(in crate::executor) fn append_assoc_element_segment(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    key: &str,
    value: &str,
    replaced: bool,
) -> bool {
    let mut segment = String::from("()");
    if !crate::executor::assignment_helpers::assoc_storage_append_element(&mut segment, key, value)
    {
        return false;
    }
    if env_vars.must_fold_before(name, &segment) {
        let folded = env_vars.get(name).map(|mirror| {
            crate::executor::assignment_helpers::format_assoc_storage(
                crate::executor::assignment_helpers::assoc_entries(mirror),
            )
        });
        env_vars.insert(name.to_string(), folded.unwrap_or_default());
    }
    let change = ElementEdit::SetAssoc {
        segment: &segment,
        replaced,
    };
    env_vars.edit_element(name, change, |mirror| {
        crate::executor::assignment_helpers::assoc_storage_append_element(mirror, key, value)
    })
}

/// The removal twin of `append_indexed_mirror_segments`: cut the segments of
/// `index` out of a mirror without parsing or re-rendering the others.
/// `false` leaves the value untouched.
pub(in crate::executor) fn remove_indexed_mirror_segment(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    index: usize,
    element: &str,
    count: usize,
) -> bool {
    let mut segment = String::new();
    push_indexed_segment(&mut segment, index, element);
    let prefix = [STORAGE_WORD_PREFIX_STR, "("].concat();
    if cut_mirror_segment(
        env_vars,
        name,
        &prefix,
        &segment,
        count,
        ElementEdit::RemoveIndexed(index),
    ) {
        return true;
    }
    let head = format!("[{index}]=");
    cut_mirror_segments(
        env_vars,
        name,
        &prefix,
        &head,
        &segment,
        &[],
        ElementEdit::RemoveIndexed(index),
    )
}

/// Assoc counterpart: the mirror is `([k]=v ...)` in the form
/// `assoc_storage_append_element` writes. Entry order is the string's order,
/// so cutting one key's segments is what re-rendering the other entries
/// yields.
pub(in crate::executor) fn remove_assoc_mirror_segment(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    key: &str,
    element: &str,
    count: usize,
) -> bool {
    let quoted = crate::executor::assignment_helpers::quote_assoc_key(key);
    let head = ["[", &quoted, "]="].concat();
    let segment = [
        &head,
        crate::executor::assignment_helpers::quote_assoc_storage_value(element).as_str(),
    ]
    .concat();
    if cut_mirror_segment(
        env_vars,
        name,
        "(",
        &segment,
        count,
        ElementEdit::RemoveAssoc(key),
    ) {
        return true;
    }
    // Spellings of the same key another writer could have used: one of them
    // left behind would bring the element back.
    let escaped: String = key
        .chars()
        .flat_map(|ch| {
            matches!(ch, '"' | '\\' | '`' | '$')
                .then_some('\\')
                .into_iter()
                .chain([ch])
        })
        .collect();
    let others: Vec<String> = [
        format!("[{key}]="),
        format!("[\"{escaped}\"]="),
        format!("['{key}']="),
    ]
    .into_iter()
    .filter(|other| *other != head)
    .collect();
    cut_mirror_segments(
        env_vars,
        name,
        "(",
        &head,
        &segment,
        &others,
        ElementEdit::RemoveAssoc(key),
    )
}

/// Cut every segment starting with `head` out of `name`'s `prefix ... )`
/// mirror. An overwrite appends a second segment for the same key, so there
/// may be several; the last one is the live binding and must be `segment`.
fn cut_mirror_segments(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    prefix: &str,
    head: &str,
    segment: &str,
    others: &[String],
    change: ElementEdit<'_>,
) -> bool {
    let Some(body) = env_vars
        .get(name)
        .and_then(|mirror| mirror.strip_prefix(prefix))
        .and_then(|rest| rest.strip_suffix(')'))
    else {
        return false;
    };
    let Some(found) = find_segments(body, head, segment, others) else {
        return false;
    };
    env_vars.edit_element(name, change, |mirror| {
        // Back to front, so the earlier offsets stay valid. Each segment takes one
        // separator along: the one before, or for the first segment the one after.
        for (start, end) in found.into_iter().rev() {
            let len = mirror.len() - prefix.len() - 1;
            let range = if start == 0 {
                0..end + usize::from(end < len)
            } else {
                start - 1..end
            };
            mirror.replace_range(range.start + prefix.len()..range.end + prefix.len(), "");
        }
        true
    })
}

/// Byte ranges of the segments of `body` that start with `head`. `None` when
/// the text cannot be edited safely: a spelling a re-render could change
/// (`$'...'`, control or carrier characters), another spelling of the key, or
/// a last segment that is not `segment`. The checks are plain byte passes the
/// compiler vectorises; nothing here allocates per element.
fn find_segments(
    body: &str,
    head: &str,
    segment: &str,
    others: &[String],
) -> Option<Vec<(usize, usize)>> {
    let bytes = body.as_bytes();
    // 0xEE/0xEF lead the private use area (carrier characters).
    let unusual = any_byte(bytes, |byte| (byte < 0x20) | (byte & 0xfe == 0xee));
    if unusual
        || find_bytes(bytes, b"$'", 0).is_some()
        || others
            .iter()
            .any(|other| find_bytes(bytes, other.as_bytes(), 0).is_some())
    {
        return None;
    }
    let mut found: Vec<(usize, usize)> = Vec::new();
    let (mut scanned, mut quoted) = (0, false);
    let mut from = 0;
    while let Some(at) = find_bytes(bytes, head.as_bytes(), from) {
        from = at + 1;
        quoted = quote_state(&bytes[scanned..at], quoted)?;
        scanned = at;
        if quoted {
            continue;
        }
        if at != 0 && bytes[at - 1] != b' ' {
            return None;
        }
        let mut end = at + head.len();
        let mut inside = false;
        while end < bytes.len() && (inside || bytes[end] != b' ') {
            match bytes[end] {
                b'"' => inside = !inside,
                b'\\' if inside => end += 1,
                _ => {}
            }
            end += 1;
        }
        if inside || end > bytes.len() {
            return None;
        }
        found.push((at, end));
    }
    let &(start, end) = found.last()?;
    (&body[start..end] == segment).then_some(found)
}

/// Bytes a block pass covers: large enough for the compiler to vectorise.
const BLOCK: usize = 64;

/// `bytes.iter().any(wanted)`, testing a whole block before it can stop so
/// the loop vectorises.
fn any_byte(bytes: &[u8], wanted: impl Fn(u8) -> bool) -> bool {
    let (blocks, rest) = bytes.as_chunks::<BLOCK>();
    blocks.iter().any(|block| {
        block
            .iter()
            .fold(0u8, |any, &byte| any | u8::from(wanted(byte)))
            != 0
    }) || rest.iter().any(|&byte| wanted(byte))
}

/// Whether a double-quoted span is open after `bytes`, given the state before
/// them. `None` for a backslash or single quote outside quotes, which no
/// canonical render writes.
fn quote_state(bytes: &[u8], mut quoted: bool) -> Option<bool> {
    if !any_byte(bytes, |byte| (byte == b'\\') | (byte == b'\'')) {
        // Parity only: one lane-wise xor per block, folded at the end.
        let mut lanes = [0u8; BLOCK];
        let (blocks, rest) = bytes.as_chunks::<BLOCK>();
        for block in blocks {
            for (lane, &byte) in lanes.iter_mut().zip(block) {
                *lane ^= u8::from(byte == b'"');
            }
        }
        let odd = rest
            .iter()
            .fold(0u8, |odd, &byte| odd ^ u8::from(byte == b'"'));
        let odd = lanes.iter().fold(odd, |odd, &lane| odd ^ lane);
        return Some(quoted ^ (odd == 1));
    }
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => quoted = !quoted,
            b'\\' if quoted => index += 1,
            b'\\' | b'\'' if !quoted => return None,
            _ => {}
        }
        index += 1;
    }
    Some(quoted)
}

/// First offset of `needle` in `hay` at or after `from`. Whole blocks with no
/// position matching the needle's first two and last bytes are skipped.
fn find_bytes(hay: &[u8], needle: &[u8], mut from: usize) -> Option<usize> {
    let len = needle.len();
    let last = (hay.len().checked_sub(len))?;
    let (first, second, tail) = (needle[0], needle[1], needle[len - 1]);
    while from <= last {
        // Candidates are tested a block at a time; the short tail one by one.
        if from + BLOCK <= last + 1 {
            let lane = |offset: usize| <&[u8; BLOCK]>::try_from(&hay[from + offset..][..BLOCK]);
            let (Ok(heads), Ok(nexts), Ok(tails)) = (lane(0), lane(1), lane(len - 1)) else {
                return None;
            };
            let mut any = 0u8;
            for at in 0..BLOCK {
                any |= u8::from(heads[at] == first)
                    & u8::from(nexts[at] == second)
                    & u8::from(tails[at] == tail);
            }
            if any == 0 {
                from += BLOCK;
                continue;
            }
        }
        let end = (from + BLOCK).min(last + 1);
        if let Some(offset) = (from..end).find(|&at| &hay[at..at + len] == needle) {
            return Some(offset);
        }
        from = end;
    }
    None
}

/// Cut `segment` and one separating space out of `name`'s `prefix ... )`
/// mirror, only when what stays behind is what a full render would write. A
/// string already known canonical whose last segment is the target is cut
/// without being read; anything else is scanned once.
fn cut_mirror_segment(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    prefix: &str,
    segment: &str,
    count: usize,
    change: ElementEdit<'_>,
) -> bool {
    let canonical = env_vars.is_canonical_array(name);
    let Some(body) = env_vars
        .get(name)
        .and_then(|mirror| mirror.strip_prefix(prefix))
        .and_then(|rest| rest.strip_suffix(')'))
    else {
        return false;
    };
    // In a canonical body no quoted value can end in a whole segment (its
    // quotes are escaped), so a matching tail is the element itself.
    let tail = body
        .strip_suffix(segment)
        .filter(|head| canonical && (head.is_empty() || head.ends_with(' ')))
        .map(str::len);
    let known = || {
        canonical
            .then(|| find_known_segment(body, segment))
            .flatten()
    };
    let Some(at) = tail
        .or_else(known)
        .or_else(|| find_canonical_segment(body, segment, count))
    else {
        return false;
    };
    // Take one separator along: the one before, or for the first segment the
    // one after.
    let end = at + segment.len();
    let range = if at == 0 {
        0..end + usize::from(end < body.len())
    } else {
        at - 1..end
    };
    let range = range.start + prefix.len()..range.end + prefix.len();
    if !canonical {
        env_vars.mark_canonical_array(name);
    }
    env_vars.edit_element(name, change, |mirror| {
        mirror.replace_range(range, "");
        true
    })
}

/// Offset of `segment` in a mirror body that is already in canonical form:
/// exactly `count` top-level segments (an appended overwrite leaves more,
/// which only a full render folds) and no byte whose re-render could differ
/// from its current spelling (`$'...'`, control or carrier characters).
fn find_canonical_segment(body: &str, segment: &str, count: usize) -> Option<usize> {
    let bytes = body.as_bytes();
    let heads = |at: usize| {
        bytes[at..].starts_with(segment.as_bytes())
            && matches!(bytes.get(at + segment.len()), None | Some(b' '))
    };
    let mut found = heads(0).then_some(0);
    let mut segments = 1;
    let mut quoted = false;
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => quoted = !quoted,
            b'\\' if quoted => index += 1,
            b' ' if !quoted => {
                segments += 1;
                if found.is_none() && heads(index + 1) {
                    found = Some(index + 1);
                }
            }
            b'\\' | b'\'' if !quoted => return None,
            // 0xEE/0xEF lead the private use area (carrier characters).
            0..=0x1f | 0xee | 0xef => return None,
            b'$' if bytes.get(index + 1) == Some(&b'\'') && !quoted => return None,
            _ => {}
        }
        index += 1;
    }
    found.filter(|_| !quoted && segments == count)
}

/// `find_canonical_segment` for a body already known canonical: a substring
/// search. A match counts when it starts the body or follows a quote that can
/// only be closing one: not escaped, and not after `=` or `[` (which open a
/// value or a key). `None` leaves the answer to the scan.
fn find_known_segment(body: &str, segment: &str) -> Option<usize> {
    let bytes = body.as_bytes();
    let boundary = |at: usize| {
        at == 0
            || (at >= 3
                && bytes[at - 1] == b' '
                && bytes[at - 2] == b'"'
                && !matches!(bytes[at - 3], b'=' | b'[')
                && bytes[..at - 2]
                    .iter()
                    .rev()
                    .take_while(|&&byte| byte == b'\\')
                    .count()
                    % 2
                    == 0)
    };
    body.match_indices(segment)
        .map(|(at, _)| at)
        .find(|&at| boundary(at))
}

/// Append the decimal spelling of `value` to `out` without allocating (the
/// element-fill hot path appends one segment per write, so the index digits
/// must not cost a `to_string`).
fn push_decimal(out: &mut String, mut value: usize) {
    let mut digits = [0u8; 20];
    let mut start = digits.len();
    loop {
        start -= 1;
        digits[start] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    // Every byte is an ASCII digit, so the slice is valid UTF-8.
    out.push_str(std::str::from_utf8(&digits[start..]).unwrap_or("0"));
}

/// Append one `[index]=<quoted>` render segment to `mirror`, byte-identical
/// to `format!("[{index}]={}", quote_array_value(value))` but without the
/// two intermediate `String` allocations for the plain (double-quotable)
/// value form — the shape every numeric fill element takes. Non-plain
/// values still ride the full quoter.
fn push_indexed_segment(mirror: &mut String, index: usize, value: &str) {
    mirror.push('[');
    push_decimal(mirror, index);
    mirror.push_str("]=");
    if quote_array_value_is_plain(value) {
        mirror.push('"');
        mirror.push_str(value);
        mirror.push('"');
    } else {
        mirror.push_str(&quote_array_value(value));
    }
}

/// Sync (or invalidate) the structured cell from a rendered mirror value.
/// Only the indexed storage render (`STORAGE_WORD_PREFIX`) syncs; any other
/// shape (plain scalar text, assoc `([k]=v)`) drops an indexed cell so the
/// mirror stays authoritative for it. Assoc cells are left exactly as they
/// were — associative arrays are out of Phase 1a scope.
pub(crate) fn sync_typed_indexed_storage(
    store: &mut crate::shell::VariableStore,
    name: &str,
    storage: &str,
) {
    if storage.starts_with(STORAGE_WORD_PREFIX) {
        // Reuse the memoised parse directly. `indexed_array_entries` would
        // deep-copy the whole map into a local and `sync_typed_indexed_array`
        // would copy it again; taking the `Arc` means one copy total. The
        // renderer that produced `storage` always feeds the memo first
        // (`format_indexed_array_storage` / `format_indexed_array_values`),
        // so this is a hit in the compound-write path (rubash#616 1a).
        let parsed = indexed_array_entries_cached(storage);
        // Append-shaped writes (compound `a+=(...)` in a loop) get the tail
        // only; the retained prefix is verified, so this is still exactly
        // `parsed`. Everything else rebuilds.
        if store.extend_indexed_array_from_parsed(name, &parsed) {
            return;
        }
        let mapped = parsed
            .iter()
            .map(|(index, value)| (i64::try_from(*index).unwrap_or(i64::MAX), value.clone()));
        if store.replace_indexed_array_entries(name, mapped).is_err() {
            drop_typed_indexed_array(store, name);
        }
    } else {
        drop_typed_indexed_array(store, name);
    }
}

/// Remove only an indexed structured cell (assoc/scalar cells keep their
/// pre-1a behavior untouched). Used whenever a mirror write bypasses the
/// indexed sync paths.
pub(crate) fn drop_typed_indexed_array(store: &mut crate::shell::VariableStore, name: &str) {
    if matches!(
        store.get(name).map(|variable| &variable.value),
        Some(crate::shell::ShellValue::IndexedArray(_))
    ) {
        store.remove(name);
    }
}

/// Assoc analogue of `sync_typed_indexed_array`: structured-cell
/// synchronization for associative arrays. `shell_state.variables`
/// (`ShellValue::AssociativeArray`) is the O(1) `${A[k]}` truth — GNU reads
/// it with `assoc_reference` (assoc.c:120, a single `hash_search`, never a
/// table walk) — while the rendered `env_vars` string stays the projection
/// every storage reader sees. `entries` always comes from the same parse the
/// mirror render folds (`dedupe_assoc_entries`), so the structured key set
/// equals the mirror-derived key set by construction. A readonly refusal
/// would leave the structured cell older than the mirror — drop it so reads
/// fall back to the mirror projection.
pub(crate) fn sync_typed_assoc_array(
    store: &mut crate::shell::VariableStore,
    name: &str,
    entries: &[(String, String)],
) {
    if store
        .replace_associative_array(
            name,
            entries
                .iter()
                .map(|(key, value)| (key.clone(), value.clone())),
        )
        .is_err()
    {
        drop_typed_assoc_array(store, name);
    }
}

/// Outcome of a fast-append typed-cell upsert: the caller uses it to schedule
/// the next canonical render without over-compacting a growing fill.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum AssocElementUpsert {
    /// The key was absent: the mirror gained a NEW canonical segment, so the
    /// append produced no duplicate and the mirror is still compact.
    NewKey,
    /// The key already existed: the mirror now carries a duplicate segment
    /// that a canonical render must eventually fold.
    Overwrote,
    /// No synced assoc cell to update (absent, wrong shape, or readonly): the
    /// mirror grew but the cell did not, so the caller must force a canonical
    /// re-sync.
    NoCell,
}

/// Fast-append assoc write path (the rubash#618 budget scheme): the mirror
/// grows by one `[k]=v` segment without a re-parse, so there is no canonical
/// entry list to sync from. Upsert in place when the cell is already an assoc
/// cell (the same O(1) `assoc_insert` shape GNU uses); report a missing or
/// wrong-shape cell to the caller — the next canonical write re-syncs it. A
/// readonly cell would go stale behind the mirror write, so drop it instead.
pub(crate) fn upsert_typed_assoc_element(
    store: &mut crate::shell::VariableStore,
    name: &str,
    key: &str,
    value: &str,
) -> AssocElementUpsert {
    let Some(variable) = store.get_mut(name) else {
        return AssocElementUpsert::NoCell;
    };
    if variable.readonly {
        drop_typed_assoc_array(store, name);
        return AssocElementUpsert::NoCell;
    }
    if let crate::shell::ShellValue::AssociativeArray(entries) = &mut variable.value {
        // GNU assoc.c assoc_insert: overwrite an existing binding in place.
        // Reusing the stored key's allocation on the overwrite arm keeps a
        // same-key burst (the common `m[k]=v` hot shape) from allocating a
        // fresh key String per write.
        match entries.get_mut(key) {
            Some(slot) => {
                *slot = value.to_string();
                AssocElementUpsert::Overwrote
            }
            None => {
                entries.insert(key.to_string(), value.to_string());
                AssocElementUpsert::NewKey
            }
        }
    } else {
        AssocElementUpsert::NoCell
    }
}

/// Remove only an assoc structured cell (indexed/scalar cells keep their
/// behavior untouched). Used whenever a mirror write bypasses the assoc
/// sync paths; reads then fall back to the mirror projection.
pub(crate) fn drop_typed_assoc_array(store: &mut crate::shell::VariableStore, name: &str) {
    if matches!(
        store.get(name).map(|variable| &variable.value),
        Some(crate::shell::ShellValue::AssociativeArray(_))
    ) {
        store.remove(name);
    }
}

/// Assoc analogue of `sync_typed_indexed_storage`: sync (or invalidate) the
/// structured assoc cell from a rendered mirror value. The caller gates on
/// the ASSOC mark; any shape that is not an assoc render drops the cell so
/// the mirror stays authoritative. Reuses the memoised assoc parse, so the
/// compound-write path hits the previous write's render instead of
/// re-scanning it.
pub(crate) fn sync_typed_assoc_storage(
    store: &mut crate::shell::VariableStore,
    name: &str,
    storage: &str,
) {
    if storage.starts_with(STORAGE_WORD_PREFIX) {
        // Indexed render — not an assoc cell's shape; drop so the mirror
        // stays authoritative.
        drop_typed_assoc_array(store, name);
        return;
    }
    if storage.starts_with('(') && storage.ends_with(')') {
        let parsed = crate::executor::assignment_helpers::assoc_entries(storage);
        sync_typed_assoc_array(store, name, &parsed);
    } else {
        drop_typed_assoc_array(store, name);
    }
}

/// rubash#616 (1a): dense typed replace for writers that render their own
/// values (read -a, declare sync). A refused write — a readonly typed cell
/// while the mirror write still lands (read -a on a readonly array) — must
/// not leave the structured cell shadowing the mirror, so drop it and let
/// reads fall back to the mirror projection.
pub(crate) fn replace_typed_indexed_array<I, V>(
    store: &mut crate::shell::VariableStore,
    name: &str,
    values: I,
) where
    I: IntoIterator<Item = V>,
    V: Into<String>,
{
    if store.replace_indexed_array(name, values).is_err() {
        drop_typed_indexed_array(store, name);
    }
}

/// rubash#616 (Q4 escape hatch): `RUBASH_ARRAY_STORE=0` bypasses structured
/// length reads. Writes still sync, so toggling the variable is safe in
/// both directions (no stale cell can be observed after re-enabling).
pub(in crate::executor) fn array_store_enabled(
    env_vars: &crate::shell::var_table::VarTable,
) -> bool {
    env_vars
        .get("RUBASH_ARRAY_STORE")
        .is_none_or(|value| value.as_str() != "0")
}

/// rubash#616 (1a): runtime array replacers (mapfile, compgen -V, the
/// COMP_WORDS/BASH_SOURCE/BASH_LINENO stacks) refresh the structured cell
/// alongside the mirror so `${#name[@]}` reads the fresh count.
/// `init.rs` keeps the plain mirror form: startup BASH_* arrays never gain
/// a typed cell there, so reads fall back to the mirror.
pub(in crate::executor) fn store_indexed_array_state(
    state: &mut crate::shell::ShellState,
    name: &str,
    values: Vec<String>,
) {
    let entries: BTreeMap<usize, String> = values.iter().cloned().enumerate().collect();
    sync_typed_indexed_array(&mut state.variables, name, &entries);
    store_indexed_array(&mut state.env_vars, name, values);
}

/// GNU subst.c:4807 dequote_string: strip every CTLESC carrier pair, keeping
/// the protected character (CTLESC + CTLESC yields a literal CTLESC byte,
/// matching GNU). A trailing lone CTLESC contributes nothing.
pub(in crate::executor) fn dequote_ctlesc_pairs(value: &str) -> String {
    if !value.contains(crate::executor::markers::CTLESC) {
        return value.to_string();
    }
    let mut output = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch == crate::executor::markers::CTLESC {
            if let Some(data) = chars.next() {
                output.push(data);
            }
        } else {
            output.push(ch);
        }
    }
    output
}

pub(in crate::executor) fn quote_array_value(value: &str) -> String {
    // perf rubash#680 (mapfile store-side): fast path for values that need
    // no escaping. GNU array.c:948-989 array_to_assign wraps every element
    // via ansic_quote only when ansic_shouldquote fires (strtrans.c:341)
    // and via sh_double_quote otherwise; sh_double_quote (shquote.c:134)
    // escapes only slashify_in_quotes (`\`$"\n`, syntax.h:26), so a
    // printable-ASCII value outside that set renders as `"value"` verbatim.
    // Whitelist-only (rubash#117): anything else falls through below.
    if quote_array_value_is_plain(value) {
        let mut out = String::with_capacity(value.len() + 2);
        out.push('"');
        out.push_str(value);
        out.push('"');
        return out;
    }
    // The element value reaching storage may still carry the lexer's
    // data-quote markers for $'...'-decoded quotes (U+E010/U+E011, the
    // CTLESC analog for the protection GNU gives decoded bytes via
    // sh_single_quote at parse.y:5566-5575). The markers exist so
    // intermediate quote removal can tell data quotes from syntax quotes;
    // the array cell holds the real character, exactly like GNU's
    // assign_compound_array_list stores the dequoted word bytes
    // (arrayfunc.c:700+). Restoring here — at the storage serialization
    // boundary — keeps the rendered \x1d(...) form printable verbatim by
    // declare -p (a bare marker inside "..." printed raw) while
    // decode_rendered_array_value still hands readers the real quote
    // (issue #109: `x=($'a"b')` then `declare -p x` printed the E011
    // carrier bytes instead of "a\"b").
    // E400-aware (rubash#840): a typed `$'\uE010'`/`$'\uE011'` arrives
    // as the escaped member of an E400 pair and is user data — only BARE
    // carriers restore; the pair stays transport for the read-back
    // boundary (cell/mirror parity).
    let value = crate::executor::markers::restore_bare_sentinels(
        value,
        &[
            (crate::executor::markers::ANSI_C_QUOTE_MARKER, "'"),
            (crate::executor::markers::ANSI_C_DQUOTE_MARKER, "\""),
        ],
    );
    // GNU expand_string_assignment (subst.c:4345-4353) ends every expanded
    // assignment RHS word with dequote_list -> dequote_string
    // (subst.c:4807), stripping the CTLESC carrier pairs that the walker
    // left on quoted glob characters before the value is bound. Testing
    // ansic_shouldquote on the transport text instead octal-escaped the
    // carriers themselves, so `local o=(-f -X "$x")` with x='!*.*' stored
    // $'\021!\021*...' and the carrier bytes resurfaced as data at every
    // later display of the element (rubash#145 `_filedir md` panic).
    // Strip the pairs at this same boundary. Genuine control-byte data
    // travels as U+E000 raw-byte marker pairs, never as a bare \x11, so
    // this pass cannot touch it.
    let value = dequote_ctlesc_pairs(&value);
    let value = value.as_str();
    // GNU array.c array_to_assign (947-989) / array_to_kvpair (895-945):
    // every element value goes through ansic_quote when it holds a
    // non-printing character (strtrans.c ansic_shouldquote, 341-361) and
    // through sh_double_quote otherwise. Printable non-ASCII stays in the
    // double-quoted form (ansic_wshouldquote passes it).
    // Storage transport safety (niubash#1312, UTF-8-locale face): the
    // serialized element is re-parsed at readback, so marker-zone text
    // must take the storage ansic form even when the locale deems the
    // decoded char printable. ansic_shouldquote resolves E400 pairs
    // before judging printability, so a literal U+E308 element passes
    // it under a UTF-8 locale and the sh_double_quote form below would
    // leave the pair raw inside "..."; the re-parse resolves the pair
    // to a bare U+E308 and claims it as the hoisted-backslash carrier,
    // storing a single backslash for the user's character. A non-UTF-8
    // locale already ansic-quotes the same value (every high-bit byte
    // forces quoting); this aligns the locales for storage only — the
    // declare/display faces keep the shared GNU rendering.
    if ansic_shouldquote(value)
        || value
            .chars()
            .any(crate::executor::markers::is_marker_zone_char)
    {
        return ansic_quote_impl(value, true);
    }

    format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('$', "\\$")
            .replace('\u{60}', "\\`")
    )
}

/// shquote.c sh_contains_shell_metas (376-407): returns 1 if the string
/// contains shell metacharacters that force quoting of a bare word.
/// Whitelist for the `quote_array_value` fast path: non-empty ASCII that is
/// printable (so strtrans.c:341 `ansic_shouldquote` stays false) and holds
/// none of the sh_double_quote escapes (shquote.c:134 over
/// slashify_in_quotes, syntax.h:26). Markers/CTLESC/non-ASCII fail the byte
/// test and fall through to the full path.
fn quote_array_value_is_plain(value: &str) -> bool {
    !value.is_empty()
        && value.bytes().all(|b| {
            matches!(
                b,
                b'0'..=b'9'
                    | b'A'..=b'Z'
                    | b'a'..=b'z'
                    | b' '
                    | b'_' | b'-' | b'+' | b'.' | b'/' | b',' | b':' | b'='
            )
        })
}

pub(in crate::executor) fn sh_contains_shell_metas(value: &str) -> bool {
    let chars: Vec<char> = value.chars().collect();
    for (index, ch) in chars.iter().enumerate() {
        match ch {
            ' ' | '\t' | '\n' | '\'' | '"' | '\\' | '|' | '&' | ';' | '(' | ')' | '<' | '>'
            | '!' | '{' | '}' | '*' | '[' | '?' | ']' | '^' | '$' | '`' => return true,
            '~' => {
                if index == 0 || chars[index - 1] == '=' || chars[index - 1] == ':' {
                    return true;
                }
            }
            '#' if index == 0 => {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// assoc.c assoc_to_assign key rule (429-437): `$'...'` for keys holding
/// non-printing characters (ansic_shouldquote), `sh_double_quote` for keys
/// with shell metas, `sh_double_quote` for a bare `*` or `@` key
/// (ALL_ELEMENT_SUB), otherwise the bare key.
pub(in crate::executor) fn quote_assoc_display_key(key: &str) -> String {
    if ansic_shouldquote(key) {
        return ansic_quote(key);
    }
    if sh_contains_shell_metas(key) {
        return format!(
            "\"{}\"",
            key.replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('$', "\\$")
                .replace('\u{60}', "\\`")
        );
    }
    if key.len() == 1 && matches!(key, "*" | "@") {
        return format!("\"{key}\"");
    }
    key.to_string()
}

/// strtrans.c ansic_shouldquote (341-361): dollar-single-quote quoting is
/// value holds a non-printing byte. High-bit bytes follow the UTF-8-locale
/// multibyte path (351-354): a printable decoded character is fine, an
/// undecodable or non-printing one forces quoting.
pub(crate) fn ansic_shouldquote(value: &str) -> bool {
    // strtrans.c ansic_shouldquote (341-361) tests the raw byte stream;
    // raw-byte markers (U+E000 series) must decode first or a stored
    // non-printing byte reads as a printable PUA wide char.
    let bytes = crate::executor::substitution_metadata::shell_text_to_raw_bytes(value);
    // R8: one locale read per walk, not per decoded character.
    let utf8 = crate::locale::is_utf8();
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte < 0x80 {
            if !is_print_byte(byte) {
                return true;
            }
            index += 1;
            continue;
        }
        match decode_utf8_char(&bytes[index..]) {
            // The multibyte pass-through is the UTF-8-locale branch of
            // strtrans.c:351-354; under a non-UTF-8 locale (LC_ALL=C)
            // every high-bit byte is non-printing and forces quoting
            // (rubash#1464).
            Some(ch) if utf8 && is_printable_wide(ch) => index += ch.len_utf8(),
            _ => return true,
        }
    }
    false
}

/// strtrans.c ansic_quote (230-308): the $'...' form with the named C
/// escapes, backslash and single-quote escaped, printable bytes (and whole
/// printable UTF-8 characters under a UTF-8 locale, 266-282) literal, and
/// every other byte as a three-digit octal escape (291-294).
pub(crate) fn ansic_quote(value: &str) -> String {
    ansic_quote_impl(value, false)
}

/// Storage-serialization variant of [`ansic_quote`]: with
/// `octal_escape_zone`, a registry-zone char is octal-escaped byte by
/// byte even under a UTF-8 locale, where the display form emits the
/// printable wide char raw. The array storage form is re-parsed at
/// readback, and a raw zone char inside either quoting form is
/// indistinguishable from a live carrier there (niubash#1312: a
/// literal U+E308 element came back as a single backslash). Values
/// without zone chars serialize identically under both variants.
fn ansic_quote_impl(value: &str, octal_escape_zone: bool) -> String {
    // strtrans.c ansic_quote (230-308) walks the raw byte stream; decode
    // raw-byte markers first (same boundary as ansic_quote_with_markers in
    // execution_misc.rs) so stored non-printing bytes render as octal.
    let bytes = crate::executor::substitution_metadata::shell_text_to_raw_bytes(value);
    let mut out = String::with_capacity(4 * bytes.len() + 4);
    // R8: one locale read per walk, not per decoded character.
    let utf8 = crate::locale::is_utf8();
    out.push_str("$'");
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        match byte {
            0x1b => {
                out.push_str("\\E");
                index += 1;
            }
            0x07 => {
                out.push_str("\\a");
                index += 1;
            }
            0x08 => {
                out.push_str("\\b");
                index += 1;
            }
            0x09 => {
                out.push_str("\\t");
                index += 1;
            }
            0x0a => {
                out.push_str("\\n");
                index += 1;
            }
            0x0b => {
                out.push_str("\\v");
                index += 1;
            }
            0x0c => {
                out.push_str("\\f");
                index += 1;
            }
            0x0d => {
                out.push_str("\\r");
                index += 1;
            }
            b'\\' => {
                out.push_str("\\\\");
                index += 1;
            }
            b'\'' => {
                out.push_str("\\'");
                index += 1;
            }
            0x20..=0x7e => {
                out.push(byte as char);
                index += 1;
            }
            _ if byte >= 0x80 => match decode_utf8_char(&bytes[index..]) {
                // Whole-character literal output is the UTF-8-locale
                // branch (strtrans.c:266-282); under a non-UTF-8 locale
                // each high-bit byte falls to the octal arm below, one
                // byte at a time (rubash#1464).
                Some(ch)
                    if utf8
                        && is_printable_wide(ch)
                        && !(octal_escape_zone
                            && crate::executor::markers::is_marker_zone_char(ch)) =>
                {
                    out.push(ch);
                    index += ch.len_utf8();
                }
                _ => {
                    push_octal_escape(&mut out, byte);
                    index += 1;
                }
            },
            _ => {
                push_octal_escape(&mut out, byte);
                index += 1;
            }
        }
    }
    out.push('\'');
    out
}

fn push_octal_escape(out: &mut String, byte: u8) {
    out.push('\\');
    out.push((b'0' + ((byte >> 6) & 0o7)) as char);
    out.push((b'0' + ((byte >> 3) & 0o7)) as char);
    out.push((b'0' + (byte & 0o7)) as char);
}

/// strtrans.c ISPRINT for single-byte characters.
fn is_print_byte(byte: u8) -> bool {
    (0x20..=0x7e).contains(&byte)
}

/// strtrans.c iswprint under a UTF-8 locale (ansic_wshouldquote's
/// mbstowcs + iswprint walk, strtrans.c:312-336): glibc's print class is
/// the complement of its cntrl table — category Cc plus the
/// line/paragraph separators U+2028/U+2029 are non-printing
/// (locale.rs is_glibc_cntrl, the model printf's ansic_char_printable
/// verified against the glibc oracle for rubash#3942), while Cf format
/// characters (U+200B, U+00AD, U+FEFF) print. Rust's is_control() alone
/// misses the two separators (rubash#3946).
fn is_printable_wide(ch: char) -> bool {
    !crate::locale::is_glibc_cntrl(ch)
}

/// Decode one UTF-8 character at the slice start; None for an invalid or
/// truncated sequence (the mbrtowc MB_INVALIDCH/MB_NULLWCH cases).
fn decode_utf8_char(bytes: &[u8]) -> Option<char> {
    let len = match bytes.first()? {
        0x00..=0x7f => 1,
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return None,
    };
    if bytes.len() < len {
        return None;
    }
    std::str::from_utf8(&bytes[..len])
        .ok()
        .and_then(|s| s.chars().next())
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

fn rendered_array_values(value: &str) -> Vec<String> {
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
mod tests {
    use super::*;
    use crate::shell::{ShellValue, VariableStore};
    use std::collections::BTreeMap;

    #[test]
    fn quoted_member_inverse_agrees_with_storage_unquote() {
        for value in ["", "  ", "a b", "C:/x/y", "a+=b", "dir/file_1.rs", "-a,b:c"] {
            let quoted = quote_array_value(value);
            assert_eq!(plain_quoted_member(&quoted), Some(value));
            assert_eq!(
                decode_rendered_array_value(&quoted),
                unquote_storage_value(&quoted)
            );
        }
        let escaped_ansi_c_quote = format!("\"{LITERAL_CHAR_ESCAPE}{ANSI_C_QUOTE_MARKER}\"");
        for raw in [
            "",
            "\"",
            "'a'",
            r#""x"y""#,
            r#""x\\y""#,
            r#""x\"y""#,
            r#""$v""#,
            r#""[1]=x""#,
            r#""*""#,
            r#""雪""#,
            "\"\x11a\"",
            escaped_ansi_c_quote.as_str(),
        ] {
            assert_eq!(plain_quoted_member(raw), None, "{raw:?}");
            assert_eq!(decode_rendered_array_value(raw), unquote_storage_value(raw));
        }
    }

    #[test]
    fn indexed_range_respects_sparse_offsets_and_empty_values() {
        use super::super::array_parameter_slice as slice;

        let text =
            format!("{STORAGE_WORD_PREFIX_STR}([9]=\"old\" [2]=\"a b\" [5]=\"\" [9]=\"tail\")");
        assert_eq!(slice(&text, 3, Some(2)), ["", "tail"]);
        assert_eq!(slice(&text, -5, Some(1)), [""]);
        assert_eq!(slice(&text, -1, None), ["tail"]);
        assert_eq!(slice(&text, -10, None), ["a b", "", "tail"]);
        assert!(slice(&text, -11, None).is_empty());
        assert!(slice(&text, 10, None).is_empty());
        assert!(slice(&text, 2, Some(0)).is_empty());
        assert!(slice("()", -1, None).is_empty());
    }

    #[test]
    fn indexed_member_bind_preserves_word_boundaries_and_sparse_index() {
        let vars = crate::shell::var_table::VarTable::default();
        let cwd = std::path::Path::new(".");
        let decode = |base, rhs| {
            super::super::append_array_value(base, None, rhs, "a", false, Some(" :"), &vars, cwd)
                .unwrap()
        };
        let result = decode(
            "()",
            r#"("one two" "" "a+=b" [5]=middle "C:/x y" "a:b" "雪" "*")"#,
        );
        assert_eq!(
            result.entries.unwrap(),
            BTreeMap::from([
                (0, "one two".to_string()),
                (1, String::new()),
                (2, "a+=b".to_string()),
                (5, "middle".to_string()),
                (6, "C:/x y".to_string()),
                (7, "a:b".to_string()),
                (8, "雪".to_string()),
                (9, "*".to_string()),
            ])
        );
        let append = decode("(seed)", r#"("a b" "")"#);
        assert!(append.appended_only);
        assert_eq!(
            append.appended,
            [(1, "a b".to_string()), (2, String::new())]
        );
        let scalar = decode("(seed)", r#""a b""#);
        assert_eq!(scalar.entries.unwrap()[&0], "seed\"a b\"");
    }

    #[test]
    fn indexed_member_bind_keeps_integer_and_case_attributes() {
        let mut vars = crate::shell::var_table::VarTable::default();
        mark_env_name(&mut vars, super::super::UPPERCASE_VARS, "a");
        let cwd = std::path::Path::new(".");
        let decode = |rhs, integer| {
            super::super::append_array_value("()", None, rhs, "a", integer, None, &vars, cwd)
                .unwrap()
                .entries
                .unwrap()
        };
        assert_eq!(decode(r#"("a b")"#, false)[&0], "A B");
        assert_eq!(decode(r#"("2+3")"#, true)[&0], "5");
    }

    #[test]
    fn equal_last_index_and_long_prefix_have_one_final_value() {
        assert_eq!(
            rendered_array_values(r#"([1]="first" [1]="last")"#),
            ["last"]
        );
        let mut text = String::from("(");
        for i in 0..256 {
            text.push_str(&format!("[{i}]=\"v{i}\" "));
        }
        text.push_str("[255]=\"replacement\")");
        let values = rendered_array_values(&text);
        assert_eq!(values.len(), 256);
        assert_eq!(values[0], "v0");
        assert_eq!(values[254], "v254");
        assert_eq!(values[255], "replacement");
    }

    #[test]
    fn empty_replacement_transfers_map_but_populated_append_keeps_delta() {
        let vars = crate::shell::var_table::VarTable::default();
        let cwd = std::path::Path::new(".");
        let decode = |base, rhs| {
            super::super::append_array_value(base, None, rhs, "a", false, None, &vars, cwd).unwrap()
        };
        let replacement = decode("()", "(first second)");
        assert!(!replacement.appended_only);
        assert!(replacement.appended.is_empty());
        assert!(replacement.bad_subscript.is_none());
        assert_eq!(
            replacement.entries.unwrap(),
            BTreeMap::from([(0, "first".to_string()), (1, "second".to_string())])
        );
        let partial = decode("()", "(first [-5]=oops ignored)");
        assert!(partial.bad_subscript.is_some());
        assert_eq!(
            partial.entries.unwrap(),
            BTreeMap::from([(0, "first".to_string())])
        );
        let append = decode("(first)", "(second)");
        assert!(append.appended_only);
        assert!(append.entries.is_none());
        assert_eq!(append.appended, [(1, "second".to_string())]);
    }

    #[test]
    fn ordered_array_render_matches_reference_and_preserves_bytes() {
        let values = ["", "a b", "x\\", "a\" b", "'$", "tab\t", "\n", "雪", "😀"];
        for stride in [1, 7] {
            let entries: BTreeMap<_, _> = values
                .iter()
                .enumerate()
                .map(|(n, v)| (n * stride, v.to_string()))
                .collect();
            let reference = entries
                .iter()
                .map(|(i, v)| format!("[{i}]={}", quote_array_value(v)))
                .collect::<Vec<_>>()
                .join(" ");
            let storage = format_indexed_array_storage(entries.clone());
            assert_eq!(storage, format!("{STORAGE_WORD_PREFIX_STR}({reference})"));
            assert_eq!(array_values(&storage), values);
            assert_eq!(indexed_array_entries_uncached(&storage), entries);
        }
        assert_eq!(
            format_indexed_array_values(Vec::new()),
            format!("{STORAGE_WORD_PREFIX_STR}()")
        );
    }

    #[test]
    fn unordered_or_duplicate_mirror_uses_last_value_in_index_order() {
        let text = "([9]=\"first\" bad [1]=\"a b\"\u{2003}[9]=\"last\" [11]=$'c\\nd')";
        assert_eq!(rendered_array_values(text), ["a b", "last", "c\nd"]);
        assert_eq!(rendered_array_values("invalid"), Vec::<String>::new());
    }

    fn readonly_indexed_store(name: &str, values: &[&str]) -> VariableStore {
        let mut store = VariableStore::default();
        store.set_scalar(name, "").unwrap();
        let entries: BTreeMap<i64, String> = values
            .iter()
            .enumerate()
            .map(|(index, value)| (index as i64, value.to_string()))
            .collect();
        let variable = store.get_mut(name).unwrap();
        variable.value = ShellValue::IndexedArray(entries);
        variable.readonly = true;
        store
    }

    fn usize_entries(values: &[&str]) -> BTreeMap<usize, String> {
        values
            .iter()
            .enumerate()
            .map(|(index, value)| (index, value.to_string()))
            .collect()
    }

    #[test]
    fn readonly_refusal_drops_typed_cell_reads_fall_back_to_mirror() {
        // storage.rs:432-436: a refused write (readonly typed cell while the
        // mirror write still lands, e.g. `read -a` on a readonly array) must
        // not leave the structured cell shadowing the mirror — drop it so
        // reads fall back to the mirror projection.
        let mut store = readonly_indexed_store("RUBASH_DIRTY_RO", &["old0", "old1"]);
        let fresh = usize_entries(&["new0", "new1"]);
        sync_typed_indexed_array(&mut store, "RUBASH_DIRTY_RO", &fresh);
        assert!(
            store.get("RUBASH_DIRTY_RO").is_none(),
            "refused sync must drop the stale typed cell"
        );
        // The landed mirror still serves the fresh values.
        let mirror = format_indexed_array_storage(fresh);
        assert_eq!(array_value_at(&mirror, 0).as_deref(), Some("new0"));
        assert_eq!(array_value_at(&mirror, 1).as_deref(), Some("new1"));
    }

    #[test]
    fn readonly_refusal_drops_typed_cell_on_dense_replace() {
        // Same contract through the dense replacer used by `read -a` /
        // declare sync writers: refusal drops the cell, the mirror stays
        // authoritative.
        let mut store = readonly_indexed_store("RUBASH_DIRTY_RO2", &["old0"]);
        replace_typed_indexed_array(&mut store, "RUBASH_DIRTY_RO2", ["new0"]);
        assert!(
            store.get("RUBASH_DIRTY_RO2").is_none(),
            "refused replace must drop the stale typed cell"
        );
        let mirror = format_indexed_array_values(vec!["new0".to_string()]);
        assert_eq!(array_value_at(&mirror, 0).as_deref(), Some("new0"));
    }

    #[test]
    fn clean_negative_literal_admits_only_dash_nonzero_digits() {
        // The negative-subscript fast lane (executor.rs) must admit exactly
        // the spellings whose shell-arithmetic value equals the literal:
        // `-[1-9][0-9]*`. A leading zero is octal (`-08` is an evalexp
        // error, `-0` is element 0), and whitespace/quotes/signs/expansions
        // keep the full expand+evalexp pipeline with its diagnostics.
        assert_eq!(clean_negative_literal_subscript("-1"), Some(-1));
        assert_eq!(clean_negative_literal_subscript("-10"), Some(-10));
        assert_eq!(clean_negative_literal_subscript("-0"), None);
        assert_eq!(clean_negative_literal_subscript("-08"), None);
        assert_eq!(clean_negative_literal_subscript("-01"), None);
        assert_eq!(clean_negative_literal_subscript("1"), None);
        assert_eq!(clean_negative_literal_subscript("-"), None);
        assert_eq!(clean_negative_literal_subscript("--1"), None);
        assert_eq!(clean_negative_literal_subscript("- 1"), None);
        assert_eq!(clean_negative_literal_subscript("-1 "), None);
        assert_eq!(clean_negative_literal_subscript(" -1"), None);
        assert_eq!(clean_negative_literal_subscript("'-1'"), None);
        assert_eq!(clean_negative_literal_subscript("-$i"), None);
        assert_eq!(clean_negative_literal_subscript(""), None);
        // i64 overflow rides the slow path (whose i128 evalexp owns the
        // diagnostic), exactly like any other rejected spelling.
        assert_eq!(
            clean_negative_literal_subscript("-99999999999999999999"),
            None
        );
    }

    #[test]
    fn indexed_mirror_segment_append_matches_full_render() {
        // The write-path in-place append must stay byte-identical to the
        // canonical renderer for every value shape: plain double-quotable
        // values (the numeric fill-loop case) go through the direct push,
        // and anything the quoter special-cases still rides
        // `quote_array_value`. This is the `declare -p` correctness bar for
        // `append_indexed_mirror_segments`.
        let values = [
            "0",
            "7999",
            "plain value",
            "",
            "a\"b",
            "a$b",
            "a`b",
            "a\\b",
            "a(b",
            "$'x'",
            "a b c",
        ];
        let mut entries: BTreeMap<usize, String> = BTreeMap::new();
        let mut table = crate::shell::var_table::VarTable::default();
        table.insert("m".to_string(), format!("{STORAGE_WORD_PREFIX_STR}()"));
        for (index, value) in values.iter().enumerate() {
            entries.insert(index, (*value).to_string());
            assert!(append_indexed_mirror_segments(
                &mut table,
                "m",
                std::iter::once((index, *value)),
            ));
        }
        let rendered = format_indexed_array_storage(entries);
        assert_eq!(table.get("m").map(String::as_str), Some(rendered.as_str()));
    }

    #[test]
    fn canonical_mark_after_append_means_a_full_render_agrees() {
        // `cut_mirror_segment` trusts the mark: whenever an appended segment
        // keeps it, re-rendering the parsed string must change nothing.
        let mut values: Vec<String> = [
            "plain",
            "",
            "a\"b",
            "a'b",
            "a$b",
            "a`b",
            "a\\b",
            "\\",
            "\") [9]=\"",
            " [1]=\"y",
            "$'x'",
            "a\nb",
            "a\tb",
            "é",
        ]
        .map(str::to_string)
        .to_vec();
        // Control, format and private-use (carrier) characters.
        for code in [1, 0x7f, 0x85, 0x200b, 0xe000, 0xe010, 0xe400, 0xef80] {
            values.extend(char::from_u32(code).map(|ch| format!("a{ch}b")));
        }
        for value in &values {
            for tail in [false, true] {
                let mut table = crate::shell::var_table::VarTable::default();
                table.insert("a".to_string(), format!("{STORAGE_WORD_PREFIX_STR}()"));
                table.mark_canonical_array("a");
                if tail {
                    let segments = [(0, value.as_str()), (7, "z")];
                    assert!(append_indexed_tail_segments(&mut table, "a", segments).is_some());
                } else {
                    assert!(append_indexed_element_segment(
                        &mut table, "a", 0, value, false
                    ));
                }
                if value == "plain" {
                    assert!(table.is_canonical_array("a"), "the mark survives");
                }
                if table.is_canonical_array("a") {
                    let mirror = table.get("a").cloned().unwrap_or_default();
                    let rendered = format_indexed_array_storage(indexed_array_entries(&mirror));
                    assert_eq!(mirror, rendered, "value {value:?}");
                }
            }
        }
    }

    #[test]
    fn assoc_upsert_reports_new_overwrite_and_missing_cell() {
        // The fast-append budget spends only on an OVERWRITE (a new key adds no
        // duplicate segment, so a fill stays compact), so the upsert outcome
        // must distinguish the two. A cell the append cannot sync reports
        // NoCell so the caller forces a canonical re-sync.
        let mut store = VariableStore::default();
        assert_eq!(
            upsert_typed_assoc_element(&mut store, "A", "k", "v"),
            AssocElementUpsert::NoCell,
            "no cell yet"
        );
        store.set_scalar("A", "").unwrap();
        store.get_mut("A").unwrap().value =
            ShellValue::AssociativeArray(std::collections::HashMap::new());
        assert_eq!(
            upsert_typed_assoc_element(&mut store, "A", "k", "v"),
            AssocElementUpsert::NewKey
        );
        assert_eq!(
            upsert_typed_assoc_element(&mut store, "A", "k", "v2"),
            AssocElementUpsert::Overwrote
        );
        assert_eq!(store.associative_element("A", "k"), Some("v2"));
        // A readonly cell is dropped behind the mirror write and reports
        // NoCell so reads fall back and the next canonical write re-syncs.
        store.get_mut("A").unwrap().readonly = true;
        assert_eq!(
            upsert_typed_assoc_element(&mut store, "A", "k", "v3"),
            AssocElementUpsert::NoCell
        );
        assert!(store.get("A").is_none(), "readonly cell dropped");
    }

    #[test]
    fn find_bytes_agrees_with_str_find_across_block_edges() {
        let needle = "[k7]=";
        for before in [0, 1, 58, 59, 60, 63, 64, 65, 127, 128, 200] {
            for after in [0, 1, 63, 64, 70] {
                let hay = ["[".repeat(before).as_str(), needle, &"=".repeat(after)].concat();
                for from in [0, 1, before, before + 1] {
                    let want = hay
                        .get(from..)
                        .and_then(|rest| rest.find(needle))
                        .map(|at| at + from);
                    assert_eq!(find_bytes(hay.as_bytes(), needle.as_bytes(), from), want);
                }
            }
        }
    }

    #[test]
    fn find_segments_takes_every_shadowed_segment_and_no_quoted_text() {
        let filler = "[f]=1 ".repeat(30);
        let body = format!("[k]=old [v]=\"x [k]=new y\" {filler}[k]=new");
        let found = find_segments(&body, "[k]=", "[k]=new", &[]).expect("editable");
        let cut: Vec<&str> = found.iter().map(|&(a, b)| &body[a..b]).collect();
        assert_eq!(cut, ["[k]=old", "[k]=new"]);
        // The last segment must be the live binding.
        assert_eq!(find_segments(&body, "[k]=", "[k]=old", &[]), None);
        // Spellings a re-render would change are left to the full path.
        let other = [String::from("[\"k\"]=")];
        assert_eq!(
            find_segments("[\"k\"]=1 [k]=2", "[k]=", "[k]=2", &other),
            None
        );
        assert_eq!(find_segments("[a]=$'x' [k]=2", "[k]=", "[k]=2", &[]), None);
        assert_eq!(find_segments("[a]=\t [k]=2", "[k]=", "[k]=2", &[]), None);
    }

    #[test]
    fn quote_state_counts_parity_across_blocks_and_escapes() {
        let long = ["\"", &"a".repeat(200)].concat();
        assert_eq!(quote_state(long.as_bytes(), false), Some(true));
        assert_eq!(quote_state(long.as_bytes(), true), Some(false));
        assert_eq!(quote_state(br#""a\"b""#, false), Some(false));
        assert_eq!(quote_state(br"a\b", false), None);
    }
}
