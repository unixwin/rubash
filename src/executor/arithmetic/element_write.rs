//! One-element arithmetic writes (`((a[i]++))`, `let "m[k]+=1"`) through the
//! in-place element append the assignment path uses, so the cost does not grow
//! with the array. Anything unusual is refused and takes the full rebuild.

use super::ElementKey;
use crate::executor::Executor;
use crate::shell::var_table::{VarAttrs, VarTable};
use crate::shell::VariableStore;

/// What the bare name denotes when its text is pasted into an expression or a
/// diagnostic: element 0 of an array (GNU get_string_value), never the storage
/// string, whose spelling depends on how the elements were written.
pub(super) fn string_value(env_vars: &VarTable, name: &str) -> Option<String> {
    let stored = env_vars.get(name)?;
    let attrs = env_vars.attr_of(name);
    Some(if attrs.array {
        crate::executor::array_value_at(stored, 0).unwrap_or_default()
    } else if attrs.assoc {
        crate::executor::assoc_value_at(stored, "0").unwrap_or_default()
    } else {
        stored.clone()
    })
}

/// Not one of the arrays the shell maintains itself.
pub(super) fn plain_name(name: &str) -> bool {
    !matches!(name, "PIPESTATUS" | "DIRSTACK" | "FUNCNAME" | "GROUPS")
        && !name.starts_with("BASH")
        && !name.starts_with("__RUBASH")
}

fn plain_target(name: &str, attrs: VarAttrs) -> bool {
    !(attrs.readonly || attrs.nameref) && plain_name(name)
}

/// `name[index]=value` on an existing indexed array. False leaves everything
/// untouched.
pub(super) fn write_indexed(
    env_vars: &mut VarTable,
    cells: Option<&VariableStore>,
    name: &str,
    index: i128,
    value: i128,
) -> bool {
    let attrs = env_vars.attr_of(name);
    if !(attrs.array && !attrs.assoc && plain_target(name, attrs)) {
        return false;
    }
    let prefix = [crate::executor::markers::STORAGE_WORD_PREFIX_STR, "("].concat();
    if !env_vars
        .get(name)
        .is_some_and(|mirror| mirror.starts_with(&prefix) && mirror.ends_with(')'))
    {
        return false;
    }
    // Only a negative subscript needs the parsed view; asking for it on every
    // write would re-parse a string the view cannot be patched from.
    let index = if index >= 0 {
        usize::try_from(index).ok()
    } else {
        env_vars.indexed_view(name).and_then(|entries| {
            crate::executor::arrays::resolve_indexed_subscript_in(&entries, index)
        })
    };
    let (Some(cells), Some(index)) = (cells, index) else {
        return false;
    };
    // Dirty cells cannot say whether the index is new, so assume a duplicate
    // segment: that costs compaction budget and the canonical mark, no more.
    let replaced = env_vars.array_cells_dirty()
        || i64::try_from(index).is_ok_and(|typed| cells.indexed_element(name, typed).is_some());
    let value = value.to_string();
    // The strict verdict even for a new element: this replaces a full render.
    if !env_vars.admits_segment(name, "", true) {
        return false;
    }
    if !crate::executor::arrays::append_indexed_element_segment(
        env_vars, name, index, &value, replaced,
    ) {
        return false;
    }
    super::record_arith_element_write(name, ElementKey::Index(index), value, replaced);
    env_vars.mark_array_cells_dirty();
    true
}

/// `name[key]=value` on an existing associative array.
pub(super) fn write_assoc(
    env_vars: &mut VarTable,
    cells: Option<&VariableStore>,
    name: &str,
    key: &str,
    value: i128,
) -> bool {
    let attrs = env_vars.attr_of(name);
    if !(attrs.assoc && !attrs.array && plain_target(name, attrs)) {
        return false;
    }
    if !env_vars
        .get(name)
        .is_some_and(|mirror| mirror.starts_with('(') && mirror.ends_with(')'))
    {
        return false;
    }
    let Some(cells) = cells else {
        return false;
    };
    let replaced = env_vars.array_cells_dirty() || cells.associative_element(name, key).is_some();
    let value = value.to_string();
    // The strict verdict even for a new element: this replaces a full render.
    if !env_vars.admits_segment(name, "", true) {
        return false;
    }
    if !crate::executor::arrays::append_assoc_element_segment(env_vars, name, key, &value, replaced)
    {
        return false;
    }
    super::record_arith_element_write(name, ElementKey::Assoc(key.to_string()), value, replaced);
    env_vars.mark_array_cells_dirty();
    true
}

/// Bring the structured cell up to one in-place write. While the variable has
/// compaction budget this is one insert; otherwise the duplicate segments are
/// folded and the cell rebuilt, which re-seeds the budget with the element
/// count (the same amortisation as the assignment path).
///
/// The table stays marked dirty, as after any arithmetic array write, so
/// readers keep taking the storage string. Releasing the bit here would make
/// them trust every other cell too, including ones another writer left behind.
pub(super) fn sync_element(
    executor: &mut Executor,
    name: &str,
    key: ElementKey,
    value: &str,
    replaced: bool,
) {
    let state = &mut executor.shell_state;
    let budget = state
        .array_compact_budget
        .get_mut(name)
        .filter(|budget| **budget > 0);
    match key {
        ElementKey::Index(index) => {
            let Ok(typed) = i64::try_from(index) else {
                return;
            };
            let extended = budget.is_some_and(|budget| {
                let Some((count, _)) = state.variables.indexed_array_shape(name) else {
                    return false;
                };
                let new = state.variables.indexed_element(name, typed).is_none();
                *budget -= u32::from(replaced);
                state
                    .variables
                    .extend_indexed_element(name, typed, value, count + usize::from(new))
            });
            if !extended {
                let Some(entries) = state.env_vars.indexed_view(name) else {
                    return;
                };
                let entries = (*entries).clone();
                crate::executor::arrays::sync_typed_indexed_array(
                    &mut state.variables,
                    name,
                    &entries,
                );
                state
                    .array_compact_budget
                    .insert(name.to_string(), entries.len().max(1) as u32);
                state.env_vars.insert(
                    name.to_string(),
                    crate::executor::arrays::format_indexed_array_storage(entries),
                );
                executor.note_typed_cell_synced(name);
            }
        }
        ElementKey::Assoc(key) => {
            let extended = budget.is_some_and(|budget| {
                let Some(crate::shell::ShellValue::AssociativeArray(cell)) =
                    state.variables.get(name).map(|variable| &variable.value)
                else {
                    return false;
                };
                let count = cell.len() + usize::from(!cell.contains_key(&key));
                *budget -= u32::from(replaced);
                state
                    .variables
                    .extend_associative_element(name, &key, value, count)
            });
            if !extended {
                let Some(mirror) = state.env_vars.get(name) else {
                    return;
                };
                // Order lives only in the storage string, not in the view.
                let folded = crate::executor::assignment_helpers::dedupe_assoc_entries(
                    crate::executor::assignment_helpers::assoc_entries(mirror),
                );
                crate::executor::arrays::sync_typed_assoc_array(
                    &mut state.variables,
                    name,
                    &folded,
                );
                state
                    .array_compact_budget
                    .insert(name.to_string(), folded.len().max(1) as u32);
                state.env_vars.insert(
                    name.to_string(),
                    crate::executor::assignment_helpers::format_assoc_storage(folded),
                );
                executor.note_typed_cell_synced(name);
            }
        }
    }
}
