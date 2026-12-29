use super::super::storage::{
    format_assoc_storage, format_indexed_array_storage, indexed_array_entries, parse_array_tokens,
    parse_assoc_words,
};
use super::super::{ARRAY_VARS, ASSOC_VARS, CAPCASE_VARS, LOWERCASE_VARS, UPPERCASE_VARS};
use crate::executor::markers::{DATA_DOLLAR, STORAGE_WORD_PREFIX};
use crate::executor::types::ARRAY_FIELD_SPLIT_MARKER;

/// GNU variables.c bind_variable_value: binding a value runs it
/// through the variable's OWN att_uppercase / att_lowercase /
/// att_capitalize. A declare operand therefore converts when the
/// case attribute was set by an earlier command (`declare -uA h`
/// then `declare h[k]=abc` stores ABC, rubash#1400); attributes set
/// by THIS command are applied by the attrs.rs pass after the bind,
/// so they are deliberately not consulted here.
/// Fast path for canonical base-10 signed 64-bit integer literals (no
/// leading zero that would be octal in bash, no `+`, no `-0`, no spaces).
pub(super) fn parse_plain_decimal_i64(s: &str) -> Option<i64> {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    if bytes == b"0" {
        return Some(0);
    }
    let digits = if bytes[0] == b'-' { &bytes[1..] } else { bytes };
    if digits.is_empty() || !(b'1'..=b'9').contains(&digits[0]) {
        return None;
    }
    if !digits[1..].iter().all(u8::is_ascii_digit) {
        return None;
    }
    s.parse::<i64>().ok()
}

/// Fast path for canonical base-10 non-negative array subscript literals
/// within `i64::MAX` (no leading zero octal, no whitespace).
pub(super) fn parse_plain_nonneg_decimal_usize(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    if bytes == b"0" {
        return Some(0);
    }
    if !(b'1'..=b'9').contains(&bytes[0]) || !bytes[1..].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let n = s.parse::<i64>().ok()?;
    usize::try_from(n).ok()
}

/// Borrowed-first variant of [`declare_case_convert`] that avoids allocating
/// when the variable carries no case-conversion attribute.
pub(super) fn declare_case_convert_cow<'a>(
    value: &'a str,
    variables: &crate::shell::var_table::VarTable,
    name: &str,
) -> std::borrow::Cow<'a, str> {
    if !declare_has_case_marks(variables, name) {
        return std::borrow::Cow::Borrowed(value);
    }
    std::borrow::Cow::Owned(declare_case_convert(value, variables, name))
}

pub(super) fn declare_case_convert(
    value: &str,
    variables: &crate::shell::var_table::VarTable,
    name: &str,
) -> String {
    if variables.is_marked(UPPERCASE_VARS, name) {
        crate::locale::simple_uppercase(value)
    } else if variables.is_marked(LOWERCASE_VARS, name) {
        crate::locale::simple_lowercase(value)
    } else if variables.is_marked(CAPCASE_VARS, name) {
        // GNU sh_modcase CASE_CAPITALIZE (lib/sh/casemod.c): first
        // character simple-uppercased, the rest simple-lowercased —
        // the same conversion variable_state::capitalize_value runs
        // on the executor paths (rubash#3790).
        let mut chars = value.chars();
        match chars.next() {
            Some(first) => {
                crate::locale::simple_case_upper(first).to_string()
                    + &crate::locale::simple_lowercase(chars.as_str())
            }
            None => value.to_string(),
        }
    } else {
        value.to_string()
    }
}

pub(super) fn declare_has_case_marks(
    variables: &crate::shell::var_table::VarTable,
    name: &str,
) -> bool {
    variables.is_marked(UPPERCASE_VARS, name)
        || variables.is_marked(LOWERCASE_VARS, name)
        || variables.is_marked(CAPCASE_VARS, name)
}

