use super::*;

pub(super) enum IndirectListTarget {
    ArrayAt(String),
    ArrayStar(String),
    PositionalAt,
    PositionalStar,
}

/// `${!holder}` (named or positional) where the resolved target is `arr[@]`,
/// `arr[*]`, `@`, or `*`: the indirect expansion carries the referenced list's
/// word boundaries (subst.c param_expand indirect -> chk_atstar).
pub(super) fn indirect_list_target(
    indirect_target: &dyn Fn(&str) -> Option<String>,
    name: &str,
) -> Option<IndirectListTarget> {
    let target = indirect_target(name)?;
    if target == "@" {
        return Some(IndirectListTarget::PositionalAt);
    }
    if target == "*" {
        return Some(IndirectListTarget::PositionalStar);
    }
    if let Some(base) = target.strip_suffix("[@]") {
        if is_shell_name(base) {
            return Some(IndirectListTarget::ArrayAt(base.to_string()));
        }
    }
    if let Some(base) = target.strip_suffix("[*]") {
        if is_shell_name(base) {
            return Some(IndirectListTarget::ArrayStar(base.to_string()));
        }
    }
    None
}

/// An unbraced `$name` whose nameref cell is `arr[@]`/`arr[*]` expands to
/// the referenced array's elements (GNU find_variable_nameref — the
/// whole-word `recho "$ref"` case in nameref18.sub; the same word-list
/// expansion applies inside composite words).
pub(super) fn nameref_array_target(
    nameref_target: &dyn Fn(&str) -> Option<String>,
    name: &str,
) -> Option<(String, bool)> {
    let target = nameref_target(name)?;
    if let Some(base) = target.strip_suffix("[@]") {
        return Some((base.to_string(), false));
    }
    target
        .strip_suffix("[*]")
        .map(|base| (base.to_string(), true))
}

/// Word-list target of an `@`-slice span for the segment scanners below.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AtSliceTarget {
    /// `name[@]:off[:len]` — slice of array `name`'s elements.
    Array,
    /// `@:off[:len]` — slice of the positional parameters.
    Positional,
}

/// Validate an `${...}` inner body as an `@`-slice word-list source for the
/// raw-word segment scanners (`name[@]:off[:len]` or `@:off[:len]`, rubash#1011).
///
/// GNU anchor — subst.c:10119-10128 parameter_brace_expand calls chk_atstar
/// (subst.c:7635-7639) on every valid array reference BEFORE the operator
/// switch, so a quoted `[@]`/`@` marks quoted_dollar_at even with the `:`
/// substring operator present; subst.c:9050 parameter_brace_substring then
/// keeps the @-list word boundaries (VT_ARRAYVAR/VT_POSPARMS arms,
/// subst.c:9101-9136: array_subrange/string_list_pos_params). The slice
/// therefore splits the enclosing word exactly like the unsliced list, with
/// affixes on the first/last element word.
///
/// Admission is a whitelist (rubash#117 discipline): anything this declines
/// stays on the pre-existing path byte-for-byte. Declined: `[*]` slices
/// (GNU string_list_dollar_star joins those into one word, which the String
/// path already produces), `!`-indirect forms (different GNU arm,
/// subst.c:10017 parameter_brace_expand_indir/keys), operator-looking rests
/// (`:-`/`:=`/`:+`/`:?` belong to the operator paths, never the substring
/// path — parse_parameter_substring rejects them the same way), and spans
/// whose slice region contains `$(` or a backtick (offsets evaluated by the
/// `&self` segment resolver cannot execute command substitutions; those
/// stay on the `&mut` generic path).
pub(super) fn at_slice_segment_body(
    inner: &str,
    indirect_target: &dyn Fn(&str) -> Option<String>,
) -> Option<AtSliceTarget> {
    if let Some(after_bang) = inner.strip_prefix('!') {
        let (holder, rest) =
            crate::executor::expand_braced_ops::split_once_outside_subscript(after_bang, ':')?;
        if !at_slice_rest_admitted(rest) {
            return None;
        }
        return match indirect_list_target(indirect_target, holder)? {
            IndirectListTarget::PositionalAt => Some(AtSliceTarget::Positional),
            IndirectListTarget::ArrayAt(_) => Some(AtSliceTarget::Array),
            IndirectListTarget::ArrayStar(_) | IndirectListTarget::PositionalStar => None,
        };
    }
    if let Some(rest) = inner.strip_prefix("@:") {
        return at_slice_rest_admitted(rest).then_some(AtSliceTarget::Positional);
    }
    let (name, rest) = inner.split_once("[@]:")?;
    if !is_shell_name(name) {
        return None;
    }
    at_slice_rest_admitted(rest).then_some(AtSliceTarget::Array)
}

