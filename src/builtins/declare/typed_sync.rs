//! Typed variable-owner synchronization and nameref chain helpers for `declare`.

use super::names::{self, declare_base_name};
use super::storage::{indexed_array_entries, parse_assoc_words};
use super::{
    ARRAY_VARS, ASSOC_VARS, DECLARED_UNSET_VARS, EXPORTED_VARS, INTEGER_VARS, LOWERCASE_VARS,
    NAMEREF_VARS, READONLY_VARS, UPPERCASE_VARS,
};
use crate::executor::markers::STORAGE_WORD_PREFIX;
use crate::shell::VariableStore;

/// Synchronize indexed declarations into the typed variable owner after the
/// legacy builtin path has applied its attribute and encoding rules.
pub(crate) fn sync_typed_assignments(
    args: &[String],
    variables: &crate::shell::var_table::VarTable,
    store: &mut VariableStore,
) {
    // One name's mirror->cell sync, factored out so a nameref operand can
    // sync its resolved target with the same code (rubash#2655).
    fn sync_one(
        base: &str,
        variables: &crate::shell::var_table::VarTable,
        store: &mut VariableStore,
    ) {
        let Some(value) = variables.get(base) else {
            return;
        };
        if variables.is_marked(DECLARED_UNSET_VARS, base) {
            // A declared-but-unset variable has no value: its mirror
            // entry is an empty placeholder, and parsing it as an
            // implicit scalar would seed a phantom [0]="" element the
            // mirror does not have (GNU: the variable simply has no
            // cell contents — ${#a[@]} is 0). It reaches this sync when
            // an element bind FAILED and left it unset (rubash#2462);
            // any typed cell is stale by definition, so drop it.
            if variables.is_marked(ARRAY_VARS, base) {
                crate::executor::drop_typed_indexed_array(store, base);
            }
            return;
        }
        if variables.is_marked(ARRAY_VARS, base) {
            let entries = indexed_array_entries(value);
            // rubash#616: preserve sparse keys — a values-only replace
            // enumerates densely, so `declare -a a=([5]=x [2]=y)` seeded
            // {0,1} and the element-write append fast path misfired on
            // index==max+1, duplicating the segment (GNU array.c
            // array_insert keeps the real index).
            let keyed = entries
                .into_iter()
                .map(|(index, value)| (i64::try_from(index).unwrap_or(i64::MAX), value));
            if store.replace_indexed_array_entries(base, keyed).is_err() {
                crate::executor::drop_typed_indexed_array(store, base);
            }
        } else if variables.is_marked(ASSOC_VARS, base) {
            let _ = store.replace_associative_array(base, parse_assoc_words(value));
        }
    }
    // `declare -n` / `local -n` binds the nameref cell itself and never
    // writes through to the target (GNU declare.def: making_nameref stops
    // the nameref lookup), so there is no target mirror to re-read: parsing
    // it here cost time proportional to the referenced array.
    let binds_nameref = args
        .iter()
        .take_while(|arg| arg.len() > 1 && arg.starts_with(['-', '+']) && *arg != "--")
        .any(|arg| arg.starts_with('-') && arg.contains('n'));
    let mut parse_options = true;
    for arg in args {
        if parse_options && arg == "--" {
            parse_options = false;
            continue;
        }
        let Some((raw_name, _)) = arg.split_once('=') else {
            continue;
        };
        let name = raw_name.strip_suffix('+').unwrap_or(raw_name);
        let Some(base) = declare_base_name(name) else {
            continue;
        };
        sync_one(base, variables, store);
        // rubash#2655: a `declare`/`local` operand naming a nameref binds
        // the RESOLVED target — the builtin wrote the target's mirror, so
        // syncing only the operand name left the target's typed cell stale
        // and the command-boundary verifier panicked on the next check
        // (nameref18/21/22/23.sub: `declare b+=1` with `b -> a[0]` moved
        // the mirror to 6 while the cell still held 5). A subscripted
        // cell resolves to its array base (`a[0]` -> `a`).
        if binds_nameref {
            continue;
        }
        if let Some((_, target)) = declare_nameref_chain(variables, base) {
            if let Some(target_base) = declare_base_name(&target) {
                if target_base != base {
                    sync_one(target_base, variables, store);
                }
            }
        }
    }
}

