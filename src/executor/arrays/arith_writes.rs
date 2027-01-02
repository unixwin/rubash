//! Arithmetic element writes (`((M[k]++))`) that leave both copies of the
//! array usable. The evaluator holds the typed store read-only, so it appends
//! one segment to the string copy, logs the write, and the evaluation
//! boundary applies the log to the typed cell (GNU bind_array_variable
//! touches one element of one object).

use std::cell::RefCell;

use super::{
    append_assoc_element_segment, append_indexed_element_segment, format_indexed_array_storage,
    indexed_array_entries, sync_typed_assoc_storage, sync_typed_indexed_storage,
    upsert_typed_assoc_element, AssocElementUpsert,
};
use crate::executor::assignment_helpers::fold_assoc_storage;
use crate::executor::markers::STORAGE_WORD_PREFIX;
use crate::executor::Executor;
use crate::shell::state::ShellState;
use crate::shell::var_table::VarTable;
use crate::shell::{ShellValue, VariableStore};

/// Keeps the evaluator's write log non-empty so the boundary runs; no
/// variable has this name.
const LOG_SENTINEL: &str = "[element writes]";

/// Minimum overwrite budget before folding shadowed mirror segments.
/// Keeps small arrays from re-rendering every few writes while bounding
/// shadowed segment growth to a few hundred bytes.
const MIN_ARITH_SPLICE_BUDGET: usize = 64;

/// Maximum pooled `ElementWrite` slots and string capacity retained in TLS.
const MAX_POOLED_WRITES: usize = 16;
const MAX_POOLED_STRING_CAP: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::executor) enum ElementKey {
    Index(i64),
    Assoc(String),
}

struct ElementWrite {
    name: String,
    key: ElementKey,
    value: String,
    /// Length of the string copy right after this write.
    storage_len: usize,
}

#[derive(Default)]
struct Batch {
    table: u64,
    writes: Vec<ElementWrite>,
    /// Recycled `ElementWrite` slots to avoid per-evaluation heap allocations.
    free_writes: Vec<ElementWrite>,
    /// Arrays written the long way (whole string re-rendered).
    rebuilt: Vec<String>,
    /// Nothing was stale just before this evaluation's first write.
    clean_at_start: bool,
    /// Something ran whose writes the log does not describe.
    foreign: bool,
}

thread_local! {
    static BATCH: RefCell<Batch> = RefCell::default();
}

impl Batch {
    fn reset(&mut self, table: u64, clean_at_start: bool) {
        while let Some(mut write) = self.writes.pop() {
            if self.free_writes.len() < MAX_POOLED_WRITES {
                if write.name.capacity() > MAX_POOLED_STRING_CAP {
                    write.name = String::new();
                } else {
                    write.name.clear();
                }
                if write.value.capacity() > MAX_POOLED_STRING_CAP {
                    write.value = String::new();
                } else {
                    write.value.clear();
                }
                write.key = ElementKey::Index(0);
                write.storage_len = 0;
                self.free_writes.push(write);
            }
        }
        self.rebuilt.clear();
        self.table = table;
        self.clean_at_start = clean_at_start;
        self.foreign = false;
    }

    fn push_write(&mut self, name: &str, key: ElementKey, value: &str, storage_len: usize) {
        if let Some(mut slot) = self.free_writes.pop() {
            slot.name.clear();
            slot.name.push_str(name);
            slot.key = key;
            slot.value.clear();
            slot.value.push_str(value);
            slot.storage_len = storage_len;
            self.writes.push(slot);
        } else {
            self.writes.push(ElementWrite {
                name: name.to_string(),
                key,
                value: value.to_string(),
                storage_len,
            });
        }
    }

    /// Whether every logged array still is exactly what the log left.
    fn current(&self, env_vars: &VarTable) -> bool {
        if self.table != env_vars.instance_id() || !self.rebuilt.is_empty() || self.foreign {
            return false;
        }
        if let [write] = self.writes.as_slice() {
            return env_vars
                .get(&write.name)
                .is_some_and(|storage| storage.len() == write.storage_len);
        }
        self.writes.iter().enumerate().all(|(at, write)| {
            self.writes[at + 1..].iter().any(|w| w.name == write.name)
                || env_vars
                    .get(&write.name)
                    .is_some_and(|storage| storage.len() == write.storage_len)
        })
    }
}

