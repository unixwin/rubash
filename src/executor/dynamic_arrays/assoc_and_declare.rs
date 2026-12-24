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

    /// The $BASHPID of the layer above this one — the pid a
    /// fork-suppressed child of this layer reports as its $PPID
    /// (the child occupies this layer's fork slot, so its parent is
    /// the layer that created this one). Saturates to the bare pid
    /// at the spawn-realized level: that level's parent lives in
    /// another process and answers through getppid instead
    /// (rubash#4446).
    /// The fabricated BASHPID of the layer at `depth` in this process.
    pub(in crate::executor) fn bashpid_at_depth(&self, depth: usize) -> u32 {
        std::process::id().saturating_add(
            u32::try_from(depth.saturating_sub(self.bashpid_origin_depth)).unwrap_or(u32::MAX),
        )
    }

    /// rubash#4446: the BASHPID of the layer directly above the
    /// current one, skipping
    /// layers GNU never forked (ShellState::nofork_transparent_
    /// depths): a `( ( cmd ) )` chain collapses to the nearest real
    /// ancestor layer, whose BASHPID the suppressed spawn reports.
    pub(in crate::executor) fn nofork_effective_parent_layer_pid(&self) -> u32 {
        let depths = self.shell_state.nofork_transparent_depths.borrow();
        let mut m = self.shell_state.subshell_depth.get();
        while m >= 1 && depths.contains(&(m as u32)) {
            m -= 1;
        }
        if m == 0 {
            // Every layer above is transparent: the spawn takes this
            // process's own image, so its parent is this shell's $PPID.
            if let Some(ppid) = self
                .shell_state
                .env_vars
                .get("PPID")
                .and_then(|value| value.parse::<u32>().ok())
            {
                return ppid;
            }
            return super::support_names::ppid_value()
                .parse()
                .unwrap_or_else(|_| self.bashpid_at_depth(0));
        }
        self.bashpid_at_depth(m - 1)
    }

    pub(in crate::executor) fn bashpid_value(&self) -> u32 {
        let pid = std::process::id();
        let depth = self.shell_state.subshell_depth.get();
        // rubash#1095: `origin` is the subshell level realized by this
        // process's own spawn (0 for ordinary shells): deeper in-process
        // levels fake fork-distinctness with pid + offset, while the
        // spawn-realized level and below report the bare pid — GNU
        // variables.c:1511 get_bashpid is getpid(), and the async wrapper
        // spawn already is the fork whose pid is the parent's $!.
        pid.saturating_add(
            u32::try_from(depth.saturating_sub(self.bashpid_origin_depth)).unwrap_or(u32::MAX),
        )
    }

    pub(in crate::executor) fn bash_aliases_storage(&self) -> String {
        let mut entries: Vec<_> = self
            .shell_state
            .aliases
            .iter()
            .map(|(name, alias)| (name.clone(), alias.value.clone()))
            .collect();
        entries.sort_by(|left, right| left.0.cmp(&right.0));
        format_assoc_storage(entries)
    }

    pub(in crate::executor) fn bash_cmds_storage(&self) -> String {
        format_assoc_storage(crate::builtins::hash::hashed_entries(
            &self.shell_state.env_vars,
        ))
    }

    pub(in crate::executor) fn sync_dynamic_assoc_vars(&mut self) {
        // DIRSTACK is deliberately NOT synced here. GNU materializes the
        // DIRSTACK array cell only when the variable is directly named:
        // variables.c get_dirstack (1618-1630) rebuilds the array from
        // get_directory_stack on each named access, while a bare list-all
        // `declare -a` prints the last materialized cell -- which stays
        // empty in a shell that never named DIRSTACK (array.tests
        // `declare -a | ignore_builtin_arrays` lines). See
        // sync_dirstack_cell for the named-access materialization.
        let storage = self.bash_aliases_storage();
        self.publish_dynamic_assoc_var("BASH_ALIASES", &storage);
        let storage = self.bash_cmds_storage();
        self.publish_dynamic_assoc_var("BASH_CMDS", &storage);
    }

    /// Publish one dynamic associative variable's owner-table render as
    /// its mirror, refreshing a live typed cell from the same render.
    ///
    /// GNU has ONE object here: `get_aliasvar` / `get_hashcmd`
    /// (variables.c:1745 / :1675) rebuild the assoc cell from the alias
    /// table / `hashed_filenames` on every access, so the cell can never
    /// disagree with its owner. Rubash splits the object into the
    /// env mirror plus a typed `AssociativeArray` cell; republishing
    /// the mirror under a live cell without refreshing the cell leaves
    /// the pair incoherent — the next command boundary's verifier
    /// panics, and element reads trust the stale cell (rubash#3107:
    /// `declare -p BASH_ALIASES; alias ll='ls -l'; declare -p
    /// BASH_ALIASES`). An absent cell stays absent, exactly like
    /// `sync_dirstack_cell` (rubash#2424): the cell materializes only
    /// on named access.
    fn publish_dynamic_assoc_var(&mut self, name: &str, storage: &str) {
        // GNU variables.c:3839 unbind_variable: an unset dynamic variable
        // stays unbound for the shell's lifetime — the owner-table render
        // must neither resurrect it after `unset` (declare -p then
        // reports not found) nor overwrite a user's own whole-name
        // binding (rubash#3573). Mirrors the UNSET_DYNAMIC_VARS skip in
        // sync_dynamic_assoc_cells.
        if is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name) {
            return;
        }
        self.shell_state
            .env_vars
            .insert(name.to_string(), storage.to_string());
        mark_env_name(&mut self.shell_state.env_vars, ASSOC_VARS, name);
        if matches!(
            self.shell_state
                .variables
                .get(name)
                .map(|variable| &variable.value),
            Some(crate::shell::ShellValue::AssociativeArray(_))
        ) {
            super::arrays::sync_typed_assoc_storage(&mut self.shell_state.variables, name, storage);
            self.note_typed_cell_synced(name);
        }
    }

    /// Command-boundary reconciliation for the two dynamic associative
    /// variables (rubash#3107). Their owner tables mutate WITHOUT a
    /// mirror write — `alias` / `unalias` rewrite `shell_state.aliases`
    /// (alias.c add_alias / remove_alias), and `hash -p` / `hash -d` /
    /// `hash -r` plus ordinary command lookups rewrite
    /// `hashed_filenames` (hashcmd.c phash_insert / phash_remove /
    /// phash_flush) — so a typed cell materialized by an earlier named
    /// access goes stale in place, with neither half of the pair
    /// recording the write. GNU's getters rebuild the cell from the
    /// owner on every access (variables.c:1745 build_aliasvar,
    /// variables.c:1675 build_hashcmd); the boundary is rubash's
    /// rebuild point. Only a name with a live typed cell pays the
    /// render, and only when the render actually moved: an unmaterialized
    /// name keeps the mirror-only state every read already renders live.
    pub(in crate::executor) fn sync_dynamic_assoc_cells(&mut self) {
        for name in ["BASH_ALIASES", "BASH_CMDS"] {
            if !matches!(
                self.shell_state
                    .variables
                    .get(name)
                    .map(|variable| &variable.value),
                Some(crate::shell::ShellValue::AssociativeArray(_))
            ) {
                continue;
            }
            if is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name) {
                continue;
            }
            let storage = if name == "BASH_ALIASES" {
                self.bash_aliases_storage()
            } else {
                self.bash_cmds_storage()
            };
            if self.shell_state.env_vars.get(name) == Some(&storage)
                && self.shell_state.env_vars.cell_is_fresh(name)
            {
                continue;
            }
            self.publish_dynamic_assoc_var(name, &storage);
        }
    }

    /// True while the dynamic DIRSTACK variable does NOT own its name,
    /// so every dynamic face -- the stack setter routing, the
    /// get_dirstack materialization, the carrier-derived read views --
    /// must defer to the plain binding (or to no binding). Two states
    /// displace the dynamic variable:
    ///
    /// - A plain binding shadows it: a frame local created by
    ///   `local`/`declare` (GNU make_local_variable builds a brand-new
    ///   SHELL_VAR with no get/assign funcs, so the local is an ordinary
    ///   variable) or a temporary-environment tempvar (GNU assign_in_env
    ///   likewise creates a fresh scalar in temporary_env and never
    ///   reaches assign_dirstack) — exactly as find_variable finding the
    ///   shadowing variable first defers in GNU (rubash#2424).
    /// - `unset DIRSTACK` unbound it: variables.c:3839 unbind_variable
    ///   removes the dynamic SHELL_VAR itself, and variables.c:1197-1198
    ///   warns that a special variable so unset "loses its special
    ///   meaning, even if you subsequently set it" — the unbind is
    ///   permanent for the shell's lifetime (recorded in
    ///   UNSET_DYNAMIC_VARS by the unset paths), pushd/popd keep
    ///   maintaining the real stack for `dirs`, and later binds create
    ///   an ordinary variable (rubash#2434).
    pub(in crate::executor) fn dirstack_shadowed(&self) -> bool {
        self.tempenv_names.iter().any(|name| name == "DIRSTACK")
            || self
                .shell_state
                .local_var_scopes
                .iter()
                .any(|scope| scope.contains_key("DIRSTACK"))
            || is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, "DIRSTACK")
    }

    /// Whether `GROUPS` is currently severed (imported as a scalar or
    /// lifetime-unset via `UNSET_DYNAMIC_VARS`, GNU `variables.c:1255` /
    /// `3839`) or shadowed by a local/tempenv binding.
    pub(in crate::executor) fn groups_shadowed(&self) -> bool {
        self.dynamic_name_shadowed("GROUPS")
            || is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, "GROUPS")
    }

    /// Materializes the DIRSTACK array cell from the live directory stack.
    /// GNU runs this getter only when DIRSTACK itself is named by a command
    /// (named `declare -p DIRSTACK`, `declare -a DIRSTACK`, subscript
    /// access, assignment) -- pushd/popd/dirs and unrelated declares leave
    /// the stored cell untouched (variables.c:1618 get_dirstack,
    /// builtins/pushd.def:669 get_directory_stack). The one caller
    /// (execute_declare) gates the call on the shadow state: a plain
    /// local or tempenv shadow suppresses the materialization, because
    /// the shadowing binding is what named accesses see (rubash#2424).
    pub(in crate::executor) fn sync_dirstack_cell(&mut self) {
        // An unset-unbound DIRSTACK (rubash#2434) has no dynamic
        // variable left to materialize: callers that sync through a
        // force-global door must not resurrect the cell from the
        // carrier either (variables.c:1197-1198 — the special meaning
        // is lost for the shell's lifetime).
        if is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, "DIRSTACK") {
            return;
        }
        let storage = self.dirstack_storage();
        self.shell_state
            .env_vars
            .insert("DIRSTACK".to_string(), storage.clone());
        mark_env_name(&mut self.shell_state.env_vars, ARRAY_VARS, "DIRSTACK");
        // The materialization is ONE object in GNU (get_dirstack
        // rebuilds the array cell); rubash splits it into the mirror
        // above and a typed cell. Rewriting the mirror under a live
        // typed cell without refreshing the cell leaves the pair
        // incoherent and the boundary verifier panics on the next
        // command (rubash#2424: `declare -p DIRSTACK; pushd /x;
        // declare -p DIRSTACK` — the first print materialized the
        // cell, pushd moved the carrier, the second print re-synced
        // only the mirror). Refresh an existing cell from the new
        // storage; an absent cell stays absent (the bare-listing
        // rule: the cell materializes only on named access).
        if self.shell_state.variables.get("DIRSTACK").is_some() {
            let entries = super::arrays::indexed_array_entries(&storage)
                .into_iter()
                .map(|(index, value)| (i64::try_from(index).unwrap_or(i64::MAX), value));
            if self
                .shell_state
                .variables
                .replace_indexed_array_entries("DIRSTACK", entries)
                .is_err()
            {
                crate::executor::drop_typed_indexed_array(
                    &mut self.shell_state.variables,
                    "DIRSTACK",
                );
            }
        }
    }

    pub(in crate::executor) fn funcname_stack(&self) -> Vec<String> {
        self.shell_state.function_name_stack.clone()
    }

    pub(in crate::executor) fn current_bash_source(&self) -> String {
        self.shell_state
            .bash_source_stack
            .first()
            .cloned()
            .or_else(|| {
                self.shell_state
                    .env_vars
                    .get("__RUBASH_SCRIPT_NAME")
                    .cloned()
            })
            .unwrap_or_default()
    }

    pub(in crate::executor) fn next_random_value(&self) -> u32 {
        next_random_from_state(&self.shell_state.random_state, &self.shell_state.env_vars)
    }

    pub(in crate::executor) fn next_srandom_value(&self) -> u32 {
        next_srandom_from_state(&self.shell_state.random_state)
    }

    pub(in crate::executor) fn script_name_value(&self) -> String {
        script_name_value_from_env(&self.shell_state.env_vars)
    }

    pub(in crate::executor) fn groups_words(&self) -> Vec<String> {
        // Every read-path access to the GROUPS cell regenerates it in
        // GNU (variables.c get_groups / regen_pgroups on any
        // find_variable), so listings stop showing the fresh empty
        // cell from the first read on (rubash#2973).
        self.shell_state
            .dynamic_cells
            .borrow_mut()
            .groups_materialized = true;
        groups_words()
    }

    pub(in crate::executor) fn group_value_at(&self, index: usize) -> Option<String> {
        self.groups_words().get(index).cloned()
    }

    pub(in crate::executor) fn expand_declare_assignment_args(
        &mut self,
        args: &[String],
    ) -> Vec<String> {
        // TODO(builtins/declare.def/subst.c): `declare` and `typeset` perform
        // assignment-word RHS expansion before the builtin applies attributes.
        // General word expansion has already handled parameters and unquoted
        // tilde prefixes, so this bridge only removes Rubash's temporary quote
        // marker before declare.rs mirrors declare.def's bookkeeping. It must
        // not re-expand the RHS: by the time the builtin runs, the value is
        // fully expanded and a quoted literal `~` (from `PPATH="$XPATH:~/bin"`)
        // would wrongly undergo tilde expansion on the second pass.
        let mut expanded_args = Vec::new();
        for arg in args {
            // W_ARRAYREF (in-band ARRAYREF_FLAG) is a no-op for declare —
            // GNU marks the operand (execute_cmd.c:4366) but declare.def
            // never consults builtin_arrayref_flags, so the byte is
            // stripped here rather than used.
            let (_, arg) = crate::builtins::arrayref::take_arrayref_flag(arg);
            let Some((name, value)) = split_assignment_word(arg) else {
                expanded_args.push(arg.to_string());
                continue;
            };
            let value = crate::expand::tilde::tilde::strip_assignment_quote_marker(value);
            expanded_args.push(format!("{name}={value}"));
        }
        expanded_args
    }

    /// GNU variables.c:2920-2937 make_variable_value → 2938-2944: when the
    /// RHS arithmetic evaluation fails (evalexp sets expok=0 and there is no
    /// ASS_NOLONGJMP), the builtin prints the evalerror with its own
    /// command name, the failing operand and every operand after it are
    /// discarded, and jump_to_top_level(DISCARD) aborts the rest of the
    /// command list. Returns the rewritten args (with the failing word and
    /// its successors removed, so the builtin still binds the earlier words
    /// — `declare -i a=1 b=8+2x c=3` binds a, skips c, rc=1) plus the
    /// rendered evalerror diagnostic for the caller to emit.
    /// GNU variables.c:2920-2944 make_variable_value: ONE evalexp per
    /// integer bind, yielding either the value or the evalerror text.
    /// The callers used to evaluate twice (a failure probe, then
    /// eval_integer_assignment_value for the value), doubling the cost
    /// of every `declare -i n=expr`.
    pub(in crate::executor) fn integer_assignment_eval(&self, value: &str) -> Result<i128, String> {
        if let Some(number) = eval_conditional_arith_value(value, &self.shell_state.env_vars) {
            return Ok(number);
        }
        let message = crate::executor::arithmetic::take_arith_eval_error()
            .map(|record| record.render())
            .or_else(|| {
                crate::executor::arithmetic::arithmetic_error_message(
                    value,
                    false,
                    &self.shell_state.env_vars,
                )
            });
        // The abort is armed by the caller through raise_evalerror_abort
        // (this helper is &self and shared with non-aborting re-use).
        Err(message.unwrap_or_default())
    }

    pub(in crate::executor) fn evaluate_declare_integer_assignment_args(
        &self,
        args: &[String],
    ) -> (Vec<String>, Option<String>) {
        let mut failure: Option<String> = None;
        let mut evaluated: Vec<String> = Vec::with_capacity(args.len());
        for arg in args {
            if failure.is_some() {
                // GNU's evalerror longjmp discards the failing operand and
                // every remaining word of the command.
                break;
            }
            let Some((name, value)) = split_assignment_word(arg) else {
                evaluated.push(arg.clone());
                continue;
            };
            if value.starts_with(COMPOUND_ASSIGNMENT_MARKER)
                || value.starts_with('(') && value.ends_with(')')
            {
                evaluated.push(arg.clone());
                continue;
            }
            // GNU variables.c bind_variable_internal: the nameref cell
            // check runs on the RAW operand text before
            // bind_variable_value applies the integer evaluation, so
            // `declare -i foo=7*6` on a valueless nameref reports
            // `` `7*6': not a valid identifier `` — not `` `42' ``
            // (nameref12.sub:58). Only a chain that resolves keeps the
            // early evaluation; an unusable cell (Unresolved/MaxDepth)
            // must reach declare.rs's valid_nameref_value check raw.
            let base = name
                .strip_suffix('+')
                .unwrap_or(name)
                .split('[')
                .next()
                .unwrap_or(name);
            if matches!(
                self.nameref_resolution(base),
                NamerefResolution::Unresolved | NamerefResolution::MaxDepth
            ) {
                evaluated.push(arg.clone());
                continue;
            }
            match self.integer_assignment_eval(value) {
                Ok(number) => evaluated.push(format!("{name}={number}")),
                Err(message) => {
                    // GNU's word loop applied the attributes (and created the
                    // variable) before bind_variable_value's evalexp jumped:
                    // the failing name survives as a valueless declare operand
                    // (`declare -p nx` later prints `declare -i nx`).
                    evaluated.push(name.strip_suffix('+').unwrap_or(name).to_string());
                    failure = Some(message);
                }
            }
        }
        (evaluated, failure)
    }

    /// GNU variables.c:3320-3345 bind_variable_value → make_variable_value
    /// (variables.c:2920-2937): an assignment operand whose target carries
    /// the integer attribute evaluates the RHS with evalexp. readonly and
    /// export share declare.def's operand handling (setattr.def), so
    /// `readonly i=100+42` on an int-attributed local binds 142
    /// (varenv25.sub init_vars2). An evaluation failure follows
    /// variables.c:2938-2944: evalerror + jump_to_top_level(DISCARD) —
    /// the failing word and its successors are removed and the rendered
    /// diagnostic returned for the caller to emit.
    pub(in crate::executor) fn evaluate_integer_attribute_assignment_args(
        &self,
        args: &[String],
    ) -> (Vec<String>, Option<String>) {
        let mut failure: Option<String> = None;
        let mut evaluated: Vec<String> = Vec::with_capacity(args.len());
        for arg in args {
            if failure.is_some() {
                break;
            }
            let Some((name, value)) = split_assignment_word(arg) else {
                evaluated.push(arg.clone());
                continue;
            };
            if value.starts_with(COMPOUND_ASSIGNMENT_MARKER)
                || value.starts_with('(') && value.ends_with(')')
            {
                evaluated.push(arg.clone());
                continue;
            }
            let base = name
                .strip_suffix('+')
                .unwrap_or(name)
                .split('[')
                .next()
                .unwrap_or(name);
            let target_is_integer = match self.nameref_resolution(base) {
                NamerefResolution::Target(ref target) => {
                    is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, target)
                }
                _ => is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, base),
            };
            if !target_is_integer {
                evaluated.push(arg.clone());
                continue;
            }
            match self.integer_assignment_eval(value) {
                Ok(number) => evaluated.push(format!("{name}={number}")),
                Err(message) => {
                    // Same variables.c word-loop rule as the declare path: the
                    // attributes were applied before the evalexp jump, so the
                    // failing name survives as a valueless operand.
                    evaluated.push(name.strip_suffix('+').unwrap_or(name).to_string());
                    failure = Some(message);
                }
            }
        }
        (evaluated, failure)
    }
}

