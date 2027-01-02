use std::io::{self, Write};

use super::attrs::DeclareOptions;

use super::names::valid_identifier;
use super::output::{
    push_declaration, push_plain_declaration, push_unset_declaration, DeclarationAttrs,
};
use super::DynamicDeclarationView;
use super::{CAPCASE_VARS, EXECUTION_FAILURE};
use crate::executor::markers::DATA_DOLLAR;
use crate::shell::var_table::{VarAttrs, VarTable};

// Listing-filter attribute bits for the GNU adjudication below.
const F_EXPORT: u16 = 1 << 0;
const F_READONLY: u16 = 1 << 1;
const F_ARRAY: u16 = 1 << 2;
const F_ASSOC: u16 = 1 << 3;
const F_INTEGER: u16 = 1 << 4;
const F_UPPERCASE: u16 = 1 << 5;
const F_LOWERCASE: u16 = 1 << 6;
const F_NAMEREF: u16 = 1 << 7;
const F_TRACE: u16 = 1 << 8;
const F_CAPCASE: u16 = 1 << 9;
/// Candidate source only: a declared-but-unset name is listed, but no
/// option requests it.
const F_DECLARED_UNSET: u16 = 1 << 10;
const F_ASSOC_FROM_LOCAL_NAMEREF: u16 = 1 << 11;

/// The filter bits one variable carries.
fn held_bits(attrs: &VarAttrs, capcase: bool) -> u16 {
    [
        (attrs.exported, F_EXPORT),
        (attrs.readonly, F_READONLY),
        (attrs.array, F_ARRAY),
        (attrs.assoc, F_ASSOC),
        (attrs.integer, F_INTEGER),
        (attrs.uppercase, F_UPPERCASE),
        (attrs.lowercase, F_LOWERCASE),
        (attrs.nameref, F_NAMEREF),
        (
            attrs.assoc && attrs.assoc_from_local_nameref,
            F_ASSOC_FROM_LOCAL_NAMEREF,
        ),
        (attrs.trace, F_TRACE),
        (attrs.declared_unset, F_DECLARED_UNSET),
        (capcase, F_CAPCASE),
    ]
    .into_iter()
    .fold(0, |held, (set, bit)| if set { held | bit } else { held })
}

/// One marker-string list (the attributes VarAttrs has no slot for), read
/// once per listing instead of once per name.
#[derive(Clone, Copy)]
struct MarkList<'a>(Option<&'a str>);

impl<'a> MarkList<'a> {
    fn of(variables: &'a VarTable, key: &str) -> Self {
        MarkList(variables.get(key).map(String::as_str))
    }

    fn names(self) -> impl Iterator<Item = &'a str> {
        self.0
            .into_iter()
            .flat_map(|list| list.split(DATA_DOLLAR))
            .filter(|name| !name.is_empty())
    }

    fn contains(self, name: &str) -> bool {
        self.names().any(|marked| marked == name)
    }
}

/// The requested-attribute mask of a no-operand listing from the
/// builtin's minus-form option set.
#[allow(clippy::too_many_arguments)]
fn listing_request_mask(
    export: bool,
    readonly: bool,
    array: bool,
    assoc: bool,
    integer: bool,
    uppercase: bool,
    lowercase: bool,
    nameref: bool,
    trace: bool,
    capcase: bool,
) -> u16 {
    (if export { F_EXPORT } else { 0 })
        | (if readonly { F_READONLY } else { 0 })
        | (if array { F_ARRAY } else { 0 })
        | (if assoc { F_ASSOC } else { 0 })
        | (if integer { F_INTEGER } else { 0 })
        | (if uppercase { F_UPPERCASE } else { 0 })
        | (if lowercase { F_LOWERCASE } else { 0 })
        | (if nameref { F_NAMEREF } else { 0 })
        | (if trace { F_TRACE } else { 0 })
        | (if capcase { F_CAPCASE } else { 0 })
}

