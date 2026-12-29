use super::*;

impl Executor {
    pub(in crate::executor) fn parameter_array_storage(&self, name: &str) -> Option<String> {
        let name = self.resolved_variable_name(name)?;
        let name = name.as_str();
        match name {
            // Real indices in the storage render (rubash#1364 R3):
            // every storage-mediated read — ${!PIPESTATUS[@]}, slices
            // via array_parameter_slice, mirror subscripts — then
            // sees the sparse cell as GNU's ARRAY object.
            "PIPESTATUS" => {
                let entries = self
                    .pipestatus_entries()
                    .into_iter()
                    .map(|(index, value)| (index as usize, value))
                    .collect();
                return Some(format_indexed_array_storage(entries));
            }
            "FUNCNAME" => {
                // Same att_invisibility as the scalar read above
                // (variables.c:1812 make_funcname_visible): outside any
                // function the whole array reads as unset, including the
                // evalfile.c:257 "source" frame at the top level. `unset
                // FUNCNAME` unbinds the cell permanently (rubash#541).
                // rubash#3534: an import-severed FUNCNAME still holds its
                // imported scalar cell - fall through to the plain
                // variable read at the bottom so element reads see that
                // scalar, exactly like the guarded BASH_SOURCE arm below.
                // A genuine `unset FUNCNAME` unbinds the cell entirely,
                // so the #541 empty result stands whenever no scalar
                // cell exists.
                let funcname_imported_scalar =
                    is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, "FUNCNAME")
                        && matches!(
                            self.shell_state
                                .variables
                                .get("FUNCNAME")
                                .map(|variable| &variable.value),
                            Some(crate::shell::ShellValue::Scalar(_))
                        );
                if !funcname_imported_scalar {
                    if self.shell_state.function_depth == 0
                        || is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, "FUNCNAME")
                    {
                        return Some(String::new());
                    }
                    let mut stack = self.shell_state.function_name_stack.clone();
                    // The "main" bottom frame exists only in script-file mode
                    // (shell.c:1647 array_push(funcname_a, "main") inside
                    // shell_execscript); `bash -c` and stdin scripts have only
                    // real function frames.
                    if self.has_script_main_frame()
                        && !stack.is_empty()
                        && stack.last().map(String::as_str) != Some("main")
                    {
                        stack.push("main".to_string());
                    }
                    return Some(format_indexed_array_values(stack));
                }
            }
            // rubash#3534: the four stack arms below are guarded by
            // UNSET_DYNAMIC_VARS - a severed name (lifetime `unset`,
            // variables.c:3839, or an imported cell preserved as an
            // ordinary scalar at init, variables.c:1255-1277) skips
            // the live-stack render and falls through to the plain
            // variable read at the bottom, exactly like the
            // BASH_ALIASES/BASH_CMDS arm further down.
            "BASH_ARGC"
                if !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, "BASH_ARGC") =>
            {
                return Some(format_indexed_array_values(self.bash_argc_view()))
            }
            "BASH_ARGV"
                if !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, "BASH_ARGV") =>
            {
                // rubash#1110 item 4: same composed view as the direct
                // arm in dynamic_stack_array_values (no call frames
                // without extdebug; bottom frame once materialized).
                return Some(format_indexed_array_values(self.bash_argv_view()));
            }
            "BASH_LINENO"
                if !is_marked_var(
                    &self.shell_state.env_vars,
                    UNSET_DYNAMIC_VARS,
                    "BASH_LINENO",
                ) =>
            {
                return Some(format_indexed_array_values(self.bash_lineno_view()))
            }
            "BASH_SOURCE"
                if !is_marked_var(
                    &self.shell_state.env_vars,
                    UNSET_DYNAMIC_VARS,
                    "BASH_SOURCE",
                ) =>
            {
                let mut stack = self.shell_state.bash_source_stack.clone();
                // Without a main frame (`bash -c`, stdin scripts) the
                // script-name bottom entry installed with $0 is not a
                // BASH_SOURCE frame — GNU reports only real call frames
                // (probe: `bash -c 't2; ...'` → BASH_SOURCE=(bash), top
                // level ()). The bottom sits at the end because function
                // calls insert at index 0.
                // rubash#3125: pop the bottom entry only when it
                // really is the recorded seed (same rule as the
                // direct arm above); a never-seeded session — e.g.
                // interactive, or a respawn child — holds only real
                // frames at the bottom.
                if !self.has_script_main_frame() && self.bash_source_bottom_is_seed(&stack) {
                    stack.pop();
                }
                return Some(format_indexed_array_values(stack));
            }
            _ => {}
        }
        if name == "GROUPS" && !self.groups_shadowed() {
            return Some(format_indexed_array_storage(
                self.groups_words().into_iter().enumerate().collect(),
            ));
        }
        if name == "DIRSTACK" && !self.dirstack_shadowed() {
            return Some(self.dirstack_storage());
        }
        if matches!(name, "BASH_ALIASES" | "BASH_CMDS")
            && !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name)
        {
            // Unsevered only: once `unset` (or a direct whole-name bind,
            // rubash#3573) cut the dynamic link the owner-table view is
            // gone for good (variables.c:3839) — fall through to the
            // plain variable read below, which reports the bound value
            // or unbound exactly like any ordinary name.
            return Some(if name == "BASH_ALIASES" {
                self.bash_aliases_storage()
            } else {
                self.bash_cmds_storage()
            });
        }
        self.shell_state.env_vars.get(name).cloned()
    }

    pub(in crate::executor) fn is_assoc_parameter_array(&self, name: &str) -> bool {
        self.resolved_variable_name(name)
            .as_deref()
            .is_some_and(|name| {
                // A severed dynamic name keeps its stale ASSOC_VARS mark
                // until rebind; for the unbound variable GNU would see,
                // the mark does not exist — whole compound assignment to
                // it builds an INDEXED array (do_compound_assignment
                // subst.c:3441; rubash#3573). A live typed assoc cell
                // (e.g. redeclared `declare -A` after the unset) still
                // counts, exactly like any other bound variable.
                (is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name)
                    && !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name))
                    || self
                        .shell_state
                        .variables
                        .get(name)
                        .is_some_and(|variable| {
                            matches!(
                                variable.value,
                                crate::shell::ShellValue::AssociativeArray(_)
                            )
                        })
            })
    }

    pub(in crate::executor) fn dirstack_storage(&self) -> String {
        format_indexed_array_storage(
            crate::builtins::pushd::load_stack(&self.shell_state.env_vars, &self.shell_state.cwd)
                .into_iter()
                .enumerate()
                .collect(),
        )
    }

    /// The whole-variable assignment door for DIRSTACK (rubash#2408).
    ///
    /// GNU variables.c:1612 assign_dirstack is DIRSTACK's only write
    /// path: bind_variable routes scalar binds, element binds and
    /// compound lists alike to it, and each element lands through
    /// set_dirstack_element (builtins/pushd.def), which ignores
    /// element 0 and any index outside the current stack — the list
    /// is never cleared and never grown. Without this door the
    /// generic machinery below wrote a parallel typed array cell for
    /// `DIRSTACK=(...)` / `DIRSTACK=value`: dirs kept showing the
    /// carrier while ${DIRSTACK[1]} read the phantom cell, and
    /// `declare -p DIRSTACK` panicked on the mirror disagreement.
    ///
    /// The compound scan is the generic one (same token walk,
    /// subscript arithmetic and bad-subscript reporting as any
    /// indexed array); only the store differs. For `=` the scan's
    /// working array starts empty — running indices from 0, negative
    /// subscripts resolving against the elements written so far, so
    /// `DIRSTACK=([-1]=x)` is a bad subscript exactly like a fresh
    /// array. For `+=` the working array is the live stack, so
    /// subscripts resolve against it and positional elements land
    /// past its end, where the setter drops them.
    pub(in crate::executor) fn apply_dirstack_assignment(
        &mut self,
        value: &str,
        append: bool,
        integer: bool,
    ) -> bool {
        let Some(compound) = value.strip_prefix(COMPOUND_ASSIGNMENT_MARKER) else {
            // A scalar bind (or scalar +=) is an element-0 bind,
            // which set_dirstack_element ignores: the stack is
            // untouched and the assignment succeeds.
            return true;
        };
        if !(compound.starts_with('(') && compound.ends_with(')')) {
            return true;
        }
        let current = if append {
            self.dirstack_storage()
        } else {
            "()".to_string()
        };
        // GNU make_variable_value: the integer attribute evaluates
        // each element as it is bound. The attribute reaches the door
        // either from the caller's own verdict (declare's -i in this
        // call) or from the variable's standing mark (a plain bind to
        // a DIRSTACK declared -i earlier); the compound scanner also
        // applies the standing case marks itself.
        let integer =
            integer || is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, "DIRSTACK");
        let outcome = match super::arrays::append_array_value(
            &current,
            None,
            compound,
            "DIRSTACK",
            integer,
            self.shell_state.env_vars.get("IFS").map(String::as_str),
            &self.shell_state.env_vars,
            &self.shell_state.cwd,
        ) {
            Ok(outcome) => outcome,
            Err(pattern) => {
                // Failglob: the generic path's discard class, minus
                // its fresh-target storage materialization — DIRSTACK
                // is never a fresh target.
                self.report_failglob(&pattern);
                self.raise_evalerror_abort();
                self.evalerror_failglob_pending.set(true);
                return false;
            }
        };
        let writes: std::collections::BTreeMap<usize, String> = match &outcome.entries {
            Some(entries) => entries.clone(),
            None => {
                let mut entries = super::arrays::indexed_array_entries(&current);
                entries.extend(outcome.appended.iter().cloned());
                entries
            }
        };
        for (index, element) in writes {
            if index == 0 {
                continue;
            }
            crate::builtins::pushd::set_stack_value(
                &mut self.shell_state.env_vars,
                &self.shell_state.cwd,
                index,
                element,
            );
        }
        if let Some(word) = &outcome.bad_subscript {
            // arrayfunc.c:804-809 err_badarraysub, mirrored from the
            // generic compound tail: the elements written before the
            // bad one stay stored, the diagnostic names the element
            // word, and the assignment fails with status 1.
            let line = format!("{}{}: bad array subscript\n", self.error_prefix(), word);
            self.emit_assignment_diag(line);
            self.exit_code = 1;
            self.evalerror_subscript_pending.set(true);
            self.raise_evalerror_abort();
            return false;
        }
        true
    }

    /// The whole-variable assignment door for the two dynamic
    /// associative variables, BASH_ALIASES and BASH_CMDS (rubash#3211).
    /// GNU registers both with element assign hooks — assign_aliasvar
    /// (variables.c:1785: valid_alias_name check, then add_alias) and
    /// assign_hashcmd (variables.c:1715: phash_insert(key, value, 0,
    /// 0)) — and every whole-variable bind reaches those hooks element
    /// by element: compound lists through assign_compound_array_list
    /// (arrayfunc.c:700) via bind_assoc_var_internal, scalar binds
    /// through bind_variable_internal's assign_func arm with key "0"
    /// (variables.c:3140). The owner table is never flushed by a bind:
    /// entries the list does not name keep their owner state (phash
    /// hit counts included — phash_insert runs only for listed keys),
    /// and an invalid alias name reports and skips while the remaining
    /// elements still land with the statement's status unchanged.
    ///
    /// Without this door the generic machinery wrote the value into
    /// the mirror + typed cell only; the command-boundary
    /// reconciliation (sync_dynamic_assoc_cells) then rebuilt both
    /// from the untouched owner table and the assignment vanished —
    /// the split brain #3107's residual recorded. Mirrors the DIRSTACK
    /// door above: the caller stands the door down for unset dynamic
    /// names and plain-cell (local/tempenv shadow) binds.
    pub(in crate::executor) fn apply_dynamic_assoc_assignment(
        &mut self,
        name: &str,
        value: &str,
        append: bool,
    ) -> bool {
        let owner_storage = if name == "BASH_ALIASES" {
            self.bash_aliases_storage()
        } else {
            self.bash_cmds_storage()
        };
        if let Some(compound) = value.strip_prefix(COMPOUND_ASSIGNMENT_MARKER) {
            if !(compound.starts_with('(') && compound.ends_with(')')) {
                return true;
            }
            // Same subscript rewrite + compound scan as the generic
            // path, so list semantics (subscript arithmetic, kvpair
            // form, intra-list [k]+= appends, integer attribute
            // conversion) match a plain associative variable exactly.
            let rewritten =
                match self.rewrite_compound_element_subscripts(name, compound, true, true) {
                    Ok(rewritten) => rewritten,
                    Err(partial) => {
                        // Mirror the generic path: the successfully
                        // rewritten prefix still binds, the statement
                        // fails.
                        let entries =
                            self.scan_dynamic_assoc_entries(name, &partial, &owner_storage, append);
                        self.route_dynamic_assoc_entries(name, entries);
                        self.exit_code = 1;
                        return false;
                    }
                };
            let entries = self.scan_dynamic_assoc_entries(name, &rewritten, &owner_storage, append);
            self.route_dynamic_assoc_entries(name, entries);
            return true;
        }
        // Scalar bind = element bind under key "0"
        // (bind_variable_internal, variables.c:3140); the append form
        // concatenates onto the owner's current element 0 first
        // (make_variable_value ASS_APPEND, variables.c:3328).
        let scalar = if append {
            let current = assoc_entries(&owner_storage)
                .into_iter()
                .find(|(key, _)| key == "0")
                .map(|(_, existing)| existing)
                .unwrap_or_default();
            format!("{current}{value}")
        } else {
            value.to_string()
        };
        self.route_dynamic_assoc_entries(name, vec![("0".to_string(), scalar)]);
        true
    }

    /// Scan one rewritten compound list for the dynamic-assoc door and
    /// return the (key, value) pairs the bind must route into the
    /// owner table. A replacement bind scans against an empty table,
    /// so intra-list `[k]+=v` appends compose within the list (GNU
    /// builds the new cell projection from nothing and fires the hook
    /// per element in order). An append bind scans against the
    /// owner's live table for the final values but routes only the
    /// keys the list names — unlisted owner entries keep their exact
    /// owner state (hash hit counts included).
    fn scan_dynamic_assoc_entries(
        &mut self,
        name: &str,
        compound: &str,
        owner_storage: &str,
        append: bool,
    ) -> Vec<(String, String)> {
        let integer = is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, name);
        if !append {
            let merged =
                append_assoc_value("()", compound, integer, &self.shell_state.env_vars, name);
            return assoc_entries(&merged);
        }
        let merged = append_assoc_value(
            owner_storage,
            compound,
            integer,
            &self.shell_state.env_vars,
            name,
        );
        let merged_entries = assoc_entries(&merged);
        let listed = append_assoc_value("()", compound, integer, &self.shell_state.env_vars, name);
        assoc_entries(&listed)
            .into_iter()
            .map(|(key, _)| {
                let value = merged_entries
                    .iter()
                    .find(|(merged_key, _)| *merged_key == key)
                    .map(|(_, merged_value)| merged_value.clone())
                    .unwrap_or_default();
                (key, value)
            })
            .collect()
    }

    /// Route scanned entries into the variable's owner structure,
    /// mirroring the GNU assign hooks, then republish the mirror +
    /// typed cell from the owner (sync_dynamic_assoc_vars).
    fn route_dynamic_assoc_entries(&mut self, name: &str, entries: Vec<(String, String)>) {
        if name == "BASH_ALIASES" {
            for (key, entry_value) in entries {
                // assign_aliasvar (variables.c:1785): an invalid name
                // reports and skips — the element is dropped, the
                // remaining elements still land, and the statement
                // keeps its status.
                if !valid_alias_assignment_name(&key) {
                    let line = format!("{}`{key}': invalid alias name\n", self.diagnostic_prefix());
                    self.emit_assignment_diag(line);
                    continue;
                }
                self.shell_state
                    .aliases
                    .insert(key, crate::builtins::alias::Alias::new(&entry_value));
            }
            self.shell_state.bump_alias_generation();
        } else {
            for (key, entry_value) in entries {
                // assign_hashcmd (variables.c:1715): phash_insert with
                // found = 0 — a routed entry's hit count resets,
                // unrouted entries are untouched.
                crate::builtins::hash::set_hashed_path(
                    &mut self.shell_state.env_vars,
                    &key,
                    &entry_value,
                );
            }
        }
        self.sync_dynamic_assoc_vars();
    }
}

mod sync_and_declare;
pub(in crate::executor) use sync_and_declare::{dense_view_element, is_dynamic_array_name};
