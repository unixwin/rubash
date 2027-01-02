use super::{parse_array_tokens, split_storage_words, unquote_storage_value};

pub(in crate::builtins) fn parse_assoc_words(value: &str) -> Vec<(String, String)> {
    // Every consumer of this parser reads stored or expanded text,
    // never raw source: a whole-token ansic segment is the storage
    // quoter form, so it decodes through the transport-preserving
    // storage decoder (the indexed side decode_ansic_storage_value),
    // not the plain ANSI-C decode. The plain decode returns lone
    // registry-zone chars, and every transport reader downstream
    // folds a lone U+E000 pair a second time (niubash#1312: an assoc
    // value of U+E000 U+E001 came back as a single NUL). All other
    // segment shapes decode exactly as unquote_storage_value does.
    parse_assoc_words_with_unquote(value, super::decode_ansic_storage_value)
}

fn parse_assoc_words_with_unquote(
    value: &str,
    unquote: fn(&str) -> String,
) -> Vec<(String, String)> {
    // Every parse folds transient duplicated segments back to one binding per
    // key (rubash#618: the element-write path appends instead of re-rendering,
    // so repeats can be in flight). The fold lives in the single shared
    // helper so all three storage parsers agree on first-slot / last-value.
    let folded = |entries: Vec<(String, String)>| {
        crate::executor::assignment_helpers::dedupe_assoc_entries(entries)
    };
    let Some(inner) = value
        .strip_prefix('(')
        .and_then(|value| value.strip_suffix(')'))
    else {
        return Vec::new();
    };
    let tokens = merge_assoc_subscript_tokens(split_storage_words(inner).collect());
    // GNU ASSOC_KVPAIR_ASSIGNMENT (arrayfunc.c kvpair_assignment_p +
    // assign_assoc_from_kvlist): when the first compound word carries no
    // [key]= assignment form, the words alternate key, value (assoc11:
    // declare -A inside=(a 1 b 2 c 3)).
    match tokens.first() {
        Some(first) if assoc_assignment_token(first).is_none() && !first.starts_with('[') => {
            return folded(
                tokens
                    .chunks(2)
                    .filter_map(|pair| {
                        let key = pair.first()?;
                        Some((
                            unquote(key),
                            pair.get(1).map(|value| unquote(value)).unwrap_or_default(),
                        ))
                    })
                    .collect(),
            );
        }
        _ => {}
    }

    folded(
        tokens
            .into_iter()
            .filter_map(|part| {
                // Storage pairs are `[key]=value`; split at the quote-aware
                // subscript close so a quoted `=` inside a stored key stays in
                // the key (assoc.tests assoc4: ["a]=test1;#a"]="123").
                if let Some((key, value, _)) = assoc_assignment_token(&part) {
                    let key = crate::executor::arithmetic::decode_arithmetic_assoc_key(key)
                        .unwrap_or_else(|| unquote(key));
                    return Some((key, unquote(value)));
                }
                let (key, value) = part.split_once('=')?;
                Some((
                    unquote(key.trim_start_matches('[').trim_end_matches(']')),
                    unquote(value),
                ))
            })
            .collect(),
    )
}

/// Decode one operand segment of a compound assoc assignment. The
/// executor pre-resolves declare operands into storage-form segments
/// (quote_array_value), so a whole-token ansic segment takes the
/// transport-preserving storage decode (decode_ansic_storage_value),
/// not the plain ANSI-C decode: the plain decode returns lone
/// registry-zone chars for the octal-escaped bytes, and transport
/// readers fold a lone U+E000 pair a second time (niubash#1312: a
/// declare -A value of U+E000 U+E001 was stored as a single NUL).
/// decode_ansic_storage_value defers to unquote_storage_value for
/// every other segment shape, so only the ansic shape changes.
fn unquote_assoc_operand_segment(value: &str) -> String {
    super::decode_ansic_storage_value(value)
}

