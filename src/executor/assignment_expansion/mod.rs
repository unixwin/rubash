use super::arrays::{array_read_rhs, ArrayRead};
use super::*;
use crate::executor::embedded_mutations::collect_command_substitution_source;
use crate::executor::markers::{
    ASSIGN_DATA_DQUOTE, ASSIGN_HOISTED_SQUOTE, DATA_DOLLAR, STORAGE_WORD_PREFIX,
};
use crate::lexer::dolbrace::{BraceContext, DolbraceState};

mod braced_typed;
mod compound;
mod fast_rhs;
mod scan_helpers;

#[allow(unused_imports)]
use scan_helpers::*;
#[allow(unused_imports)]
pub(in crate::executor) use scan_helpers::{
    decode_compound_expansion_carriers, split_compound_element_words,
    split_requoted_hoisted_compound_word, token_has_hoisted_quote_carriers,
};

/// Hoisted data-quote sentinels: expand_assignment_value_inner lifts the
/// lexer's \x17/\x18 escaped-quote carriers out of the embedded-parameter
/// walker so they are not re-read as quote syntax (subst.c:4692
/// dequote_escapes keeps CTLESC-escaped quotes as data). The embedded
/// walker still tracks DATA_DOUBLE_QUOTE as a "..." region boundary for
/// its in_double state so `$'` inside it stays literal (issue #109).
pub(in crate::executor) const DATA_DOUBLE_QUOTE: &str =
    crate::executor::markers::ASSIGN_DATA_DQUOTE_STR;
/// Whitelist bytes needing no expansion on an assignment RHS (#609).
pub(in crate::executor) const FAST_RHS_LITERAL: &[u8] = b"_-@%+=:,./-";

/// Whether `value` holds a carrier that only the general copy decodes. The
/// first test looks for their lead bytes in whole blocks, without an early
/// exit, so the compiler can vectorize it.
pub(in crate::executor) fn holds_ifs_carrier(value: &str) -> bool {
    let lead = |b: u8| (b == markers::IFS_GLUE as u8) | (b == 0xee);
    value
        .as_bytes()
        .chunks(64)
        .any(|block| block.iter().fold(false, |hit, &b| hit | lead(b)))
        && value.contains([markers::IFS_GLUE, markers::ANSI_C_IFS_GUARD])
}

/// The cooked token of a quoted word holds its source text and nothing but
/// word-boundary carriers beside it.
pub(in crate::executor) fn cooked_is_source_text(cooked: &str, source: &str) -> bool {
    let visible = |c: &char| matches!(c, ' '..='~' | '\n' | '\t');
    cooked.chars().filter(visible).eq(source.chars())
}

pub(in crate::executor) enum FastPlainRhs<'a> {
    Literal(&'a str),
    Var(&'a str),
    /// `${a[s]}` and its length/default shapes (arrays/plain_read.rs).
    Array(ArrayRead<'a>),
    Indirect(&'a str),
    IndirectIndexed(&'a str, i64),
}

fn parse_fast_non_octal_index(sub: &str) -> Option<i64> {
    let bytes = sub.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    if bytes.len() > 1 && bytes[0] == b'0' {
        return None;
    }
    if !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    sub.parse::<i64>().ok()
}

fn classify_fast_indirect_body<'a>(indirect: &'a str) -> Option<FastPlainRhs<'a>> {
    if is_shell_name(indirect) && !matches!(indirect, "RANDOM" | "SRANDOM" | "PIPESTATUS") {
        return Some(FastPlainRhs::Indirect(indirect));
    }
    let (base, rest) = indirect.split_once('[')?;
    let sub = rest.strip_suffix(']')?;
    if !is_shell_name(base) || matches!(base, "RANDOM" | "SRANDOM" | "PIPESTATUS") {
        return None;
    }
    let index = parse_fast_non_octal_index(sub)?;
    Some(FastPlainRhs::IndirectIndexed(base, index))
}

/// Classify a plain scalar assignment RHS (`name=literal`, `name=$var`,
/// `name=${var}`, `name="$var"`, `name=${!ref}`, `name="${!ref}"`,
/// `name=${!arr[0]}`, or `name="${!arr[0]}"`) without reading or allocating.
pub(in crate::executor) fn classify_fast_plain_scalar_rhs<'a>(
    value: &'a str,
    raw: Option<&'a str>,
) -> Option<FastPlainRhs<'a>> {
    let raw = raw?;
    if let Some(read) = array_read_rhs(value, raw) {
        return Some(FastPlainRhs::Array(read));
    }
    if value == raw {
        if let Some(inner) = raw.strip_prefix("${").and_then(|r| r.strip_suffix('}')) {
            if is_shell_name(inner) && !matches!(inner, "RANDOM" | "SRANDOM") {
                return Some(FastPlainRhs::Var(inner));
            }
            if let Some(indirect) = inner.strip_prefix('!') {
                return classify_fast_indirect_body(indirect);
            }
        }
        if raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || FAST_RHS_LITERAL.contains(&b))
        {
            return Some(FastPlainRhs::Literal(raw));
        }
        let name = raw.strip_prefix('$')?;
        if is_shell_name(name) && !matches!(name, "RANDOM" | "SRANDOM") {
            return Some(FastPlainRhs::Var(name));
        }
        return None;
    }
    if let Some(indirect) = raw
        .strip_prefix("\"${!")
        .and_then(|r| r.strip_suffix("}\""))
    {
        let stripped_value = value
            .strip_prefix(markers::QUOTED_WORD_VALUE_PREFIX_STR)
            .or_else(|| value.strip_prefix(STORAGE_WORD_PREFIX));
        if stripped_value == Some(&raw[1..raw.len() - 1]) {
            return classify_fast_indirect_body(indirect);
        }
    }
    let src = raw.strip_prefix("\"$")?.strip_suffix('"')?;
    let tail = value.strip_prefix(markers::QUOTED_WORD_VALUE_PREFIX_STR)?;
    let inner = tail
        .strip_prefix('$')?
        .strip_suffix(markers::PARAM_NAME_END_MARKER_STR)?;
    if inner != src || !is_shell_name(src) || matches!(src, "RANDOM" | "SRANDOM") {
        return None;
    }
    Some(FastPlainRhs::Var(src))
}
#[derive(Debug, Eq, PartialEq)]
pub(in crate::executor) struct AssignmentExpansionResult {
    pub(in crate::executor) value: String,
    pub(in crate::executor) substitution_status: Option<i32>,
    pub(in crate::executor) arithmetic_error: bool,
    pub(in crate::executor) arithmetic_nonfatal_error: bool,
}

/// One parsed element operator of a quoted `"${a[@]#pat}"` /
/// `"${a[@]^}"` word inside a compound array assignment — the forms GNU
/// maps over every element (subst.c:5777 array_remove_pattern, array.c:449
/// array_modcase), so each element becomes one compound-assignment word
/// instead of the generic expander's single joined string.
pub(super) enum QuotedAtOperator<'a> {
    PatternRemoval {
        var_name: &'a str,
        pattern: String,
        operation: PatternRemoval,
    },
    CaseMod {
        var_name: &'a str,
        operation: CaseMod,
        pattern: String,
    },
}

impl QuotedAtOperator<'_> {
    pub(super) fn var_name(&self) -> &str {
        match self {
            QuotedAtOperator::PatternRemoval { var_name, .. }
            | QuotedAtOperator::CaseMod { var_name, .. } => var_name,
        }
    }
}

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

/// The RUBASH_DBG_AAV debug switch is fixed for the process lifetime, so
/// read it once (same contract as trace_stdio_write's cached switch in
/// shell_options.rs): a raw std::env::var_os per assignment RHS took the
/// std::env lock on every assignment in every loop (rubash#437 measured
/// the same pattern at 122ns/call missing on Windows).
pub(in crate::executor) fn dbg_aav_enabled() -> bool {
    static DBG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DBG.get_or_init(|| std::env::var_os("RUBASH_DBG_AAV").is_some())
}

/// The diagnostic word for one compound-assignment element, mirroring GNU
/// quote_assign (arrayfunc.c:938-977) over quote_array_assignment_chars
/// (:1108-1129): an indexed `[sub]=value` element is cited with its
/// subscript span backslash-quoted, and an associative element names its
/// bare value (arrayfunc.c:594-599/:630 expand key/value separately).
pub(super) enum CompoundElementDiag {
    /// Indexed `[sub]=value`: `\[sub\]=value`.
    Element(String),
    /// Associative `[key]=value`: the bare value.
    Value(String),
}

fn unhoist_compound_diag_raw(text: &str) -> String {
    // One E400-aware scan (markers::restore_bare_sentinels): a bare hoisted
    // carrier is protocol and unhoists, while the escaped member of a
    // user-typed E400 pair is data and survives verbatim — the blind
    // `.replace` chain this replaces folded the pair's second char into a
    // quote and stranded the introducer (the rubash#840 family; the marker
    // blind-consumer lint requires the pair-aware route). The storage
    // prefix is a bare-carrier strip of the same kind (C0 carriers never
    // arrive E400-paired as data, so the rule is a plain delete).
    crate::executor::markers::restore_bare_sentinels(
        text,
        &[
            (ASSIGN_DATA_DQUOTE, "\""),
            (ASSIGN_HOISTED_SQUOTE, "'"),
            (crate::executor::markers::ASSIGN_HOISTED_BACKSLASH, "\\\\"),
            (STORAGE_WORD_PREFIX, ""),
        ],
    )
}

pub(super) fn compound_element_diag_word(token_raw: &str, assoc: bool) -> CompoundElementDiag {
    // Only a word opening with `[sub]=` takes the element/value form;
    // anything else is a plain element whose walker default already names
    // the whole token.
    if !token_raw.starts_with('[') {
        return CompoundElementDiag::Element(unhoist_compound_diag_raw(token_raw));
    }
    let Some((sub_end, tail)) =
        crate::executor::subscript_expansion::scan_compound_subscript(token_raw, 0)
    else {
        return CompoundElementDiag::Element(unhoist_compound_diag_raw(token_raw));
    };
    if tail != crate::executor::subscript_expansion::CompoundSubscriptTail::Assignment {
        return CompoundElementDiag::Element(unhoist_compound_diag_raw(token_raw));
    }
    let after = &token_raw[sub_end + 1..];
    let Some((operator, rhs)) = after
        .strip_prefix("+=")
        .map(|rhs| ("+=", rhs))
        .or_else(|| after.strip_prefix('=').map(|rhs| ("=", rhs)))
    else {
        return CompoundElementDiag::Element(unhoist_compound_diag_raw(token_raw));
    };
    let clean_rhs = unhoist_compound_diag_raw(rhs);
    if assoc {
        return CompoundElementDiag::Value(clean_rhs);
    }
    // GNU quote_assign (arrayfunc.c:938-977): before `=`, the `[sub]` span
    // is copied verbatim between two backslashes; glob/IFS characters
    // before `=` would take one too, but before `=` there is only the
    // subscript span itself. Note that if the bad substitution lies inside
    // a double-quoted rhs segment (`[0]="pre\"${-x}\""`), the raw-word
    // extractor will extract that segment (`pre"${-x}"`), matching GNU.
    CompoundElementDiag::Element(format!(
        "\\[{}\\]{}{}",
        &token_raw[1..sub_end],
        operator,
        clean_rhs
    ))
}

