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
///     had_quoted_null || (quoted_dollar_at == 0 && PARTIALLY_QUOTED)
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
///   List     — bare/slice/pattern/substitution/transform ops that expand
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
            // `${@:0}` / `${@: -1}` — subscript slice keeps the list.
            _ => AtOperator::List,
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

pub(in crate::executor) fn raw_word_is_quoted(raw: Option<&str>) -> bool {
    let Some(raw) = raw else {
        return false;
    };
    // Fast reject (rubash#437): the answer can only be true when the word
    // contains a quote byte or a `$`/backtick that could introduce a quoted
    // span. Loop bodies are dominated by plain `$i`/`$((...))`/`[` words
    // that hold none of those bytes, so a byte scan avoids collecting the
    // whole word into a `Vec<char>` on every expansion. Multi-byte UTF-8
    // bytes are all >= 0x80 and never equal an ASCII delimiter, so this is
    // exact for any input.
    // expw hotspot H6: the walk below ignores every char before the first
    // byte it reacts to (`'` `"` `$` backtick `\\`), so when that first
    // byte is a quote the walk's first decision is `true` — answer it
    // without collecting the word. Exact: all five are ASCII.
    match raw
        .bytes()
        .find(|b| matches!(b, b'\'' | b'"' | b'$' | b'`' | b'\\'))
    {
        None => return false,
        Some(b'\'' | b'"') => return true,
        Some(_) => {}
    }
    if !raw.bytes().any(|b| matches!(b, b'\'' | b'"' | b'$' | b'`')) {
        return false;
    }
    let chars = raw.chars().collect::<Vec<_>>();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\'' | '"' => return true,
            // A `$'...'` span is a QUOTED SEGMENT, not outer quoting of the
            // whole word: GNU sets W_QUOTED per quoted segment, and the
            // decoded bytes leave the lexer already data-protected (E010/
            // E011 quote carriers, ANSI_C_IFS_GUARD blanks, CTLESC'd glob
            // metachars — the add_quoted_string model of parse.y:5560-5575),
            // so the REST of the word keeps its unquoted split/glob
            // semantics (`$c$'\n'g` field-splits $c's result at IFS
            // whitespace, rubash#379). Skip the span like ${...}/$(...) —
            // only quotes OUTSIDE any span quote the word.
            '$' if chars.get(index + 1) == Some(&'\'') => {
                index = skip_raw_ansi_c_span(&chars, index + 2);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'"') => {
                return true;
            }
            '$' if chars.get(index + 1) == Some(&'{') => {
                // Quotes inside a braced parameter expansion (e.g. the
                // double quote in a default/alternate word) are word syntax,
                // not outer quoting: bash only treats the whole word as quoted
                // when the braced expansion itself is quoted. Skip the braced
                // body so an unquoted word still word-splits its result.
                index = skip_raw_braced_parameter(&chars, index + 2);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = skip_raw_command_substitution(&chars, index + 2);
                continue;
            }
            '`' => {
                index = skip_raw_backtick(&chars, index + 1);
                continue;
            }
            '\\' => index += 1,
            _ => {}
        }
        index += 1;
    }
    false
}

pub(in super::super) fn raw_has_quoted_empty_suffix(raw: &str) -> bool {
    raw.ends_with("''") || raw.ends_with("\"\"")
}

/// GNU expand_word_internal's `quoted_state != UNQUOTED` at the word's top
/// level: any `'...'`/`"..."` span, a `$'...'`/`$"..."` construct, or a
/// backslash escape makes the word PARTIALLY_QUOTED — which keeps one
/// empty field when the whole expansion is null (subst.c:12026-12048).
/// Quoting bytes inside `${...}`/`$(...)`/`` `...` `` belong to the inner
/// construct and do not count (`${v=''}` is an UNQUOTED word).
pub(in super::super) fn raw_word_is_partially_quoted(raw: Option<&str>) -> bool {
    let Some(raw) = raw else {
        return false;
    };
    // expw hotspot H6: same first-reactive-byte shortcut as
    // raw_word_is_quoted — a leading quote or backslash is the walk's
    // first verdict (`true`).
    match raw
        .bytes()
        .find(|b| matches!(b, b'\'' | b'"' | b'\\' | b'$' | b'`'))
    {
        None => return false,
        Some(b'\'' | b'"' | b'\\') => return true,
        Some(_) => {}
    }
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\'' | '"' | '\\' => return true,
            '$' if chars.get(index + 1) == Some(&'\'') => return true,
            '$' if chars.get(index + 1) == Some(&'"') => return true,
            '$' if chars.get(index + 1) == Some(&'{') => {
                index = skip_raw_braced_parameter(&chars, index + 2);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = skip_raw_command_substitution(&chars, index + 2);
                continue;
            }
            '`' => {
                index = skip_raw_backtick(&chars, index + 1);
                continue;
            }
            _ => {}
        }
        index += 1;
    }
    false
}

