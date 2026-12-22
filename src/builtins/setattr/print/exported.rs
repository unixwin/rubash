use std::io::{self, Write};

use super::{
    format_array_for_listing, posix_valueless_line, setattr_array_attrs, setattr_array_attrs_for,
    setattr_scalar_attrs, setattr_scalar_attrs_for,
};
use crate::builtins::setattr::marks::marked_vars;
use crate::builtins::setattr::value::{
    is_array_value, quote_export_value, quote_listing_value, valid_identifier,
};
use crate::builtins::setattr::{
    ARRAY_VARS, ASSOC_VARS, EXPORTED_VARS, INTEGER_VARS, LOWERCASE_VARS, READONLY_VARS,
    UPPERCASE_VARS,
};

pub(in crate::builtins::setattr) fn print_exported<W>(
    env_vars: &crate::shell::var_table::VarTable,
    posix_mode: bool,
    filter_array: bool,
    filter_assoc: bool,
    underlay: &crate::shell::var_table::TempenvListingUnderlay,
    stdout: &mut W,
) -> io::Result<()>
where
    W: Write,
{
    let readonly = marked_vars(env_vars, READONLY_VARS);
    let arrays = marked_vars(env_vars, ARRAY_VARS);
    let assocs = marked_vars(env_vars, ASSOC_VARS);
    let integers = marked_vars(env_vars, INTEGER_VARS);
    let uppercase = marked_vars(env_vars, UPPERCASE_VARS);
    let lowercase = marked_vars(env_vars, LOWERCASE_VARS);
    let mut names: Vec<_> = marked_vars(env_vars, EXPORTED_VARS).into_iter().collect();
    names.sort();
    // rubash#1395: bare `export -a`/`-A` must filter by type (GNU lists
    // only exported indexed/assoc arrays, not all exported vars).
    let filter_by_type = filter_array || filter_assoc;
    names.retain(|name| {
        // rubash#1569: a name bound by the current command's own
        // tempenv frame is adjudicated by its pre-frame binding, not
        // by the tempvar's live marks.
        if let Some(under) = underlay.get(name) {
            let Some((_, attrs)) = under else {
                return false;
            };
            if !attrs.exported {
                return false;
            }
            if !filter_by_type {
                return true;
            }
            return (!filter_array || (attrs.array && !attrs.assoc))
                && (!filter_assoc || attrs.assoc);
        }
        if !filter_by_type {
            return true;
        }
        let is_array = arrays.contains(name);
        let is_assoc = assocs.contains(name);
        (!filter_array || (is_array && !is_assoc)) && (!filter_assoc || is_assoc)
    });

    for name in names {
        if name.starts_with("__RUBASH_") {
            continue;
        }
        // GNU variables.c:511-526 (initialize_shell_variables): environment
        // entries whose names are not valid identifiers (Windows inherits
        // names like `CommonProgramFiles(x86)`) are bound into the invisible
        // invalid_env table instead of shell_variables, so the export
        // listing never prints them. They still reach child processes
        // through the export environment (maybe_make_export_env,
        // variables.c:5064). Source-ing a snapshot line like
        // `declare -x CommonProgramFiles(x86)=...` is a bash syntax error,
        // which broke Hermes env snapshots (niubash issue #102).
        if !valid_identifier(&name) {
            continue;
        }
        // rubash#1569: render the pre-frame binding for a name the
        // current command's own tempenv frame bound (the retain above
        // already dropped the names with no exported pre-frame
        // binding, and the names the frame created).
        if let Some(Some((under_value, under_attrs))) = underlay.get(&name) {
            match under_value {
                Some(value) if under_attrs.array || under_attrs.assoc || is_array_value(value) => {
                    if value.is_empty() {
                        // Cell-less pre-frame binding (declared, never
                        // assigned): valueless in both modes, like the
                        // print_readonly underlay arm (audit B4-F12).
                        if posix_mode {
                            writeln!(
                                stdout,
                                "{}",
                                posix_valueless_line(
                                    "export",
                                    under_attrs.array,
                                    under_attrs.assoc,
                                    &name
                                )
                            )?;
                        } else {
                            let attrs = setattr_array_attrs_for(
                                under_attrs.readonly,
                                true,
                                under_attrs.integer,
                                under_attrs.uppercase,
                                under_attrs.lowercase,
                                under_attrs.assoc,
                            );
                            writeln!(stdout, "declare {attrs} {name}")?;
                        }
                        continue;
                    }
                    if posix_mode {
                        // GNU posix utility form carries the variable's
                        // own type flag (-A for associative, -a for
                        // indexed; audit B4-F12).
                        let flag = if under_attrs.assoc { "-A" } else { "-a" };
                        writeln!(
                            stdout,
                            "export {flag} {name}={}",
                            format_array_for_listing(env_vars, &name, under_attrs.assoc, value)
                        )?;
                    } else {
                        let attrs = setattr_array_attrs_for(
                            under_attrs.readonly,
                            true,
                            under_attrs.integer,
                            under_attrs.uppercase,
                            under_attrs.lowercase,
                            under_attrs.assoc,
                        );
                        writeln!(
                            stdout,
                            "declare {attrs} {name}={}",
                            format_array_for_listing(env_vars, &name, under_attrs.assoc, value)
                        )?;
                    }
                }
                Some(value) => {
                    if posix_mode {
                        writeln!(stdout, "export {name}=\"{}\"", quote_export_value(value))?;
                    } else {
                        let attrs = setattr_scalar_attrs_for(
                            under_attrs.readonly,
                            true,
                            under_attrs.integer,
                            under_attrs.uppercase,
                            under_attrs.lowercase,
                        );
                        writeln!(
                            stdout,
                            "declare {attrs} {}={}",
                            name,
                            quote_listing_value(value)
                        )?;
                    }
                }
                None => {
                    if posix_mode {
                        writeln!(
                            stdout,
                            "{}",
                            posix_valueless_line(
                                "export",
                                under_attrs.array,
                                under_attrs.assoc,
                                &name
                            )
                        )?;
                    } else {
                        let attrs = setattr_scalar_attrs_for(
                            under_attrs.readonly,
                            true,
                            under_attrs.integer,
                            under_attrs.uppercase,
                            under_attrs.lowercase,
                        );
                        writeln!(stdout, "declare {attrs} {name}")?;
                    }
                }
            }
            continue;
        }
        if let Some(value) = env_vars.get(&name) {
            let is_assoc = assocs.contains(&name);
            if arrays.contains(&name) || is_assoc || is_array_value(value) {
                // GNU variables.c print_var_list: a declared array/assoc
                // with NO cell (never assigned) is var_isset-false and
                // prints without a value in both modes (the mirror holds
                // "" for it, "()" for an explicitly emptied one) — the
                // same gate print_readonly applies (audit B4-F12).
                if value.is_empty() {
                    if posix_mode {
                        writeln!(
                            stdout,
                            "{}",
                            posix_valueless_line("export", arrays.contains(&name), is_assoc, &name)
                        )?;
                    } else {
                        let attrs = setattr_array_attrs(
                            &name,
                            readonly.contains(&name),
                            true,
                            &integers,
                            &uppercase,
                            &lowercase,
                            is_assoc,
                        );
                        writeln!(stdout, "declare {attrs} {name}")?;
                    }
                    continue;
                }
                // POSIX mode (bash posix-mode notes, item 52): the export
                // listing uses the posix utility format, arrays included
                // ("export -a name=([0]="x" ...)" against GNU 5.3), with
                // the variable's own type flag (-A for associative).
                if posix_mode {
                    let flag = if is_assoc { "-A" } else { "-a" };
                    writeln!(
                        stdout,
                        "export {flag} {name}={}",
                        format_array_for_listing(env_vars, &name, is_assoc, value)
                    )?;
                } else {
                    let attrs = setattr_array_attrs(
                        &name,
                        readonly.contains(&name),
                        true,
                        &integers,
                        &uppercase,
                        &lowercase,
                        is_assoc,
                    );
                    writeln!(
                        stdout,
                        "declare {attrs} {name}={}",
                        format_array_for_listing(env_vars, &name, is_assoc, value)
                    )?;
                }
            } else if posix_mode {
                writeln!(stdout, "export {name}=\"{}\"", quote_export_value(value))?;
            } else {
                let attrs = setattr_scalar_attrs(
                    &name,
                    readonly.contains(&name),
                    true,
                    &integers,
                    &uppercase,
                    &lowercase,
                );
                writeln!(
                    stdout,
                    "declare {attrs} {}={}",
                    name,
                    quote_listing_value(value)
                )?;
            }
        } else if posix_mode {
            writeln!(
                stdout,
                "{}",
                posix_valueless_line(
                    "export",
                    arrays.contains(&name),
                    assocs.contains(&name),
                    &name
                )
            )?;
        } else {
            let attrs = setattr_scalar_attrs(
                &name,
                readonly.contains(&name),
                true,
                &integers,
                &uppercase,
                &lowercase,
            );
            writeln!(stdout, "declare {attrs} {name}")?;
        }
    }

    Ok(())
}