/// The names GNU keeps as INIT_DYNAMIC_VAR arrays
/// (variables.c:1844/1202): rendered by [`Executor::parameter_array_storage`]
/// or [`Executor::dynamic_stack_array_values`] but not necessarily carrying
/// an ARRAY/ASSOC mark, so the type-aware
/// [`Executor::parameter_is_array_variable`] must name them explicitly
/// rather than parse their rendered storage text (rubash#755).
pub(in crate::executor) fn is_dynamic_array_name(name: &str) -> bool {
    matches!(
        name,
        "PIPESTATUS"
            | "FUNCNAME"
            | "BASH_ARGC"
            | "BASH_ARGV"
            | "BASH_LINENO"
            | "BASH_SOURCE"
            | "GROUPS"
            | "DIRSTACK"
            | "BASH_ALIASES"
            | "BASH_CMDS"
    )
}

/// Element fetch over a dense dynamic-stack view with the storage path's
/// subscript semantics (`resolve_indexed_array_subscript` +
/// `array_value_at` over a contiguous 0..n render): non-negative indices
/// pass through, negative indices count back from the end
/// (max_index+1+index == len+index), an unresolvable negative index and an
/// out-of-range index both read as None. Callers own the diagnostic
/// posture, mirroring their storage counterparts.
pub(in crate::executor) fn dense_view_element(values: &[String], index: i128) -> Option<String> {
    let resolved = if index >= 0 {
        usize::try_from(index).ok()?
    } else {
        i128::try_from(values.len())
            .ok()?
            .checked_add(index)
            .and_then(|resolved| usize::try_from(resolved).ok())?
    };
    values
        .get(resolved)
        .map(|value| normalize_array_expanded_value(value.clone()))
}
