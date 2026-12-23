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
                '"' => index = skip_double_quote(&chars, index + 1)?,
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

/// Split the body of one double-quoted span around its unescaped `$@` /
/// `${@}` occurrences. Returns None when the body has no positional-at token
/// (the caller leaves the span as ordinary text) or when the body contains
/// anything this narrow path must not guess at: other `${...}` operator
/// forms, backticks, or backslash escapes.
fn quoted_body_positional_at_segments<S: BuildHasher>(
    body: &[char],
    env_vars: &std::collections::HashMap<String, String, S>,
    nameref_target: &dyn Fn(&str) -> Option<String>,
    indirect_target: &dyn Fn(&str) -> Option<String>,
) -> Option<Vec<QuotedPositionalAtSegment>> {
    // rubash#4273: a quoted `$*` is claimed as a PositionalStar segment
    // only under a null IFS — the one cell where the plain walk
    // diverges from GNU (it takes the unquoted interp-888 dispatch and
    // joins with spaces). Under a non-null or unset IFS the plain
    // expansion already joins with IFS[0] into the single quoted word,
    // so the `$*` stays in its literal piece and expands there.
    let ifs_is_null = env_vars.get("IFS").is_some_and(|ifs| ifs.is_empty());
    let mut segments = Vec::new();
    let mut piece_start = 0usize;
    let mut index = 0usize;
    let mut saw_positional_at = false;

    while index < body.len() {
        match body[index] {
            '`' => return None,
            // GNU parse.y skip_double_quoted: inside `"..."` a backslash
            // only escapes `$`, `"`, `\`, `` ` `` and newline — a `\$` must
            // not be read as an expansion start; before any other
            // character the backslash is literal data and the next byte is
            // scanned normally.
            '\\' => match body.get(index + 1) {
                Some('$' | '"' | '\\' | '`' | '\n') => index += 2,
                _ => index += 1,
            },
            '$' if body.get(index + 1) == Some(&'{') => {
                if ifs_is_null
                    && body.get(index + 2) == Some(&'*')
                    && body.get(index + 3) == Some(&'}')
                {
                    push_body_piece(&mut segments, &body[piece_start..index], true)?;
                    segments.push(QuotedPositionalAtSegment::PositionalStar);
                    saw_positional_at = true;
                    index += 4;
                    piece_start = index;
                } else if body.get(index + 2) == Some(&'@') && body.get(index + 3) == Some(&'}') {
                    push_body_piece(&mut segments, &body[piece_start..index], true)?;
                    segments.push(QuotedPositionalAtSegment::PositionalAt(true));
                    saw_positional_at = true;
                    index += 4;
                    piece_start = index;
                } else {
                    let close = body[index + 2..].iter().position(|ch| *ch == '}')?;
                    // `${name[@]}` word-list source inside a larger quoted
                    // body (GNU subst.c: the `[@]` subscript produces one
                    // word per element inside double quotes).
                    let token = &body[index + 2..index + 2 + close];
                    if token.first() == Some(&'!') {
                        let ind_name: String = token[1..].iter().collect();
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
                                    Some(QuotedPositionalAtSegment::ArrayAt(base, true))
                                }
                                IndirectListTarget::ArrayStar(base) => {
                                    Some(QuotedPositionalAtSegment::ArrayStar(base, true))
                                }
                                IndirectListTarget::PositionalAt => {
                                    Some(QuotedPositionalAtSegment::PositionalAt(true))
                                }
                                IndirectListTarget::PositionalStar if ifs_is_null => {
                                    Some(QuotedPositionalAtSegment::PositionalStar)
                                }
                                IndirectListTarget::PositionalStar => None,
                            };
                            if let Some(segment) = segment {
                                push_body_piece(&mut segments, &body[piece_start..index], true)?;
                                segments.push(segment);
                                saw_positional_at = true;
                                index += 2 + close + 1;
                                piece_start = index;
                                continue;
                            }
                        }
                    }
                    if token.len() > 3 && token[token.len() - 3..] == ['[', '@', ']'] {
                        let name: String = token[..token.len() - 3].iter().collect();
                        if is_shell_name(&name) {
                            push_body_piece(&mut segments, &body[piece_start..index], true)?;
                            segments.push(QuotedPositionalAtSegment::ArrayAt(name, true));

                            saw_positional_at = true;
                            index += 2 + close + 1;
                            piece_start = index;
                            continue;
                        }
                    }
                    // GNU subst.c:11730-11808 (expand_word_internal, the
                    // double-quote case): the whole quoted span is one
                    // recursively-expanded unit in which `$@`/`${@}` is the
                    // word-list split point and every other `${name...}`
                    // parameter is ordinary affix text around it — it stays
                    // part of the current literal piece and the segment
                    // expander expands it. Skip the unit brace-aware so a
                    // `$@` inside an operator word (`${a:-$@}`) belongs to
                    // that expansion, never to the top-level split
                    // (rubash#258 QRK_EMPTPPWRD: `"${v}$@${v}"` is 0 fields
                    // with no positional parameters and one word per
                    // parameter otherwise).
                    let rest: String = body[index + 2..].iter().collect();
                    {
                        let end_byte = super::parameter_ops::matching_parameter_brace(&rest)?;
                        // `@`-slice word-list source inside the quoted
                        // body (`"A|${a[@]:1:2}|B"`, rubash#1011): the
                        // brace-aware true inner keeps the @-list
                        // boundaries (subst.c:9050
                        // parameter_brace_substring), so affixes attach
                        // to the first/last element word. The naive `}`
                        // above may sit inside a nested expansion in the
                        // offset (`${a[@]:${i}}`), hence the re-scan —
                        // the shape gate below runs on the true span.
                        let true_inner = &rest[..end_byte];
                        if let Some(target) = at_slice_segment_body(true_inner, indirect_target) {
                            push_body_piece(&mut segments, &body[piece_start..index], true)?;
                            segments.push(match target {
                                AtSliceTarget::Array => QuotedPositionalAtSegment::ArrayAtSlice(
                                    true_inner.to_string(),
                                    true,
                                ),
                                AtSliceTarget::Positional => {
                                    QuotedPositionalAtSegment::PositionalAtSlice(
                                        true_inner.to_string(),
                                        true,
                                    )
                                }
                            });
                            saw_positional_at = true;
                            index += 2 + rest[..=end_byte].chars().count();
                            piece_start = index;
                            continue;
                        }
                        // Per-element-operator word-list source
                        // inside the quoted body
                        // (`"pre${arr[@]%.txt}"`, rubash#1456): same
                        // brace-aware true inner, same chk_atstar
                        // anchor as the slice gate above.
                        if at_modified_segment_body(true_inner, indirect_target) {
                            push_body_piece(&mut segments, &body[piece_start..index], true)?;
                            segments.push(QuotedPositionalAtSegment::AtModified(
                                true_inner.to_string(),
                                true,
                            ));
                            saw_positional_at = true;
                            index += 2 + rest[..=end_byte].chars().count();
                            piece_start = index;
                            continue;
                        }
                        // Embedded alternate rhs word-list source
                        // (`"pre${v- x:"$@" }post"`, rubash#3605):
                        // parameter_brace_expand_rhs splices the rhs
                        // fields into the enclosing quoted word.
                        let list_default =
                            super::command_prepare::embedded_braced_list_default_parts(true_inner)
                                .is_some_and(|(lhs, _, _, _)| {
                                    lhs == "@"
                                        || lhs.strip_suffix("[@]").is_some_and(is_shell_name)
                                        || lhs.strip_prefix('!').is_some_and(|holder| {
                                            matches!(
                                                indirect_list_target(indirect_target, holder),
                                                Some(
                                                    IndirectListTarget::ArrayAt(_)
                                                        | IndirectListTarget::PositionalAt
                                                )
                                            )
                                        })
                                });
                        if list_default
                            || super::command_prepare::embedded_braced_alternate_parts(true_inner)
                                .is_some()
                        {
                            push_body_piece(&mut segments, &body[piece_start..index], true)?;
                            segments.push(QuotedPositionalAtSegment::BracedAlternate(
                                true_inner.to_string(),
                                true,
                            ));
                            saw_positional_at = true;
                            index += 2 + rest[..=end_byte].chars().count();
                            piece_start = index;
                            continue;
                        }
                        index += 2 + rest[..=end_byte].chars().count();
                    }
                }
            }
            '$' if body.get(index + 1) == Some(&'(') => {
                // GNU subst.c: a `$@`/`${@}` inside `$(...)`/`$((...))`
                // belongs to the inner substitution's own expansion, not a
                // top-level positional word-list source — `"A=$(( $@ ))"`
                // expands the arith in place (array17.sub).
                index = crate::lexer::skip_parenthesized_unit_corrected(body, index + 1)
                    .unwrap_or(body.len());
            }
            '$' if body
                .get(index + 1)
                .is_some_and(|ch| is_shell_name_start(*ch)) =>
            {
                // `"$ref"` inside a larger quoted body: a nameref cell of
                // `arr[@]`/`arr[*]` is still a word-list source.
                let mut end = index + 1;
                while end < body.len() && is_shell_name_char(body[end]) {
                    end += 1;
                }
                let name: String = body[index + 1..end].iter().collect();
                if let Some((base, star)) = nameref_array_target(nameref_target, &name) {
                    push_body_piece(&mut segments, &body[piece_start..index], true)?;
                    segments.push(if star {
                        QuotedPositionalAtSegment::ArrayStar(base, true)
                    } else {
                        QuotedPositionalAtSegment::ArrayAt(base, true)
                    });
                    saw_positional_at = true;
                    index = end;
                    piece_start = index;
                    continue;
                }
                index += 1;
            }
            '$' if body.get(index + 1) == Some(&'@') => {
                push_body_piece(&mut segments, &body[piece_start..index], true)?;
                segments.push(QuotedPositionalAtSegment::PositionalAt(true));
                saw_positional_at = true;
                index += 2;
                piece_start = index;
            }
            // A quoted `$*` is a word-list-source sibling of `$@` for
            // segment purposes: it terminates the current literal piece
            // so the expander can splice the dollar_star join between
            // the affixes (rubash#4273).
            '$' if ifs_is_null && body.get(index + 1) == Some(&'*') => {
                push_body_piece(&mut segments, &body[piece_start..index], true)?;
                segments.push(QuotedPositionalAtSegment::PositionalStar);
                saw_positional_at = true;
                index += 2;
                piece_start = index;
            }
            _ => index += 1,
        }
    }

    if !saw_positional_at {
        return None;
    }
    push_body_piece(&mut segments, &body[piece_start..], true)?;
    Some(segments)
}