/// Validate an `${...}` inner body as a per-element-operator word-list
/// source for the segment scanners (`name[@]%pat`, `name[@]/pat/repl`,
/// `name[@]^^`, `@%pat`, `name[*]%pat`, `*%pat`, ...; rubash#1456,
/// star forms rubash#3581).
///
/// GNU anchor — subst.c:10119-10128 parameter_brace_expand calls
/// chk_atstar (subst.c:7635-7639) BEFORE the operator switch, so a quoted
/// `[@]`/`@` target keeps quoted_dollar_at and the operator is applied
/// per element (subst.c:9777 parameter_brace_expand's array loop), never
/// to the space-joined string the generic path produces. The same
/// chk_atstar call covers the `*` targets: GNU applies the operator per
/// element for `[*]`/` *` exactly as for `[@]`/`@` and joins the results
/// afterwards (oracle-verified: `a=(xx hyy); "${a[*]#h}"` is `xx yy`).
///
/// Admission is a whitelist (rubash#117 discipline), mirroring
/// `at_slice_segment_body`: the body must parse through one of the three
/// pure text operator parsers the whole-word helpers themselves use, and
/// its target must be exactly `@`, `*`, `name[@]` or `name[*]`. The `*`
/// forms were declined by #1456 on the grounds that GNU joins them into
/// one word and "the String path already does" the join — but that
/// rationale only holds for the VALUE: the scalar path's removal gate
/// hardcodes `empty_is_silent = true` (`expand_parameter_pattern_removal`),
/// so a quoted one-`""` `[*]`/` *` list stays silent where GNU diagnoses
/// (subst.c:10320 reads the QUOTED_NULL-marked joined word, 10133-10140).
/// The star forms therefore belong on this path too (rubash#3581).
/// Declined: `:-`-family operators (no per-element loop in GNU; the word
/// stays a single value on the braced-alternate path),
/// `${name[@]@Q}`-style transforms (different resolver), `!`-indirect
/// targets, and bodies containing `$(` or a backtick anywhere (the `&self`
/// segment resolver cannot execute command substitutions; those stay on
/// the generic path).
pub(super) fn at_modified_segment_body(
    inner: &str,
    indirect_target: &dyn Fn(&str) -> Option<String>,
) -> bool {
    if inner.contains("$(") || inner.contains('`') {
        return false;
    }
    let target_ok = |var_name: &str| {
        if let Some(holder) = var_name.strip_prefix('!') {
            return indirect_list_target(indirect_target, holder).is_some();
        }
        var_name == "@"
            || var_name == "*"
            || var_name
                .strip_suffix("[@]")
                .or_else(|| var_name.strip_suffix("[*]"))
                .is_some_and(is_shell_name)
    };
    if let Some((var_name, transform)) = parse_parameter_transform(inner) {
        let supported = matches!(
            transform,
            ParameterTransform::Quote
                | ParameterTransform::Escape
                | ParameterTransform::Prompt
                | ParameterTransform::Upper
                | ParameterTransform::UpperFirst
                | ParameterTransform::Lower
                | ParameterTransform::Attributes
                | ParameterTransform::KeyValueQuoted
                | ParameterTransform::KeyValueSplit
        );
        let transform_target_ok = var_name.strip_suffix("[@]").is_some_and(is_shell_name)
            || var_name
                .strip_prefix('!')
                .is_some_and(|holder| indirect_list_target(indirect_target, holder).is_some());
        if supported && transform_target_ok {
            return true;
        }
    }
    if let Some((var_name, _, _)) = parse_indirect_pattern_removal(inner) {
        return target_ok(var_name);
    }
    if let Some((var_name, _, _, _)) = parse_parameter_replacement(inner) {
        return target_ok(var_name);
    }
    if let Some((var_name, _, _)) = parse_parameter_case_mod(inner) {
        return target_ok(var_name);
    }
    false
}

/// Shared admission for the offset/length region after `@:`/`[@]:` — see
/// `at_slice_segment_body` for the rationale per clause.
pub(super) fn at_slice_rest_admitted(rest: &str) -> bool {
    if rest.is_empty() {
        return false;
    }
    if matches!(rest.as_bytes()[0], b'=' | b'+' | b'?' | b'-') {
        return false;
    }
    if rest.contains("$(") || rest.contains('`') {
        return false;
    }
    true
}
