use super::*;
use crate::executor::markers::DATA_DOLLAR;

/// GNU sh_modcase CASE_CAPITALIZE (lib/sh/casemod.c, driven from
/// make_variable_value at variables.c:2975): the first character is
/// uppercased and the REST of the string is lowercased — the att_capcase
/// conversion applied on every bind (casemod.tests:99-103). Both halves
/// are per-character SIMPLE mappings (rubash#3790): Rust's full
/// `str::to_uppercase`/`to_lowercase` would map `ﬀ` to `FF` and `İ` to
/// `i` + U+0307, where GNU's towupper/towlower leave `ﬀ` alone and
/// lowercase `İ` to plain `i`.
pub(in crate::executor) fn capitalize_value(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => {
            crate::locale::simple_case_upper(first).to_string()
                + &crate::locale::simple_lowercase(chars.as_str())
        }
        None => value.to_string(),
    }
}

/// The case-attribute conversion GNU bind_variable_value applies to a
/// value being stored (variables.c:2970-2986): at most one of
/// att_uppercase / att_lowercase / att_capitalize can be in effect, in
/// that precedence. Shared by the scalar assignment funnel and the
/// per-element array write paths (rubash#1618/#1619). The conversion is
/// GNU sh_modcase's per-character SIMPLE mapping (lib/sh/casemod.c
/// towupper/towlower, locale-aware: no non-ASCII conversion in a
/// single-byte locale) — never Rust's full `str::to_uppercase` /
/// `str::to_lowercase` (rubash#3790).
pub(in crate::executor) fn apply_case_attributes(
    env_vars: &crate::shell::var_table::VarTable,
    name: &str,
    value: String,
) -> String {
    if is_marked_var(env_vars, UPPERCASE_VARS, name) {
        crate::locale::simple_uppercase(&value)
    } else if is_marked_var(env_vars, LOWERCASE_VARS, name) {
        crate::locale::simple_lowercase(&value)
    } else if is_marked_var(env_vars, CAPCASE_VARS, name) {
        capitalize_value(&value)
    } else {
        value
    }
}

impl Executor {
    /// shopt `expand_aliases` state — `pub` for the bin-side grouped-driver
    /// admission (rubash#414). GNU's non-interactive shell derives the
    /// parser's live flag as expand_aliases = posixly_correct
    /// (shell.c:1853 init_noninteractive); rubash folds that into the
    /// shopt flip itself (apply_posix_mode_transition), so this one
    /// predicate answers "aliases are live for the reader" in both modes.
    pub fn alias_expansion_enabled(&self) -> bool {
        self.shell_state
            .env_vars
            .get("__RUBASH_SHOPT_STATE")
            .is_some_and(|value| {
                value
                    .split(DATA_DOLLAR)
                    .any(|name| name == "expand_aliases")
            })
    }

    /// True when alias expansion cannot fire for the current shell state:
    /// either the alias table is empty, or `expand_aliases` is disabled
    /// (the non-interactive default, even when CLI startup pre-populates
    /// default aliases like `ls`/`grep`/`diff`).
    #[inline]
    pub(crate) fn aliases_inactive(&self) -> bool {
        self.shell_state.aliases.is_empty() || !self.alias_expansion_enabled()
    }

    /// True while executing a command batch whose source text was already
    /// alias-expanded by the grouped script driver (lexer::alias_stream,
    /// GNU parse.y alias_expand_token + push_string). Executor-level word
    /// expansion must not expand those words a second time
    /// (`echo` -> `echo a` -> `echo a a`).
    pub(crate) fn alias_streamed(&self) -> bool {
        self.shell_state
            .env_vars
            .contains_key("__RUBASH_ALIAS_STREAMED")
    }

    /// An inner parse whose source is NOT pre-expanded (source files read
    /// incrementally like GNU's reader_loop) lifts the streamed marker for
    /// the duration and restores it afterwards.
    pub(crate) fn suspend_alias_streamed(&mut self) -> Option<String> {
        self.shell_state.env_vars.remove("__RUBASH_ALIAS_STREAMED")
    }

    /// Mark the current execution's source as already alias-expanded at the
    /// input-stream level (comsub_body_alias_splice / expand_group_aliases).
    /// Returns the previous marker for resume_alias_streamed.
    pub(crate) fn mark_alias_streamed(&mut self) -> Option<String> {
        // rubash#4324 C4: the nested streamed-call hot case writes "1"
        // over a live "1" — a state-identical rewrite. Skip the insert
        // and its key String allocation; keep the mirror-write note so
        // the write stream the freshness protocol observes is exactly
        // the one VarTable::insert would have produced (for this
        // never-tracked housekeeping key the note is itself a no-op).
        // The guard re-reads the LIVE value: __RUBASH_ALIAS_STREAMED is
        // a user-assignable name, so nothing is assumed about it.
        // Returns what insert would have returned: the old value.
        if self
            .shell_state
            .env_vars
            .get("__RUBASH_ALIAS_STREAMED")
            .map(String::as_str)
            == Some("1")
        {
            self.shell_state
                .env_vars
                .note_mirror_write("__RUBASH_ALIAS_STREAMED");
            return Some("1".to_string());
        }
        self.shell_state
            .env_vars
            .insert("__RUBASH_ALIAS_STREAMED".to_string(), "1".to_string())
    }

    pub(crate) fn resume_alias_streamed(&mut self, saved: Option<String>) {
        // rubash#4324 C4: skip the restore write when the live marker
        // already equals the saved one (common nested streamed case).
        // Compared against the CURRENT value, so a body that changed
        // the marker still gets the exact restore below; the mirror
        // note is kept for the same write-stream reason as in
        // mark_alias_streamed (VarTable::remove notes too).
        if self
            .shell_state
            .env_vars
            .get("__RUBASH_ALIAS_STREAMED")
            .map(String::as_str)
            == saved.as_deref()
        {
            self.shell_state
                .env_vars
                .note_mirror_write("__RUBASH_ALIAS_STREAMED");
            return;
        }
        match saved {
            Some(value) => {
                self.shell_state
                    .env_vars
                    .insert("__RUBASH_ALIAS_STREAMED".to_string(), value);
            }
            None => {
                self.shell_state.env_vars.remove("__RUBASH_ALIAS_STREAMED");
            }
        }
    }