/// rubash#4755 rule (b): the mid-word backslash fallback for command
/// words. The #2919 lexer rule turns an unquoted `\` before a
/// path-segment byte (ASCII letter, digit, `.`, `_`) into a literal
/// DATA_BACKSLASH carrier, so the materialized command word keeps the
/// backslash (`b\uiltin`, `ec\ho`, `l\s`) and the literal lookup —
/// function, then builtin, then path/PATH — misses even though GNU
/// bash 5.3.20 dequotes the word before lookup and hits.
///
/// The fallback boundary is existence, not spelling (verdict
/// probe-4755-midword-verdict-2026-12-18): the literal form is looked
/// up first, in full, and only when it resolves NOWHERE does the GNU
/// dequoted form get its one lookup (by re-dispatching with the
/// dequoted word, which then takes the normal function -> builtin ->
/// PATH order). Every shape that runs today therefore keeps running:
/// a real `foo\bar` path, a `C:\...` program, a UNC share — and the
/// irreducible collision pair (`ec\ho` the path vs `ec\ho` the escaped
/// `echo`) is settled for the literal form whenever the path exists.
/// That literal-wins rule for the both-forms-resolve case is hereby
/// registered as a #2919 contract clause: it is an intentional,
/// owner-ruled deviation from GNU, not an accident. When NEITHER form
/// resolves, dispatch still runs with the dequoted word, so the 127
/// diagnostic names the dequoted (GNU) spelling. Quoted forms carry no
/// DATA_BACKSLASH carrier — the trigger below re-derives carrier
/// presence from the word's raw text with full quote tracking, so
/// `'b\uiltin'` and `"ec\ho"` never trigger. Argument words are never
/// rewritten: only the command word (and the word behind a
/// `command`/`builtin` prefix) passes through here.
fn is_data_backslash_segment_byte(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '.' || ch == '_'
}

/// Whether `raw` (a command word's raw text) carries at least one
/// unquoted DATA_BACKSLASH carrier: a `\` outside every quote span,
/// followed by a path-segment byte. Backslashes before shell-meaningful
/// bytes are GNU escapes, not carriers, and are skipped as pairs;
/// backslashes inside single or double quotes are literal data.
pub(in crate::executor) fn raw_has_unquoted_data_backslash(raw: &str) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut in_single = false;
    let mut in_double = false;
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            index += 1;
            continue;
        }
        if ch == '\\' {
            let next = chars.get(index + 1).copied();
            if in_double {
                // Inside double quotes only `$`/`` ` ``/`"`/`\` followers
                // make the backslash an escape; any other follower is
                // literal data — never a carrier.
                index += if matches!(next, Some('$' | '`' | '"' | '\\')) {
                    2
                } else {
                    1
                };
                continue;
            }
            match next {
                Some(next) if is_data_backslash_segment_byte(next) => return true,
                Some(_) => {
                    index += 2;
                    continue;
                }
                None => {
                    index += 1;
                    continue;
                }
            }
        }
        match ch {
            '\'' if !in_double => in_single = true,
            '"' if !in_single => in_double = !in_double,
            _ => {}
        }
        index += 1;
    }
    false
}

/// The GNU dequoted form of a materialized command word: every `\`
/// that stood before a path-segment byte (a DATA_BACKSLASH carrier,
/// materialized back to `\` by expand_command_words) is dropped, the
/// byte it quoted stays. Other backslashes are untouched.
pub(in crate::executor) fn dequote_data_backslashes(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    let mut chars = word.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\'
            && chars
                .peek()
                .is_some_and(|&next| is_data_backslash_segment_byte(next))
        {
            continue;
        }
        out.push(ch);
    }
    out
}