/// GNU builtins/setattr.def set_or_show_attributes, the listing
/// branch declare_builtin reaches for no-operand forms: the array
/// attribute is a type GATE when requested (the assoc attribute is
/// the gate only when -a is absent — the C code is an `else if`),
/// the gate bit is removed from the attribute set unless it was the
/// only flag, and a variable is shown iff it passes the gate AND
/// carries at least one of the remaining attributes
/// (`(var->attributes & attribute) != 0`). With no flag requested
/// everything passes; with only the gate requested the gate alone
/// decides (rubash#2972 — the pre-fix code conjoined all filters,
/// and trace/capcase were not filters at all).
fn listing_filter_passes(requested: u16, held: u16) -> bool {
    if requested == 0 {
        return true;
    }
    let gate = if requested & F_ARRAY != 0 {
        F_ARRAY
    } else if requested & F_ASSOC != 0 {
        F_ASSOC
    } else {
        0
    };
    if gate != 0 && held & gate == 0 {
        return false;
    }
    let rest = if gate != 0 && requested != gate {
        requested & !gate
    } else {
        requested
    };
    held & rest != 0
}

#[allow(clippy::too_many_arguments)]
pub(super) fn print_declare_names<W>(
    _command_name: &str,
    names: &[&str],
    variables: &VarTable,
    options: DeclareOptions,
    plain: bool,
    listing_mode: bool,
    mut status: i32,
    dynamic_views: &[DynamicDeclarationView],
    underlay: &crate::shell::var_table::TempenvListingUnderlay,
    stdout: &mut W,
    diag: &mut crate::executor::builtin_diag::Diag<'_>,
    prolog: &crate::executor::builtin_diag::PrologParts,
) -> io::Result<i32>
where
    W: Write,
{
    // rubash#1569: the underlay applies to LISTINGS only. An explicit
    // `declare -p name` lookup goes through find_variable, which sees
    // the tempvar (variables.c:1980) — only the all-variables listing
    // (print_var_list over the real contexts) skips it.
    let empty_underlay = crate::shell::var_table::TempenvListingUnderlay::new();
    let underlay = if names.is_empty() {
        underlay
    } else {
        &empty_underlay
    };
    let capcase = MarkList::of(variables, CAPCASE_VARS);

    let names_to_print: Vec<&str> = if names.is_empty() {
        let mut requested = listing_request_mask(
            options.export,
            options.readonly,
            options.array,
            options.assoc,
            options.integer,
            options.uppercase,
            options.lowercase,
            options.nameref,
            options.trace,
            options.capcase,
        );
        // B13 retains 5.3.20 listing membership for explicit `declare -pn`.
        // Devel's setattr.def:337 filters out a cleared reference. Keep the
        // exception separate from the actual -n flag and all other filters.
        if options.print && requested == F_NAMEREF {
            requested |= F_ASSOC_FROM_LOCAL_NAMEREF;
        }
        let mut listed = listing_names(variables, requested, u16::MAX);
        // Dynamic variables whose values live outside the table (a live
        // PIPESTATUS array) have no cell to enumerate, but GNU's full
        // `declare -p` listing includes them once materialized
        // (rubash#1363). The executor passes their views in listing
        // mode only; merge the names that pass the attribute filters.
        // The array/integer filters adjudicate by the view's own
        // attribute class (rubash#2700: the dynamic registry's cells
        // carry those attributes in GNU but no mark-set entries here);
        // the remaining filters consult the mark sets exactly like the
        // table-driven listing.
        for view in dynamic_views {
            let view_name = view.name.as_str();
            // Same GNU adjudication as the table walk: the view's
            // own class supplies the array/integer bits (the dynamic
            // cells carry those attributes in GNU but no mark-set
            // entries here), the remaining attributes consult the
            // mark sets exactly like a table variable.
            let attrs = VarAttrs {
                array: view.array,
                integer: view.integer,
                assoc: false,
                ..variables.attr_of(view_name)
            };
            let held = held_bits(&attrs, capcase.contains(view_name));
            if listing_filter_passes(requested, held) {
                listed.push(view_name);
            }
        }
        // rubash#1569: adjudicate the listing against the pre-frame
        // bindings for names the current command's own tempenv frame
        // bound — frame-created names vanish; shadowed names pass or
        // fail the attribute filters by their UNDERLYING attributes
        // and render from the snapshot in the loop below. Names whose
        // underlying binding has no table cell (a declared-but-unset
        // variable) are added here when they pass.
        if !underlay.is_empty() {
            // The underlay snapshot adjudicates by the same GNU rule
            // (capcase has no VarAttrs slot and stays live, as in the
            // per-name attribute reads below).
            let passes_under = |name: &str, attrs: &VarAttrs| {
                listing_filter_passes(requested, held_bits(attrs, capcase.contains(name)))
            };
            listed.retain(|name| match underlay.get(*name) {
                None => true,
                Some(None) => false,
                Some(Some((_, attrs))) => passes_under(name, attrs),
            });
            for (name, under) in underlay.iter() {
                let Some((_, attrs)) = under else {
                    continue;
                };
                if passes_under(name, attrs) {
                    listed.push(name);
                }
            }
        }
        listed.sort_unstable();
        listed.dedup();
        listed
    } else {
        // GNU declare.def:389-406: the -p branch looks each operand up
        // verbatim — a valued operand is a name (`declare -p dv=6`
        // reports `dv=6: not found`), never a bind of its base.
        names.to_vec()
    };
    let invisible = if listing_mode {
        MarkList::of(variables, crate::executor::types::INVISIBLE_VARS)
    } else {
        MarkList(None)
    };
    // Consecutive lines leave as one chunk; see `emit_line` for the split.
    let mut pending = String::new();
    for name in names_to_print {
        // rubash#3408: a `not found` diagnostic is only RECORDED by
        // `diag.free` and rendered when the dispatcher flushes after
        // the call, while listings go straight to stdout — so on a
        // merged stream (`2>&1 | cat`) every listing overtook every
        // diagnostic, against GNU's per-name sequential emission
        // (builtins/setattr.def `set_or_show_attributes`: each
        // operand is printed or reported as it is walked). Flush the
        // pending diagnostics before this name's listing so the byte
        // stream keeps operand order — the same
        // flush-before-immediate-write rule `bare_diag_line`
        // (setattr.rs) follows. The prolog is built only when
        // something is pending (E4: a diagnostic-free call pays one
        // `is_empty` check per name).
        diag.flush_with(|| prolog.build(variables));
        // rubash#1569: for names the current command's own tempenv frame
        // bound, the attributes come from the pre-frame snapshot, not the
        // tempvar's live marks (capcase has no VarAttrs slot and stays
        // live — a case-converted underlying keeps its mark, which is
        // exactly the attribute the pre-frame binding carries).
        let under = underlay.get(name);
        let var_attrs = match under {
            Some(under) => under.as_ref().map(|(_, attrs)| *attrs).unwrap_or_default(),
            None => variables.attr_of(name),
        };
        let attrs = DeclarationAttrs::new(&var_attrs, capcase.contains(name));
        let start = pending.len();
        // A dynamic variable's cell is whatever the last bind stored; GNU's
        // declare -p reads the dynamic_value getter, so the CURRENT dynamic
        // value replaces any stored shadow bytes (GNU: `export RANDOM=42;
        // declare -p RANDOM` prints the next draw with -ix, rubash#541).
        if let Some(view) = dynamic_views.iter().find(|view| view.name == name) {
            pending.push_str(&view.text);
            pending.push('\n');
        } else if listing_mode && invisible.contains(name) {
            // GNU show_var_attributes (builtins/setattr.def): an
            // att_invisible cell renders NAME ONLY in an enumeration;
            // its value appears only through a named lookup. The
            // invisible cells here (BASH_ARGV0, COMP_WORDBREAKS) are
            // ordinary table entries, so the listing arm renders them
            // like a value-less declaration (rubash#2973).
            push_unset_declaration(&mut pending, name, attrs);
        } else if let Some(Some((under_value, _))) = under {
            // rubash#1569: render the pre-frame binding's stored text;
            // a binding that existed without env text (declared but
            // unset) renders as an unset declaration with the snapshot
            // attributes computed above.
            match under_value {
                Some(value) => {
                    push_valued_declaration(&mut pending, name, value, attrs, variables, plain)
                }
                None => push_unset_declaration(&mut pending, name, attrs),
            }
        } else if let Some(value) = variables.get(name) {
            push_valued_declaration(&mut pending, name, value, attrs, variables, plain);
        } else if attrs.has_scalar_attribute() || var_attrs.declared_unset {
            push_unset_declaration(&mut pending, name, attrs);
        } else if listing_mode {
            // An enumeration only walks names the candidate sources
            // computed; a name that resolves to no cell, no value and
            // no attribute here (a mark whose cell lives outside the
            // table and whose view was not supplied, e.g. an
            // unmaterialized PIPESTATUS) is simply not a listing
            // member — GNU's enumeration cannot name a cell that does
            // not exist, so it never errors for one (rubash#2973).
            // The not-found diagnostic below belongs to NAMED
            // lookups, where the user asked for the name explicitly.
            continue;
        } else {
            // Keep the byte stream in operand order around the diagnostic.
            write_pending(stdout, &mut pending)?;
            diag.free(format_args!("{name}: not found"));
            status = EXECUTION_FAILURE;
            continue;
        }
        emit_line(stdout, &mut pending, start)?;
    }
    write_pending(stdout, &mut pending)?;

    Ok(status)
}