/// Whether typed cells answer reads once the log is laid over them: nothing
/// is stale, or only what the log itself holds.
pub(in crate::executor) fn arith_cells_usable(env_vars: &VarTable) -> bool {
    !env_vars.array_cells_dirty()
        || BATCH.with(|batch| {
            let batch = batch.borrow();
            !batch.writes.is_empty() && batch.current(env_vars)
        })
}

/// The value a logged write gave `name[key]`, when the boundary has not
/// applied it yet.
pub(in crate::executor) fn arith_logged_element(
    env_vars: &VarTable,
    name: &str,
    key: &ElementKey,
) -> Option<String> {
    if !env_vars.array_cells_dirty() {
        return None;
    }
    BATCH.with(|batch| {
        let batch = batch.borrow();
        batch
            .writes
            .iter()
            .rev()
            .find(|write| write.name == name && write.key == *key)
            .map(|write| write.value.clone())
    })
}

/// The highest index of the indexed array `name`, counting logged writes.
pub(in crate::executor) fn arith_max_index(
    env_vars: &VarTable,
    cells: &VariableStore,
    name: &str,
) -> Option<i64> {
    let cell = cells.indexed_array_shape(name).and_then(|(_, max)| max);
    if !env_vars.array_cells_dirty() {
        return cell;
    }
    BATCH.with(|batch| {
        let logged = batch.borrow();
        let logged = logged
            .writes
            .iter()
            .filter(|write| write.name == name)
            .filter_map(|write| match write.key {
                ElementKey::Index(index) => Some(index),
                ElementKey::Assoc(_) => None,
            })
            .max();
        cell.into_iter().chain(logged).max()
    })
}

/// Call before every write of an evaluation: the first one records whether
/// any typed cell was already stale.
pub(in crate::executor) fn arith_begin_write(env_vars: &VarTable) {
    if !crate::executor::arithmetic::arith_write_log_is_empty() {
        return;
    }
    BATCH.with(|batch| {
        batch
            .borrow_mut()
            .reset(env_vars.instance_id(), !env_vars.array_cells_dirty());
    });
}

/// Something that can write outside this log ran (a nested expansion, a
/// special variable, a nameref): the stale bit must stay as it falls.
pub(in crate::executor) fn arith_note_foreign_write() {
    if crate::executor::arithmetic::arith_write_log_is_empty() {
        BATCH.with(|batch| batch.borrow_mut().reset(0, false));
        crate::executor::arithmetic::record_arith_write(LOG_SENTINEL, None);
    }
    BATCH.with(|batch| batch.borrow_mut().foreign = true);
}

/// An element write of the long kind: `name` needs its cell rebuilt.
pub(in crate::executor) fn arith_note_rebuilt(name: &str) {
    if crate::executor::arithmetic::arith_write_log_is_empty() {
        crate::executor::arithmetic::record_arith_write(LOG_SENTINEL, None);
    }
    BATCH.with(|batch| {
        let mut batch = batch.borrow_mut();
        if !batch.rebuilt.iter().any(|seen| seen == name) {
            batch.rebuilt.push(name.to_string());
        }
    });
}

