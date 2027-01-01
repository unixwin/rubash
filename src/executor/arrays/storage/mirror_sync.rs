//! Typed array cell and rendered mirror-segment synchronization.

use super::*;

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
pub(super) fn find_segments(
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
pub(super) fn quote_state(bytes: &[u8], mut quoted: bool) -> Option<bool> {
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
pub(super) fn find_bytes(hay: &[u8], needle: &[u8], mut from: usize) -> Option<usize> {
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
pub(super) fn push_indexed_segment(mirror: &mut String, index: usize, value: &str) {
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
