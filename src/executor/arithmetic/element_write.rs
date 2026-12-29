//! Arithmetic array names and scalar projections. Element writes use the
//! shared evaluation log in arrays/arith_writes.rs.

use crate::shell::var_table::VarTable;

/// What the bare name denotes when its text is pasted into an expression or a
/// diagnostic: element 0 of an array (GNU get_string_value), never the storage
/// string, whose spelling depends on how the elements were written.
pub(super) fn string_value(env_vars: &VarTable, name: &str) -> Option<String> {
    let stored = env_vars.get(name)?;
    let attrs = env_vars.attr_of(name);
    Some(if attrs.array {
        crate::executor::array_value_at(stored, 0).unwrap_or_default()
    } else if attrs.assoc {
        crate::executor::assoc_value_at(stored, "0").unwrap_or_default()
    } else {
        stored.clone()
    })
}

/// Not one of the arrays the shell maintains itself.
pub(in crate::executor) fn plain_name(name: &str) -> bool {
    !matches!(name, "PIPESTATUS" | "DIRSTACK" | "FUNCNAME" | "GROUPS")
        && !name.starts_with("BASH")
        && !name.starts_with("__RUBASH")
}