pub(in crate::builtins) fn append_assoc_value(
    current: &str,
    value: &str,
    integer: bool,
    variables: &crate::shell::var_table::VarTable,
) -> String {
    // GNU arrayfunc.c assign_compound_array_list / bind_assoc_variable: when
    // the array carries the integer attribute, every element value is
    // evaluated as an arithmetic expression before it is stored
    // (assoc.tests: declare -Ai chaff=([one]=3+7) stores 10). The evaluation
    // resolves shell variables, so it uses the real evaluator.
    let eval_element = |raw: &str| -> String {
        if integer {
            crate::executor::arithmetic::eval_conditional_arith_value(raw, variables)
                .unwrap_or(0)
                .to_string()
        } else {
            raw.to_string()
        }
    };
    let tokens = merge_assoc_subscript_tokens(parse_array_tokens(value));
    let mut entries = if current.is_empty() || current == "()" {
        Vec::with_capacity(tokens.len())
    } else {
        parse_assoc_words(current)
    };
    // rubash#914 (F2): same local slot-map merge as the executor-side
    // fold — `parse_assoc_words` already folded the seed to one binding
    // per key (first slot / last value), so the map starts exact and
    // each element costs O(1) instead of a `rev().find()` rescan of the
    // accumulated entries (Θ(n²) over a large compound).
    let mut slot_of: std::collections::HashMap<String, usize> =
        std::collections::HashMap::with_capacity(entries.len() + tokens.len());
    for (slot, (key, _)) in entries.iter().enumerate() {
        slot_of.insert(key.clone(), slot);
    }
    // DECLARE-path mode decision (GNU declare.def routes the compound
    // operand with W_ASSIGNMENT words, unlike the plain-assignment path in
    // executor/assignment_helpers.rs): a first word that is a complete
    // [key]=value token selects strict mode; any other first word ([x] --
    // no '=' -- or a=b) puts the list into alternating literal key/value
    // pairs (assoc-kv3 probe D1: declare -A a=([x] one [y] two) stores
    // keys "[x]"/"[y]"; D2: a=(a=b c=d) stores [a=b]="c=d").
    let explicit_subscripts = tokens
        .first()
        .map(|token| {
            // The quote-aware [key]=value scanner (the same parse the loop
            // below runs) decides the mode: a position-based `]`-before-`=`
            // heuristic misread an element whose VALUE contains `]` —
            // `declare -A a=([k]=$X'Q')` with X='\[\e[33m\]' arrives here
            // as `[k]="\[\e[33m\]Q"` and fell into kvpair mode, storing the
            // whole word as the key with an empty value (rubash#295).
            // `[x]` (no `=` tail) and `a=b` still parse as None.
            assoc_assignment_token(token).is_some()
        })
        .unwrap_or(false);

    if !explicit_subscripts {
        for pair in tokens.chunks(2) {
            let Some(key) = pair.first() else {
                continue;
            };
            let key = unquote_assoc_operand_segment(key);
            let value = pair
                .get(1)
                .map(|value| unquote_assoc_operand_segment(value))
                .unwrap_or_default();
            let value = eval_element(&value);
            match slot_of.get(&key) {
                Some(&slot) => entries[slot].1 = value,
                None => {
                    slot_of.insert(key.clone(), entries.len());
                    entries.push((key, value));
                }
            }
        }
        return format_assoc_storage(entries);
    }

    for token in tokens {
        if let Some((key, rhs, append)) = assoc_assignment_token(&token) {
            // \x1e-hex encoded keys from rewrite_compound_element_subscripts
            // decode back to their literal text before storage.
            let key = crate::executor::arithmetic::decode_arithmetic_assoc_key(key)
                .unwrap_or_else(|| unquote_assoc_operand_segment(key));
            let rhs = unquote_assoc_operand_segment(rhs);
            if append {
                if let Some(&slot) = slot_of.get(&key) {
                    let entry_value = &mut entries[slot].1;
                    if integer {
                        *entry_value = (crate::executor::arithmetic::eval_conditional_arith_value(
                            entry_value,
                            variables,
                        )
                        .unwrap_or(0)
                            + crate::executor::arithmetic::eval_conditional_arith_value(
                                &rhs, variables,
                            )
                            .unwrap_or(0))
                        .to_string();
                    } else {
                        entry_value.push_str(&rhs);
                        *entry_value = eval_element(entry_value);
                    }
                } else {
                    slot_of.insert(key.clone(), entries.len());
                    entries.push((key, eval_element(&rhs)));
                }
                continue;
            }
            // GNU bind_assoc_variable -> assoc_insert: a repeated key keeps
            // its first-insert slot and the new value replaces the old one
            // (assoc13: declare a[@]=at2 overwrites [@" at").
            match slot_of.get(&key) {
                Some(&slot) => entries[slot].1 = eval_element(&rhs),
                None => {
                    slot_of.insert(key.clone(), entries.len());
                    entries.push((key, eval_element(&rhs)));
                }
            }
            continue;
        }
        let zero_value = eval_element(&unquote_assoc_operand_segment(&token));
        match slot_of.get("0") {
            Some(&slot) => entries[slot].1 = zero_value,
            None => {
                slot_of.insert("0".to_string(), entries.len());
                entries.push(("0".to_string(), zero_value));
            }
        }
    }

    format_assoc_storage(entries)
}