/// Settle the line appended to `pending` at `start`. The stdout sink runs
/// its marker decode over a whole chunk, and only when the chunk holds a
/// U+E000 — so a line carrying one must travel alone, or the decode would
/// also rewrite the literal chars of its neighbours.
fn emit_line<W: Write>(stdout: &mut W, pending: &mut String, start: usize) -> io::Result<()> {
    // 0xee leads U+E000 in UTF-8; its absence settles nearly every line.
    let introducer = |ch: char| ch as u32 == crate::executor::markers::RAW_BYTE_MARKER_ESCAPE;
    if !pending.as_bytes()[start..].contains(&0xee) || !pending[start..].contains(introducer) {
        return Ok(());
    }
    if start > 0 {
        stdout.write_all(&pending.as_bytes()[..start])?;
    }
    stdout.write_all(&pending.as_bytes()[start..])?;
    pending.clear();
    Ok(())
}

fn write_pending<W: Write>(stdout: &mut W, pending: &mut String) -> io::Result<()> {
    if !pending.is_empty() {
        stdout.write_all(pending.as_bytes())?;
        pending.clear();
    }
    Ok(())
}

fn push_valued_declaration(
    out: &mut String,
    name: &str,
    value: &str,
    attrs: DeclarationAttrs,
    variables: &VarTable,
    plain: bool,
) {
    // Only an assoc render consumes the bucket count.
    let nbuckets = if attrs.assoc {
        crate::executor::assoc_nbuckets(variables, name)
    } else {
        0
    };
    if plain {
        push_plain_declaration(out, name, value, attrs, nbuckets);
    } else {
        push_declaration(out, name, value, attrs, nbuckets);
    }
}

