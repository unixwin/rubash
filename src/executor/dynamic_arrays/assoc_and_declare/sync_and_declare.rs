mod declare_args;

use super::*;

impl Executor {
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

    /// `$BASHPID` as an expansion sees it. A simple pipeline element is a
    /// process of its own (execute_cmd.c:4617 execute_simple_command forks
    /// before it expands the words), one above the layer that runs it here;
    /// the clone that then runs a builtin element has the same number.
    /// `bashpid_value` stays the layer's: it is also the `$PPID` of an
    /// external element, which replaces that process.
    pub(in crate::executor) fn element_bashpid_value(&self) -> u32 {
        self.bashpid_value()
            .saturating_add(u32::from(self.expanding_element_words.get()))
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