/// Store one element by appending to the string copy and logging it. `false`
/// (nothing changed) unless the typed cell is present, current and of the
/// key's kind.
pub(in crate::executor) fn arith_write_element(
    env_vars: &mut VarTable,
    cells: &VariableStore,
    name: &str,
    key: ElementKey,
    value: &str,
) -> bool {
    let attrs = env_vars.attr_of(name);
    if !crate::executor::arithmetic::element_write::plain_name(name)
        || attrs.nameref
        || attrs.readonly
        || crate::executor::dynamic_arrays::is_dynamic_array_name(name)
        || !arith_cells_usable(env_vars)
    {
        return false;
    }
    let Some(cell) = cells.get(name) else {
        return false;
    };
    if cell.readonly {
        return false;
    }
    let (empty_cell, cell_has_key) = match (&key, &cell.value) {
        (ElementKey::Index(index), ShellValue::IndexedArray(entries))
            if attrs.array && !attrs.assoc =>
        {
            (entries.is_empty(), entries.contains_key(index))
        }
        (ElementKey::Assoc(assoc_key), ShellValue::AssociativeArray(entries))
            if attrs.assoc && !attrs.array =>
        {
            (entries.is_empty(), entries.contains_key(assoc_key))
        }
        _ => return false,
    };
    // `declare -a a` binds an empty string over an empty cell.
    let Some(storage) = env_vars.get(name) else {
        return false;
    };
    let unrendered = empty_cell && storage.is_empty();
    let shaped = match key {
        ElementKey::Index(_) => storage.starts_with(STORAGE_WORD_PREFIX) && storage.ends_with(')'),
        ElementKey::Assoc(_) => storage.starts_with('(') && storage.ends_with(')'),
    };
    if !shaped && !unrendered {
        return false;
    }
    if unrendered {
        let empty = match key {
            ElementKey::Index(_) => format_indexed_array_storage(Default::default()),
            ElementKey::Assoc(_) => "()".to_string(),
        };
        env_vars.insert(name.to_string(), empty);
    }
    // Keep the parsed view in step with the log. A repeated key in the
    // same evaluation already has a segment even before its cell is updated.
    if !env_vars.admits_segment(name, "", true) {
        return false;
    }
    let replaced = cell_has_key || arith_logged_element(env_vars, name, &key).is_some();
    let appended = match &key {
        ElementKey::Index(index) => usize::try_from(*index).is_ok_and(|index| {
            append_indexed_element_segment(env_vars, name, index, value, replaced)
        }),
        ElementKey::Assoc(key) => {
            append_assoc_element_segment(env_vars, name, key, value, replaced)
        }
    };
    if !appended {
        return false;
    }
    let storage_len = env_vars.get(name).map_or(0, String::len);
    let first = BATCH.with(|batch| {
        let mut batch = batch.borrow_mut();
        let first = batch.writes.is_empty();
        batch.table = env_vars.instance_id();
        batch.push_write(name, key, value, storage_len);
        first
    });
    if first {
        crate::executor::arithmetic::record_arith_write(LOG_SENTINEL, None);
    }
    env_vars.mark_array_cells_dirty();
    true
}

/// Evaluation boundary: apply the logged writes to the typed cells. An
/// evaluation that also re-rendered an array rebuilds the cells it wrote and
/// clears the stale bit, when nothing else can have made one stale; otherwise
/// every name takes the whole-array path.
pub(in crate::executor) fn apply_arith_element_writes(executor: &mut Executor) {
    let has_work = BATCH.with(|batch| {
        let batch = batch.borrow();
        !batch.writes.is_empty() || !batch.rebuilt.is_empty()
    });
    if !has_work {
        return;
    }
    let mut batch = BATCH.with(|batch| std::mem::take(&mut *batch.borrow_mut()));
    let state = &executor.shell_state;
    let applicable = batch.current(&state.env_vars)
        && batch.writes.iter().all(|write| {
            state.variables.get(&write.name).is_some_and(|variable| {
                !variable.readonly
                    && matches!(
                        (&write.key, &variable.value),
                        (ElementKey::Index(_), ShellValue::IndexedArray(_))
                            | (ElementKey::Assoc(_), ShellValue::AssociativeArray(_))
                    )
            })
        });
    if applicable {
        apply_logged(executor, &batch);
    } else {
        rebuild_written(executor, &batch);
    }
    batch.reset(0, false);
    BATCH.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.writes.is_empty() && slot.rebuilt.is_empty() && slot.free_writes.is_empty() {
            *slot = batch;
        }
    });
}

fn rebuild_written(executor: &mut Executor, batch: &Batch) {
    let mut names: Vec<&str> = batch.rebuilt.iter().map(String::as_str).collect();
    for write in &batch.writes {
        if !names.iter().any(|name| *name == write.name) {
            names.push(&write.name);
        }
    }
    let state = &mut executor.shell_state;
    let may_clear = batch.clean_at_start
        && !batch.foreign
        && batch.table == state.env_vars.instance_id()
        && names.iter().all(|&name| {
            let attrs = state.env_vars.attr_of(name);
            !attrs.nameref
                && !attrs.readonly
                && (attrs.array || attrs.assoc)
                && !crate::executor::dynamic_arrays::is_dynamic_array_name(name)
                && state
                    .variables
                    .get(name)
                    .is_none_or(|variable| !variable.readonly)
                && state.env_vars.get(name).is_some_and(|storage| {
                    if attrs.assoc {
                        storage.starts_with('(')
                    } else {
                        storage.starts_with(STORAGE_WORD_PREFIX)
                    }
                })
        });
    for name in names {
        let Some(storage) = state.env_vars.get(name).cloned() else {
            continue;
        };
        let assoc = state.env_vars.attr_of(name).assoc;
        if may_clear {
            if assoc {
                sync_typed_assoc_storage(&mut state.variables, name, &storage);
            } else {
                sync_typed_indexed_storage(&mut state.variables, name, &storage);
            }
        } else if batch.writes.iter().any(|write| write.name == name) {
            crate::executor::arithmetic::record_arith_write(name, None);
        } else if assoc {
            // The boundary never sees a re-rendered assoc array, so do what
            // it does for one: the cell stops being an array.
            if let Some(variable) = state.variables.get_mut(name) {
                variable.value = ShellValue::Scalar(storage);
            } else {
                let _ = state.variables.set_scalar(name, &storage);
            }
        }
    }
    if may_clear {
        state.env_vars.clear_array_cells_dirty();
        #[cfg(debug_assertions)]
        assert_all_copies_agree(&state.env_vars, &state.variables);
    }
}