/// Synchronize the final declare attribute markers into the typed variable owner.
pub(crate) fn sync_typed_attributes(
    args: &[String],
    variables: &crate::shell::var_table::VarTable,
    store: &mut VariableStore,
) {
    // A case attribute in THIS command rewrites stored values in the
    // mirror (attrs.rs apply_varcasemod pass), not just the marks: an
    // already-shaped typed cell must be refreshed from the mirror or
    // the two owners disagree (rubash#1398: `declare -A h=([k]=v)` in
    // an earlier command, then `declare -u h`, left the cell holding
    // the unfolded values).
    let case_touched = {
        let mut parse_options = true;
        let mut found = false;
        for arg in args {
            if parse_options && arg == "--" {
                parse_options = false;
                continue;
            }
            if parse_options
                && arg.starts_with('-')
                && arg.len() > 1
                && arg[1..].chars().all(|c| c.is_ascii_alphabetic())
            {
                if arg[1..].contains(['u', 'l', 'c']) {
                    found = true;
                }
                continue;
            }
            break;
        }
        found
    };

    let mut in_opts = true;
    for arg in args {
        if in_opts {
            if arg == "--" {
                in_opts = false;
                continue;
            }
            if arg.len() > 1 && arg.starts_with(['-', '+']) {
                continue;
            }
            in_opts = false;
        }
        let raw_name = arg.split_once('=').map(|(name, _)| name).unwrap_or(arg);
        let name = raw_name.strip_suffix('+').unwrap_or(raw_name);
        let Some(base) = declare_base_name(name) else {
            continue;
        };
        // If the variable doesn't exist in the typed store, create it from env_vars.
        if store.get(base).is_none() {
            let value = variables.get(base).cloned().unwrap_or_default();
            let _ = store.set_scalar(base, value);
        } else if case_touched
            && !variables.is_marked(ARRAY_VARS, base)
            && !variables.is_marked(ASSOC_VARS, base)
            && matches!(
                store.get(base).map(|v| &v.value),
                Some(crate::shell::ShellValue::Scalar(_))
            )
        {
            // Case conversion rewrote the scalar's mirror value without
            // an assignment operand (rubash#1398 scalar leg).
            if let Some(value) = variables.get(base) {
                if let Some(variable) = store.get_mut(base) {
                    variable.value = crate::shell::ShellValue::Scalar(value.clone());
                }
            }
        } else if arg.contains('=') {
            // When there's an assignment in a declare/typed command and the
            // variable already exists in the typed store, update its value
            // to match env_vars (this handles local shadowing of parent vars).
            if let Some(value) = variables.get(base) {
                if let Some(variable) = store.get_mut(base) {
                    // Update the scalar value while preserving the variable's type state.
                    variable.value = crate::shell::ShellValue::Scalar(value.clone());
                }
            }
        }
        if variables.is_marked(ARRAY_VARS, base)
            && (case_touched
                || !matches!(
                    store.get(base).map(|v| &v.value),
                    Some(crate::shell::ShellValue::IndexedArray(_))
                ))
        {
            // GNU arrayfunc.c convert_var_to_array: a scalar's value moves to
            // element 0 when the variable gains att_array — with
            // localvar_inherit that scalar is the inherited caller's value
            // (`declare -a v` on v=7 keeps [0]="7"). Serialized storage text
            // is parsed back into entries.
            let env_value = variables.get(base).cloned().unwrap_or_default();
            if env_value.starts_with(STORAGE_WORD_PREFIX)
                || (env_value.starts_with('(') && env_value.ends_with(')'))
            {
                // Parsed back with keys intact (same sparse-cell reason as
                // above: a values-only replace would seed {0,1} for
                // `([5]=x [2]=y)`). The scalar/empty arms below stay dense,
                // which is correct there (a scalar moves to element 0).
                let keyed = indexed_array_entries(&env_value)
                    .into_iter()
                    .map(|(index, value)| (i64::try_from(index).unwrap_or(i64::MAX), value));
                if store.replace_indexed_array_entries(base, keyed).is_err() {
                    crate::executor::drop_typed_indexed_array(store, base);
                }
            } else {
                let elements: Vec<String> = if env_value.is_empty() {
                    Vec::new()
                } else {
                    vec![env_value]
                };
                crate::executor::replace_typed_indexed_array(store, base, elements);
            }
        } else if variables.is_marked(ASSOC_VARS, base)
            && (case_touched
                || !matches!(
                    store.get(base).map(|v| &v.value),
                    Some(crate::shell::ShellValue::AssociativeArray(_))
                ))
        {
            // GNU arrayfunc.c:111-140 convert_var_to_assoc: a scalar's value
            // moves to element "0" when the variable gains att_assoc —
            // `declare -A v` on an inherited scalar v=7 keeps [0]="7" so a
            // later `v+=(1 one)` merges instead of replacing. Serialized
            // assoc storage text is parsed back into entries.
            let env_value = variables.get(base).cloned().unwrap_or_default();
            let entries: Vec<(String, String)> = if env_value.starts_with(STORAGE_WORD_PREFIX)
                || (env_value.starts_with('(') && env_value.ends_with(')'))
            {
                parse_assoc_words(
                    env_value
                        .strip_prefix(STORAGE_WORD_PREFIX)
                        .unwrap_or(&env_value),
                )
            } else if env_value.is_empty() {
                Vec::new()
            } else {
                vec![("0".to_string(), env_value)]
            };
            let _ = store.replace_associative_array(base, entries);
        }
        if let Some(variable) = store.get_mut(base) {
            variable.exported = variables.is_marked(EXPORTED_VARS, base);
            variable.readonly = variables.is_marked(READONLY_VARS, base);
            variable.integer = variables.is_marked(INTEGER_VARS, base);
            variable.uppercase = variables.is_marked(UPPERCASE_VARS, base);
            variable.lowercase = variables.is_marked(LOWERCASE_VARS, base);
            variable.nameref = if variables.is_marked(NAMEREF_VARS, base) {
                arg.split_once('=').map(|(_, value)| value.to_string())
            } else {
                None
            };
        }
    }
}

