use super::*;

/// Hoist raw `"` quote DATA to `marker` before assignment expansion, but
/// leave the quotes inside a `${...}` body alone: those are quoting
/// operators owned by the parameter-expansion pipeline downstream (the
/// patsub replacement scanner mark_patsub_replacement_quotes consumes them,
/// exactly as it does on the echo path). Quote removal keeps `${...}`
/// bodies lexically intact (copy_braced_parameter_unquoted), and
/// single-quoted segment data can never contain a raw `${` (the lexer
/// protects those dollars as \x1f), so a plain `${` here is always a real
/// expansion body (array6.sub: a2=("${a[@]/#/"-iname '"}")).
/// Replace `"` with `marker` but skip a `"` preceded by a backslash (`\"`),
/// which is element-level data in a compound array assignment (unicode1.sub
/// `[0x0022]=\"` must stay `\"`, not become `\<marker>`).
fn replace_unescaped_double_quotes(value: &str, marker: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            out.push(ch);
            if let Some(next) = chars.next() {
                out.push(next);
            }
            continue;
        }
        if ch == '"' {
            out.push_str(marker);
        } else {
            out.push(ch);
        }
    }
    out
}

pub(in crate::executor) fn hoist_data_double_quotes(value: &str, marker: &str) -> String {
    // Simple fast path: no `${...}`, no `$'...'`, no `$(...)`, no backtick —
    // just replace all ". We must skip these constructs because a " inside
    // them is not outer-word data:
    //   * $'...' (ANSI-C quotes): a " inside is data, and hoisting it
    //     corrupts the ANSI-C decode (issue #109: x=($'a"b') stored "ab"
    //     instead of "a\"b").
    //   * $(...) and `...` (command substitution): a " inside is syntax for
    //     the nested parse (GNU parse.y:4451 parse_comsub re-parses the body
    //     with its own quote state). Hoisting it turns the inner quote into
    //     literal data (issue #119: `echo "x=[$(echo "y")]"` printed
    //     `x=["y"]` instead of `x=[y]`).
    // A backslash-escaped `\"` is element-level data, not a syntax quote:
    // hoisting it corrupts compound array elements like `[0x0022]=\"`
    // (unicode1.sub) by turning `\"` into `\<marker>`, which the storage
    // tokenizer mis-parses. Skip a `"` preceded by a backslash.
    if !value.contains("${")
        && !value.contains("$'")
        && !value.contains("$(")
        && !value.contains('`')
    {
        return replace_unescaped_double_quotes(value, marker);
    }
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    loop {
        // Find the nearest of "${", "$'", "$(", or "`"
        let pos = ["${", "$'", "$(", "`"]
            .iter()
            .filter_map(|needle| rest.find(needle))
            .min();
        let Some(pos) = pos else {
            out.push_str(&replace_unescaped_double_quotes(rest, marker));
            return out;
        };
        // Replace " in the segment before the special construct
        out.push_str(&replace_unescaped_double_quotes(&rest[..pos], marker));
        if rest[pos..].starts_with("${") {
            let body_start = pos + 2;
            match matching_parameter_brace(&rest[body_start..]) {
                Some(close) => {
                    out.push_str(&rest[pos..body_start + close + 1]);
                    rest = &rest[body_start + close + 1..];
                }
                None => {
                    out.push_str(&rest[pos..]);
                    return out;
                }
            }
        } else if rest[pos..].starts_with("$(") {
            // Command substitution: the body's own quote state governs the
            // closing paren (GNU parse.y:4451 parse_comsub), so reuse the
            // storage-level collector — it already tracks quotes, comments,
            // heredocs and case-pattern parens. It consumes through the
            // closing `)`, so the remaining length locates the span; on
            // unterminated input the whole rest is consumed.
            let body = &rest[pos + 2..];
            let mut chars = body.chars().peekable();
            let _ =
                collect_command_substitution_source(&mut chars, &std::collections::HashMap::new());
            let remaining: usize = chars.map(|ch| ch.len_utf8()).sum();
            let consumed = body.len() - remaining;
            let end = pos + 2 + consumed;
            out.push_str(&rest[pos..end]);
            rest = &rest[end..];
        } else if rest[pos..].starts_with("$'") {
            // $'...' ANSI-C quote: skip through the closing ' (`\'` is data)
            match crate::executor::expand_word::ansi_c_literal_end(&rest.as_bytes()[pos..]) {
                Some(close) => {
                    out.push_str(&rest[pos..=pos + close]);
                    rest = &rest[pos + close + 1..];
                }
                None => {
                    // Unterminated $'...: keep the rest verbatim
                    out.push_str(&rest[pos..]);
                    return out;
                }
            }
        } else {
            // Backtick command substitution: skip to the next unescaped `.
            let body_start = pos + 1;
            let mut escaped = false;
            let mut close = None;
            for (offset, ch) in rest[body_start..].char_indices() {
                if escaped {
                    escaped = false;
                    continue;
                }
                if ch == '\\' {
                    escaped = true;
                } else if ch == '`' {
                    close = Some(offset);
                    break;
                }
            }
            match close {
                Some(close) => {
                    out.push_str(&rest[pos..body_start + close + 1]);
                    rest = &rest[body_start + close + 1..];
                }
                None => {
                    out.push_str(&rest[pos..]);
                    return out;
                }
            }
        }
    }
}