/// Whole-variable form of [`declare_case_convert`]: the chain's
/// result is a storage string for array/assoc targets, where only
/// element VALUES convert (assoc keys never fold, rubash#1398), and
/// a plain scalar for scalar targets.
pub(super) fn declare_case_convert_storage<'a>(
    value: std::borrow::Cow<'a, str>,
    compound_operand: bool,
    variables: &crate::shell::var_table::VarTable,
    name: &str,
) -> std::borrow::Cow<'a, str> {
    if !declare_has_case_marks(variables, name) {
        return value;
    }
    let raw = value.as_ref();
    if variables.is_marked(ASSOC_VARS, name) {
        let storage = raw.strip_prefix(STORAGE_WORD_PREFIX).unwrap_or(raw);
        if storage.starts_with('(') {
            let entries = parse_assoc_words(storage)
                .into_iter()
                .map(|(key, element)| (key, declare_case_convert(&element, variables, name)))
                .collect::<Vec<_>>();
            let rendered = format_assoc_storage(entries);
            return std::borrow::Cow::Owned(if raw.starts_with(STORAGE_WORD_PREFIX) {
                format!("{STORAGE_WORD_PREFIX}{rendered}")
            } else {
                rendered
            });
        }
        return std::borrow::Cow::Owned(declare_case_convert(raw, variables, name));
    }
    if compound_operand
        || variables.is_marked(ARRAY_VARS, name)
        || raw.starts_with(STORAGE_WORD_PREFIX)
    {
        let entries = indexed_array_entries(raw);
        if !entries.is_empty() || raw.starts_with('(') {
            let converted = entries
                .into_iter()
                .map(|(index, element)| (index, declare_case_convert(&element, variables, name)))
                .collect::<std::collections::BTreeMap<_, _>>();
            return std::borrow::Cow::Owned(format_indexed_array_storage(converted));
        }
    }
    std::borrow::Cow::Owned(declare_case_convert(raw, variables, name))
}

/// GNU variables.c:3320 bind_variable -> assign_array_element: a scalar RHS
/// assigned to an existing array/assoc binds subscript 0 (assoc key "0")
/// instead of replacing the variable (array19.sub: `declare -l foo="$value"`
/// on foo=(one two three) yields [0]="abcde" [1]="two" [2]="three"; on an
/// assoc, `declare A=scalar` stores ["0"]="scalar" keeping existing keys).
/// Returns None when VAR_NAME is not an existing array/assoc.
pub(super) fn scalar_assign_to_array(
    var_name: &str,
    scalar: &str,
    variables: &crate::shell::var_table::VarTable,
) -> Option<String> {
    let current = variables.get(var_name)?;
    if variables.is_marked(ASSOC_VARS, var_name) {
        let mut entries = parse_assoc_words(current);
        match entries.iter_mut().find(|(key, _)| key == "0") {
            Some((_, existing)) => *existing = scalar.to_string(),
            None => entries.insert(0, ("0".to_string(), scalar.to_string())),
        }
        Some(format_assoc_storage(entries))
    } else if variables.is_marked(ARRAY_VARS, var_name) || current.starts_with(STORAGE_WORD_PREFIX)
    {
        let mut entries = indexed_array_entries(current);
        entries.insert(0, scalar.to_string());
        Some(format_indexed_array_storage(entries))
    } else {
        None
    }
}

