//! Executor side of the §5.3 state views (API design §5.3; PLAN
//! row 6): capture and host-write helpers behind
//! `crate::api::views`.
//!
//! The split of labor is the no-shadow-bookkeeping rule (debugger
//! design §7): the snapshot *types* and the live view objects live
//! in `crate::api`, but every capture reads the engine's own stores
//! and dynamic views, and every write delegates to the machinery the
//! shell itself uses — the host write path (`set_env`), the array
//! state stores, the `cd` bindpwd path, the unset builtin's leaf
//! sequence. Nothing here maintains a parallel copy of any state.

mod mutations;
mod snapshots;
use super::*;
use crate::api::views::{
    DynamicStateSnapshot, FrameSnapshot, InspectionSnapshot, OptionFamily, OptionState,
    VariableAttrs, VariableSnapshot, VariableValue,
};
use crate::executor::markers::STORAGE_WORD_PREFIX;
use mutations::value_from_typed;

/// Merge the table's structured attribute word for `name` with the
/// typed cell's flags into the API attribute set. The two sources
/// are kept in sync by the write paths; the merge is a belt over
/// both because each carries flags the other lacks (the table word
/// has array/assoc/trace, the typed cell has the declare-time bits
/// in field form).
fn merged_attrs(
    table: crate::shell::var_table::VarAttrs,
    typed: Option<&crate::shell::Variable>,
    capcase: bool,
) -> VariableAttrs {
    VariableAttrs {
        exported: table.exported || typed.is_some_and(|cell| cell.exported),
        readonly: table.readonly || typed.is_some_and(|cell| cell.readonly),
        integer: table.integer || typed.is_some_and(|cell| cell.integer),
        nameref: table.nameref || typed.is_some_and(|cell| cell.nameref.is_some()),
        trace: table.trace,
        uppercase: table.uppercase || typed.is_some_and(|cell| cell.uppercase),
        lowercase: table.lowercase || typed.is_some_and(|cell| cell.lowercase),
        capcase,
        array: table.array,
        assoc: table.assoc,
    }
}

/// The snapshot attribute set in the shared declaration printer's
/// own attribute form.
fn decl_attrs_from(attrs: &VariableAttrs) -> crate::builtins::declare::DeclarationAttrs {
    crate::builtins::declare::DeclarationAttrs {
        exported: attrs.exported,
        readonly: attrs.readonly,
        array: attrs.array,
        assoc: attrs.assoc,
        integer: attrs.integer,
        uppercase: attrs.uppercase,
        lowercase: attrs.lowercase,
        capcase: attrs.capcase,
        nameref: attrs.nameref,
        trace: attrs.trace,
    }
}

