use super::*;
use crate::executor::markers::DATA_DOLLAR;

mod assoc_storage;
use assoc_storage::*;
pub(in crate::executor) use assoc_storage::{
    assoc_hash_ordered_entries, assoc_hash_ordered_values, assoc_storage_append_element,
    fold_assoc_storage, format_assoc_storage, quote_assoc_key, quote_assoc_storage_value,
};
pub(crate) use assoc_storage::{
    assoc_nbuckets, bash_assoc_order, bash_hash_string, dedupe_assoc_entries,
};

mod storage_words;
pub(in crate::executor) use storage_words::{
    compound_field_split_transport, quote_compound_field_value, split_indexed_tagged_token,
    split_storage_words, unquote_storage_value, unquote_stored_element_value,
};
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