/// Return the first bare (non `[key]=value`) element of an associative array
/// compound assignment value, or `None` if every element uses a subscript.
pub(super) fn assoc_bare_element(value: &str) -> Option<String> {
    let inner = value.strip_prefix('(').and_then(|v| v.strip_suffix(')'))?;
    // DECLARE-path mode decision (GNU declare.def routes the compound
    // operand with W_ASSIGNMENT words, unlike the plain-assignment path in
    // executor/assignment_helpers.rs): a first word that is a COMPLETE
    // [key]=value token selects the strict form where a bare word is
    // rejected (assoc-kv3 probe D3: declare -A a=([k]=v a b) reports 'a');
    // any other first word ([x] -- no '=' -- or a=b) puts the whole list
    // into alternating literal key/value pairs (probe D1: declare -A
    // a=([x] one [y] two) stores keys "[x]"/"[y]"; D2: a=(a=b c=d) stores
    // [a=b]="c=d").
    let tokens: Vec<String> = parse_array_tokens(inner);
    let strict_mode = tokens
        .first()
        .map(|token| {
            token.starts_with('[')
                && token.contains('=')
                && token
                    .trim_end_matches(']')
                    .rfind(']')
                    .is_some_and(|i| token.find('=').is_some_and(|e| i < e))
        })
        .unwrap_or(false);
    if !strict_mode {
        return None;
    }
    for token in &tokens {
        let subscript_end = token.trim_end_matches(']').rfind(']');
        let eq = token.find('=');
        let is_subscript = token.starts_with('[')
            && token.contains('=')
            && subscript_end.is_some_and(|i| eq.is_some_and(|e| i < e));
        if !is_subscript {
            return Some(token.clone());
        }
    }
    None
}

/// Recover the `name[subscript]` word GNU's err_badarraysub prints
/// (error.c:440-443: the lhs string assign_array_element received — the
/// operand AS WRITTEN, before the executor's subscript pass replaced the
/// subscript with its value). `operand` is the rewritten operand the
/// builtin is failing on; `written_hints` maps its `name[subscript]`
/// prefix to the written operand (see WrittenOperandHints). Without a
/// hint — the direct builtin entry, where no rewrite ran — the operand
/// itself is the written form. Either way the reported word is the
/// operand's `name[...]` prefix: the append `+` and the `=value` tail
/// are not part of it (`a[abc]+=x` reports `a[abc]`).
pub(super) fn written_element_word(
    operand: &str,
    written_hints: &mut super::super::WrittenOperandHints,
) -> String {
    let key = super::super::element_word_prefix(operand).unwrap_or_else(|| operand.to_string());
    let written = written_hints
        .get_mut(&key)
        .and_then(|queue| queue.pop_front());
    let text = written.as_deref().unwrap_or(operand);
    super::super::element_word_prefix(text).unwrap_or_else(|| {
        // Defensive fallback for a malformed span: strip the `=value`
        // tail and an append `+`.
        let head = text.split('=').next().unwrap_or(text);
        head.strip_suffix('+').unwrap_or(head).to_string()
    })
}

pub(super) fn declare_indexed_element(name: &str) -> Option<(&str, &str)> {
    let (base, subscript) = name.split_once('[')?;
    let subscript = subscript.strip_suffix(']')?;
    if base.is_empty() || subscript.contains('[') {
        return None;
    }
    Some((base, subscript))
}