    pub(in crate::executor) fn apply_case_assignment_attributes(
        &self,
        name: &str,
        value: String,
    ) -> String {
        apply_case_attributes(&self.shell_state.env_vars, name, value)
    }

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

    pub(in crate::executor) fn nameref_resolution(&self, name: &str) -> NamerefResolution {
        // GNU variables.c:2011-2047 find_variable_nameref: level counts the
        // hops; level > NAMEREF_MAX (8, variables.h:181) reports
        // "maximum nameref depth exceeded" (MaxDepth here). A chain is only
        // "circular name reference" when the resolved variable is the
        // starting one (v == orig) or the one we just came from
        // (v == oldv); cycles that do not pass through orig keep looping
        // until the depth limit fires.
        if !is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, name) {
            return NamerefResolution::NotNameref;
        }
        let mut current = name.to_owned();
        for level in 1..=9 {
            if !is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, &current) {
                return NamerefResolution::Target(current);
            }
            if level > 8 {
                return NamerefResolution::MaxDepth;
            }
            let Some(target) = self.shell_state.env_vars.get(&current) else {
                // Marked nameref with no cell entry at all.
                return NamerefResolution::Unresolved;
            };
            if target.is_empty()
                || (!is_shell_name(target) && parse_array_subscript(target).is_none())
            {
                // GNU variables.c:2023-2026 find_variable_nameref: an empty
                // or unresolvable cell returns NULL, so the nameref reads
                // as unset (e.g. `typeset -n ref` -> ${ref-unset} yields
                // "unset"), never as its own cell text.
                return NamerefResolution::Unresolved;
            }
            if target == name || target == &current {
                return NamerefResolution::Circular;
            }
            current = target.clone();
        }
        NamerefResolution::MaxDepth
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

    /// Zero-allocation read for a plain scalar variable (`Some(Some(s))` when
    /// set to a plain scalar, `Some(None)` when truly unset, `None` when
    /// dynamic / array / assoc / nameref / declared_unset / subscripted /
    /// present in session_env so the caller falls back to `shell_variable_value`).
    #[inline]
    pub(in crate::executor) fn plain_scalar_value_ref(&self, name: &str) -> Option<Option<&str>> {
        if name.contains('[')
            || matches!(
                name,
                "SECONDS"
                    | "EPOCHSECONDS"
                    | "EPOCHREALTIME"
                    | "BASH_MONOSECONDS"
                    | "RANDOM"
                    | "SRANDOM"
                    | "BASHPID"
                    | "BASH_SUBSHELL"
                    | "BASH_ARGV0"
                    | "FUNCNAME"
                    | "BASH_SOURCE"
                    | "GROUPS"
                    | "LINENO"
                    | "BASH_COMMAND"
                    | "SHELLOPTS"
                    | "BASHOPTS"
                    | "PIPESTATUS"
                    | "HISTCMD"
                    | "BASH_ARGC"
                    | "BASH_ARGV"
                    | "BASH_LINENO"
                    | "DIRSTACK"
                    | "COMP_WORDS"
                    | "BASH_ALIASES"
                    | "BASH_CMDS"
            )
        {
            return None;
        }
        let attrs = self.shell_state.env_vars.attr_of(name);
        if attrs.nameref || attrs.array || attrs.assoc || attrs.declared_unset {
            return None;
        }
        if let Some(var) = self.shell_state.variables.get(name) {
            return match &var.value {
                crate::shell::ShellValue::Scalar(s) => Some(Some(s.as_str())),
                _ => None,
            };
        }
        if let Some(s) = self.shell_state.env_vars.get(name) {
            return Some(Some(s.as_str()));
        }
        if self.session_env_var_exact(name).is_some() {
            return None;
        }
        Some(None)
    }

    pub(in crate::executor) fn shell_variable_value(&self, name: &str) -> Option<String> {
        // Fuse the per-read attribute probes ([whitelist]: GNU reads one
        // SHELL_VAR flag word per lookup (variables.c); the five probes
        // below (nameref, array, declared-unset, assoc, array) each paid a
        // SipHash. One attr_of answers them together. An unmarked name
        // skips nameref resolution AND the NotNameref String alloc via the
        // borrow; a marked name takes the unchanged resolution path and
        // re-fetches flags for its target (attr_of().flag(key) is exactly
        // what is_marked_var consults, so the verdicts are identical;
        // resolution only reads, so the pre-fetch stays valid whenever the
        // name is unchanged).
        let pre_attrs = self.shell_state.env_vars.attr_of(name);
        let owned: String;
        let mut resolved_via_nameref = false;
        let (name, attrs): (&str, crate::shell::var_table::VarAttrs) = if pre_attrs.nameref {
            match self.nameref_resolution(name) {
                NamerefResolution::Target(target) => {
                    owned = target;
                    resolved_via_nameref = true;
                    let attrs = self.shell_state.env_vars.attr_of(&owned);
                    (&owned, attrs)
                }
                NamerefResolution::Circular => {
                    eprintln!(
                        "{}warning: {}: circular name reference",
                        self.diagnostic_prefix(),
                        name
                    );
                    // GNU variables.c:2036-2046: circular refs inside a function
                    // resolve at the global scope without namerefs.
                    return self.circular_fallback_value(name);
                }
                NamerefResolution::MaxDepth => {
                    // GNU find_variable_nameref (variables.c:2022-2023): a chain
                    // past NAMEREF_MAX resolves to nothing — the variable
                    // expands unset after the depth warning.
                    eprintln!(
                        "{}warning: {}: maximum nameref depth (8) exceeded",
                        self.diagnostic_prefix(),
                        name
                    );
                    return None;
                }
                // GNU: find_variable on an unresolvable nameref returns NULL —
                // the parameter is unset, not set-but-null (C3).
                NamerefResolution::Unresolved => return None,
                NamerefResolution::NotNameref => (name, pre_attrs),
            }
        } else {
            (name, pre_attrs)
        };
        // GNU variables.c: find_variable_nameref hands the resolved
        // target to the ordinary variable read, whose dynamic get-hooks
        // (variables.c: the RANDOM/SECONDS/BASHPID/... dynamic variables)
        // fire for the TARGET name. The direct-read callers layer
        // dynamic_parameter_value over the WRITTEN name, so a nameref to
        // a dynamic variable fell through to the target's never-bound
        // stored cell and expanded empty (rubash#1352). Consult the
        // dynamic table for the resolved target before the stored reads.
        if resolved_via_nameref {
            if let Some(value) = self.dynamic_parameter_value(name) {
                return Some(value);
            }
        }
        // GNU find_variable_nameref -> find_variable_internal resolves an
        // `arr[@]`/`arr[*]` cell to the array; scalar `${ref}` then reads
        // array_value's all-elements join (nameref18.sub `s=${ref}` yields
        // "1 2 3").
        if let Some(array_name) = name
            .strip_suffix("[@]")
            .or_else(|| name.strip_suffix("[*]"))
        {
            if let Some(storage) = self.parameter_array_storage(array_name) {
                let values = if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, array_name) {
                    assoc_hash_ordered_values(
                        &storage,
                        assoc_nbuckets(&self.shell_state.env_vars, array_name),
                    )
                } else {
                    array_values(&storage)
                };
                return Some(values.join(&self.ifs_first_char_separator()));
            }
        }
        // rubash#1282: BASH_ARGC/BASH_ARGV/BASH_LINENO are live views,
        // not storage — an unsubscripted read is element 0 of the view
        // (GNU variables.c: scalar array read == element 0). Falling
        // through to the env store leaked the raw storage repr
        // ("\x1d()" / "\x1d([0]=\"0\")") parked there by the startup /
        // materialization writes, while indexed reads (which divert to
        // the view) were correct.
        if matches!(name, "BASH_ARGC" | "BASH_ARGV" | "BASH_LINENO")
            && !attrs.assoc
            && !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name)
            && !self.dynamic_name_shadowed(name)
        {
            if let Some(values) = self.dynamic_stack_array_values(name) {
                // GNU subst.c:10131: the scalar read of a bare array
                // name is element 0 — absent (NULL) when the view is
                // empty, never a fabricated "" (rubash#2334).
                return values.into_iter().next();
            }
        }
        // rubash#2424: DIRSTACK carries the same #1282 shape with a
        // different view owner — the unsubscripted read is element 0
        // of the live directory stack (builtins/pushd.rs stack_value
        // over the __RUBASH_DIR_STACK carrier), and falling through
        // leaks the parked storage repr ("\u{1d}()") whenever the
        // mirror was never materialized by a named access. The mirror
        // presence gate keeps a lifetime `unset DIRSTACK` unbound
        // (unset removes the mirror; nothing below resurrects it),
        // and a plain local/tempenv shadow owns the read through its
        // own cell further down.
        if name == "DIRSTACK"
            && !attrs.assoc
            && !self.dirstack_shadowed()
            && self.shell_state.env_vars.contains_key("DIRSTACK")
        {
            return crate::builtins::pushd::stack_value(
                &self.shell_state.env_vars,
                &self.shell_state.cwd,
                0,
            );
        }
        if let Some(value) = self.array_element_parameter_value(name) {
            return Some(value);
        }
        // GNU semantics (variables.c array_value): once a variable has been
        // converted to an array (e.g. via `a[2]=bdef`), `${a}` is equivalent
        // to `${a[0]}`.  The scalar value in `shell_state.variables` is stale
        // and must not short-circuit the array lookup.  `unset a[0]` removes
        // element 0 from the array storage, so `${a}` must return empty.
        // The old is_marked_array_var arm is folded into the fused tail
        // below: it ran env.get + scalar_parameter_value, exactly the
        // fallthrough code, so the separate branch was redundant.
        // GNU builtins/declare.def:800-812: a valueless `declare
        // [-irux...] NAME` binds a NULL cell (variables.c:1912 var_isset is
        // `var->value != 0`) and sets att_invisible, so `${V+set}` /
        // `${V-word}` treat the name as unset until a real assignment binds
        // a value. The DECLARED_UNSET_VARS mark records that state; the
        // empty scalar materialized into the typed store by
        // sync_typed_attributes must not override it (rubash#409).
        if attrs.declared_unset && !self.shell_state.env_vars.contains_key(name) {
            return None;
        }
        if !attrs.assoc && !attrs.array {
            if let Some(crate::shell::Variable {
                value: crate::shell::ShellValue::Scalar(value),
                ..
            }) = self.shell_state.variables.get(name)
            {
                return Some(value.clone());
            }
        }
        // Same verdicts as scalar_parameter_value (assoc `0`-key, array
        // element 0, else the stored bytes) answered from the fused flags.
        self.shell_state.env_vars.get(name).and_then(|value| {
            if attrs.assoc {
                assoc_value_at(value, "0")
            } else if attrs.array {
                array_value_at(value, 0)
            } else {
                Some(value.to_string())
            }
        })
    }

    pub(in crate::executor) fn scalar_parameter_value(
        &self,
        name: &str,
        value: &str,
    ) -> Option<String> {
        if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name) {
            return assoc_value_at(value, "0");
        }
        if is_marked_array_var(&self.shell_state.env_vars, name) {
            return array_value_at(value, 0);
        }
        Some(value.to_string())
    }

    pub(in crate::executor) fn eval_integer_assignment_value(&self, value: &str) -> i128 {
        eval_conditional_arith_value(value, &self.shell_state.env_vars).unwrap_or(0)
    }

    /// GNU `make_variable_value` (variables.c:2905) for one array-element
    /// store, shared by `mapfile` (both drivers) and `read -a` (rubash#3659):
    /// an integer array's element is evaluated arithmetically first
    /// (`evalexp`, empty/non-numeric -> 0), then the case attributes fold
    /// it — the same two steps the direct element assignment path
    /// (array_assignment_exec.rs) applies inline. The case step after an
    /// integer eval is a no-op on `itos` output, so this matches GNU's
    /// if/else-if chain observably. A mapfile -C callback still receives
    /// the raw record; conversion happens only at the bind.
    pub(in crate::executor) fn convert_array_element_value(
        &self,
        name: &str,
        value: &str,
    ) -> String {
        let attrs = self.shell_state.env_vars.attr_of(name);
        let value = if attrs.integer {
            self.eval_integer_assignment_value(value).to_string()
        } else {
            value.to_string()
        };
        self.apply_case_assignment_attributes(name, value)
    }

    pub(in crate::executor) fn mark_exported(&mut self, name: &str) {
        // VarTable keeps the structured att_exported bit and the serialized
        // EXPORTED_VARS list in sync in one call (variables.h:124-133).
        self.shell_state.env_vars.mark_name(EXPORTED_VARS, name);
    }

    pub(in crate::executor) fn keeps_temporary_assignments(&self, cmd: &CommandNode) -> bool {
        // TODO(execute_cmd.c/variables.c): Bash has precise persistence rules
        // for assignment words before special builtins. This covers the POSIX
        // special-builtin and export cases exercised by upstream builtins.tests.
        let Some(command) = cmd.words.first().map(String::as_str) else {
            return false;
        };

        matches!(command, "export" | "readonly")
            || ((command == "declare" || command == "typeset")
                && Self::declare_applies_persistent_attribute(cmd))
            || (command == "eval" && cmd.assignment_keys().any(|name| name.ends_with('+')))
            || (self
                .shell_state
                .env_vars
                .get("__RUBASH_POSIX_MODE")
                .map(String::as_str)
                == Some("1")
                && is_posix_special_builtin(command))
    }

    /// Whether this command is an attribute builtin whose GNU flow absorbs
    /// from the temporary environment only its NAMED operands (rubash#538).
    pub(in crate::executor) fn attribute_builtin_absorbs_named_tempenv(cmd: &CommandNode) -> bool {
        let Some(command) = cmd.words.first().map(String::as_str) else {
            return false;
        };
        if matches!(command, "export" | "readonly") {
            // `export -f`/`readonly -f` operands name functions, not
            // variables: set_var_attribute is never called for them, so
            // nothing absorbs.
            !cmd.words[1..]
                .iter()
                .take_while(|w| w.starts_with('-') && w.len() > 1)
                .any(|w| w.contains('f'))
        } else {
            (command == "declare" || command == "typeset")
                && Self::declare_applies_persistent_attribute(cmd)
        }
    }

    /// The variable names an attribute builtin's operands name (the set
    /// GNU set_var_attribute absorbs from the temporary environment,
    /// setattr.def:590-614). Nameref-resolved targets resolve through the
    /// same cell validation apply_export_arg performs.
    pub(in crate::executor) fn attribute_builtin_operand_names(
        &self,
        cmd: &CommandNode,
    ) -> std::collections::HashSet<String> {
        let mut keep = std::collections::HashSet::new();
        for word in cmd.words.iter().skip(1) {
            let name = word.split('=').next().unwrap_or(word);
            let name = name.strip_suffix('+').unwrap_or(name);
            let mut chars = name.chars();
            let valid = match chars.next() {
                Some(first) if first == '_' || first.is_ascii_alphabetic() => {
                    chars.all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
                }
                _ => false,
            };
            if !valid {
                continue;
            }
            let resolved = match self.nameref_resolution(name) {
                NamerefResolution::Target(target) => target,
                _ => name.to_string(),
            };
            keep.insert(resolved);
        }
        keep
    }

    // GNU declare.def:1045-1086: a variable found in the temporary environment
    // is converted into a real variable (keeping its value, dropping the
    // tempenv attribute) only when the declare applies the export or readonly
    // attribute — `var=value declare -x var` behaves like `var=value export
    // var`.  Attribute-free forms (`declare -p`, `declare -i`, plain
    // `declare name`) leave the assignment temporary, so it vanishes with the
    // command.
    fn declare_applies_persistent_attribute(cmd: &CommandNode) -> bool {
        cmd.words
            .iter()
            .skip(1)
            .take_while(|word| {
                let word = word.as_str();
                word.starts_with('-') && word.len() > 1 && word != "--"
            })
            .any(|word| word.contains('x') || word.contains('r'))
    }

    pub(crate) fn posix_mode_enabled(&self) -> bool {
        self.shell_state
            .env_vars
            .get("__RUBASH_POSIX_MODE")
            .map(String::as_str)
            == Some("1")
    }

    /// GNU variables.c:6257-6266 sv_strict_posix, invoked from every
    /// funnel that binds, unbinds or restores POSIXLY_CORRECT (the
    /// assignment funnel, the declare-family stores, unset, the
    /// tempenv restore and the function-frame pop): the mode
    /// re-derives from the variable's CURRENT isset-ness — present in
    /// either store (scalar env text or a typed array/assoc cell),
    /// with any value including empty. The variable itself is never
    /// written by the sync (rubash#3661).
    pub(in crate::executor) fn sync_posix_mode_from_variable(&mut self) {
        let isset = self.shell_state.env_vars.contains_key("POSIXLY_CORRECT")
            || self.shell_state.variables.get("POSIXLY_CORRECT").is_some();
        crate::builtins::set::sync_posix_mode_from_variable(&mut self.shell_state.env_vars, isset);
    }

    /// The declare-family entry points (declare/typeset/local/export/
    /// readonly) store their operands through the builtin layer, not
    /// through apply_shell_assignment, so the sv_strict_posix hook
    /// fires here instead: when any operand is a BIND of
    /// POSIXLY_CORRECT (`name=value`, `name+=value`, `name[sub]=value`
    /// or the compound `name=(...)`), re-derive the mode once the
    /// builtin has stored it. Bare-name operands only set attributes
    /// in GNU (no bind_variable, no hook) and do not fire it
    /// (rubash#3661).
    pub(in crate::executor) fn sync_posix_mode_if_assignment_operands(&mut self, words: &[String]) {
        let binds = words.iter().any(|word| {
            let Some((lhs, _)) = word.split_once('=') else {
                return false;
            };
            let lhs = lhs.strip_suffix('+').unwrap_or(lhs);
            lhs.split('[').next().unwrap_or(lhs) == "POSIXLY_CORRECT"
        });
        if binds {
            self.sync_posix_mode_from_variable();
        }
    }

    /// GNU variables.c + execute_cmd.c: a listing builtin (export -p,
    /// declare -p, readonly -p, bare set, compgen -e/-v) iterates the
    /// real variable contexts (all_shell_variables / vapply); a
    /// `name=value cmd` binding lives in the separate temporary_env
    /// table and reaches a listing ONLY when it was pushed into a
    /// context (function call via push_context, eval/source via a
    /// VC_BLTNENV scope) — never for the very command whose prefix
    /// carries it (find_variable still finds it for explicit-name
    /// lookups, variables.c:1980). Rubash's single table flattens the
    /// two, so a listing executed by the carrying command must render
    /// the binding UNDERNEATH the innermost tempenv frame instead:
    /// for each name the innermost active apply frame bound, the
    /// pre-frame snapshot from tempenv_previous when a binding existed
    /// (env text + attrs), or None when the frame created the name
    /// (listings hide it). Names bound by OUTER frames are not in the
    /// innermost slice and render live — exactly the context-pushed
    /// visibility GNU gives them (rubash#1569).
    pub(in crate::executor) fn tempenv_listing_underlay(
        &self,
    ) -> crate::shell::var_table::TempenvListingUnderlay {
        let mut underlay = crate::shell::var_table::TempenvListingUnderlay::new();
        let Some(mark) = self.tempenv_marks.last() else {
            return underlay;
        };
        for name in &self.tempenv_names[*mark..] {
            if underlay.contains_key(name) {
                continue;
            }
            // rubash#1569/#1525: a PIPESTATUS tempvar's pre-frame
            // state is the (shape, vector) snapshot the apply
            // recorded, not the env/typed pair — the cell's value
            // lives in the shape machinery, so rebuild the listing
            // entry from the snapshot in the storage form the table
            // holds for the underlying cell.
            if name == "PIPESTATUS" {
                if let Some(entry) = self.pipestatus_listing_underlay_entry() {
                    underlay.insert(name.clone(), entry);
                    continue;
                }
            }
            let entry = self
                .tempenv_previous
                .get(name)
                .and_then(|(env, typed, attrs)| {
                    (env.is_some() || typed.is_some() || !attrs.is_empty())
                        .then(|| (env.clone(), *attrs))
                });
            underlay.insert(name.clone(), entry);
        }
        underlay
    }

    fn pipestatus_listing_underlay_entry(
        &self,
    ) -> Option<Option<(Option<String>, crate::shell::var_table::VarAttrs)>> {
        use crate::shell::state::PipestatusShape;
        let encoded = self.tempenv_pipestatus_state.as_ref()?;
        let (shape, vector) = crate::shell::state::decode_pipestatus_state(encoded)?;
        let mut attrs = self
            .tempenv_previous
            .get("PIPESTATUS")
            .map(|(_, _, attrs)| *attrs)
            .unwrap_or_default();
        let entry = match shape {
            PipestatusShape::Absent => None,
            PipestatusShape::LiveArray => {
                attrs.array = true;
                attrs.assoc = false;
                let entries: std::collections::BTreeMap<usize, String> = vector
                    .iter()
                    .filter(|(index, _)| *index >= 0)
                    .map(|(index, status)| (*index as usize, status.to_string()))
                    .collect();
                Some((
                    Some(super::arrays::format_indexed_array_storage(entries)),
                    attrs,
                ))
            }
            PipestatusShape::ValuelessArray => {
                attrs.array = true;
                attrs.assoc = false;
                Some((None, attrs))
            }
            PipestatusShape::Valueless => {
                attrs.array = false;
                attrs.assoc = false;
                Some((None, attrs))
            }
            PipestatusShape::Scalar => {
                attrs.array = false;
                attrs.assoc = false;
                let text = vector
                    .iter()
                    .find(|(index, _)| *index == 0)
                    .map(|(_, status)| status.to_string())
                    .unwrap_or_default();
                Some((Some(text), attrs))
            }
        };
        Some(entry)
    }

    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    pub(in crate::executor) fn restore_temporary_assignments(
        &mut self,
        previous: Vec<(
            String,
            Option<String>,
            Option<crate::shell::Variable>,
            Option<VarAttrs>,
        )>,
    ) {
        if let Some(mark) = self.tempenv_marks.pop() {
            self.tempenv_names.truncate(mark);
        }
        // rubash#3071: the bound-value records die with their frame,
        // in lockstep with the mark above.
        self.tempenv_bound_frames.pop();
        // GNU variables.c:5760 { "BASH_COMPAT", sv_shcompat }: reinstalling
        // the saved binding re-runs the hook — flags re-derive from the
        // restored value and a restored invalid value re-reports
        // `compatibility value out of range` (verified oracle: temp-prefix
        // and function-local restores both emit). A restore that removed
        // the variable takes the `v == 0` arm (flags off, no diagnostic).
        let touched_bashcompat = previous.iter().any(|(name, ..)| name == "BASH_COMPAT");
        // GNU variables.c:5820/6257-6266 sv_strict_posix: reinstalling
        // (or dropping) a tempenv POSIXLY_CORRECT binding re-derives
        // the mode from the restored isset-ness — a temp prefix flips
        // POSIX on for the command and back off here (rubash#3661).
        let touched_posixly_correct = previous.iter().any(|(name, ..)| name == "POSIXLY_CORRECT");
        // rubash#4444: the pre-command snapshot of the posix-derived
        // options recorded by apply_temporary_assignments for a
        // temp-prefix POSIXLY_CORRECT bind (see there); consumed
        // after the mode re-derivation at the tail of this function.
        let posix_tempenv_options = previous
            .iter()
            .find(|(name, ..)| name == crate::shell::state::POSIX_TEMPENV_OPTIONS_SNAPSHOT_KEY)
            .and_then(|(_, value, _, _)| value.as_deref())
            .and_then(crate::shell::state::decode_posix_derived_options);
        // rubash#1525: this restore consumes the PIPESTATUS (shape,
        // vector) snapshot apply_temporary_assignments recorded, so
        // the promotion mirror of it has served its purpose.
        if previous
            .iter()
            .any(|(name, ..)| name == crate::shell::state::PIPESTATUS_STATE_SNAPSHOT_KEY)
        {
            self.tempenv_pipestatus_state = None;
        }
        // GNU variables.c:2615-2631 make_local_variable (was_tmpvar): a
        // declare/typeset/local operand bound by this command's prefix was
        // promoted to a frame local — its env binding must survive this
        // restore, and it keeps the tempvar's exported attribute.
        let promoted = std::mem::take(&mut self.tempenv_promoted_names);
        let mut deferred_attrs = Vec::new();
        for (name, value, typed_value, saved_attrs) in previous.into_iter().rev() {
            self.tempenv_previous.remove(&name);
            // rubash#1525: the PIPESTATUS shape/vector snapshot is
            // not a variable binding — reinstall the pair directly.
            // A promoted PIPESTATUS keeps the tempenv shape: its
            // binding survives as a frame local, and the frame's own
            // snapshot governs the shape when the frame pops.
            // rubash#4444: the posix-derived options snapshot is not
            // a variable binding either — it is applied at the tail,
            // after the mode re-derivation.
            if name == crate::shell::state::POSIX_TEMPENV_OPTIONS_SNAPSHOT_KEY {
                continue;
            }
            if name == crate::shell::state::PIPESTATUS_STATE_SNAPSHOT_KEY {
                if !promoted
                    .iter()
                    .any(|promoted_name| promoted_name == "PIPESTATUS")
                {
                    if let Some((shape, vector)) = value
                        .as_deref()
                        .and_then(crate::shell::state::decode_pipestatus_state)
                    {
                        self.shell_state.pipestatus_shape = shape;
                        self.shell_state.pipestatus = vector;
                    }
                }
                continue;
            }
            // GNU variables.c:4485-4525 push_posix_temp_var: a propagated
            // binding descended into the caller's context — the caller's
            // tempenv restore must not touch it, and it keeps the tempvar's
            // own attributes (v->attributes |= var->attributes).
            if let Some(attrs) = self
                .tempenv_propagated_names
                .iter()
                .find(|(propagated, _)| propagated == &name)
                .map(|(_, attrs)| *attrs)
            {
                deferred_attrs.push((name, attrs));
                continue;
            }
            if promoted.iter().any(|promoted_name| promoted_name == &name) {
                continue;
            }
            if crate::shell::var_table::VarAttrs::default()
                .flag(name.as_str())
                .is_some()
            {
                // A whole serialized attribute list (EXPORTED_VARS /
                // NAMEREF_VARS are tempenv entries themselves): restore the
                // string through VarTable so the structured attribute bits
                // follow it. The process-env sync the generic path does is
                // kept for parity with the pre-VarTable behavior (the
                // __RUBASH_* names ride the process environment to real
                // children).
                let process_value = value.clone();
                self.shell_state.env_vars.restore_attr_string(&name, value);
                if let Some(value) = process_value {
                    set_session_env(&name, value);
                } else {
                    crate::executor::local_helpers::unset_session_env(&name);
                }
                continue;
            }
            if let Some(value) = value {
                self.shell_state
                    .env_vars
                    .insert(name.clone(), value.clone());
                set_session_env(&name, value);
            } else {
                self.shell_state.env_vars.remove(&name);
                crate::executor::local_helpers::unset_session_env(&name);
            }
            // GNU variables.c:5819/5919 sv_path -> phash_flush
            // (rubash#1551): reinstalling the saved PATH binding is a
            // re-bind — locations remembered under the temp value die
            // with the restore (verified oracle: after `PATH=/tmp/pb
            // /usr/bin/true` the hash table is empty).
            if name == "PATH" {
                crate::builtins::hash::flush_command_hash_table(&mut self.shell_state.env_vars);
            }
            self.restore_typed_temporary_value(&name, typed_value);
            // rubash#1692: reinstalling the saved binding re-runs the
            // variable's watcher in GNU (the BASH_COMPAT precedent at
            // the head of this function) — for the locale family that
            // is sv_locale, and a restored invalid value re-warns
            // (`LC_ALL=bad` followed by `LC_ALL=C true` warns again
            // when the tempenv pops; verified oracle).
            self.note_locale_assignment(&name);
            // GNU variables.c pop_scope: the saved variable object — value
            // AND attributes — is reinstalled when the tempenv pops, so an
            // attribute gained mid-command (`a=7 f` where f runs
            // `readonly a`) does not leak onto the restored binding.
            if let Some(attrs) = saved_attrs {
                deferred_attrs.push((name, attrs));
            }
        }
        // The attribute-list env keys (__RUBASH_*_VARS) are tempenv entries
        // themselves whose whole-list restore ran above, so the per-name
        // attribute writes must go last or the list restore clobbers them.
        for (name, attrs) in deferred_attrs {
            set_var_attrs(&mut self.shell_state.env_vars, &name, attrs);
            // Only resync an existing typed cell — creating one for an unset
            // name would materialize `var=<unset>` bindings as `var=`.
            // rubash#2424: DIRSTACK is exempt while its dynamic face owns
            // the name — its env_vars mirror is a lazily materialized
            // projection of the __RUBASH_DIR_STACK carrier, so syncing
            // the cell from the mirror rebuilds it from stale text
            // (the init `()`), stamps the empty cell fresh, and every
            // cell-trusting read (${#DIRSTACK[@]}) reports 0 after any
            // tempenv window. The reinstalled snapshot cell is already
            // the correct pre-window state; the carrier materialization
            // (sync_dirstack_cell) refreshes it on the next named
            // access. While a plain local shadow owns the name the
            // mirror IS the binding's storage and the sync stays.
            if self.shell_state.variables.get(&name).is_some()
                && !(name == "DIRSTACK" && !self.dirstack_shadowed())
            {
                crate::builtins::declare::sync_typed_attributes(
                    &[name],
                    &self.shell_state.env_vars,
                    &mut self.shell_state.variables,
                );
            }
        }
        for name in promoted {
            self.mark_exported(&name);
        }
        if touched_bashcompat {
            if let Err(diagnostic) = crate::builtins::shopt::sync_compat_flags_from_bash_compat(
                &mut self.shell_state.env_vars,
            ) {
                // GNU sv_shcompat errors never carry a command segment
                // (internal_error, verified oracle: even `read BASH_COMPAT`
                // reports bare `BASH_COMPAT: ...`), so the plain
                // diagnostic_prefix is used, not the assignment one.
                let line = format!("{}{diagnostic}\n", self.diagnostic_prefix());
                self.emit_assignment_diag(line);
            }
        }
        if touched_posixly_correct {
            self.sync_posix_mode_from_variable();
        }
        // rubash#4444: the re-derivation above runs the
        // posix_initialize walk, whose disable side resets the
        // derived options (expand_aliases to the interactive
        // default, shift_verbose off, ...) — but a TEMPORARY bind's
        // episode is transparent in GNU, so write the pre-command
        // snapshot back over the walk. The walk writer keeps
        // $BASHOPTS at its snapshot semantics (rubash#1055) and the
        // sourcepath mirror in step.
        if let Some(values) = posix_tempenv_options {
            for (option, enabled) in crate::shell::state::POSIX_DERIVED_OPTIONS
                .iter()
                .zip(values.iter())
            {
                crate::builtins::shopt::set_option_from_posix_walk(
                    &mut self.shell_state.env_vars,
                    option,
                    *enabled,
                );
            }
        }
    }

    pub(in crate::executor) fn restore_typed_temporary_value(
        &mut self,
        name: &str,
        typed_value: Option<crate::shell::Variable>,
    ) {
        // Temporary assignment words must not outlive the command, even in the
        // typed owner that parameter expansion reads first. Remove then set so
        // a readonly flag gained mid-command cannot block the restore.
        self.shell_state.variables.remove(name);
        if let Some(variable) = typed_value {
            let _ = self.shell_state.variables.set(name.to_string(), variable);
        }
    }

    /// Debug-only systemic check of the typed-cell ↔ mirror invariant
    /// (rubash#616 follow-up): while no unsynced mirror write is pending
    /// (`VarTable::array_cells_dirty`), every structured `IndexedArray` /
    /// `AssociativeArray` cell in `shell_state.variables` must equal the
    /// parse of its rendered mirror projection in `shell_state.env_vars`.
    ///
    /// A mismatch means some mirror write path neither synced the typed
    /// cell nor marked the table dirty — exactly the class of bug the
    /// per-read `debug_assert_eq!` nets in `arrays/executor.rs` catch one
    /// element at a time, here caught systemically after every command. A
    /// dirty table is skipped wholesale: stale cells are legal there by
    /// contract (the mirror is authoritative until the next sync point).
    ///
    /// Cells whose mirror entry is absent are skipped: that is a different
    /// invariant (mirror removal), not the cell==mirror projection check.
    ///
    /// Called at every command boundary in debug builds
    /// (`command_execute.rs`) and directly by
    /// `tests/typed_cell_coherence_fuzz.rs`.
    ///
    /// rubash#1510: the full comparison is Θ(cell size), so running it for
    /// every cell at every command boundary made ANY loop whose body runs
    /// real commands pay Θ(total array elements) per iteration — the
    /// `"${a[@]}"` iteration O(n²). The per-name freshness protocol in
    /// `VarTable` (tracked / stale / mirror epoch) bounds the re-proof:
    /// a cell is skipped while it is *fresh* — proven coherent by an
    /// earlier pass of this very check, or marked synced by a write path
    /// that built cell and mirror together (`note_typed_cell_synced`) —
    /// and no mirror write has touched its name since. Every mirror
    /// write passes a `VarTable` choke point (`insert` / `remove` /
    /// `get_mut` / `entry` / `retain`; there is no `DerefMut`), which
    /// marks a tracked name stale and bumps its epoch, so the class this
    /// net exists to catch — a mirror write that neither synced the cell
    /// nor set the global dirty bit — still lands on a stale (or never
    /// tracked) name and is re-proven in full at the next boundary.
    #[cfg(debug_assertions)]
    pub fn verify_typed_cells(&mut self) {
        self.verify_typed_cells_impl(false);
    }

    /// Full-strength variant for the coherence fuzz: ignores per-name
    /// freshness and does not feed it, so a direct call always re-proves
    /// every structured cell against its mirror parse.
    #[cfg(debug_assertions)]
    pub fn verify_typed_cells_forced(&mut self) {
        self.verify_typed_cells_impl(true);
    }

    #[cfg(debug_assertions)]
    fn verify_typed_cells_impl(&mut self, forced: bool) {
        if self.shell_state.env_vars.array_cells_dirty() {
            return;
        }
        if forced {
            // Full-strength (coherence fuzz): re-prove every structured
            // cell, feed nothing.
            for (name, variable) in self.shell_state.variables.iter() {
                self.typed_cell_coherent(name, variable);
            }
            return;
        }
        // rubash#1956: candidate-driven boundary pass. Iterating the
        // whole variable store here made every command boundary cost
        // Θ(total variables) — a group of N scalar assignments paid
        // Θ(N²) fresh-checks (assign-wrap-8000 in a debug build:
        // 19.1s). The names that can possibly need proof are exactly
        //   stale ∪ cell-candidates:
        // a celled name that is not fresh is either stale (a choked
        // mirror write marked it — every epoch bump is paired with the
        // stale mark) or untracked, and every untracked celled name is
        // in the store's registry (each store mutation that creates a
        // cell registers it; `get_mut` registers conservatively). The
        // per-name treatment below is the old loop's, unchanged:
        // freshness skip, mirror-absent skip, full proof, track.
        let candidates: Vec<String> = self
            .shell_state
            .env_vars
            .stale_names()
            .iter()
            .chain(self.shell_state.variables.cell_candidate_names().iter())
            .cloned()
            .collect::<std::collections::HashSet<String>>()
            .into_iter()
            .collect();
        for name in &candidates {
            let verdict = {
                let Some(variable) = self.shell_state.variables.get(name) else {
                    // The variable is gone; its registry entry is dead.
                    self.shell_state.variables.drop_cell_candidate(name);
                    continue;
                };
                // Freshness skip (rubash#1510): the cell was proven
                // against this exact mirror epoch and no choked mirror
                // write has touched the name since.
                if self.shell_state.env_vars.cell_is_fresh(name) {
                    continue;
                }
                self.typed_cell_coherent(name, variable)
            };
            match verdict {
                // Just proven against the live mirror: register the
                // cell in the freshness protocol so later boundaries
                // skip it until a choked mirror write marks the name
                // stale again.
                Some(true) => self.shell_state.env_vars.track_cell(name),
                Some(false) => {}
                // Not (or no longer) a structured cell, or no mirror
                // behind it: nothing to prove until a cell (re)appears,
                // which re-registers the name.
                None => self.shell_state.variables.drop_cell_candidate(name),
            }
        }
    }

    /// The per-cell proof: `None` when `variable` holds no structured
    /// cell or the name has no mirror (both skip, as the pre-#1956 full
    /// iteration did); otherwise the exact cell↔mirror comparison,
    /// asserted in place, returning the coherence verdict.
    #[cfg(debug_assertions)]
    fn typed_cell_coherent(&self, name: &str, variable: &crate::shell::Variable) -> Option<bool> {
        match &variable.value {
            crate::shell::ShellValue::Scalar(_) => None,
            crate::shell::ShellValue::IndexedArray(cell) => {
                let mirror = self.shell_state.env_vars.get(name)?;
                let parsed = super::arrays::indexed_array_entries_cached(mirror);
                // Both maps are key-ascending, so a length check plus a
                // pairwise zip is an exact map comparison.
                let coherent = cell.len() == parsed.len()
                    && cell.iter().zip(parsed.iter()).all(
                        |((cell_index, cell_value), (parsed_index, parsed_value))| {
                            i64::try_from(*parsed_index)
                                .map(|index| index == *cell_index)
                                .unwrap_or(false)
                                && cell_value == parsed_value
                        },
                    );
                assert!(
                    coherent,
                    "typed indexed cell `{name}` disagrees with its mirror: \
                     cell={cell:?} mirror_parse={parsed:?} mirror={mirror:?}"
                );
                Some(coherent)
            }
            crate::shell::ShellValue::AssociativeArray(cell) => {
                let mirror = self.shell_state.env_vars.get(name)?;
                let parsed = super::assignment_helpers::assoc_entries_cached(mirror);
                let coherent = cell.len() == parsed.len()
                    && parsed
                        .iter()
                        .all(|(key, value)| cell.get(key).is_some_and(|v| v == value));
                assert!(
                    coherent,
                    "typed assoc cell `{name}` disagrees with its mirror: \
                     cell={cell:?} mirror_parse={parsed:?} mirror={mirror:?}"
                );
                Some(coherent)
            }
        }
    }

    /// rubash#1510: record that a write path just (re)built the typed
    /// cell for `name` and its mirror together (the sync helpers and the
    /// render they feed are one construction), so the command-boundary
    /// verifier may trust the pair until the next choked mirror write.
    /// Only an existing structured cell is registered — a refused write
    /// (readonly) drops its cell at the sync site, and a name with no
    /// structured cell keeps the mirror as its only truth. No-op in
    /// release builds: the verifier it feeds is debug-only.
    pub(in crate::executor) fn note_typed_cell_synced(&mut self, name: &str) {
        #[cfg(debug_assertions)]
        {
            if matches!(
                self.shell_state
                    .variables
                    .get(name)
                    .map(|variable| &variable.value),
                Some(crate::shell::ShellValue::IndexedArray(_))
                    | Some(crate::shell::ShellValue::AssociativeArray(_))
            ) {
                self.shell_state.env_vars.track_cell(name);
            }
        }
        #[cfg(not(debug_assertions))]
        let _ = name;
    }
}