/// Minimal flag scan used by the executor to decide whether a declare/typeset
/// invocation follows nameref chains (declare.def:704-806 applies when the
/// command has neither -n nor +n among its options).
pub(crate) fn declare_nameref_flags(args: &[String]) -> (bool, bool) {
    let mut nameref = false;
    let mut unset_nameref = false;
    let mut parse_options = true;
    for arg in args {
        if parse_options && arg == "--" {
            parse_options = false;
            continue;
        }
        if parse_options
            && (arg.starts_with('-') || arg.starts_with('+'))
            && arg != "-"
            && arg != "+"
        {
            let set_attr = arg.starts_with('-');
            for option in arg[1..].chars() {
                match option {
                    'n' if set_attr => nameref = true,
                    'n' => unset_nameref = true,
                    _ => {}
                }
            }
            continue;
        }
        break;
    }
    (nameref, unset_nameref)
}

/// Resolve the nameref assignment targets for an upcoming declare invocation:
/// for every `name=value` argument whose base is a marked nameref, returns
/// `(base, final_target)` from declare_nameref_chain so the executor can
/// mirror the new target value into the typed owner (variables.c:2051
/// find_variable_last_nameref traversal).
pub(crate) fn nameref_assignment_targets(
    args: &[String],
    variables: &crate::shell::var_table::VarTable,
) -> Vec<(String, String)> {
    let mut targets = Vec::new();
    for arg in args {
        let Some((raw_lhs, _)) = arg.split_once('=') else {
            continue;
        };
        let lhs = raw_lhs.strip_suffix('+').unwrap_or(raw_lhs);
        let Some(base) = declare_base_name(lhs) else {
            continue;
        };
        if let Some((_, target)) = declare_nameref_chain(variables, base) {
            targets.push((base.to_string(), target));
        }
    }
    targets
}

/// GNU variables.c:2051 find_variable_last_nameref: walk the nameref chain
/// while each cell is itself a nameref value (identifier or array reference)
/// and return `(last_nameref_name, final_target_name)`. Returns None when
/// NAME is not a nameref or the chain does not resolve to a variable-like
/// cell (GNU then keeps operating on the nameref itself).
pub(super) fn declare_nameref_chain(
    variables: &crate::shell::var_table::VarTable,
    name: &str,
) -> Option<(String, String)> {
    if !variables.is_marked(NAMEREF_VARS, name) {
        return None;
    }
    let mut last = name.to_string();
    let mut current = name.to_string();
    for _ in 0..16 {
        if !variables.is_marked(NAMEREF_VARS, &current) {
            break;
        }
        let cell = variables.get(&current)?.clone();
        if !names::valid_nameref_value(&cell) {
            return None;
        }
        last = current;
        current = cell;
    }
    if last == current {
        return None;
    }
    Some((last, current))
}

/// GNU declare.def:623-640 declare_transform_name: at function scope every
/// operand (bare or `name=value`) resolves through namerefs to the name that
/// make_local_variable actually localizes -- `declare -a ref` on ref->var
/// creates a local array `var`, and a bare `declare ref` creates local `var`.
/// Returns the resolved operand names (bare names of `x[i]` cells included).
pub(crate) fn nameref_resolved_operand_names(
    args: &[String],
    variables: &crate::shell::var_table::VarTable,
) -> Vec<String> {
    let mut resolved = Vec::new();
    for arg in args {
        if arg == "--" || arg == "-" || arg == "+" {
            continue;
        }
        if arg.starts_with('-') || arg.starts_with('+') {
            continue;
        }
        let (raw_lhs, _) = arg.split_once('=').unwrap_or((arg.as_str(), ""));
        let lhs = raw_lhs.strip_suffix('+').unwrap_or(raw_lhs);
        let Some(base) = declare_base_name(lhs) else {
            continue;
        };
        if let Some((_, target)) = declare_nameref_chain(variables, base) {
            resolved.push(target);
        }
    }
    resolved
}
