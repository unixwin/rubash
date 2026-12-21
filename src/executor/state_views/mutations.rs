//! Host-write mutators and typed-value projection behind `crate::api::views`.

use super::super::*;
use crate::api::views::VariableValue;

impl Executor {
    /// What children inherit (§5.3): exported names through the
    /// spawn paths' own exportability filter.
    pub(crate) fn view_environment(&self) -> Vec<(String, String)> {
        let mut env: Vec<(String, String)> =
            marked_env_names(&self.shell_state.env_vars, EXPORTED_VARS)
                .into_iter()
                .filter(|name| is_exportable_env_name(&self.shell_state.env_vars, name))
                .filter_map(|name| {
                    self.shell_state
                        .env_vars
                        .get(&name)
                        .map(|value| (name, value.clone()))
                })
                .collect();
        env.sort();
        env
    }

    /// Set or clear the exported attribute via the mark machinery
    /// the setattr path uses (builtins/setattr/marks.rs).
    pub(crate) fn view_set_exported(&mut self, name: &str, exported: bool) {
        if exported {
            self.mark_exported(name);
        } else {
            self.shell_state.env_vars.unmark_name(EXPORTED_VARS, name);
        }
    }

    /// Whole-value indexed-array bind through the engine's array
    /// state store (the storage form + typed sync every array write
    /// converges on).
    pub(crate) fn view_set_indexed_array(&mut self, name: &str, cells: &[(i64, String)]) -> bool {
        if cells.iter().any(|(index, _)| *index < 0)
            || is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name)
        {
            return false;
        }
        let entries: std::collections::BTreeMap<usize, String> = cells
            .iter()
            .map(|(index, value)| (*index as usize, value.clone()))
            .collect();
        let storage = format_indexed_array_storage(entries);
        // Binding a value retires the declared-unset bit alone —
        // NOT remove_unset_marks, which is unset's bulk clear of
        // every attribute bit and would take the ARRAY bit just set
        // with it.
        self.shell_state
            .env_vars
            .unmark_name(DECLARED_UNSET_VARS, name);
        self.shell_state
            .env_vars
            .insert(name.to_string(), storage.clone());
        mark_env_name(&mut self.shell_state.env_vars, ARRAY_VARS, name);
        sync_typed_indexed_storage(&mut self.shell_state.variables, name, &storage);
        true
    }

    /// Whole-value associative-array bind; same store contract as
    /// [`Executor::view_set_indexed_array`].
    pub(crate) fn view_set_assoc_array(&mut self, name: &str, cells: &[(String, String)]) -> bool {
        if is_marked_var(&self.shell_state.env_vars, ARRAY_VARS, name)
            && !is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name)
        {
            return false;
        }
        let storage = format_assoc_storage(cells.to_vec());
        // Same declared-unset retirement as the indexed bind (see
        // there): a single-bit unmark, never the bulk clear.
        self.shell_state
            .env_vars
            .unmark_name(DECLARED_UNSET_VARS, name);
        self.shell_state
            .env_vars
            .insert(name.to_string(), storage.clone());
        mark_env_name(&mut self.shell_state.env_vars, ASSOC_VARS, name);
        sync_typed_assoc_storage(&mut self.shell_state.variables, name, &storage);
        true
    }

    /// Unbind a variable with the unset builtin's leaf sequence
    /// (unset_arrays.rs): local bindings first, the att_nounset
    /// stack arrays refuse, dynamic names record their unbind, the
    /// mirror and the typed store both drop the name, and the
    /// PIPESTATUS cell resets. The builtin's diagnostics have no
    /// host-API form; refusal is the bool.
    pub(crate) fn view_unset_variable(&mut self, name: &str) -> bool {
        if matches!(
            name,
            "BASH_SOURCE" | "BASH_LINENO" | "BASH_ARGC" | "BASH_ARGV"
        ) {
            return false;
        }
        if self.unset_outer_local_variable(name) {
            return true;
        }
        if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, name) {
            return false;
        }
        let existed = self.shell_state.env_vars.contains_key(name)
            || self.shell_state.variables.get(name).is_some()
            || self.dynamic_parameter_is_set(name)
            || is_marked_var(&self.shell_state.env_vars, DECLARED_UNSET_VARS, name);
        if !existed {
            return false;
        }
        if self.dynamic_parameter_is_set(name)
            // Same DIRSTACK unbind recording as the unset builtin's
            // leaf sequence (unset_arrays.rs, rubash#2434).
            || (name == "DIRSTACK" && !self.dirstack_shadowed())
            // rubash#3573: same for the two dynamic assoc variables,
            // which dynamic_parameter_is_set does not serve
            // (owner-table-backed, not scalar-registry).
            || matches!(name, "BASH_ALIASES" | "BASH_CMDS")
        {
            mark_env_name(&mut self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name);
        }
        // Nameref: unbinding removes the referenced variable and
        // keeps the nameref (set.def:995-1000) — drop the target
        // from the typed owner as the builtin does.
        if is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, name) {
            if let Some(cell) = self
                .shell_state
                .env_vars
                .get(name)
                .filter(|cell| is_shell_name(cell))
                .cloned()
            {
                self.shell_state.variables.remove(cell.as_str());
            }
        }
        let mut sink: Vec<u8> = Vec::new();
        let mut out_sink: Vec<u8> = Vec::new();
        let _ = crate::builtins::set::unset_with_stderr(
            [name],
            &mut self.shell_state.env_vars,
            &mut out_sink,
            &mut sink,
        );
        self.shell_state.variables.remove(name);
        if name == "PIPESTATUS" {
            self.shell_state.pipestatus_shape = crate::shell::state::PipestatusShape::Absent;
        }
        if matches!(name, "IGNOREEOF" | "ignoreeof") {
            crate::builtins::set::sync_shell_option_flag(
                &mut self.shell_state.env_vars,
                "ignoreeof",
                false,
            );
        }
        true
    }

    /// Define or replace an alias in the store the `alias` builtin
    /// writes; BASH_ALIASES re-syncs from it.
    pub(crate) fn view_define_alias(&mut self, name: &str, value: &str) {
        self.shell_state
            .aliases
            .insert(name.to_string(), crate::builtins::alias::Alias::new(value));
        self.shell_state.bump_alias_generation();
        self.sync_dynamic_assoc_vars();
    }

    /// Remove an alias; false when it did not exist.
    pub(crate) fn view_undefine_alias(&mut self, name: &str) -> bool {
        let removed = self.shell_state.aliases.remove(name).is_some();
        if removed {
            self.shell_state.bump_alias_generation();
            self.sync_dynamic_assoc_vars();
        }
        removed
    }

    /// Remove a function definition and its bookkeeping stores;
    /// false when it did not exist.
    pub(crate) fn view_undefine_function(&mut self, name: &str) -> bool {
        if !self.shell_state.functions.contains_key(name) {
            return false;
        }
        self.shell_state.functions.remove(name);
        self.shell_state.function_definition_redirects.remove(name);
        self.shell_state.function_def_infos.remove(name);
        self.shell_state.function_definition_locations.remove(name);
        self.shell_state
            .env_vars
            .unmark_name(EXPORTED_FUNCTIONS, name);
        true
    }

    /// Move the session cwd through the `cd` builtin's own machinery
    /// (builtins/cd.def bindpwd via `execute_with_io` on the session
    /// cwd slot), then run cd's one variable sync point. The
    /// builtin's diagnostics go to a sink: the bool is the answer.
    pub(crate) fn view_set_cwd(&mut self, path: &std::path::Path) -> bool {
        let arg = path.to_string_lossy().into_owned();
        let mut stdout: Vec<u8> = Vec::new();
        let mut stderr: Vec<u8> = Vec::new();
        // rubash#3268: same anchor loan as execute_cd (the resolver
        // only ever answers for a relative operand; this funnel's
        // argument is absolute, so the loan is inert here today and
        // keeps the two cd entries on one contract).
        let anchor_cwd = self.shell_state.cwd.clone();
        let anchor_cell = &self.shell_state.cwd_anchor;
        let anchor_resolver = |operand: &std::path::Path| {
            #[cfg(unix)]
            {
                super::external_inner::cd_target_via_cwd_anchor(anchor_cell, &anchor_cwd, operand)
            }
            #[cfg(not(unix))]
            {
                let _ = (operand, anchor_cell, &anchor_cwd);
                None
            }
        };
        let status = crate::builtins::cd::execute_with_io(
            [arg.as_str()],
            &mut self.shell_state.env_vars,
            &mut self.shell_state.cwd,
            Some(&anchor_resolver),
            &mut self.shell_state.logical_cwd,
            &mut stdout,
            &mut stderr,
        );
        match status {
            Ok(0) => {
                self.sync_cd_variables();
                // rubash#3198: see execute_cd's anchor warm-up.
                self.refresh_cwd_anchor();
                true
            }
            _ => false,
        }
    }
}

/// A typed cell's value in snapshot form.
pub(super) fn value_from_typed(value: &crate::shell::ShellValue) -> VariableValue {
    match value {
        crate::shell::ShellValue::Scalar(text) => VariableValue::Scalar(text.clone()),
        crate::shell::ShellValue::IndexedArray(entries) => VariableValue::Indexed(
            entries
                .iter()
                .map(|(index, value)| (*index, value.clone()))
                .collect(),
        ),
        crate::shell::ShellValue::AssociativeArray(entries) => {
            let mut entries: Vec<(String, String)> = entries
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            entries.sort();
            VariableValue::Associative(entries)
        }
    }
}