/// Hoist raw `'` quote DATA to `marker` before compound-assignment expansion.
/// GNU arrayfunc.c:581 `parse_string_to_word_list` splits the compound
/// assignment into words with the shell parser, preserving the W_QUOTED flag
/// on each word. The expansion pass (`expand_words_no_vars`) then expands
/// each word individually. Rubash expands the entire compound body as one
/// string via `expand_embedded_parameters_mut`, which performs quote removal
/// — consuming `'` delimiters and outputting their content bare. That
/// destroys single-quote word grouping: `foo=('a b' 1 "$v1" 2)` loses the
/// `'a b'` boundary and `a b` splits into two words. Hoisting `'` to a
/// sentinel before expansion (and restoring after) preserves the boundary
/// exactly as `hoist_data_double_quotes` does for `"`.
///
/// `$'...'` ANSI-C quotes use `'` as delimiters; those must NOT be hoisted
/// or the construct breaks (assoc15.sub: `[$'\001']=$'\001\001\001\001'`).
/// `${...}` bodies are also preserved verbatim, matching
/// `hoist_data_double_quotes`.
/// Sentinels for expansion-trigger characters inside a hoisted `'...'`
/// span (GNU W_QUOTED - the span content never expands). Restored by the
/// same callers that restore the quote `marker`.
pub(in crate::executor) const SQ_DOLLAR_DATA: &str = crate::executor::markers::ASSIGN_SQ_DOLLAR_STR;
pub(in crate::executor) const SQ_BACKTICK_DATA: &str =
    crate::executor::markers::ASSIGN_SQ_BACKTICK_STR;
pub(in crate::executor) const SQ_BACKSLASH_DATA: &str =
    crate::executor::markers::ASSIGN_SQ_BACKSLASH_STR;

pub(in crate::executor) fn restore_sq_content_markers(value: String) -> String {
    // Registry-zone sentinels: a typed `$'\uE30A'`..`$'\uE30C'` arrives as
    // the escaped member of an E400 pair and is user data — only BARE
    // carriers restore (rubash#840).
    crate::executor::markers::restore_bare_sentinels(
        &value,
        &[
            (crate::executor::markers::ASSIGN_SQ_DOLLAR, "$"),
            (crate::executor::markers::ASSIGN_SQ_BACKTICK, "`"),
            (crate::executor::markers::ASSIGN_SQ_BACKSLASH, "\\"),
        ],
    )
}

