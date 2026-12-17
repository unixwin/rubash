use super::*;
use crate::executor::embedded_mutations::collect_command_substitution_source;
use crate::executor::markers::{
    ASSIGN_DATA_DQUOTE, ASSIGN_HOISTED_SQUOTE, DATA_DOLLAR, STORAGE_WORD_PREFIX,
};
use crate::lexer::dolbrace::{scan_braced_parameter_body, BraceContext, DolbraceState};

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

pub(in crate::executor) enum FastPlainRhs<'a> {
    Literal(&'a str),
    Var(&'a str),
}

/// Classify a plain scalar assignment RHS (`name=literal`, `name=$var`,
/// `name=${var}`, or `name="$var"`) without reading or allocating.
pub(in crate::executor) fn classify_fast_plain_scalar_rhs<'a>(
    value: &'a str,
    raw: Option<&'a str>,
) -> Option<FastPlainRhs<'a>> {
    let raw = raw?;
    if value == raw {
        if let Some(inner) = raw.strip_prefix("${").and_then(|r| r.strip_suffix('}')) {
            if is_shell_name(inner) && !matches!(inner, "RANDOM" | "SRANDOM") {
                return Some(FastPlainRhs::Var(inner));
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
enum QuotedAtOperator<'a> {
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
    fn var_name(&self) -> &str {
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
            // $'...' ANSI-C quote: skip everything until the closing '
            let body_start = pos + 2;
            match rest[body_start..].find('\'') {
                Some(close) => {
                    out.push_str(&rest[pos..body_start + close + 1]);
                    rest = &rest[body_start + close + 1..];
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
enum CompoundElementDiag {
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

fn compound_element_diag_word(token_raw: &str, assoc: bool) -> CompoundElementDiag {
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
fn compound_brace_product_transport(product: &crate::expand::braces::BraceProduct) -> String {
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
        (!value.contains([markers::IFS_GLUE, markers::ANSI_C_IFS_GUARD])).then_some(value)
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
        if let Some(fast) = self.fast_plain_scalar_rhs(value, raw) {
            return fast;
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

    fn expand_assignment_value_hoisting(&mut self, name: &str, value: &str) -> String {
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

    /// Whether the compound-assignment target `name` is an associative
    /// array: the live ASSOC_VARS marking, or the declare-assoc hint for a
    /// name this command is about to declare with `declare -A` /
    /// `typeset -A` / `local -A` (rubash#3500 — GNU declare.def creates the
    /// variable before expanding the operand value, but rubash expands
    /// command words before the builtin runs, so a fresh `declare -A`
    /// operand would otherwise look indexed at expansion time).
    pub(in crate::executor) fn compound_assignment_is_assoc(&self, name: &str) -> bool {
        let base = name.strip_suffix('+').unwrap_or(name);
        let base = base.split('[').next().unwrap_or(base);
        is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base)
            || crate::executor::expand_word::declare_assoc_hint_contains(base)
    }

    pub(in crate::executor) fn expand_compound_positional_at_assignment(
        &self,
        value: &str,
        quoted: bool,
        assoc: bool,
    ) -> Option<String> {
        self.expand_compound_positional_at_assignment_impl(value, quoted, false, assoc)
    }

    /// GNU eval-argument flatten (xtrace evidence, gg7.sh E1): an
    /// assignment-shaped word after `eval` expands as a NORMAL word -- the
    /// per-element results join with a bare space and NO synthetic
    /// re-quoting (`eval b2=("${x[@]}")` with x=("a b" c) receives
    /// `b2=(a b c)` and eval's reparse splits it into three elements).
    /// Declaration builtins take the re-quoted assignment flatten instead.
    pub(in crate::executor) fn expand_compound_positional_at_assignment_bare(
        &self,
        value: &str,
        assoc: bool,
    ) -> Option<String> {
        self.expand_compound_positional_at_assignment_impl(value, false, true, assoc)
    }

    fn expand_compound_positional_at_assignment_impl(
        &self,
        value: &str,
        quoted: bool,
        bare: bool,
        assoc: bool,
    ) -> Option<String> {
        let inner = value.strip_prefix('(')?.strip_suffix(')')?;
        let mut changed = false;
        let mut values = Vec::new();
        // Bare (eval-argument) flatten stores expansion results verbatim:
        // quote_array_value's synthetic wrapping would change what eval's
        // re-parsed string looks like versus GNU (gg7.sh E1/E2 divergence).
        macro_rules! store {
            ($v:expr) => {
                if bare {
                    $v.to_string()
                } else {
                    quote_array_value($v)
                }
            };
            // Literal fallback element: bare mode keeps the raw storage
            // token (quotes intact) so eval's reparse sees the same
            // quoting GNU's verbatim flatten produces.
            ($v:expr, $raw:expr) => {
                if bare {
                    $raw.clone()
                } else {
                    quote_array_value($v)
                }
            };
        }
        // Bare (eval-argument) flatten keeps the RAW token text: literal
        // quoted elements like 'a b' must reach eval's reparse with their
        // quotes intact so the element stays one field.
        for token_raw in split_storage_words(inner) {
            let token = unquote_storage_value(&token_raw);
            // GNU subst.c string_list_dollar_at: "$@" expands to one word
            // per positional parameter. The compound-assignment hoist
            // delivers "$@" either as a bare `$@` (split-form path) or as
            // \u{E302}$@\u{E302} (atomic lexer path, DQ_DATA markers).
            let token_stripped = crate::executor::markers::trim_bare_sentinel_suffix(
                token.trim_start_matches(ASSIGN_DATA_DQUOTE),
                crate::executor::markers::ASSIGN_DATA_DQUOTE,
            );
            // GNU arrayfunc.c:557 expand_compound_array_assignment splits
            // the RHS text with parse_string_to_word_list FIRST (each word
            // keeps its W_QUOTED flag) and only then runs
            // expand_words_no_vars on every word (arrayfunc.c:609), so a
            // quoted positional element keeps one word per parameter: the
            // braced "${@}" is the same $@ list ($@ and ${@} are the same
            // parameter — subst.c:7600 chk_atstar sets quoted_dollar_at
            // for `@` under Q_DOUBLE_QUOTES, and subst.c:3025
            // string_list_pos_params dispatches both spellings identically).
            // The atomic-lexer shape (\u{E302}${@}\u{E302}) previously fell
            // through to the plain-element path, whose joined text the
            // storage tokenizer then re-split on IFS whitespace —
            // `R=( "${@}" )` with params 'a b' 'a c' 'x z' stored six
            // elements instead of three (sort-pos-params example).
            let token_is_quoted_wrap = token != token_stripped;
            // GNU arrayfunc.c:557 expand_compound_array_assignment ->
            // parse_string_to_word_list (585) hands every compound word to
            // expand_words_no_vars (610) -> subst.c:12590
            // expand_word_list_internal: "Words with the W_QUOTED or
            // W_NOSPLIT bits set, or for which no expansion is done, do not
            // undergo word splitting" — every other word is field-split on
            // the CURRENT IFS. A QUOTED "$@" keeps one word per parameter
            // (W_DOLLARAT, subst.c:3025 string_list_pos_params); an UNQUOTED
            // $@ / ${@} joins the parameters into ONE string with the first
            // IFS character and the standard field splitter runs on the
            // joined text (subst.c:2957 string_list_dollar_at, quoted == 0;
            // the verified joined-string model of
            // field_split_positional_values_with_ifs). Probes 2026-09-28
            // (GNU 5.3.0): `set -- "a.b" c; IFS=.; A=($@)` stores 3
            // [a][b][c]; `A=(${@})` with `set -- a b` stores 2 (rubash#298).
            let token_is_at_word = token_stripped == "$@"
                || token == "${@}"
                || (token_is_quoted_wrap && token_stripped == "${@}")
                || token.strip_prefix(STORAGE_WORD_PREFIX) == Some("${@}");
            let token_raw_core = crate::executor::markers::trim_bare_sentinel_suffix(
                token_raw.trim_start_matches(ASSIGN_DATA_DQUOTE),
                crate::executor::markers::ASSIGN_DATA_DQUOTE,
            );
            let token_raw_single_quoted = token_raw_core.starts_with('\'')
                && token_raw_core.ends_with('\'')
                && token_raw_core.len() >= 2;
            if token_is_at_word && token_raw_single_quoted {
                // '$@' / '${@}': single quotes suppress the expansion —
                // parse.y read_token_word keeps '...' literal, so the
                // element is the raw text (probe 2026-09-28: A=('${@}')
                // stores `${@}`, GNU 5.3.0).
                values.push(store!(&token, token_raw));
            } else if token_is_at_word {
                changed = true;
                // Quote provenance lives in token_raw: the storage splitter
                // keeps the delimiters there while `token` is already
                // unquoted (E302 wrap, a `"`-quoted word, or the \x1d
                // quoted-RHS marker all mean W_QUOTED).
                let at_quoted = token_is_quoted_wrap
                    || token.starts_with(STORAGE_WORD_PREFIX)
                    || (token_raw_core.starts_with('"')
                        && token_raw_core.ends_with('"')
                        && token_raw_core.len() >= 2);
                if at_quoted {
                    values.extend(
                        self.shell_state
                            .positional_window()
                            .iter()
                            .map(|value| store!(value)),
                    );
                } else {
                    // UNQUOTED $@ / ${@}: joined with IFS[0], then field
                    // split; the fields ride as ONE glued storage word
                    // (compound_field_split_transport) so append_array_value
                    // re-splits them into one element per field and
                    // pathname-expands each — GNU expand_word_list_internal
                    // globs each field after splitting — while an assoc
                    // kvpair consumer keeps the word unsplit
                    // (arrayfunc.c:630).
                    let fields = field_split_positional_values_with_ifs(
                        self.shell_state.positional_window_cloned(),
                        self.shell_state.env_vars.get("IFS").map(String::as_str),
                    );
                    if bare {
                        values.extend(fields);
                    } else {
                        values.extend(compound_field_split_transport(
                            &self
                                .shell_state
                                .positional_window()
                                .join(&self.ifs_first_char_separator()),
                            fields,
                            &self.ifs_first_char_separator(),
                        ));
                    }
                }
            } else if (token_is_quoted_wrap && (token_stripped == "${*}" || token_stripped == "$*"))
                || token.strip_prefix(STORAGE_WORD_PREFIX) == Some("${*}")
            {
                // GNU subst.c:3043-3048 string_list_pos_params: a quoted
                // $* / ${*} is ONE word — the parameters joined with the
                // first character of IFS (string_list_dollar_star). The
                // joined element must be quote-wrapped for storage or the
                // storage tokenizer re-splits it on IFS whitespace.
                changed = true;
                values.push(store!(&self
                    .shell_state
                    .positional_window()
                    .join(&self.ifs_first_char_separator())));
            } else if let Some(indirect_keys_name) = whole_word_braced_parameter_body(&token)
                .or_else(|| {
                    whole_word_braced_parameter_body(
                        crate::executor::markers::trim_bare_sentinel_suffix(
                            token.trim_start_matches(ASSIGN_DATA_DQUOTE),
                            crate::executor::markers::ASSIGN_DATA_DQUOTE,
                        ),
                    )
                })
                .filter(|body| body.starts_with('!'))
                .and_then(|body| {
                    let name = &body[1..];
                    (name.ends_with("[@]") || name.ends_with("[*]")).then_some(name)
                })
            {
                // GNU subst.c:10017-10046 parameter_brace_expand's
                // `${!ARRAY[@]}` / `${!ARRAY[*]}` arm -> arrayfunc.c:1669
                // array_keys (assoc_keys_to_word_list /
                // array_keys_to_word_list) -> string_list_pos_params: `@`
                // sets W_DOLLARAT (subst.c:10034-10040), so a quoted
                // `"${!h[@]}"` compound element is ONE WORD PER KEY — the
                // same quoted-$@ split inside double quotes — while `*` is
                // string_list_dollar_star's single IFS[0]-joined word.
                // indirect_compound_assignment_values implements that
                // fan-out (and the nameref / indirection fallthrough).
                match self.indirect_compound_assignment_values(indirect_keys_name, true) {
                    Some(mut expanded) => {
                        changed = true;
                        values.append(&mut expanded);
                    }
                    None => values.push(store!(&token, token_raw)),
                }
            } else if let Some(prefix) = whole_word_braced_parameter_body(&token)
                .or_else(|| {
                    token
                        .strip_prefix(STORAGE_WORD_PREFIX)
                        .and_then(whole_word_braced_parameter_body)
                })
                .or_else(|| {
                    whole_word_braced_parameter_body(
                        crate::executor::markers::trim_bare_sentinel_suffix(
                            token.trim_start_matches(ASSIGN_DATA_DQUOTE),
                            crate::executor::markers::ASSIGN_DATA_DQUOTE,
                        ),
                    )
                })
                .and_then(|body| body.strip_prefix('!'))
                .and_then(|rest| rest.strip_suffix('@'))
                .filter(|prefix| !prefix.is_empty() && is_shell_name(prefix))
            {
                // GNU subst.c:9978-10007 parameter_brace_expand: a
                // whole-word "${!PREFIX@}" is the variable-name list
                // (all_variables_matching_prefix -> sort_variables,
                // strcmp order — variables.c:4250-4262) delivered with
                // string_list_dollar_at semantics, so inside a compound
                // assignment it contributes ONE ELEMENT PER NAME, like
                // a quoted "${arr[@]}" — an empty match contributes
                // zero elements, like "$@". The generic String path
                // joins the names with IFS[0] into a single element
                // (rubash#2387: ble.sh's teardown captures names into
                // an array this way; the joined element later reaches
                // `unset "${names[@]}"` as one space-joined word,
                // which unset rejects as an invalid identifier). The
                // `*` form stays on the generic path:
                // string_list_dollar_star is a single IFS[0]-joined
                // word in every context. Name elements are shell
                // identifiers, so the quoted fan-out and the unquoted
                // join-then-split coincide; this arm serves both.
                changed = true;
                let mut names: Vec<&str> = self
                    .shell_state
                    .env_vars
                    .keys()
                    .map(String::as_str)
                    .filter(|name| is_shell_name(name) && name.starts_with(prefix))
                    .collect();
                names.sort_unstable();
                values.extend(names.iter().map(|name| store!(*name)));
            } else if let Some((array_name, at_list_quoted)) = token
                .strip_prefix(STORAGE_WORD_PREFIX)
                .and_then(whole_word_braced_parameter_body)
                .and_then(|body| body.strip_suffix("[@]"))
                .filter(|name| !name.starts_with('!'))
                .map(|name| (name, true))
                .or_else(|| {
                    // The atomic lexer path (skip_word_at) preserves the
                    // element's wrapping quotes as raw text, so the hoist
                    // pass delivers `"${a[@]}"` as
                    // \u{E302}${a[@]}\u{E302} with no \x1d quoted-RHS
                    // marker; the [@] list must still fan out per element
                    // (array.tests: local v=("${foo[@]}") keeps 'b c' one
                    // element). A `!`-prefixed body is the keys form
                    // (`${!h[@]}`), never a variable named `!h`. Quote
                    // provenance rides the RAW token (unquote_storage_value
                    // already decoded `token`): the \u{E302} wrap, or real
                    // `"` delimiters the storage splitter kept in
                    // token_raw, both mean W_QUOTED — one storage element
                    // per member, no field split, no glob (rubash#369).
                    let trimmed = crate::executor::markers::trim_bare_sentinel_suffix(
                        token.trim_start_matches(ASSIGN_DATA_DQUOTE),
                        crate::executor::markers::ASSIGN_DATA_DQUOTE,
                    );
                    whole_word_braced_parameter_body(trimmed)
                        .and_then(|body| body.strip_suffix("[@]"))
                        .filter(|name| !name.starts_with('!'))
                        .map(|name| {
                            (
                                name,
                                token != trimmed
                                    || (token_raw_core.starts_with('"')
                                        && token_raw_core.ends_with('"')
                                        && token_raw_core.len() >= 2),
                            )
                        })
                })
            {
                // rubash#375: the six dynamic stack arrays read members
                // straight from the live view instead of rendering the
                // `[i]=v` storage text and re-parsing it — GNU keeps
                // BASH_LINENO/BASH_SOURCE/... as real ARRAY objects
                // (variables.c INIT_DYNAMIC_VAR / push_call_frame), so a
                // quoted `"${name[@]}"` copy (bats_debug_trap's two array
                // copies per DEBUG firing) is an O(n) member walk, never
                // a render+reparse round trip. Regular (and assoc-marked)
                // names keep the storage render below.
                if !is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, array_name) {
                    if let Some(members) = self.dynamic_stack_array_values(array_name) {
                        changed = true;
                        if at_list_quoted || bare {
                            values.extend(members.iter().map(|value| store!(value)));
                        } else {
                            // UNQUOTED dynamic `${name[@]}`: same IFS
                            // field-split + glob transport as the storage
                            // arm below (expand_words_no_vars).
                            let joined = members.join(&self.ifs_first_char_separator());
                            let fields = field_split_positional_values_with_ifs(
                                members,
                                self.shell_state.env_vars.get("IFS").map(String::as_str),
                            );
                            if bare {
                                values.extend(fields);
                            } else {
                                // Same glued transport as the storage arm
                                // below (compound_field_split_transport).
                                values.extend(compound_field_split_transport(
                                    &joined,
                                    fields,
                                    &self.ifs_first_char_separator(),
                                ));
                            }
                        }
                        continue;
                    }
                }
                if let Some(storage) = self.parameter_array_storage(array_name) {
                    changed = true;
                    if at_list_quoted || bare {
                        values.extend(array_values(&storage).iter().map(|value| store!(value)));
                    } else {
                        // UNQUOTED `${name[@]}` compound element
                        // (rubash#377): GNU expand_compound_array_assignment
                        // (arrayfunc.c:557) -> expand_words_no_vars
                        // (subst.c:12590) -> expand_word_list_internal
                        // (subst.c:13219) runs the unquoted at-list through
                        // string_list_pos_params (subst.c:3030, the
                        // `pchar == '@' && quoted == 0` arms -> string_list_
                        // dollar_star/dollar_at with IFS[0] joins), then the
                        // standard field splitter, and finally
                        // glob_expand_word_list (subst.c:13264) pathname-
                        // expands every surviving field — `a=('*' '*');
                        // arr=(${a[@]})` stores the matches. The fields ride
                        // as ONE glued storage word (compound_field_split_
                        // transport, U+E309-tagged separators — the joined-
                        // string model of field_split_positional_values_
                        // with_ifs; an empty member between neighbors is an
                        // empty field under a non-whitespace IFS and
                        // vanishes under the default one): indexed storage
                        // re-splits per field and pathname-expands each, an
                        // assoc kvpair consumer keeps the word unsplit
                        // (arrayfunc.c:630). A `store!` quoted storage word
                        // would CTLESC-protect the glob characters (the
                        // inverse of the #369 quoted-element fix).
                        let members = array_values(&storage);
                        values.extend(compound_field_split_transport(
                            &members.join(&self.ifs_first_char_separator()),
                            field_split_positional_values_with_ifs(
                                members,
                                self.shell_state.env_vars.get("IFS").map(String::as_str),
                            ),
                            &self.ifs_first_char_separator(),
                        ));
                    }
                } else {
                    values.push(store!(""));
                }
            } else if let Some(mut expanded) = self.compound_guard_list_values(&token_raw, bare) {
                // GNU parameter_brace_expand (subst.c:10345-10444) +
                // parameter_brace_expand_rhs (subst.c:7966): the guard
                // `${var+"${arr[@]}"}` with var set expands the rhs, and a
                // quoted `[@]` rhs is a multi-word list — subst.c:8023-8027
                // sets *qdollaratp for it, so even inside the compound
                // element the list keeps one word per array member
                // (arrayfunc.c:557 expand_compound_array_assignment expands
                // each word; bash_completion's
                // `cfg=("${cfg[@]}" ${cfg[@]+"${cfg[@]}"})` idiom, rubash#147).
                // The String path joins the members into one element.
                changed = true;
                values.append(&mut expanded);
            } else if let Some(indirect_name) = token
                .strip_prefix(STORAGE_WORD_PREFIX)
                .and_then(whole_word_braced_parameter_body)
                .and_then(|name| name.strip_prefix('!'))
                .or_else(|| {
                    // The atomic lexer path (skip_word_at) preserves the
                    // element's wrapping quotes as raw text, so the hoist
                    // pass delivers `"${!ref}"` as
                    // \u{E302}${!ref}\u{E302} with no \x1d quoted-RHS
                    // marker; the indirect reference must still fan out
                    // per element (new-exp4.sub Case08 `"${!xx}"` with
                    // xx=arrayA[@]). Only match when \u{E302} wrapping is
                    // actually present so unquoted `${!ref}` falls through
                    // to the unquoted indirect branch below.
                    if token.starts_with(ASSIGN_DATA_DQUOTE)
                        && crate::executor::markers::ends_with_bare_sentinel(
                            &token,
                            crate::executor::markers::ASSIGN_DATA_DQUOTE,
                        )
                    {
                        whole_word_braced_parameter_body(
                            crate::executor::markers::trim_bare_sentinel_suffix(
                                token.trim_start_matches(ASSIGN_DATA_DQUOTE),
                                crate::executor::markers::ASSIGN_DATA_DQUOTE,
                            ),
                        )
                        .and_then(|name| name.strip_prefix('!'))
                    } else {
                        None
                    }
                })
            {
                // GNU compound assignment of quoted "${!ref}": a direct
                // array reference in the braced name is the KEYS expansion
                // (arrayfunc.c array_keys), anything else is indirection
                // through the target value (new-exp9.sub / new-exp4.sub
                // Case06-08).
                match self.indirect_compound_assignment_values(indirect_name, true) {
                    Some(mut expanded) => {
                        changed = true;
                        values.append(&mut expanded);
                    }
                    None => values.push(store!(&token, token_raw)),
                }
            } else if let Some(indirect_name) =
                whole_word_braced_parameter_body(&token).and_then(|name| name.strip_prefix('!'))
            {
                // The lexer strips the token's quotes and marks the whole
                // quoted-RHS value, so the value-level flag decides between
                // the quoted (joined) and unquoted (field split) semantics
                // (new-exp4.sub Case05-08).
                match self.indirect_compound_assignment_values(indirect_name, quoted) {
                    Some(mut expanded) => {
                        changed = true;
                        values.append(&mut expanded);
                    }
                    None => values.push(store!(&token, token_raw)),
                }
            } else if let Some((var_name, pattern, replacement, global)) = {
                // The hoist pass carries the element's wrapping quotes as
                // DQ_DATA markers; strip them before matching the patsub
                // shape (`\u{E302}${a[@]/#/"q"}\u{E302}`). Parse the RAW
                // token rather than `token`: unquote_storage_value already
                // decoded `\'`/`\"` escapes to bare quotes, which
                // mark_patsub_replacement_quotes then re-reads as quote
                // SYNTAX and eats (array6.sub: `${a[@]/#/-iname \'}` must
                // keep \' as escaped-quote data entering
                // expand_patsub_replacement_text, GNU subst.c
                // parameter_brace_patsub's own quote pass).
                let core = crate::executor::markers::trim_bare_sentinel_suffix(
                    token_raw.trim_start_matches(ASSIGN_DATA_DQUOTE),
                    crate::executor::markers::ASSIGN_DATA_DQUOTE,
                );
                let core = core
                    .strip_prefix("\\\"")
                    .and_then(|inner| inner.strip_suffix("\\\""))
                    .or_else(|| {
                        core.strip_prefix('"')
                            .and_then(|inner| inner.strip_suffix('"'))
                    })
                    .unwrap_or(core);
                whole_word_braced_parameter_body(core)
                    .and_then(parse_parameter_replacement)
                    .filter(|(var_name, _, _, _)| {
                        var_name.ends_with("[@]")
                            || var_name.ends_with("[*]")
                            || *var_name == "@"
                            || *var_name == "*"
                    })
            } {
                // A quoted `${a[@]/pat/rep}` (or `${@/pat/rep}`) element
                // expands PER ELEMENT (GNU subst.c param_expand +
                // arrayfunc.c: the [@] word list stays a list inside the
                // compound assignment). The generic word expander would join
                // it into one string, collapsing the array to a single
                // element.
                let storage_name = var_name
                    .strip_suffix("[@]")
                    .or_else(|| var_name.strip_suffix("[*]"))
                    .unwrap_or(var_name);
                let storage_opt = self.parameter_array_storage(storage_name);
                let element_values: Vec<String> = if var_name == "@" || var_name == "*" {
                    self.shell_state.positional_window_cloned()
                } else {
                    match storage_opt {
                        Some(storage) => array_values(&storage),
                        None => Vec::new(),
                    }
                };
                // GNU subst.c:9367 parameter_brace_patsub (`value == 0`
                // returns NULL before getpattern): with no elements at all
                // — an empty array, or an empty positional list — the
                // pattern word is never expanded (rubash#3501). The raw
                // token is kept for the generic re-expansion, which yields
                // zero elements for an empty `@`/`*
                // (arrayfunc.c:557 expand_words_no_vars).
                if element_values.is_empty() {
                    values.push(store!(&token, token_raw));
                } else {
                    let pattern =
                        self.expand_parameter_pattern_word(&pattern.replace(r"\/", "/").replace(
                            [
                                crate::executor::markers::DATA_BACKSLASH,
                                crate::executor::markers::DATA_DQUOTE,
                            ],
                            "/",
                        ));
                    let replacement = self.expand_patsub_replacement_text(replacement);
                    changed = true;
                    // GNU expand_words_no_vars (arrayfunc.c:557): an UNQUOTED
                    // element word's expansion is field-split on IFS
                    // whitespace (a3=(${a[@]/#/-iname \'}) stores the four
                    // elements -iname 'abc -iname 'def, not two quoted
                    // pairs); a quoted element stays one word.
                    let element_quoted = {
                        let core = crate::executor::markers::trim_bare_sentinel_suffix(
                            token_raw.trim_start_matches(ASSIGN_DATA_DQUOTE),
                            crate::executor::markers::ASSIGN_DATA_DQUOTE,
                        );
                        core.starts_with("\\\"")
                            || core.starts_with('"')
                            || token_raw.starts_with(ASSIGN_DATA_DQUOTE)
                    };
                    let split_fields = |text: String| -> Vec<String> {
                        if element_quoted {
                            vec![text]
                        } else {
                            let fields = field_split_values_with_ifs(
                                &text,
                                self.shell_state.env_vars.get("IFS").map(String::as_str),
                            );
                            if fields.is_empty() {
                                vec![text]
                            } else {
                                fields
                            }
                        }
                    };
                    if var_name.ends_with("[*]") || var_name == "*" {
                        // A quoted `[*]` form joins into ONE compound element
                        // (GNU join_array_values with the first IFS char).
                        let joined = element_values
                            .iter()
                            .map(|value| {
                                self.replace_patsub_pattern(value, &pattern, &replacement, global)
                            })
                            .collect::<Vec<_>>()
                            .join(&self.ifs_first_char_separator());
                        for field in split_fields(joined) {
                            values.push(store!(&field));
                        }
                    } else {
                        for value in &element_values {
                            let replaced =
                                self.replace_patsub_pattern(value, &pattern, &replacement, global);
                            for field in split_fields(replaced) {
                                values.push(store!(&field));
                            }
                        }
                    }
                }
            } else if let Some(quoted_at_operator) = {
                // GNU subst.c parameter_brace_expand: `${a[@]#pat}` /
                // `${a[@]%,pat}` / `${a[@]^}` with a `@` subscript map the
                // operator over EVERY element (subst.c:5777
                // array_remove_pattern / array.c:449 array_modcase through
                // string_list_pos_params '@'), so a quoted element list
                // stays one word per element inside the compound assignment
                // — the generic word expander would join it into one
                // string and collapse the array. This fan-out exists for
                // patsub and slices just above; extend it to pattern
                // removal and case modification. Only the QUOTED element
                // form is claimed here: the unquoted form already fans out
                // through expand_unquoted_parameter_compound_assignment's
                // field-split path (probed 2026-09-26: `h=(${f[@]#x})` is
                // correct there, `h=("${f[@]#x}")` collapsed).
                let core = crate::executor::markers::trim_bare_sentinel_suffix(
                    token_raw.trim_start_matches(ASSIGN_DATA_DQUOTE),
                    crate::executor::markers::ASSIGN_DATA_DQUOTE,
                );
                let element_quoted = token_raw.starts_with(ASSIGN_DATA_DQUOTE)
                    || core.starts_with("\\\"")
                    || core.starts_with('"');
                if !element_quoted {
                    None
                } else {
                    let core = core
                        .strip_prefix("\\\"")
                        .and_then(|inner| inner.strip_suffix("\\\""))
                        .or_else(|| {
                            core.strip_prefix('"')
                                .and_then(|inner| inner.strip_suffix('"'))
                        })
                        .unwrap_or(core);
                    whole_word_braced_parameter_body(core).and_then(|body| {
                        let array_target = |var_name: &str| {
                            var_name.ends_with("[@]")
                                || var_name.ends_with("[*]")
                                || var_name == "@"
                                || var_name == "*"
                        };
                        if let Some((var_name, pattern, operation)) =
                            parse_indirect_pattern_removal(body)
                        {
                            array_target(var_name).then(|| QuotedAtOperator::PatternRemoval {
                                var_name,
                                pattern: pattern.to_string(),
                                operation,
                            })
                        } else {
                            parse_parameter_case_mod(body).and_then(
                                |(var_name, operation, pattern)| {
                                    array_target(var_name).then(|| QuotedAtOperator::CaseMod {
                                        var_name,
                                        operation,
                                        pattern: pattern.to_string(),
                                    })
                                },
                            )
                        }
                    })
                }
            } {
                let storage_name = quoted_at_operator
                    .var_name()
                    .strip_suffix("[@]")
                    .or_else(|| quoted_at_operator.var_name().strip_suffix("[*]"))
                    .unwrap_or(quoted_at_operator.var_name());
                let element_values: Vec<String> = if quoted_at_operator.var_name() == "@"
                    || quoted_at_operator.var_name() == "*"
                {
                    self.shell_state.positional_window_cloned()
                } else {
                    match self.parameter_array_storage(storage_name) {
                        Some(storage) => array_values(&storage),
                        None => Vec::new(),
                    }
                };
                // Same gate as the patsub arm above (rubash#3501): an empty
                // element list — empty array or empty positional list —
                // never expands the pattern word; the raw token is kept for
                // the generic re-expansion. The gate stays empty-only even
                // for PatternRemoval: this arm handles QUOTED `[@]` words,
                // and GNU diagnoses a quoted one-element "" list — the
                // value word carries the QUOTED_NULL marker, so the
                // removal gate's `*temp == '\0'` test (subst.c:10320)
                // does not fire (the unquoted form IS silent; see the
                // joined-word rule in pattern_word_is_silent).
                if element_values.is_empty() {
                    values.push(store!(&token, token_raw));
                } else {
                    changed = true;
                    let starred = quoted_at_operator.var_name().ends_with("[*]")
                        || quoted_at_operator.var_name() == "*";
                    match &quoted_at_operator {
                        QuotedAtOperator::PatternRemoval {
                            pattern, operation, ..
                        } => {
                            let pattern = self.expand_parameter_pattern_word(pattern);
                            let modified: Vec<String> = element_values
                                .iter()
                                .map(|value| {
                                    remove_parameter_pattern(
                                        value,
                                        &pattern,
                                        *operation,
                                        self.extglob_enabled(),
                                    )
                                })
                                .collect();
                            if starred {
                                values
                                    .push(store!(&modified.join(&self.ifs_first_char_separator())));
                            } else {
                                for value in &modified {
                                    values.push(store!(value));
                                }
                            }
                        }
                        QuotedAtOperator::CaseMod {
                            operation, pattern, ..
                        } => {
                            let pattern = self.expand_embedded_parameters(pattern);
                            let modified: Vec<String> = element_values
                                .iter()
                                .map(|value| apply_parameter_case_mod(value, *operation, &pattern))
                                .collect();
                            if starred {
                                values
                                    .push(store!(&modified.join(&self.ifs_first_char_separator())));
                            } else {
                                for value in &modified {
                                    values.push(store!(value));
                                }
                            }
                        }
                    }
                }
            } else if let Some(name) = token
                .strip_prefix(STORAGE_WORD_PREFIX)
                .and_then(whole_word_braced_parameter_body)
                .or_else(|| {
                    // The atomic lexer path (skip_word_at) wraps the
                    // element's quotes in DQ_DATA markers instead of the
                    // \x1d quoted-RHS marker: `"${a[@]:2}"` arrives as
                    // \u{E302}${a[@]:2}\u{E302}. The [@]:off[:len] slice
                    // must still fan out per element (GNU arrayfunc.c:557
                    // expand_compound_array_assignment expands each word
                    // through the real expander — new-exp5.sub
                    // `b=("${a[@]:2}")` stores C and D as two elements).
                    if token_raw.starts_with(ASSIGN_DATA_DQUOTE)
                        && crate::executor::markers::ends_with_bare_sentinel(
                            &token_raw,
                            crate::executor::markers::ASSIGN_DATA_DQUOTE,
                        )
                    {
                        whole_word_braced_parameter_body(
                            crate::executor::markers::trim_bare_sentinel_suffix(
                                token_raw.trim_start_matches(ASSIGN_DATA_DQUOTE),
                                crate::executor::markers::ASSIGN_DATA_DQUOTE,
                            ),
                        )
                    } else if token_raw.starts_with('"') {
                        whole_word_braced_parameter_body(&token)
                    } else {
                        None
                    }
                })
            {
                if let Some(((var_name, offset, length), writes)) =
                    self.parse_parameter_substring_with_writes(name)
                {
                    if var_name == "@" {
                        // rubash#3649: this parse's result is used as the
                        // element values, so commit its offset/length writes.
                        self.queue_pending_subscript_writes(writes);
                        changed = true;
                        values.extend(
                            positional_parameter_substring_with_zero(
                                self.shell_state.positional_window(),
                                &self.script_name_value(),
                                offset,
                                length,
                            )
                            .iter()
                            .map(|value| store!(value)),
                        );
                        continue;
                    }
                    let starred = var_name.ends_with("[*]");
                    if let Some(array_name) = var_name
                        .strip_suffix("[@]")
                        .or_else(|| var_name.strip_suffix("[*]"))
                    {
                        // rubash#3649: this parse's result is used as the
                        // element values, so commit its offset/length writes.
                        self.queue_pending_subscript_writes(writes);
                        if let Some(storage) = self.parameter_array_storage(array_name) {
                            changed = true;
                            // A scalar base under [@]/[*] is VT_VARIABLE:
                            // slice the string itself, signed length
                            // included (subst.c:9083; rubash#1600). Real
                            // arrays keep the element-slice path.
                            let sliced = if self.parameter_is_array_variable(array_name) {
                                array_parameter_slice(
                                    &storage,
                                    offset,
                                    length.and_then(|length| usize::try_from(length).ok()),
                                )
                            } else {
                                self.array_subscript_range_values(array_name, offset, length)
                                    .unwrap_or_default()
                            };
                            if starred {
                                // GNU array_subrange + string_list_pos_params:
                                // a quoted `arr[*]:off` joins the slice into
                                // ONE word with IFS[0] (new-exp5.sub nd=1).
                                values.push(store!(&sliced.join(&self.ifs_first_char_separator())));
                            } else {
                                values.extend(sliced.iter().map(|value| store!(value)));
                            }
                            continue;
                        }
                    }
                }
                if let Some(mut fields) =
                    self.whole_word_parameter_compound_fields(&token_raw, false)
                {
                    // Whole-word $param/${param...} element: one storage
                    // expansion, then IFS field split (or a single joined
                    // element when quoted) — never a re-parseable string
                    // (GNU arrayfunc.c:557 expand_compound_array_assignment,
                    // see whole_word_parameter_compound_fields).
                    changed = true;
                    values.append(&mut fields);
                } else if let Some(mut fields) =
                    self.braced_alternate_compound_element_fields(&token_raw)
                {
                    // GNU parameter_brace_expand case '+'/'-' (subst.c:10342/
                    // 10348) expands the alternate through
                    // expand_string_for_rhs (subst.c:7993); when the rhs is a
                    // word list (`l->next`, subst.c:8023-8027 — a quoted
                    // `"${name[@]}"`, its slice `"${name[@]:X:Y}"`, or a
                    // quoted-empty alternate) each word is its own element
                    // (arrayfunc.c:557 expand_compound_array_assignment ->
                    // expand_words_no_vars per word). The plain-element
                    // String path joins the list and drops the empty quoted
                    // element: `c=( ${b[@]+"${b[@]:0:2}"} )` with b=("" x)
                    // stored ONE element instead of two (rubash#315,
                    // liquidprompt test_array).
                    changed = true;
                    values.append(&mut fields);
                } else {
                    values.extend(self.compound_plain_element_value_fields(
                        &token_raw,
                        bare,
                        &mut changed,
                        assoc,
                    ));
                }
            } else {
                // GNU expand_words_no_vars -> shell_expand_word_list expands
                // simple $0, $1, ... $N positional parameters in compound
                // assignment words (array.tests: ARGV=( [0]=$0 "$@" )).
                // single_unquoted_parameter_name rejects digit names, so
                // handle them here. The token may be `[N]=$0` (subscript
                // form) or bare `$0`.
                let core = crate::executor::markers::trim_bare_sentinel_suffix(
                    token.trim_start_matches(ASSIGN_DATA_DQUOTE),
                    crate::executor::markers::ASSIGN_DATA_DQUOTE,
                );
                let (prefix, param) = match core.split_once('=') {
                    Some((p, v)) => (Some(p), v),
                    None => (None, core),
                };
                if let Some(name) = param.strip_prefix('$') {
                    // GNU parse.y: a backslash-escaped `\$` in a compound
                    // assignment word is a literal `$`, not a parameter
                    // expansion (array.tests:408 `declare -a x=(\$0)`
                    // stores `$0`, not the script path). token_raw keeps
                    // the backslash; check it before expanding.
                    let raw_param = token_raw
                        .trim_matches(ASSIGN_DATA_DQUOTE)
                        .split_once('=')
                        .map(|(_, v)| v)
                        .unwrap_or(crate::executor::markers::trim_bare_sentinel_suffix(
                            token_raw.trim_start_matches(ASSIGN_DATA_DQUOTE),
                            crate::executor::markers::ASSIGN_DATA_DQUOTE,
                        ));
                    if raw_param.starts_with("\\$") {
                        values.push(token_raw.clone());
                        continue;
                    }
                    // The bare element is double-quoted (GNU W_QUOTED,
                    // arrayfunc.c:581 parse_string_to_word_list) when
                    // token_raw wraps the parameter in quote delimiters.
                    // Two deliveries exist: the hoisted \u{E302} pair,
                    // which the E302 trim in `core` exposes as
                    // token != core, and a raw `"` pair, which is how
                    // the declare/local operand route delivers the word
                    // (expand_word_mut_with_context does not hoist).
                    // Judging quotedness by the hoisted form alone
                    // field-split a raw-quoted `"$1"` element on its
                    // IFS whitespace (rubash#1504).
                    let quoted_bare = prefix.is_none()
                        && (token != core
                            || (raw_param.len() >= 2
                                && raw_param.starts_with('"')
                                && raw_param.ends_with('"')));
                    if name.chars().all(|c| c.is_ascii_digit()) && !name.is_empty() {
                        // GNU subst.c:3707 get_dollar_var_value: `${00}` is
                        // $0, `${01}` is $1 (rubash#3784).
                        let expanded = name
                            .parse::<usize>()
                            .ok()
                            .and_then(|index| self.numeric_parameter_value(index));
                        if let Some(value) = expanded {
                            changed = true;
                            // Preserve [N]= subscript form without
                            // quote_array_value wrapping so both indexed
                            // and assoc storage recognize [key]=value.
                            // A quoted bare element (`"$1"`, delivered as
                            // \u{E302}$1\u{E302}) is ONE word in GNU —
                            // arrayfunc.c:557 parse_string_to_word_list
                            // keeps W_QUOTED, so expand_words_no_vars
                            // (arrayfunc.c:609) never splits it — and must
                            // be quote-wrapped for storage or the storage
                            // tokenizer re-splits its IFS whitespace
                            // (`R=( "$1" )` with $1='a b' stored two
                            // elements, sort-pos-params family).
                            if quoted_bare {
                                values.push(store!(&value));
                                continue;
                            }
                            if let Some(p) = prefix {
                                // [N]=$1: W_ASSIGNMENT|W_NOSPLIT
                                // (parse.y:5786-5796) — the whole expanded
                                // value lands at the subscript, unsplit.
                                values.push(format!("{p}={value}"));
                                continue;
                            }
                            // BARE unquoted $N (rubash#298): GNU
                            // expand_words_no_vars (arrayfunc.c:609 ->
                            // subst.c:12590 expand_word_list_internal)
                            // field-splits the expansion on the CURRENT
                            // IFS — `set -- a.b.c; IFS=.; A=($1)` stores 3
                            // elements [a][b][c] (GNU 5.3.0). An expansion
                            // that produces nothing contributes no field
                            // (subst.c:13219: `set --; A=($1)` stores 0).
                            if value.is_empty() {
                                continue;
                            }
                            let fields = field_split_values_with_ifs(
                                &value,
                                self.shell_state.env_vars.get("IFS").map(String::as_str),
                            );
                            if bare {
                                values.extend(fields);
                            } else {
                                // One glued storage word (assoc consumers keep
                                // it unsplit, arrayfunc.c:630; indexed storage
                                // re-splits per field, arrayfunc.c:610) — see
                                // compound_field_split_transport.
                                values.extend(compound_field_split_transport(
                                    &value,
                                    fields,
                                    &self.ifs_first_char_separator(),
                                ));
                            }
                            continue;
                        }
                    }
                    // GNU expand_words_no_vars also expands dynamic
                    // variables like $LINENO that shell_variable_value
                    // does not cover. Only expand names that
                    // dynamic_parameter_value knows about; ordinary
                    // variables are left for
                    // expand_unquoted_parameter_compound_assignment to
                    // avoid breaking $(...) command substitution.
                    if let Some(value) = self.dynamic_parameter_value(name) {
                        changed = true;
                        if let Some(p) = prefix {
                            values.push(format!("{p}={value}"));
                        } else if quoted_bare {
                            // Same W_QUOTED invariant as the $N arm
                            // above: a quoted bare dynamic word is one
                            // element, never field-split (rubash#1504).
                            values.push(store!(&value));
                        } else {
                            // BARE unquoted dynamic word ($EPOCHREALTIME,
                            // $LINENO...): same GNU expand_words_no_vars
                            // field-split contract as $N above —
                            // `IFS=.; A=($EPOCHREALTIME)` stores 2 elements
                            // (GNU 5.3.0; probe 2026-09-28).
                            if !value.is_empty() {
                                let fields = field_split_values_with_ifs(
                                    &value,
                                    self.shell_state.env_vars.get("IFS").map(String::as_str),
                                );
                                if bare {
                                    values.extend(fields);
                                } else {
                                    // Same glued transport as the $N arm above
                                    // (compound_field_split_transport).
                                    values.extend(compound_field_split_transport(
                                        &value,
                                        fields,
                                        &self.ifs_first_char_separator(),
                                    ));
                                }
                            }
                        }
                        continue;
                    }
                }
                if let Some(mut fields) =
                    self.whole_word_parameter_compound_fields(&token_raw, false)
                {
                    // Whole-word $param/${param...} element: one storage
                    // expansion, then IFS field split (or a single joined
                    // element when quoted) — never a re-parseable string
                    // (GNU arrayfunc.c:557 expand_compound_array_assignment,
                    // see whole_word_parameter_compound_fields).
                    changed = true;
                    values.append(&mut fields);
                    continue;
                }
                if let Some(mut fields) = self.braced_alternate_compound_element_fields(&token_raw)
                {
                    // Braced-alternate element with a word-list rhs
                    // (`${b[@]+"${b[@]:0:2}"}`, `${b[@]+""}`): one element
                    // per rhs word, quoted-null retention included
                    // (parameter_brace_expand_rhs word lists, rubash#315).
                    changed = true;
                    values.append(&mut fields);
                    continue;
                }
                if let Some(word) = self.subscripted_parameter_element(&token_raw, assoc, bare) {
                    // Raw `[sub]=$param` word: W_ASSIGNMENT|W_NOSPLIT
                    // (parse.y:5786-5796) — the whole expanded value lands
                    // at the subscript, unsplit (see
                    // subscripted_parameter_element).
                    changed = true;
                    values.push(word);
                    continue;
                }
                // A `[subscript]=` element keeps its prefix glued to the first
                // stored field; only the bare-element form takes the GNU
                // per-word quoted/split treatment above.
                if core.starts_with('[') {
                    values.push(self.compound_plain_element_value(
                        &token_raw,
                        bare,
                        &mut changed,
                        assoc,
                    ));
                } else {
                    values.extend(self.compound_plain_element_value_fields(
                        &token_raw,
                        bare,
                        &mut changed,
                        assoc,
                    ));
                }
            }
        }
        changed.then(|| format!("({})", values.join(" ")))
    }

    /// A guard token `${var<op>LIST}` whose used side is a quoted whole-list
    /// `"${arr[@]}"` / `"$@"`, expanded to one storage value per list member
    /// (GNU parameter_brace_expand_rhs sets *qdollaratp at subst.c:8023-8027
    /// when the rhs expands to a list, so the members keep their word
    /// boundaries in the compound element). `None` leaves the token on the
    /// general element paths.
    fn compound_guard_list_values(&self, token_raw: &str, bare: bool) -> Option<Vec<String>> {
        if bare {
            // The eval-argument flatten keeps element text verbatim for its
            // reparse; only the storage-form path re-quotes members.
            return None;
        }
        let core = crate::executor::markers::trim_bare_sentinel_suffix(
            token_raw.trim_start_matches(ASSIGN_DATA_DQUOTE),
            crate::executor::markers::ASSIGN_DATA_DQUOTE,
        );
        let body = core.strip_prefix(STORAGE_WORD_PREFIX).unwrap_or(core);
        if !body.starts_with("${") || !body.ends_with('}') {
            return None;
        }
        if !crate::executor::parameter_ops::braced_parameter_spans_whole_word(body) {
            return None;
        }
        let inner = &body[2..body.len() - 1];
        let (var_name, alternate, use_when_set, require_non_empty) =
            if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript_str(inner, ":+")
            {
                (var_name, alternate, true, true)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript(inner, '+')
            {
                (var_name, alternate, true, false)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript_str(inner, ":-")
            {
                (var_name, alternate, false, true)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript(inner, '-')
            {
                (var_name, alternate, false, false)
            } else {
                return None;
            };
        // Only the quoted whole-list rhs carries the multi-word contract.
        let quoted = alternate.starts_with('"') && alternate.ends_with('"') && alternate.len() >= 2;
        let list_body = if quoted {
            &alternate[1..alternate.len() - 1]
        } else {
            alternate
        };
        let members: Vec<String> = if list_body == "$@" || list_body == "${@}" {
            self.shell_state.positional_window_cloned()
        } else {
            let array_name = whole_word_braced_parameter_body(list_body)
                .and_then(|name| name.strip_suffix("[@]"))
                .filter(|name| is_shell_name(name))?;
            self.parameter_array_storage(array_name)
                .map(|storage| array_values(&storage))
                .unwrap_or_default()
        };
        let value = self.parameter_operator_value(var_name);
        let word_used = if use_when_set {
            value.is_some() && (!require_non_empty || !value.unwrap_or_default().is_empty())
        } else {
            value.is_none() || (require_non_empty && value.unwrap_or_default().is_empty())
        };
        if word_used {
            return Some(members.into_iter().map(|m| quote_array_value(&m)).collect());
        }
        match (var_name, use_when_set) {
            // `+`/`:+` with the parameter unset or null: the guard expands
            // to nothing, so the element contributes zero members.
            (_, true) => Some(Vec::new()),
            // `-`/`:-` with the parameter set (non-null for `:-`): the used
            // side is the parameter itself. A list operand keeps per-member
            // boundaries (subst.c:9990-9993 list semantics); everything else
            // stays on the general element path.
            ("@", false) => Some(
                self.shell_state
                    .positional_window()
                    .iter()
                    .map(|m| quote_array_value(m))
                    .collect(),
            ),
            (name, false)
                if name.ends_with("[@]") && name.strip_suffix("[@]").is_some_and(is_shell_name) =>
            {
                Some(
                    self.parameter_array_storage(name.strip_suffix("[@]").unwrap_or(name))
                        .map(|storage| {
                            array_values(&storage)
                                .into_iter()
                                .map(|m| quote_array_value(&m))
                                .collect()
                        })
                        .unwrap_or_default(),
                )
            }
            _ => None,
        }
    }

    /// The catch-all element fallback: GNU arrayfunc.c:557
    /// expand_compound_array_assignment expands EVERY element word through
    /// the real expander — an element this pass does not specially recognize
    /// (a guard like `${arr[@]+"${arr[@]}"}` after a quoted element, a
    /// command substitution, an ordinary `${var:-word}`) must still expand,
    /// not freeze its raw text into the stored array (rubash#147: the guard
    /// literal leaked as an element whenever another element had already set
    /// `changed`). The compound walker's preserve-quotes contract keeps
    /// literal tokens byte-identical, so routing through it only differs
    /// where expansion actually applies.
    ///
    /// GNU splits the result per word, not per joined string:
    /// parse_string_to_word_list (arrayfunc.c:585) runs FIRST and gives each
    /// word its W_QUOTED flag (parse.y:5781 read_token_word sets W_QUOTED for
    /// any quoted segment; parse.y:5387 sets `quoted = 1` for any backslash
    /// escape), then expand_words_no_vars (arrayfunc.c:609) ->
    /// subst.c:13219 expand_word_list_internal: "Words with the W_QUOTED or
    /// W_NOSPLIT bits set, or for which no expansion is done, do not undergo
    /// word splitting" — every other word is field-split on the CURRENT IFS
    /// (isifs() tests the live IFS, subst.c:11397+). The old implementation
    /// pushed the walker's joined text and let the storage boundary
    /// (split_indexed_tagged_token) split at every U+E309-marked whitespace
    /// char regardless of IFS, so `R=( $v )` with v=$'a b\na c' under
    /// IFS=$'\n' stored four elements instead of GNU's two, an empty IFS
    /// still split, a quoted `"$v"` element split, and non-whitespace IFS
    /// chars never split (probes 2026-09-27, WSL GNU Bash 5.3.0).
    /// rubash#2417: a compound element word with a quoted list span
    /// GLUED to other text (`pre"${arr[@]}"post`, `pre"${!foo_@}"post`,
    /// `pre"$@"post`): GNU expand_word_internal returns a word LIST for
    /// the element (subst.c word expansion -> string_list_pos_params /
    /// array value list), so the span contributes one element per
    /// member with the adjacent text glued to the first/last member —
    /// the fan-out the whole-word arms above apply when the span is the
    /// entire token. The plain-element path below expands the token to
    /// ONE string (the quoted span joins its members), collapsing the
    /// element. Returns the storage-serialized fields, or None when the
    /// token holds no glued quoted list span.
    fn glued_quoted_list_element_fields(
        &self,
        token_raw: &str,
        changed: &mut bool,
    ) -> Option<Vec<String>> {
        if !token_raw.contains('"')
            && !token_raw.contains(crate::executor::markers::ASSIGN_DATA_DQUOTE)
        {
            return None;
        }
        let chars: Vec<char> = token_raw.chars().collect();
        let mut fields: Vec<String> = Vec::new();
        let mut cur = String::new();
        let mut segment_start = 0usize;
        let mut found = false;
        while let Some(span) = find_glued_list_span(&chars, segment_start) {
            let prefix: String = chars[segment_start..span.prefix_end].iter().collect();
            cur.push_str(&self.expand_glued_compound_text(&prefix));
            let members = self.glued_list_span_members(&span.kind)?;
            found = true;
            match members.len() {
                0 => {}
                1 => cur.push_str(&members[0]),
                _ => {
                    cur.push_str(&members[0]);
                    fields.push(std::mem::take(&mut cur));
                    let last = members.len() - 1;
                    fields.extend(members[1..last].iter().cloned());
                    cur = members[last].clone();
                }
            }
            segment_start = span.resume;
        }
        if !found {
            return None;
        }
        let suffix: String = chars[segment_start..].iter().collect();
        cur.push_str(&self.expand_glued_compound_text(&suffix));
        fields.push(cur);
        *changed = true;
        Some(
            fields
                .into_iter()
                .map(|field| quote_array_value(&field))
                .collect(),
        )
    }

    /// Members of one glued quoted list span, from the same sources the
    /// whole-word fan-out arms use (array storage / dynamic stack view,
    /// array keys, the ${!prefix@} name list, positional parameters).
    fn glued_list_span_members(&self, kind: &GluedListKind) -> Option<Vec<String>> {
        match kind {
            GluedListKind::Positional => Some(self.shell_state.positional_window_cloned()),
            GluedListKind::ArrayAt(name) => {
                if !is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name) {
                    if let Some(members) = self.dynamic_stack_array_values(name) {
                        return Some(members);
                    }
                }
                match self.parameter_array_storage(name) {
                    Some(storage) => Some(array_values(&storage)),
                    // An unset array contributes zero members; the glued
                    // text still forms one element.
                    None => Some(Vec::new()),
                }
            }
            GluedListKind::IndirectKeys(name) => {
                let values = self.indirect_compound_assignment_values(name, true)?;
                Some(
                    values
                        .iter()
                        .map(|value| unquote_storage_value(value))
                        .collect(),
                )
            }
            GluedListKind::IndirectNames(prefix) => {
                // GNU subst.c:9978-10007: all_variables_matching_prefix
                // in sort_variables (strcmp) order.
                let mut names: Vec<&str> = self
                    .shell_state
                    .env_vars
                    .keys()
                    .map(String::as_str)
                    .filter(|name| is_shell_name(name) && name.starts_with(prefix.as_str()))
                    .collect();
                names.sort_unstable();
                Some(names.iter().map(|name| name.to_string()).collect())
            }
        }
    }

    /// Expand one text segment between glued list spans with the same
    /// pipeline the plain-element path applies to a whole token
    /// (compound walker + element text + carrier decode), then drop the
    /// quote delimiters the walker preserved: inside a glued field the
    /// segment's quoting is syntax, its content is data. Bare E302
    /// carriers are the hoisted spelling of those delimiters (value
    /// data quotes travel as DATA_DQUOTE and were already restored to
    /// `"` by compound_element_expansion_text); raw `"` pairs toggle
    /// out the same way.
    fn expand_glued_compound_text(&self, segment: &str) -> String {
        if segment.is_empty() {
            return String::new();
        }
        // Provenance gate for the delimiter drop below: only quote
        // spellings the raw segment itself carried as syntax are
        // dropped from the expanded text; a quote spelling the segment
        // never had can only be expansion-result data.
        let had_hoisted_dquote = segment.contains(crate::executor::markers::ASSIGN_DATA_DQUOTE);
        let had_raw_dquote = segment.contains('"');
        let expanded = self.expand_embedded_parameters_compound(segment);
        let text = compound_element_expansion_text(&expanded);
        let text = decode_compound_expansion_carriers(
            &text.replace(crate::executor::markers::IFS_GLUE, ""),
        );
        let mut output = String::new();
        for ch in text.chars() {
            match ch {
                crate::executor::markers::ASSIGN_DATA_DQUOTE if had_hoisted_dquote => {}
                '"' if had_raw_dquote => {}
                _ => output.push(ch),
            }
        }
        output
    }

    fn compound_plain_element_value_fields(
        &self,
        token_raw: &str,
        bare: bool,
        changed: &mut bool,
        assoc: bool,
    ) -> Vec<String> {
        if bare {
            // Bare (eval-argument) flatten keeps the raw token verbatim.
            return vec![token_raw.to_string()];
        }
        if let Some(fields) = self.glued_quoted_list_element_fields(token_raw, changed) {
            return fields;
        }
        // rubash#3500: install the element word (or the bare value for an
        // assoc element) as the pending diagnostic raw word, so a bad
        // substitution inside this element names the element/segment, not
        // the `${...}` fragment (GNU subst.c:10278).
        let expanded = match compound_element_diag_word(token_raw, assoc) {
            CompoundElementDiag::Element(word) | CompoundElementDiag::Value(word) => {
                crate::executor::expand_word::with_pending_diagnostic_raw(&word, false, || {
                    self.expand_embedded_parameters_compound(token_raw)
                })
            }
        };
        if expanded == token_raw {
            // No expansion ran: a literal element word never undergoes word
            // splitting (subst.c:13219 — "for which no expansion is done").
            return vec![token_raw.to_string()];
        }
        *changed = true;
        let text = compound_element_expansion_text(&expanded);
        if compound_element_word_is_quoted(token_raw) {
            // W_QUOTED (any quote or backslash escape in the word,
            // parse.y:5781/5387): one element, never split (probe
            // 2026-09-27: `R=( a"$v"b )` with v='x:y', IFS=: stores
            // [ax:yb], GNU 5.3.0). A raw-quoted element's delimiters were
            // preserved by the walker — drop the one outer pair. The
            // IFS_GLUE sentinel is field-splitting state (posixexp2 37): a
            // quoted element never splits, so it strips here like GNU's
            // dequote drops CTLESC (subst.c:4807).
            // A word whose quoting still rides as the assignment hoist's
            // carriers (E307 single-quote spans, E302 double-quote spans,
            // E308 hoisted `\\`) had its quote removal happen inside
            // expand_word_internal already (parse.y:5419-5436
            // parse_matched_pair drops the `'` delimiters; subst.c:11881+
            // case '\''), and GNU set_word_flags (subst.c:12177) marks
            // only WHOLLY quoted words W_QUOTED — this MIXED word still
            // field-splits on IFS characters outside the spans
            // (word_list_split -> list_string), while span content and
            // quoted-expansion output (unmarked by the walker's E302
            // state) stay glued like CTLESC-protected bytes. Splitting it
            // as one never-split element stored the expansion adjacent to
            // LIVE quote delimiters (rubash#295: `Y=($W'Q')` with
            // W='a b\tc' kept one element instead of [a][b\tcQ]).
            if token_has_hoisted_quote_carriers(token_raw) {
                // A word wrapped in ONE hoisted double-quote span and
                // nothing else is WHOLLY quoted: GNU parse_string_to_word_list
                // (arrayfunc.c:581) sets W_QUOTED on the whole word and
                // expand_words_no_vars (arrayfunc.c:610 -> subst.c:13219
                // expand_word_list_internal) never field-splits it, however
                // much IFS whitespace its expansion produced. The mixed-word
                // splitter below cannot see this case: compound_element_
                // expansion_text already removed the whole-token E302 wrap
                // (its documented whole-wrap rule), so the text it hands
                // over carries no span delimiters at all and the splitter
                // would cut the bare expansion text on every IFS character
                // (rubash#1504: `a=("a $v")` with v='b c' stored a/b/c
                // instead of one `a b c` element). Detect the whole wrap on
                // token_raw — exactly one bare E302 at each end and no bare
                // E302 inside (an interior bare E302 means adjacent spans
                // or span-plus-tail, which stay on the splitter path) — and
                // store the visible text as the single element it is.
                let dq = crate::executor::markers::ASSIGN_DATA_DQUOTE;
                let wholly_dquoted = token_raw.starts_with(dq)
                    && crate::executor::markers::ends_with_bare_sentinel(token_raw, dq)
                    && token_raw.chars().count() >= 2
                    && !crate::executor::markers::contains_bare_sentinel(
                        &token_raw[dq.len_utf8()..token_raw.len() - dq.len_utf8()],
                        dq,
                    );
                if wholly_dquoted {
                    let text =
                        decode_compound_expansion_carriers(&dequote_compound_dquote_interior(
                            &text.replace(crate::executor::markers::IFS_GLUE, ""),
                        ));
                    return vec![quote_array_value(&text)];
                }
                // The splitter re-serializes each field as STORAGE SYNTAX —
                // span content re-wrapped in `'...'` (literal data, the
                // CTLESC-protected bytes of add_quoted_string), expansion
                // and literal text left bare so pathname expansion still
                // globs it (GNU probes 2026-09-29: `Y=($X'Q2')` with
                // X='a*b' stores the match aZZbQ2; `("$D"/*.txt)` stores
                // the directory's files — issue #148).
                return split_requoted_hoisted_compound_word(
                    &text,
                    self.shell_state.env_vars.get("IFS").map(String::as_str),
                );
            }
            let text = if token_raw.starts_with('"')
                && token_raw.ends_with('"')
                && text.starts_with('"')
                && text.ends_with('"')
                && text.len() > 1
            {
                dequote_compound_dquote_interior(&text[1..text.len() - 1])
            } else if text.contains('"') || text.contains('\'') {
                // A PARTIALLY quoted word (brace products like `"$A"/x.bash`
                // from brace_expand_compound_body_words): keep the walker's
                // balanced quote syntax as the storage token. Storage's own
                // passes honor it — glob.rs compound_element_glob_pattern
                // re-encodes quoted characters as CTLESC-protected data
                // while an unquoted `*` suffix pathname-expands (GNU
                // arrayfunc.c:574+610: `arr=("dir"/*.txt)` stores the
                // matches) and unquote_storage_value removes the quote
                // delimiters from the final element. Dequoting and
                // rewrapping here instead quote-protected the unquoted glob
                // suffix, so rubash#251's `_omb_util_glob_expand` products
                // stored a literal `*`. The walker's preserve mode keeps
                // quote delimiters paired (embedded_parameters.rs `"`
                // arm), so the token stays one storage word.
                return vec![text.replace(crate::executor::markers::IFS_GLUE, "")];
            } else {
                text
            };
            let text = decode_compound_expansion_carriers(
                &text.replace(crate::executor::markers::IFS_GLUE, ""),
            );
            return vec![quote_array_value(&text)];
        }
        // Fully unquoted word WITH an expansion: GNU field-splits the whole
        // expansion string on the current IFS — literal IFS chars of the
        // word participate too (probe 2026-09-27: `R=( x$v )` with
        // v=$'a b\na c' under IFS=$'\n' stores [xa b][a c]). The fields ride
        // as ONE glued storage word (compound_field_split_transport,
        // U+E309-tagged separators) so an associative consumer keeps the
        // word unsplit (arrayfunc.c:630 assign_assoc_from_kvlist — assoc
        // keys/values never field-split) while indexed storage re-splits
        // per field and pathname-expands each one (arrays.rs
        // append_array_value marker arm — GNU expand_word_list_internal
        // globs each field after splitting).
        // An expansion that produces nothing contributes NO field
        // (subst.c:13219): `set --; A=($1)` stores 0 elements — the
        // non-whitespace-IFS split of "" would otherwise yield one empty
        // field (rubash#298).
        if text.is_empty() {
            return Vec::new();
        }
        compound_field_split_transport(
            &text,
            field_split_values_with_ifs(
                &crate::executor::markers::ansi_c_ifs_guard_to_ifs_glue(&text),
                self.shell_state.env_vars.get("IFS").map(String::as_str),
            )
            .into_iter()
            // The walker protected expansion-result data (backslash/$/
            // backtick) with the E30D/E30A/E30B carriers (GNU
            // subst.c:11862 add_quoted_string); decode to visible data
            // before the transport serializes the final field. A decoded
            // field may no longer be a verbatim substring of `text` — the
            // transport then falls back to synthetic separators.
            .map(|field| decode_compound_expansion_carriers(&field))
            .collect::<Vec<_>>(),
            &self.ifs_first_char_separator(),
        )
    }

    fn compound_plain_element_value(
        &self,
        token_raw: &str,
        bare: bool,
        changed: &mut bool,
        assoc: bool,
    ) -> String {
        if bare {
            return token_raw.to_string();
        }
        // rubash#3500: same element-word install as
        // compound_plain_element_value_fields (see there).
        let expanded = match compound_element_diag_word(token_raw, assoc) {
            CompoundElementDiag::Element(word) | CompoundElementDiag::Value(word) => {
                crate::executor::expand_word::with_pending_diagnostic_raw(&word, false, || {
                    self.expand_embedded_parameters_compound(token_raw)
                })
            }
        };
        if expanded != token_raw {
            *changed = true;
        }
        expanded
    }

    /// Compound-assignment element values for a `"${!ref}"` token (GNU
    /// parameter_brace_expand_indir plus the array-assignment element
    /// splitting): a direct array reference in the braced name expands as
    /// KEYS (arrayfunc.c array_keys), any other value is indirection
    /// through the target parameter -- `@`/`*` targets keep their
    /// $@/$* word semantics, `[@]`/`[*]` targets expand the array values,
    /// and scalars read their value cell (field split when the token is
    /// unquoted). Returns None for unrecognized names so the token stays
    /// literal.
    fn indirect_compound_assignment_values(
        &self,
        indirect_name: &str,
        quoted: bool,
    ) -> Option<Vec<String>> {
        if let Some(array_name) = indirect_name
            .strip_suffix("[@]")
            .or_else(|| indirect_name.strip_suffix("[*]"))
        {
            if is_shell_name(array_name) {
                let storage_name = self.resolved_variable_name(array_name)?;
                let storage = self.parameter_array_storage(array_name)?;
                let keys = if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &storage_name) {
                    assoc_keys(
                        &storage,
                        assoc_nbuckets(&self.shell_state.env_vars, &storage_name),
                    )
                } else {
                    array_indices(&storage)
                };
                if indirect_name.ends_with("[*]") {
                    return Some(vec![quote_array_value(
                        &keys.join(&self.ifs_first_char_separator()),
                    )]);
                }
                return Some(
                    keys.into_iter()
                        .map(|key| quote_array_value(&key))
                        .collect(),
                );
            }
        }

        // A nameref indirection yields the referenced NAME itself, not the
        // target value (GNU parameter_brace_expand_indir subst.c:7896).
        if is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, indirect_name) {
            return None;
        }
        let target_expr = self.resolve_indirect_target_expr(indirect_name)?;
        match target_expr.as_str() {
            "@" => {
                return Some(
                    self.shell_state
                        .positional_window()
                        .iter()
                        .map(|value| quote_array_value(value))
                        .collect(),
                )
            }
            "*" => {
                return Some(vec![quote_array_value(
                    &self
                        .shell_state
                        .positional_window()
                        .join(&self.ifs_first_char_separator()),
                )])
            }
            _ => {}
        }
        let starred = target_expr.ends_with("[*]");
        if starred || target_expr.ends_with("[@]") {
            let values = self.indirect_target_values(&target_expr);
            if starred {
                if quoted {
                    return Some(vec![quote_array_value(
                        &values.join(&self.ifs_first_char_separator()),
                    )]);
                }
                return Some(
                    field_split_array_values_with_ifs(
                        values,
                        self.shell_state.env_vars.get("IFS").map(String::as_str),
                    )
                    .into_iter()
                    .map(|value| quote_array_value(&value))
                    .collect(),
                );
            }
            return Some(
                values
                    .into_iter()
                    .map(|value| quote_array_value(&value))
                    .collect(),
            );
        }
        // Same bare-array decoding as the word path: implicit
        // `name=(...)` storage may be unmarked, so prefer
        // indirect_target_values before the parameter resolution.
        let mut target_values = self.indirect_target_values(&target_expr);
        let scalar = if target_values.len() == 1 {
            target_values.remove(0)
        } else if target_values.len() > 1 {
            target_values.join(&self.ifs_first_char_separator())
        } else {
            self.parameter_pattern_scalar_value(&target_expr)
                .unwrap_or_default()
        };
        if quoted {
            return Some(vec![quote_array_value(&scalar)]);
        }
        Some(
            field_split_values_with_ifs(
                &scalar,
                self.shell_state.env_vars.get("IFS").map(String::as_str),
            )
            .into_iter()
            .map(|value| quote_array_value(&value))
            .collect(),
        )
    }

    /// GNU arrayfunc.c:557-605 expand_compound_array_assignment runs brace
    /// expansion on the RAW element words (parse_string_to_word_list
    /// tokenization, arrayfunc.c:581) before any parameter expansion
    /// (expand_words_no_vars -> subst.c:12590 expand_word_list_internal:
    /// WEXP_BRACEEXP precedes WEXP_PARAMEXP, subst.c:12570/13235-13240).
    /// Split the raw `( ... )` body into storage words and brace-expand each
    /// word, re-joining the products as separate elements. A raw
    /// `[sub]=value` word keeps its braces literal: GNU
    /// quote_array_assignment_chars (arrayfunc.c:633-650) quote_assign-wraps
    /// it and marks W_NOGLOB before expansion, so the brace scanner sees a
    /// fully quoted word (`c=([k]={1,2})` stores one literal element).
    fn brace_expand_compound_body_words(&self, value: &str) -> String {
        let Some(inner) = value.strip_prefix('(').and_then(|v| v.strip_suffix(')')) else {
            return value.to_string();
        };
        if !inner.contains('{') {
            return value.to_string();
        }
        let mut products: Vec<String> = Vec::new();
        let mut changed = false;
        for stored_word in crate::executor::assignment_helpers::split_storage_words(inner) {
            if !stored_word.contains('{')
                || stored_word.starts_with(crate::executor::markers::STORAGE_WORD_PREFIX)
                || (stored_word.starts_with('[') && stored_word.contains('='))
            {
                // A fully double-quoted word (\x1d marker) never
                // brace-expands — GNU subst.c:13235 brace_expand_word_list
                // sees words whose W_QUOTED flag the tokenizer preserved,
                // and quoted braces are data.
                products.push(stored_word);
                continue;
            }
            // Decode the lexer's DATA-quote sentinels (E301/E302) back to
            // real quote characters before expanding: GNU braces.c operates
            // on the RAW word (quotes intact), and the brace products are
            // raw word text again — `{"$A","$B"}` yields the products
            // `"$A"` `"$B"` with their member quotes. The downstream
            // compound walkers understand real quote syntax; leaving the
            // sentinels would make the products carry unpaired carriers
            // that storage re-quoting turns into stray quotes.
            let word = crate::executor::markers::restore_bare_sentinels(
                &stored_word,
                // Registry-zone sentinels: a typed `$'\uE301'`/`$'\uE302'`
                // arrives E400-escaped and is user data — only BARE
                // carriers restore (rubash#840).
                &[
                    (crate::executor::markers::ASSIGN_DATA_DQUOTE, "\""),
                    (crate::executor::markers::ASSIGN_DATA_SQUOTE, "'"),
                ],
            );
            let expanded = crate::expand::braces::expand_braces_tagged(&word);
            if expanded.len() > 1 || expanded.first().is_some_and(|p| p.text != word) {
                // rubash#3969: expand_words_no_vars hands every product
                // to expand_word_internal as a fresh word
                // (subst.c:13240-13256), so a raw backquote that never
                // closes — a sequence's `` ` `` element glued to more
                // text, `{a..A}x` / `{a..A}{1..2}` — is the same
                // expand_word_error the command-word path reports
                // (subst.c:11587 `bad substitution: no closing "`" in
                // …`), abandoning the whole assignment. The lone `` ` ``
                // product stays a literal element (subst.c:11574-11576).
                // Judge each product in GNU's expansion order and stop
                // at the first verdict.
                if let Some(tail) = expanded.iter().find_map(|p| {
                    crate::expand::braces::unclosed_backquote_index(&p.text)
                        .map(|index| &p.text[index..])
                }) {
                    self.report_brace_product_backquote_failure(tail);
                    return value.to_string();
                }
                changed = true;
                products.extend(expanded.iter().map(compound_brace_product_transport));
            } else {
                products.push(stored_word);
            }
        }
        if !changed {
            return value.to_string();
        }
        format!("({})", products.join(" "))
    }

    pub(in crate::executor) fn expand_unquoted_parameter_compound_assignment(
        &self,
        value: &str,
    ) -> Option<String> {
        let inner = value.strip_prefix('(')?.strip_suffix(')')?.trim();
        // GNU arrayfunc.c:581 parse_string_to_word_list + subst.c:11881:
        // a single-quoted whole-word element is literal data — the quotes
        // suppress the expansion itself, not just field splitting. Do not
        // claim it here; the plain-element path keeps it literal
        // (rubash#733: `declare d1=('$h')` stores `$h`, not the value of h).
        if inner.len() >= 2 && inner.starts_with('\'') && inner.ends_with('\'') {
            return None;
        }
        let unquoted_inner = strip_matching_quotes(inner);
        let is_quoted = unquoted_inner != inner;
        let parameter = if is_quoted { unquoted_inner } else { inner };
        let fields = self.whole_word_parameter_compound_fields(parameter, is_quoted)?;
        Some(format!("({})", fields.join(" ")))
    }

    /// GNU arrayfunc.c:557 expand_compound_array_assignment on a whole-word
    /// `$name` / `${name...}` element token: expand_words_no_vars
    /// (subst.c:12590) expands the word exactly once from storage — text
    /// that arrived through the variable's value is data, so a `$(...)`
    /// inside it never re-executes — then field-splits the unquoted result
    /// and globs each field. Field-split products are plain words:
    /// W_ASSIGNMENT is set only by the parser on raw `[sub]=value` tokens
    /// (parse.y:5786-5796 read_token_word, `assignment (token,
    /// PST_COMPASSIGN)')`, so assign_compound_array_list
    /// (arrayfunc.c:745-747 `(list->word->flags & W_ASSIGNMENT) && w[0]=='['`)
    /// assigns them sequentially. Tag each field with
    /// ARRAY_FIELD_SPLIT_MARKER so the element splitter does not re-read
    /// `[sub]=` text produced by expansion (issue #198: `var=($value)` with
    /// value='[$(echo total 0)]=1 [2]=2]'). A double-quoted token keeps
    /// W_QUOTED no-split semantics (subst.c:12050 `word->flags & W_NOSPLIT`
    /// arm of expand_word_internal's caller): ONE element, joined text —
    /// `${arr[*]}` joins with IFS[0] there (issue #194). Single-quoted
    /// tokens are literal data and are not claimed (return None).
    /// Whole-token `${var+alt}` / `${var-alt}` (and `:+`/`:-`) compound
    /// elements whose alternate is a double-quoted at-list reference —
    /// `"${name[@]}"`, its slice `"${name[@]:X:Y}"` — or a quoted-empty
    /// word. GNU parameter_brace_expand (case '+'/'-', subst.c:10342/
    /// 10348) expands the alternate via expand_string_for_rhs
    /// (subst.c:7993); a word-list rhs (`l->next`, subst.c:8023-8027)
    /// keeps one element per word through expand_compound_array_assignment
    /// (arrayfunc.c:557), and a quoted-empty alternate is a quoted null
    /// that stores ONE empty element (subst.c:11940-11944). Everything
    /// else returns None and keeps the plain-element path (rubash#315:
    /// `c=( ${b[@]+"${b[@]:0:2}"} )` with b=("" foobar) stores two
    /// elements, `h=( ${b[@]+""} )` stores one empty).
    fn braced_alternate_compound_element_fields(&self, token_raw: &str) -> Option<Vec<String>> {
        let core = crate::executor::markers::trim_bare_sentinel_suffix(
            token_raw.trim_start_matches(ASSIGN_DATA_DQUOTE),
            crate::executor::markers::ASSIGN_DATA_DQUOTE,
        );
        let body = whole_word_braced_parameter_body(core)?;
        let (var_name, alternate, use_when_set, require_non_empty) =
            if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript_str(body, ":+")
            {
                (var_name, alternate, true, true)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript(body, '+')
            {
                (var_name, alternate, true, false)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript_str(body, ":-")
            {
                (var_name, alternate, false, true)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript(body, '-')
            {
                (var_name, alternate, false, false)
            } else {
                return None;
            };
        let value = self.parameter_operator_value(var_name);
        let word_used = if use_when_set {
            value.is_some() && (!require_non_empty || !value.unwrap_or_default().is_empty())
        } else {
            value.is_none() || (require_non_empty && value.unwrap_or_default().is_empty())
        };
        if !word_used {
            // Unused alternate: keep the existing plain-element path (it
            // already expands the parameter's own value for the used side
            // of `-`/`:-`); claiming here would drop `${a[@]-x}`-style
            // value expansions.
            return None;
        }
        // Peel the alternate's ONE outer quote pair (literal `"` or the
        // lexer's E302 wrap); the class claimed here is the quoted at-list.
        let (alt_core, quoted) = if alternate.starts_with('"') && alternate.ends_with('"') {
            (&alternate[1..alternate.len() - 1], true)
        } else if alternate.starts_with(ASSIGN_DATA_DQUOTE)
            && crate::executor::markers::ends_with_bare_sentinel(
                alternate,
                crate::executor::markers::ASSIGN_DATA_DQUOTE,
            )
        {
            (
                crate::executor::markers::trim_bare_sentinel_suffix(
                    alternate.trim_start_matches(ASSIGN_DATA_DQUOTE),
                    crate::executor::markers::ASSIGN_DATA_DQUOTE,
                ),
                true,
            )
        } else {
            (alternate, false)
        };
        if quoted && alt_core.is_empty() {
            // Quoted-empty alternate: one stored empty element (W_HASQUOTEDNULL,
            // subst.c:11940-11944).
            return Some(vec![format!(
                "{ARRAY_FIELD_SPLIT_MARKER}{}",
                quote_compound_field_value("")
            )]);
        }
        if !quoted {
            return None;
        }
        let empty_element = || {
            vec![format!(
                "{ARRAY_FIELD_SPLIT_MARKER}{}",
                quote_compound_field_value("")
            )]
        };
        let Some(list_body) = whole_word_braced_parameter_body(alt_core) else {
            // Not a whole-word braced expansion: a quoted-null rhs (nested
            // unset guard, e.g. `${a[@]+"${a[2]+x}"}`) still stores ONE
            // empty element (quoted_null_braced_alternate).
            return self
                .quoted_null_braced_alternate(alternate)
                .then(empty_element);
        };
        // Slice form `${name[@]:off[:len]}` fans out per element
        // (mirror of the direct-token slice arm above).
        if let Some(((var_name, offset, length), writes)) =
            self.parse_parameter_substring_with_writes(list_body)
        {
            let starred = var_name.ends_with("[*]");
            if let Some(array_name) = var_name
                .strip_suffix("[@]")
                .or_else(|| var_name.strip_suffix("[*]"))
            {
                // rubash#3649: this parse's result is used as the element
                // values, so commit its offset/length arithmetic writes.
                self.queue_pending_subscript_writes(writes);
                let storage = self.parameter_array_storage(array_name)?;
                // Scalar base under [@]/[*]: VT_VARIABLE string slice
                // with the signed length (subst.c:9083; rubash#1600).
                let sliced = if self.parameter_is_array_variable(array_name) {
                    array_parameter_slice(
                        &storage,
                        offset,
                        length.and_then(|length| usize::try_from(length).ok()),
                    )
                } else {
                    self.array_subscript_range_values(array_name, offset, length)
                        .unwrap_or_default()
                };
                return Some(if starred {
                    vec![format!(
                        "{ARRAY_FIELD_SPLIT_MARKER}{}",
                        quote_compound_field_value(&sliced.join(&self.ifs_first_char_separator()))
                    )]
                } else {
                    sliced
                        .iter()
                        .map(|value| {
                            format!(
                                "{ARRAY_FIELD_SPLIT_MARKER}{}",
                                quote_compound_field_value(value)
                            )
                        })
                        .collect()
                });
            }
            return None;
        }
        // Plain `"${name[@]}"` / `"${name[*]}"`: one element per member
        // ([*] joined with IFS[0]).
        let Some((_array_name, storage)) = list_body
            .strip_suffix("[@]")
            .or_else(|| list_body.strip_suffix("[*]"))
            .filter(|array_name| is_shell_name(array_name))
            .and_then(|array_name| {
                self.parameter_array_storage(array_name)
                    .map(|storage| (array_name, storage))
            })
        else {
            return self
                .quoted_null_braced_alternate(alternate)
                .then(empty_element);
        };
        if list_body.ends_with("[*]") {
            return Some(vec![format!(
                "{ARRAY_FIELD_SPLIT_MARKER}{}",
                quote_compound_field_value(
                    &array_values(&storage).join(&self.ifs_first_char_separator())
                )
            )]);
        }
        Some(
            array_values(&storage)
                .into_iter()
                .map(|value| {
                    format!(
                        "{ARRAY_FIELD_SPLIT_MARKER}{}",
                        quote_compound_field_value(&value)
                    )
                })
                .collect(),
        )
    }

    /// A quoted-null alternate rhs: the quoted word expands to nothing
    /// (empty literal, or a nested guard whose parameter is unset under
    /// `+` / empty under `:+`), so the rhs is a QUOTED_NULL word that
    /// still stores ONE empty element (subst.c:8036-8044 QUOTED_NULL +
    /// W_HASQUOTEDNULL through expand_compound_array_assignment).
    /// Decided without expanding the rhs, so expansion side effects
    /// cannot run twice.
    fn quoted_null_braced_alternate(&self, alternate: &str) -> bool {
        let Some(inner) = alternate
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
        else {
            return false;
        };
        if inner.is_empty() {
            return true;
        }
        let Some(body) = whole_word_braced_parameter_body(inner) else {
            return false;
        };
        if let Some((var_name, _)) =
            super::expand_braced_ops::split_once_outside_subscript_str(body, ":+")
        {
            return self
                .parameter_operator_value(var_name)
                .is_none_or(|value| value.is_empty());
        }
        if let Some((var_name, _)) =
            super::expand_braced_ops::split_once_outside_subscript(body, '+')
        {
            return self.parameter_operator_value(var_name).is_none();
        }
        false
    }

    fn whole_word_parameter_compound_fields(
        &self,
        token: &str,
        force_quoted: bool,
    ) -> Option<Vec<String>> {
        let dq_wrapped = token.starts_with(ASSIGN_DATA_DQUOTE)
            && crate::executor::markers::ends_with_bare_sentinel(
                token,
                crate::executor::markers::ASSIGN_DATA_DQUOTE,
            );
        let core = crate::executor::markers::trim_bare_sentinel_suffix(
            token.trim_start_matches(ASSIGN_DATA_DQUOTE),
            crate::executor::markers::ASSIGN_DATA_DQUOTE,
        );
        let unquoted = strip_matching_quotes(core);
        // A list slice (`${@:off:len}`, `${arr[@]:off:len}`) fans out
        // through the dedicated slice arms; never claim it as a
        // single-value element. The `-`/`=`/`?` inside its offset or
        // length arithmetic (e.g. `${@:1:$#-1}`) is not a word
        // operator, but whole_word_parameter_single_value's operator
        // heuristic would misread it as `${name-word}` and collapse
        // the slice into one joined element (rubash#4419).
        if let Some(body) = whole_word_braced_parameter_body(unquoted) {
            if let Some((var_name, _, _)) = self.parse_parameter_substring(body) {
                if var_name == "@"
                    || var_name == "*"
                    || var_name.ends_with("[@]")
                    || var_name.ends_with("[*]")
                {
                    return None;
                }
            }
        }
        // Double quotes suppress field splitting; single quotes additionally
        // suppress the expansion itself, so a `'$v'` element stays literal.
        let is_double_quoted = force_quoted
            || dq_wrapped
            || (unquoted != core && core.starts_with('"') && core.ends_with('"'));
        if !is_double_quoted && unquoted != core {
            return None;
        }
        let value = self.whole_word_parameter_single_value(unquoted, is_double_quoted)?;
        if is_double_quoted {
            // A quoted whole-word element's product is a QUOTED storage
            // word (GNU W_QUOTED): expand_word_internal delivers the
            // parameter result through add_quoted_string (subst.c:11862)
            // -> quote_string (subst.c:4773), so every character is
            // CTLESC-protected when glob_expand_word_list (subst.c:12602)
            // gates on unquoted_glob_pattern_p (pathexp.c:57, `case
            // CTLESC` skips the protected char at pathexp.c:120-122) — a
            // quoted `"$x"` with x='*' is data, never a pattern
            // (rubash#369). Transport it as the plain `"..."` storage
            // word the `store!` products use: the element glob gate
            // (glob.rs compound_element_glob_pattern) treats the quote
            // span as syntax and CTLESC-protects its characters, exactly
            // GNU's re-parse of the element text (arrayfunc.c:575
            // parse_string_to_word_list keeps W_QUOTED per word). The
            // ARRAY_FIELD_SPLIT_MARKER form must NOT be used here: it is
            // the transport for UNQUOTED field-split products, whose
            // quotes are storage serialization DATA and whose fields the
            // marker arm pathname-expands (A=($x) globs); the marker arm
            // runs its glob AFTER unquote_storage_value strips the
            // wrapper, so a marker-tagged quoted product loses its
            // quoting state and globs (arr=("$x") stored the matches).
            return Some(vec![quote_compound_field_value(&value)]);
        }
        // GNU subst.c:13219: an unquoted expansion that produces nothing
        // contributes NO field — `A=($unsetvar)` stores 0 elements
        // (rubash#298; the non-whitespace-IFS split of "" would otherwise
        // yield one empty field). The fields ride as ONE glued storage word
        // (compound_field_split_transport) so an associative consumer can
        // keep them unsplit (arrayfunc.c:630 assign_assoc_from_kvlist) while
        // indexed storage re-splits per field (arrayfunc.c:610).
        if value.is_empty() {
            return Some(Vec::new());
        }
        Some(compound_field_split_transport(
            &value,
            field_split_values_with_ifs(
                &crate::executor::markers::ansi_c_ifs_guard_to_ifs_glue(&value),
                self.shell_state.env_vars.get("IFS").map(String::as_str),
            )
            .into_iter()
            .map(|field| decode_compound_expansion_carriers(&field))
            .collect::<Vec<_>>(),
            &self.ifs_first_char_separator(),
        ))
    }

    /// The single expansion of a whole-word `$name` / `${name...}` parameter
    /// token (shared by the element and `[sub]=` word forms). Returns None
    /// when the token is not a whole-word parameter.
    fn whole_word_parameter_single_value(&self, unquoted: &str, quoted: bool) -> Option<String> {
        if let Some(name) = single_unquoted_parameter_name(unquoted) {
            return Some(self.shell_variable_value(name).unwrap_or_default());
        }
        let body = whole_word_braced_parameter_body(unquoted)?;
        // rubash#4447: a LIST slice body (`${@:off:len}`,
        // `${arr[@]:off:len}`, ...) whose length text starts with `-`
        // is misread by the word-operator probe below as a
        // `${name-word}` expansion -- the `:-` it sees is the slice's
        // length separator, not the default operator. When the body
        // is a valid substring (the verdict parse succeeds), decline
        // the single-value claim so the dedicated slice fan-out arms
        // own the element: a valid out-of-range slice contributes
        // ZERO elements, never one glued empty value. An invalid
        // substring (in-range negative length) keeps today's path,
        // whose expansion raises `substring expression < 0`.
        if let Some((var_name, _, _)) = self.parse_parameter_substring(body) {
            let is_list_form = matches!(var_name, "@" | "*")
                || var_name.ends_with("[@]")
                || var_name.ends_with("[*]");
            if is_list_form {
                return None;
            }
        }
        // Whole-word `${name:=word}` / `${name:-word}` / `${name=word}` /
        // `${name-word}` / `${name:?word}` / `${name?word}`: the operator
        // WORD is the expansion result, so it takes ONE expand_word pass —
        // the same `${}` re-expansion the embedded walker performs — but
        // through this helper the compound splitter sees the token as a
        // whole-word parameter and keeps a quoted token's product glued.
        // GNU `"${v:=x y}"` in `("${v:=x y}")` is wholly W_QUOTED: the
        // default's space is data, storing ONE element `x y` (rubash#432);
        // the generic walker left live IFS whitespace in the product and the
        // re-quoted splitter split it into `x` + `y`. `+`/`:+` alternates
        // keep their dedicated fanout path
        // (braced_alternate_compound_element_fields): when their word is
        // unused the VALUE side expands, with at-list per-word semantics
        // (rubash#315). At-list names (`[@]`/`[*]`) and indirect (`!`) /
        // length (`#`) bodies stay out of this arm for the same reason.
        if let Some(body) = whole_word_braced_parameter_body(unquoted) {
            if !body.starts_with('!') && !body.starts_with('#') {
                let has_word_operator = [":-", ":=", ":?"].iter().any(|op| {
                    super::expand_braced_ops::split_once_outside_subscript_str(body, op).is_some()
                }) || ['-', '=', '?'].iter().any(|op| {
                    super::expand_braced_ops::split_once_outside_subscript(body, *op)
                        .is_some_and(|(var_name, _)| !var_name.ends_with(':'))
                });
                if has_word_operator {
                    let word = format!("${{{body}}}");
                    return Some(if quoted {
                        let value = self.expand_quoted_parameter_word(&word);
                        crate::executor::markers::strip_ifs_glue(
                            &crate::executor::markers::strip_ansi_c_ifs_guard(&value),
                        )
                    } else {
                        self.expand_word(&word)
                    });
                }
            }
        }
        let name = body;
        match self.array_element_parameter_value(name) {
            Some(value) => Some(value),
            None => {
                // Indexed `${arr[*]}`: array_element_parameter_value returns
                // None for `*`/`@` subscripts by design (its single-element
                // contract, arrays/executor.rs), but the whole-word element
                // wants string_list_dollar_star's IFS[0] join of ALL members
                // (subst.c:9210+ list_of_params ->
                // join_array_parameter_values; issue #194:
                // var=( "${arr[*]}" ) is ONE element "A B C").
                let array_name = name
                    .strip_suffix("[*]")
                    .filter(|name| is_shell_name(name))?;
                // rubash#375: dynamic stack arrays join from the live view.
                if let Some(joined) = self.dynamic_array_joined(name) {
                    return Some(joined);
                }
                let storage = self.parameter_array_storage(array_name)?;
                Some(self.join_array_parameter_values(&storage, name))
            }
        }
    }

    /// GNU parse.y:5786-5796 read_token_word sets
    /// W_ASSIGNMENT|W_NOSPLIT|W_NOGLOB on a raw `[sub]=value` compound word
    /// (the `assignment (token, PST_COMPASSIGN)` check), so
    /// expand_words_no_vars expands the whole word as ONE string — no field
    /// split, no glob — and assign_compound_array_list (arrayfunc.c:839-842
    /// `val = w + len + 2`) takes everything after the first `]=` as the
    /// element value verbatim. A `[sub]=$param` / `[sub]="$param"` element
    /// therefore stores the single expanded value at the subscript, and
    /// `[..]=` text inside that value is never re-read as a subscript
    /// (issue #198 matrix: `M=([2]=$v)` with v='[9]=q [r]=w' stores
    /// M[2]='[9]=q [r]=w').
    fn subscripted_parameter_element(
        &self,
        token_raw: &str,
        assoc: bool,
        bare: bool,
    ) -> Option<String> {
        let (sub_end, tail) =
            crate::executor::subscript_expansion::scan_compound_subscript(token_raw, 0)?;
        if tail != crate::executor::subscript_expansion::CompoundSubscriptTail::Assignment {
            return None;
        }
        let after = &token_raw[sub_end + 1..];
        let (operator, rhs) = after
            .strip_prefix("+=")
            .map(|rhs| ("+=", rhs))
            .unwrap_or(("=", after.strip_prefix('=')?));
        let dq_wrapped = rhs.starts_with(ASSIGN_DATA_DQUOTE)
            && crate::executor::markers::ends_with_bare_sentinel(
                rhs,
                crate::executor::markers::ASSIGN_DATA_DQUOTE,
            );
        let core = crate::executor::markers::trim_bare_sentinel_suffix(
            rhs.trim_start_matches(ASSIGN_DATA_DQUOTE),
            crate::executor::markers::ASSIGN_DATA_DQUOTE,
        );
        let unquoted = strip_matching_quotes(core);
        // W_NOSPLIT applies to the whole word regardless of RHS quoting; a
        // single-quoted RHS is literal (no expansion), handled elsewhere.
        if !dq_wrapped && unquoted != core && core.starts_with('\'') {
            return None;
        }
        // rubash#3500: install the element word (or the bare value for an
        // assoc element) around the whole-word expansion, so a bad
        // substitution inside the RHS names the element (GNU subst.c:10278).
        // A quoted value keeps the fragment's own word. The bare
        // (eval-argument) flatten re-serializes the word for eval's
        // re-parse, where the assignment executes afresh with its own
        // declare context, so no word is installed there.
        let rhs_quoted =
            dq_wrapped || (unquoted != core && core.starts_with('"') && core.ends_with('"'));
        let value = match compound_element_diag_word(token_raw, assoc) {
            CompoundElementDiag::Element(word) | CompoundElementDiag::Value(word) if !bare => {
                crate::executor::expand_word::with_pending_diagnostic_raw(&word, false, || {
                    self.whole_word_parameter_single_value(unquoted, rhs_quoted)
                })
            }
            _ => self.whole_word_parameter_single_value(unquoted, rhs_quoted),
        }?;
        Some(format!(
            "{}{}{}",
            &token_raw[..sub_end + 1],
            operator,
            quote_compound_field_value(&value)
        ))
    }

    pub(in crate::executor) fn expand_quoted_array_assignment_value(
        &self,
        value: &str,
    ) -> Option<String> {
        let value = value.strip_prefix(STORAGE_WORD_PREFIX).unwrap_or(value);
        let name = whole_word_braced_parameter_body(value)?;
        let array_name = name
            .strip_suffix("[@]")
            .or_else(|| name.strip_suffix("[*]"))
            .filter(|array_name| is_shell_name(array_name))?;
        // rubash#375: dynamic stack arrays join from the live view.
        if let Some(joined) = self.dynamic_array_joined(name) {
            return Some(joined);
        }
        self.parameter_array_storage(array_name)
            .map(|value| self.join_array_parameter_values(&value, name))
    }

    pub(in crate::executor) fn expand_assignment_value_with_status(
        &mut self,
        name: &str,
        value: &str,
    ) -> (String, Option<i32>) {
        let result = self.expand_assignment_value_result(name, value);
        (result.value, result.substitution_status)
    }
}

/// Whether a compound-assignment element word carries ANY quoting or escape
/// — GNU parse.y:5781 read_token_word sets W_QUOTED for a quoted segment and
/// parse.y:5387 sets `quoted = 1` for every backslash escape, and
/// subst.c:13219 expand_word_list_internal never field-splits a W_QUOTED
/// word. Quoting inside an expansion body does NOT set the outer word's
/// W_QUOTED — `${...}` is consumed by parse.y:3877 parse_matched_pair,
/// `$(...)`/`<(...)`/`>(...)` by parse.y:4451 parse_comsub, and a backtick
/// body by its own matcher — so those spans are skipped. The element's own
/// quoting arrives encoded as: the atomic lexer's U+E302 DQ_DATA wrap, the
/// hoist pass's \x1d quoted-RHS marker, raw `"`/`'` quote characters, a
/// raw backslash escape, or the \x17/\x18 escaped-quote carriers.
fn compound_element_word_is_quoted(token_raw: &str) -> bool {
    if token_raw.starts_with(STORAGE_WORD_PREFIX) || token_raw.starts_with(ASSIGN_DATA_DQUOTE) {
        return true;
    }
    let mut offset = 0usize;
    while offset < token_raw.len() {
        let Some(ch) = token_raw.get(offset..).and_then(|rest| rest.chars().next()) else {
            break;
        };
        let after = &token_raw[offset + ch.len_utf8()..];
        match ch {
            // The assignment hoist's quote carriers (expand_assignment_
            // value_hoisting) stand for source quoting: a hoisted `'`
            // span (E307), `"` span (E302) or `\\` escape (E308) makes
            // the word W_QUOTED exactly like the raw characters
            // (parse.y:5781/5387). The span-CONTENT carriers
            // (E30A/E30B/E30C/E30D) do NOT: they also tag expansion
            // output, which never sets the outer word's quoted bit
            // (rubash#295 — `Y=(B$X)` with backslash/$ data in $X must
            // still field-split).
            '$' if after.starts_with('{') => {
                match crate::executor::parameter_ops::matching_parameter_brace(&after[1..]) {
                    Some(end) => offset += 1 + 1 + end + 1,
                    // Unterminated `${`: the rest is the parameter body.
                    None => return false,
                }
                continue;
            }
            '$' | '<' | '>' if after.starts_with('(') => {
                // $(...) / $((...)) / <(...) / >(...): skip the balanced
                // body — its quotes belong to the substitution, not this
                // word.
                offset += 2;
                let mut depth = 1usize;
                while offset < token_raw.len() && depth > 0 {
                    let Some(body_ch) =
                        token_raw.get(offset..).and_then(|rest| rest.chars().next())
                    else {
                        break;
                    };
                    match body_ch {
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        _ => {}
                    }
                    offset += body_ch.len_utf8();
                }
                continue;
            }
            '`' => {
                offset += 1;
                while offset < token_raw.len() {
                    let Some(body_ch) =
                        token_raw.get(offset..).and_then(|rest| rest.chars().next())
                    else {
                        break;
                    };
                    match body_ch {
                        '\\' => {
                            offset += 1;
                            if let Some(escaped) = token_raw[offset..].chars().next() {
                                offset += escaped.len_utf8();
                            }
                        }
                        '`' => {
                            offset += 1;
                            break;
                        }
                        _ => offset += body_ch.len_utf8(),
                    }
                }
                continue;
            }
            // E400 + c is user data riding transport — the escaped member
            // must not be read as quote syntax (rubash#840).
            ch if ch == crate::executor::markers::LITERAL_CHAR_ESCAPE => {
                offset += ch.len_utf8();
                if let Some(escaped) = token_raw[offset..].chars().next() {
                    offset += escaped.len_utf8();
                }
                continue;
            }
            '"' | '\'' | '\\' | ASSIGN_DATA_DQUOTE => return true,
            ch if ch == crate::executor::markers::ASSIGN_HOISTED_SQUOTE
                || ch == crate::executor::markers::ASSIGN_HOISTED_BACKSLASH =>
            {
                return true
            }
            ch if ch == crate::executor::markers::DATA_SQUOTE
                || ch == crate::executor::markers::DATA_DQUOTE =>
            {
                return true
            }
            _ => {}
        }
        offset += ch.len_utf8();
    }
    false
}

/// Whether the token still carries the assignment hoist's QUOTE carriers
/// (single-quote spans E307, double-quote spans E302, hoisted `\\` E308) —
/// source quoting whose removal belongs to this element pass, not to the
/// storage tokenizer (see compound_plain_element_value_fields).
/// The list a glued quoted span expands to (rubash#2417).
enum GluedListKind {
    /// `${name[@]}` — the array's values.
    ArrayAt(String),
    /// `${!name[@]}` — the array's keys (name carries the `[@]`).
    IndirectKeys(String),
    /// `${!prefix@}` — variable names with the prefix.
    IndirectNames(String),
    /// `"${@}"` / `"$@"` — positional parameters.
    Positional,
}

/// One quoted list span located in a compound element token: the text
/// before the span ends at `prefix_end` (char index), the text after
/// the span resumes at `resume`.
struct GluedListSpan {
    prefix_end: usize,
    resume: usize,
    kind: GluedListKind,
}

fn glued_list_kind(body: &str) -> Option<GluedListKind> {
    if body == "@" {
        return Some(GluedListKind::Positional);
    }
    if let Some(rest) = body.strip_prefix('!') {
        if let Some(name) = rest.strip_suffix("[@]") {
            return is_shell_name(name).then(|| GluedListKind::IndirectKeys(rest.to_string()));
        }
        if let Some(prefix) = rest.strip_suffix('@') {
            return (!prefix.is_empty() && is_shell_name(prefix))
                .then(|| GluedListKind::IndirectNames(prefix.to_string()));
        }
        return None;
    }
    if let Some(name) = body.strip_suffix("[@]") {
        return is_shell_name(name).then(|| GluedListKind::ArrayAt(name.to_string()));
    }
    None
}

/// Match a list span at the `$` position `dollar` (a `${...}` with a
/// simple list body, or `$@`): returns the index just past the span's
/// closing `}` (or past the `@`) and the list kind. Bodies with
/// operators, slices or patterns are not list spans — other arms own
/// those shapes.
fn match_glued_list_span_at(chars: &[char], dollar: usize) -> Option<(usize, GluedListKind)> {
    if chars.get(dollar + 1) == Some(&'@') {
        return Some((dollar + 2, GluedListKind::Positional));
    }
    if chars.get(dollar + 1) != Some(&'{') {
        return None;
    }
    let mut body = String::new();
    let mut index = dollar + 2;
    while let Some(&ch) = chars.get(index) {
        if ch == '}' {
            return glued_list_kind(&body).map(|kind| (index + 1, kind));
        }
        if !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | '[' | ']' | '@' | '*' | '!')) {
            return None;
        }
        body.push(ch);
        index += 1;
    }
    None
}

/// Find the first quoted list span in a compound element token at or
/// after char index `from`. Delimiter spellings: raw `"`, the hoisted
/// ASSIGN_DATA_DQUOTE carrier, and `\"` (whose quote character is data
/// and stays in the glued text — only the span is syntax there).
/// Single-quoted text, backquote units and $( )/${ } units are skipped
/// whole: a span inside one belongs to that unit, not to the element.
fn find_glued_list_span(chars: &[char], from: usize) -> Option<GluedListSpan> {
    let mut index = from;
    let mut single = false;
    while index < chars.len() {
        let ch = chars[index];
        if single {
            if ch == '\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        match ch {
            '\\' => {
                if chars.get(index + 1) == Some(&'"') {
                    if let Some((after, kind)) = match_glued_list_span_at(chars, index + 2) {
                        if chars.get(after) == Some(&'\\') && chars.get(after + 1) == Some(&'"') {
                            return Some(GluedListSpan {
                                prefix_end: index + 2,
                                resume: after,
                                kind,
                            });
                        }
                    }
                }
                index += 2;
            }
            '\'' => {
                single = true;
                index += 1;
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
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = crate::lexer::skip_parenthesized_unit_corrected(chars, index + 1)?;
            }
            '$' if chars.get(index + 1) == Some(&'{') => {
                index = skip_braced_case_pattern_unit(chars, index + 1)? + 1;
            }
            '"' | ASSIGN_DATA_DQUOTE => {
                // A list span anywhere inside this quoted region is a
                // glued quoted span; the region's own text on either
                // side of it rides in the fold's text segments (the
                // delimiters included — the segment expansion drops
                // them again). Nested units inside the region are
                // skipped whole.
                let mut inner = index + 1;
                while inner < chars.len() && chars[inner] != ch {
                    if chars[inner] == '\\' && ch == '"' {
                        inner += 2;
                        continue;
                    }
                    if chars[inner] == '$' && chars.get(inner + 1) == Some(&'(') {
                        {
                            let end =
                                crate::lexer::skip_parenthesized_unit_corrected(chars, inner + 1)?;
                            inner = end;
                            continue;
                        }
                    }
                    if chars[inner] == '$' {
                        if let Some((after, kind)) = match_glued_list_span_at(chars, inner) {
                            return Some(GluedListSpan {
                                prefix_end: inner,
                                resume: after,
                                kind,
                            });
                        }
                        if chars.get(inner + 1) == Some(&'{') {
                            {
                                let close = skip_braced_case_pattern_unit(chars, inner + 1)?;
                                inner = close + 1;
                                continue;
                            }
                        }
                    }
                    inner += 1;
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    None
}

pub(in crate::executor) fn token_has_hoisted_quote_carriers(token_raw: &str) -> bool {
    // BARE sentinels only: the escaped member of an `E400 + c` pair is
    // user data, not a hoisted carrier (rubash#840).
    [
        crate::executor::markers::ASSIGN_HOISTED_SQUOTE,
        crate::executor::markers::ASSIGN_DATA_DQUOTE,
        crate::executor::markers::ASSIGN_HOISTED_BACKSLASH,
    ]
    .iter()
    .any(|sentinel| crate::executor::markers::contains_bare_sentinel(token_raw, *sentinel))
}

/// Quote removal + field splitting + re-serialization for the assignment
/// hoist's carriers, run where a final element token list is produced (GNU
/// expand_word_internal already removed the quoting and split the merged
/// word: parse.y:5419-5436 parse_matched_pair drops the `'` delimiters,
/// subst.c:11881+ case '\''; word_list_split -> list_string splits only
/// the bytes that are neither inside quote spans nor CTLESC-protected).
/// Each field is re-serialized as STORAGE SYNTAX so the storage passes
/// reproduce GNU's per-character provenance: E307/E302 span content is
/// re-wrapped in `'...'` (literal data — the CTLESC protection GNU's
/// add_quoted_string gave quoted bytes), while expansion output and bare
/// literal text stay UNQUOTED so pathname expansion still globs them (GNU
/// probes 2026-09-29: `Y=($X'Q2')` with X='a*b' globs to the matching
/// file; `("$D"/*.txt)` stores the directory's files, issue #148). The
/// expansion carriers E30A/E30B/E30C/E30D re-encode as shell-escaped data
/// (`$`, `` ` ``, `\\`) that the storage unquote decodes back to one
/// literal character. Outside the spans, an E309-tagged whitespace
/// character (the walker's unquoted-expansion mark) and any live IFS
/// character (from unquoted expansion output or literal word text) end a
/// field; empty fields drop like GNU's field splitting.
pub(in crate::executor) fn split_requoted_hoisted_compound_word(
    text: &str,
    ifs: Option<&str>,
) -> Vec<String> {
    fn push_span_char(current: &mut String, ch: char) {
        if ch == '\'' {
            current.push_str("'\\''");
        } else {
            current.push(ch);
        }
    }
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        let in_span = in_single || in_double;
        match ch {
            // E400 + c is the literal-char escape: the pair is user data
            // riding transport — copy it verbatim so the escaped member
            // never satisfies a quote/carrier arm below (rubash#840).
            crate::executor::markers::LITERAL_CHAR_ESCAPE => {
                current.push(ch);
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            crate::executor::markers::ASSIGN_HOISTED_SQUOTE if !in_double => {
                in_single = !in_single;
                current.push('\'');
            }
            crate::executor::markers::ASSIGN_DATA_DQUOTE if !in_single => {
                in_double = !in_double;
                current.push('\'');
            }
            crate::executor::COMPOUND_EXPANSION_WS_TAG if !in_span => {
                // Unquoted-expansion whitespace: GNU's split boundary
                // (list_string). Drop the tag and the character.
                let _ = chars.next();
                if !current.is_empty() {
                    fields.push(std::mem::take(&mut current));
                }
            }
            crate::executor::COMPOUND_EXPANSION_WS_TAG => {
                // Defensive: a tagged character inside a span is glued.
                if let Some(tagged) = chars.next() {
                    push_span_char(&mut current, tagged);
                }
            }
            crate::executor::markers::ANSI_C_IFS_GUARD => {
                // A decoded $'...' blank (lexer/quotes.rs
                // escape_decoded_ansi_c_quotes): the guard makes the byte
                // after it quoted data: GNU parse.y:5564-5571 hands the
                // decoded span back wrapped by sh_single_quote, so the
                // byte can never field-split. The walker's re-wrap is raw
                // '...' text, which this splitter does not track as a
                // span, so without this arm the guarded byte fell to the
                // bare-IFS arm and split the element (rubash#4200:
                // `f=('a'$'x\ty')` stored `ax y`). Glue the pair into
                // the field; the storage unquote strips the guard.
                current.push(ch);
                if let Some(guarded) = chars.next() {
                    current.push(guarded);
                }
            }
            ch if !in_span && ifs.is_some_and(|ifs| ifs.contains(ch)) => {
                if !current.is_empty() {
                    fields.push(std::mem::take(&mut current));
                }
            }
            ch if in_span => push_span_char(&mut current, ch),
            // Data characters ride as their CARRIERS, not decoded text:
            // the storage boundary's unquote pass decodes them after its
            // quote removal (unquote_storage_value / restore_quote_
            // markers), exactly like branch-2 tokens — decoding them to
            // `\\` here re-armed the double unescape and ate the
            // backslashes again (rubash#295).
            crate::executor::markers::ASSIGN_HOISTED_BACKSLASH => {
                current.push(crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH)
            }
            '\\' => {
                // parse.y:5368-5397 read_token_word: an unquoted backslash
                // removes itself and keeps the next character literal. The
                // pair is already valid storage syntax — keep it verbatim
                // like a branch-2 token.
                current.push('\\');
                if let Some(escaped) = chars.next() {
                    current.push(escaped);
                }
            }
            crate::executor::markers::ASSIGN_SQ_DOLLAR
            | crate::executor::markers::ASSIGN_SQ_BACKTICK
            | crate::executor::markers::ASSIGN_SQ_BACKSLASH
            | crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH => current.push(ch),
            other => current.push(other),
        }
    }
    if !current.is_empty() {
        fields.push(current);
    }
    fields
}

/// Decode the walker's expansion-result protection carriers (E30D data
/// backslash, E30A data `$`, E30B data backtick; E30C is the hoisted-span
/// content form of a data backslash) to their visible characters. Called
/// where compound element text becomes a FINAL storage token; boundaries
/// that re-parse the text instead (dequote_compound_element_rhs,
/// unquote_storage_value, expand_compound_assignment_rhs) decode after
/// their own unescape pass, mirroring GNU's CTLESC-protected expansion
/// bytes surviving until the last dequote (subst.c:11862 -> subst.c:4807).
pub(in crate::executor) fn decode_compound_expansion_carriers(text: &str) -> String {
    // E400-aware (rubash#840 divergence 3): every sentinel here is
    // registry-zone, so a typed `$'\uE30x'` arrives as the escaped member
    // of an E400 literal-char pair and is user data — only BARE carriers
    // decode, and the pair rides through to the boundary that resolves it.
    // The old blind `.replace()` chain read the escaped member as live
    // protocol: `a=($'\uE30D')` stored `E400 + \` where GNU keeps U+E30D.
    crate::executor::markers::restore_bare_sentinels(
        text,
        &[
            (crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH, "\\"),
            (crate::executor::markers::ASSIGN_SQ_DOLLAR, "$"),
            (crate::executor::markers::ASSIGN_SQ_BACKTICK, "`"),
            (crate::executor::markers::ASSIGN_SQ_BACKSLASH, "\\"),
            (crate::executor::markers::ASSIGN_EXPANSION_DQUOTE, "\""),
            (crate::executor::markers::ASSIGN_EXPANSION_SQUOTE, "'"),
        ],
    )
}

/// GNU quote removal for the interior of a wholly double-quoted compound
/// element whose expansion already ran (subst.c:4807 dequote_string over
/// a Q_DOUBLE_QUOTES span). The compound walker preserves source escape
/// pairs verbatim (embedded_parameters preserve_quotes arm) so the
/// tokenize-then-dequote order can run at the storage boundary -- but the
/// two wholly-quoted arms of compound_plain_element_value_fields strip
/// the delimiters and re-serialize with quote_array_value, whose escaping
/// froze the still-escaped source text as data (niubash#1312:
/// `c=("x\"$name\"")` stored `x\"M\"` where GNU stores `x"M"`). Decode
/// the pairs here, before decode_compound_expansion_carriers: at this
/// point a bare `\` is always source text -- expansion-result backslashes
/// still ride as ASSIGN_EXPANSION_BACKSLASH / ASSIGN_SQ_BACKSLASH
/// carriers -- and the hoisted form of a source `\\` pair
/// (ASSIGN_HOISTED_BACKSLASH) first folds to that same carrier, mirroring
/// split_requoted_hoisted_compound_word's E308 arm. Inside double quotes
/// a backslash keeps its special meaning only before $, `, ", \ and
/// newline (syntax.h:26 slashify_in_quotes); before any other character
/// both bytes survive.
/// The fold is E400-aware (restore_bare_sentinels): a typed literal
/// U+E308 arrives as the escaped member of an E400 pair and is user
/// data, never a hoisted carrier -- a blind .replace() read it as
/// protocol and stored U+E30D instead.
fn dequote_compound_dquote_interior(text: &str) -> String {
    let text = crate::executor::markers::restore_bare_sentinels(
        text,
        &[(
            crate::executor::markers::ASSIGN_HOISTED_BACKSLASH,
            crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH_STR,
        )],
    );
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some(next @ ('$' | '`' | '"' | '\\')) => out.push(next),
            Some('\n') => {}
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// The visible expansion text of a compound element: strip the walker's
/// U+E309 expansion-whitespace tags (embedded_mutations
/// mark_expansion_whitespace), the U+E302 wrap, and the \x17/\x18
/// data-quote carriers (embedded_parameters.rs expand_..._inner,
/// preserve_quotes arms). Field splitting and element storage both consume
/// visible text; quote DELIMITERS the walker preserved are the caller's to
/// strip (only a raw-quoted element carries them).
fn compound_element_expansion_text(expanded: &str) -> String {
    let mut text = crate::executor::markers::restore_bare_sentinels(
        &expanded
            .replace(crate::executor::markers::DATA_SQUOTE, "'")
            .replace(crate::executor::markers::DATA_DQUOTE, "\""),
        // E309 is registry-zone: a typed `$'\uE309'` arrives E400-escaped
        // and is user data — strip only the BARE tag (rubash#840).
        &[(crate::executor::markers::COMPOUND_EXPANSION_WS_TAG, "")],
    );
    // The E302 wrap is only removable when it wraps the WHOLE token
    // (leading AND trailing delimiter — the atomic lexer's DQ_DATA wrap).
    // A mixed word (`\u{E302}$W\u{E302}Q`) keeps its leading delimiter so
    // the span-aware splitter still sees the quoted region; a blind
    // trim_matches dropped it and the span content field-split
    // (`Z2=("$W"Q)` with W='a b' became two elements, rubash#295).
    if text.starts_with(ASSIGN_DATA_DQUOTE)
        && crate::executor::markers::ends_with_bare_sentinel(
            &text,
            crate::executor::markers::ASSIGN_DATA_DQUOTE,
        )
        && text.chars().count() >= 2
    {
        let char_count = text.chars().count();
        text = text
            .chars()
            .skip(1)
            .take(char_count.saturating_sub(2))
            .collect();
    }
    let text = text;
    // Command-substitution output spliced by the walker carries its
    // protection carriers (`$`->\x1f DATA_DOLLAR, backtick->\x1a,
    // backslash->\x15, control bytes as U+E319<hex>; payload escapes). At this element-text boundary they must decode to real
    // characters before quote_array_value serializes them — GNU's spliced
    // comsub bytes (subst.c:6682 read_comsub output) are plain word data
    // and are stored verbatim (issue #249: a compgen -P '$' prefix
    // vanished from COMPREPLY=($(compgen ...))). Genuine control-byte
    // data travels as U+E000 raw-byte pairs (never bare C0), so the
    // restore cannot touch it.
    crate::executor::execution_misc::decode_command_substitution_payload(
        &crate::executor::execution_misc::restore_command_substitution_output(&text),
    )
}

/// Byte ranges `[start, end)` of every top-level `${...}` braced-parameter
/// region in `value` (closing `}` inclusive), skipping single-quoted text and
/// whole command-substitution bodies — the same `${` + matching_parameter_brace
/// walk the `:=` pre-scan uses (apply_parameter_assignment_expansions_in_word).
/// A `${` without a matching `}` is left unrecorded (the walker reports it).
fn top_level_braced_parameter_regions(
    value: &str,
    spans: &[crate::executor::substitution_metadata::SubstitutionSpan],
) -> Vec<(usize, usize)> {
    let span_ends_by_start: std::collections::HashMap<usize, usize> =
        spans.iter().map(|span| (span.start, span.end)).collect();
    let bytes = value.as_bytes();
    let mut regions = Vec::new();
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    while index < bytes.len() {
        let ch = bytes[index];
        if ch == b'\\' && !single {
            index += 2;
            continue;
        }
        if ch == b'\'' && !double {
            single = !single;
            index += 1;
            continue;
        }
        if ch == b'"' && !single {
            double = !double;
            index += 1;
            continue;
        }
        if single {
            index += 1;
            continue;
        }
        if let Some(&span_end) = span_ends_by_start.get(&index) {
            index = span_end;
            continue;
        }
        if ch == b'$' && bytes.get(index + 1) == Some(&b'{') {
            let body_start = index + 2;
            if let Some(end) = matching_parameter_brace(&value[body_start..]) {
                regions.push((index, body_start + end + 1));
                index = body_start + end + 1;
                continue;
            }
        }
        index += 1;
    }
    regions
}

/// Byte ranges `[start, end)` of every top-level arithmetic region
/// (`$((...))` / `$[...]`, closing delimiter inclusive) in `value` —
/// the sibling of `top_level_braced_parameter_regions` for the other
/// expansion unit GNU keeps whole (subst.c:10862 chk_arithsub ->
/// expand_arith_string -> evalexp). The walk mirrors the braced one
/// (backslash, quote state, whole command-substitution spans skipped);
/// each region's end is measured by the embedded walker's own
/// extraction collectors, so the extent is the extraction the
/// evaluator itself performs, not a second scanner. A `$((` that
/// GNU's chk_arithsub verdict calls a command substitution
/// (dollar_double_paren_is_arithmetic == false) is not a region, and
/// an unclosed unit is left unrecorded (the walker reports it).
fn top_level_arithmetic_regions(
    value: &str,
    spans: &[crate::executor::substitution_metadata::SubstitutionSpan],
) -> Vec<(usize, usize)> {
    let span_ends_by_start: std::collections::HashMap<usize, usize> =
        spans.iter().map(|span| (span.start, span.end)).collect();
    let bytes = value.as_bytes();
    let mut regions = Vec::new();
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    while index < bytes.len() {
        let ch = bytes[index];
        if ch == b'\\' && !single {
            index += 2;
            continue;
        }
        if ch == b'\'' && !double {
            single = !single;
            index += 1;
            continue;
        }
        if ch == b'"' && !single {
            double = !double;
            index += 1;
            continue;
        }
        if single {
            index += 1;
            continue;
        }
        if let Some(&span_end) = span_ends_by_start.get(&index) {
            index = span_end;
            continue;
        }
        if ch == b'$'
            && ((bytes.get(index + 1) == Some(&b'(')
                && bytes.get(index + 2) == Some(&b'(')
                && crate::lexer::dollar_double_paren_is_arithmetic(&value[index + 1..]))
                || bytes.get(index + 1) == Some(&b'['))
        {
            if let Some(end) = arithmetic_region_end(value, index) {
                regions.push((index, end));
                index = end;
                continue;
            }
        }
        index += 1;
    }
    regions
}

/// End byte (exclusive) of the arithmetic unit opening at `start`
/// (`$((` or `$[`), measured by running the embedded walker's own
/// extraction collectors over the tail and counting what they leave
/// unconsumed. `None` when the unit never closes.
fn arithmetic_region_end(value: &str, start: usize) -> Option<usize> {
    let tail = &value[start..];
    let mut chars = tail.chars().peekable();
    let closed = if tail.starts_with("$((") {
        chars.next();
        chars.next();
        chars.next();
        crate::executor::embedded_mutations::collect_dollar_paren_arithmetic_expansion(&mut chars).1
    } else if tail.starts_with("$[") {
        chars.next();
        chars.next();
        crate::executor::embedded_mutations::collect_dollar_bracket_arithmetic_expansion(
            &mut chars, false,
        )
        .1
    } else {
        return None;
    };
    if !closed {
        return None;
    }
    let remaining: usize = chars.map(|ch| ch.len_utf8()).sum();
    Some(start + tail.len() - remaining)
}

/// Split a compound assignment body into element tokens, treating single
/// quotes, double quotes and the hoisted DQ_DATA marker as quoting, so a
/// quoted space (`("a b"` hoisted to `(\u{E302}a b\u{E302}`) stays inside its
/// token. Tokens keep every character verbatim; only unquoted whitespace
/// separates elements.
pub(in crate::executor) fn split_compound_element_words(value: &str) -> Vec<String> {
    const DQ_DATA: char = crate::executor::markers::ASSIGN_DATA_DQUOTE;
    // The hoisted single-quote sentinel (expand_assignment_value_hoisting):
    // `'q k'` arrives as E307 q k E307 and must still count as ONE element
    // or the kv-pair key/value parity in the assoc tilde pass shifts.
    const SQ_DATA: char = crate::executor::markers::ASSIGN_HOISTED_SQUOTE;
    let mut tokens = Vec::new();
    let mut token = String::new();
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut chars = value.char_indices().peekable();
    while let Some((offset, ch)) = chars.next() {
        if escaped {
            token.push(ch);
            escaped = false;
            continue;
        }
        // GNU parse.y:3629-3642 read_token: a word-start `#' comments out
        // the rest of the line; parse.y:7131-7135 admits newlines inside a
        // compound assignment, so comment lines yield no elements here
        // either. `token` empty = word start (mid-word `a#b` is literal).
        if ch == '#' && !single && !double && token.is_empty() {
            for (_, comment_ch) in chars.by_ref() {
                if comment_ch == '\n' {
                    break;
                }
            }
            continue;
        }
        if ch == '$' && !single && matches!(chars.peek(), Some((_, '{'))) {
            // A `${...}` body is scanned by GNU parse_matched_pair with its
            // own nested-pair quote state: body quotes neither split the
            // element here nor leak into the element-level quote state
            // (array6.sub: ("${a[@]/#/"-iname '"}")).
            token.push(ch);
            token.push('{');
            chars.next();
            let rest = &value[offset + 2..];
            if let Some(scan) = scan_braced_parameter_body(
                rest,
                BraceContext {
                    outer_double_quote: double,
                    posix: false,
                    replacement_context: false,
                    initial_state: DolbraceState::Param,
                },
            ) {
                token.push_str(&rest[..scan.end]);
                for _ in 0..rest[..scan.end].chars().count() {
                    chars.next();
                }
            }
            continue;
        }
        if ch == '$' && !single && matches!(chars.peek(), Some((_, '('))) {
            // GNU parse.y:4473 parse_comsub: the $(...) body is scanned by
            // shell_getc under its own quoting state, so quotes inside the
            // command substitution neither split the element nor leak into
            // the element-level quote state (assoc11.sub: the ' inside
            // $(echo 'foo[bar') must not swallow the following words).
            token.push(ch);
            let rest = &value[offset + 1..];
            let rest_chars: Vec<char> = rest.chars().collect();
            if let Some(end) = crate::lexer::skip_parenthesized_unit_corrected(&rest_chars, 0) {
                let unit: String = rest_chars[..end].iter().collect();
                token.push_str(&unit);
                for _ in 0..end {
                    chars.next();
                }
            } else {
                token.push('(');
                chars.next();
            }
            continue;
        }
        // GNU parse.y:5635-5651 read_token_word under PST_COMPASSIGN: an
        // element-LEADING `[` (token_index == 0, parse.y:5637) consumes the
        // matched `[...]` span into the element word via parse_matched_pair
        // (P_ARRAYSUB) — the span's interior, quoted `]`s and spaces
        // included, is word DATA (strcpy at parse.y:5646), and the word
        // CONTINUES past the `]` (`[a b]*` is one element ending at the
        // next shellbreak). Without a following `=` the element is a plain
        // bracket-glob word whose expansion runs later
        // (expand_words_no_vars, arrayfunc.c:610: quote removal + pathname
        // expansion, no field splitting — `[ empty ]` matches a one-char
        // file, rubash#391).
        if !single && !double && ch == '[' && token.is_empty() {
            // The walk must see the hoisted quote sentinels (E307/E302,
            // expand_assignment_value_hoisting) as the quotes they stand
            // for — a `]` inside them is data. The pushed token keeps the
            // sentinels verbatim; only this span walk reads the shadow.
            // perf: measure the span on the string itself — the old
            // `value[offset..].chars().collect::<Vec<char>>()` (plus its
            // shadow copy) of the whole rest made every element cost
            // O(remaining input), i.e. the whole split O(n^2)
            // (a=([0]="0" ...) 8k ~850ms, 20k ~5.2s). Same span, no
            // collect; `compound_subscript_span_len` keeps the
            // sentinel-as-quote rule.
            let rest = &value[offset..];
            if let Some(end) = compound_subscript_span_len(rest) {
                token.push_str(&rest[..end]);
                // The leading `[` (one byte) was already consumed by the
                // iterator's `chars.next()`; advance past the span's
                // remaining end - 1 bytes.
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
        // `@ * + ? !`): under the extglob gate a pattern operator directly
        // before `(` consumes the balanced group into the element word
        // (parse_matched_pair), so `@(a | b)` is ONE element — spaces
        // inside the group never split it (rubash#389). Quotes (including
        // the hoisted sentinels above) and backslashes keep the operator
        // inert, exactly like the parse-time admission.
        if !single
            && !double
            && matches!(ch, '@' | '*' | '+' | '?' | '!')
            && matches!(chars.peek(), Some((_, '(')))
            && crate::lexer::parse_extended_glob()
        {
            token.push(ch);
            chars.next();
            let rest: Vec<char> = value[offset + 1..].chars().collect();
            if let Some(end) = crate::lexer::extglob_pattern_group_len(&rest, 0) {
                token.push_str(&rest[..end].iter().collect::<String>());
                // The opening `(` was already consumed by chars.next()
                // above; the walker's span covers it, so advance only the
                // remaining end - 1 characters.
                for _ in 1..end {
                    chars.next();
                }
            }
            continue;
        }
        match ch {
            '\\' if !single => {
                token.push(ch);
                escaped = true;
            }
            '\'' if !double => {
                single = !single;
                token.push(ch);
            }
            '"' if !single => {
                double = !double;
                token.push(ch);
            }
            SQ_DATA if !double => {
                single = !single;
                token.push(ch);
            }
            DQ_DATA if !single => {
                double = !double;
                token.push(ch);
            }
            ch if ch.is_whitespace() && !single && !double => {
                if !token.is_empty() {
                    tokens.push(std::mem::take(&mut token));
                }
            }
            ch => token.push(ch),
        }
    }
    if !token.is_empty() {
        tokens.push(token);
    }
    tokens
}

/// Byte length (ending just past the closer) of the `[...]` element-leader
/// span at `text[0]` — the same scan as `lexer::arraysub_span_len` (GNU
/// parse.y:5635-5651 read_token_word under PST_COMPASSIGN, parse_matched_pair
/// P_ARRAYSUB: quotes/escapes recurse, nested `[` pairs count, everything
/// else is span data), but over the string itself so the splitter never
/// collects the whole rest of the input per element (that collect was the
/// compound-literal O(n^2)), and with the hoisted quote sentinels (E307/E302,
/// expand_assignment_value_hoisting) counting as quotes like the shadow walk
/// it replaces. Returns a byte index, always a char boundary (it stops just
/// past the ASCII `]`).
fn compound_subscript_span_len(text: &str) -> Option<usize> {
    let mut bytes = text.char_indices();
    match bytes.next() {
        Some((_, '[')) => {}
        _ => return None,
    }
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    for (off, ch) in bytes {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if !single => escaped = true,
            '\'' | crate::executor::markers::ASSIGN_HOISTED_SQUOTE if !double => {
                single = !single;
            }
            '"' | crate::executor::markers::ASSIGN_DATA_DQUOTE if !single => {
                double = !double;
            }
            '[' if !single && !double => depth += 1,
            ']' if !single && !double => {
                depth -= 1;
                if depth == 0 {
                    return Some(off + 1);
                }
            }
            _ => {}
        }
    }
    None
}

fn preserve_prompt_escapes(value: &str) -> String {
    const PROTECTED_PROMPT_ESCAPE: char = crate::executor::markers::PROMPT_ESCAPE_GUARD;
    let mut preserved = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(&next_ch @ ('!' | '#')) = chars.peek() {
                preserved.push(PROTECTED_PROMPT_ESCAPE);
                preserved.push(next_ch);
                chars.next();
                continue;
            }
        }
        preserved.push(ch);
    }
    // E400-aware restore (rubash#3016, same family as #735 and #840
    // divergence 3): a BARE guard is one this function just introduced
    // for `\!` / `\#` and maps back to `\`; an `E400 + E316` pair is
    // user data (typed `$'\uE316'`, E400-escaped at entry by
    // `push_literal_char`) and copies verbatim. The blind
    // `.replace(E316, "\\")` this supersedes read the escaped member of
    // a user pair as live protocol, consumed the E316, and left a stray
    // E400 that the output decoder folded to a backslash.
    crate::executor::markers::restore_bare_sentinels(&preserved, &[(PROTECTED_PROMPT_ESCAPE, "\\")])
}

/// Quote-aware rewrite of $"..." into "..." for assignment expansion
/// (GNU parse.y:4096). Only a `$` immediately followed by an opening double
/// quote is rewritten: the scan tracks single- and double-quoted spans so a
/// `$` inside them ("a$"x", '...$"...') keeps its literal meaning, and
/// backslash escapes are passed through untouched.
fn normalize_dollar_double_quotes(value: &str) -> std::borrow::Cow<'_, str> {
    let needs_rewrite = value
        .chars()
        .zip(value.chars().skip(1))
        .any(|(ch, next)| ch == '$' && next == '"');
    if !needs_rewrite {
        return std::borrow::Cow::Borrowed(value);
    }
    let mut output = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    while let Some(ch) = chars.next() {
        if escaped {
            output.push('\\');
            output.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '\'' if !in_double => {
                in_single = !in_single;
                output.push(ch);
            }
            '"' if !in_single => {
                in_double = !in_double;
                output.push(ch);
            }
            '$' if !in_single && !in_double && chars.peek() == Some(&'"') => {
                // Drop the locale-quote dollar; the quote stays.
            }
            _ => output.push(ch),
        }
    }
    std::borrow::Cow::Owned(output)
}

/// Remove CTLESC (\x11) sentinels the lexer inserts before quoted glob
/// metacharacters (*?[!@+). Mirrors glob.rs `dequote_pathname`: the \x11
/// is a marker, the following character is the data it protects.
fn dequote_ctlesc(value: &str) -> String {
    crate::executor::markers::dequote_ctlesc_pairs(value)
}

/// True when `word` still carries quote syntax at the WORD level. Raw
/// `'`/`"` characters inside `${...}`, `$(...)`, `$'...'`, or backtick
/// bodies belong to that expansion (the lexer keeps those bodies verbatim)
/// and do not count - GNU dequote_word only strips quote syntax the parser
/// placed on the original word.
fn word_level_quote_syntax(word: &str) -> bool {
    let bytes = word.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 1,
            b'\'' | b'"' => return true,
            b'`' => {
                index += 1;
                while index < bytes.len() && bytes[index] != b'`' {
                    index += if bytes[index] == b'\\' { 2 } else { 1 };
                }
            }
            b'$' => match bytes.get(index + 1) {
                Some(b'{') => match matching_parameter_brace(&word[index + 2..]) {
                    Some(close) => index += 2 + close,
                    None => index += 1,
                },
                Some(b'(') => {
                    let mut depth = 1usize;
                    index += 2;
                    while index < bytes.len() && depth > 0 {
                        match bytes[index] {
                            b'\\' => index += 1,
                            b'(' => depth += 1,
                            b')' => depth -= 1,
                            _ => {}
                        }
                        index += 1;
                    }
                    continue;
                }
                Some(b'\'') => {
                    index += 2;
                    while index < bytes.len() && bytes[index] != b'\'' {
                        index += if bytes[index] == b'\\' { 2 } else { 1 };
                    }
                }
                _ => {}
            },
            _ => {}
        }
        index += 1;
    }
    false
}