/// `declare -p NAME...` for names whose binding the table alone answers.
/// False, with nothing written, when some name has no binding to render.
pub(crate) fn print_named_declarations<W: Write>(
    names: &[String],
    variables: &VarTable,
    stdout: &mut W,
) -> io::Result<bool> {
    let bound =
        |name: &String| variables.contains_key(name) || variables.attr_of(name).declared_unset;
    if !names.iter().all(bound) {
        return Ok(false);
    }
    let mut pending = String::new();
    for name in names {
        let start = pending.len();
        push_named_declaration(&mut pending, name, variables, false);
        emit_line(stdout, &mut pending, start)?;
    }
    write_pending(stdout, &mut pending)?;
    Ok(true)
}

/// Append the `declare -p NAME` line of a table variable, in transport
/// text, by the per-name rule of `print_declare_names`. False when the name
/// has no binding to render (the builtin reports it as not found).
fn push_named_declaration(out: &mut String, name: &str, variables: &VarTable, plain: bool) -> bool {
    let var_attrs = variables.attr_of(name);
    let capcase = MarkList::of(variables, CAPCASE_VARS).contains(name);
    let attrs = DeclarationAttrs::new(&var_attrs, capcase);
    if let Some(value) = variables.get(name) {
        push_valued_declaration(out, name, value, attrs, variables, plain);
    } else if attrs.has_scalar_attribute() || var_attrs.declared_unset {
        push_unset_declaration(out, name, attrs);
    } else {
        return false;
    }
    true
}

