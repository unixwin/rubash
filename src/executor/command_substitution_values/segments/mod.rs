mod body_and_expand;
pub(super) use body_and_expand::expand_quoted_positional_at_segments;
use body_and_expand::*;
pub(in crate::executor) use body_and_expand::{
    decode_protected_ifs_chars, protect_ifs_field_chars,
};

use super::*;

pub(super) fn decode_backtick_substitution_source(source: &str) -> String {
    decode_old_style_backtick_source(source)
        .replace(crate::executor::markers::DATA_BACKTICK, "`")
        .replace(crate::executor::markers::CTLESC, "")
        .replace(DATA_DOLLAR, "$")
        .replace(crate::executor::markers::PROTECTED_BACKSLASH, "\\")
}

#[derive(Default)]
pub(super) struct CommandSubstitutionStdio {
    pub(super) expanded_words: Vec<String>,
    pub(super) stdin_path: Option<PathBuf>,
    pub(super) stdout_redirect: Option<CommandSubstitutionRedirect>,
    pub(super) stderr_redirect: Option<CommandSubstitutionRedirect>,
    pub(super) had_redirect: bool,
}

pub(super) struct CommandSubstitutionRedirect {
    pub(super) path: PathBuf,
    pub(super) append: bool,
}

pub(super) fn open_command_substitution_redirect(
    redirect: &CommandSubstitutionRedirect,
) -> io::Result<File> {
    if redirect.append {
        return open_redirect_append(&redirect.path);
    }
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&redirect.path)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum QuotedPositionalAtSegment {
    /// Literal text. `quoted` marks text that came from inside a double-quoted
    /// span (GNU subst.c add_quoted_char): its IFS characters are quote-
    /// protected data, so they attach to the adjacent word and never field-
    /// split. Text collected between quoted spans is `quoted == false` and
    /// keeps the historic unquoted-literal split behavior.
    Literal { text: String, quoted: bool },
    /// A `'...'` or `$'...'` span (rubash#3192): the body is literal data
    /// with NO expansion stage — GNU subst.c:11880 hands the whole
    /// single-quoted body to add_quoted_string via
    /// string_extract_single_quoted, and subst.c:8766 ansicstr decodes a
    /// `$'...'` body into the same quoted-data status — so it carries
    /// the same IFS protection as a quoted `Literal` but must never reach
    /// the literal expansion pass (a `$` inside is data, not an
    /// expansion introducer). For `$'...'` the stored text is the
    /// ansicstr-decoded body; for `'...'` it is the verbatim body.
    VerbatimQuoted(String),
    /// A literal piece carved out of a quoted span that CONTAINS a
    /// word-list source (`"x$@"` -> piece `x`, `"$(t)$e$@"` -> piece
    /// `$(t)$e`). GNU's `"` arm expands the whole span in one inner
    /// expand_word_internal call (subst.c:11686-11713): when the inner
    /// expansion comes back NULL because the span's only producer was an
    /// empty $@-list, the span contributes quoted_dollar_at++, NOT
    /// had_quoted_null (subst.c:11744-11749) — `"$(true)$@"` vanishes
    /// where `"$(true)""$@"` keeps one empty field. The flag differs
    /// from `Literal{quoted}` precisely in the empty-expansion verdict.
    /// The stored text is cooked by the double-quote walker
    /// (remove_double_quoted_into_cursor), so a literal `''` inside the
    /// span survives as data (`"''$@"` -> `''a`) and `\` keeps the
    /// dquote escape rules.
    LiteralInAtSpan { text: String },
    /// `quoted` distinguishes a `"$@"`/`"${@}"` span from a bare unquoted
    /// `$@`/`${@}`: quoted elements' IFS characters are quote-protected data
    /// (GNU CTLESC, subst.c:12273+ word splitting skips them); unquoted
    /// elements field-split like any other unquoted expansion result.
    PositionalAt(bool),
    /// A `"${name[@]}"`/`${name[@]}` span: expands with the same affix rules
    /// as `"$@"`/`$@` — one word per element, affixes attach to the
    /// first/last word (GNU subst.c array_at word-list handling in
    /// expand_word_internal). `quoted` carries the same split rule as
    /// `PositionalAt`.
    ArrayAt(String, bool),
    /// An `@`-slice span — `"${name[@]:off[:len]}"`/`${name[@]:off[:len]}`
    /// or `"${@:off[:len]}"`/`${@:off[:len]}`: GNU subst.c:9050
    /// parameter_brace_substring (VT_ARRAYVAR/VT_POSPARMS arms,
    /// subst.c:9101-9136) keeps the @-list word boundaries
    /// (array_subrange/string_list_pos_params), so the slice fans out
    /// exactly like the unsliced list with affixes on the first/last
    /// element word. Carries the inner `${...}` body plus the `quoted`
    /// split rule; resolution reuses the standalone-slice helpers.
    ArrayAtSlice(String, bool),
    /// A `"${@:off[:len]}"`/`${@:off[:len]}` span: positional slice of the
    /// same GNU parameter_brace_substring arm. Same fan-out contract as
    /// `ArrayAtSlice`.
    PositionalAtSlice(String, bool),
    /// A `"${name[@]<op>}"`/`${<op>}` span with a per-element operator —
    /// pattern removal (`%`/`%%`/`#`/`##`), pattern replacement (`/`),
    /// or case modification (`^`/`,`): GNU subst.c:10119-10128
    /// parameter_brace_expand runs chk_atstar (subst.c:7635-7639) before
    /// the operator switch, so the @-list word boundaries survive the
    /// operator and each element is transformed separately
    /// (subst.c:9777 parameter_brace_expand's per-element operator loop);
    /// affixes attach to the first/last element word exactly like the
    /// unsliced list (rubash#1456). Carries the inner `${...}` body plus
    /// the `quoted` split rule; resolution reuses the whole-word
    /// per-element operator helpers.
    AtModified(String, bool),
    /// An embedded `"pre${name OP rhs}post"` alternate (`-`/`+` family)
    /// whose rhs carries a `$@`-class list source (GNU
    /// parameter_brace_expand_rhs, subst.c:7960-8070 ->
    /// expand_string_for_rhs subst.c:4462-4501): the rhs word list
    /// splices into the enclosing quoted word exactly like a `$@` list,
    /// affixes attaching to the first/last field. Carries the inner
    /// `${...}` body plus the `quoted` split rule.
    BracedAlternate(String, bool),
    /// A `"${name[*]}"`-class span reached through indirection (`${!name}`
    /// whose value is `arr[*]`, or a `$ref` nameref to `arr[*]`): GNU
    /// joins the elements with IFS[0] into one word (subst.c
    /// string_list_dollar_star), keeping the same affix rules.
    ArrayStar(String, bool),
    /// A `"$*"`/`"${*}"` span inside a quoted body: GNU subst.c:3040-3056
    /// string_list_pos_params dispatches a quoted `*` to
    /// string_list_dollar_star — the parameters join with IFS[0] (no
    /// separator for a null IFS) into ONE word, with the same affix
    /// attachment as the `ArrayStar` join. Only ever produced at a
    /// quoted site: an unquoted `$*` is the Posix interp-888 word-list
    /// dispatch and stays with the plain expansion paths (rubash#4273).
    PositionalStar,
}