/// Emit a plain double-quoted span (no word-list source inside) as a
/// quoted literal segment, flushing the pending unquoted literal run
/// first — the segment-level carrier of the quoted-site verdict,
/// mirroring what push_body_piece does for pieces inside a quoted body
/// (rubash#2759). The segment expander IFS-protects a quoted literal's
/// whole expansion result; leaving the span inside the unquoted run
/// cooked it into unquoted text and the junction split landed inside
/// it. Returns false — leaving the span in the run, byte-for-byte the
/// historic path — when either piece carries backtick/backslash
/// content, which the literal pushers decline by design.
fn push_quoted_span_segment(
    segments: &mut Vec<QuotedPositionalAtSegment>,
    run: &[char],
    body: &[char],
) -> bool {
    let admissible = |piece: &[char]| !piece.iter().any(|ch| matches!(ch, '`' | '\\'));
    if !admissible(run) || !admissible(body) {
        return false;
    }
    if push_quoted_positional_literal_segment(segments, run, false).is_none() {
        return false;
    }
    if push_body_piece(segments, body, false).is_none() {
        return false;
    }
    true
}

/// Emit a `'...'` / `$'...'` span as a verbatim quoted segment,
/// flushing the pending unquoted literal run first — the
/// single-quote twin of push_quoted_span_segment (rubash#3192). The
/// body needs no admissibility decline of its own: unlike a
/// double-quoted body it never reaches an expansion pass, so `$`,
/// backtick and backslash inside it are inert data. The RUN keeps the
/// historic decline (the literal pushers refuse backtick/backslash
/// runs by design); on decline the span stays in the run,
/// byte-for-byte the historic path.
fn push_verbatim_quoted_span_segment(
    segments: &mut Vec<QuotedPositionalAtSegment>,
    run: &[char],
    body: &[char],
    ansi_c: bool,
) -> bool {
    if push_quoted_positional_literal_segment(segments, run, false).is_none() {
        return false;
    }
    let raw: String = body.iter().collect();
    let text = if ansi_c {
        crate::lexer::decode_ansi_c_quoted(&raw)
    } else {
        raw
    };
    segments.push(QuotedPositionalAtSegment::VerbatimQuoted(text));
    true
}

