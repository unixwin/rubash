use super::*;
use crate::executor::markers::DATA_DOLLAR;

pub(in crate::executor) fn split_assignment_word(word: &str) -> Option<(&str, &str)> {
    let (name, value) = word.split_once('=')?;
    let (base_name, _) = assignment_name_and_append(name);
    if is_shell_name(base_name) {
        Some((name, value))
    } else {
        None
    }
}

/// Whitelist admission for the literal-word fast paths in
/// `expand_word_mut_with_context` and `expand_command_word` (rubash#117
/// discipline: doubt falls through to the full pipeline). When this
/// returns true the cooked token carries no expansion syntax at all, so
/// GNU subst.c:11229 expand_word_internal pushes every character
/// unchanged — no CTLESC is produced without quoting/expansion
/// introducers, braces.c find_first_valid_brace finds no brace,
/// pathexp.c unquoted_glob_pattern_p finds no metacharacter, and field
/// splitting never sees an expansion result.
///
/// The excluded classes, each mapped to the pipeline branch that owns it:
/// `$` and `` ` `` (every substitution/parameter arm), `'` `"` `\`
/// (quote removal / DATA_* carriers / escape handling), `{` `}` (brace
/// expansion), `~` (tilde), `*` `?` `[` (pathname expansion), `(` `)`
/// `<` `>` (process substitutions / comsub bodies), any byte outside
/// printable ASCII (QUOTED_WORD_PREFIX, STORAGE_WORD_PREFIX, CTLESC,
/// IFS_GLUE and every other C0/PUA carrier ride non-printing and fail
/// the set test on the first byte), whitespace (a token equal to its raw
/// text cannot contain any), and `=` inside a longer word
/// (assignment-shaped word arms: `a=b` must reach split_assignment_word).
/// The single-byte test operators `[`, `]`, `=` are admitted exactly:
/// `[` alone never opens a glob class or a subscript, `]` alone closes
/// nothing, and `=` alone names no assignment (split_assignment_word
/// needs a shell name before it), so the full pipeline returns them
/// unchanged. Longer words carrying those bytes (`[a]`, `a=b`) keep the
/// slow path.
pub(in crate::executor) fn is_expand_fast_literal_word(word: &str) -> bool {
    if word.is_empty() {
        return false;
    }
    if word == "[" || word == "]" || word == "=" {
        return true;
    }
    word.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'_' | b'.' | b'/' | b':' | b',' | b'-' | b'+' | b'%' | b'@'
            )
    })
}

pub(in crate::executor) fn assignment_name_and_append(name: &str) -> (&str, bool) {
    name.strip_suffix('+')
        .map(|base| (base, true))
        .unwrap_or((name, false))
}

pub(in crate::executor) fn arithmetic_expression_arg(expression: &str) -> String {
    expression.replace(COMPOUND_ASSIGNMENT_MARKER, "")
}

pub(in crate::executor) fn arithmetic_assignment_suffix(value: &str) -> bool {
    value
        .as_bytes()
        .first()
        .is_some_and(|ch| matches!(ch, b'+' | b'-' | b'*' | b'/' | b'%'))
}

pub(in crate::executor) fn single_unquoted_parameter_name(value: &str) -> Option<&str> {
    if let Some(name) = value
        .strip_prefix("${")
        .and_then(|name| name.strip_suffix('}'))
    {
        return is_shell_name(name).then_some(name);
    }
    let name = value.strip_prefix('$')?;
    is_shell_name(name).then_some(name)
}

pub(in crate::executor) fn append_assoc_value(
    current: &str,
    value: &str,
    integer: bool,
    env_vars: &crate::shell::var_table::VarTable,
    name: &str,
) -> String {
    // GNU arrayfunc.c assign_compound_array_list / bind_assoc_variable: when
    // the array carries the integer attribute, every element value is
    // evaluated as an arithmetic expression before it is stored
    // (assoc.tests: declare -i chaff; chaff=( [zero]=1+4 [one]=3+7 )). The
    // evaluation resolves shell variables (flix=9; wheat=([foo bar]=flix)
    // stores 9), so it uses the real evaluator, not the storage-shape one.
    let eval_element = |raw: &str| -> String {
        if integer {
            eval_conditional_arith_value(raw, env_vars)
                .unwrap_or(0)
                .to_string()
        } else {
            raw.to_string()
        }
    };
    // GNU bind_assoc_variable -> make_variable_value (variables.c:2970):
    // every element VALUE stored by this call also runs through the
    // variable's case attribute; assoc keys are never folded (rubash#1618:
    // folding the whole storage render case-folded the keys too, so the
    // appended value was lost under its written key). The integer branch
    // preempts the case branch in make_variable_value, so an integer
    // target skips the conversion.
    let convert = |value: String| -> String {
        if integer {
            value
        } else {
            super::variable_state::apply_case_attributes(env_vars, name, value)
        }
    };
    // rubash#914 (F2): the fold merges through a local slot map instead
    // of rescanning the accumulated entries for every element — the old
    // per-token `iter().rev().find()` made a 30k-element compound cost
    // Θ(n²) (≈15 CPU-s where GNU needs 0.08). The map mirrors the
    // `dedupe_assoc_entries` contract — first occurrence fixes the slot,
    // last occurrence supplies the value — so seeding with the deduped
    // parse and overwriting in place yields exactly the entry list the
    // old push-then-dedupe pipeline produced, and the closing
    // `format_assoc_storage` render stays byte-identical.
    let mut entries = dedupe_assoc_entries(assoc_entries(current));
    let mut slot_of: std::collections::HashMap<String, usize> = entries
        .iter()
        .enumerate()
        .map(|(slot, (key, _))| (key.clone(), slot))
        .collect();
    let tokens = merge_assoc_subscript_tokens(array_assignment_tokens(value));
    // GNU arrayfunc.c kvpair_assignment_p: the FIRST compound word decides
    // the mode — kvpair (alternating pairs) requires the first word to NOT
    // start with `[` (assoc-kv2 probe M2: a=(a=b c=d) stores [a=b]="c=d").
    // A word carrying U+E309 glue is a word-expansion product
    // (compound_field_split_transport): GNU decides assignment-ness on the
    // RAW pre-expansion word (parse.y:5786 sets W_ASSIGNMENT at parse time
    // only), so expansion-produced `[`/`]` bytes are data and such a word
    // never opens strict mode.
    let explicit_subscripts = tokens
        .first()
        .map(|token| {
            token.starts_with('[')
                && !crate::executor::markers::contains_bare_sentinel(
                    token,
                    crate::executor::markers::COMPOUND_EXPANSION_WS_TAG,
                )
        })
        .unwrap_or(false);

    if !explicit_subscripts {
        for pair in tokens.chunks(2) {
            let Some(key) = pair.first() else {
                continue;
            };
            // GNU assign_assoc_from_kvlist (arrayfunc.c:644-665) runs each
            // kvpair word through the word expander's quote removal, so a
            // mixed word like `ab$'\001'cd` decodes its embedded ANSI-C
            // span — the same dequote the indexed element path applies
            // (assoc15.sub: var=( two ab$'\001'cd ) stored `ab'\001'cd`).
            let key = crate::executor::arrays::dequote_compound_element_rhs(key);
            // GNU assign_assoc_from_kvlist (arrayfunc.c:644-650): an empty
            // expanded key reports `<word>: bad array subscript` and skips
            // only that pair (continue, not break) — no any_failed, so the
            // assignment itself still succeeds.
            if key.is_empty() {
                continue;
            }
            let value = pair
                .get(1)
                .map(|value| crate::executor::arrays::dequote_compound_element_rhs(value))
                .unwrap_or_default();
            let value = convert(eval_element(&value));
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
            // A subscript resolved by rewrite_compound_element_subscripts
            // arrives hex-encoded behind the \x1e carrier so `]`/`=` inside
            // the key survives the token re-parse; decode it back to the
            // literal key before storage.
            let key = crate::executor::arithmetic::decode_arithmetic_assoc_key(key)
                .unwrap_or_else(|| unquote_storage_value(key));
            let rhs = unquote_storage_value(rhs);
            if append {
                if let Some(&slot) = slot_of.get(&key) {
                    let entry_value = &mut entries[slot].1;
                    if integer {
                        // GNU bind_assoc_variable: an integer append adds the
                        // two expressions arithmetically (wheat[foo bar]+=7
                        // with wheat[foo bar]=eval(flix)=9 stores 16). The
                        // sum is intmax_t (variables.c:2936-2946), so it
                        // wraps at INT64_MAX (rubash#3782).
                        *entry_value = crate::executor::arithmetic::intmax_append_sum(
                            eval_conditional_arith_value(entry_value, env_vars).unwrap_or(0),
                            eval_conditional_arith_value(&rhs, env_vars).unwrap_or(0),
                        )
                        .to_string();
                    } else {
                        // GNU make_variable_value ASS_APPEND case branch
                        // (variables.c:2970-2986): the conversion runs on
                        // the post-append value, not the appended text.
                        *entry_value = convert(append_scalar_value(entry_value, &rhs));
                    }
                } else {
                    slot_of.insert(key.clone(), entries.len());
                    entries.push((key, convert(eval_element(&rhs))));
                }
                continue;
            }
            // GNU bind_assoc_variable -> assoc_insert: a repeated key keeps
            // its first-insert slot and the new value replaces the old one
            // (assoc13: declare a[*]=star2 overwrites [*]" star").
            match slot_of.get(&key) {
                Some(&slot) => entries[slot].1 = convert(eval_element(&rhs)),
                None => {
                    slot_of.insert(key.clone(), entries.len());
                    entries.push((key, convert(eval_element(&rhs))));
                }
            }
            continue;
        }
        // Bare element (no `[key]=` form): GNU rejects it with
        // "<name>: <word>: must use subscript when assigning associative
        // array" and skips the element. The error is emitted by the caller
        // (apply_shell_assignment) which owns the diagnostic context.
    }

    format_assoc_storage(entries)
}