/// The scalar (non-compound) ASS_APPEND bind for an associative array on
/// the declare path. GNU variables.c:3138-3142 bind_variable_internal
/// combines the old value at key "0" with the new word through
/// make_variable_value (variables.c:2905) — integer variables add the
/// evaluated operands, plain variables concatenate — before the
/// assign_func stores at key "0"; a missing key "0" stores the
/// (integer: evaluated) right-hand side alone. Routing the bare word
/// through append_assoc_value instead fed it to the kvpair branch,
/// which stored it as a new empty KEY (rubash#1677: `declare B+=y`
/// created key `y` and left [0] untouched).
pub(in crate::builtins) fn append_assoc_scalar_append_value(
    current: &str,
    value: &str,
    integer: bool,
    variables: &crate::shell::var_table::VarTable,
) -> String {
    let mut entries = parse_assoc_words(current);
    let value = unquote_storage_value(value);
    if let Some((_, entry_value)) = entries.iter_mut().rev().find(|(key, _)| key == "0") {
        if integer {
            *entry_value =
                (crate::executor::arithmetic::eval_conditional_arith_value(entry_value, variables)
                    .unwrap_or(0)
                    + crate::executor::arithmetic::eval_conditional_arith_value(&value, variables)
                        .unwrap_or(0))
                .to_string();
        } else {
            entry_value.push_str(&value);
        }
    } else if integer {
        let evaluated =
            crate::executor::arithmetic::eval_conditional_arith_value(&value, variables)
                .unwrap_or(0);
        entries.push(("0".to_string(), evaluated.to_string()));
    } else {
        entries.push(("0".to_string(), value));
    }
    format_assoc_storage(entries)
}

/// Split an assoc assignment token (`[key]=value` / `[key]+=value`) at the
/// subscript-closing `]`, honoring quotes and escapes: GNU parses the raw
/// compound assignment text so quoted `]`/`=` inside a key stay literal
/// (assoc.tests assoc4: ["a]=test1;#a"]="123").
fn assoc_assignment_token(token: &str) -> Option<(&str, &str, bool)> {
    let rest = token.strip_prefix('[')?;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut span_end = 0;
    for (index, ch) in rest.char_indices() {
        if index < span_end {
            continue;
        }
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if !in_single => escaped = true,
            '$' if !in_single && !in_double => {
                // `+ 1`: `rest` is `token` without its leading `[`.
                if let Some(len) = crate::executor::assignment_helpers::storage_ansi_c_span_len(
                    &token[..index + 1],
                    &rest[index..],
                ) {
                    span_end = index + len;
                }
            }
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            ']' if !in_single && !in_double => {
                let key = &rest[..index];
                let after = &rest[index + 1..];
                if let Some(value) = after.strip_prefix("+=") {
                    return Some((key, value, true));
                }
                let value = after.strip_prefix('=')?;
                return Some((key, value, false));
            }
            _ => {}
        }
    }
    None
}

/// Quote-aware unclosed `[` / quote state of a storage token: whitespace between an
/// unclosed `[` and its `]`, or inside an unclosed quote, is part of the
/// assoc key/value, not a word separator (assoc.tests:
/// wheat=([six]=6 [foo bar]="qux qix" )). Returns (bracket_depth, in_single,
/// in_double).
fn assoc_token_scan_state(token: &str) -> (usize, bool, bool) {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    // [key]=value structure: the first unquoted ']' closes the subscript
    // and every later bracket belongs to the value text. A stored key like
    // '[' produces the token '[[]=lbracket', which must read as closed:
    // counting nested brackets in the key/value text made the merger glue
    // unrelated pairs together.
    let mut subscript_open = token.starts_with('[');
    let mut span_end = 0;
    for (i, ch) in token.char_indices() {
        if i < span_end {
            continue;
        }
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if !in_single => escaped = true,
            '$' if !in_single && !in_double => {
                if let Some(len) = crate::executor::assignment_helpers::storage_ansi_c_span_len(
                    &token[..i],
                    &token[i..],
                ) {
                    span_end = i + len;
                }
            }
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            ']' if !in_single && !in_double && (subscript_open || i > 0) => {
                subscript_open = false;
            }
            // A `[` only opens a subscript at word start
            // (arrayfunc.c assign_compound_array_list): a bare `[` inside a
            // k/v-pair word is data, not an unclosed subscript — `foo[bar`
            // must not glue the following words into one key (assoc11.sub).
            _ => {}
        }
    }
    (if subscript_open { 1 } else { 0 }, in_single, in_double)
}

