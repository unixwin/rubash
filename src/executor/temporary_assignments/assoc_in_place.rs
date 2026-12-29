//! One-element and compound appends to an associative array that splice the
//! storage string and the structured cell instead of rebuilding both. Every
//! `false`/`None` leaves the state untouched for the full parse/render path.

use super::super::assignment_helpers::{append_assoc_value, assoc_entries, format_assoc_storage};
use super::super::*;
use crate::executor::arrays::{append_assoc_element_segment, upsert_typed_assoc_element};
use crate::shell::ShellValue;
use std::collections::HashMap;

/// A value whose cell text and storage spelling are interchangeable: no
/// control or carrier character for a render or parse to rewrite.
pub(super) fn splices_verbatim(value: &str) -> bool {
    // 0xE000..=0xF8FF is the private use area the carriers live in.
    !value
        .chars()
        .any(|ch| ch.is_control() || (0xe000..=0xf8ff).contains(&u32::from(ch)))
}

/// Whether the storage spelling of `value` can hold a `\'`.
pub(super) fn spells_apostrophe(value: &str) -> bool {
    value.contains('\'')
        && value
            .bytes()
            .any(|byte| !matches!(byte, b' '..=b'~') || byte == b'\\')
}

fn cell_has(variables: &crate::shell::VariableStore, name: &str, key: &str) -> bool {
    variables.associative_element(name, key).is_some()
}

impl Executor {
    /// `name`'s live, writable, trusted associative cell.
    fn splice_assoc_cell(&self, name: &str) -> Option<&HashMap<String, String>> {
        let env_vars = &self.shell_state.env_vars;
        if env_vars.array_cells_dirty() && !env_vars.cell_is_fresh(name) {
            return None;
        }
        let variable = self.shell_state.variables.get(name)?;
        match &variable.value {
            ShellValue::AssociativeArray(cell) if !variable.readonly => Some(cell),
            _ => None,
        }
    }

    /// The text `name[key]+=value` stores on a non-integer array, read from
    /// the cell (GNU arrayfunc.c bind_assoc_variable reads one bucket).
    pub(in crate::executor) fn assoc_element_after_append(
        &mut self,
        name: &str,
        key: &str,
        value: &str,
    ) -> Option<String> {
        let cell = self.splice_assoc_cell(name)?;
        let entries = cell.len().max(32) as u32;
        let current = cell.get(key).map(String::as_str);
        let replaced = current.is_some();
        let result = append_scalar_value(current.unwrap_or_default(), value);
        if !(splices_verbatim(key) && splices_verbatim(&result)) {
            return None;
        }
        let state = &mut self.shell_state;
        if replaced {
            match state.array_splice_budget.get_mut(name) {
                Some(budget) if *budget > 0 => *budget -= 1,
                _ => {
                    state.array_splice_budget.insert(name.to_string(), entries);
                    return None;
                }
            }
        }
        if !state.env_vars.admits_segment(name, "", true) {
            return None;
        }
        // The caller stores through the `name[key]=value` path, which spends
        // one unit on a replaced key; the full render this stands in for
        // leaves that path one unit per element.
        state
            .array_compact_budget
            .insert(name.to_string(), entries + 1);
        Some(result)
    }

    /// `name+=(list)`: run the ordinary compound merge over only the elements
    /// the list names, then splice each result. The cost follows the list.
    pub(super) fn append_assoc_compound_in_place(&mut self, name: &str, list: &str) -> bool {
        if is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, name) {
            return false;
        }
        let Some(cell) = self.splice_assoc_cell(name) else {
            return false;
        };
        let env_vars = &self.shell_state.env_vars;
        if !env_vars
            .get(name)
            .is_some_and(|mirror| mirror.starts_with('(') && mirror.ends_with(')'))
        {
            return false;
        }
        let named = assoc_entries(&append_assoc_value("()", list, false, env_vars, name));
        let mut bound = Vec::new();
        for (key, _) in &named {
            if let Some(value) = cell.get(key) {
                if !splices_verbatim(value) {
                    return false;
                }
                bound.push((key.clone(), value.clone()));
            }
        }
        // Each rebound key leaves a shadowed segment behind; the budget that
        // bounds those is the splice budget.
        let shadowed = bound.len() as u32;
        let budget = self.shell_state.array_splice_budget.get(name).copied();
        if named.is_empty() {
            return false;
        }
        if shadowed > budget.unwrap_or(0) {
            // The full path renders canonically now, which buys as many
            // shadowed segments as the array has entries.
            let entries = cell.len().max(32) as u32;
            self.shell_state
                .array_splice_budget
                .insert(name.to_string(), entries);
            return false;
        }
        let current = format_assoc_storage(bound);
        let merged = assoc_entries(&append_assoc_value(&current, list, false, env_vars, name));
        // A rebound key is spelled twice until the next render.
        if merged.iter().any(|(key, value)| {
            cell_has(&self.shell_state.variables, name, key)
                && !(splices_verbatim(key) && splices_verbatim(value))
        }) {
            return false;
        }
        // One verdict for the whole list, before the first splice. It is the
        // strict one even when every key is new: the render this replaces
        // also re-spelled what a builtin's own writer had left in the string.
        let escapes = merged
            .iter()
            .any(|(key, value)| spells_apostrophe(key) || spells_apostrophe(value));
        let probe = if escapes { "\\'" } else { "" };
        if !self.shell_state.env_vars.admits_segment(name, probe, true) {
            return false;
        }
        for (key, value) in &merged {
            let replaced = cell_has(&self.shell_state.variables, name, key);
            // Refuses only a string that is not `(...)`, checked above.
            if !append_assoc_element_segment(
                &mut self.shell_state.env_vars,
                name,
                key,
                value,
                replaced,
            ) {
                return false;
            }
            upsert_typed_assoc_element(&mut self.shell_state.variables, name, key, value);
        }
        if let Some(budget) = self.shell_state.array_splice_budget.get_mut(name) {
            *budget -= shadowed;
        }
        true
    }
}
