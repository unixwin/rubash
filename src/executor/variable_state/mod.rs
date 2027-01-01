mod tempenv_and_verify;

use super::*;
use crate::executor::markers::DATA_DOLLAR;

/// Borrowed twin of [`NamerefResolution`] that walks nameref chains directly
/// over live or saved cells without allocating intermediate target names.
pub(in crate::executor) enum NamerefResolutionRef<'a> {
    NotNameref,
    Target(&'a str),
    Unresolved,
    Circular,
    MaxDepth,
}

impl NamerefResolutionRef<'_> {
    fn into_owned(self) -> NamerefResolution {
        match self {
            NamerefResolutionRef::NotNameref => NamerefResolution::NotNameref,
            NamerefResolutionRef::Target(target) => NamerefResolution::Target(target.to_owned()),
            NamerefResolutionRef::Unresolved => NamerefResolution::Unresolved,
            NamerefResolutionRef::Circular => NamerefResolution::Circular,
            NamerefResolutionRef::MaxDepth => NamerefResolution::MaxDepth,
        }
    }
}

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

    pub(in crate::executor) fn nameref_resolution_ref<'a>(
        &'a self,
        name: &'a str,
    ) -> NamerefResolutionRef<'a> {
        Self::walk_nameref(name, |current| {
            let vars = &self.shell_state.env_vars;
            vars.attr_of(current)
                .nameref
                .then(|| vars.get(current).map_or("", String::as_str))
        })
    }

    /// GNU variables.c:3225 bind_variable and :2133 find_variable_nameref_context
    /// follow a local nameref from its own frame outwards. A global operand
    /// uses find_global_variable (:2305), which follows the ordinary read path.
    pub(in crate::executor) fn nameref_for_bind(
        &self,
        name: &str,
    ) -> (NamerefResolution, Option<(usize, VarAttrs)>) {
        let state = &self.shell_state;
        if !state.env_vars.attr_of(name).nameref {
            return (NamerefResolution::NotNameref, None);
        }
        let scopes = &state.local_var_scopes;
        if self.visible_local_scope_index(name).is_none() {
            return (self.nameref_resolution(name), None);
        }
        let mut limit = scopes.len();
        let mut saved = None;
        let resolution = Self::walk_nameref(name, |current| {
            // The first younger frame that localized this name saved the
            // binding visible at the limit. Without a shadow it is live.
            saved = (limit..scopes.len())
                .find(|&i| scopes[i].contains_key(current))
                .map(|i| {
                    (
                        i,
                        state.local_attr_scopes[i]
                            .get(current)
                            .copied()
                            .unwrap_or_default(),
                    )
                });
            let (attrs, cell) = match saved {
                Some((i, attrs)) => (attrs, scopes[i][current].as_deref()),
                None => (
                    state.env_vars.attr_of(current),
                    state.env_vars.get(current).map(String::as_str),
                ),
            };
            if !attrs.nameref {
                return None;
            }
            limit = scopes[..limit]
                .iter()
                .rposition(|scope| scope.contains_key(current))
                .map_or(0, |i| i + 1);
            Some(cell.unwrap_or_default())
        });
        match resolution {
            NamerefResolutionRef::Target(target) => {
                (NamerefResolution::Target(target.to_owned()), saved)
            }
            _ => (resolution.into_owned(), None),
        }
    }

    fn walk_nameref<'a>(
        name: &'a str,
        mut cell: impl FnMut(&str) -> Option<&'a str>,
    ) -> NamerefResolutionRef<'a> {
        // GNU variables.c:2011-2047 find_variable_nameref: level counts the
        // hops; level > NAMEREF_MAX (8, variables.h:181) reports
        // "maximum nameref depth exceeded" (MaxDepth here). A chain is only
        // "circular name reference" when the resolved variable is the
        // starting one (v == orig) or the one we just came from
        // (v == oldv); cycles that do not pass through orig keep looping
        // until the depth limit fires.
        let mut current = name;
        for level in 1..=9 {
            let Some(target) = cell(current) else {
                return if level == 1 {
                    NamerefResolutionRef::NotNameref
                } else {
                    NamerefResolutionRef::Target(current)
                };
            };
            if level > 8 {
                return NamerefResolutionRef::MaxDepth;
            }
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
            current = target;
        }
        NamerefResolutionRef::MaxDepth
    }

    pub(in crate::executor) fn nameref_resolution(&self, name: &str) -> NamerefResolution {
        self.nameref_resolution_ref(name).into_owned()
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
        if let Some((index, attrs)) = saved_attrs.filter(|(_, attrs)| attrs.array || attrs.assoc) {
            self.assign_saved_nameref(fallback, index, attrs, value, append);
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

    /// Update the saved binding in place. Evaluating an integer RHS must
    /// still see the callee's locals, so never swap the target into env_vars.
    pub(in crate::executor) fn assign_saved_nameref(
        &mut self,
        fallback: String,
        scope_index: usize,
        attrs: VarAttrs,
        value: String,
        append: bool,
    ) -> bool {
        if attrs.array || attrs.assoc {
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
            // Typed scopes parallel the value scopes frame for frame.
            self.shell_state.local_typed_scopes[scope_index]
                .insert(fallback.clone(), Some(typed_var));
        } else {
            let current = self.shell_state.local_var_scopes[scope_index][&fallback]
                .as_deref()
                .unwrap_or_default();
            let scalar = if attrs.integer {
                let current = current.to_owned();
                let Some(number) =
                    self.integer_bind_value(append.then_some(current.as_str()), &value)
                else {
                    return false;
                };
                number
            } else {
                let value = if append {
                    append_scalar_value(current, &value)
                } else {
                    value
                };
                if attrs.uppercase {
                    crate::locale::simple_uppercase(&value)
                } else if attrs.lowercase {
                    crate::locale::simple_lowercase(&value)
                } else {
                    value
                }
            };
            let typed = self.shell_state.local_typed_scopes[scope_index]
                .entry(fallback.clone())
                .or_default()
                .get_or_insert_with(|| crate::shell::Variable::scalar(String::new()));
            typed.value = crate::shell::ShellValue::Scalar(scalar.clone());
            self.shell_state.local_var_scopes[scope_index].insert(fallback.clone(), Some(scalar));
        }
        let saved = self.shell_state.local_attr_scopes[scope_index]
            .entry(fallback)
            .or_default();
        saved.declared_unset = false;
        saved.exported |= self.shell_state.env_vars.shell_option_enabled("allexport");
        self.pending_scalar_assignment = false;
        true
    }

    /// Zero-allocation read for a plain scalar variable (`Some(Some(s))` when
    /// set to a plain scalar, `Some(None)` when truly unset, `None` when
    /// dynamic / array / assoc / nameref / declared_unset / subscripted /
    /// present in session_env so the caller falls back to `shell_variable_value`).
    #[inline]
    fn is_non_plain_scalar_name(name: &str) -> bool {
        name.contains('[')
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
    }

    #[inline]
    pub(in crate::executor) fn plain_scalar_value_ref(&self, name: &str) -> Option<Option<&str>> {
        if Self::is_non_plain_scalar_name(name) {
            return None;
        }
        let pre_attrs = self.shell_state.env_vars.attr_of(name);
        let (name, attrs) = if pre_attrs.nameref {
            match self.nameref_resolution_ref(name) {
                NamerefResolutionRef::Target(target) => {
                    if Self::is_non_plain_scalar_name(target) {
                        return None;
                    }
                    (target, self.shell_state.env_vars.attr_of(target))
                }
                _ => return None,
            }
        } else {
            (name, pre_attrs)
        };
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
        let mut resolved_via_nameref = false;
        let (name, attrs): (&str, crate::shell::var_table::VarAttrs) = if pre_attrs.nameref {
            match self.nameref_resolution_ref(name) {
                NamerefResolutionRef::Target(target) => {
                    resolved_via_nameref = true;
                    let attrs = self.shell_state.env_vars.attr_of(target);
                    (target, attrs)
                }
                NamerefResolutionRef::Circular => {
                    eprintln!(
                        "{}warning: {}: circular name reference",
                        self.diagnostic_prefix(),
                        name
                    );
                    // GNU variables.c:2036-2046: circular refs inside a function
                    // resolve at the global scope without namerefs.
                    return self.circular_fallback_value(name);
                }
                NamerefResolutionRef::MaxDepth => {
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
                NamerefResolutionRef::Unresolved => return None,
                NamerefResolutionRef::NotNameref => (name, pre_attrs),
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

    pub(in crate::executor) fn eval_integer_assignment_value(&mut self, value: &str) -> i128 {
        self.eval_integer_bind(value).0.unwrap_or(0)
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
        &mut self,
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

#[cfg(test)]
mod nameref_scalar_read_fastpath_tests {
    use super::NamerefResolutionRef;
    use crate::executor::Executor;

    fn exec_script(script: &str) -> Executor {
        let tokens = crate::lexer::tokenize(script);
        let ast = crate::parser::parse(&tokens);
        let mut exec = Executor::new();
        exec.execute_ast(&ast).ok();
        exec
    }

    #[test]
    fn borrowed_nameref_resolution_handles_chains_and_edge_cases() {
        let exec = exec_script(
            r#"
t=hello
declare -n r1=t
declare -n r2=r1
declare -n r3=r2
declare -n empty_nr
"#,
        );
        assert!(matches!(
            exec.nameref_resolution_ref("t"),
            NamerefResolutionRef::NotNameref
        ));
        assert!(matches!(
            exec.nameref_resolution_ref("r1"),
            NamerefResolutionRef::Target("t")
        ));
        assert!(matches!(
            exec.nameref_resolution_ref("r3"),
            NamerefResolutionRef::Target("t")
        ));
        assert!(matches!(
            exec.nameref_resolution_ref("empty_nr"),
            NamerefResolutionRef::Unresolved
        ));
        assert_eq!(exec.plain_scalar_value_ref("r1"), Some(Some("hello")));
        assert_eq!(exec.plain_scalar_value_ref("r3"), Some(Some("hello")));
        assert_eq!(exec.plain_scalar_value_ref("empty_nr"), None);
    }

    #[test]
    fn plain_scalar_value_ref_declines_array_dynamic_and_circular_namerefs() {
        let exec = exec_script(
            r#"
a=(zero one two)
declare -n ra=a
declare -n ra2='a[2]'
declare -n rd=LINENO
declare -n c1=c2
declare -n c2=c1
"#,
        );
        assert_eq!(exec.plain_scalar_value_ref("ra"), None);
        assert_eq!(exec.plain_scalar_value_ref("ra2"), None);
        assert_eq!(exec.plain_scalar_value_ref("rd"), None);
        assert_eq!(exec.plain_scalar_value_ref("c1"), None);
    }

    #[test]
    fn nameref_scalar_reads_match_gnu_semantics() {
        let exec = exec_script(
            r#"
target=hello_world
declare -n r1=target
declare -n r2=r1
x=$r1
y="$r2"
z=${r2}
unset u
declare -n ru=u
w=$ru
"#,
        );
        assert_eq!(exec.last_exit_code(), 0);
        assert_eq!(exec.get_env("x"), Some("hello_world"));
        assert_eq!(exec.get_env("y"), Some("hello_world"));
        assert_eq!(exec.get_env("z"), Some("hello_world"));
        assert_eq!(exec.get_env("w"), Some(""));
    }
}