/// The scalar RHS of a rendered declaration line, unquoted — the
/// inverse of the `sh_double_quote_text` every scalar dynamic arm
/// renders with, so a dynamic snapshot's value and declaration are
/// the *same* read (a second `dynamic_parameter_value` call would
/// draw RANDOM again and disagree with the printed line).
fn declaration_scalar_rhs(text: &str, name: &str) -> Option<String> {
    let rest = text.strip_prefix("declare ")?;
    let (_, rhs) = rest.split_once(&format!(" {name}="))?;
    let inner = rhs.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            out.push(chars.next()?);
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

/// Parse a mirror storage string into typed cells for a snapshot:
/// associative when the ASSOC mark is set, indexed when the value
/// carries the array storage form, scalar otherwise. Used for names
/// whose typed cell is absent (startup-seeded and materialized
/// arrays) — names with a typed cell snapshot from the cell itself.
fn value_from_mirror(
    env_vars: &crate::shell::var_table::VarTable,
    name: &str,
    mirror: &str,
    attrs: &VariableAttrs,
) -> VariableValue {
    if attrs.assoc {
        let entries = assoc_hash_ordered_entries(mirror, assoc_nbuckets(env_vars, name));
        let mut entries: Vec<(String, String)> = entries.into_iter().collect();
        entries.sort();
        return VariableValue::Associative(entries);
    }
    if attrs.array || mirror.starts_with(STORAGE_WORD_PREFIX) || mirror.starts_with('(') {
        let entries = indexed_array_entries(mirror)
            .into_iter()
            .map(|(index, value)| (index as i64, value))
            .collect();
        return VariableValue::Indexed(entries);
    }
    VariableValue::Scalar(mirror.to_string())
}

impl Executor {
    /// Capture one variable as the debuggee resolves it (§7.2):
    /// dynamic parameters first (their getter IS the read), then an
    /// innermost local binding, then the global stores.
    pub(crate) fn capture_variable(&self, name: &str) -> Option<VariableSnapshot> {
        let env_vars = &self.shell_state.env_vars;
        // Dynamic parameters: the declaration view is the same text
        // `declare -p NAME` prints (declare_local.rs merges it into
        // both operand and listing forms), so snapshot text and
        // builtin text are one rendering.
        if let Some(text) = self.dynamic_declaration_view(name) {
            let mut attrs = merged_attrs(
                env_vars.attr_of(name),
                self.shell_state.variables.get(name),
                env_vars.is_marked(CAPCASE_VARS, name),
            );
            let value = match name {
                "PIPESTATUS" => VariableValue::Indexed(self.pipestatus_entries()),
                "GROUPS" => VariableValue::Indexed(
                    self.groups_words()
                        .into_iter()
                        .enumerate()
                        .map(|(index, value)| (index as i64, value))
                        .collect(),
                ),
                "BASH_SOURCE" | "BASH_LINENO" | "BASH_ARGC" | "BASH_ARGV" => {
                    VariableValue::Indexed(
                        self.dynamic_stack_array_values(name)
                            .unwrap_or_default()
                            .into_iter()
                            .enumerate()
                            .map(|(index, value)| (index as i64, value))
                            .collect(),
                    )
                }
                _ => match declaration_scalar_rhs(&text, name) {
                    Some(value) => VariableValue::Scalar(value),
                    None => VariableValue::Unset,
                },
            };
            if matches!(value, VariableValue::Indexed(_)) {
                attrs.array = true;
            }
            return Some(VariableSnapshot {
                name: name.to_string(),
                value,
                attrs,
                dynamic: true,
                scope_depth: None,
                declaration: Some(text),
            });
        }
        // FUNCNAME has no dynamic declaration view (its scalar getter
        // is element 0, so the declaration match falls through), but
        // inside a function it is a first-class inspection target:
        // snapshot it from the composed stack view with the same
        // declaration shape the BASH_ARGC arm renders. At depth 0 the
        // array is invisible (variables.c:1812) and the name is
        // unbound here, as everywhere else.
        if name == "FUNCNAME" && self.shell_state.function_depth > 0 {
            let values = self
                .dynamic_stack_array_values("FUNCNAME")
                .unwrap_or_default();
            let mut attrs = merged_attrs(
                env_vars.attr_of(name),
                None,
                env_vars.is_marked(CAPCASE_VARS, name),
            );
            attrs.array = true;
            // The declaration goes through the shared printer over
            // the storage form, like every other array line.
            let storage = format_indexed_array_storage(
                values
                    .iter()
                    .enumerate()
                    .map(|(index, value)| (index, value.clone()))
                    .collect(),
            );
            let mut out: Vec<u8> = Vec::new();
            let declaration = crate::builtins::declare::print_declaration(
                "FUNCNAME",
                &storage,
                decl_attrs_from(&attrs),
                0,
                &mut out,
            )
            .ok()
            .and_then(|()| String::from_utf8(out).ok())
            .map(|text| text.trim_end_matches('\n').to_string());
            return Some(VariableSnapshot {
                name: name.to_string(),
                value: VariableValue::Indexed(
                    values
                        .into_iter()
                        .enumerate()
                        .map(|(index, value)| (index as i64, value))
                        .collect(),
                ),
                attrs,
                dynamic: true,
                scope_depth: None,
                declaration,
            });
        }
        // Local scope home. The scope maps hold the SAVED outer
        // bindings (value, attrs, typed cell) for restore at frame
        // return; while a frame is live, the local's own value and
        // attributes live in the global stores — which is why the
        // engine's read path (shell_variable_value) never consults
        // the scopes. The maps' keys are therefore the record of
        // WHICH names are local-bound in which live scope, and the
        // binding itself is captured from the global stores below,
        // exactly as the debuggee resolves it.
        let scope_count = self.shell_state.local_typed_scopes.len();
        let scope_depth = (0..scope_count).rev().find_map(|index| {
            if self.shell_state.local_typed_scopes[index].contains_key(name)
                || self.shell_state.local_var_scopes[index].contains_key(name)
            {
                Some(scope_count - 1 - index)
            } else {
                None
            }
        });
        // The visible binding (a live local's value sits in the
        // global stores; a global binding is the same read).
        let typed = self.shell_state.variables.get(name);
        let mirror = env_vars.get(name).cloned().or_else(|| {
            // Materialize-on-named-access cells (variables.c
            // get_dirstack and friends): the storage arms of
            // parameter_array_storage build them on demand.
            if matches!(name, "BASH_ALIASES" | "BASH_CMDS" | "DIRSTACK") {
                self.parameter_array_storage(name)
                    .filter(|storage| !storage.is_empty())
            } else {
                None
            }
        });
        if mirror.is_none() && typed.is_none() {
            // Declared-but-unset globals have no cell in either
            // store; the declaration printer's rule (an attribute or
            // the declared-unset mark) is what makes them visible.
            let declaration = crate::builtins::declare::declaration_line(name, env_vars, false);
            return declaration.map(|text| VariableSnapshot {
                name: name.to_string(),
                value: VariableValue::Unset,
                attrs: merged_attrs(
                    env_vars.attr_of(name),
                    None,
                    env_vars.is_marked(CAPCASE_VARS, name),
                ),
                dynamic: false,
                scope_depth,
                declaration: Some(text),
            });
        }
        let attrs = merged_attrs(
            env_vars.attr_of(name),
            typed,
            env_vars.is_marked(CAPCASE_VARS, name),
        );
        // The declared-unset guard, identical to the read path's
        // (variable_state.rs, rubash#409): a declared-unset name has
        // an empty scalar materialized in the typed store, and that
        // placeholder must not read as a bound empty value while no
        // mirror cell exists.
        let value = if env_vars.attr_of(name).declared_unset && mirror.is_none() {
            VariableValue::Unset
        } else {
            match (typed, &mirror) {
                // An array/assoc-marked name whose typed cell is a
                // plain Scalar holds no typed truth: the only Scalar
                // cells such names ever carry are the environment
                // import's verbatim copies of the mirror storage
                // string (init.rs seeds BASH_VERSINFO / DIRSTACK /
                // BASH_ALIASES / BASH_CMDS into the table as storage
                // forms, then VariableStore::from_var_table binds
                // the whole seeded table as scalar cells carrying
                // the table's per-name attribute provenance
                // (rubash#3083; exported provenance fixed by
                // rubash#3108). GNU's import binds only the process
                // environment's plain scalars (variables.c:368
                // initialize_shell_variables); its own array cells
                // are born as ARRAY objects (variables.c:1018
                // make_vers_array; variables.c:1882
                // init_dynamic_array_var for DIRSTACK). And the
                // seeded mirror is itself only a birth snapshot for
                // the materialized pair: DIRSTACK / BASH_ALIASES /
                // BASH_CMDS are rebuilt on each named access by
                // their storage arms (variables.c:1619 get_dirstack
                // is the GNU shape), which is why the mirror-absent
                // arm of the capture above already consults
                // parameter_array_storage for exactly these names.
                // So a named capture of this class reads through
                // that same materializing storage arm, falling back
                // to the mirror it would otherwise have parsed. A
                // structured typed cell (the write paths' synced
                // form) still wins, so user arrays are captured
                // exactly as before.
                (Some(variable), Some(text))
                    if (attrs.array || attrs.assoc)
                        && matches!(variable.value, crate::shell::ShellValue::Scalar(_)) =>
                {
                    let storage = self
                        .parameter_array_storage(name)
                        .filter(|storage| !storage.is_empty())
                        .unwrap_or_else(|| text.clone());
                    value_from_mirror(env_vars, name, &storage, &attrs)
                }
                (Some(variable), _) => value_from_typed(&variable.value),
                (None, Some(text)) => value_from_mirror(env_vars, name, text, &attrs),
                (None, None) => VariableValue::Unset,
            }
        };
        Some(VariableSnapshot {
            name: name.to_string(),
            value,
            attrs,
            dynamic: false,
            scope_depth,
            declaration: crate::builtins::declare::declaration_line(name, env_vars, false),
        })
    }
}