/// Return the FIRST bare (non `[key]=value`) element of an associative
/// array compound assignment so the caller can emit the GNU "must use
/// subscript" error. GNU assign_compound_array_list (arrayfunc.c) breaks
/// the strict loop at the first offending word, so exactly one diagnostic
/// is printed. Returns an empty vec for the alternating `key value`
/// form (no explicit subscripts) — that form has no bare elements.
pub(in crate::executor) fn assoc_bare_elements(value: &str) -> Vec<String> {
    let tokens = merge_assoc_subscript_tokens(array_assignment_tokens(value));
    // GNU arrayfunc.c kvpair_assignment_p: the FIRST compound word decides
    // the mode — kvpair (alternating literal key/value pairs) requires the
    // first word to NOT start with `[` (strict [key]=value words always
    // start with the bracket). A first word like `a=b` is kvpair data: the
    // `=` inside a compound assignment list has no assignment semantics
    // (assoc-kv2 probe M2: a=(a=b c=d) stores [a=b]="c=d"). A word carrying
    // U+E309 glue is a word-expansion product whose `[` bytes are data
    // (W_ASSIGNMENT is parse-time only, parse.y:5786), so it never selects
    // strict mode either.
    let strict_mode = tokens
        .first()
        .map(|token| {
            token.starts_with('[')
                && !crate::executor::markers::contains_bare_sentinel(
                    token,
                    crate::executor::markers::COMPOUND_EXPANSION_WS_TAG,
                )
        })
        .unwrap_or(false);
    if !strict_mode {
        return Vec::new();
    }
    let first_bare = tokens
        .iter()
        .find(|token| assoc_assignment_token(token).is_none())
        .map(|token| unquote_storage_value(token));
    first_bare.into_iter().collect()
}

/// Key words of a kvpair-mode assoc compound assignment whose expanded
/// key is empty — GNU assign_assoc_from_kvlist (arrayfunc.c:644-650)
/// reports each as `<word>: bad array subscript` and skips just that pair.
/// The word text is the re-quoted form from the rebuilt word list (`""`
/// prints `''`). Returns empty for the strict `[key]=value` form, whose
/// empty key is handled by rewrite_compound_element_subscripts'
/// err_badarraysub instead.
pub(crate) fn assoc_empty_key_words(value: &str) -> Vec<String> {
    let tokens = merge_assoc_subscript_tokens(array_assignment_tokens(value));
    // Same kvpair_assignment_p first-word rule as append_assoc_value: a
    // U+E309-glued word-expansion product never selects strict mode.
    let strict_mode = tokens
        .first()
        .map(|token| {
            token.starts_with('[')
                && !crate::executor::markers::contains_bare_sentinel(
                    token,
                    crate::executor::markers::COMPOUND_EXPANSION_WS_TAG,
                )
        })
        .unwrap_or(false);
    if strict_mode {
        return Vec::new();
    }
    tokens
        .chunks(2)
        .filter_map(|pair| {
            let key = pair.first()?;
            unquote_storage_value(key)
                .is_empty()
                .then(|| key.to_string())
        })
        .collect()
}