enum IndirectListTarget {
    ArrayAt(String),
    ArrayStar(String),
    PositionalAt,
    PositionalStar,
}

/// `${!holder}` (named or positional) where the resolved target is `arr[@]`,
/// `arr[*]`, `@`, or `*`: the indirect expansion carries the referenced list's
/// word boundaries (subst.c param_expand indirect -> chk_atstar).
fn indirect_list_target(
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
fn nameref_array_target(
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
enum AtSliceTarget {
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
fn at_slice_segment_body(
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
fn at_modified_segment_body(inner: &str, indirect_target: &dyn Fn(&str) -> Option<String>) -> bool {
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
fn at_slice_rest_admitted(rest: &str) -> bool {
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

pub(super) fn quoted_positional_at_segments<S: BuildHasher>(
    raw: &str,
    env_vars: &std::collections::HashMap<String, String, S>,
    nameref_target: &dyn Fn(&str) -> Option<String>,
    indirect_target: &dyn Fn(&str) -> Option<String>,
) -> Option<Vec<QuotedPositionalAtSegment>> {
    // expw hotspot H6: every word-list source this scan recognizes —
    // `$@`, `${@}`, `${name[@]}`, `${!ind}`, an `@` slice, a nameref
    // `$name` — starts with `$`, and the scan returns None unless one was
    // seen. A `$`-free raw word (every quoted literal) is None without
    // building the char and byte-offset tables.
    if !raw.as_bytes().contains(&b'$') {
        return None;
    }
    let chars = raw.chars().collect::<Vec<_>>();
    // Map char indices to byte offsets so `${...}` bodies can be skipped with
    // the canonical `matching_parameter_brace` scanner (parameter_ops.rs),
    // which honors quotes, nested expansions, and bracket patterns.
    let char_to_byte: Vec<usize> = raw.char_indices().map(|(offset, _)| offset).collect();
    let mut segments = Vec::new();
    let mut literal_start = 0usize;
    let mut index = 0usize;
    let mut saw_positional_at = false;
    // Unquoted `(`/`)` depth: a compound-assignment body `name=( ... )`
    // (W_COMPASSIGN) and a `$(...)` command substitution both keep their
    // contents out of the OUTER word's segment structure — the compound
    // body expands its own elements via expand_compound_array_assignment
    // (arrayfunc.c:557) and the comsub body is a separate parse. Scanning
    // `$@`/`[@]` inside them as top-level segments would wrongly split the
    // enclosing word (`declare -al ar=(${ar[@]})` must stay one word).
    let mut paren_depth = 0usize;

    while index < chars.len() {
        if paren_depth > 0 {
            match chars[index] {
                '\\' => index += 2,
                '\'' => index = skip_single_quote(&chars, index + 1)?,
                '"' => index = skip_double_quote(&chars, index + 1)? + 1,
                '$' if chars.get(index + 1) == Some(&'\'') => {
                    index = skip_single_quote(&chars, index + 2)?
                }
                '$' if chars.get(index + 1) == Some(&'{') => {
                    let body_start = index + 2;
                    if let Some(&body_start_byte) = char_to_byte.get(body_start) {
                        if let Some(end_byte) = matching_parameter_brace(&raw[body_start_byte..]) {
                            let close_byte = body_start_byte + end_byte;
                            index = raw[..=close_byte].chars().count();
                            continue;
                        }
                    }
                    index = chars.len();
                }
                '(' => {
                    paren_depth += 1;
                    index += 1;
                }
                ')' => {
                    paren_depth -= 1;
                    index += 1;
                }
                _ => index += 1,
            }
            continue;
        }
        match chars[index] {
            '"' => {
                let end = skip_double_quote(&chars, index + 1)?;
                let body = &chars[index + 1..end];
                if body == "$@".chars().collect::<Vec<_>>().as_slice() {
                    push_quoted_positional_literal_segment(
                        &mut segments,
                        &chars[literal_start..index],
                        false,
                    )?;
                    segments.push(QuotedPositionalAtSegment::PositionalAt(true));
                    saw_positional_at = true;
                    index = end + 1;
                    literal_start = index;
                    continue;
                }
                // A quoted `"${name[@]}"` span is a word-list source just
                // like `"$@"`: affixes attach to the first/last element word.
                if body.first() == Some(&'$')
                    && body.get(1) == Some(&'{')
                    && body.len() > 6
                    && body[body.len() - 4..] == ['[', '@', ']', '}']
                {
                    let array_name: String = body[2..body.len() - 4].iter().collect();
                    if is_shell_name(&array_name) {
                        push_quoted_positional_literal_segment(
                            &mut segments,
                            &chars[literal_start..index],
                            false,
                        )?;
                        segments.push(QuotedPositionalAtSegment::ArrayAt(array_name, true));

                        saw_positional_at = true;
                        index = end + 1;
                        literal_start = index;
                        continue;
                    }
                }
                // A quoted span whose body embeds `$@`/`${@}` around other
                // text splits into literal/positional segments: affixes attach
                // to the first/last positional word (GNU subst.c expands the
                // quoted span into a word list whose boundary words carry the
                // surrounding quoted text; expand_word_internal 11723-11808).
                if let Some(body_segments) = quoted_body_positional_at_segments(
                    body,
                    env_vars,
                    nameref_target,
                    indirect_target,
                ) {
                    push_quoted_positional_literal_segment(
                        &mut segments,
                        &chars[literal_start..index],
                        false,
                    )?;
                    segments.extend(body_segments);
                    saw_positional_at = true;
                    index = end + 1;
                    literal_start = index;
                    continue;
                }
                // A plain quoted span with no word-list source still
                // carries a quoted-site verdict (rubash#2759): emit it
                // as a quoted literal segment so its expansion result is
                // IFS-protected at the junction. Declined spans stay in
                // the literal run, byte-for-byte the historic path.
                if push_quoted_span_segment(
                    &mut segments,
                    &chars[literal_start..index],
                    &chars[index + 1..end],
                ) {
                    index = end + 1;
                    literal_start = index;
                    continue;
                }
                index = end + 1;
                continue;
            }
            '\'' => {
                // A single-quoted span carries the same quoted-site
                // verdict as a double-quoted span (rubash#3192): emit it
                // as a verbatim quoted segment so its IFS characters are
                // protected at the junction. Declined spans stay in the
                // literal run, byte-for-byte the historic path.
                let after = skip_single_quote(&chars, index + 1)?;
                if push_verbatim_quoted_span_segment(
                    &mut segments,
                    &chars[literal_start..index],
                    &chars[index + 1..after - 1],
                    false,
                ) {
                    index = after;
                    literal_start = index;
                    continue;
                }
                index = after;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                // `$'...'` (ANSI-C quoting) is the same quoted-data
                // class with an ansicstr-decoded body (rubash#3192).
                let after = skip_single_quote(&chars, index + 2)?;
                if push_verbatim_quoted_span_segment(
                    &mut segments,
                    &chars[literal_start..index],
                    &chars[index + 2..after - 1],
                    true,
                ) {
                    index = after;
                    literal_start = index;
                    continue;
                }
                index = after;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'"')
                && (index == 0 || chars[index - 1] != '$') =>
            {
                // A `$"..."` locale string expands exactly like a plain
                // `"..."` span (the `$` only requests message-catalog
                // translation of the literal text), so it goes through
                // the same segment attempts as the `'"'` arm
                // (rubash#2759). `$$"..."` is the PID expansion followed
                // by a plain quoted span, so a `$` directly before this
                // one leaves the span to the plain-quote arm below.
                let end = skip_double_quote(&chars, index + 2)?;
                let body = &chars[index + 2..end];
                if body == "$@".chars().collect::<Vec<_>>().as_slice() {
                    push_quoted_positional_literal_segment(
                        &mut segments,
                        &chars[literal_start..index],
                        false,
                    )?;
                    segments.push(QuotedPositionalAtSegment::PositionalAt(true));
                    saw_positional_at = true;
                    index = end + 1;
                    literal_start = index;
                    continue;
                }
                if body.first() == Some(&'$')
                    && body.get(1) == Some(&'{')
                    && body.len() > 6
                    && body[body.len() - 4..] == ['[', '@', ']', '}']
                {
                    let array_name: String = body[2..body.len() - 4].iter().collect();
                    if is_shell_name(&array_name) {
                        push_quoted_positional_literal_segment(
                            &mut segments,
                            &chars[literal_start..index],
                            false,
                        )?;
                        segments.push(QuotedPositionalAtSegment::ArrayAt(array_name, true));
                        saw_positional_at = true;
                        index = end + 1;
                        literal_start = index;
                        continue;
                    }
                }
                if let Some(body_segments) = quoted_body_positional_at_segments(
                    body,
                    env_vars,
                    nameref_target,
                    indirect_target,
                ) {
                    push_quoted_positional_literal_segment(
                        &mut segments,
                        &chars[literal_start..index],
                        false,
                    )?;
                    segments.extend(body_segments);
                    saw_positional_at = true;
                    index = end + 1;
                    literal_start = index;
                    continue;
                }
                if push_quoted_span_segment(
                    &mut segments,
                    &chars[literal_start..index],
                    &chars[index + 2..end],
                ) {
                    index = end + 1;
                    literal_start = index;
                    continue;
                }
                index = end + 1;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'{') => {
                // Skip `${...}` bodies: a `"$@"` inside a parameter expansion
                // default/alternate word (e.g. `${undef-"$@"}`) is part of the
                // expansion, not a top-level quoted positional-at segment.
                // GNU parse.y extracts the braced body as one unit; the `}`
                // closes the expansion and any text after it is separate.
                // Unquoted `${@}` / `${name[@]}` is a word-list source just
                // like the quoted forms: GNU expands `[@]`/`$@` to one word
                // per element even unquoted (subst.c param_expand — the
                // W_DOLLARAT list survives field splitting), with affixes
                // attached to the first/last element word (array6.sub
                // `recho ${foo}$@` under IFS=).
                let body_start = index + 2;
                if let Some(&body_start_byte) = char_to_byte.get(body_start) {
                    if let Some(end_byte) = matching_parameter_brace(&raw[body_start_byte..]) {
                        let close_byte = body_start_byte + end_byte;
                        let body_end = index + 2 + raw[body_start_byte..close_byte].chars().count();
                        let inner = &chars[index + 2..body_end];
                        if inner == ['@'] {
                            push_quoted_positional_literal_segment(
                                &mut segments,
                                &chars[literal_start..index],
                                false,
                            )?;
                            segments.push(QuotedPositionalAtSegment::PositionalAt(false));

                            saw_positional_at = true;
                            index = raw[..=close_byte].chars().count();
                            literal_start = index;
                            continue;
                        }
                        if inner.first() == Some(&'!') {
                            // `${!holder}` (named or positional) where the
                            // target is `arr[@]`/`arr[*]`/`@` is a word-list
                            // source (subst.c param_expand indirect expansion).
                            // Plain `${!name[@]}` / `${!name[*]}` are array
                            // key-list expansions, not indirect holder lookups.
                            let ind_name: String = inner[1..].iter().collect();
                            let is_plain_key_list = ind_name
                                .strip_suffix("[@]")
                                .or_else(|| ind_name.strip_suffix("[*]"))
                                .is_some_and(is_shell_name);
                            if let Some(target) = (!is_plain_key_list)
                                .then(|| indirect_list_target(indirect_target, &ind_name))
                                .flatten()
                            {
                                let segment = match target {
                                    IndirectListTarget::ArrayAt(base) => {
                                        Some(QuotedPositionalAtSegment::ArrayAt(base, false))
                                    }
                                    IndirectListTarget::ArrayStar(base) => {
                                        Some(QuotedPositionalAtSegment::ArrayStar(base, false))
                                    }
                                    IndirectListTarget::PositionalAt => {
                                        Some(QuotedPositionalAtSegment::PositionalAt(false))
                                    }
                                    IndirectListTarget::PositionalStar => None,
                                };
                                if let Some(segment) = segment {
                                    push_quoted_positional_literal_segment(
                                        &mut segments,
                                        &chars[literal_start..index],
                                        false,
                                    )?;
                                    segments.push(segment);
                                    saw_positional_at = true;
                                    index = raw[..=close_byte].chars().count();
                                    literal_start = index;
                                    continue;
                                }
                            }
                        }
                        if inner.len() > 3 && inner[inner.len() - 3..] == ['[', '@', ']'] {
                            let array_name: String = inner[..inner.len() - 3].iter().collect();
                            if is_shell_name(&array_name) {
                                push_quoted_positional_literal_segment(
                                    &mut segments,
                                    &chars[literal_start..index],
                                    false,
                                )?;
                                segments
                                    .push(QuotedPositionalAtSegment::ArrayAt(array_name, false));
                                saw_positional_at = true;
                                index = raw[..=close_byte].chars().count();
                                literal_start = index;
                                continue;
                            }
                        }
                        // `@`-slice word-list source (rubash#1011): `inner`
                        // is already brace-aware delimited by
                        // matching_parameter_brace above, so the validator
                        // sees the true span. Unquoted slices field-split
                        // like the unsliced list (same `quoted == false`
                        // contract as `ArrayAt` above).
                        if let Some(target) = at_slice_segment_body(
                            &inner.iter().collect::<String>(),
                            indirect_target,
                        ) {
                            push_quoted_positional_literal_segment(
                                &mut segments,
                                &chars[literal_start..index],
                                false,
                            )?;
                            let inner_body: String = inner.iter().collect();
                            segments.push(match target {
                                AtSliceTarget::Array => {
                                    QuotedPositionalAtSegment::ArrayAtSlice(inner_body, false)
                                }
                                AtSliceTarget::Positional => {
                                    QuotedPositionalAtSegment::PositionalAtSlice(inner_body, false)
                                }
                            });
                            saw_positional_at = true;
                            index = raw[..=close_byte].chars().count();
                            literal_start = index;
                            continue;
                        }
                        // Per-element-operator word-list source
                        // (`pre${arr[@]%.txt}`, rubash#1456): same
                        // chk_atstar anchor as the slice gate above;
                        // unquoted results field-split like the unsliced
                        // list (`quoted == false` contract).
                        let inner_body: String = inner.iter().collect();
                        if at_modified_segment_body(&inner_body, indirect_target) {
                            push_quoted_positional_literal_segment(
                                &mut segments,
                                &chars[literal_start..index],
                                false,
                            )?;
                            segments.push(QuotedPositionalAtSegment::AtModified(inner_body, false));
                            saw_positional_at = true;
                            index = raw[..=close_byte].chars().count();
                            literal_start = index;
                            continue;
                        }
                        index = raw[..=close_byte].chars().count();
                        continue;
                    }
                }
                // Unterminated `${...}`: skip to end.
                index = chars.len();
                continue;
            }
            '$' if chars
                .get(index + 1)
                .is_some_and(|ch| is_shell_name_start(*ch)) =>
            {
                // Unbraced `$name` whose nameref cell is `arr[@]`/`arr[*]`
                // expands to the referenced array's element list
                // (find_variable_nameref; nameref18.sub `recho $ref`).
                let mut end = index + 1;
                while end < chars.len() && is_shell_name_char(chars[end]) {
                    end += 1;
                }
                let name: String = chars[index + 1..end].iter().collect();
                if let Some((base, star)) = nameref_array_target(nameref_target, &name) {
                    push_quoted_positional_literal_segment(
                        &mut segments,
                        &chars[literal_start..index],
                        false,
                    )?;
                    segments.push(if star {
                        QuotedPositionalAtSegment::ArrayStar(base, false)
                    } else {
                        QuotedPositionalAtSegment::ArrayAt(base, false)
                    });
                    saw_positional_at = true;
                    index = end;
                    literal_start = index;
                    continue;
                }
                index += 1;
            }
            '$' if chars.get(index + 1) == Some(&'@') => {
                // Bare unquoted `$@` inside a mixed word: same word-list
                // source as `"$@"`.
                push_quoted_positional_literal_segment(
                    &mut segments,
                    &chars[literal_start..index],
                    false,
                )?;
                segments.push(QuotedPositionalAtSegment::PositionalAt(false));

                saw_positional_at = true;
                index += 2;
                literal_start = index;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                // Command substitution body: its `$@`/`"` contents belong
                // to the inner parse, not this word's segments.
                paren_depth += 1;
                index += 2;
                continue;
            }
            '(' => {
                paren_depth += 1;
                index += 1;
                continue;
            }

            '\\' if index + 1 < chars.len() => {
                // An escaped character is quoted data (subst.c:11614, the
                // `\\` arm of expand_word_internal), so it is a verbatim
                // quoted segment and leaves `"$@"` a word list.
                push_quoted_positional_literal_segment(
                    &mut segments,
                    &chars[literal_start..index],
                    false,
                )?;
                index = push_escaped_char_segment(&mut segments, &chars, index);
                literal_start = index;
                continue;
            }
            '`' => {
                // Backtick body: a separate parse, like `$(...)` above.
                index = skip_backtick(&chars, index + 1)?;
                continue;
            }
            '\\' => {
                index += 2;
                continue;
            }
            _ => index += 1,
        }
    }

    if !saw_positional_at {
        return None;
    }

    push_quoted_positional_literal_segment(&mut segments, &chars[literal_start..], false)?;
    Some(segments)
}
