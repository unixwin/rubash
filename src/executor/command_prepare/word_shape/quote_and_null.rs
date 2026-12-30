use super::super::*;

pub(in crate::executor) fn raw_word_is_fully_single_quoted(raw: Option<&str>) -> bool {
    let Some(raw) = raw else {
        return false;
    };
    // Quote-aware tiling: the raw word is fully single quoted only when
    // single-quoted spans cover every character. A naive starts/ends check
    // misread ''"$@"'' and ''$v'' (single spans around unquoted content) as
    // literal data, so the word reached argv unexpanded (quote4.sub).
    // Whitelist admission: tiling from position 0 needs the first byte to
    // be `'`, so skip the Vec<char> collect on every unquoted word (the
    // loop-body common case). A leading `'` runs the full tiler unchanged.
    if !raw.as_bytes().starts_with(b"'") {
        return false;
    }
    let chars: Vec<char> = raw.chars().collect();
    if chars.len() < 2 || chars[0] != '\'' {
        return false;
    }
    let mut in_single = false;
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\'' => {
                in_single = !in_single;
                index += 1;
            }
            // A backslash escape outside quotes is lexer-resolved literal
            // data (e.g. the '\'' splice inside eval bodies): it must not
            // demote the word to the expansion path, or the eval reparse
            // sees mangled text (bashdb_compat eval_reparse case).
            '\\' if !in_single => {
                if index + 1 >= chars.len() {
                    return false;
                }
                index += 2;
            }
            _ if in_single => {
                index += 1;
            }
            _ => return false,
        }
    }
    !in_single
}