/// Serialize one brace product of a compound-assignment body word for the
/// string transport between brace expansion and the compound walkers.
/// GNU hands expand_words_no_vars a word LIST (arrayfunc.c:581/610):
/// every brace product is a word, whatever its text. The rubash transport
/// instead re-joins the products into one string the walkers re-tokenize,
/// so a product the bare text cannot carry is written in the quoted form
/// the rest of the pipeline already reads as "this word is data":
/// - a sequence null (BraceProduct::sequence_null — a character
///   sequence's backslash element) is an empty word that EXISTS, the same
///   fact command-word assembly carries as
///   BraceExpansionWord::quoted_null. As bare text it would vanish into
///   the join separator, so it is written as a quoted empty word (`''`),
///   which the compound walkers store as one empty element. A bare
///   alternative null (`{a,}`) carries no tag and stays bare text, so it
///   keeps dropping (rubash#337).
/// - a product that is exactly one backtick is a data word in GNU (the
///   braces.tests `{a..A}` line prints it), but the storage tokenizer
///   reads a bare backtick as a command-substitution opener and pairs it
///   with the next product's backtick, swallowing both words;
///   single-quoted it rides through as the literal element it is. A
///   backtick GLUED to further text is a different face — GNU's own
///   re-scan rejects it (bad substitution) — and is not reproduced here.
/// - a product that OPENS with `[` and contains no `]` of its own (the
///   sequence's `[` element, alone or glued to a postamble) is read by
///   the storage tokenizer as an array-subscript span opener
///   (parse.y:5635 P_ARRAYSUB): it swallows every following word up to
///   the next product that is or contains `]` — in GNU the body was
///   tokenized BEFORE brace expansion, so no product ever starts a
///   word as a bare `[`. Quoting just the bracket keeps the rest of the
///   product's text (and its expansions) untouched. A product with its
///   own `]` is safe: the span closes inside the word.
pub(super) fn compound_brace_product_transport(
    product: &crate::expand::braces::BraceProduct,
) -> String {
    if product.sequence_null {
        "''".to_string()
    } else if product.text == "`" {
        "'`'".to_string()
    } else if product.text.starts_with('[') && !product.text.contains(']') {
        format!("'['{}", &product.text[1..])
    } else {
        product.text.clone()
    }
}

impl Executor {
    // #609 slice 1: `name=literal|$other|"$other"` fast expansion (GNU
    // subst.c:3524 do_assignment_internal; variables.c:3225 bind_variable).
    fn fast_plain_scalar_rhs(&self, value: &str, raw: Option<&str>) -> Option<String> {
        let raw = raw?;
        if let Some(read) = array_read_rhs(value, raw) {
            if self.shell_state.env_vars.shell_option_enabled("nounset") {
                return None;
            }
            return self
                .plain_array_read(read)
                .map(std::borrow::Cow::into_owned);
        }
        if value == raw {
            // Whole-word braced simple parameter `NAME=${name}`: GNU
            // subst.c:9777 parameter_brace_expand takes the same
            // parameter_brace_expand_word/param_expand path as `$name` when
            // the body is a bare identifier with no operator, so it reuses
            // the `$name` shortcut below (fast_plain_copy already refuses
            // dynamics, RANDOM/SRANDOM, and `set -u`). A body that is not a
            // plain shell name (`${a[0]}`, `${!r}`, `${s:-w}`, `${#s}`)
            // fails fast_plain_copy and falls through unchanged.
            if let Some(inner) = raw.strip_prefix("${").and_then(|r| r.strip_suffix('}')) {
                if let Some(copied) = self.fast_plain_copy(inner) {
                    return Some(copied);
                }
            }
            let mut bytes = raw.bytes();
            if bytes.all(|b| b.is_ascii_alphanumeric() || FAST_RHS_LITERAL.contains(&b)) {
                return Some(raw.to_string());
            }
            return self.fast_plain_copy(raw.strip_prefix('$')?);
        }
        let src = raw.strip_prefix("\"$")?.strip_suffix('"')?;
        let tail = value.strip_prefix(markers::QUOTED_WORD_VALUE_PREFIX_STR)?;
        let inner = tail
            .strip_prefix('$')?
            .strip_suffix(markers::PARAM_NAME_END_MARKER_STR)?;
        if inner != src {
            return None;
        }
        self.fast_plain_copy(src)
    }
    /// `NAME=word` / `NAME="word"` made of literal text and typed
    /// references: reads and operators instead of the quoting, tilde and
    /// walker passes.
    pub(in crate::executor) fn typed_rhs(&self, value: &str, raw: &str) -> Option<String> {
        // Unquoted: the cooked token may carry word-boundary bytes between
        // the references.
        if !raw.starts_with('"') {
            return cooked_is_source_text(value, raw)
                .then(|| self.expand_typed_assignment_body(raw))?;
        }
        let body = raw.strip_prefix('"')?.strip_suffix('"')?;
        let cooked = value.strip_prefix(markers::QUOTED_WORD_VALUE_PREFIX_STR)?;
        if !cooked_is_source_text(cooked, body) {
            return None;
        }
        self.expand_typed_quoted_body(body)
    }
    // Borrowed read behind `$name`: one clone of the walker's cell
    // (shell_variable_value); dynamics and `set -u` stay general.
    fn fast_plain_copy(&self, src: &str) -> Option<String> {
        if !is_shell_name(src) || matches!(src, "RANDOM" | "SRANDOM") {
            return None;
        }
        if self.dynamic_parameter_value(src).is_some()
            || self.shell_state.env_vars.shell_option_enabled("nounset")
        {
            return None;
        }
        let value = self.shell_variable_value(src).unwrap_or_default();
        (!holds_ifs_carrier(&value)).then_some(value)
    }

