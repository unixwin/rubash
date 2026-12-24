use std::io::{self, Write};

use super::storage::{push_array_value, push_assoc_value, push_quoted_value};

#[derive(Clone, Copy)]
pub(crate) struct DeclarationAttrs {
    pub(crate) exported: bool,
    pub(crate) readonly: bool,
    pub(crate) array: bool,
    pub(crate) assoc: bool,
    pub(crate) integer: bool,
    pub(crate) uppercase: bool,
    pub(crate) lowercase: bool,
    pub(crate) capcase: bool,
    pub(crate) nameref: bool,
    pub(crate) trace: bool,
}

impl DeclarationAttrs {
    pub(super) fn new(attrs: &crate::shell::var_table::VarAttrs, capcase: bool) -> Self {
        DeclarationAttrs {
            exported: attrs.exported,
            readonly: attrs.readonly,
            array: attrs.array,
            assoc: attrs.assoc,
            integer: attrs.integer,
            uppercase: attrs.uppercase,
            lowercase: attrs.lowercase,
            capcase,
            nameref: attrs.nameref,
            trace: attrs.trace,
        }
    }

    pub(crate) fn has_scalar_attribute(self) -> bool {
        self.exported
            || self.readonly
            || self.integer
            || self.uppercase
            || self.lowercase
            || self.capcase
            || self.nameref
            || self.trace
    }
}

/// Write one declaration line, as ONE write: an ordered output log then
/// holds one chunk per variable instead of one per format fragment.
pub(crate) fn print_declaration<W>(
    name: &str,
    value: &str,
    attrs: DeclarationAttrs,
    nbuckets: usize,
    stdout: &mut W,
) -> io::Result<()>
where
    W: Write,
{
    let mut line = String::new();
    push_declaration(&mut line, name, value, attrs, nbuckets);
    stdout.write_all(line.as_bytes())
}

pub(super) fn push_declaration(
    out: &mut String,
    name: &str,
    value: &str,
    attrs: DeclarationAttrs,
    nbuckets: usize,
) {
    out.push_str("declare ");
    if attrs.assoc {
        out.push_str("-A");
        push_common_flags(out, attrs);
        out.push(' ');
        out.push_str(name);
        if !value.is_empty() {
            out.push('=');
            push_assoc_value(out, value, nbuckets);
        }
    } else if attrs.array
        || value
            .strip_prefix(crate::executor::markers::STORAGE_WORD_PREFIX_STR)
            .is_some_and(|rest| rest.starts_with('('))
    {
        out.push_str("-a");
        push_common_flags(out, attrs);
        out.push(' ');
        out.push_str(name);
        if !value.is_empty() {
            out.push('=');
            push_array_value(out, value);
        }
    } else {
        push_scalar_flags(out, attrs);
        out.push(' ');
        out.push_str(name);
        out.push('=');
        push_quoted_value(out, value);
    }
    out.push('\n');
}

/// The `name=value` form of the bare listing.
pub(super) fn push_plain_declaration(
    out: &mut String,
    name: &str,
    value: &str,
    attrs: DeclarationAttrs,
    nbuckets: usize,
) {
    out.push_str(name);
    out.push('=');
    if attrs.assoc {
        push_assoc_value(out, value, nbuckets);
    } else if attrs.array {
        push_array_value(out, value);
    } else {
        push_quoted_value(out, value);
    }
    out.push('\n');
}

/// A declaration without a value: `declare -i name`.
pub(super) fn push_unset_declaration(out: &mut String, name: &str, attrs: DeclarationAttrs) {
    out.push_str("declare ");
    push_scalar_flags(out, attrs);
    out.push(' ');
    out.push_str(name);
    out.push('\n');
}

fn push_scalar_flags(out: &mut String, attrs: DeclarationAttrs) {
    out.push('-');
    let bare = out.len();
    // GNU prints a declared-but-unassigned array as "declare -a name" and
    // an associative one as "declare -A name" (declare -p on a size-hint
    // declaration like "declare -a b[256]").
    if attrs.array {
        out.push('a');
    }
    if attrs.assoc {
        out.push('A');
    }
    push_common_flags(out, attrs);
    if out.len() == bare {
        out.push('-');
    }
}

fn push_common_flags(out: &mut String, attrs: DeclarationAttrs) {
    for (set, flag) in [
        (attrs.integer, 'i'),
        (attrs.nameref, 'n'),
        (attrs.readonly, 'r'),
        (attrs.trace, 't'),
        (attrs.exported, 'x'),
        (attrs.lowercase, 'l'),
        (attrs.uppercase, 'u'),
        (attrs.capcase, 'c'),
    ] {
        if set {
            out.push(flag);
        }
    }
}