#[cfg(test)]
mod aliases_inactive_tests {
    use super::*;

    fn run_script(exec: &mut Executor, script: &str) -> i32 {
        let tokens = crate::lexer::tokenize(script);
        let ast = crate::parser::parse(&tokens);
        exec.execute_ast(&ast).expect("execute_ast");
        exec.last_exit_code()
    }

    #[test]
    fn aliases_inactive_with_populated_default_aliases_and_shopt_toggle() {
        let mut exec = Executor::new();
        // Simulate CLI startup default aliases (e.g., ls, grep, diff) with
        // expand_aliases disabled (non-interactive default).
        assert_eq!(
            run_script(
                &mut exec,
                "alias ls='ls --color=auto' grep='grep --color=auto' :='false' mycmd='false'"
            ),
            0
        );
        assert!(!exec.shell_state.aliases.is_empty());
        assert!(!exec.alias_expansion_enabled());
        assert!(exec.aliases_inactive());

        // Bare `:` stays on the fast path and does not expand while inactive.
        assert_eq!(run_script(&mut exec, "\n:"), 0);

        // Enabling expand_aliases immediately deactivates the fast-path bypass.
        assert_eq!(run_script(&mut exec, "\nshopt -s expand_aliases"), 0);
        assert!(exec.alias_expansion_enabled());
        assert!(!exec.aliases_inactive());
        assert_eq!(run_script(&mut exec, "\nmycmd"), 1);
        assert_eq!(run_script(&mut exec, "\n:"), 1);

        // Disabling expand_aliases re-enables the inactive fast path and clears
        // alias_introduced_words cleanly.
        assert_eq!(run_script(&mut exec, "\nshopt -u expand_aliases"), 0);
        assert!(exec.aliases_inactive());
        assert_eq!(run_script(&mut exec, "\n:"), 0);
        assert_eq!(exec.alias_introduced_words.get(), 0);
    }
}