    /// `literal$text` splice for the word-funnel assignment path
    /// (`parameter_core.rs`): `m[k$i]=v$i` reaches the funnel as
    /// `m=` + cooked `v$i`, and the funnel's inline expansion (hoist,
    /// embedded walker, tilde re-check) is provably the splice below on
    /// this shape. GNU subst.c:11229 expand_word_internal copies such a
    /// word's literal bytes and resolves the one read through the same
    /// dynamic -> shell -> process-env chain, with no field splitting,
    /// no globbing and no re-scan. Admission mirrors the subscript
    /// plain-name lane (rubash#117 whitelist; doubt falls through):
    /// exactly one `$`, a bare shell name after it, an optional single
    /// trailing PARAM_NAME_END_MARKER (the lexer's quoted-word boundary,
    /// consumed as a boundary by the walker, never data), and plain
    /// bytes before it (the closed literal set — no introducer, quote,
    /// escape, tilde, glob, paren, brace, or marker byte can occur;
    /// cooked literal-`$` carriers arrive as DATA_DOLLAR, outside the
    /// set, so mixed encodings fall through).
    /// Conservatism mirrors fast_plain_copy (nounset/dynamics refuse)
    /// plus the walker's session_env_var_exact fallback and a full
    /// marker-bytes refusal, so the resolved bytes are byte-identical:
    /// hoisting is identity (no quotes/backslash), the walker's DQ/SQ
    /// replaces and sq restores are identity (no sentinels), the tail
    /// DATA_BACKSLASH/PARAM_NAME_END_MARKER restores only remove the
    /// stripped boundary, and the assignment tilde tail cannot fire
    /// (no leading `~` admittable).
    pub(in crate::executor) fn fast_assignment_plain_splice(&self, value: &str) -> Option<String> {
        let value = value
            .strip_suffix(markers::PARAM_NAME_END_MARKER)
            .unwrap_or(value);
        // Assignment words reaching the funnel carry live `$` reads as a
        // literal `$` (the parser's cooked value and the whole-word
        // cooked text alike); a DATA_DOLLAR (\x1f) byte is protection
        // carrier for a literal `$` (classification.rs) and the walker
        // outputs it unexpanded — so match the source byte, and the
        // closed prefix set below (which excludes \x1f) rejects any
        // value mixing the two encodings.
        let dollar = value.find('$')?;
        let (prefix, rest) = value.split_at(dollar);
        if !prefix.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b'+' | b'/' | b':' | b',')
        }) {
            return None;
        }
        let name = &rest[1..];
        if !is_shell_name(name) {
            return None;
        }
        if self.dynamic_parameter_value(name).is_some()
            || self.shell_state.env_vars.shell_option_enabled("nounset")
        {
            return None;
        }
        let resolved = self
            .shell_variable_value(name)
            .or_else(|| self.session_env_var_exact(name))
            .unwrap_or_default();
        if crate::executor::markers::contains_word_marker_bytes(&resolved) {
            return None;
        }
        let mut out = String::with_capacity(prefix.len() + resolved.len());
        out.push_str(prefix);
        out.push_str(&resolved);
        Some(out)
    }

    /// Assignment expansion with the parser-preserved verbatim RHS available.
    ///
    /// GNU subst.c:11349-11378 (`expand_word_internal`): an unquoted `<(`/`>(`
    /// in the word runs as a process substitution — in assignment position
    /// exactly like argument position — and `extract_process_subst`
    /// (subst.c:1311) hands the body to `process_substitute` (subst.c:6362)
    /// VERBATIM, with its quoting intact, before quote removal touches the
    /// rest of the word. Rubash's assignment value arrives already de-quoted
    /// by the lexer, so the substitution body must be re-derived from the raw
    /// RHS (`CommandNode::assignment_raws`) here; the replacement path is
    /// plain text, and the remaining raw text keeps its quoting for the
    /// normal expansion chain below. A `<(`/`>(` that is quoted in the raw
    /// text is data (GNU `add_character` branch) and never takes this path.
    pub(in crate::executor) fn expand_assignment_value_with_raw(
        &mut self,
        name: &str,
        value: &str,
        raw: Option<&str>,
    ) -> String {
        if let Some(fast) = self
            .fast_plain_scalar_rhs(value, raw)
            .or_else(|| self.fast_operator_rhs(value, raw))
        {
            return fast;
        }
        if let Some(expanded) = raw.and_then(|raw| self.typed_rhs(value, raw)) {
            return expanded;
        }
        // rubash#1463 route (b): a pure assignment word whose RHS mixes
        // quoted and unquoted segments reaches here with only the
        // whole-value QUOTED marker — the lexer dequoted it and destroyed
        // which colon segments' tildes were quoted, so the marker pass in
        // expand_assignment_value_inner suppresses EVERY tilde (`a=~/x:'q'`
        // kept `~/x`). The raw RHS the parser retained still knows: expand
        // exactly the unquoted tilde prefixes in the raw text, re-derive
        // the cooked value through the lexer's own word_value_from_raw
        // (the same dequote the original token got), and let the normal
        // chain finish — the remaining quoted tildes stay marker-guarded.
        if value.starts_with(tilde_expand::QUOTED_ASSIGNMENT_VALUE) {
            if let Some(raw) = raw {
                if let Some(rewritten) = tilde_expand::expand_unquoted_tildes_in_raw_assignment_rhs(
                    raw,
                    &self.shell_state.env_vars,
                ) {
                    let full = format!("{name}={rewritten}");
                    let (rederived, _) =
                        crate::lexer::word_value_from_raw(&full, self.posix_mode_enabled(), false);
                    if let Some(rhs) = rederived
                        .strip_prefix(name)
                        .and_then(|rest| rest.strip_prefix('='))
                    {
                        return self.expand_assignment_value(name, rhs);
                    }
                }
            }
        }
        if let Some(raw) = raw.filter(|raw| {
            (value.contains("<(") || value.contains(">("))
                && crate::parser::raw_word_has_unquoted_process_substitution(raw)
        }) {
            if let Ok(materialized) =
                self.materialize_assignment_process_substitutions_from_raw(raw)
            {
                // rubash#1690: the materialized text is re-derived from the
                // raw RHS, which never carried the cooked value's markers.
                // Dropping COMPOUND_ASSIGNMENT_MARKER here made the inner
                // expansion treat a compound RHS as a plain scalar, so
                // `a=(<(echo one) <(echo two))` stored ONE element whose
                // text was the whole parenthesized string. GNU
                // arrayfunc.c:557 expand_compound_array_assignment splits
                // the body into element words first and expands each one,
                // so compoundness is a property of the assignment, not of
                // the expansion route the value happened to take.
                let materialized = if value.starts_with(tilde_expand::QUOTED_ASSIGNMENT_VALUE) {
                    format!("{}{materialized}", tilde_expand::QUOTED_ASSIGNMENT_VALUE)
                } else if value.starts_with(COMPOUND_ASSIGNMENT_MARKER) {
                    format!("{COMPOUND_ASSIGNMENT_MARKER}{materialized}")
                } else {
                    materialized
                };
                return self.expand_assignment_value(name, &materialized);
            }
        }
        self.expand_assignment_value(name, value)
    }

    pub(in crate::executor) fn expand_assignment_value_result_with_raw(
        &mut self,
        name: &str,
        value: &str,
        raw: Option<&str>,
    ) -> AssignmentExpansionResult {
        self.last_command_substitution_status.set(None);
        let expanded = match raw {
            Some(raw) if !value.starts_with(COMPOUND_ASSIGNMENT_MARKER) => {
                crate::executor::expand_word::with_pending_diagnostic_raw(raw, false, || {
                    self.expand_assignment_value_with_raw(name, value, Some(raw))
                })
            }
            _ => self.expand_assignment_value_with_raw(name, value, raw),
        };
        let substitution_status = self.last_command_substitution_status.get();
        self.last_command_substitution_status.set(None);
        let arithmetic_error = self.shell_state.arithmetic_expansion_error.replace(false);
        let arithmetic_nonfatal_error = self.shell_state.arithmetic_nonfatal_error.replace(false);
        // rubash#3287: the three arithmetic error flags are ONE error
        // record — the expansion-error latch, the fatal severity and the
        // nonfatal severity — and this boundary is where the record is
        // consumed (the caller adjudicates from `arithmetic_error`).
        // The old code left `arithmetic_fatal_error` standing, so a
        // fatal `$(( ))` on an assignment RHS leaked into the NEXT
        // command: `eval_arithmetic_command_value_with_flags` bails
        // out early on a set fatal flag, and the `(( ))` / `let` /
        // `for (( ))` after a fatal fast assignment was silently
        // skipped. GNU has no cross-command error state at all
        // (expr.c:1525 evalerror longjmps out of the failing
        // evaluation only), so a consumed record must not survive
        // its own command.
        self.shell_state.arithmetic_fatal_error.set(false);
        AssignmentExpansionResult {
            value: expanded,
            substitution_status,
            arithmetic_error,
            arithmetic_nonfatal_error,
        }
    }

    pub(in crate::executor) fn expand_assignment_value_result(
        &mut self,
        name: &str,
        value: &str,
    ) -> AssignmentExpansionResult {
        self.last_command_substitution_status.set(None);
        let expanded = self.expand_assignment_value(name, value);
        let substitution_status = self.last_command_substitution_status.get();
        self.last_command_substitution_status.set(None);
        let arithmetic_error = self.shell_state.arithmetic_expansion_error.replace(false);
        let arithmetic_nonfatal_error = self.shell_state.arithmetic_nonfatal_error.replace(false);
        // rubash#3287: same one-record consumption as the _with_raw
        // sibling above — the fatal flag must not outlive the
        // expansion whose error it records.
        self.shell_state.arithmetic_fatal_error.set(false);
        AssignmentExpansionResult {
            value: expanded,
            substitution_status,
            arithmetic_error,
            arithmetic_nonfatal_error,
        }
    }

    /// Raw double quotes surviving in a token value are single-quote DATA at
    /// this point: remove_shell_quotes already consumed the active ones, so a
    /// remaining `"` can only come from a single-quoted segment (GNU keeps it
    /// literal in the assigned value). The downstream embedded-parameter
    /// re-scan would re-process it as syntax, so carry those quotes with the
    /// internal DATA_DOUBLE_QUOTE marker across expansion and restore them on
    /// the way out (assignment_expansion hoist/restore contract).
    pub(in crate::executor) fn expand_assignment_value(
        &mut self,
        name: &str,
        value: &str,
    ) -> String {
        // GNU subst.c param_expand carries PF_ASSIGNRHS through the whole
        // assignment value expansion (W_ASSIGNMENT words); key-list `@`
        // expansions read this flag to pick the dollar_at join. Command
        // substitution and subshells run on fresh Executor instances, so
        // the flag does not leak past a substitution boundary, matching
        // GNU dropping PF_ASSIGNRHS there.
        let saved_assignment_rhs = self.inside_assignment_rhs.replace(true);
        let expanded = self.expand_assignment_value_hoisting(name, value);
        self.inside_assignment_rhs.set(saved_assignment_rhs);
        // The IFS_GLUE sentinel is field-splitting transport: an assignment
        // VALUE never field-splits (the unquoted branch's tail already strips
        // it with the same words, "no meaning once the value no longer
        // field-splits"). Source-decoded ANSI-C blanks now arrive glue-
        // protected too (quotes.rs escape_decoded_ansi_c_quotes — GNU
        // CTLESC-quotes every decoded byte, so `v=$'a b'` stores three
        // characters, rubash#379); strip the pairs at this boundary so no
        // scalar store keeps the carrier. cow_replace keeps the marker-free
        // RHS (every plain `a=x` / `${a#p}` in a loop) at one scan and one
        // final allocation instead of two intermediate copies.
        // The guard strip is E400-aware: user U+E401 data (E400 E401)
        // must survive (rubash#735).
        let stripped = crate::executor::markers::cow_replace(
            &expanded,
            crate::executor::markers::IFS_GLUE_STR,
            "",
        );
        let stripped = crate::executor::markers::strip_ansi_c_ifs_guard_cow(&stripped).into_owned();
        stripped
    }

    pub(super) fn expand_assignment_value_hoisting(&mut self, name: &str, value: &str) -> String {
        // Only hoist when no command-substitution payload is present: quotes
        // inside a $()/backtick body are syntax for the nested parse, not data.
        if (!value.contains('"') && !value.contains('\'') && !value.contains("\\\\"))
            || value.contains('`')
            || value.contains("$(")
            || contains_command_substitution_payload(value)
        {
            return self.expand_assignment_value_inner(name, value);
        }
        const DQ_DATA: &str = crate::executor::markers::ASSIGN_DATA_DQUOTE_STR;
        // NOTE: \u{E303}/\u{E304} are already taken below by DATA_BACKTICK /
        // DATA_ESCAPED_DQUOTE; these sentinels must use free codepoints.
        const SQ_DATA: &str = crate::executor::markers::ASSIGN_HOISTED_SQUOTE_STR;
        const BS_DATA: &str = crate::executor::markers::ASSIGN_HOISTED_BACKSLASH_STR;
        // GNU arrayfunc.c:581 parse_string_to_word_list preserves the
        // W_QUOTED flag on each compound-assignment word; the expansion pass
        // expands words individually. Rubash expands the whole body as one
        // string, whose quote removal consumes `'` and `"` delimiters and
        // destroys word grouping (`foo=('a b' 1 "$v1" 2)` would lose the
        // `'a b'` boundary). Hoist both quote families to sentinels before
        // expansion and restore after, exactly as DQ_DATA already did for `"`.
        // Similarly, `\\` (escaped backslash) must be hoisted or
        // expand_embedded_parameters_mut turns it into `\`, which then
        // escapes the following space in split_storage_words (assoc11.sub).
        let hoisted_dq = hoist_data_double_quotes(value, DQ_DATA);
        let hoisted_sq = hoist_data_single_quotes(&hoisted_dq, SQ_DATA);
        let hoisted_bs = hoist_data_backslashes(&hoisted_sq, BS_DATA);
        let expanded = self.expand_assignment_value_inner(name, &hoisted_bs);
        // cow_replace chain: a value with no hoisted markers borrows through
        // instead of paying a full String copy per restore link (GNU
        // dequote_list walks in place).
        let restored = crate::executor::markers::cow_replace(&expanded, DQ_DATA, "\"");
        let restored = crate::executor::markers::cow_replace(&restored, SQ_DATA, "'");
        let restored = crate::executor::markers::cow_replace(&restored, BS_DATA, "\\\\");
        restore_sq_content_markers(restored.into_owned())
    }

    /// GNU subst.c:4357 expand_string_assignment (reached with
    /// W_ASSIGNMENT from subst.c:11432): each unquoted element value of a
    /// compound assignment undergoes the assignment tilde pass (leading
    /// `~` and `~` after `:`). Quoted elements stay literal, and tilde
    /// text introduced by parameter expansion is never re-expanded because
    /// this pass sees the raw element text (array.tests: aa=([0]=~/a:~/b)
    /// stores the expanded paths while bb=([0]="~/a:~/b") stays literal).
    pub(in crate::executor) fn expand_tilde_in_compound_assignment(
        &self,
        name: &str,
        value: &str,
    ) -> String {
        let Some(inner) = value
            .strip_prefix('(')
            .and_then(|value| value.strip_suffix(')'))
        else {
            return value.to_string();
        };

        // GNU arrayfunc.c:630 assign_assoc_from_kvlist: an associative
        // kv-pair KEY expands through expand_subscript_string (leading `~`
        // only — `:`-tilde needs the W_ASSIGNMENT internal_tilde flag that
        // subst.c:11063 deliberately leaves unset), while the VALUE expands
        // through expand_assignment_string_to_string (`:`-tilde armed). An
        // indexed bare element goes through expand_words_no_vars
        // (arrayfunc.c:610) which has no `:`-tilde either. Only `[k]=v`
        // element values and odd-position assoc kvlist values take `:`-tilde.
        let base = name.strip_suffix('+').unwrap_or(name);
        let base = base.split('[').next().unwrap_or(base);
        let assoc = is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base);
        let tokens: Vec<String> = split_compound_element_words(inner);
        // kvpair_assignment_p (arrayfunc.c:665): a list is kv-pair form when
        // its first element does not open a `[subscript]=` element.
        let kvlist = tokens.first().is_some_and(|token| !token.starts_with('['));
        let mut elements: Vec<String> = Vec::new();
        for (index, token) in tokens.iter().enumerate() {
            let expand_after_colon = token.starts_with('[') || (assoc && kvlist && index % 2 == 1);
            elements.push(self.expand_compound_element_tilde(token, expand_after_colon));
        }
        format!("({})", elements.join(" "))
    }

    fn expand_compound_element_tilde(&self, token: &str, expand_after_colon: bool) -> String {
        const DQ_DATA: &str = crate::executor::markers::ASSIGN_DATA_DQUOTE_STR;
        // rubash#391: the `[k]=` split must mirror read_token_word's
        // element arm (parse.y:5635-5651) — the subscript ends at the
        // quote-aware matched `]` (parse_matched_pair P_ARRAYSUB: a quoted
        // or escaped `]` is data), and only an `=` directly after that
        // closer makes the element `[sub]=value`. The old plain
        // `find("]=")` split INSIDE a quoted span (`[ "a]=b" ]` became
        // subscript ` "a` + value `b" ]` and the element was lost). The
        // hoisted quote sentinels (E307/E302) count as quotes in the walk.
        let (prefix, element) = if token.starts_with('[') {
            let chars: Vec<char> = token.chars().collect();
            let dq: char = crate::executor::markers::ASSIGN_DATA_DQUOTE;
            let sq: char = crate::executor::markers::ASSIGN_HOISTED_SQUOTE;
            let shadow: Vec<char> = chars
                .iter()
                .map(|c| match c {
                    c if *c == sq => '\'',
                    c if *c == dq => '"',
                    other => *other,
                })
                .collect();
            match crate::lexer::arraysub_span_len(&shadow) {
                Some(end) if shadow.get(end) == Some(&'=') => {
                    let key: String = self.expand_compound_tilde_segment(
                        &chars[1..end - 1].iter().collect::<String>(),
                    );
                    let value: String = chars[end + 1..].iter().collect();
                    (format!("[{key}]="), value)
                }
                _ => (String::new(), token.to_string()),
            }
        } else {
            (String::new(), token.to_string())
        };
        let element = element.as_str();
        // E307 is the hoisted single-quote sentinel (SQ_DATA) — a hoisted
        // quoted element is literal like a `'`/`"`-quoted one.
        if element.starts_with('\'')
            || element.starts_with('"')
            || element.starts_with(DQ_DATA)
            || element.starts_with(ASSIGN_HOISTED_SQUOTE)
        {
            return token.to_string();
        }
        if !tilde_expand::assignment_value_needs_tilde_expansion(element, expand_after_colon) {
            return token.to_string();
        }
        // GNU subst.c:4357 expand_string_assignment: each `:`-separated
        // segment expands a leading `~`/`~word`; the `/rest` tail keeps
        // source status so `$x`/`$( )` there still expand later. The
        // expanded tilde text is DATA — GNU backslash-quotes expanded
        // subscript text for the same reason (sh_backslash_quote,
        // subst.c:11147): escape it so re-tokenization keeps `\`,
        // whitespace and metacharacters verbatim without suppressing the
        // tail's later expansions.
        let mut output = String::new();
        if expand_after_colon {
            let mut start = 0;
            for (index, ch) in element.char_indices() {
                if index == 0 || ch != ':' {
                    continue;
                }
                output.push_str(&self.expand_compound_tilde_segment(&element[start..index]));
                output.push(':');
                start = index + ch.len_utf8();
            }
            output.push_str(&self.expand_compound_tilde_segment(&element[start..]));
        } else {
            // expand_subscript_string / expand_words_no_vars semantics: only
            // a leading `~` expands; `:`-tilde is not armed.
            output.push_str(&self.expand_compound_tilde_segment(element));
        }
        format!("{prefix}{output}")
    }

    fn expand_compound_tilde_segment(&self, segment: &str) -> String {
        if !segment.starts_with('~') {
            return segment.to_string();
        }
        // GNU lib/tilde/tilde.c: the tilde word is `~`/`~word` up to `/`.
        let word_end = segment[1..]
            .find('/')
            .map(|i| i + 1)
            .unwrap_or(segment.len());
        let (tilde_word, rest) = segment.split_at(word_end);
        let expanded = tilde_expand::expand_tilde_segment(tilde_word, &self.shell_state.env_vars);
        let mut protected = String::with_capacity(expanded.len() * 2 + rest.len());
        for ch in expanded.chars() {
            if !(ch.is_ascii_alphanumeric()
                || matches!(ch, '_' | '/' | '.' | ':' | ',' | '%' | '@' | '+' | '-'))
            {
                protected.push('\\');
            }
            protected.push(ch);
        }
        protected.push_str(rest);
        protected
    }

    fn expand_assignment_value_inner(&mut self, name: &str, value: &str) -> String {
        // GNU expand_string_for_assignment (subst.c:4365) sets
        // expand_no_split_dollar_star=1 for the whole assignment-RHS
        // expansion, so `${*/a/x}` on the RHS joins with IFS[0]
        // (string_list_dollar_star) instead of the unquoted dollar_at space
        // join (array26.sub: `A=${*/a/x}` under IFS='' yields `xabb`).
        struct AssignmentRhsGuard(bool);
        impl Drop for AssignmentRhsGuard {
            fn drop(&mut self) {
                super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.set(self.0));
            }
        }
        let _assignment_rhs = AssignmentRhsGuard(
            super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.replace(true)),
        );
        // One cross-pass subscript-eval memo scope per assignment value —
        // `${a[i++]:=x}` on an RHS is one GNU evaluation across the
        // pre-scan and the expansion below. Its own word context keeps
        // the RHS's fragment sites distinct from the command words'.
        let _xpass = crate::executor::expand_braced_indices::SubXpassFrame::new();
        let _wctx = crate::executor::expand_braced_indices::WordCtxGuard::new(
            crate::executor::expand_braced_indices::next_word_ctx(),
        );
        // The verbatim single-element fast path is only for storage-shaped
        // values without expansions: a compound value containing a
        // parameter expansion (e.g. (${!xx})) must reach the compound
        // expander below or the expansion text lands in the array as a
        // literal element (new-exp4.sub Case05).
        if !value.contains("$(") && !value.contains('`') && !value.contains('$') {
            if let Some(array_value) = normalize_single_element_array_assignment(value) {
                return array_value;
            }
        }

        let quoted = value.starts_with(tilde_expand::QUOTED_ASSIGNMENT_VALUE);
        let value = tilde_expand::strip_assignment_quote_marker(value);
        let compound_assignment = value.starts_with(COMPOUND_ASSIGNMENT_MARKER);
        let value = value
            .strip_prefix(COMPOUND_ASSIGNMENT_MARKER)
            .unwrap_or(value);
        // GNU subst.c expand_word_internal: tilde expansion runs on the
        // RAW word before parameter expansion, so a glued `~$u` is judged
        // as the literal user name "$u" — the passwd lookup fails and the
        // segment stays verbatim while `$u` still expands into it
        // (rubash#1417: `u=/x; v=~$u` is `~/x`, never `$HOME/x`; a tilde
        // produced BY a parameter is likewise never re-expanded). Apply
        // the pass up front here and suppress the post-expansion pass at
        // the bottom of this function, which operated on expanded text.
        //
        // rubash#2651: GNU performs that pass INSIDE the one walk and
        // joins the result as a quoted string (subst.c:11862
        // add_quoted_string), so the resolved text is data for the rest
        // of the walk. This port rewrites the string up front and walks
        // the result, so the rewrite must carry the same protection:
        // expand_assignment_tilde_protected carrier-encodes each
        // resolved prefix, and only the raw tails stay live. Without it
        // a `$x` inside $HOME was expanded a second time — in every
        // mode, not only the POSIX/eval shape the report filed.
        let tilde_first = !quoted
            && !compound_assignment
            && !value.contains('=')
            && tilde_expand::assignment_value_needs_tilde_expansion(value, true);
        let tilde_resolved;
        let value = if tilde_first {
            tilde_resolved = self.expand_assignment_tilde_protected(value);
            &tilde_resolved
        } else {
            value
        };
        // GNU subst.c:11358-11381 (expand_word_internal cases '<'/'>'):
        // process substitution is recognized only while the word walker is
        // scanning the ORIGINAL word text; results of parameter expansion
        // are appended as data via add_string/sub_append_string
        // (subst.c:11352-11356) and are never rescanned for `<('. So a
        // `<('/`>(' that shows up in the EXPANDED value only because a
        // variable's value carried it (bats-preprocess
        // `line="${line//$'\r'/}"` over a file whose text contains `<(cmd)`
        // — rubash#364) is data, not a substitution. Gate the
        // post-expansion fallback materialization on the PRE-expansion RHS
        // carrying a literal `<('/`>(' span: `var=$other` and
        // `var="${other//X/Y}"` have none, so their results stay literal.
        // A wholly double-quoted RHS (`var="<(x)"`) is data too (the
        // subst.c case-'<' branch checks Q_DOUBLE_QUOTES), hence `!quoted`.
        // rubash#3605 new-exp1: a `<(`/ `>(` inside a `${var op word}`
        // operand is materialized where that operand is expanded (the
        // expand_embedded_parameters_alternate_mut funnel,
        // embedded_mutations.rs) when — and only when — its arm is
        // chosen. The cooked rescan below
        // therefore has to ignore `$`-introduced groups: for
        // `y=${x:-<(echo b)}` with x set the alternative never expands,
        // and the `<(echo a)` in the cooked text is x's VALUE — data,
        // never a substitution (expand_word_internal appends expanded
        // values without re-scanning them, subst.c:11229-11385). Only a
        // top-level unquoted span in the raw RHS still needs this
        // fallback materialization.
        let rhs_has_procsub_text = !quoted
            && (value.contains("<(") || value.contains(">("))
            && crate::parser::raw_word_has_unquoted_process_substitution(value);
        // A quoted value with no expansion syntax is already fully decoded
        // and must not go through the general expansion walker, which would
        // also run quote removal on quote syntax that the value legitimately
        // carries as DATA.
        //
        // The pending markers are NOT the same in both sub-cases, so the
        // restore below is not uniform:
        //   * A single-quoted word (`FOO='$$'`) reaches here with the
        //     walker's C0 carriers still in place -- the lexer stores `$`
        //     as U+001F, backtick as U+001A, backslash as U+0014. They are
        //     markers here, not data, and must be restored to the real
        //     characters. Skipping this is what leaked U+001F into storage
        //     and made `declare -x FOO` print the value as $'\037\037':
        //     declare/storage.rs::quote_declare_value emits ansic_quote for
        //     any value holding a control character, and a leaked carrier
        //     satisfied that test. GNU stores real `24 24` here, so the
        //     restore keeps rubash's storage byte-compatible with GNU's.
        //   * A $'...' word has already been ANSI-C decoded, so a byte in
        //     the C0 range is genuine DATA (`$'\037'` is a real U+001F) and
        //     restoring it would corrupt the value. Those words carry the
        //     PUA quote markers from escape_decoded_ansi_c_quotes instead.
        // The two families are disjoint, so restoring the C0 carriers
        // unconditionally is safe: a $'...' value never contains one,
        // because the decoder octal-escapes every control byte rather than
        // substituting a carrier for it.
        if quoted
            && !compound_assignment
            && !value.contains('$')
            && !value.contains('`')
            && !value.contains("$(")
        {
            // Order matters. The carriers are restored while the ANSI-C
            // data bytes are still tagged: a byte that survived decoding is
            // held as the U+E000 raw-byte marker pair, not as its literal
            // code point, so it cannot be mistaken for a carrier. Only
            // after the carriers are gone are the tags decoded into real
            // bytes (that final step is what makes $'\037' store a genuine
            // U+001F and render as $'\037', while '$$' stores 24 24 and
            // renders as "\$\$", both matching GNU).
            let restored = value
                .replace(DATA_DOLLAR, "$")
                .replace(crate::executor::markers::DATA_BACKTICK, "`")
                .replace(crate::executor::markers::DATA_BACKSLASH, "\\")
                // `\"` and `'` inside double quotes travel as the walker's
                // data-quote markers (\x18 for \" and \x17 for ' inside "
                // quotes, quotes.rs skip_double_quoted / quoted=='\'' arm):
                // restoring them here is what keeps the stored value
                // byte-identical to GNU's `q"q` (niubash#103 regression —
                // commit 7ab91ffd introduced the \x18 marker but this fast
                // path never un-did it, so the value leaked U+0018 into
                // storage and into files written by printf). The PUA quote
                // markers below are the $'...' family and are disjoint.
                .replace(crate::executor::markers::DATA_DQUOTE, "\"")
                .replace(crate::executor::markers::DATA_SQUOTE, "'");
            // The ANSI-C markers are registry-zone sentinels: a typed
            // `$'\uE010'`/`$'\uE011'` arrives as the escaped member of an
            // E400 pair and is user data — only BARE carriers restore
            // (rubash#840 divergence 3 family).
            let restored = crate::executor::markers::restore_bare_sentinels(
                &restored,
                &[
                    (crate::executor::markers::ANSI_C_QUOTE_MARKER, "'"),
                    (crate::executor::markers::ANSI_C_DQUOTE_MARKER, "\""),
                ],
            );
            // The lexer marks quoted glob metacharacters (*?[!@+) with a
            // leading CTLESC (\x11) so the glob engine treats them as data.
            // This fast path skips the general expander (which strips \x11),
            // so dequote here the same way glob.rs dequote_pathname does:
            // drop the \x11 sentinel and keep the following character.
            //
            // `restored` is already canonical storage form and must NOT go
            // through the bytes_to_shell_text(shell_text_to_raw_bytes(..))
            // round-trip it used before: that boundary treats every control
            // byte as data and re-encodes it as a U+E000 marker pair, which
            // also sweeps the lexer's marker-role C0 chars (0x17 hoisted
            // quote, 0x14 backslash, 0x1a backtick) into data pairs. The
            // downstream quote-restore passes then find no 0x17 to turn
            // back into a literal quote and the character is dropped
            // (x="a'b'c" stored aE000-pair bE000-pair c; echo "${x//\'/\'}"
            // printed abc instead of a'b'c, quote.tests 77-80/88).
            // Data bytes from $'...' stay as U+E000 pairs here -- exactly
            // how the ANSI-C decoder emits them -- and every consumer that
            // needs raw bytes decodes the pairs at its exact-once boundary
            // (shell_text_to_raw_bytes), so nothing is lost by keeping them.
            let restored = dequote_ctlesc(&restored);
            return restored;
        }
        // GNU parse.y FUNSUB_CHAR / subst.c param_expand: a `${ command; }` or
        // `${| command; }` span is a nofork substitution, not a parameter
        // form — and its body may itself hold `$(...)`, so it must reach the
        // embedded-parameter walker (which routes top-level funsub spans to
        // execution) before the `$(`/backtick fast paths below claim the
        // inner substitution and leave the `${` literal (comsub2.tests:
        // `x=${ echo ${ echo one;} $(echo two) }`).
        if !compound_assignment
            && crate::executor::parameter_core::word_contains_current_shell_command_substitution(
                value,
            )
            && crate::executor::parameter_core::funsub_span_is_top_level(value)
        {
            return self.expand_embedded_parameters_mut_with_context(
                value,
                if quoted {
                    SubstitutionQuoteContext::DoubleQuoted
                } else {
                    SubstitutionQuoteContext::Unquoted
                },
            );
        }
        // GNU subst.c:4357 expand_string_assignment (W_ASSIGNMENT,
        // subst.c:11432): unquoted element values of a compound assignment
        // undergo the assignment tilde pass on the RAW element text, before
        // parameter expansion, so tilde text produced by $params is never
        // re-expanded (array.tests: aa=([0]=~/a:~/b) expands both segments
        // while w=([0]=~/a [1]=$p) keeps $p's result literal). Quoted
        // elements stay literal; quoted whole-RHS values skip the pass.
        let tilde_value =
            if compound_assignment && !quoted && value.starts_with('(') && value.ends_with(')') {
                std::borrow::Cow::Owned(self.expand_tilde_in_compound_assignment(name, value))
            } else {
                std::borrow::Cow::Borrowed(value)
            };
        let value: &str = &tilde_value;
        // GNU arrayfunc.c:557-605 expand_compound_array_assignment splits the
        // raw parenthesized body into words FIRST (parse_string_to_word_list,
        // arrayfunc.c:581) and runs brace expansion on those RAW words BEFORE
        // parameter expansion: expand_words_no_vars (arrayfunc.c:605) ->
        // subst.c:12590 expand_word_list_internal(list, WEXP_NOVARS), whose
        // WEXP_BRACEEXP bit (subst.c:12570) runs brace_expand_word_list
        // (subst.c:13235) ahead of shell_expand_word_list (subst.c:13240).
        // Rubash expanded parameters across the whole body first and only
        // checked braces on the re-quoted products (arrays.rs append_array
        // _value), so a brace group whose members carry quoted parameters —
        // locations=({"$A","$B"}/lib/"$n".{bash,sh}, oh-my-bash module
        // discovery, rubash#251) — arrived outer-wrapped in data quotes and
        // never expanded. Brace-expand the raw storage words here and hand
        // the walker the products as separate elements, GNU's order.
        let brace_value = if compound_assignment
            && !quoted
            && value.starts_with('(')
            && value.ends_with(')')
            && self.is_brace_expand_enabled()
        {
            std::borrow::Cow::Owned(self.brace_expand_compound_body_words(value))
        } else {
            std::borrow::Cow::Borrowed(value)
        };
        let value: &str = &brace_value;
        // The previous early return for "\\$(" treated "\\$(" (literal backslash + comsub)
        // as a literal, breaking cases like c=\$\'\\$(printf ...)\' where the
        // "\\$(" is actually "\\" (escaped backslash) + "$(comsub)" that must expand.
        // Let the general expander handle escaping correctly (it distinguishes
        // "\$(" (escaped) from "\\$(" (backslash + comsub)).
        if quoted && value.contains(":$((") {
            return self.expand_quoted_prompt_arithmetic_assignment(value);
        }
        let value = if quoted && (value.contains("$(") || value.contains('`')) {
            strip_matching_quotes(value)
        } else {
            value
        };
        if quoted {
            if let Some(expanded) = self.expand_quoted_array_assignment_value(value) {
                return expanded;
            }
        }
        if compound_assignment
            && value.starts_with('(')
            && value.ends_with(')')
            && !value.contains('$')
            && !value.contains('`')
        {
            return format!("{COMPOUND_ASSIGNMENT_MARKER}{value}");
        }
        if !quoted && !compound_assignment {
            if let Some(expanded) = self.expand_fast_assignment_value(value) {
                return expanded;
            }
        }
        self.apply_parameter_assignment_expansions_in_word(value);
        // Compound-claim gate (rubash#3034): the two functions below
        // implement GNU expand_compound_array_assignment (arrayfunc.c:557),
        // which only ever runs on a genuine compound assignment — a decision
        // the parser makes positionally (parse.y:5648-5657: only an unquoted
        // `(` immediately after `=` starts parse_compound_assignment,
        // parse.y:7104) and records as COMPOUND_ASSIGNMENT_MARKER. A
        // parenthesized word WITHOUT the marker is a quoted scalar whose
        // parens are literal data (subst.c:4357 expand_string_assignment);
        // claiming it as an element list let the
        // ARRAY_FIELD_SPLIT_MARKER-tagged field transport (`\x10"..."`)
        // leak into scalar storage (`y="($x)"` stored `(\x10"v1.0")`,
        // and the same shape through `y='('$x')'`, argument words
        // `echo "y=($x)"`, and prefix assignments).
        if compound_assignment {
            if let Some(expanded) = self.expand_compound_positional_at_assignment(
                value,
                quoted,
                self.compound_assignment_is_assoc(name),
            ) {
                if dbg_aav_enabled() {
                    eprintln!("[ECPAT] value={value:?} expanded={expanded:?}");
                }
                return format!("{COMPOUND_ASSIGNMENT_MARKER}{expanded}");
            }
            if let Some(expanded) = self.expand_unquoted_parameter_compound_assignment(value) {
                if dbg_aav_enabled() {
                    eprintln!("[EUPCA] value={value:?} expanded={expanded:?}");
                }
                return format!("{COMPOUND_ASSIGNMENT_MARKER}{expanded}");
            }
        }

        if !compound_assignment && !value.starts_with("$((") && !value.starts_with("$[") {
            if let Some(source) = value
                .strip_prefix("$(")
                .and_then(|rest| rest.strip_suffix(')'))
                // GNU expands each $() span in the RHS separately ("$(a)$(b)"
                // concatenates two substitution outputs, subst.c string
                // extraction never spans across substitutions). Keep the
                // single-substitution fast path only for words that are
                // exactly one $() group; multi-span values fall through to
                // expand_mixed_command_substitution_assignment (issue
                // niubash#71).
                .filter(|_| command_substitution_spans_whole_word(value))
            {
                let result = self.expand_command_substitution_mut_typed_with_context(
                    source,
                    if quoted {
                        SubstitutionQuoteContext::DoubleQuoted
                    } else {
                        SubstitutionQuoteContext::Unquoted
                    },
                );
                return result.assignment_text();
            }
        }

        if !compound_assignment {
            if let Some(output) = self.expand_backtick_substitution_typed(value, quoted) {
                return output.assignment_text();
            }
            if let Some(separator) = value.find('=') {
                let (prefix, rhs) = value.split_at(separator);
                if is_shell_name(prefix) {
                    if let Some(output) = self.expand_backtick_substitution_typed(&rhs[1..], quoted)
                    {
                        return format!("{prefix}={}", output.assignment_text());
                    }
                }
            }
            if let Some(expanded) = self.expand_mixed_command_substitution_assignment(value) {
                return expanded;
            }
        }

        if let Some(expanded) = self.expand_backtick_substitution(value) {
            return expanded;
        }

        let expanded = if quoted {
            // GNU expand_string_internal with Q_DOUBLE_QUOTES (subst.c:11432
            // W_ASSIGNMENT): the whole quoted RHS is one double-quoted
            // region, so `${param<op>word}` fragments inside it expand their
            // rhs in double-quote context — a backslash before an ordinary
            // character is literal data (`v="pre${x:+p\q}post"` stores
            // `prep\qpost`, rubash#209 probe 13). The lexer consumed the
            // delimiting quotes, so the walker cannot track this locally —
            // pass the context here.
            let expanded_value = self.expand_embedded_parameters_mut_with_context(
                value,
                SubstitutionQuoteContext::DoubleQuoted,
            );
            // Prompt transforms consume Bash's `\!` and `\#` escapes after
            // parameter expansion. Keep those two quoted backslashes until
            // `${var@P}` reaches prompt_expansion; ordinary shell escapes
            // still undergo the normal assignment quote-removal pass.
            {
                let mut restored = preserve_prompt_escapes(&expanded_value).replace(
                    [
                        crate::executor::markers::CTLESC,
                        crate::executor::markers::IFS_GLUE,
                    ],
                    "",
                );
                if value.contains([
                    crate::executor::markers::PROTECTED_ESCAPED_SQUOTE,
                    crate::executor::markers::DATA_SQUOTE,
                    crate::executor::markers::DATA_DQUOTE,
                ]) {
                    // No `\'`->`'` collapse here: a source `\'` already
                    // arrives as the bare \x17 carrier (lexer quotes.rs
                    // backslash arm), and a `\` sitting in front of the
                    // carrier is a LITERAL backslash that rode at the end
                    // of a single-quoted span — GNU parse.y parse_matched_pair
                    // keeps `\` as data inside '...' and dequote_string
                    // (subst.c:4807) removes only quote delimiters, so
                    // `'^([^\''`...` stores `^([^\'` with the backslash
                    // (rubash#144; collapsing it lost the backslash).
                    restored = restored
                        .replace(
                            [
                                crate::executor::markers::PROTECTED_ESCAPED_SQUOTE,
                                crate::executor::markers::DATA_SQUOTE,
                            ],
                            "'",
                        )
                        .replace(crate::executor::markers::DATA_DQUOTE, "\"");
                }
                restored
            }
        } else {
            // GNU strips quote syntax that parameter expansion introduced into
            // an unquoted assignment RHS (`v=${IFS+'}'z}` stores `}z`). Quotes
            // inside protected substitution payloads are data, so leave those
            // values alone. Escaped-quote markers (\x17 from \' and \x18 from
            // \" in the source word) are DATA quotes: parse.y records a
            // backslash-escaped quote as a quoted literal that survives quote
            // removal into the stored value (`x=a\'b` stores `a'b`). Hoist the
            // markers out of the quote-removal pass so the data quotes they
            // become are not re-stripped as syntax, then restore them.
            const DATA_SINGLE_QUOTE: &str = crate::executor::markers::ASSIGN_DATA_SQUOTE_STR;
            // GNU parse.y/arrayfunc.c: a compound array assignment preserves
            // the raw parenthesized text so split_storage_words sees the
            // original quoting. The embedded parameter walker treats a bare
            // backtick as command substitution and strips the backslash from
            // `\`` (and from `\"`), which corrupts compound elements like
            // `[0x0060]=\`` (unicode1.sub). Hoist escaped backticks (and the
            // backslash before `"`) out of the walker for compound
            // assignments so they survive as literal element text.
            let compound_paren_value = value.starts_with('(') && value.ends_with(')');
            // In preserve mode the walker emits escape pairs verbatim with
            // quote-context awareness, so hoisting `\X` here is both
            // redundant and wrong: a context-blind `.replace("\\'", ..)`
            // eats the backslash inside the single-quoted element `'\'`
            // and leaves an unclosed quote that swallows the rest of the
            // list (assoc11.sub). Only the \x17/\x18 quote sentinels still
            // need hoisting for this path.
            // cow_replace: the hoist borrows through when no DATA_SQUOTE /
            // DATA_DQUOTE sentinel rides in the value (the common unquoted
            // `${a#pat}`-style RHS), instead of copying per link.
            let hoisted = crate::executor::markers::cow_replace(
                value,
                crate::executor::markers::DATA_SQUOTE_STR,
                DATA_SINGLE_QUOTE,
            );
            let hoisted_value = crate::executor::markers::cow_replace(
                &hoisted,
                crate::executor::markers::DATA_DQUOTE_STR,
                DATA_DOUBLE_QUOTE,
            )
            .into_owned();
            // GNU arrayfunc.c:557 expand_compound_array_assignment tokenizes
            // the raw parenthesized text first; each element's own quote
            // syntax must survive the walker so split_storage_words sees the
            // same words GNU's tokenizer produced. The preserve variant
            // keeps '...'/"..." delimiters in the output instead of
            // dequoting them into bare quote data that the re-split would
            // read back as syntax (assoc11.sub: ('"' dquote "'" squote)).
            let expanded_value = if compound_paren_value {
                if dbg_aav_enabled() {
                    eprintln!("[ECAPM] in={hoisted_value:?}");
                }
                let out = self.expand_compound_assignment_parameters_mut(&hoisted_value);
                if dbg_aav_enabled() {
                    eprintln!("[ECAPM] out={out:?}");
                }
                out
            } else {
                // Assignment-RHS walker mode: parameter-expansion results
                // carry their backslashes as ASSIGN_EXPANSION_BACKSLASH so
                // the quote-removal pass below cannot read expansion data
                // as source-word escape syntax (GNU subst.c:11862
                // add_quoted_string -> quote_string, subst.c:4773;
                // rubash#218: v=${1-U} with `\\` data).
                self.expand_embedded_parameters_assignment_rhs_mut(&hoisted_value)
            };
            // A compound assignment never takes a whole-value quote-removal
            // pass: element words carry their own quote structure through the
            // embedded walker, and quotes that patsub replacement produced as
            // DATA (array6.sub ${a[@]/#/-iname '"}) would be re-stripped as
            // syntax here.
            let compound_paren_value = value.starts_with('(') && value.ends_with(')');
            // GNU subst.c:4807 dequote_word only removes quote syntax from the
            // original word, not quotes introduced by parameter expansion
            // (those are CTLESC-protected). A bare `"` or `'` in the expanded
            // value that came from ${arr[0x0022]} (whose value is `"`) is DATA,
            // not syntax. Only strip when the original word carried quote
            // syntax (e.g. `v=${IFS+'}'z}` stores `}z`).
            let stripped = if !compound_paren_value
                && expanded_value.contains(['\'', '"'])
                && word_level_quote_syntax(&hoisted_value)
                && !contains_command_substitution_payload(&expanded_value)
            {
                std::borrow::Cow::Owned(crate::lexer::remove_shell_quotes(&expanded_value))
            } else {
                // cow_replace discipline: the no-quote case borrows instead
                // of cloning the expanded value (GNU dequote_word walks in
                // place; nothing is removed).
                std::borrow::Cow::Borrowed(expanded_value.as_str())
            };
            // GNU parse.y:5368-5397 read_token_word: a backslash outside any
            // quote removes itself and keeps the next char literal. In a
            // compound assignment, the backslash is part of the element
            // token structure and must survive for split_storage_words to
            // recognize it (unicode1.sub [0x0020]=\ stores a space, not an
            // empty element). unescape_remaining_shell_escapes would strip
            // the backslash from `\ `, turning it into a bare space that
            // the storage tokenizer treats as a field separator.
            let unescaped = if compound_paren_value {
                stripped
            } else {
                // GNU subst.c:4807 dequote_word runs on the stored
                // assignment value: CTLESC carriers the expansion put in
                // front of quoted glob metacharacters (e.g. the `\*` in
                // `v=${x:+a\*b}`) are dropped because an assignment value
                // never undergoes pathname expansion (rubash#209), and the
                // IFS_GLUE sentinel has no meaning once the value no longer
                // field-splits. Backslashes that came OUT of a parameter
                // expansion (ASSIGN_EXPANSION_BACKSLASH) are data — GNU's
                // add_quoted_string CTLESC-protected them, so the unescape
                // pass above never saw them as `\` (rubash#218) — restore
                // them to real backslashes here. Nested single-expression
                // chain keeps every Cow's source alive to the end of the
                // statement, so a marker-free value borrows all the way
                // through with zero intermediate copies.
                let unescaped = unescape_remaining_shell_escapes_cow(&stripped);
                let unescaped = crate::executor::markers::dequote_ctlesc_pairs_cow(&unescaped);
                let unescaped = crate::executor::markers::cow_replace(
                    &unescaped,
                    crate::executor::markers::IFS_GLUE_STR,
                    "",
                );
                let unescaped = crate::executor::markers::restore_bare_sentinels(
                    &unescaped,
                    &[(crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH, "\\")],
                );
                // rubash#3663: restore the lexer's DATA_BACKSLASH carrier
                // only AFTER the unescape pass above. The carrier is the
                // decoded form of a source `\\`, i.e. data, not escape
                // syntax — restoring it in the walker tail handed this pass
                // a raw `\` it folded as a source escape, so `x=a\\*e`
                // stored `a*e` (and `x=a\\?b` stored `a?b`) while `\\[`
                // and `\\b` survived only because `[`/`b` are outside the
                // pass's escape set. GNU's dequote_string (subst.c:4807)
                // strips only CTLESC bytes, so a literal `\` in the
                // expanded value is never re-read as an escape; this is
                // the same defer-and-restore-later discipline rubash#3088
                // established for the operator-word walker. The restore
                // rides the pair-aware helper (not a blind cow_replace)
                // because the marker lint requires it; a bare U+0014 here
                // is the carrier by construction (ANSI-C bytes arrive as
                // U+E000 pairs, never as a bare U+0014).
                crate::executor::markers::restore_bare_sentinels(
                    &unescaped,
                    &[(crate::executor::markers::DATA_BACKSLASH, "\\")],
                )
                .into()
            };
            // Final data-marker restores, one E400-aware scan: every
            // sentinel is registry-zone, so a typed `$'\uE301'`..`$'\uE306'`
            // arriving as the escaped member of an E400 pair is user data
            // and only BARE carriers restore (rubash#840).
            crate::executor::markers::restore_bare_sentinels(
                &unescaped,
                &[
                    (crate::executor::markers::ASSIGN_DATA_SQUOTE, "'"),
                    (crate::executor::markers::ASSIGN_DATA_DQUOTE, "\""),
                    (crate::executor::markers::ASSIGN_DATA_BACKTICK, "\\`"),
                    (crate::executor::markers::ASSIGN_ESCAPED_DQUOTE, "\\\""),
                    (crate::executor::markers::ASSIGN_ESCAPED_SQUOTE, "\\'"),
                    (crate::executor::markers::ASSIGN_ESCAPED_BACKSLASH, "\\\\"),
                ],
            )
        };
        let mut expanded = decode_command_substitution_payload(&expanded);
        if rhs_has_procsub_text {
            if let Ok(materialized) = self.materialize_assignment_process_substitutions(&expanded) {
                expanded = materialized;
            }
        }
        if value.starts_with('(') && value.ends_with(')') {
            if compound_assignment {
                return format!("{COMPOUND_ASSIGNMENT_MARKER}{expanded}");
            }
            return expanded;
        }
        if value.contains('=') {
            return expanded;
        }

        if quoted {
            return expanded;
        }

        // GNU subst.c: expand_word_internal applies tilde expansion to the
        // RAW word before parameter expansion. A tilde that comes from
        // ${param} expansion is never re-expanded (unicode1.sub: EChar=${Array[0x7e]}
        // where the value is "~" must stay literal). GNU expands `~` at the
        // start of the RHS and after every `:` in an assignment value
        // (subst.c:11410-11460 internal_tilde + assignoff tracking).
        if !tilde_first
            && !expanded.contains('=')
            && tilde_expand::assignment_value_needs_tilde_expansion(value, true)
        {
            self.expand_assignment_tilde(&expanded)
        } else {
            expanded
        }
    }

    fn expand_mixed_command_substitution_assignment(&mut self, value: &str) -> Option<String> {
        // GNU parse.y:4096-4125 rewrites $"..." into an ordinary
        // double-quoted string at parse time (locale_expand is the identity
        // without a translation catalog), so every later expansion pass sees
        // plain "..." (subst.c:1626-1649 re-decodes at quote removal). The
        // mixed-substitution splitter runs on raw word text where the $"
        // prefix would otherwise survive as a literal dollar plus a quoted
        // span (y=$"A$(echo B)C" stored `$"ABC` instead of `ABC`).
        let value = normalize_dollar_double_quotes(value);
        let all_spans = scan_substitution_spans(&value);
        if all_spans.is_empty() {
            return None;
        }
        // GNU subst.c:10345-10444 parameter_brace_expand: the operator RHS
        // of `${param:-word}` / `${param-word}` / `${param=word}` /
        // `${param?word}` is part of the `${...}` expansion unit. When the
        // parameter is set (non-null for the `:` forms) the RHS is freed
        // WITHOUT being expanded (subst.c:10385 FREE(value)) — nested
        // `$(...)`/backticks never execute; when it is used, the RHS is
        // expanded exactly once inside that unit. This splitter expands
        // pieces independently, so a span nested inside a top-level
        // `${...}` body must NOT be split out: running it here executed
        // skipped default values (side effects ran; output was appended
        // after the real value as `<value><output>}`, rubash#150) and ran
        // used `:=` words a second time. Leave the whole braced region to
        // the embedded-parameter walker, which consumes `${...}` as one
        // fragment with the operator's lazy semantics.
        //
        // The same unit discipline applies to a top-level arithmetic
        // region (`$((...))` / `$[...]`): GNU expands the whole
        // expression first and evaluates it once (subst.c:10862
        // chk_arithsub -> expand_arith_string -> evalexp), so a `$(...)`
        // nested inside the expression is part of that unit, not a
        // top-level span. Splitting it out left `$(( ` and ` + 1 ))` as
        // plain text around the substitution output — the value was
        // stored unevaluated (rubash#4130). Leave the whole arithmetic
        // region to the embedded walker, like the braced regions.
        let braced_regions = top_level_braced_parameter_regions(&value, &all_spans);
        let arithmetic_regions = top_level_arithmetic_regions(&value, &all_spans);
        let spans: Vec<_> = all_spans
            .into_iter()
            .filter(|span| {
                !braced_regions
                    .iter()
                    .any(|(start, end)| span.start >= *start && span.end <= *end)
                    && !arithmetic_regions
                        .iter()
                        .any(|(start, end)| span.start >= *start && span.end <= *end)
            })
            .collect();
        if spans.is_empty() {
            return None;
        }
        // GNU subst.c:10278: a bad substitution in any fragment of the
        // assignment RHS names the whole RHS word, not the post-comsub
        // suffix slice.
        crate::executor::expand_word::with_pending_diagnostic_word(&value, false, || {
            let mut word = ExpandedWord::default();
            let mut cursor = 0usize;
            for span in spans {
                let raw = value.get(span.start..span.end)?;
                // GNU dequote_string (subst.c:4807) runs on the stored
                // assignment value: the CTLESC markers the quote scanner puts
                // before quoted glob metacharacters are dropped, because an
                // assignment value never undergoes pathname expansion. The
                // fragment byte splice below re-tags every C0 byte as DATA
                // (bytes_to_shell_text), which would freeze the markers into
                // literal  bytes in storage and every later read
                // (rubash#179: x="a*$(echo hi)*b"; echo $x printed
                // a*hi*b).
                // rubash#796: the ANSI_C_IFS_GUARD is field-split transport
                // (rubash#379); an assignment value never field-splits, so this
                // boundary drops the BARE guard exactly like the funnel's tail
                // strip. It must fall here, BEFORE append_expanded_shell_text:
                // the payload splice re-encodes marker-zone glyphs with the
                // E400 literal-char escape, and an escaped E400 E401 pair is
                // indistinguishable from rubash#735 user data — the tail strip
                // would preserve it and the guard byte would reach the cell
                // (`v2=$'p\nq'$(echo r)s` stored 6 characters instead of 5).
                // rubash#3058: the same boundary must also drop bare IFS_GLUE.
                // A fragment expansion whose site was quoted carries the
                // QUOTED_EXPANSION_SITE verdict, and the walker IFS-protects
                // that expansion's result span — every IFS char of the result
                // preceded by IFS_GLUE — because in word position the portion
                // "will be split, but this portion should not be" (subst.c:
                // 11552; protection added via quote_string, subst.c:4773 /
                // add_quoted_string, subst.c:11862). An assignment RHS is one
                // W_ASSIGNRHS word that is dequoted into storage without ever
                // splitting (expand_string_assignment, subst.c:4357), so the
                // glue is dead transport here: the quoted and unquoted tails of
                // expand_assignment_value_inner both strip it at this same
                // boundary, and only this mixed path missed it — the glue rode
                // the payload splice into the cell verbatim
                // (`v="$(echo x)/z${v:+":${v}"}"` stored `x/z:/c/aa\x1c bb`,
                // one glue before every space of the nested result). A bare
                // IFS_GLUE in walker output is always this protocol byte: a
                // genuine 0x1C data byte travels as a U+E000 raw-byte pair and
                // the comsub fragments appended below are payload that never
                // passes through this strip, so neither can be eaten here.
                let prefix = crate::executor::markers::strip_ansi_c_ifs_guard(
                    &crate::executor::markers::dequote_ctlesc_pairs(
                        &self.expand_embedded_parameters_mut(value.get(cursor..span.start)?),
                    ),
                )
                .replace(crate::executor::markers::IFS_GLUE, "");
                if self.shell_state.parameter_bad_substitution.get()
                    || self.no_closing_brace_failure.get()
                {
                    return Some(String::new());
                }
                // Walker output is storage-domain text, not source text: its
                // raw-byte marker pairs are transport for payload bytes. GNU's
                // quoted-context splice re-escapes expansion output uniformly
                // (subst.c:4773 quote_string via subst.c:11862 add_quoted_string)
                // and dequote_string (subst.c:4807) restores the bytes at the
                // store boundary — the E400 literal-char escape is reserved for
                // source-word characters (parse.y:5694-5706 got_character), so
                // append the fragment as payload, not as source literal
                // (rubash#296 carrier leak).
                word.append_expanded_shell_text(&prefix, true);
                let output = if let Some(source) = raw
                    .strip_prefix("$(")
                    .and_then(|rest| rest.strip_suffix(')'))
                {
                    self.expand_command_substitution_mut_typed_with_context(source, span.context)
                } else if raw.starts_with('`') {
                    self.expand_backtick_substitution_typed(
                        raw,
                        matches!(span.context, SubstitutionQuoteContext::DoubleQuoted),
                    )?
                } else {
                    return None;
                };
                word.append_substitution(output);
                cursor = span.end;
            }
            // Same guard drop as the prefix fragment above (rubash#796): the
            // suffix's bare guard must not ride the payload splice into an
            // E400-escaped pair. Same IFS_GLUE drop as the prefix fragment
            // above (rubash#3058).
            let suffix = crate::executor::markers::strip_ansi_c_ifs_guard(
                &crate::executor::markers::dequote_ctlesc_pairs(
                    &self.expand_embedded_parameters_mut(value.get(cursor..)?),
                ),
            )
            .replace(crate::executor::markers::IFS_GLUE, "");
            // Same payload provenance as the prefix fragment above (rubash#296).
            word.append_expanded_shell_text(&suffix, true);
            self.last_command_substitution_status.set(word.status);
            Some(word.materialize_lossy_at_boundary())
        })
    }

    fn expand_fast_assignment_value(&mut self, value: &str) -> Option<String> {
        // rubash#2715: admission is the same whole-word verdict the
        // sibling arms use (parameter_core / expand_word) — the naive
        // prefix+suffix strip paired the first `$((` with the LAST
        // `))`, and on eval failure the old code returned None, so
        // the slower expanders re-processed the text and stored the
        // spliced expression literally (`y=$(( ; echo 1))`). GNU's
        // classification (subst.c:10842-10862 chk_arithsub) precedes
        // expansion; once admitted as arithmetic, an evalexp failure
        // is final (expand_wdesc_error), never a fall-through.
        if let Some(expression) =
            crate::executor::parameter_ops::whole_word_arithmetic_substitution_body(value)
                .filter(|expression| !expression.contains("${"))
        {
            let Some(value) = self.eval_arithmetic_command_value_unlabeled(expression) else {
                // GNU expr.c raises evalerror from the actual evaluation, so
                // the recorded real-environment category decides fatality.
                // A fresh-environment re-evaluation would lose state-dependent
                // errors like `x+=2` on a declared integer, and a `set -u`
                // unbound variable must stay fatal even though a fresh
                // environment would happily evaluate it as 0.
                let actual_fatal = self
                    .shell_state
                    .arithmetic_last_error_category
                    .take()
                    .is_some()
                    || self.shell_state.arithmetic_nounset_error.get();
                if !actual_fatal
                    && !crate::executor::arithmetic::arithmetic_expansion_is_fatal(expression)
                {
                    self.shell_state.arithmetic_nonfatal_error.set(true);
                }
                if self.shell_state.arithmetic_nounset_error.get() {
                    // `set -u` unbound is script-fatal (command_prepare turns
                    // the recorded flag into ExitCode). Returning an empty
                    // value here stops the slower assignment expanders from
                    // re-processing the `$(( ))` text as a command
                    // substitution, which produced a spurious
                    // `b: command not found` (issue #67).
                    return Some(String::new());
                }
                if actual_fatal
                    || crate::executor::arithmetic::arithmetic_expansion_is_fatal(expression)
                {
                    self.shell_state.arithmetic_fatal_error.set(true);
                }
                if !self.shell_state.arithmetic_expansion_error.replace(true) {
                    // GNU evalexp reports against the post-expansion
                    // string (expand_arith_string ran first); the
                    // captured eval input is that spliced text.
                    let eval_input = self.arithmetic_last_eval_input.borrow().clone();
                    let display = if eval_input.is_empty() {
                        expression
                    } else {
                        eval_input.as_str()
                    };
                    let message = crate::executor::arithmetic::arithmetic_error_message(
                        display,
                        true,
                        &self.shell_state.env_vars,
                    )
                    .unwrap_or_else(|| {
                        format!(
                            "{display}: arithmetic syntax error in expression (error token is \"{display}\")"
                        )
                    });
                    self.write_diagnostic_fd2(
                        format!("{}{}\n", self.error_prefix(), message).as_bytes(),
                    );
                }
                return Some(String::new());
            };
            return Some(self.expand_assignment_tilde_if_needed(value.to_string()));
        }

        let parameter = value.strip_prefix('$')?;
        if parameter.len() != 1 {
            return None;
        }

        let expanded = match parameter.as_bytes()[0] {
            b'0' => self.script_name_value(),
            b'1'..=b'9' => {
                let index = usize::from(parameter.as_bytes()[0] - b'0' - 1);
                self.shell_state
                    .positional_window()
                    .get(index)
                    .cloned()
                    .unwrap_or_default()
            }
            // Assignment RHS: $* joins with the first IFS character
            // (GNU subst.c:2930 string_list_dollar_star — IFS unset joins
            // with space, IFS empty joins with nothing), while $@ always
            // joins with a space (subst.c:3006 string_list_dollar_at —
            // PF_ASSIGNRHS || ifs == 0 || *ifs == 0 selects ' ').
            b'@' => self.shell_state.positional_window().join(" "),
            b'*' => self
                .shell_state
                .positional_window()
                .join(&self.ifs_first_char_separator()),
            b'#' => self.shell_state.positional_window().len().to_string(),
            b'?' => self.exit_code.to_string(),
            b'$' => self.shell_pid_value().to_string(),
            b'!' => self.last_background_pid_value(),
            b'-' => self.shell_option_flags(),
            _ => return None,
        };
        Some(self.expand_assignment_tilde_if_needed(expanded))
    }

    fn expand_assignment_tilde_if_needed(&self, value: String) -> String {
        if value.contains('=')
            || !tilde_expand::assignment_value_needs_tilde_expansion(&value, true)
            || (self
                .shell_state
                .env_vars
                .get("__RUBASH_POSIX_MODE")
                .map(String::as_str)
                == Some("1")
                && !value.starts_with("~/"))
        {
            return value;
        }

        self.expand_assignment_tilde(&value)
    }

    fn expand_quoted_prompt_arithmetic_assignment(&mut self, value: &str) -> String {
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum QuoteMode {
            None,
            Single,
            Double,
        }

        let mut output = String::with_capacity(value.len());
        let mut segment = String::new();
        let mut mode = QuoteMode::None;

        let chars: Vec<char> = value.chars().collect();
        let mut index = 0usize;
        while index < chars.len() {
            let ch = chars[index];
            // GNU parse.y:4451 parse_comsub: a nested substitution is a
            // unit whose interior quotes belong to its own parse — they
            // neither split the enclosing value's quote segments nor
            // toggle its quote mode. Consume $(...), ${...} and `...`
            // atomically into the current segment (in Single mode `$`
            // and the backtick are literal text, which the state machine
            // below already treats so). rubash#1468: a `"` inside the
            // unit used to flip the mode and hand the expander a fragment
            // (`$(echo `), which it reported as an unterminated command
            // substitution and the whole assignment was dropped.
            if mode != QuoteMode::Single {
                if ch == '$' && chars.get(index + 1) == Some(&'(') {
                    if let Some(end) =
                        crate::lexer::skip_parenthesized_unit_corrected(&chars, index + 1)
                    {
                        segment.extend(chars[index..end].iter());
                        index = end;
                        continue;
                    }
                } else if ch == '$' && chars.get(index + 1) == Some(&'{') {
                    let context = BraceContext {
                        outer_double_quote: mode == QuoteMode::Double,
                        posix: false,
                        replacement_context: false,
                        initial_state: DolbraceState::Param,
                    };
                    if let Some(scan) = crate::lexer::dolbrace::scan_braced_parameter_body_chars(
                        &chars[index..],
                        context,
                    ) {
                        let end = index + 2 + scan.end;
                        if end <= chars.len() {
                            segment.extend(chars[index..end].iter());
                            index = end;
                            continue;
                        }
                    }
                } else if ch == '`' {
                    // Backtick unit: a backslash escapes the next
                    // character (including the closing backtick); an
                    // unterminated unit runs to the end of the value.
                    let mut end = index + 1;
                    while end < chars.len() {
                        match chars[end] {
                            '\\' => end += 2,
                            '`' => {
                                end += 1;
                                break;
                            }
                            _ => end += 1,
                        }
                    }
                    let end = end.min(chars.len());
                    segment.extend(chars[index..end].iter());
                    index = end;
                    continue;
                }
            }
            match (mode, ch) {
                (QuoteMode::None, '\'') => {
                    output.push_str(&self.expand_embedded_parameters_mut(&segment));
                    segment.clear();
                    mode = QuoteMode::Single;
                }
                (QuoteMode::None, '"') => {
                    output.push_str(&self.expand_embedded_parameters_mut(&segment));
                    segment.clear();
                    mode = QuoteMode::Double;
                }
                (QuoteMode::Single, '\'') => {
                    output.push_str(&segment);
                    segment.clear();
                    mode = QuoteMode::None;
                }
                (QuoteMode::Double, '"') => {
                    output.push_str(&self.expand_embedded_parameters_mut(&segment));
                    segment.clear();
                    mode = QuoteMode::None;
                }
                _ => segment.push(ch),
            }
            index += 1;
        }

        if mode == QuoteMode::Single {
            output.push_str(&segment);
        } else {
            output.push_str(&self.expand_embedded_parameters_mut(&segment));
        }

        preserve_prompt_escapes(&output)
    }
}