/// The declaration line for one name, rendered by the same printer
/// the builtin's per-name loop uses (`print_declaration` /
/// `print_unset_declaration` over the mirror value and the mark
/// sets). This is the single-name entry to that one rendering path:
/// the 1.5.0 state views (PLAN row 6) render variable snapshots
/// through here so an inspection snapshot and `declare -p NAME` can
/// never drift into two formatters. The tempenv underlay and dynamic
/// views are listing-time concerns of the builtin and deliberately
/// not modeled here — callers that need them consult those paths
/// first, exactly as the loop above does. Returns None when the name
/// has no binding the printer would render (the builtin reports it
/// as not found).
pub(crate) fn declaration_line(name: &str, variables: &VarTable, plain: bool) -> Option<String> {
    let mut text = String::new();
    if !push_named_declaration(&mut text, name, variables, plain) {
        return None;
    }
    // The snapshot declaration is a display artifact: it must read the
    // way `declare -p` prints the name, i.e. the transport text decoded
    // exactly once. The builtin path gets that decode from the stdout
    // sink; the snapshot has no sink, so decode here (rubash#3921:
    // the #3921 quoter fix re-spells display text as transport, and
    // without this decode the E400 introducer leaked into the
    // debugger transcript). Genuine raw bytes are rendered as
    // `$'\ooo'` ASCII by the quoters, so the decoded bytes are valid
    // UTF-8; lossy is the defensive fallback for any byte a quoter
    // left raw.
    let decoded = crate::executor::substitution_metadata::shell_text_to_raw_bytes(&text);
    let text = String::from_utf8_lossy(&decoded);
    Some(text.trim_end_matches('\n').to_string())
}

/// The unfiltered listing's name set, for the state views. Their callers
/// never supplied the case and nameref marks as candidate sources, so a
/// value-less name carrying only one of those stays out.
pub(crate) fn declaration_names_to_print(variables: &VarTable) -> Vec<String> {
    listing_names(variables, 0, !(F_UPPERCASE | F_LOWERCASE | F_NAMEREF))
        .into_iter()
        .map(str::to_string)
        .collect()
}

/// The sorted names a listing enumerates: every valued table name plus
/// every name holding one of the `sources` marks, filtered by `requested`.
///
/// A name declared without a value lives only in the attribute marks, yet
/// GNU's enumeration walks every variable cell, so every mark is a
/// candidate source (rubash#2972).
fn listing_names(variables: &VarTable, requested: u16, sources: u16) -> Vec<&str> {
    let capcase = MarkList::of(variables, CAPCASE_VARS);
    let listable = |name: &str| {
        !name.starts_with("__RUBASH_")
            // GNU variables.c:511-526 (initialize_shell_variables): environment
            // entries with invalid identifier names (Windows passes names like
            // `CommonProgramFiles(x86)`) are bound into the invisible
            // invalid_env table, not shell_variables — so export -p (which
            // iterates shell variables) never prints them. They are still
            // exported to children via maybe_make_export_env
            // (variables.c:5064-5117). The mark walks obey the same rule
            // (niubash issue #102).
            && valid_identifier(name)
            // rubash#2702 (owner decision D7): THIS_SH is not a GNU variable;
            // the engine injects it at startup for ${THIS_SH} self-invocation
            // (executor init), so the injected spelling (the running
            // executable's own path) stays out of the user namespace listing.
            // A caller-supplied value that survived init (the sh/bash-named
            // wrapper exception) is a genuine variable and lists — the exact
            // rule compgen's candidate walk applies (builtins/complete.rs,
            // rubash#1799). Named `declare -p THIS_SH` lookups and ${THIS_SH}
            // expansion are unaffected: only the listing hides it.
            && !(name == "THIS_SH"
                && variables.get(name).is_some_and(|value| {
                    *value == crate::builtins::complete::auto_this_sh_spelling()
                }))
    };
    let mut names: Vec<&str> = Vec::with_capacity(variables.len());
    for name in variables.keys() {
        if listable(name)
            && (requested == 0
                || listing_filter_passes(
                    requested,
                    held_bits(&variables.attr_of(name), capcase.contains(name)),
                ))
        {
            names.push(name);
        }
    }
    // No table-entry requirement: a marked name IS a live variable cell
    // (unset removes the marks with the cell). Names already listed above
    // fold in the dedup.
    let marked = variables
        .attr_entries()
        .map(|(name, attrs)| (name.as_str(), held_bits(attrs, capcase.contains(name))))
        .chain(
            capcase
                .names()
                .map(|name| (name, held_bits(&variables.attr_of(name), true))),
        );
    for (name, held) in marked {
        if held & sources != 0 && listing_filter_passes(requested, held) && listable(name) {
            names.push(name);
        }
    }
    names.sort_unstable();
    names.dedup();
    names
}