/// GNU arrayfunc.c:557 expand_compound_array_assignment: when declare receives
/// a parenthesized value like `(${d[@]})`, it re-parses and expands the inner
/// words. This function handles the common case of `${var[@]}` / `${var[*]}`
/// in compound array assignment values (array.tests:115).
pub(super) fn expand_compound_array_value(
    value: &str,
    variables: &crate::shell::var_table::VarTable,
) -> String {
    let inner = value
        .strip_prefix('(')
        .and_then(|v| v.strip_suffix(')'))
        .unwrap_or(value);

    let mut result = String::from("(");
    let mut remaining = inner;

    while let Some(dollar_pos) = remaining.find("${") {
        // GNU arrayfunc.c:581 parse_string_to_word_list re-parses the
        // compound value, then expand_words_no_vars (arrayfunc.c:610)
        // expands each word. "${d[@]}" in double quotes produces multiple
        // W_QUOTED words (one per element), while "${d[*]}" produces one.
        // Strip surrounding double quotes when ${d[@]} expands to multiple
        // elements so append_array_value sees them as separate words.
        let prefix = &remaining[..dollar_pos];
        let strip_closing_dq = prefix.ends_with('"');

        let expr_start = dollar_pos;

        // Find the matching closing brace
        let mut depth = 1;
        let mut i = expr_start + 2;
        while i < remaining.len() && depth > 0 {
            let byte = remaining.as_bytes()[i];
            if byte == b'{' {
                depth += 1;
            } else if byte == b'}' {
                depth -= 1;
            }
            i += 1;
        }

        let expr = &remaining[expr_start..i.min(remaining.len())];
        remaining = &remaining[i.min(remaining.len())..];

        // Try to expand as array parameter
        if let Some(expanded) = expand_array_parameter(expr, variables) {
            // If the expansion produced \x10-tagged elements (i.e. ${d[@]}),
            // strip the surrounding double quotes so the elements are
            // separate words (GNU: "${d[@]}" -> multiple words).
            if expanded.starts_with(ARRAY_FIELD_SPLIT_MARKER) && strip_closing_dq {
                result.push_str(&prefix[..prefix.len() - 1]);
            } else {
                result.push_str(prefix);
            }
            if expanded.starts_with(ARRAY_FIELD_SPLIT_MARKER) && remaining.starts_with('"') {
                remaining = &remaining[1..];
            }
            result.push_str(&expanded);
        } else {
            result.push_str(prefix);
            result.push_str(expr);
        }
    }

    // Append the rest
    result.push_str(remaining);
    result.push(')');

    // Restore marker characters (array.tests:408 declare -a x=(\$0)
    // stores \x1f0 literally without this restore).
    crate::executor::markers::restore_bare_sentinels(
        &result
            .replace(DATA_DOLLAR, "$")
            .replace(crate::executor::markers::DATA_BACKTICK, "`")
            .replace(crate::executor::markers::DATA_SQUOTE, "'")
            .replace(crate::executor::markers::DATA_BACKSLASH, "\\"),
        // Registry-zone sentinels: a typed `$'\uE010'`/`$'\uE011'`
        // arrives E400-escaped and is user data — only BARE carriers
        // restore (rubash#840).
        &[
            (crate::executor::markers::ANSI_C_QUOTE_MARKER, "'"),
            (crate::executor::markers::ANSI_C_DQUOTE_MARKER, "\""),
        ],
    )
}

/// Expand `${var[@]}` or `${var[*]}` using the variables HashMap.
/// For `[@]`, returns \x10-tagged elements (one per array member, matching
/// GNU's multi-word expansion of "${d[@]}" in double quotes).
/// For `[*]`, returns a single quoted element (all members joined).
fn expand_array_parameter(
    expr: &str,
    variables: &crate::shell::var_table::VarTable,
) -> Option<String> {
    let inner = expr.strip_prefix("${")?.strip_suffix("}")?;

    // Look for [@] or [*] suffix
    let (name, is_at) = if let Some(at) = inner.rfind("[@]") {
        (&inner[..at], true)
    } else {
        let star = inner.rfind("[*]")?;
        (&inner[..star], false)
    };

    // Look up the array variable
    let array_value = variables.get(name)?;

    // Parse the array elements
    let entries = indexed_array_entries(array_value);

    // Format the expanded elements. For [@], each element is a separate
    // word tagged with ARRAY_FIELD_SPLIT_MARKER so append_array_value treats
    // them as distinct elements (GNU: "${d[@]}" -> N words). For [*], all
    // elements are joined into one quoted word (GNU: "${d[*]}" -> 1 word).
    if is_at {
        let elements: Vec<String> = entries
            .values()
            .map(|v| format!("{ARRAY_FIELD_SPLIT_MARKER}'{}'", v.replace('\'', "\\'")))
            .collect();
        Some(elements.join(" "))
    } else {
        let joined = entries.values().cloned().collect::<Vec<_>>().join(" ");
        Some(format!("'{}'", joined.replace('\'', "\\'")))
    }
}
