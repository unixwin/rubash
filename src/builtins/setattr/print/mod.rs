mod exported;
mod format;
pub(in crate::builtins::setattr) use exported::print_exported;
use format::{
    format_array_for_listing, posix_valueless_line, setattr_array_attrs, setattr_array_attrs_for,
    setattr_scalar_attrs, setattr_scalar_attrs_for,
};

use std::io::{self, Write};

use super::marks::marked_vars;
use super::value::{is_array_value, quote_export_value, quote_listing_value, valid_identifier};
use super::{
    ARRAY_VARS, ASSOC_VARS, EXPORTED_VARS, INTEGER_VARS, LOWERCASE_VARS, READONLY_VARS,
    UPPERCASE_VARS,
};

pub(in crate::builtins::setattr) fn print_readonly<W>(
    env_vars: &crate::shell::var_table::VarTable,
    array_filter: bool,
    assoc_filter: bool,
    posix_mode: bool,
    underlay: &crate::shell::var_table::TempenvListingUnderlay,
    stdout: &mut W,
) -> io::Result<()>
where
    W: Write,
{
    let readonly = marked_vars(env_vars, READONLY_VARS);
    let exported = marked_vars(env_vars, EXPORTED_VARS);
    let arrays = marked_vars(env_vars, ARRAY_VARS);
    let assocs = marked_vars(env_vars, ASSOC_VARS);
    let integers = marked_vars(env_vars, INTEGER_VARS);
    let uppercase = marked_vars(env_vars, UPPERCASE_VARS);
    let lowercase = marked_vars(env_vars, LOWERCASE_VARS);
    let mut names: Vec<_> = readonly.into_iter().collect();
    names.sort();
    for name in names {
        // rubash#1569: a name bound by the current command's own
        // tempenv frame renders its pre-frame binding (or nothing, when
        // the frame created it / the pre-frame binding was not
        // readonly) — the tempvar itself is never listed.
        if let Some(under) = underlay.get(&name) {
            let Some((under_value, under_attrs)) = under else {
                continue;
            };
            if !under_attrs.readonly {
                continue;
            }
            let is_array = under_attrs.array
                || under_attrs.assoc
                || under_value.as_deref().is_some_and(is_array_value);
            let is_assoc = under_attrs.assoc;
            if array_filter && !is_array {
                continue;
            }
            if assoc_filter && !is_assoc {
                continue;
            }
            if !valid_identifier(&name) {
                continue;
            }
            match under_value {
                Some(value) if is_array => {
                    if value.is_empty() {
                        if posix_mode {
                            writeln!(
                                stdout,
                                "{}",
                                posix_valueless_line(
                                    "readonly",
                                    under_attrs.array,
                                    is_assoc,
                                    &name
                                )
                            )?;
                        } else {
                            let attrs = setattr_array_attrs_for(
                                true,
                                under_attrs.exported,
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
                        writeln!(
                            stdout,
                            "readonly {} {name}={}",
                            if is_assoc { "-A" } else { "-a" },
                            format_array_for_listing(env_vars, &name, is_assoc, value)
                        )?;
                        continue;
                    }
                    let attrs = setattr_array_attrs_for(
                        true,
                        under_attrs.exported,
                        under_attrs.integer,
                        under_attrs.uppercase,
                        under_attrs.lowercase,
                        under_attrs.assoc,
                    );
                    writeln!(
                        stdout,
                        "declare {attrs} {name}={}",
                        format_array_for_listing(env_vars, &name, is_assoc, value)
                    )?;
                }
                Some(value) => {
                    if posix_mode {
                        writeln!(stdout, "readonly {name}=\"{}\"", quote_export_value(value))?;
                        continue;
                    }
                    let attrs = setattr_scalar_attrs_for(
                        true,
                        under_attrs.exported,
                        under_attrs.integer,
                        under_attrs.uppercase,
                        under_attrs.lowercase,
                    );
                    writeln!(
                        stdout,
                        "declare {attrs} {name}={}",
                        quote_listing_value(value)
                    )?;
                }
                None => {
                    if posix_mode {
                        writeln!(
                            stdout,
                            "{}",
                            posix_valueless_line("readonly", is_array, is_assoc, &name)
                        )?;
                    } else {
                        let attrs = setattr_scalar_attrs_for(
                            true,
                            under_attrs.exported,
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
        // GNU setattr.def: 'readonly -a'/'readonly -A' without names list
        // only the readonly indexed/associative arrays, while 'readonly -p'
        // lists every readonly variable. The -a/-A attribute flags double as
        // listing filters.
        let is_assoc = assocs.contains(&name);
        let is_array = arrays.contains(&name)
            || is_assoc
            || env_vars
                .get(&name)
                .is_some_and(|value| is_array_value(value));
        if array_filter && !is_array {
            continue;
        }
        if assoc_filter && !is_assoc {
            continue;
        }
        // Same invalid_env rule as print_exported: an inherited entry whose
        // name is not a valid identifier never became a shell variable, so
        // the readonly listing must not resurrect it (niubash issue #102).
        if !valid_identifier(&name) {
            continue;
        }
        if let Some(value) = env_vars.get(&name) {
            if is_array {
                // GNU setattr.def: an empty readonly array (declared with a
                // size hint, never assigned elements) lists without the value
                // part -- "declare -ar c" in the default listing and
                // "readonly -a c" in posix mode (array.tests:62,101,103).
                if value.is_empty() {
                    if posix_mode {
                        writeln!(
                            stdout,
                            "{}",
                            posix_valueless_line(
                                "readonly",
                                arrays.contains(&name),
                                is_assoc,
                                &name
                            )
                        )?;
                    } else {
                        let attrs = setattr_array_attrs(
                            &name,
                            true,
                            exported.contains(&name),
                            &integers,
                            &uppercase,
                            &lowercase,
                            is_assoc,
                        );
                        writeln!(stdout, "declare {attrs} {name}")?;
                    }
                    continue;
                }
                // POSIX mode (bash posix-mode notes): readonly displays
                // "readonly -a name=value" for arrays instead of the
                // declare-format listing (array.tests readonly -a probe).
                if posix_mode {
                    writeln!(
                        stdout,
                        "readonly {} {name}={}",
                        if is_assoc { "-A" } else { "-a" },
                        format_array_for_listing(env_vars, &name, is_assoc, value)
                    )?;
                    continue;
                }
                let attrs = setattr_array_attrs(
                    &name,
                    true,
                    exported.contains(&name),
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
            } else {
                // POSIX mode (bash posix-mode notes, item 52): readonly
                // displays "readonly name=\"value\"" instead of the
                // declare-format listing.
                if posix_mode {
                    writeln!(stdout, "readonly {name}=\"{}\"", quote_export_value(value))?;
                    continue;
                }
                let attrs = setattr_scalar_attrs(
                    &name,
                    true,
                    exported.contains(&name),
                    &integers,
                    &uppercase,
                    &lowercase,
                );
                writeln!(
                    stdout,
                    "declare {attrs} {name}={}",
                    quote_listing_value(value)
                )?;
            }
        } else if posix_mode {
            writeln!(
                stdout,
                "{}",
                posix_valueless_line("readonly", is_array, is_assoc, &name)
            )?;
        } else {
            let attrs = setattr_scalar_attrs(
                &name,
                true,
                exported.contains(&name),
                &integers,
                &uppercase,
                &lowercase,
            );
            writeln!(stdout, "declare {attrs} {name}")?;
        }
    }
    Ok(())
}