fn apply_single_write(state: &mut ShellState, write: &ElementWrite) -> bool {
    let name = write.name.as_str();
    let overwrote = match &write.key {
        ElementKey::Assoc(key) => matches!(
            upsert_typed_assoc_element(&mut state.variables, name, key, &write.value),
            AssocElementUpsert::Overwrote
        ),
        ElementKey::Index(index) => {
            if let Some(variable) = state.variables.get_mut(name) {
                if !variable.readonly {
                    if let ShellValue::IndexedArray(entries) = &mut variable.value {
                        if let Some(slot) = entries.get_mut(index) {
                            slot.clear();
                            slot.push_str(&write.value);
                            true
                        } else {
                            entries.insert(*index, write.value.clone());
                            false
                        }
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else {
                false
            }
        }
    };
    // Overwrites leave a shadowed segment behind; spend the same budget
    // element assignment does and fold them when it runs out.
    if overwrote {
        match state.array_splice_budget.get_mut(name) {
            Some(budget) if *budget > 0 => {
                *budget -= 1;
                false
            }
            _ => true,
        }
    } else {
        false
    }
}

fn finish_logged_name(executor: &mut Executor, name: &str, fold: bool) {
    if fold {
        let state = &mut executor.shell_state;
        let folded_pair = state.env_vars.get(name).cloned().map(|storage| {
            if storage.starts_with(STORAGE_WORD_PREFIX) {
                let entries = indexed_array_entries(&storage);
                let len = entries.len();
                (format_indexed_array_storage(entries), len)
            } else {
                fold_assoc_storage(&storage)
            }
        });
        if let Some((folded, len)) = folded_pair {
            state.env_vars.insert(name.to_string(), folded);
            let next_budget = len.max(MIN_ARITH_SPLICE_BUDGET) as u32;
            if let Some(budget) = state.array_splice_budget.get_mut(name) {
                *budget = next_budget;
            } else {
                state
                    .array_splice_budget
                    .insert(name.to_string(), next_budget);
            }
        }
    }
    #[cfg(debug_assertions)]
    assert_copies_agree(
        &executor.shell_state.env_vars,
        &executor.shell_state.variables,
        name,
    );
    executor.note_typed_cell_synced(name);
}

fn apply_logged(executor: &mut Executor, batch: &Batch) {
    if let [write] = batch.writes.as_slice() {
        let fold = apply_single_write(&mut executor.shell_state, write);
        finish_logged_name(executor, write.name.as_str(), fold);
    } else {
        let mut names: Vec<(&str, bool)> = Vec::with_capacity(batch.writes.len());
        for write in &batch.writes {
            let fold = apply_single_write(&mut executor.shell_state, write);
            let name = write.name.as_str();
            match names.iter_mut().find(|(seen, _)| *seen == name) {
                Some((_, seen_fold)) => *seen_fold |= fold,
                None => names.push((name, fold)),
            }
        }
        for (name, fold) in names {
            finish_logged_name(executor, name, fold);
        }
    }
    // A special variable or nameref in the same evaluation leaves the bit set.
    if batch.clean_at_start && !batch.foreign {
        executor.shell_state.env_vars.clear_array_cells_dirty();
    }
}

#[cfg(debug_assertions)]
fn assert_all_copies_agree(env_vars: &VarTable, cells: &VariableStore) {
    for (name, variable) in cells.iter() {
        if matches!(
            variable.value,
            ShellValue::IndexedArray(_) | ShellValue::AssociativeArray(_)
        ) && env_vars.get(name).is_some()
            && !crate::executor::dynamic_arrays::is_dynamic_array_name(name)
        {
            assert_copies_agree(env_vars, cells, name);
        }
    }
}

/// The typed cell and the re-parsed string copy hold the same elements.
#[cfg(any(debug_assertions, test))]
pub(in crate::executor) fn assert_copies_agree(
    env_vars: &VarTable,
    cells: &VariableStore,
    name: &str,
) {
    let storage = env_vars.get(name).cloned().unwrap_or_default();
    match cells.get(name).map(|variable| &variable.value) {
        Some(ShellValue::IndexedArray(cell)) => {
            let parsed: std::collections::BTreeMap<i64, String> = indexed_array_entries(&storage)
                .into_iter()
                .map(|(index, value)| (index as i64, value))
                .collect();
            assert_eq!(*cell, parsed, "indexed copies of {name} differ");
        }
        Some(ShellValue::AssociativeArray(cell)) => {
            let parsed: std::collections::HashMap<String, String> =
                crate::executor::assignment_helpers::assoc_entries(&storage)
                    .into_iter()
                    .collect();
            assert_eq!(
                cell.len(),
                parsed.len(),
                "assoc copies of {name} differ: {storage}"
            );
            for (key, value) in parsed {
                assert_eq!(cell.get(&key), Some(&value), "{name}[{key}] differs");
            }
        }
        _ => panic!("{name} has no array cell"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_arithmetic_writes_keep_both_copies() {
        let script = r#"declare -A M; a=(1 2 3); M[x]=1; M['a b']=2
for ((i = 0; i < 40; i++)); do
  ((M[x]++, M['a b'] += i, a[i % 5]++, a[-1] += 2, M[k$((i % 7))]++))
  : $((a[2] = M[x] + a[1]))
done"#;
        let mut executor = Executor::new();
        let tokens = crate::lexer::tokenize(script);
        let ast = crate::parser::parse(&tokens);
        executor.execute_ast(&ast).unwrap();
        for name in ["M", "a"] {
            assert_copies_agree(
                &executor.shell_state.env_vars,
                &executor.shell_state.variables,
                name,
            );
        }
    }

    #[test]
    fn printf_v_into_an_array_writes_element_zero() {
        // Expected values are GNU bash 5.3.20 output.
        for (script, expected) in [
            ("declare -A m; printf -v m %s qqq; r=${m[0]}", "qqq"),
            (
                "declare -A n=([k]=v); printf -v n %s zz; r=\"${n[0]} ${n[k]} ${#n[@]}\"",
                "zz v 2",
            ),
            (
                "a=(1 2); printf -v a %s q; r=\"${a[0]} ${a[1]} ${#a[@]}\"",
                "q 2 2",
            ),
            (
                "a=(5 6); ((a[1]++)); printf -v a %d 8; r=\"$((a[0])) $((a[1]))\"",
                "8 7",
            ),
            (
                "a=(1 2); declare -n p=a; printf -v p %s q; r=\"${a[*]}\"",
                "q 2",
            ),
        ] {
            let mut executor = Executor::new();
            let ast = crate::parser::parse(&crate::lexer::tokenize(script));
            executor.execute_ast(&ast).unwrap();
            assert_eq!(executor.get_env("r"), Some(expected), "{script}");
        }
    }

    #[test]
    fn printf_percent_n_into_an_array_keeps_both_copies() {
        // Arithmetic leaves the typed cells trusted, so a %n that only
        // replaced the string left reads on the old array.
        let script = r#"declare -a a=(1 2 3) z=(0); declare -A m=([k]=5)
((z[0]++)); printf '%sx%n' ab a >/dev/null; r="$((a[0])) $((a[1])) ${a[0]} ${#a[@]}"
((z[0]++)); printf '%sx%n' abc m >/dev/null; r="$r $((m[0])) $((m[k])) ${#m[@]}""#;
        let mut executor = Executor::new();
        let ast = crate::parser::parse(&crate::lexer::tokenize(script));
        executor.execute_ast(&ast).unwrap();
        assert_eq!(executor.get_env("r"), Some("3 2 3 3 4 5 2"));
    }
}