/// Re-join tokens that were split on whitespace inside an unclosed `[...]`
/// subscript or an unclosed quote so assoc pair parsing sees GNU's raw
/// subscript/value text.
fn merge_assoc_subscript_tokens(tokens: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(tokens.len());
    for token in tokens {
        // Strip the indexed-storage word-expansion tag (\x10): the assoc
        // path neither field-splits nor globs (GNU assign_assoc_from_
        // kvlist), and the tag pushed control-byte elements past
        // unquote_storage_value's `$'...'` arm into the bare-value
        // escape-drop loop (assoc15.sub; see the executor-side twin in
        // assignment_helpers.rs merge_assoc_subscript_tokens).
        let token = token
            .strip_prefix(crate::executor::markers::ARRAY_FIELD_SPLIT_MARKER)
            .map(str::to_string)
            .unwrap_or(token);
        match out.last_mut() {
            Some(last)
                if {
                    let (depth, in_single, in_double) = assoc_token_scan_state(last);
                    depth > 0 || in_single || in_double
                } =>
            {
                last.push(' ');
                last.push_str(&token);
            }
            _ => out.push(token),
        }
    }
    out
}

pub(in crate::builtins) fn format_assoc_storage(entries: Vec<(String, String)>) -> String {
    let capacity = 2 + entries
        .iter()
        .map(|(k, v)| k.len() + v.len() + 6)
        .sum::<usize>();
    let mut out = String::with_capacity(capacity);
    out.push('(');
    for (idx, (key, value)) in entries.into_iter().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        out.push('[');
        push_assoc_key(&mut out, &key);
        out.push_str("]=");
        push_assoc_storage_value(&mut out, &value);
    }
    out.push(')');
    out
}

fn push_assoc_key(out: &mut String, key: &str) {
    if !key.is_empty()
        && !key
            .chars()
            .any(|ch| ch.is_ascii_whitespace() || matches!(ch, '\'' | '"' | '\\' | ']' | '`' | '$'))
    {
        out.push_str(key);
        return;
    }
    push_assoc_storage_value_forced(out, key);
}

fn push_assoc_storage_value(out: &mut String, value: &str) {
    if value.contains(['\n', '\r', '\'']) {
        out.push_str(&super::quote_declare_value(value));
        return;
    }
    if !value.is_empty()
        && !value
            .chars()
            .any(|ch| ch.is_ascii_whitespace() || matches!(ch, '"' | '\\' | '`' | '$'))
    {
        out.push_str(value);
        return;
    }
    push_assoc_storage_value_forced(out, value);
}

fn push_assoc_storage_value_forced(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        if matches!(ch, '"' | '\\' | '`' | '$') {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('"');
}

pub(in crate::builtins::declare) fn quote_assoc_key(key: &str) -> String {
    // The storage form is re-parsed by split_storage_words on every
    // read: a bare ``` or `$` opens a substitution span in that
    // tokenizer and glues the following pairs into this pair's value
    // (assoc9.sub), so they must force quoting alongside whitespace,
    // quotes, backslash and `]`.
    if !key.is_empty()
        && !key
            .chars()
            .any(|ch| ch.is_ascii_whitespace() || matches!(ch, '\'' | '"' | '\\' | ']' | '`' | '$'))
    {
        return key.to_string();
    }

    quote_assoc_storage_value_forced(key)
}

pub(in crate::builtins::declare) fn quote_assoc_storage_value(value: &str) -> String {
    if value.contains(['\n', '\r', '\'']) {
        return super::quote_declare_value(value);
    }

    if !value.is_empty()
        && !value
            .chars()
            .any(|ch| ch.is_ascii_whitespace() || matches!(ch, '"' | '\\' | '`' | '$'))
    {
        return value.to_string();
    }

    let mut quoted = String::from("\"");
    for ch in value.chars() {
        // `$` and ``` are still substitution openers inside "..."
        // for the storage tokenizer; unquote_storage_value decodes all
        // four escapes.
        if matches!(ch, '"' | '\\' | '`' | '$') {
            quoted.push('\\');
        }
        quoted.push(ch);
    }
    quoted.push('"');
    quoted
}

fn quote_assoc_storage_value_forced(value: &str) -> String {
    let mut quoted = String::from("\"");
    for ch in value.chars() {
        // `$` and ``` are still substitution openers inside "..."
        // for the storage tokenizer; unquote_storage_value decodes all
        // four escapes.
        if matches!(ch, '"' | '\\' | '`' | '$') {
            quoted.push('\\');
        }
        quoted.push(ch);
    }
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alternating_bracket_words_are_literal_keys() {
        let variables = crate::shell::var_table::VarTable::default();
        assert_eq!(
            append_assoc_value("()", "([x] one [y] two)", false, &variables),
            "([\"[x]\"]=one [\"[y]\"]=two)"
        );
    }
}
