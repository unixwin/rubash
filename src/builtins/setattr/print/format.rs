use std::collections::HashSet;

use crate::builtins::setattr::value::format_array_value;

/// Render an array/assoc value for the export/readonly listings.
/// Associative values must go through the assoc formatter (declare's
/// storage renderer, ordered by bucket like GNU's print_assoc_assignment);
/// the indexed formatter would misread the assoc mirror as element text
/// (audit B4-F12: `declare -ax A1=([0]="[k]=v")` for a valued assoc).
pub(super) fn format_array_for_listing(
    env_vars: &crate::shell::var_table::VarTable,
    name: &str,
    is_assoc: bool,
    value: &str,
) -> String {
    if is_assoc {
        let nbuckets = crate::executor::assoc_nbuckets(env_vars, name);
        crate::builtins::declare::format_assoc_for_output(value, nbuckets)
    } else {
        format_array_value(value)
    }
}

/// GNU variables.c (print_var_list in POSIX mode, via setattr.def's
/// posix print path): a variable with NO value prints in the utility
/// form — `export name`, `export -a name`, `export -A name`,
/// `readonly name`, ... — never the `declare -x name` form the default
/// listing uses (audit B4-F12; verified against the 5.3.20 oracle for
/// scalar, indexed-array, and associative valueless names).
pub(super) fn posix_valueless_line(
    utility: &str,
    is_array: bool,
    is_assoc: bool,
    name: &str,
) -> String {
    if is_assoc {
        format!("{utility} -A {name}")
    } else if is_array {
        format!("{utility} -a {name}")
    } else {
        format!("{utility} {name}")
    }
}

/// Bool-flag form of `setattr_scalar_attrs` for callers that hold a
/// VarAttrs instead of the marked-name sets (the tempenv underlay
/// renders in print_exported/print_readonly, rubash#1569). The flag
/// order matches the set-based form exactly (i, r, x, l, u).
pub(super) fn setattr_scalar_attrs_for(
    readonly: bool,
    exported: bool,
    integer: bool,
    uppercase: bool,
    lowercase: bool,
) -> String {
    let mut attrs = String::from("-");
    if integer {
        attrs.push('i');
    }
    if readonly {
        attrs.push('r');
    }
    if exported {
        attrs.push('x');
    }
    if lowercase {
        attrs.push('l');
    }
    if uppercase {
        attrs.push('u');
    }
    attrs
}

pub(super) fn setattr_array_attrs_for(
    readonly: bool,
    exported: bool,
    integer: bool,
    uppercase: bool,
    lowercase: bool,
    assoc: bool,
) -> String {
    let mut attrs = String::from(if assoc { "-A" } else { "-a" });
    attrs.push_str(
        setattr_scalar_attrs_for(readonly, exported, integer, uppercase, lowercase)
            .trim_start_matches('-'),
    );
    attrs
}

pub(super) fn setattr_scalar_attrs(
    name: &str,
    readonly: bool,
    exported: bool,
    integers: &HashSet<String>,
    uppercase: &HashSet<String>,
    lowercase: &HashSet<String>,
) -> String {
    let mut attrs = String::from("-");
    if integers.contains(name) {
        attrs.push('i');
    }
    if readonly {
        attrs.push('r');
    }
    if exported {
        attrs.push('x');
    }
    if lowercase.contains(name) {
        attrs.push('l');
    }
    if uppercase.contains(name) {
        attrs.push('u');
    }
    attrs
}

pub(super) fn setattr_array_attrs(
    name: &str,
    readonly: bool,
    exported: bool,
    integers: &HashSet<String>,
    uppercase: &HashSet<String>,
    lowercase: &HashSet<String>,
    assoc: bool,
) -> String {
    let mut attrs = String::from(if assoc { "-A" } else { "-a" });
    attrs.push_str(
        setattr_scalar_attrs(name, readonly, exported, integers, uppercase, lowercase)
            .trim_start_matches('-'),
    );
    attrs
}