/// Does the raw word contain a quoted-null contributor: an empty
/// `''`/`""`/`$''` span, or a quoted pure reference that expands empty?
/// GNU retains an all-empty expansion as one empty argument whenever the
/// word saw one: expand_word_internal's discard branch is
/// `had_quoted_null || (quoted_dollar_at == 0 && PARTIALLY_QUOTED)`
/// (subst.c:12026-12035; the ''/"" cases add CTLNUL and set
/// had_quoted_null at 11841-11847 / 11940-11944). Reaching this check
/// already means the word carried a positional-`@`-list source whose
/// expansion came back empty, so no @-recognition is needed here:
/// `''"${a[@]}"`, `""${@/*}"` and `"$x""${@#p}"` (x unset) all retain
/// `<>` — quote4.sub `n "$@"''` with no positional parameters is 1,
/// not 0.
pub(in crate::executor) fn raw_quoted_at_word_has_quoted_null(
    raw: &str,
    executor: &Executor,
) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    let mut saw_quoted_null = false;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            '\'' => {
                let start = index;
                index += 1;
                while index < chars.len() && chars[index] != '\'' {
                    index += 1;
                }
                if index < chars.len() && index == start + 1 {
                    saw_quoted_null = true;
                }
                index += 1;
            }
            '"' => {
                index += 1;
                let mut content = String::new();
                while index < chars.len() && chars[index] != '"' {
                    if chars[index] == '\\' && index + 1 < chars.len() {
                        content.push(chars[index + 1]);
                        index += 2;
                        continue;
                    }
                    content.push(chars[index]);
                    index += 1;
                }
                if index < chars.len() {
                    index += 1;
                    if content.is_empty() || quoted_pure_reference_expands_empty(&content, executor)
                    {
                        saw_quoted_null = true;
                    }
                }
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                // ANSI-C span: $'' is an empty quoted string; any other
                // $'...' has content.
                index += 2;
                let start = index;
                while index < chars.len() && chars[index] != '\'' {
                    index += 1;
                }
                if index == start {
                    saw_quoted_null = true;
                }
                index += 1;
            }
            '$' if chars.get(index + 1) == Some(&'{') => {
                // The braced body keeps its quotes: scan it verbatim so a
                // ${x+"$@"''} alternate still exposes its quoted-null spans.
                index += 2;
            }
            '`' => {
                index += 1;
                while index < chars.len() && chars[index] != '`' {
                    if chars[index] == '\\' {
                        index += 1;
                    }
                    index += 1;
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    saw_quoted_null
}

/// GNU subst.c:12026-12052 expand_word_internal tail for a word whose
/// expansion came back EMPTY: one empty field survives iff
///
/// ```text
/// had_quoted_null || (quoted_dollar_at == 0 && PARTIALLY_QUOTED)
/// ```
///
/// and the word is discarded for UNQUOTED, for quoted_dollar_at, and for
/// WHOLLY_QUOTED without a quoted null (both else arms drop the word).
///
/// quoted_dollar_at (raw-level): a double-quoted span containing a
/// positional/array @-list (`$@`, `${@}`, `${...[@]}`) — its pieces merge
/// into the list, and an empty list swallows them WITHOUT flagging a
/// quoted null: `"$xxx$@"` is 0 fields while `"$xxx""$@"` is 1.
///
/// had_quoted_null (raw-level): a word-level ''/""/$'' literal-empty
/// span, or — reaching this check means the whole word expanded to
/// nothing — a "..." span carrying an expansion but no @-list (it must
/// have produced empty output itself: "$(true)" in `"$(true)""$@"`).
/// Quoting inside a ${...} body or a substitution does not count: those
/// are operands of that expansion, not the word's own quoting
/// (`recho ${v= ''}` on empty output is ZERO fields — UNQUOTED).
pub(in crate::executor) fn raw_empty_word_keeps_field(raw: &str, executor: &Executor) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    let mut saw_quote = false;
    let mut quoted_dollar_at = false;
    let mut had_quoted_null = false;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            // Quotes inside a ${...} body or a command/arithmetic
            // substitution are operands of that expansion — not the word's
            // own quoting (quoted_state keys on word-level quote state):
            // `${v= ''}` is UNQUOTED, and GNU discards its empty result.
            '$' if chars.get(index + 1) == Some(&'{') => {
                let rest: String = chars[index + 2..].iter().collect();
                match matching_parameter_brace(&rest) {
                    Some(end) => {
                        index += 2 + rest[..end].chars().count() + 1;
                    }
                    None => index += 2,
                }
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = crate::lexer::skip_parenthesized_unit_corrected(&chars, index + 1)
                    .unwrap_or(chars.len());
            }
            '`' => {
                index += 1;
                while index < chars.len() && chars[index] != '`' {
                    if chars[index] == '\\' {
                        index += 1;
                    }
                    index += 1;
                }
                index += 1;
            }
            '\'' => {
                saw_quote = true;
                let start = index;
                index += 1;
                while index < chars.len() && chars[index] != '\'' {
                    index += 1;
                }
                if index == start + 1 {
                    had_quoted_null = true;
                }
                index += 1;
            }
            '"' => {
                saw_quote = true;
                index += 1;
                let start = index;
                while index < chars.len() && chars[index] != '"' {
                    if chars[index] == '\\' && index + 1 < chars.len() {
                        index += 2;
                        continue;
                    }
                    // A `${...}`/`$(...)` inside the span nests its own
                    // quoting (parse.y:3877 parse_matched_pair /
                    // parse_comsub): a `"` there does not close this span.
                    if chars[index] == '$' && chars.get(index + 1) == Some(&'{') {
                        let rest: String = chars[index + 2..].iter().collect();
                        match matching_parameter_brace(&rest) {
                            Some(end) => {
                                index += 2 + rest[..end].chars().count() + 1;
                                continue;
                            }
                            None => break,
                        }
                    }
                    if chars[index] == '$' && chars.get(index + 1) == Some(&'(') {
                        index = crate::lexer::skip_parenthesized_unit_corrected(&chars, index + 1)
                            .unwrap_or(chars.len());
                        continue;
                    }
                    index += 1;
                }
                let content: String = chars[start..index].iter().collect();
                index += 1;
                match quoted_span_at_list(&content, executor) {
                    // An @-list with ZERO elements: chk_atstar set
                    // quoted_dollar_at and the empty list swallowed the
                    // span's other empty pieces — no quoted null
                    // ("$xxx$@" is 0 fields).
                    Some(true) => quoted_dollar_at = true,
                    // An @-list with elements — all necessarily empty (the
                    // word expanded to nothing): each is a quoted null
                    // element, like "${arr[@]:+x}" on arr=('') — keep.
                    Some(false) => had_quoted_null = true,
                    // "" is a literal quoted null; a nonempty span at this
                    // gate expanded empty — a quoted null too
                    // (subst.c:11841-11847).
                    None => had_quoted_null = true,
                }
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                saw_quote = true;
                index += 2;
                let span_start = index;
                while index < chars.len() && chars[index] != '\'' {
                    index += 1;
                }
                if index == span_start {
                    had_quoted_null = true;
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    if had_quoted_null {
        return true;
    }
    if quoted_dollar_at {
        return false;
    }
    // PARTIALLY_QUOTED: the raw word has quoting but is not wholly quoted
    // (raw_word_is_quoted). At this point the expansion produced nothing,
    // so the quoted section produced an empty result and GNU keeps one
    // empty field (subst.c:12031).
    saw_quote && !raw_word_is_quoted(Some(raw))
}

/// Whether a double-quoted span's content carries an @-list at depth 0,
/// and whether that list is EMPTY:
///   Some(true)  — a `$@`, `${@...}`, or `${...[@]...}` whose expansion
///                 took the @-LIST path and produced zero elements
///                 (chk_atstar's quoted_dollar_at case, subst.c:7635-7639:
///                 the empty list swallows the span's pieces — `"$xxx$@"`
///                 and `"${@:+x}"` on an empty $@ are 0 fields).
///   Some(false) — the span produced a quoted-null scalar or a list of
///                 empty elements, keeping one empty field:
///                 `"${arr[@]:+x}"` on arr=(''), `"${arr2[@]:+x}"` with
///                 arr2 unset (the `+` set-check never expands a list),
///                 `"${@:-}"` (the alternate produces a scalar).
///   None        — no top-level @-list in the span.
/// A `$@` nested inside a `${...}` operand (`"${foo=$@}"`) is NOT at word
/// level — its list merges into the braced result, not the word's
/// pieces — so it does not count.
fn quoted_span_at_list(content: &str, executor: &Executor) -> Option<bool> {
    let chars: Vec<char> = content.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            '$' if chars.get(index + 1) == Some(&'@') => {
                return Some(executor.shell_state.positional_window().is_empty());
            }
            '$' if chars.get(index + 1) == Some(&'{') => {
                let rest: String = chars[index + 2..].iter().collect();
                let Some(end) = matching_parameter_brace(&rest) else {
                    index += 2;
                    continue;
                };
                let inner: String = rest[..end].chars().collect();
                if let Some(stripped) = inner.strip_prefix('@') {
                    let positional = executor.shell_state.positional_window();
                    return Some(match at_operator_kind(stripped) {
                        // `${@:-x}`-family: the operator yields a scalar
                        // word, not the positional list.
                        AtOperator::Scalar => false,
                        // subst.c:3745 pos_params can return no words
                        // even with nonempty positionals. At this empty
                        // result gate the slice already ran. Do not
                        // evaluate its offset or length a second time.
                        AtOperator::Slice => true,
                        // List ops and the `+` set-check both expand the
                        // @-list — empty positionals mean an empty list.
                        _ => positional.is_empty(),
                    });
                }
                let name_end = inner
                    .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
                    .unwrap_or(inner.len());
                if inner[name_end..].starts_with("[@]") {
                    let name = &inner[..name_end];
                    let elements = executor.array_subscript_range_values(name, 0, None);
                    return Some(match at_operator_kind(&inner[name_end + 3..]) {
                        // `${arr[@]:-x}`-family: scalar result.
                        AtOperator::Scalar => false,
                        // `+` only expands the list when the array is SET:
                        // unset -> scalar '' (quoted null, keep).
                        AtOperator::SetCheck => elements.is_some_and(|v| v.is_empty()),
                        // The list itself expands: unset OR zero-element
                        // arrays are empty lists (quoted_dollar_at).
                        AtOperator::Slice => true,
                        AtOperator::List => elements.is_none_or(|v| v.is_empty()),
                    });
                }
                index += 2 + inner.chars().count() + 1;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = crate::lexer::skip_parenthesized_unit_corrected(&chars, index + 1)
                    .unwrap_or(chars.len());
            }
            '`' => {
                index += 1;
                while index < chars.len() && chars[index] != '`' {
                    if chars[index] == '\\' {
                        index += 1;
                    }
                    index += 1;
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    None
}

/// The operator family following `@` or `[@]` inside `${...}`:
///   Slice    — the selected elements, independent of source length.
///   List     — bare/pattern/substitution/transform ops that expand
///              the @-list itself (`${@}`, `${@:0:2}`, `${@#p}`, `${@Q}`).
///   SetCheck — `+` (with or without `:`): GNU expands the parameter's
///              list for the set test, so chk_atstar still runs
///              (`"${@:+x}"` on an empty $@ is 0 fields).
///   Scalar   — `-`/`=`/`?` (with or without `:`): the operator produces
///              a scalar word — no @-list expansion, so an empty result
///              is a quoted null (`"${@:-}"` on an empty $@ is `argv[1] = <>`).
#[derive(Clone, Copy)]
enum AtOperator {
    List,
    Slice,
    SetCheck,
    Scalar,
}

fn at_operator_kind(rest: &str) -> AtOperator {
    let first = rest.chars().next();
    if first == Some(':') {
        let op = rest[1..].chars().next();
        return match op {
            Some('+') => AtOperator::SetCheck,
            Some('-' | '=' | '?') => AtOperator::Scalar,
            // `${@:0}` / `${@: -1}` — the selected list may be empty.
            _ => AtOperator::Slice,
        };
    }
    match first {
        Some('+') => AtOperator::SetCheck,
        Some('-' | '=' | '?') => AtOperator::Scalar,
        _ => AtOperator::List, // bare, slices handled above, transforms
    }
}

/// "$e" / "${e}" with a currently empty (or unset) value is a quoted null
/// for the retention rule above. Only pure name references qualify;
/// command/arithmetic substitutions stay out (they must not run twice).
fn quoted_pure_reference_expands_empty(content: &str, executor: &Executor) -> bool {
    let Some(name) = content
        .strip_prefix("${")
        .and_then(|rest| rest.strip_suffix('}'))
        .or_else(|| content.strip_prefix('$'))
    else {
        return false;
    };
    if !(is_shell_name(name)
        || name.chars().all(|ch| ch.is_ascii_digit()) && !name.is_empty()
        || matches!(name, "?" | "!" | "#" | "-" | "$"))
    {
        return false;
    }
    if name.chars().all(|ch| ch.is_ascii_digit()) {
        let position: usize = name.parse().unwrap_or(usize::MAX);
        if position == 0 {
            return executor.script_name_value().is_empty();
        }
        return executor
            .shell_state
            .positional_window()
            .get(position - 1)
            .is_none_or(|value| value.is_empty());
    }
    executor
        .dynamic_parameter_value(name)
        .or_else(|| executor.shell_variable_value(name))
        .or_else(|| executor.session_env_var_exact(name))
        .is_none_or(|value| value.is_empty())
}

/// A braced `[@]` list reference inside an alternate word, in the plain
/// form (`"${a[@]}"`) or an operator/slice form (`"${a[@]:0:2}"`,
/// `"${a[@]#p}"`, `${a[@]/x/y}`): every one of these expansions returns
/// a word list (one word per element). GNU parameter_brace_expand_rhs
/// routes the alternate through expand_string_for_rhs (subst.c:7993)
/// and a multi-word result (`l->next`, subst.c:8023-8027) sets
/// *qdollaratp, so the alternate keeps one field per element —
/// `${b[@]+"${b[@]:0:2}"}` with b=("" x) yields TWO fields, the first an
/// empty quoted field (rubash#315). The `-`/`+`/`=`/`?` operators on
/// `[@]` produce a single word and stay out of this class.
pub(in super::super) fn alternate_contains_braced_at_list_reference(alternate: &str) -> bool {
    let mut search_from = 0usize;
    while let Some(found) = alternate[search_from..].find("[@]") {
        let after = search_from + found + "[@]".len();
        if let Some('}' | ':' | '#' | '%' | '/' | '^' | ',') = alternate[after..].chars().next() {
            return true;
        }
        search_from += found + 1;
    }
    false
}

/// Field split an alternate expansion that carries QUOTED_NULL_MARKER
/// (empty quoted spans). The marker rides inside fields like ordinary
/// data; after the split the markers are stripped, and a field that
/// consisted only of quoted-null markers is kept as an empty argument
/// (subst.c list_string:3181-3186 QUOTED_NULL branch + remove_quoted_nulls).
pub(in crate::executor) fn field_split_values_with_quoted_nulls(
    value: &str,
    ifs: Option<&str>,
) -> Vec<String> {
    // rubash#4682: if IFS literally contains U+E002, glue-protect bare
    // QUOTED_NULL_MARKER carriers so the splitter treats them as field-internal
    // anchors rather than delimiters while leaving E400-escaped user U+E002
    // untouched.
    let glue_pair = format!(
        "{}{}",
        crate::executor::markers::IFS_GLUE,
        crate::executor::embedded_mutations::QUOTED_NULL_MARKER
    );
    let guarded = if ifs.is_some_and(|s| {
        s.chars()
            .any(|ch| ch == crate::executor::embedded_mutations::QUOTED_NULL_MARKER)
    }) {
        std::borrow::Cow::Owned(crate::executor::markers::restore_bare_sentinels(
            value,
            &[(
                crate::executor::embedded_mutations::QUOTED_NULL_MARKER,
                glue_pair.as_str(),
            )],
        ))
    } else {
        std::borrow::Cow::Borrowed(value)
    };
    field_split_values_with_ifs(&guarded, ifs)
        .into_iter()
        .map(|field| {
            // BARE carriers only: a typed `$'\uE002'` arrives E400-escaped
            // and is user data — the escaped member neither marks an empty
            // field nor strips here (rubash#840).
            let had_quoted_null = crate::executor::markers::contains_bare_sentinel(
                &field,
                crate::executor::embedded_mutations::QUOTED_NULL_MARKER,
            );
            let stripped = crate::executor::markers::restore_bare_sentinels(
                &field,
                &[(crate::executor::embedded_mutations::QUOTED_NULL_MARKER, "")],
            );
            match stripped.is_empty() {
                true if had_quoted_null => String::new(),
                _ => stripped,
            }
        })
        .collect()
}

mod quoting_and_backslash;
pub(in crate::executor) use quoting_and_backslash::{
    midword_backslash_fallback_builtin_word, midword_backslash_fallback_no_function_word,
    midword_backslash_fallback_word, raw_word_is_quoted,
};
pub(in super::super) use quoting_and_backslash::{
    raw_has_quoted_empty_suffix, raw_word_is_partially_quoted,
};