fn midword_backslash_fallback_with(
    word: &str,
    raw: Option<&str>,
    literal_resolves: impl Fn(&str) -> bool,
) -> Option<String> {
    if !word.contains('\\') {
        return None;
    }
    // The trigger is the DATA_BACKSLASH carrier. The expanded word has
    // already materialized carriers back to `\`, so carrier presence
    // is re-derived from the raw word text — except when the recorded
    // raw names a DIFFERENT word (nodes rebuilt by the `command` /
    // `builtin` prefixes keep the outer node's metadata) or carries no
    // backslash at all (a word produced by expansion): then the word
    // itself is the only text that can carry the trigger.
    let source = match raw {
        Some(raw) if raw == word || raw.contains('\\') => raw,
        _ => word,
    };
    if !raw_has_unquoted_data_backslash(source) {
        return None;
    }
    let dequoted = if raw.is_some_and(|r| r.contains('\'') || r.contains('"')) {
        dequote_data_backslashes_with_raw(word, source)
    } else {
        dequote_data_backslashes(word)
    };
    if dequoted == word {
        return None;
    }
    // Literal first, in full (#2919 contract, see the header comment):
    // any literal resolution — including a real path — wins outright
    // and the word is dispatched unchanged.
    if literal_resolves(word) {
        return None;
    }
    Some(dequoted)
}

/// Rule (b) for a plain command word: the literal lookup is the full
/// function -> builtin -> path/PATH chain.
pub(in crate::executor) fn midword_backslash_fallback_word(
    executor: &Executor,
    word: &str,
    raw: Option<&str>,
) -> Option<String> {
    midword_backslash_fallback_with(word, raw, |name| {
        executor.function_name_for_command_word(name).is_some()
            || crate::executor::builtin_names::is_shell_builtin_name(name)
            || crate::executor::path::find_user_command(name, &executor.shell_state.env_vars)
                .is_some()
    })
}

/// Rule (b) behind `command`: functions are suppressed there, so the
/// literal lookup is builtin -> path/PATH only.
pub(in crate::executor) fn midword_backslash_fallback_no_function_word(
    executor: &Executor,
    word: &str,
    raw: Option<&str>,
) -> Option<String> {
    midword_backslash_fallback_with(word, raw, |name| {
        crate::executor::builtin_names::is_shell_builtin_name(name)
            || crate::executor::path::find_user_command(name, &executor.shell_state.env_vars)
                .is_some()
    })
}

/// Rule (b) behind `builtin`: only a builtin-table resolution counts
/// as a literal hit there.
pub(in crate::executor) fn midword_backslash_fallback_builtin_word(
    _executor: &Executor,
    word: &str,
    raw: Option<&str>,
) -> Option<String> {
    midword_backslash_fallback_with(word, raw, |name| {
        crate::executor::builtin_names::is_shell_builtin_name(name)
    })
}

/// Like `dequote_data_backslashes`, but uses `raw` quote spans so only
/// unquoted `\` before a path-segment byte is dropped while quoted `\`
/// (e.g. `e\c'\ho'` -> `ec\ho`) is preserved literally (Refs #5211).
fn dequote_data_backslashes_with_raw(word: &str, raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut keep_flags: Vec<bool> = Vec::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else if ch == '\\' {
                keep_flags.push(true);
            }
            index += 1;
            continue;
        }
        if ch == '\\' {
            let next = chars.get(index + 1).copied();
            if in_double {
                if matches!(next, Some('$' | '`' | '"' | '\\')) {
                    if next == Some('\\') {
                        keep_flags.push(true);
                    }
                    index += 2;
                } else {
                    keep_flags.push(true);
                    index += 1;
                }
                continue;
            }
            match next {
                Some(next) if is_data_backslash_segment_byte(next) => {
                    keep_flags.push(false);
                    index += 2;
                }
                Some('\\') => {
                    keep_flags.push(true);
                    index += 2;
                }
                Some(_) => {
                    index += 2;
                }
                None => {
                    keep_flags.push(true);
                    index += 1;
                }
            }
            continue;
        }
        match ch {
            '\'' if !in_double => in_single = true,
            '"' if !in_single => in_double = !in_double,
            _ => {}
        }
        index += 1;
    }

    let mut out = String::with_capacity(word.len());
    let mut flag_iter = keep_flags.into_iter();
    let mut wchars = word.chars().peekable();
    while let Some(ch) = wchars.next() {
        if ch == '\\' {
            let keep = flag_iter.next().unwrap_or(true);
            if !keep
                && wchars
                    .peek()
                    .is_some_and(|&next| is_data_backslash_segment_byte(next))
            {
                continue;
            }
        }
        out.push(ch);
    }
    out
}