pub(in crate::executor) fn hoist_data_single_quotes(value: &str, marker: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let chars_vec: Vec<(usize, char)> = value.char_indices().collect();
    let mut idx = 0;
    let mut in_span = false;
    // rubash#733: hoist_data_double_quotes runs before this function, so a
    // `'` inside a "..." region arrives with the quotes already replaced by
    // the ASSIGN_DATA_DQUOTE (\u{E302}) sentinel. Track the sentinel as
    // double-quote state: a `'` there is data (GNU parse.y:5305
    // read_token_word never opens single-quote state inside "..."), not a
    // span delimiter. Without this, the `'` in `("it's" '$h')` opened a
    // span that closed at the `'` before `$h`, leaving `$h` unquoted (and
    // the span swallowed the `"`-quoted `$h` in the `"$h"` variant).
    let mut in_double = false;
    const DQ_SENTINEL: char = crate::executor::markers::ASSIGN_DATA_DQUOTE;
    while idx < chars_vec.len() {
        let (_, ch) = chars_vec[idx];
        // A double-quote sentinel outside a single-quoted span toggles the
        // double-quote state; inside a span it is plain data.
        if !in_span && ch == DQ_SENTINEL {
            in_double = !in_double;
            out.push(ch);
            idx += 1;
            continue;
        }
        // Inside a hoisted '...' span everything is literal data (GNU
        // arrayfunc.c:581 parse_string_to_word_list marks the whole word
        // W_QUOTED; subst.c:11881-11886 case '\'' -> add_quoted_string ->
        // quote_string CTLESC-protects the span, so expand_words_no_vars
        // never sees live `${...}`/`$'...'` syntax inside it). The
        // construct skips below must therefore fire only OUTSIDE a span:
        // taking them inside hoisted `'${@}'` verbatim (rubash#303) left a
        // live `${@}` that the walker expanded — GNU stores the literal
        // text `${@}` (`A=('${@}')` is one element `${@}`; likewise
        // `'a${v}b'`, `'${v:-y}'`, `'${*}'`, `'${#}'`). Inside the span the
        // in_span arm below already carries the `$` as SQ_DOLLAR_DATA, and
        // a `'` after a `$` simply closes the span (parse.y:5419
        // parse_matched_pair: no escapes inside '...').
        if !in_span && ch == '$' && idx + 1 < chars_vec.len() && chars_vec[idx + 1].1 == '\'' {
            out.push('$');
            out.push('\'');
            idx += 2;
            while idx < chars_vec.len() {
                let (_, c) = chars_vec[idx];
                if c == '\\' && idx + 1 < chars_vec.len() {
                    out.push(c);
                    out.push(chars_vec[idx + 1].1);
                    idx += 2;
                    continue;
                }
                out.push(c);
                if c == '\'' {
                    idx += 1;
                    break;
                }
                idx += 1;
            }
            continue;
        }
        // Skip ${...} bodies OUTSIDE single quotes: there they are live
        // parameter syntax whose quotes belong to the expansion.
        if !in_span && ch == '$' && idx + 1 < chars_vec.len() && chars_vec[idx + 1].1 == '{' {
            let body_start = chars_vec[idx + 1].0 + 1;
            if let Some(close) = matching_parameter_brace(&value[body_start..]) {
                out.push_str(&value[chars_vec[idx].0..body_start + close + 1]);
                idx = chars_vec
                    .iter()
                    .position(|(offset, _)| *offset > body_start + close)
                    .unwrap_or(chars_vec.len());
                continue;
            }
        }
        if ch == '\'' && !in_double {
            out.push_str(marker);
            in_span = !in_span;
        } else if in_span {
            // GNU parse_string_to_word_list (arrayfunc.c:581) marks the
            // whole '...' word W_QUOTED, so the expansion pass never sees
            // the span's `$`/backtick/`\` - hoisting only the
            // delimiters would still let '$xtra' expand (assoc12.sub).
            // Carry the inner expansion triggers to sentinels too; the
            // caller restores them alongside the quote marker.
            match ch {
                '$' => out.push_str(SQ_DOLLAR_DATA),
                '`' => out.push_str(SQ_BACKTICK_DATA),
                '\\' => out.push_str(SQ_BACKSLASH_DATA),
                _ => out.push(ch),
            }
        } else {
            out.push(ch);
        }
        idx += 1;
    }
    out
}

/// Hoist `\\` (escaped backslash) to `marker` before compound-assignment
/// expansion. GNU arrayfunc.c:581 `parse_string_to_word_list` splits the
/// compound body into words FIRST, then `expand_words_no_vars` expands each
/// word individually — so `\\` is a standalone word that produces `\`.
/// Rubash expands the whole body as one string via
/// `expand_embedded_parameters_mut`, which turns `\\` into `\`; the remaining
/// `\` then escapes the following space in `split_storage_words`, merging
/// `\\ 5` into ` 5` instead of two words `\` and `5` (assoc11.sub line 30).
/// Hoisting `\\` to a sentinel before expansion preserves it for
/// `split_storage_words` to handle correctly.
/// `${...}` and `$'...'` bodies are skipped (their backslashes are syntax).
pub(in crate::executor) fn hoist_data_backslashes(value: &str, marker: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let chars: Vec<(usize, char)> = value.char_indices().collect();
    let mut idx = 0;
    while idx < chars.len() {
        let (_, ch) = chars[idx];
        // Skip $'...' ANSI-C quote bodies
        if ch == '$' && idx + 1 < chars.len() && chars[idx + 1].1 == '\'' {
            out.push('$');
            out.push('\'');
            idx += 2;
            while idx < chars.len() {
                let (_, c) = chars[idx];
                if c == '\\' && idx + 1 < chars.len() {
                    out.push(c);
                    out.push(chars[idx + 1].1);
                    idx += 2;
                    continue;
                }
                out.push(c);
                if c == '\'' {
                    idx += 1;
                    break;
                }
                idx += 1;
            }
            continue;
        }
        // Skip ${...} bodies
        if ch == '$' && idx + 1 < chars.len() && chars[idx + 1].1 == '{' {
            let body_start = chars[idx + 1].0 + 1;
            if let Some(close) = matching_parameter_brace(&value[body_start..]) {
                out.push_str(&value[chars[idx].0..body_start + close + 1]);
                idx = chars
                    .iter()
                    .position(|(offset, _)| *offset > body_start + close)
                    .unwrap_or(chars.len());
                continue;
            }
        }
        // Hoist \\ (escaped backslash) to sentinel
        if ch == '\\' && idx + 1 < chars.len() && chars[idx + 1].1 == '\\' {
            out.push_str(marker);
            idx += 2;
            continue;
        }
        out.push(ch);
        idx += 1;
    }
    out
}
