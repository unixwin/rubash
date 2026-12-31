use super::*;

/// Collapse duplicated `[k]=v` segments to a single binding per key, using the
/// contract `bash_assoc_order` documents: the FIRST occurrence fixes the key's
/// slot and the LAST occurrence supplies its value.
///
/// GNU assoc.c assoc_insert overwrites an existing key in place, so a live
/// associative array never holds two bindings for one key. rubash's storage
/// string is append-updated on the hot element-write path (rubash#618), so a
/// transient duplicated segment CAN be in flight between two canonical
/// renders; every parse and every render folds it back to the GNU shape.
/// Storage that never carried a duplicate — everything that renders today —
/// passes through unchanged, so this is a no-op on the pre-existing corpus.
pub(crate) fn dedupe_assoc_entries(entries: Vec<(String, String)>) -> Vec<(String, String)> {
    if entries.len() < 2 {
        return entries;
    }
    let mut slot_of: std::collections::HashMap<String, usize> =
        std::collections::HashMap::with_capacity(entries.len());
    let mut out: Vec<(String, String)> = Vec::with_capacity(entries.len());
    for (key, value) in entries {
        match slot_of.get_mut(&key) {
            Some(slot) => out[*slot].1 = value,
            None => {
                slot_of.insert(key.clone(), out.len());
                out.push((key, value));
            }
        }
    }
    out
}

pub(in crate::executor) fn format_assoc_storage(entries: Vec<(String, String)>) -> String {
    // A canonical render doubles as the compaction step for the append-updated
    // storage form (rubash#618): duplicated segments fold back to one binding
    // here, and the memo below is fed with the folded entries so a later parse
    // hit agrees with what the string now says.
    let entries = std::sync::Arc::new(dedupe_assoc_entries(entries));
    let rendered = render_assoc_storage(&entries);
    // Feed the render back so the next mutation of this array parses
    // nothing: the memo key is the rendered string itself, and a hit
    // requires the live value to be byte-identical.
    let mut cache = assoc_parse_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if cache.len() >= 128 {
        cache.clear();
    }
    cache.insert(rendered.clone(), std::sync::Arc::clone(&entries));
    rendered
}

pub(super) fn render_assoc_storage(entries: &[(String, String)]) -> String {
    format!(
        "({})",
        entries
            .iter()
            .map(|(key, value)| {
                format!(
                    "[{}]={}",
                    quote_assoc_key(key),
                    quote_assoc_storage_value(value)
                )
            })
            .collect::<Vec<_>>()
            .join(" ")
    )
}

/// Fold the shadowed segments out of an append-updated storage string,
/// returning it with its entry count. Unlike `format_assoc_storage` it leaves
/// the memo alone: more appends follow, so neither string is parsed again, and
/// keeping them would pile up copies of a large array.
pub(in crate::executor) fn fold_assoc_storage(storage: &str) -> (String, usize) {
    let entries = assoc_entries_uncached(storage);
    (render_assoc_storage(&entries), entries.len())
}

/// Whether `key` may be written bare in the storage form. The storage form is
/// re-parsed by `split_storage_words` on every read: a bare ``` or `$` in the
/// key opens a substitution span in that tokenizer and glues the following
/// pairs into this pair's value (assoc9.sub dict['`']=2 then dict["'"]=3), so
/// they must force quoting alongside whitespace, quotes, backslash and
/// brackets: a bare `[` nests the subscript span, so a later `]` in some
/// value closes it and the pairs in between merge.
pub(super) fn assoc_key_is_plain(key: &str) -> bool {
    !key.is_empty()
        && !key.chars().any(|ch| {
            ch.is_ascii_whitespace() || matches!(ch, '\'' | '"' | '\\' | '[' | ']' | '`' | '$')
        })
}

/// Value analogue of [`assoc_key_is_plain`]: a value may carry `]` unquoted.
pub(super) fn assoc_value_is_plain(value: &str) -> bool {
    !value.is_empty()
        && !value
            .chars()
            .any(|ch| ch.is_ascii_whitespace() || matches!(ch, '\'' | '"' | '\\' | '`' | '$'))
}