/// Byte length of the `$'...'` span `rest` starts with, if it sits where the
/// storage quoter writes one: at the start of a word or after `[`, `]=` or
/// `]+=` (`head` is the word's text before it). A `\'` in the span is data,
/// so a storage scanner must take the span whole instead of reading it as a
/// plain `'...'` quote.
pub(crate) fn storage_ansi_c_span_len(head: &str, rest: &str) -> Option<usize> {
    let head = head
        .strip_prefix(crate::executor::markers::ARRAY_FIELD_SPLIT_MARKER)
        .unwrap_or(head);
    if !(head.is_empty() || head == "[" || head.ends_with("]=") || head.ends_with("]+=")) {
        return None;
    }
    crate::executor::expand_word::ansi_c_literal_end(rest.as_bytes()).map(|end| end + 1)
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
                if let Some(len) = storage_ansi_c_span_len(&token[..index + 1], &rest[index..]) {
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

/// Quote-aware unclosed `[` / quote state of a storage token: whitespace
/// between an unclosed `[` and its `]`, or inside an unclosed quote, is part
/// of the assoc key/value, not a word separator (assoc.tests:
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
                if let Some(len) = storage_ansi_c_span_len(&token[..i], &token[i..]) {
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
    let mut out: Vec<String> = Vec::new();
    for token in tokens {
        // The indexed-storage word-expansion tag (\x10) has no meaning on
        // the assoc path (GNU assign_assoc_from_kvlist neither field-splits
        // nor globs) and it defeated unquote_storage_value's `$'...'` arm —
        // a control-byte element arriving as `\x10$'\001'` fell into the
        // bare-value escape-drop loop and stored `$'001'` with the `\0`
        // escapes eaten (assoc15.sub v2=( $v $v$v$v$v )).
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

pub(in crate::executor) fn append_assoc_scalar_value(current: &str, value: &str) -> String {
    let mut entries = assoc_entries(current);
    let value = unquote_storage_value(value);
    if let Some((_, entry_value)) = entries.iter_mut().rev().find(|(key, _)| key == "0") {
        *entry_value = value;
    } else {
        entries.push(("0".to_string(), value));
    }
    format_assoc_storage(entries)
}

/// The ASS_APPEND form of the scalar assoc bind above. GNU
/// variables.c:3138-3142 bind_variable_internal: for a variable with an
/// assign_func (array/assoc) under ASS_APPEND, make_variable_value
/// (variables.c:2905) first combines the old value with the new word —
/// integer variables add the two evaluated operands, plain variables
/// concatenate old + new — and the assign_func (arrayfunc.c:299
/// bind_assoc_variable) then stores the combined value at key "0". A
/// missing key "0" stores the right-hand side alone, evaluated first
/// when the variable is integer. Contrast append_assoc_scalar_value: a
/// plain (non-append) scalar bind REPLACES key "0" (rubash#1677).
/// Like append_assoc_value, the stored value runs through the variable's
/// case attribute on the POST-append (combined) text — GNU
/// make_variable_value's ASS_APPEND case branch (variables.c:2970-2986);
/// the integer branch preempts the case branch (rubash#1618).
pub(in crate::executor) fn append_assoc_scalar_append_value(
    current: &str,
    value: &str,
    integer: bool,
    env_vars: &crate::shell::var_table::VarTable,
    name: &str,
) -> String {
    let convert = |value: String| -> String {
        if integer {
            value
        } else {
            super::variable_state::apply_case_attributes(env_vars, name, value)
        }
    };
    let mut entries = assoc_entries(current);
    let value = unquote_storage_value(value);
    if let Some((_, entry_value)) = entries.iter_mut().rev().find(|(key, _)| key == "0") {
        if integer {
            // The sum is intmax_t (variables.c:2936-2946), so it wraps at
            // INT64_MAX (rubash#3782).
            *entry_value = crate::executor::arithmetic::intmax_append_sum(
                eval_conditional_arith_value(entry_value, env_vars).unwrap_or(0),
                eval_conditional_arith_value(&value, env_vars).unwrap_or(0),
            )
            .to_string();
        } else {
            *entry_value = convert(append_scalar_value(entry_value, &value));
        }
    } else if integer {
        let evaluated = eval_conditional_arith_value(&value, env_vars).unwrap_or(0);
        entries.push(("0".to_string(), evaluated.to_string()));
    } else {
        entries.push(("0".to_string(), convert(value)));
    }
    format_assoc_storage(entries)
}

/// Collapse duplicated `[k]=v` segments to a single binding per key, using the
/// contract `bash_assoc_order` documents: the FIRST occurrence fixes the key's
/// slot and the LAST occurrence supplies its value.
///
/// GNU assoc.c assoc_insert overwrites an existing key in place, so a live
/// associative array never holds two bindings for one key. rubash's storage
/// string is append-updated on the hot element-write path (rubash#618), so a
/// transient duplicated segment CAN be in flight between two canonical
/// renders; every parse and every render folds it back to the GNU shape.
/// Storage that never carried a duplicate — everything that renders today —
/// passes through unchanged, so this is a no-op on the pre-existing corpus.
pub(crate) fn dedupe_assoc_entries(entries: Vec<(String, String)>) -> Vec<(String, String)> {
    if entries.len() < 2 {
        return entries;
    }
    let mut slot_of: std::collections::HashMap<String, usize> =
        std::collections::HashMap::with_capacity(entries.len());
    let mut out: Vec<(String, String)> = Vec::with_capacity(entries.len());
    for (key, value) in entries {
        match slot_of.get_mut(&key) {
            Some(slot) => out[*slot].1 = value,
            None => {
                slot_of.insert(key.clone(), out.len());
                out.push((key, value));
            }
        }
    }
    out
}

pub(in crate::executor) fn format_assoc_storage(entries: Vec<(String, String)>) -> String {
    // A canonical render doubles as the compaction step for the append-updated
    // storage form (rubash#618): duplicated segments fold back to one binding
    // here, and the memo below is fed with the folded entries so a later parse
    // hit agrees with what the string now says.
    let entries = std::sync::Arc::new(dedupe_assoc_entries(entries));
    let rendered = render_assoc_storage(&entries);
    // Feed the render back so the next mutation of this array parses
    // nothing: the memo key is the rendered string itself, and a hit
    // requires the live value to be byte-identical.
    let mut cache = assoc_parse_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if cache.len() >= 128 {
        cache.clear();
    }
    cache.insert(rendered.clone(), std::sync::Arc::clone(&entries));
    rendered
}

fn render_assoc_storage(entries: &[(String, String)]) -> String {
    format!(
        "({})",
        entries
            .iter()
            .map(|(key, value)| {
                format!(
                    "[{}]={}",
                    quote_assoc_key(key),
                    quote_assoc_storage_value(value)
                )
            })
            .collect::<Vec<_>>()
            .join(" ")
    )
}

/// Fold the shadowed segments out of an append-updated storage string,
/// returning it with its entry count. Unlike `format_assoc_storage` it leaves
/// the memo alone: more appends follow, so neither string is parsed again, and
/// keeping them would pile up copies of a large array.
pub(in crate::executor) fn fold_assoc_storage(storage: &str) -> (String, usize) {
    let entries = assoc_entries_uncached(storage);
    (render_assoc_storage(&entries), entries.len())
}

/// Whether `key` may be written bare in the storage form. The storage form is
/// re-parsed by `split_storage_words` on every read: a bare ``` or `$` in the
/// key opens a substitution span in that tokenizer and glues the following
/// pairs into this pair's value (assoc9.sub dict['`']=2 then dict["'"]=3), so
/// they must force quoting alongside whitespace, quotes, backslash and
/// brackets: a bare `[` nests the subscript span, so a later `]` in some
/// value closes it and the pairs in between merge.
fn assoc_key_is_plain(key: &str) -> bool {
    !key.is_empty()
        && !key.chars().any(|ch| {
            ch.is_ascii_whitespace() || matches!(ch, '\'' | '"' | '\\' | '[' | ']' | '`' | '$')
        })
}

/// Value analogue of [`assoc_key_is_plain`]: a value may carry `]` unquoted.
fn assoc_value_is_plain(value: &str) -> bool {
    !value.is_empty()
        && !value
            .chars()
            .any(|ch| ch.is_ascii_whitespace() || matches!(ch, '\'' | '"' | '\\' | '`' | '$'))
}

/// Push `value` in the forced double-quoted storage form. Inside "..." the
/// storage tokenizer still honors `$` and ``` as substitution openers (they
/// are not gated on in_double), so they are backslash-escaped like `\"` and
/// `\\\\`; `unquote_storage_value`'s double-quote branch decodes all four.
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

fn push_assoc_key(out: &mut String, key: &str) {
    if assoc_key_is_plain(key) {
        out.push_str(key);
    } else {
        push_assoc_storage_value_forced(out, key);
    }
}

fn push_assoc_storage_value(out: &mut String, value: &str) {
    if assoc_value_is_plain(value) {
        out.push_str(value);
    } else {
        push_assoc_storage_value_forced(out, value);
    }
}

/// Append one `[key]=value` segment to a `(...)` storage string in O(segment)
/// time, writing the quoted bytes straight into the buffer: only the closing
/// `)` shifts, so the whole array is never re-rendered (rubash#618). The bytes
/// are quoted exactly as `format_assoc_storage` renders them, so an append-built
/// string is byte-identical to a full render whenever no key repeats.
///
/// Returns `false` when the storage is not in the appendable `(...)` shape, so
/// the caller falls back to a canonical render instead of corrupting a value
/// that is not an assoc cell yet.
pub(in crate::executor) fn assoc_storage_append_element(
    storage: &mut String,
    key: &str,
    value: &str,
) -> bool {
    if storage.len() < 2 || !storage.starts_with('(') || !storage.ends_with(')') {
        return false;
    }
    storage.pop(); // drop the closing ')'
                   // `()` has no entries to separate from; anything longer already carries a
                   // first segment that the new one must be space-delimited from.
    if storage.len() > 1 {
        storage.push(' ');
    }
    storage.push('[');
    push_assoc_key(storage, key);
    storage.push(']');
    storage.push('=');
    push_assoc_storage_value(storage, value);
    storage.push(')');
    true
}

pub(in crate::executor) fn quote_assoc_key(key: &str) -> String {
    if assoc_key_is_plain(key) {
        return key.to_string();
    }
    let mut quoted = String::new();
    push_assoc_storage_value_forced(&mut quoted, key);
    quoted
}

pub(in crate::executor) fn quote_assoc_storage_value(value: &str) -> String {
    if assoc_value_is_plain(value) {
        return value.to_string();
    }
    let mut quoted = String::new();
    push_assoc_storage_value_forced(&mut quoted, value);
    quoted
}

pub(in crate::executor) fn assoc_entries(value: &str) -> Vec<(String, String)> {
    assoc_entries_cached(value).as_ref().clone()
}

/// Content-addressed memo of `assoc_entries_uncached`: the cache key IS the
/// exact storage string, so a hit can only occur when the live value is
/// byte-identical to the parsed one — the memo can never serve a stale
/// parse. Writers feed their freshly rendered string back through
/// `format_assoc_storage`, so a run of `A[k]=v` assignments over a growing
/// array hits the previous write's render instead of re-scanning it
/// (perf: assoc parse was ~244us/call; an OMB-style 256-entry fill paid it
/// per write, O(n^2) overall, 192x slower than GNU assoc.c hash inserts).
pub(crate) fn assoc_entries_cached(value: &str) -> std::sync::Arc<Vec<(String, String)>> {
    let cache = assoc_parse_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(hit) = cache.get(value) {
        return std::sync::Arc::clone(hit);
    }
    drop(cache);
    let parsed = std::sync::Arc::new(assoc_entries_uncached(value));
    let mut cache = assoc_parse_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if cache.len() >= 128 {
        // Size cap: a hit needs a byte-identical key, so dropping entries
        // never changes behavior — the next operation on that array simply
        // re-parses. Keeps a session touching many distinct arrays from
        // growing this without bound.
        cache.clear();
    }
    cache.insert(value.to_string(), std::sync::Arc::clone(&parsed));
    parsed
}

// nested aggregate named by its use sites; an alias would only restate it
#[allow(clippy::type_complexity)]
fn assoc_parse_cache() -> &'static std::sync::Mutex<
    std::collections::HashMap<String, std::sync::Arc<Vec<(String, String)>>>,
> {
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<Vec<(String, String)>>>>,
    > = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// Decode one assoc storage segment. A whole-token ansic segment is
/// the storage quoter form (quote_array_value -> ansic_quote), so it
/// takes the transport-preserving rendered-value decode the indexed
/// side uses, not the stored-element decode: that decode runs the
/// lexer ANSI-C decoder, whose octal escapes come back as lone
/// chars, and a lone registry-zone char is folded a second time by
/// every transport reader downstream (niubash#1312: an assoc value
/// of U+E000 U+E001 read back as a single NUL). Other shapes keep
/// the stored-element decode.
fn unquote_assoc_stored_segment(value: &str) -> String {
    if value.len() > 3 && value.starts_with("$'") && value.ends_with('\'') {
        return crate::executor::decode_rendered_array_value(value);
    }
    unquote_stored_element_value(value)
}

pub(crate) fn assoc_entries_uncached(value: &str) -> Vec<(String, String)> {
    let Some(inner) = value
        .strip_prefix('(')
        .and_then(|value| value.strip_suffix(')'))
    else {
        return Vec::new();
    };

    let parsed: Vec<(String, String)> =
        merge_assoc_subscript_tokens(split_storage_words(inner).collect())
            .into_iter()
            .filter_map(|part| {
                // Storage pairs are `[key]=value`; split at the quote-aware
                // subscript close so a quoted `=` inside a stored key stays in
                // the key (assoc.tests assoc4: ["a]=test1;#a"]="123").
                if let Some((key, value, _)) = assoc_assignment_token(&part) {
                    return Some((
                        unquote_assoc_stored_segment(key),
                        unquote_assoc_stored_segment(value),
                    ));
                }
                let (key, value) = part.split_once('=')?;
                Some((
                    unquote_assoc_stored_segment(key.trim_start_matches('[').trim_end_matches(']')),
                    unquote_assoc_stored_segment(value),
                ))
            })
            .collect();
    // The storage string can carry a transient duplicated segment while an
    // element-write burst runs ahead of its next canonical render (rubash#618):
    // GNU's table holds one binding per key, so fold here rather than let every
    // caller disagree about which binding wins.
    dedupe_assoc_entries(parsed)
}

pub(crate) fn assoc_value_at(value: &str, key: &str) -> Option<String> {
    // Read paths borrow the memoized parse instead of re-scanning the
    // storage string (same content-addressed discipline as writes).
    assoc_entries_cached(value)
        .iter()
        .rev()
        .find_map(|(entry_key, entry_value)| (entry_key == key).then_some(entry_value.clone()))
}

pub(in crate::executor) fn assoc_keys(value: &str, nbuckets: usize) -> Vec<String> {
    let entries = assoc_entries_cached(value);
    bash_assoc_slots(entries.as_slice(), nbuckets)
        .into_iter()
        .map(|(slot, _)| entries[slot].0.clone())
        .collect()
}

/// GNU assoc iteration depends on the table's bucket count, which is fixed
/// at table creation: make_new_assoc_variable uses ASSOC_HASH_BUCKETS=1024
/// (variables.c:2857, assoc.h:28), convert_var_to_assoc uses
/// assoc_create(0)==DEFAULT_HASH_BUCKETS=128 (arrayfunc.c:114-117,
/// hashlib.h:72), and the dynamic vars inherit their source table's size —
/// BASH_CMDS from hashed_filenames (hashcmd.h:24 FILENAME_HASH_BUCKETS=256),
/// BASH_ALIASES from aliases (alias.c:49 ALIAS_HASH_BUCKETS=64)
/// (variables.c:1692,1762). assoc_copy preserves the source count
/// (hashlib.c:174 hash_copy -> hash_create(table->nbuckets)).
pub(crate) fn assoc_nbuckets(env_vars: &crate::shell::var_table::VarTable, name: &str) -> usize {
    match name {
        "BASH_CMDS" => 256,
        "BASH_ALIASES" => 64,
        _ if is_marked_var(env_vars, ASSOC_128_VARS, name) => 128,
        _ => 1024,
    }
}

/// FNV-1 (multiply first, then xor) over `char` bytes, 32 bit — hashlib.c
/// hash_string. On x86 a plain `char` is signed, so bytes >= 0x80 sign-
/// extend before the xor.
pub(crate) fn bash_hash_string(key: &str) -> u32 {
    let mut hash: u32 = 2166136261;
    for byte in key.bytes() {
        hash = hash.wrapping_mul(16777619);
        hash ^= (byte as i8) as i32 as u32;
    }
    hash
}

/// Bash assoc.c / hashlib.c table iteration order: FNV-1 hashed keys into a
/// power-of-two bucket array, head-insertion chains, grow x4 when nentries >=
/// nbuckets * 2 (rehash walks old buckets 0..n and re-inserts each item at its
/// new chain head). Iteration visits bucket 0..n, each chain head to tail. A
/// repeated key keeps its first-insert slot and the last value wins
/// (hash_search replaces data in place). `nbuckets` is the table's creation
/// size — see assoc_nbuckets for the per-source values.
pub(crate) fn bash_assoc_order(
    entries: &[(String, String)],
    nbuckets: usize,
) -> Vec<(usize, (String, String))> {
    bash_assoc_slots(entries, nbuckets)
        .into_iter()
        .map(|(slot, value)| (slot, (entries[slot].0.clone(), entries[value].1.clone())))
        .collect()
}

/// `bash_assoc_order` as `(key entry, value entry)` indices, for callers that
/// want only one side cloned.
fn bash_assoc_slots(entries: &[(String, String)], nbuckets: usize) -> Vec<(usize, usize)> {
    // First occurrence fixes the slot; last occurrence supplies the value.
    let mut first_index: rustc_hash::FxHashMap<&str, usize> =
        rustc_hash::FxHashMap::with_capacity_and_hasher(entries.len(), Default::default());
    let mut last_index = first_index.clone();
    let mut unique: Vec<usize> = Vec::with_capacity(entries.len());
    for (index, (key, _)) in entries.iter().enumerate() {
        if first_index.contains_key(key.as_str()) {
            // A repeated key keeps the slot its first occurrence claimed and
            // only re-points the value, so a slot never moves because a value
            // was rewritten. Storage without repeats — every render today —
            // leaves `last_index` equal to `first_index`.
            last_index.insert(key.as_str(), index);
            continue;
        }
        first_index.insert(key.as_str(), index);
        last_index.insert(key.as_str(), index);
        unique.push(index);
    }

    let mut nbuckets: usize = nbuckets.max(1);
    // Without a regrow the order is just (bucket, newest first), so sort the
    // keys instead of allocating every bucket of the table.
    if unique.len() <= nbuckets * 2 {
        let mut slots: Vec<(usize, usize)> = unique
            .iter()
            .map(|&index| {
                let bucket = bash_hash_string(&entries[index].0) as usize & (nbuckets - 1);
                (bucket, index)
            })
            .collect();
        slots.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        return slots
            .into_iter()
            .map(|(_, index)| (index, last_index[entries[index].0.as_str()]))
            .collect();
    }
    let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); nbuckets];
    for (count, &entry_index) in unique.iter().enumerate() {
        if count >= nbuckets * 2 {
            let mut grown = vec![Vec::new(); nbuckets * 4];
            for old_bucket in &buckets {
                for &item in old_bucket {
                    let bucket = bash_hash_string(&entries[item].0) as usize & (nbuckets * 4 - 1);
                    grown[bucket].insert(0, item);
                }
            }
            buckets = grown;
            nbuckets *= 4;
        }
        let bucket = bash_hash_string(&entries[entry_index].0) as usize & (nbuckets - 1);
        buckets[bucket].insert(0, entry_index);
    }

    buckets
        .into_iter()
        .flatten()
        // The slot keeps its first occurrence's key and position; the value
        // comes from that key's last occurrence.
        .map(|index| (index, last_index[entries[index].0.as_str()]))
        .collect()
}

pub(in crate::executor) fn assoc_hash_ordered_entries(
    value: &str,
    nbuckets: usize,
) -> Vec<(String, String)> {
    bash_assoc_order(&assoc_entries_cached(value), nbuckets)
        .into_iter()
        .map(|(_, entry)| entry)
        .collect()
}

pub(in crate::executor) fn assoc_hash_ordered_values(value: &str, nbuckets: usize) -> Vec<String> {
    bash_assoc_order(&assoc_entries_cached(value), nbuckets)
        .into_iter()
        .map(|(_, (_, entry_value))| entry_value)
        .collect()
}

pub(in crate::executor) fn split_storage_words(value: &str) -> impl Iterator<Item = String> + '_ {
    StorageWordIter {
        input: value,
        offset: 0,
    }
}

/// GNU arrayfunc.c:610 expand_words_no_vars field-splits every indexed
/// compound element's UNQUOTED expansion whitespace (the \x1d9 COMPOUND_
/// EXPANSION_WS_TAG bytes, embedded_mutations expansion_ws_marked), so the
/// tag is a split boundary for indexed arrays. Whitespace that was QUOTED
/// inside the expansion result (the \x1c IFS_GLUE pairs the alternate-rhs
/// walker emits, posixexp2 37) stays glued — `${v:-"a b"}` is ONE element
/// (rubash#212) — exactly like assoc words (arrayfunc.c:652/865
/// expand_assignment_string_to_string never field-splits). Empty fields
/// drop like GNU's field splitting.
pub(in crate::executor) fn split_indexed_tagged_token(
    token: &str,
    ifs: Option<&str>,
) -> Vec<String> {
    // A glued word-expansion product (compound_field_split_transport) keeps
    // its ARRAY_FIELD_SPLIT_MARKER prefix through this re-split: every field
    // regains the prefix so downstream passes treat each field as the
    // word-expansion product it is (issue #198 `[sub]=` re-read protection,
    // arrays.rs append_array_value plain-glob routing — identical tokens to
    // the pre-glue transport, which prefixed every field individually).
    // The U+E309 boundary is the IFS character set the producer split on
    // (None = the default " \t\n"), so a custom IFS (`IFS=:`) re-splits at
    // the tagged `:` separators exactly like GNU expand_words_no_vars
    // field splitting would (arrayfunc.c:610).
    let ifs_chars: &str = match ifs {
        Some(ifs) if !ifs.is_empty() => ifs,
        _ => " \t\n",
    };
    let is_boundary = |ch: char| ifs_chars.contains(ch);
    let tagged = token.starts_with(crate::executor::markers::ARRAY_FIELD_SPLIT_MARKER);
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut chars = token.chars().peekable();
    // The transport prefix is bookkeeping, not field data: consume it up
    // front. Otherwise it sits in `current` when a leading separator fires
    // and the emptiness guard below pushes a spurious marker-only first
    // part, which decodes to a phantom `""` element (rubash#621: GNU
    // subst.c:3142 strips leading IFS whitespace). The post-loop map
    // re-adds the prefix to every part, so skipping here changes no bytes
    // downstream; untagged tokens never enter this branch.
    if tagged {
        chars.next();
    }
    while let Some(ch) = chars.next() {
        // E400 + c is the literal-char escape — user data riding
        // transport; the escaped member never satisfies the E309/IFS_GLUE
        // arms below (rubash#840).
        if ch == crate::executor::markers::LITERAL_CHAR_ESCAPE {
            current.push(ch);
            if let Some(next) = chars.next() {
                current.push(next);
            }
            continue;
        }
        if ch == crate::executor::COMPOUND_EXPANSION_WS_TAG
            && chars.peek().is_some_and(|next| is_boundary(*next))
        {
            chars.next();
            if !current.is_empty() {
                parts.push(std::mem::take(&mut current));
            }
            continue;
        }
        // Quoted whitespace rides as an IFS_GLUE pair — keep it in the
        // current field (the storage unquote pass strips the sentinel).
        if ch == crate::executor::markers::IFS_GLUE {
            current.push(ch);
            if let Some(next) = chars.next() {
                current.push(next);
            }
            continue;
        }
        current.push(ch);
    }
    if !current.is_empty() {
        parts.push(current);
    }
    if tagged {
        parts = parts
            .into_iter()
            .map(|part| {
                // The first part keeps the input's own prefix; later parts
                // (and parts that already carry one) must not double up —
                // the storage loop strips exactly one marker per token.
                if part.starts_with(crate::executor::markers::ARRAY_FIELD_SPLIT_MARKER) {
                    part
                } else {
                    format!(
                        "{}{part}",
                        crate::executor::markers::ARRAY_FIELD_SPLIT_MARKER
                    )
                }
            })
            .collect();
    }
    parts
}

/// Transport one word's unquoted field-split products through the compound
/// assignment value as ONE storage word (GNU arrayfunc.c:557
/// expand_compound_array_assignment defers the split decision to the
/// consumer: an associative target expands each kvpair key/value with NO
/// field splitting — arrayfunc.c:630 assign_assoc_from_kvlist ->
/// expand_subscript_string / expand_assignment_string_to_string — while an
/// indexed target field-splits via expand_words_no_vars, arrayfunc.c:610).
/// The walker cannot know the target, so the quote-wrapped fields are
/// re-joined behind the ARRAY_FIELD_SPLIT_MARKER prefix with the ORIGINAL
/// IFS separator runs between them, each separator character preceded by
/// U+E309: assoc storage glues the tagged pairs into the element word
/// (StorageWordIter) and the assoc decode strips the tags, reconstructing
/// the unsplit expansion result byte-for-byte (custom-IFS separators
/// included: `IFS=:; declare -A v=( $v 3 )` with v='a:b' keys `a:b`);
/// indexed storage re-splits at every tag+IFS-character boundary
/// (split_indexed_tagged_token). Fields are located as verbatim substrings
/// of `value`; a field the splitter rewrote (IFS_GLUE protection, or a
/// raw-byte pair the value carries as U+E000+payload) falls back to a
/// synthetic tag+separator boundary (the live IFS first char, rubash#3102)
/// — identical boundaries for the indexed consumer. An empty field list
/// transports no word — an unquoted expansion producing nothing contributes
/// no element (subst.c:13219).
pub(in crate::executor) fn compound_field_split_transport(
    value: &str,
    fields: Vec<String>,
    separator: &str,
) -> Vec<String> {
    if fields.is_empty() {
        return Vec::new();
    }
    let mut out = String::from(crate::executor::markers::ARRAY_FIELD_SPLIT_MARKER);
    let mut pos = 0usize;
    // Tracking stays true while every field so far was located as a
    // verbatim substring of `value`; the first miss (a field the splitter
    // rewrote, e.g. IFS_GLUE protection or a raw-byte pair the value
    // carries as U+E000+payload) degrades the rest to synthetic
    // tag+separator boundaries — identical boundaries for the indexed
    // consumer (the separator is the live IFS first char, rubash#3102).
    let mut tracking = true;
    // A body was already emitted (a separator needs a leader); empty
    // fields since the last located field, held for the next gap.
    let mut started = false;
    let mut pending: usize = 0;
    // Synthetic fallback for one held/degraded body: tag + the live IFS
    // first char (rubash#3102). The re-splitter only honors a tag
    // boundary when the following char is in IFS, so a hardcoded space
    // glued the fields into one token under a non-whitespace IFS
    // (e.g. IFS=$'\n' with a raw \x1f field: the field holds the raw
    // byte, the value its U+E000 carrier pair, tracking fails, and the
    // synthetic tag+space never split). An empty separator falls back to
    // the historical space (IFS unset already yields " " from the caller).
    let separator_char = separator.chars().next().unwrap_or(' ');
    let synthetic_body = |out: &mut String, started: &mut bool, body: &str| {
        if *started {
            out.push(crate::executor::markers::COMPOUND_EXPANSION_WS_TAG);
            out.push(separator_char);
        }
        out.push_str(body);
        *started = true;
    };
    for field in fields.iter() {
        if field.is_empty() {
            if tracking {
                // An empty field contributes no searchable text, so its
                // `""` body waits for the next located field's gap, which
                // carries every separator surrounding it. GNU keeps empty
                // fields under a non-whitespace IFS (subst.c list_string);
                // the old code emitted a synthetic tag+space here, which
                // the re-splitter only honors under whitespace IFS — off
                // it the `""` glued to its neighbor (`A=($1)` with
                // `a.b..b` stored `b" "`).
                pending += 1;
                continue;
            }
            let body = quote_compound_field_value(field);
            synthetic_body(&mut out, &mut started, &body);
            continue;
        }
        let mut separator: Option<&str> = None;
        if tracking {
            if let Some(offset) = value[pos..].find(field.as_str()) {
                let gap = &value[pos..pos + offset];
                if !gap.contains('"') {
                    separator = Some(gap);
                    pos += offset + field.len();
                } else {
                    tracking = false;
                }
            } else {
                tracking = false;
            }
        }
        match separator {
            Some(gap) => {
                if !gap.is_empty() {
                    // Boundaries between the last emitted body and this
                    // field: one per held empty plus this field's own.
                    let need = pending + usize::from(started);
                    let chars: Vec<char> = gap.chars().collect();
                    if need > 0 && chars.len() >= need {
                        // Faithful distribution in gap order: held empties
                        // take the first separators, this field's boundary
                        // takes the rest (a whitespace run stays a single
                        // collapsing boundary, as before).
                        let mut k = 0usize;
                        if started {
                            out.push(crate::executor::markers::COMPOUND_EXPANSION_WS_TAG);
                            out.push(chars[0]);
                            k = 1;
                        }
                        for _ in 0..pending {
                            out.push_str(&quote_compound_field_value(""));
                            out.push(crate::executor::markers::COMPOUND_EXPANSION_WS_TAG);
                            out.push(chars[k]);
                            k += 1;
                        }
                        while k < chars.len() {
                            out.push(crate::executor::markers::COMPOUND_EXPANSION_WS_TAG);
                            out.push(chars[k]);
                            k += 1;
                        }
                    } else if need > 0 {
                        // A gap shorter than its boundaries: the tracking
                        // assumption failed — synthetic fallback.
                        tracking = false;
                        for _ in 0..pending {
                            let body = quote_compound_field_value("");
                            synthetic_body(&mut out, &mut started, &body);
                        }
                        let body = quote_compound_field_value(field);
                        synthetic_body(&mut out, &mut started, &body);
                        pending = 0;
                        continue;
                    }
                }
                pending = 0;
            }
            None => {
                // Degraded location: flush held empties synthetically,
                // then the historical synthetic separator for this field.
                for _ in 0..pending {
                    let body = quote_compound_field_value("");
                    synthetic_body(&mut out, &mut started, &body);
                }
                pending = 0;
                let body = quote_compound_field_value(field);
                synthetic_body(&mut out, &mut started, &body);
                continue;
            }
        }
        out.push_str(&quote_compound_field_value(field));
        started = true;
    }
    // Trailing held empties (defensive: the splitter drops trailing empty
    // fields, so a located field always flushes — historical synthetic).
    while pending > 0 {
        let body = quote_compound_field_value("");
        synthetic_body(&mut out, &mut started, &body);
        pending -= 1;
    }
    vec![out]
}

struct StorageWordIter<'a> {
    input: &'a str,
    offset: usize,
}

impl Iterator for StorageWordIter<'_> {
    type Item = String;

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(ch) = self.input.get(self.offset..)?.chars().next() {
            if !ch.is_ascii_whitespace() {
                break;
            }
            self.offset += ch.len_utf8();
        }

        let mut word = String::new();
        let mut in_double = false;
        let mut in_single = false;
        let mut escaped = false;
        let mut chars = self.input[self.offset..].char_indices().peekable();
        while let Some((relative, ch)) = chars.next() {
            if escaped {
                word.push(ch);
                escaped = false;
                continue;
            }
            // E400 + c is the literal-char escape — user data riding
            // transport; the escaped member never satisfies the E309 /
            // IFS_GLUE arms below (rubash#840).
            if ch == crate::executor::markers::LITERAL_CHAR_ESCAPE {
                word.push(ch);
                if let Some((_, next)) = chars.next() {
                    word.push(next);
                }
                continue;
            }
            if ch == '\\' && in_double {
                word.push(ch);
                escaped = true;
                continue;
            }
            // GNU parse.y:5368-5397 read_token_word: a backslash outside
            // any quote removes itself and keeps the next char literal. We
            // keep the backslash in the token so pathname_expand_array_token
            // can see it and skip glob expansion (array.tests:245
            // `\*` must stay literal). unquote_storage_value removes it.
            if ch == '\\' && !in_double && !in_single {
                word.push(ch);
                escaped = true;
                continue;
            }
            if ch == '$' && !in_single && !in_double {
                let rest = &self.input[self.offset + relative..];
                if let Some(len) = storage_ansi_c_span_len(&word, rest) {
                    word.push_str(&rest[..len]);
                    // The `$` is already consumed.
                    for _ in 1..rest[..len].chars().count() {
                        chars.next();
                    }
                    continue;
                }
            }
            if ch == '$' && !in_single && matches!(chars.peek(), Some((_, '{'))) {
                // A `${...}` body is one lexical unit: GNU parse_matched_pair
                // scans it with its own nested-pair quote state, so body
                // whitespace never splits a compound-assignment word
                // (array6.sub: ("${a[@]/#/-iname \'}")).
                word.push(ch);
                word.push('{');
                chars.next();
                let rest = &self.input[self.offset + relative + 2..];
                if let Some(scan) = crate::lexer::dolbrace::scan_braced_parameter_body(
                    rest,
                    crate::lexer::dolbrace::BraceContext {
                        outer_double_quote: in_double,
                        posix: false,
                        replacement_context: false,
                        initial_state: crate::lexer::dolbrace::DolbraceState::Param,
                    },
                ) {
                    word.push_str(&rest[..scan.end]);
                    for _ in 0..rest[..scan.end].chars().count() {
                        chars.next();
                    }
                }
                continue;
            }
            // Expansion-produced whitespace the compound walker tagged
            // (embedded_mutations expansion_ws_marked, GNU arrayfunc.c:652
            // expand_assignment_string_to_string never field-splits): glue
            // the marker and its whitespace into the word so assoc kv-pairs
            // keep them; the indexed callers re-split on the marker. The
            // \x1c IFS-protection sentinel takes the same glued form here.
            // So does CTLESC (\x11, markers.rs): GNU quote_string
            // (subst.c:4773) prefixes EVERY character of a quoted string
            // with CTLESC, so a protected character is data, never syntax
            // — dequote_string (subst.c:4807) strips the pairs only at the
            // end. Without this glue a protected `"` toggled the quote
            // state (same rubash#3350 shape as the declare storage twin:
            // the `\x10"..."` transport word's protected `"` closed the
            // wrapper's span and swallowed the element boundary). Keep
            // this twin in lockstep with the declare twin in
            // builtins/declare/storage/words.rs.
            if ch == crate::executor::markers::IFS_GLUE
                || ch == crate::executor::COMPOUND_EXPANSION_WS_TAG
                || ch == crate::executor::markers::CTLESC
            {
                word.push(ch);
                if let Some((_, next)) = chars.next() {
                    word.push(next);
                }
                continue;
            }
            // GNU parse_string_to_word_list re-parses the compound value, so
            // `$(...)`/backtick substitutions are single lexical words —
            // whitespace inside them never splits (array19.sub:
            // declare -a e=$y with y='($(echo Darwin))').
            if ch == '$' && !in_single && matches!(chars.peek(), Some((_, '('))) {
                word.push(ch);
                word.push('(');
                chars.next();
                let rest_offset = self.offset + relative + 2;
                let rest = &self.input[rest_offset..];
                let mut depth = 1usize;
                let mut inner_single = false;
                let mut inner_double = false;
                let mut inner_escaped = false;
                let mut consumed = 0usize;
                for (off, c) in rest.char_indices() {
                    if inner_escaped {
                        inner_escaped = false;
                        continue;
                    }
                    match c {
                        '\\' if !inner_single => inner_escaped = true,
                        '\'' if !inner_double => inner_single = !inner_single,
                        '"' if !inner_single => inner_double = !inner_double,
                        '(' if !inner_single && !inner_double => depth += 1,
                        ')' if !inner_single && !inner_double => {
                            depth -= 1;
                            if depth == 0 {
                                consumed = off + 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                if consumed == 0 {
                    consumed = rest.len();
                }
                word.push_str(&rest[..consumed]);
                for _ in 0..rest[..consumed].chars().count() {
                    chars.next();
                }
                continue;
            }
            if ch == '`' && !in_single {
                word.push(ch);
                loop {
                    match chars.next() {
                        Some((_, '`')) => {
                            word.push('`');
                            break;
                        }
                        Some((_, '\\')) => {
                            word.push('\\');
                            if let Some((_, nc)) = chars.next() {
                                word.push(nc);
                            }
                        }
                        Some((_, c)) => word.push(c),
                        None => break,
                    }
                }
                continue;
            }
            // GNU parse.y:5635-5651 read_token_word under PST_COMPASSIGN: an
            // element-LEADING `[` (token_index == 0, parse.y:5637) consumes
            // the matched `[...]` span into the word via parse_matched_pair
            // (P_ARRAYSUB) — quoted `]`s and the span's spaces are word
            // DATA (strcpy at parse.y:5646), the word continues past the
            // closer, and without a trailing `=` the element is a plain
            // bracket-glob word (expand_words_no_vars does quote removal +
            // pathname expansion with no field splitting, arrayfunc.c:610
            // — `[ empty ]` matches a one-char file, rubash#391).
            if ch == '[' && !in_single && !in_double && word.is_empty() {
                let rest_offset = self.offset + relative;
                let rest = &self.input[rest_offset..];
                // rubash#618: measure the span on the string itself — the old
                // `chars().collect::<Vec<char>>()` of the whole rest made
                // every segment cost O(remaining input), i.e. the parse O(n^2).
                if let Some(end) = crate::lexer::arraysub_span_len_str(rest) {
                    word.push_str(&rest[..end]);
                    // The leading `[` (one byte) was already consumed by the
                    // iterator; advance the walker past the span's remaining
                    // end - 1 bytes.
                    let mut consumed = 1usize;
                    while consumed < end {
                        match chars.next() {
                            Some((_, c)) => consumed += c.len_utf8(),
                            None => break,
                        }
                    }
                    continue;
                }
            }
            // GNU parse.y:5466 read_token_word (syntax.h:90-92 PATTERN_CHAR
            // `@ * + ? !`): under the extglob gate a pattern operator
            // directly before `(` consumes the balanced group into the
            // word via parse_matched_pair — whitespace inside `@(a | b)`
            // never splits a compound-assignment element (rubash#389).
            // Quotes (including the hoisted sentinels below) and
            // backslashes keep the operator inert.
            if !in_single
                && !in_double
                && matches!(ch, '@' | '*' | '+' | '?' | '!')
                && matches!(chars.peek(), Some((_, '(')))
                && crate::lexer::parse_extended_glob()
            {
                word.push(ch);
                chars.next();
                // `relative` points at the pattern operator, so the group's
                // `(` sits at relative + 1 — the walker's span starts there
                // and covers both parens (the `(` itself was just consumed
                // by chars.next(), hence the end - 1 advance below).
                let rest_offset = self.offset + relative + 1;
                let rest: Vec<char> = self.input[rest_offset..].chars().collect();
                if let Some(end) = crate::lexer::extglob_pattern_group_len(&rest, 0) {
                    let consumed: String = rest[..end].iter().collect();
                    word.push_str(&consumed);
                    for _ in 1..end {
                        chars.next();
                    }
                }
                continue;
            }
            // Mirror the declare storage splitter (declare/storage/words.rs):
            // whitespace inside EITHER quote family does not split a
            // compound-assignment word ('a b' stores one element, assoc12
            // "1 2" stays one kvpair key). The assignment hoist's quote
            // carriers are the same operators while they ride the walker
            // output (expand_assignment_value_hoisting hoists `'`->E307,
            // `"`->E302): GNU read_token_word keeps `x'y z'w` ONE word
            // (parse.y:5419-5436), so a hoisted span must not split here
            // either — splitting it broke adjacency and re-joined the parts
            // with a synthetic space (`('a b'"$x")` became two storage
            // words, rubash#295).
            if (ch == '\'' || ch == crate::executor::markers::ASSIGN_HOISTED_SQUOTE) && !in_double {
                in_single = !in_single;
                word.push(ch);
                continue;
            }
            if (ch == '"' || ch == crate::executor::markers::ASSIGN_DATA_DQUOTE) && !in_single {
                in_double = !in_double;
                word.push(ch);
                continue;
            }
            if ch.is_ascii_whitespace() && !in_double && !in_single {
                self.offset += relative + ch.len_utf8();
                return Some(word);
            }
            word.push(ch);
        }
        self.offset = self.input.len();
        (!word.is_empty()).then_some(word)
    }
}

pub(in crate::executor) fn unquote_storage_value(value: &str) -> String {
    // GNU arrayfunc.c assign_compound_array_list runs each raw compound word
    // through the same quote removal as an ordinary word, so a dollar-single-quote
    // element value is ANSI-C decoded here. unicode1.sub's C_UTF_8 table is 1318
    // octal-escape elements, and without this branch the whole table collapsed
    // into one literal element (intl: Failed 1 of 1).
    // The lexer decoder owns the >=0x80 owner-marker contract, so it is not
    // re-implemented with char::from_u32 here.
    if let Some(inner) = value
        .strip_prefix("$'")
        .and_then(|value| value.strip_suffix('\''))
    {
        // Tag decoded quotes with E010/E011 markers so subsequent quote
        // removal (unquote_storage_value on the stored token) can tell
        // data quotes from syntax quotes. Without this, `$'a"b'` decodes
        // to `a"b` and the bare `"` is stripped as a quote operator
        // (issue #109: x=($'a"b') stored "ab" instead of "a\"b").
        let decoded = crate::lexer::decode_ansi_c_quoted(inner);
        return crate::lexer::escape_decoded_ansi_c_quotes(&decoded);
    }

    fn restore_quote_markers(value: &str) -> String {
        // The registry-zone sentinels restore in ONE E400-aware scan: a
        // typed `$'\uE0xx'`/`$'\uE3xx'` arrives as the escaped member of
        // an E400 literal-char pair and is user data — only BARE carriers
        // decode, and the pair rides through (rubash#840). C0 carriers
        // stay plain replaces — typed C0 bytes never arrive bare (they
        // ride raw-byte marker pairs).
        crate::executor::markers::restore_bare_sentinels(
            &value
                .replace(DATA_DOLLAR, "$")
                .replace(crate::executor::markers::DATA_BACKTICK, "`")
                .replace(crate::executor::markers::DATA_SQUOTE, "'")
                .replace(crate::executor::markers::DATA_BACKSLASH, "\\")
                // The \x1c expansion-whitespace tag (embedded_mutations
                // expansion_ws_marked) marks the whitespace itself as
                // data; strip the tag and keep the character it protected.
                .replace(
                    [
                        crate::executor::markers::IFS_GLUE,
                        crate::executor::markers::PARAM_NAME_END_MARKER,
                    ],
                    "",
                ),
            // Expansion-result protection carriers (GNU subst.c:11862
            // add_quoted_string port of the preserve walker) decode after
            // the quote removal so no earlier pass read their
            // backslash/$/backtick/quote data as syntax (rubash#295).
            &[
                (crate::executor::markers::COMPOUND_EXPANSION_WS_TAG, ""),
                (crate::executor::markers::ANSI_C_QUOTE_MARKER, "'"),
                (crate::executor::markers::ANSI_C_DQUOTE_MARKER, "\""),
                (crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH, "\\"),
                (crate::executor::markers::ASSIGN_SQ_DOLLAR, "$"),
                (crate::executor::markers::ASSIGN_SQ_BACKTICK, "`"),
                (crate::executor::markers::ASSIGN_SQ_BACKSLASH, "\\"),
                (crate::executor::markers::ASSIGN_EXPANSION_DQUOTE, "\""),
                (crate::executor::markers::ASSIGN_EXPANSION_SQUOTE, "'"),
            ],
        )
    }

    if value == "\\\"\\" {
        return "\"\"".to_string();
    }

    if let Some(inner) = value
        .strip_prefix("$'")
        .and_then(|value| value.strip_suffix('\''))
    {
        // quote_array_value -> ansic_quote (arrays/storage.rs) emits the
        // dollar-single-quoted form for an element value holding a
        // non-printing character, using the same ANSI-C escape grammar as a
        // shell dollar-single-quoted word. decode_ansi_c_quoted is exactly
        // its inverse. No marker restore is needed: ansic_quote
        // octal-escapes every byte below 0x20 instead of substituting one
        // of the marker characters, so a marker byte can never appear
        // inside the quoted span.
        return crate::lexer::ansi::decode_ansi_c_quoted(inner);
    }
    if let Some(inner) = value
        .strip_prefix('\'')
        .and_then(|value| value.strip_suffix('\''))
    {
        // `'\''` is a quote the compound walk wrote as data.
        return restore_quote_markers(&inner.replace(r"'\''", "'"));
    }

    let Some(inner) = value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
    else {
        // A bare storage value still carries the ANSI-C quote markers: a
        // value that the lexer decoded from $'...' reaches this fallthrough
        // without quote delimiters of its own, so the PUA markers must come
        // back as ' and ". The C0 markers (U+0014/17/1A/1F) are
        // deliberately NOT restored here -- on this path they are
        // indistinguishable from genuine data bytes that ANSI-C decoding
        // produced ($'\027' is a real U+0017), and restoring them corrupted
        // those values. The quoted paths above keep the full
        // restore_quote_markers because there the C0 bytes are
        // unambiguously walker markers.
        //
        // GNU parse.y:5368-5397 read_token_word: a backslash outside any
        // quote removes itself and keeps the next char literal. Raw-byte
        // marker pairs (U+E000 + U+E0xx) must be preserved through storage
        // and retrieval so that carrier bytes survive the expansion path
        // (unicode1.sub nameref + assoc: EChar len=0, %q=''). The markers
        // are decoded at the final output stage (echo/printf) by
        // shift_echo_builtins.rs.
        let sentinel = crate::executor::substitution_metadata::RAW_BYTE_MARKER_ESCAPE;
        let marker_first = crate::executor::substitution_metadata::RAW_BYTE_MARKER_FIRST;
        let marker_last = crate::executor::substitution_metadata::RAW_BYTE_MARKER_LAST;
        let mut decoded = String::new();
        let mut chars = value.chars().peekable();
        let mut escaped = false;
        while let Some(ch) = chars.next() {
            if escaped {
                decoded.push(ch);
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            if ch as u32 == sentinel {
                if let Some(&next) = chars.peek() {
                    if (marker_first..=marker_last).contains(&(next as u32)) {
                        // Preserve raw-byte marker pair for the expansion
                        // path to decode at output time.
                        decoded.push(ch);
                        decoded.push(next);
                        chars.next();
                        continue;
                    }
                }
            }
            decoded.push(ch);
        }
        // Do NOT restore E010/E011 markers here: they tag data quotes
        // from ANSI-C decoding that must survive remove_shell_quotes.
        // The markers are restored to actual quotes at output time.
        // \x1c is the expansion-whitespace tag (expansion_ws_marked): the
        // whitespace it precedes is data, the tag itself is not. The
        // registry-zone sentinels restore in one E400-aware scan so a
        // typed `$'\uE3xx'` riding an E400 pair survives as user data —
        // only BARE carriers decode (rubash#840).
        return crate::executor::markers::restore_bare_sentinels(
            &decoded.replace(
                [
                    crate::executor::markers::IFS_GLUE,
                    crate::executor::markers::PARAM_NAME_END_MARKER,
                ],
                "",
            ),
            &[
                (crate::executor::markers::COMPOUND_EXPANSION_WS_TAG, ""),
                (crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH, "\\"),
                (crate::executor::markers::ASSIGN_SQ_DOLLAR, "$"),
                (crate::executor::markers::ASSIGN_SQ_BACKTICK, "`"),
                (crate::executor::markers::ASSIGN_SQ_BACKSLASH, "\\"),
                (crate::executor::markers::ASSIGN_EXPANSION_DQUOTE, "\""),
                (crate::executor::markers::ASSIGN_EXPANSION_SQUOTE, "'"),
            ],
        );
    };

    let mut unquoted = String::new();
    let mut escaped = false;
    for ch in inner.chars() {
        if escaped {
            if !matches!(ch, '$' | '`' | '"' | '\\' | '\n') {
                unquoted.push('\\');
            }
            unquoted.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else {
            unquoted.push(ch);
        }
    }
    if escaped {
        unquoted.push('\\');
    }
    if unquoted == "\\\"\\" {
        return "\"\"".to_string();
    }
    restore_quote_markers(&unquoted)
}

/// Storage-mirror parse of one rendered element (key or value). The mirror
/// string is rendered from FINAL cell values (quote_array_element_value /
/// quote_assoc_storage_value), so a whole-token `$'...'` element is an
/// ansic_quote rendering and decodes PLAIN — the inverse the second `$'`
/// arm of `unquote_storage_value` documents for exactly this roundtrip.
/// Routing a stored element through that function's first `$'` arm instead
/// returns the ANSI-C *transport* form (E010/E011 quote markers, CTLESC
/// pairs, and a U+E401 ANSI_C_IFS_GUARD before every decoded blank), which
/// is only correct for a SOURCE token that still faces a second
/// quote-removal pass (issue #109). Read back as a stored value, the
/// carriers leaked into `"${a[@]}"` expansions and disagreed with the
/// typed cell (rubash#1505: cell `a b\nc` vs mirror parse
/// `a\u{e401} b\u{e401}\nc`). Every other element form keeps the shared
/// `unquote_storage_value` decode.
pub(in crate::executor) fn unquote_stored_element_value(value: &str) -> String {
    if let Some(inner) = value
        .strip_prefix("$'")
        .and_then(|value| value.strip_suffix('\''))
    {
        return crate::lexer::decode_ansi_c_quoted(inner);
    }
    unquote_storage_value(value)
}

pub(in crate::executor) fn quote_compound_field_value(value: &str) -> String {
    quote_array_value(value)
}

#[cfg(test)]
mod assoc_storage_tests {
    use super::*;

    /// The append fast lane (rubash#618) must stay byte-identical to a full
    /// `format_assoc_storage` render: readers re-parse the mirror string, so a
    /// divergence would be a silent value/key mismatch. Pin the contract over
    /// the quoting classes the quoters distinguish (plain, whitespace, quote,
    /// backslash, `]`, `` ` ``, `$`, empty).
    #[test]
    fn append_element_matches_full_render() {
        let keys = [
            "k0", "a b", "a'b", "a\"b", "a\\b", "a]b", "a`b", "a$b", "", "a=b",
        ];
        let values = ["v0", "x y", "x'y", "x\"y", "x\\y", "x]y", "x`y", "x$y", ""];
        for key in keys {
            for value in values {
                let mut appended = String::from("([first]=1)");
                assert!(assoc_storage_append_element(&mut appended, key, value));
                let mut entries = vec![("first".to_string(), "1".to_string())];
                entries.push((key.to_string(), value.to_string()));
                assert_eq!(
                    appended,
                    format_assoc_storage(entries),
                    "append vs render for key={key:?} value={value:?}"
                );
            }
        }
        // Empty cell: `()` grows to a single segment with no leading space.
        let mut empty = String::from("()");
        assert!(assoc_storage_append_element(&mut empty, "k", "v"));
        assert_eq!(empty, "([k]=v)");
        // Non-cell shapes are refused so the caller falls back to the render.
        let mut scalar = String::from("plain");
        assert!(!assoc_storage_append_element(&mut scalar, "k", "v"));
        assert_eq!(scalar, "plain");
    }

    /// The appended mirror must parse back to the exact (key, value) pair —
    /// quoting that the parse step would fold differently would corrupt the
    /// key set the typed cell syncs from.
    #[test]
    fn append_element_round_trips_through_parse() {
        for (key, value) in [
            ("k$i", "v0"),
            ("a b", "x y"),
            ("a]b", "x]y"),
            ("a`b", "x$y"),
            ("", ""),
        ] {
            let mut storage = String::from("()");
            assert!(assoc_storage_append_element(&mut storage, key, value));
            let parsed = assoc_entries(&storage);
            assert_eq!(parsed, vec![(key.to_string(), value.to_string())]);
        }
    }
}