fn push_body_piece(
    segments: &mut Vec<QuotedPositionalAtSegment>,
    chars: &[char],
    in_at_span: bool,
) -> Option<()> {
    if chars.is_empty() {
        return Some(());
    }
    if chars.contains(&'`') {
        return None;
    }
    let raw = chars.iter().collect::<String>();
    if in_at_span {
        // The piece sits inside a `"..."` body, so cook it with the same
        // double-quote walker the lexer runs on that context
        // (remove_double_quoted_into_cursor): `\` escapes only before
        // `$"/`` ` ``\`/newline and stays literal otherwise, `'` travels
        // as DATA_SQUOTE, and `$(`/`${`/`$name` keep their expansion
        // spelling for the expander. remove_shell_quotes would wrongly
        // strip literal `''` pairs (`"''$@"` -> `''a`, not `a`).
        let mut text = String::with_capacity(raw.len());
        let (rest, segment_cut) =
            crate::lexer::remove_double_quoted_into_cursor(&mut text, &raw, false, false);
        if segment_cut || !rest.is_empty() {
            return None;
        }
        segments.push(QuotedPositionalAtSegment::LiteralInAtSpan { text });
    } else {
        segments.push(QuotedPositionalAtSegment::Literal {
            text: crate::lexer::remove_shell_quotes(&raw),
            quoted: true,
        });
    }
    Some(())
}

