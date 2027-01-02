//! Nameref resolution and circular-nameref fallback methods for `Executor`.

use super::*;

impl Executor {
    pub(in crate::executor) fn nameref_target_name(&self, name: &str) -> Option<String> {
        match self.nameref_resolution(name) {
            NamerefResolution::Target(target) => Some(target),
            NamerefResolution::Circular
            | NamerefResolution::MaxDepth
            | NamerefResolution::Unresolved
            | NamerefResolution::NotNameref => None,
        }
    }

    pub(in crate::executor) fn resolved_variable_name(&self, name: &str) -> Option<String> {
        match self.nameref_resolution(name) {
            NamerefResolution::Target(target) => Some(target),
            NamerefResolution::Circular | NamerefResolution::MaxDepth => None,
            // An unresolvable nameref cell still resolves the NAME to the
            // variable itself: find_variable_nameref_for_assignment
            // (variables.c:2210-2237) returns the nameref so `ref=x` binds
            // the cell and `unset ref` unbinds the nameref.
            NamerefResolution::Unresolved | NamerefResolution::NotNameref => Some(name.to_string()),
        }
    }

    pub(in crate::executor) fn nameref_resolution_ref<'a>(
        &'a self,
        name: &'a str,
    ) -> NamerefResolutionRef<'a> {
        // GNU variables.c:2011-2047 find_variable_nameref: level counts the
        // hops; level > NAMEREF_MAX (8, variables.h:181) reports
        // "maximum nameref depth exceeded" (MaxDepth here). A chain is only
        // "circular name reference" when the resolved variable is the
        // starting one (v == orig) or the one we just came from
        // (v == oldv); cycles that do not pass through orig keep looping
        // until the depth limit fires.
        if !self.shell_state.env_vars.attr_of(name).nameref {
            return NamerefResolutionRef::NotNameref;
        }
        let mut current: &'a str = name;
        for level in 1..=9 {
            if !self.shell_state.env_vars.attr_of(current).nameref {
                return NamerefResolutionRef::Target(current);
            }
            if level > 8 {
                return NamerefResolutionRef::MaxDepth;
            }
            let Some(target) = self.shell_state.env_vars.get(current) else {
                // Marked nameref with no cell entry at all.
                return NamerefResolutionRef::Unresolved;
            };
            if target.is_empty()
                || (!is_shell_name(target) && parse_array_subscript(target).is_none())
            {
                // GNU variables.c:2023-2026 find_variable_nameref: an empty
                // or unresolvable cell returns NULL, so the nameref reads
                // as unset (e.g. `typeset -n ref` -> ${ref-unset} yields
                // "unset"), never as its own cell text.
                return NamerefResolutionRef::Unresolved;
            }
            if target == name || target == current {
                return NamerefResolutionRef::Circular;
            }
            current = target.as_str();
        }
        NamerefResolutionRef::MaxDepth
    }

    pub(in crate::executor) fn nameref_resolution(&self, name: &str) -> NamerefResolution {
        match self.nameref_resolution_ref(name) {
            NamerefResolutionRef::NotNameref => NamerefResolution::NotNameref,
            NamerefResolutionRef::Target(target) => NamerefResolution::Target(target.to_owned()),
            NamerefResolutionRef::Unresolved => NamerefResolution::Unresolved,
            NamerefResolutionRef::Circular => NamerefResolution::Circular,
            NamerefResolutionRef::MaxDepth => NamerefResolution::MaxDepth,
        }
    }

    /// GNU variables.c:2182 find_variable_nameref_for_create: returns the
    /// cell text of the LAST nameref in the chain when the chain stops on
    /// a missing/empty/invalid cell — the value `sh_invalidid` reports for
    /// `ref[k]=v` on an unassigned nameref (`': not a valid identifier`).
    pub(in crate::executor) fn last_nameref_cell(&self, name: &str) -> Option<String> {
        let mut current = name.to_string();
        for _ in 0..9 {
            if !is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, &current) {
                return None;
            }
            let cell = self
                .shell_state
                .env_vars
                .get(&current)
                .cloned()
                .unwrap_or_default();
            if cell.is_empty() || (!is_shell_name(&cell) && parse_array_subscript(&cell).is_none())
            {
                return Some(cell);
            }
            if cell == current || cell == name {
                return None;
            }
            current = cell;
        }
        None
    }

    /// GNU variables.c:2011 find_variable_nameref: when a nameref chain
    /// resolves back onto itself, the fallback is the GLOBAL variable of the
    /// name that closed the loop, searched without following namerefs
    /// ("XXX - provisional change - circular refs go to global scope for
    /// resolution, without namerefs", variables.c:2036-2046). This only
    /// applies inside a function context (`variable_context && v->context`);
    /// at the global scope the chain resolution returns nothing.
    pub(in crate::executor) fn nameref_circular_fallback_name(&self, name: &str) -> Option<String> {
        if self.shell_state.function_depth == 0 {
            return None;
        }
        let mut current = name;
        // Same level/circular accounting as nameref_resolution above:
        // NAMEREF_MAX=8 hops, circular only when the chain returns to the
        // start name or the variable just traversed (variables.c:2033).
        for _ in 0..8 {
            if !is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, current) {
                return None;
            }
            let target = self.shell_state.env_vars.get(current)?;
            if !is_shell_name(target) && parse_array_subscript(target).is_none() {
                return None;
            }
            if target == name || target == current {
                return Some(target.clone());
            }
            current = target.as_str();
        }
        None
    }

    /// The value of the global namesake a circular nameref falls back to
    /// (GNU find_global_variable_noref): the typed owner only, because the
    /// legacy env_vars cell holds the local nameref's reference, never the
    /// shadowed global value.
    pub(in crate::executor) fn circular_fallback_value(&self, name: &str) -> Option<String> {
        let fallback = self.nameref_circular_fallback_name(name)?;
        // GNU find_global_variable_noref reads the binding at the GLOBAL
        // context. In rubash a shadowed global is the saved entry in the
        // OUTERMOST local scope that captured the name — a deeper scope's
        // snapshot holds an intervening local, and the live store slot is
        // the shadowing local itself (e.g. the `ref -> ref` cell, which is
        // why reading the live slot yields "ref" instead of the global).
        for typed_scope in &self.shell_state.local_typed_scopes {
            if let Some(saved) = typed_scope.get(&fallback) {
                return match saved {
                    Some(crate::shell::Variable {
                        value: crate::shell::ShellValue::Scalar(value),
                        ..
                    }) => Some(value.clone()),
                    _ => None,
                };
            }
        }
        // No scope shadowed the name: the live entry is the global binding.
        match self.shell_state.variables.get(&fallback) {
            Some(crate::shell::Variable {
                value: crate::shell::ShellValue::Scalar(value),
                ..
            }) => Some(value.clone()),
            _ => None,
        }
    }

    /// GNU variables.c bind_variable: assigning through a circular nameref
    /// inside a function writes the global namesake (bind_global_variable on
    /// the maxloop path) while the local nameref keeps its cell. rubash
    /// models the global binding as the OUTERMOST local-scope snapshot that
    /// captured the name (see circular_fallback_value); when no scope
    /// shadowed it the live store entry is the global one.
    pub(in crate::executor) fn assign_circular_fallback(
        &mut self,
        name: &str,
        value: String,
        append: bool,
    ) {
        let Some(fallback) = self.nameref_circular_fallback_name(name) else {
            return;
        };
        // GNU variables.c bind_global_variable -> bind_variable_internal:
        // the write goes through the variable's assign_func, so an array or
        // assoc namesake takes the value at element/key 0 rather than
        // collapsing to a scalar (nameref15.sub: local `a -> a`, `a=X`
        // leaves `declare -a a=([0]="X")`).
        // The marker sets are name-flat, so they describe the LOCAL shadow
        // (`local -n a` clears -a on `a`). The global namesake's attributes
        // are the saved VarAttrs in the outermost frame that localized the
        // name — the same frame holding its saved value.
        let saved_attrs = self
            .shell_state
            .local_var_scopes
            .iter()
            .position(|scope| scope.contains_key(&fallback))
            .and_then(|index| {
                self.shell_state
                    .local_attr_scopes
                    .get(index)
                    .and_then(|scope| scope.get(&fallback))
                    .copied()
                    .map(|attrs| (index, attrs))
            });
        if let Some((scope_index, attrs)) =
            saved_attrs.filter(|(_, attrs)| attrs.array || attrs.assoc)
        {
            let saved = self.shell_state.local_var_scopes[scope_index]
                .get(&fallback)
                .cloned()
                .flatten()
                .unwrap_or_default();
            let integer = attrs.integer;
            let updated = if attrs.assoc {
                let mut entries = crate::executor::assignment_helpers::assoc_entries(&saved);
                let existing = entries
                    .iter()
                    .rev()
                    .find_map(|(key, entry)| (key == "0").then_some(entry.clone()))
                    .unwrap_or_default();
                let element = if append && integer {
                    // The sum is intmax_t (variables.c:2936-2946), so it
                    // wraps at INT64_MAX (rubash#3782).
                    crate::executor::arithmetic::intmax_append_sum(
                        self.eval_integer_assignment_value(&existing),
                        self.eval_integer_assignment_value(&value),
                    )
                    .to_string()
                } else if append {
                    format!("{existing}{value}")
                } else if integer {
                    self.eval_integer_assignment_value(&value).to_string()
                } else {
                    value.clone()
                };
                match entries.iter_mut().rev().find(|(key, _)| key == "0") {
                    Some((_, entry)) => *entry = element,
                    None => entries.push(("0".to_string(), element)),
                }
                format!(
                    "({})",
                    entries
                        .into_iter()
                        .map(|(key, entry)| format!(
                            "[{}]={}",
                            crate::executor::assignment_helpers::quote_assoc_key(&key),
                            crate::executor::assignment_helpers::quote_assoc_storage_value(&entry)
                        ))
                        .collect::<Vec<_>>()
                        .join(" ")
                )
            } else {
                let mut entries = super::arrays::indexed_array_entries(&saved);
                let existing = entries.get(&0).cloned().unwrap_or_default();
                let element = if append && integer {
                    // The sum is intmax_t (variables.c:2936-2946), so it
                    // wraps at INT64_MAX (rubash#3782).
                    crate::executor::arithmetic::intmax_append_sum(
                        self.eval_integer_assignment_value(&existing),
                        self.eval_integer_assignment_value(&value),
                    )
                    .to_string()
                } else if append {
                    format!("{existing}{value}")
                } else if integer {
                    self.eval_integer_assignment_value(&value).to_string()
                } else {
                    value.clone()
                };
                entries.insert(0, element);
                super::arrays::format_indexed_array_storage(entries)
            };
            self.shell_state.local_var_scopes[scope_index]
                .insert(fallback.clone(), Some(updated.clone()));

            // rubash#2655: the mirror snapshot above is the global
            // namesake's saved value — the typed snapshot saved beside it
            // must move with it, or the frame restore hands the boundary
            // verifier a mirror the typed cell never saw (nameref15.sub:
            // `a=X` through circular `a -> a` moved the mirror to "X"
            // while the cell kept "0"). Rebuild the saved cell from the
            // same render, preserving the saved variable's flags.
            let typed_value = if attrs.assoc {
                crate::shell::ShellValue::AssociativeArray(
                    crate::executor::assignment_helpers::assoc_entries(&updated)
                        .into_iter()
                        .collect(),
                )
            } else {
                crate::shell::ShellValue::IndexedArray(
                    super::arrays::indexed_array_entries(&updated)
                        .into_iter()
                        .map(|(index, value)| (i64::try_from(index).unwrap_or(i64::MAX), value))
                        .collect(),
                )
            };
            let mut typed_var = self
                .shell_state
                .local_typed_scopes
                .get(scope_index)
                .and_then(|scope| scope.get(&fallback))
                .cloned()
                .flatten()
                .unwrap_or_else(|| crate::shell::Variable::scalar(String::new()));
            typed_var.value = typed_value;
            // The typed scopes parallel the var scopes frame for frame;
            // fall back to the first scope holding the name, like the
            // scalar path below does.
            let mut wrote_typed = false;
            if let Some(typed_scope) = self.shell_state.local_typed_scopes.get_mut(scope_index) {
                if typed_scope.contains_key(&fallback) {
                    typed_scope.insert(fallback.clone(), Some(typed_var.clone()));
                    wrote_typed = true;
                }
            }
            if !wrote_typed {
                for typed_scope in &mut self.shell_state.local_typed_scopes {
                    if typed_scope.contains_key(&fallback) {
                        typed_scope.insert(fallback.clone(), Some(typed_var.clone()));
                        wrote_typed = true;
                        break;
                    }
                }
            }
            if !wrote_typed {
                if let Some(typed_scope) = self.shell_state.local_typed_scopes.get_mut(scope_index)
                {
                    typed_scope.insert(fallback.clone(), Some(typed_var));
                }
            }
            return;
        }
        let mut variable = match self.circular_fallback_value(name) {
            Some(existing) => crate::shell::Variable::scalar(existing),
            None => crate::shell::Variable::scalar(String::new()),
        };
        let scalar = if append {
            let existing = self.circular_fallback_value(name).unwrap_or_default();
            format!("{existing}{value}")
        } else {
            value.clone()
        };
        variable.value = crate::shell::ShellValue::Scalar(scalar.clone());
        let mut wrote_snapshot = false;
        for typed_scope in &mut self.shell_state.local_typed_scopes {
            if typed_scope.contains_key(&fallback) {
                typed_scope.insert(fallback.clone(), Some(variable.clone()));
                wrote_snapshot = true;
                break;
            }
        }
        for scope in &mut self.shell_state.local_var_scopes {
            if scope.contains_key(&fallback) {
                scope.insert(fallback.clone(), Some(scalar));
                break;
            }
        }
        if !wrote_snapshot {
            let _ = self.shell_state.variables.set(fallback, variable);
        }
    }
}