/// Push `value` in the forced double-quoted storage form. Inside "..." the
/// storage tokenizer still honors `$` and ``` as substitution openers (they
/// are not gated on in_double), so they are backslash-escaped like `\"` and
/// `\\\\`; `unquote_storage_value`'s double-quote branch decodes all four.
pub(super) fn push_assoc_storage_value_forced(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        if matches!(ch, '"' | '\\' | '`' | '$') {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('"');
}

pub(super) fn push_assoc_key(out: &mut String, key: &str) {
    if assoc_key_is_plain(key) {
        out.push_str(key);
    } else {
        push_assoc_storage_value_forced(out, key);
    }
}

pub(super) fn push_assoc_storage_value(out: &mut String, value: &str) {
    if assoc_value_is_plain(value) {
        out.push_str(value);
    } else {
        push_assoc_storage_value_forced(out, value);
    }
}

/// Append one `[key]=value` segment to a `(...)` storage string in O(segment)
/// time, writing the quoted bytes straight into the buffer: only the closing
/// `)` shifts, so the whole array is never re-rendered (rubash#618). The bytes
/// are quoted exactly as `format_assoc_storage` renders them, so an append-built
/// string is byte-identical to a full render whenever no key repeats.
///
/// Returns `false` when the storage is not in the appendable `(...)` shape, so
/// the caller falls back to a canonical render instead of corrupting a value
/// that is not an assoc cell yet.
pub(in crate::executor) fn assoc_storage_append_element(
    storage: &mut String,
    key: &str,
    value: &str,
) -> bool {
    if storage.len() < 2 || !storage.starts_with('(') || !storage.ends_with(')') {
        return false;
    }
    storage.pop(); // drop the closing ')'
                   // `()` has no entries to separate from; anything longer already carries a
                   // first segment that the new one must be space-delimited from.
    if storage.len() > 1 {
        storage.push(' ');
    }
    storage.push('[');
    push_assoc_key(storage, key);
    storage.push(']');
    storage.push('=');
    push_assoc_storage_value(storage, value);
    storage.push(')');
    true
}

pub(in crate::executor) fn quote_assoc_key(key: &str) -> String {
    if assoc_key_is_plain(key) {
        return key.to_string();
    }
    let mut quoted = String::new();
    push_assoc_storage_value_forced(&mut quoted, key);
    quoted
}

pub(in crate::executor) fn quote_assoc_storage_value(value: &str) -> String {
    if assoc_value_is_plain(value) {
        return value.to_string();
    }
    let mut quoted = String::new();
    push_assoc_storage_value_forced(&mut quoted, value);
    quoted
}

/// GNU assoc iteration depends on the table's bucket count, which is fixed
/// at table creation: make_new_assoc_variable uses ASSOC_HASH_BUCKETS=1024
/// (variables.c:2857, assoc.h:28), convert_var_to_assoc uses
/// assoc_create(0)==DEFAULT_HASH_BUCKETS=128 (arrayfunc.c:114-117,
/// hashlib.h:72), and the dynamic vars inherit their source table's size —
/// BASH_CMDS from hashed_filenames (hashcmd.h:24 FILENAME_HASH_BUCKETS=256),
/// BASH_ALIASES from aliases (alias.c:49 ALIAS_HASH_BUCKETS=64)
/// (variables.c:1692,1762). assoc_copy preserves the source count
/// (hashlib.c:174 hash_copy -> hash_create(table->nbuckets)).
pub(crate) fn assoc_nbuckets(env_vars: &crate::shell::var_table::VarTable, name: &str) -> usize {
    match name {
        "BASH_CMDS" => 256,
        "BASH_ALIASES" => 64,
        _ if is_marked_var(env_vars, ASSOC_128_VARS, name) => 128,
        _ => 1024,
    }
}

/// FNV-1 (multiply first, then xor) over `char` bytes, 32 bit — hashlib.c
/// hash_string. On x86 a plain `char` is signed, so bytes >= 0x80 sign-
/// extend before the xor.
pub(crate) fn bash_hash_string(key: &str) -> u32 {
    let mut hash: u32 = 2166136261;
    for byte in key.bytes() {
        hash = hash.wrapping_mul(16777619);
        hash ^= (byte as i8) as i32 as u32;
    }
    hash
}

/// Bash assoc.c / hashlib.c table iteration order: FNV-1 hashed keys into a
/// power-of-two bucket array, head-insertion chains, grow x4 when nentries >=
/// nbuckets * 2 (rehash walks old buckets 0..n and re-inserts each item at its
/// new chain head). Iteration visits bucket 0..n, each chain head to tail. A
/// repeated key keeps its first-insert slot and the last value wins
/// (hash_search replaces data in place). `nbuckets` is the table's creation
/// size — see assoc_nbuckets for the per-source values.
pub(crate) fn bash_assoc_order(
    entries: &[(String, String)],
    nbuckets: usize,
) -> Vec<(usize, (String, String))> {
    bash_assoc_slots(entries, nbuckets)
        .into_iter()
        .map(|(slot, value)| (slot, (entries[slot].0.clone(), entries[value].1.clone())))
        .collect()
}

/// `bash_assoc_order` as `(key entry, value entry)` indices, for callers that
/// want only one side cloned.
pub(super) fn bash_assoc_slots(
    entries: &[(String, String)],
    nbuckets: usize,
) -> Vec<(usize, usize)> {
    // First occurrence fixes the slot; last occurrence supplies the value.
    let mut first_index: rustc_hash::FxHashMap<&str, usize> =
        rustc_hash::FxHashMap::with_capacity_and_hasher(entries.len(), Default::default());
    let mut last_index = first_index.clone();
    let mut unique: Vec<usize> = Vec::with_capacity(entries.len());
    for (index, (key, _)) in entries.iter().enumerate() {
        if first_index.contains_key(key.as_str()) {
            // A repeated key keeps the slot its first occurrence claimed and
            // only re-points the value, so a slot never moves because a value
            // was rewritten. Storage without repeats — every render today —
            // leaves `last_index` equal to `first_index`.
            last_index.insert(key.as_str(), index);
            continue;
        }
        first_index.insert(key.as_str(), index);
        last_index.insert(key.as_str(), index);
        unique.push(index);
    }

    let mut nbuckets: usize = nbuckets.max(1);
    // Without a regrow the order is just (bucket, newest first), so sort the
    // keys instead of allocating every bucket of the table.
    if unique.len() <= nbuckets * 2 {
        let mut slots: Vec<(usize, usize)> = unique
            .iter()
            .map(|&index| {
                let bucket = bash_hash_string(&entries[index].0) as usize & (nbuckets - 1);
                (bucket, index)
            })
            .collect();
        slots.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        return slots
            .into_iter()
            .map(|(_, index)| (index, last_index[entries[index].0.as_str()]))
            .collect();
    }
    let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); nbuckets];
    for (count, &entry_index) in unique.iter().enumerate() {
        if count >= nbuckets * 2 {
            let mut grown = vec![Vec::new(); nbuckets * 4];
            for old_bucket in &buckets {
                for &item in old_bucket {
                    let bucket = bash_hash_string(&entries[item].0) as usize & (nbuckets * 4 - 1);
                    grown[bucket].insert(0, item);
                }
            }
            buckets = grown;
            nbuckets *= 4;
        }
        let bucket = bash_hash_string(&entries[entry_index].0) as usize & (nbuckets - 1);
        buckets[bucket].insert(0, entry_index);
    }

    buckets
        .into_iter()
        .flatten()
        // The slot keeps its first occurrence's key and position; the value
        // comes from that key's last occurrence.
        .map(|index| (index, last_index[entries[index].0.as_str()]))
        .collect()
}

pub(in crate::executor) fn assoc_hash_ordered_entries(
    value: &str,
    nbuckets: usize,
) -> Vec<(String, String)> {
    bash_assoc_order(&assoc_entries_cached(value), nbuckets)
        .into_iter()
        .map(|(_, entry)| entry)
        .collect()
}

pub(in crate::executor) fn assoc_hash_ordered_values(value: &str, nbuckets: usize) -> Vec<String> {
    bash_assoc_order(&assoc_entries_cached(value), nbuckets)
        .into_iter()
        .map(|(_, (_, entry_value))| entry_value)
        .collect()
}