fn push_quoted_positional_literal_segment(
    segments: &mut Vec<QuotedPositionalAtSegment>,
    chars: &[char],
    quoted: bool,
) -> Option<()> {
    if chars.is_empty() {
        return Some(());
    }
    let raw = chars.iter().collect::<String>();
    if raw.contains(['`', '\\']) {
        return None;
    }
    segments.push(QuotedPositionalAtSegment::Literal {
        text: crate::lexer::remove_shell_quotes(&raw),
        quoted,
    });
    Some(())
}

/// Mark every IFS character in `text` with the `\x1c` protection carrier so
/// field splitting treats it as data — the `\x1c` carrier stands in for the
/// CTLESC protection GNU gives quoted expansion text (subst.c:12273+ word
/// splitting skips quoted separators). Existing `\x1c` pairs pass through.
pub(in crate::executor) fn protect_ifs_field_chars(text: &str, ifs: Option<&str>) -> String {
    let ifs = ifs.unwrap_or(" \t\n");
    if ifs.is_empty() || !text.contains(|ch| ifs.contains(ch)) {
        return text.to_string();
    }
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == crate::executor::markers::IFS_GLUE {
            output.push(ch);
            if let Some(next) = chars.next() {
                output.push(next);
            }
            continue;
        }
        if ifs.contains(ch) {
            output.push(crate::executor::markers::IFS_GLUE);
        }
        output.push(ch);
    }
    output
}

/// IFS protection plus glob protection for one piece of QUOTED data:
/// quoted text is literal for pathname expansion as well as for field
/// splitting, so when a sibling segment makes the assembled word
/// glob-active the quoted characters must carry the CTLESC mark too
/// (the list-form twin of the scalar quoted-site closes in
/// embedded_parameters.rs / embedded_mutations.rs; rubash#4452). The
/// IFS pass runs first, matching the scalar order.
fn protect_quoted_field_chars(text: &str, ifs: Option<&str>) -> String {
    crate::executor::markers::protect_glob_chars(&protect_ifs_field_chars(text, ifs))
}

/// Decode `\x1c` protection pairs back to their literal characters for the
/// no-splitting case (IFS explicitly empty).
pub(in crate::executor) fn decode_protected_ifs_chars(text: &str) -> String {
    if !text.contains(crate::executor::markers::IFS_GLUE) {
        return text.to_string();
    }
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == crate::executor::markers::IFS_GLUE {
            if let Some(next) = chars.next() {
                output.push(next);
            }
        } else {
            output.push(ch);
        }
    }
    output
}

