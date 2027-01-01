//! Diagnostic rendering helpers for compound assignment elements.

use super::*;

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
pub(in crate::executor) enum CompoundElementDiag {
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

pub(in crate::executor) fn compound_element_diag_word(
    token_raw: &str,
    assoc: bool,
) -> CompoundElementDiag {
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
pub(in crate::executor) fn compound_brace_product_transport(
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