pub(super) fn expand_quoted_positional_at_segments<F, R>(
    segments: &[QuotedPositionalAtSegment],
    ifs: Option<&str>,

    resolve_list: R,
    expand_literal: F,
) -> Vec<String>
where
    F: Fn(&str) -> String,
    R: Fn(&QuotedPositionalAtSegment) -> Vec<String>,
{
    // Each produced word carries a keep-empty flag: GNU drops empty fields
    // from unquoted expansion but keeps an empty word that a quoted part
    // contributed (had_quoted_null, subst.c:12026-12035).
    let mut words: Vec<(String, bool)> = Vec::new();
    let mut current = String::new();
    let mut current_present = false;
    let mut current_has_quoted = false;
    let mut saw_positional_at = false;
    let mut saw_non_empty_expansion = false;

    for (segment_index, segment) in segments.iter().enumerate() {
        match segment {
            QuotedPositionalAtSegment::VerbatimQuoted(text) => {
                // Verbatim quoted data (rubash#3192): no expansion pass —
                // the stored text IS the expansion result — but the same
                // IFS protection and quoted-null presence as a quoted
                // literal, so a trailing quoted space survives the
                // junction exactly as GNU's add_quoted_string data does.
                if !text.is_empty() {
                    saw_non_empty_expansion = true;
                }
                current_has_quoted = true;
                current.push_str(&protect_quoted_field_chars(text, ifs));
                current_present = true;
            }
            QuotedPositionalAtSegment::Literal { text, quoted } => {
                // GNU word splitting (subst.c:10649+ word_split) applies to
                // expansion-produced text only — literal characters in the
                // word are never split. Protecting the IFS characters of the
                // RAW literal before expansion keeps e.g. `+"$@"` literal
                // under IFS='+' while expansion-produced separators inside
                // the literal's own `$v` text still split (more-exp
                // `recho + "$@"` / `+"$@"` -> `+`).
                let expanded = if *quoted {
                    expand_literal(text)
                } else {
                    expand_literal(&protect_ifs_field_chars(text, ifs))
                };
                if !expanded.is_empty() {
                    saw_non_empty_expansion = true;
                }
                if *quoted {
                    // Quoted literal affixes are data: their IFS characters
                    // attach verbatim and never field-split (GNU: `"  $@  "`
                    // keeps its spaces on the first/last positional word).
                    current_has_quoted = true;
                    current.push_str(&protect_quoted_field_chars(&expanded, ifs));
                } else if segment_index > 0
                    && matches!(
                        segments.get(segment_index - 1),
                        Some(QuotedPositionalAtSegment::PositionalAt(_))
                            | Some(QuotedPositionalAtSegment::ArrayAt(..))
                            | Some(QuotedPositionalAtSegment::ArrayAtSlice(..))
                            | Some(QuotedPositionalAtSegment::PositionalAtSlice(..))
                            | Some(QuotedPositionalAtSegment::AtModified(..))
                            | Some(QuotedPositionalAtSegment::BracedAlternate(..))
                    )
                {
                    // Only an unquoted literal directly after $@ emulates the
                    // GNU unquoted-suffix rule where trailing IFS whitespace
                    // terminates the field instead of joining the next one
                    // (e.g. `"$@"$space`).
                    current.push_str(expanded.trim_end_matches([' ', '\t', '\n']));
                } else {
                    current.push_str(&expanded);
                }
                current_present = true;
            }
            QuotedPositionalAtSegment::LiteralInAtSpan { text } => {
                // The piece sits inside a span that also carries a
                // word-list source: GNU expands the whole span in one
                // inner pass (subst.c:11686-11713). A non-empty piece
                // affixes like any quoted literal (literal `''`/`\` data
                // survives via the double-quote cooked spelling); an
                // empty one is folded into the span's NULL-with-dollar_at
                // verdict (subst.c:11744-11749) and contributes nothing.
                let expanded = expand_literal(text);
                if !expanded.is_empty() {
                    saw_non_empty_expansion = true;
                    current_has_quoted = true;
                    current.push_str(&protect_quoted_field_chars(&expanded, ifs));
                    current_present = true;
                }
            }
            QuotedPositionalAtSegment::PositionalStar => {
                // GNU string_list_dollar_star: a quoted `$*` contributes
                // exactly ONE word — the parameters joined with IFS[0] —
                // never a word list. The word is quoted data: its IFS
                // characters are protected, and it survives empty (zero
                // parameters join to one empty word, unlike a bare
                // `"$@"`, which vanishes).
                saw_positional_at = true;
                let values = resolve_list(segment);
                let value = values.into_iter().next().unwrap_or_default();
                if !value.is_empty() {
                    saw_non_empty_expansion = true;
                }
                current_has_quoted = true;
                current.push_str(&protect_quoted_field_chars(&value, ifs));
                current_present = true;
            }
            QuotedPositionalAtSegment::PositionalAt(quoted)
            | QuotedPositionalAtSegment::ArrayAt(_, quoted)
            | QuotedPositionalAtSegment::ArrayAtSlice(_, quoted)
            | QuotedPositionalAtSegment::PositionalAtSlice(_, quoted)
            | QuotedPositionalAtSegment::AtModified(_, quoted)
            | QuotedPositionalAtSegment::BracedAlternate(_, quoted)
            | QuotedPositionalAtSegment::ArrayStar(_, quoted) => {
                saw_positional_at = true;
                let mut values = resolve_list(segment);

                if values.is_empty() {
                    continue;
                }
                saw_non_empty_expansion = true;
                current_has_quoted |= *quoted;
                if *quoted {
                    for value in &mut values {
                        *value = protect_quoted_field_chars(value, ifs);
                    }
                } else if !ifs.is_some_and(|ifs| ifs.is_empty()) {
                    // GNU string_list_dollar_at (subst.c:2957): an UNQUOTED
                    // $@/${arr[@]} does not splice one word per element —
                    // the elements join with the first IFS character (a
                    // space when IFS is unset) into the word's single
                    // expansion string, and word_split runs over the whole
                    // string, so junction empties count exactly like a
                    // scalar split (rubash#1714: a delimiter-only element
                    // contributes two empty fields, an empty element one).
                    // Splicing per element and splitting each produced
                    // word separately loses precisely those junction
                    // fields (`x${arr[@]}y`, `for x in ${arr[@]}`). A null
                    // IFS keeps the per-element splice below: no joining
                    // and no splitting happen there.
                    let separator = match ifs {
                        Some(ifs) => ifs
                            .chars()
                            .next()
                            .map(|ch| ch.to_string())
                            .unwrap_or_default(),
                        None => " ".to_string(),
                    };
                    current.push_str(&values.join(&separator));
                    current_present = true;
                    continue;
                }

                current.push_str(&values[0]);
                current_present = true;

                if values.len() > 1 {
                    let keep = current_has_quoted;
                    words.push((std::mem::take(&mut current), keep));
                    current_has_quoted = *quoted;
                    for value in &values[1..values.len() - 1] {
                        words.push((value.clone(), *quoted));
                    }
                    current.push_str(&values[values.len() - 1]);
                }
            }
        }
    }

    if current_present {
        // GNU expand_word_internal (subst.c:12026-12048): when the whole
        // expansion is empty the had_quoted_null check runs FIRST — "the
        // exception appears to be that quoted null strings result in null
        // arguments" — so a quoted segment that expanded empty ("$(true)",
        // `""`, `"$e"`) keeps ONE empty word even when quoted_dollar_at is
        // set (`"$(true)""$@"` is one arg, not zero). The quoted_dollar_at
        // discard (subst.c:12045-12046) only fires when nothing quoted
        // contributed a null: a bare `"$@"` still vanishes, but here that
        // means no quoted segment participated at all (a PositionalAt
        // segment's own `quoted` flag sets current_has_quoted only after a
        // non-empty resolve, so it cannot keep the word by itself).
        if saw_positional_at && !saw_non_empty_expansion && !current_has_quoted {
            return Vec::new();
        }
        words.push((current, current_has_quoted));
    }

    // GNU subst.c word splitting: the unquoted portions of each produced
    // word field-split on IFS; \x1c-marked (quoted-sourced) IFS characters
    // stay data. `$@$@` splits `def ghi` while `$@"$@"` keeps `ca b`
    // (exp9.sub).
    words
        .into_iter()
        .flat_map(|(word, keep_empty)| {
            if word.is_empty() {
                return if keep_empty { vec![word] } else { Vec::new() };
            }
            if ifs.is_some_and(|ifs| ifs.is_empty())
                && !crate::executor::markers::contains_split_on_spaces_sentinel(&word)
            {
                return vec![decode_protected_ifs_chars(&word)];
            }
            field_split_values_with_ifs(&word, ifs)
        })
        .collect()
}

fn skip_double_quote(chars: &[char], mut index: usize) -> Option<usize> {
    while index < chars.len() {
        match chars[index] {
            '"' => return Some(index),
            '\\' => index += 2,
            '$' if chars.get(index + 1) == Some(&'{') => {
                // GNU parse_matched_pair (parse.y:3877): a `${...}` inside
                // double quotes nests its own quoting — a `"` inside the
                // expansion word does not close the outer span
                // (`"${1-"$@"}"`).
                let sub: String = chars[index + 2..].iter().collect();
                {
                    let end_byte = matching_parameter_brace(&sub)?;
                    index += 2 + sub[..end_byte].chars().count() + 1;
                }
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                // `$(...)`/`$((...))` nests its own quoting as well: a `"`
                // inside the substitution body does not close the outer
                // span (parse.y parse_comsub).
                index = crate::lexer::skip_parenthesized_unit_corrected(chars, index + 1)
                    .unwrap_or(chars.len());
            }
            _ => index += 1,
        }
    }
    None
}

fn skip_single_quote(chars: &[char], mut index: usize) -> Option<usize> {
    while index < chars.len() {
        if chars[index] == '\'' {
            return Some(index + 1);
        }
        index += 1;
    }
    None
}
