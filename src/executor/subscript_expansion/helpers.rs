use super::*;

/// Whether the text after a `[`+subscript+`]` span continues an element
/// assignment (`=`/`+=`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::executor) enum CompoundSubscriptTail {
    Assignment,
    Other,
}

/// Scan `text` for the `]` closing a `[sub]` span starting at `start`
/// (which must index a `[`), honoring backslash escapes, single and double
/// quotes, `$(`/`${` nesting and nested `[`/`]` pairs — mirroring GNU's
/// `skipsubscript` + `parse_string_to_word_list` handling of the stored
/// compound text. Returns (index of `]`, tail classification).
pub(in crate::executor) fn scan_compound_subscript(
    text: &str,
    start: usize,
) -> Option<(usize, CompoundSubscriptTail)> {
    let bytes = text.as_bytes();
    let mut pos = start + 1;
    let mut bracket_depth = 1usize;
    let mut paren_depth = 0usize;
    let mut brace_depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    while pos < bytes.len() {
        match bytes[pos] {
            b'\\' if !in_single => pos += 1,
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'$' if !in_single && !in_double => match bytes.get(pos + 1) {
                Some(b'(') => {
                    paren_depth += 1;
                    pos += 1;
                }
                Some(b'{') => {
                    brace_depth += 1;
                    pos += 1;
                }
                _ => {}
            },
            b'(' if !in_single && !in_double && paren_depth > 0 => paren_depth += 1,
            b')' if !in_single && !in_double && paren_depth > 0 => paren_depth -= 1,
            b'{' if !in_single && !in_double && brace_depth > 0 => brace_depth += 1,
            b'}' if !in_single && !in_double && brace_depth > 0 => brace_depth -= 1,
            b'[' if !in_single && !in_double && paren_depth == 0 && brace_depth == 0 => {
                bracket_depth += 1;
            }
            b']' if !in_single && !in_double && paren_depth == 0 && brace_depth == 0 => {
                bracket_depth -= 1;
                if bracket_depth == 0 {
                    let after = &text[pos + 1..];
                    let tail = if after.starts_with('=') || after.starts_with("+=") {
                        CompoundSubscriptTail::Assignment
                    } else {
                        CompoundSubscriptTail::Other
                    };
                    return Some((pos, tail));
                }
            }
            _ => {}
        }
        pos += 1;
    }
    None
}

/// Decode a deferred (`\x03`-marked) single-quoted compound body: every
/// lexer carrier stands for the original syntax character, which GNU's
/// parse_string_to_word_list re-parse sees as real quoting/expansion
/// syntax (arrayfunc.c:580). `\x1f` -> `$`, `\x18` -> `"`, `\x1a` ->
/// backtick, `\x14` -> `\`, `\x17` -> `'`.
/// Decode each `$'...'` span in raw subscript text (GNU subst.c:11063
/// expand_subscript_string -> expand_word_internal's ANSI-C arm). The decoded
/// bytes pass through escape_decoded_ansi_c_quotes so quotes and `$` in the
/// result stay DATA for the embedded-parameter walker.
///
/// `preserve_backslashes` doubles the backslashes of the DECODED product so
/// the following mask_subscript_escapes pass — which owns the token's quote
/// removal — collapses them back to one literal backslash instead of eating
/// the escape. This is the assignment-word entry only: GNU's lexer decoded
/// the span at parse time with CTLESC protection (see
/// [`Executor::expand_assignment_subscript_string`]), while the `${...}`
/// reader's runtime decode is unprotected and its backslashes drop.
///
/// The scan carries the same dual quote state as
/// [`transform_arith_ansi_c_spans`] (rubash#839): a span only OPENS outside
/// both quotes, and `'`/`"` toggle their own state only outside the other
/// quote. Inside `"pre$'x'post"` the spelling is DATA — GNU's
/// expand_word_internal does not recognize ANSI-C quoting inside double
/// quotes, so the whole spelling reaches the key verbatim (probe 2026-10-19:
/// `M["pre$'x'post"]=w` stores `pre$'x'post`, byte-for-byte) — and decoding
/// it there stored the merged `prexpost` (rubash#847 E3b face).
pub(super) fn decode_ansi_c_spans(text: &str, preserve_backslashes: bool) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut output = String::with_capacity(text.len());
    let mut index = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\\' && !in_single && index + 1 < chars.len() {
            // A backslash pair outside quotes is literal syntax here; keep it
            // for mask_subscript_escapes.
            output.push(ch);
            output.push(chars[index + 1]);
            index += 2;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            output.push(ch);
            index += 1;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            output.push(ch);
            index += 1;
            continue;
        }
        if !in_single && !in_double && ch == '$' && chars.get(index + 1) == Some(&'\'') {
            // `$'...'`: the close quote is the first unescaped `'`.
            let mut inner_end = index + 2;
            let mut inner = String::new();
            let mut closed = false;
            while inner_end < chars.len() {
                let c = chars[inner_end];
                if c == '\\' && inner_end + 1 < chars.len() {
                    inner.push(c);
                    inner.push(chars[inner_end + 1]);
                    inner_end += 2;
                    continue;
                }
                if c == '\'' {
                    closed = true;
                    break;
                }
                inner.push(c);
                inner_end += 1;
            }
            if closed {
                let decoded = crate::lexer::decode_ansi_c_quoted(&inner);
                let escaped = crate::lexer::escape_decoded_ansi_c_quotes(&decoded);
                if preserve_backslashes && escaped.contains('\\') {
                    output.push_str(&escaped.replace('\\', "\\\\"));
                } else {
                    output.push_str(&escaped);
                }
                index = inner_end + 1;
                continue;
            }
        }
        output.push(ch);
        index += 1;
    }
    output
}

/// How an arithmetic entry's associative subscript treats literal `$'...'`
/// spans (issue rubash#828 — the fourth write-entry family, alongside the
/// two entries [`Executor::expand_assignment_subscript_string`] serves).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::executor) enum ArithAnsiSpanMode {
    /// `((...))` / `$((...))` / nested-subscript readers: the raw spelling
    /// reaches GNU's runtime `expand_subscript_string`, whose
    /// `expand_word_internal` arm ANSI-C-decodes the span with the product
    /// quoted (CTLESC), so the decoded bytes ride as data and decoded
    /// backslashes survive (`((D[$'a\\b']=2))` stores `61 5c 62`, GNU bash
    /// 5.3.0 probe, 2026-10-13).
    Decode,
    /// `let`: the operand was word-expanded once (let.def passes
    /// EXP_EXPANDED) and GNU's expand_arith_string does NOT re-recognize
    /// `$'` as ANSI-C there: the `$` stays literal data, the span quotes
    /// drop as shell quotes and the raw spelling rides verbatim
    /// (`let "B[$'x\ty']=1"` stores `24 78 5c 74 79` = `$x\ty` — GNU's own
    /// scrambled-key quirk, pinned as parity, probed 2026-10-13).
    LetOperand,
}

/// Rewrite the literal `$'...'` spans of an arithmetic associative
/// subscript into data-carrier form — no live `$`, quote or backslash
/// survives inside a span product, so the embedded-parameter walker
/// expands only the text outside the spans. Scanning mirrors
/// [`decode_ansi_c_spans`] and extends it with dquote state (arithmetic
/// subscript text carries live `"..."` segments, which the #822
/// lexer-cooked assignment words never do): backslash pairs are literal
/// syntax, quotes toggle their own state outside the other quote, a
/// `$'...'` span only OPENS outside both quotes (rubash#839 CR — inside
/// `"pre$'x'post"` the spelling is data, and in `'a$'b'c'` the `$'` at
/// the single-quote close boundary is that span's data dollar followed by
/// its closer), a span closes at its first unescaped `'`, and an
/// unterminated span stays verbatim.
pub(in crate::executor) fn transform_arith_ansi_c_spans(
    text: &str,
    mode: ArithAnsiSpanMode,
) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut output = String::with_capacity(text.len());
    let mut index = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\\' && index + 1 < chars.len() {
            output.push(ch);
            output.push(chars[index + 1]);
            index += 2;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            output.push(ch);
            index += 1;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            output.push(ch);
            index += 1;
            continue;
        }
        if !in_single && !in_double && ch == '$' && chars.get(index + 1) == Some(&'\'') {
            let mut inner_end = index + 2;
            let mut inner = String::new();
            let mut closed = false;
            while inner_end < chars.len() {
                let c = chars[inner_end];
                if c == '\\' && inner_end + 1 < chars.len() {
                    inner.push(c);
                    inner.push(chars[inner_end + 1]);
                    inner_end += 2;
                    continue;
                }
                if c == '\'' {
                    closed = true;
                    break;
                }
                inner.push(c);
                inner_end += 1;
            }
            if closed {
                match mode {
                    ArithAnsiSpanMode::Decode => {
                        let decoded = crate::lexer::decode_ansi_c_quoted(&inner);
                        output.push_str(&mark_arith_span_data(&decoded));
                    }
                    ArithAnsiSpanMode::LetOperand => {
                        output.push(LITERAL_DOLLAR);
                        output.push_str(&mark_arith_span_data(&inner));
                    }
                }
                index = inner_end + 1;
                continue;
            }
        }
        output.push(ch);
        index += 1;
    }
    output
}

/// CTLESC port for an arithmetic span product: every character the
/// embedded-parameter walker would re-read as syntax rides its data
/// carrier, so the bytes land in the resolved key verbatim (the walker's
/// tail restore decodes them; see embedded_mutations.rs).
fn mark_arith_span_data(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            '\\' => LITERAL_BACKSLASH,
            '$' => LITERAL_DOLLAR,
            '`' => LITERAL_BACKTICK,
            '\'' => LITERAL_SINGLE_QUOTE,
            '"' => LITERAL_DOUBLE_QUOTE,
            other => other,
        })
        .collect()
}

/// GNU unset's deferred operand pass (rubash#847, the u-family): a
/// `name[sub]` operand whose subscript carries a QUOTED-source `$'...'`
/// spelling — `unset 'A[$'"'"'x\ty'"'"']'`, `unset "A[$'x\ty']"` — reaches
/// `unbind_array_element` as plain post-quote-removal text, and GNU's
/// second expand_subscript_string pass there does NOT re-recognize the
/// span as ANSI-C. It quote-removes it instead: the quotes drop, the span
/// dollar stays literal and the content rides verbatim, so `$'x\ty'`
/// resolves to the key `$x\ty` (probe 2026-10-19: with a literal `$x` cell
/// present, `unset "C[\$'x']"` deletes THAT cell) and no ordinary
/// `$'...'`-written cell matches — the cell survives. Decoding the span
/// instead resolved the stored clean key and deleted the cell (the
/// divergence #839 pinned as CR Nit 2).
///
/// The scan mirrors [`transform_arith_ansi_c_spans`]'s dual quote state:
/// `$'` opens a span only outside both quotes, `'`/`"` toggle outside the
/// other quote, a span closes at its first unescaped `'`, an unterminated
/// span stays verbatim. `$k`-style expansions in the operand are untouched
/// — they keep expanding on the deferred pass (probe: `unset 'P3[$k]'`
/// with k=Q deletes the `Q` cell) — and every syntax character inside a
/// span rides [`mark_arith_span_data`]'s carrier so the embedded-parameter
/// walker expands none of it.
pub(in crate::executor) fn quote_remove_ansi_c_spans(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut output = String::with_capacity(text.len());
    let mut index = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\\' && index + 1 < chars.len() {
            output.push(ch);
            output.push(chars[index + 1]);
            index += 2;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            output.push(ch);
            index += 1;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            output.push(ch);
            index += 1;
            continue;
        }
        if !in_single && !in_double && ch == '$' && chars.get(index + 1) == Some(&'\'') {
            let mut inner_end = index + 2;
            let mut inner = String::new();
            let mut closed = false;
            while inner_end < chars.len() {
                let c = chars[inner_end];
                if c == '\\' && inner_end + 1 < chars.len() {
                    inner.push(c);
                    inner.push(chars[inner_end + 1]);
                    inner_end += 2;
                    continue;
                }
                if c == '\'' {
                    closed = true;
                    break;
                }
                inner.push(c);
                inner_end += 1;
            }
            if closed {
                // The span dollar stays literal data and the quotes drop;
                // the content rides verbatim (no ANSI-C decode here).
                output.push(LITERAL_DOLLAR);
                output.push_str(&mark_arith_span_data(&inner));
                index = inner_end + 1;
                continue;
            }
        }
        output.push(ch);
        index += 1;
    }
    output
}

pub(super) fn decode_deferred_compound_body(inner: &str) -> String {
    inner
        .chars()
        .map(|ch| match ch {
            LITERAL_DOLLAR => '$',
            LITERAL_BACKTICK => '`',
            LITERAL_BACKSLASH => '\\',
            LITERAL_DOUBLE_QUOTE => '"',
            LITERAL_SINGLE_QUOTE => '\'',
            other => other,
        })
        .collect()
}

/// The element word as GNU's `err_badarraysub` sees it, token-based variant
/// of compound_element_diagnostic_word for expand_declare_compound_elements:
/// assoc elements report as `['key']='value'` (quote_string'd rebuild),
/// indexed as the expanded-unquoted `[sub]=value`.
pub(super) fn compound_token_diagnostic_word(
    token: &str,
    sub_end: usize,
    subscript: &str,
    assoc: bool,
) -> String {
    let tail = &token[sub_end + 1..];
    let (op, value) = tail
        .strip_prefix("+=")
        .map(|value| ("+=", value))
        .unwrap_or_else(|| ("=", tail.strip_prefix('=').unwrap_or(tail)));
    let dequoted = dequote_compound_subscript(value);
    if assoc {
        format!(
            "[{}]{}{}",
            diagnostic_single_quote(subscript),
            op,
            diagnostic_single_quote(&dequoted)
        )
    } else {
        format!("[{subscript}]{op}{dequoted}")
    }
}

/// The `[sub]=value` element word starting at `start` — the raw text span
/// up to the next unquoted whitespace.
pub(super) fn compound_element_word(text: &str, start: usize) -> &str {
    let bytes = text.as_bytes();
    let mut pos = start;
    let mut in_single = false;
    let mut in_double = false;
    while pos < bytes.len() {
        match bytes[pos] {
            b'\\' if !in_single => pos += 1,
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b' ' | b'\t' | b'\n' if !in_single && !in_double => break,
            _ => {}
        }
        pos += 1;
    }
    &text[start..pos]
}

/// The element word as GNU's `err_badarraysub` sees it: the assoc compound
/// word list was rebuilt by expand_compound_array_assignment with each
/// expanded part quote_string'd, so `[""]="v"` reports as `['']='v'`;
/// indexed elements keep the expanded-but-unquoted text (`[]=v`).
/// `sub_end` indexes the `]` closing the subscript in `text`; `subscript`
/// is the expanded/dequoted subscript text.
pub(super) fn compound_element_diagnostic_word(
    text: &str,
    start: usize,
    sub_end: usize,
    subscript: &str,
    assoc: bool,
) -> String {
    let element = compound_element_word(text, start);
    let tail = &element[sub_end - start + 1..];
    let (op, value) = tail
        .strip_prefix("+=")
        .map(|value| ("+=", value))
        .unwrap_or_else(|| ("=", tail.strip_prefix('=').unwrap_or(tail)));
    let dequoted = dequote_compound_subscript(value);
    if assoc {
        format!(
            "[{}]{}{}",
            diagnostic_single_quote(subscript),
            op,
            diagnostic_single_quote(&dequoted)
        )
    } else {
        format!("[{subscript}]{op}{dequoted}")
    }
}

/// lib/sh/shquote.c sh_single_quote: wrap in single quotes, rendering each
/// embedded quote as `'\''`.
pub(in crate::executor) fn diagnostic_single_quote(s: &str) -> String {
    let mut quoted = String::with_capacity(s.len() + 2);
    quoted.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            quoted.push_str("'\\''");
        } else {
            quoted.push(ch);
        }
    }
    quoted.push('\'');
    quoted
}

/// Dequote a compound-element subscript the way GNU's re-parse of the
/// stored `(...)` list does (parse_string_to_word_list quote removal +
/// `expand_subscript_string`'s dequoting): single and double quotes
/// vanish, backslash escapes collapse to the quoted character. No
/// expansion runs — expansion products already in the stored text stay
/// data.
pub(super) fn dequote_compound_subscript(sub: &str) -> String {
    if let Some(literal) = wholly_single_quoted_literal(sub) {
        return literal;
    }
    let mut out = String::with_capacity(sub.len());
    let mut chars = sub.chars().peekable();
    let mut in_single = false;
    let mut in_double = false;
    while let Some(ch) = chars.next() {
        match ch {
            '\\' if !in_single => match chars.next() {
                Some(next) if !in_double || matches!(next, '$' | '`' | '"' | '\\' | '\n') => {
                    if next != '\n' {
                        out.push(next);
                    }
                }
                Some(next) => {
                    out.push('\\');
                    out.push(next);
                }
                None => out.push('\\'),
            },
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            _ => out.push(ch),
        }
    }
    // The stored subscript text already went through word expansion once, so
    // it can carry the \x1c/E309 expansion-whitespace data tags; the resolved
    // key is cooked text only — strip the tags the same way
    // expand_subscript_string does for its freshly-expanded result.
    //
    // A kept `$'...'` spelling (the #847 dual-state law) rides the lexer's
    // E010/E011 data-quote markers in that cooked text; the key is plain
    // bytes (subst.c dequote_list drops the CTLESC protection), so restore
    // them here. Without this the kvlist strict path stored
    // `pre$<E010>x<E010>post` for `K=( ["pre$'x'post']=v )` while every
    // reader resolved the plain spelling — the cell was unreachable by
    // direct read (rubash#861: write parity, read miss, count=2 after a
    // clean-spelling overwrite).
    crate::executor::markers::restore_bare_sentinels(
        &out.replace(crate::executor::markers::IFS_GLUE, ""),
        // Registry-zone sentinels — typed `$'\uE010'`/`$'\uE011'`/
        // `$'\uE309'` arrive E400-escaped and are user data; only BARE
        // carriers decode (rubash#840).
        &[
            (crate::executor::markers::ANSI_C_QUOTE_MARKER, "'"),
            (crate::executor::markers::ANSI_C_DQUOTE_MARKER, "\""),
            (crate::executor::markers::COMPOUND_EXPANSION_WS_TAG, ""),
        ],
    )
}

/// Mirror GNU `arrayfunc.c:assign_compound_array_list` -> `array_expand_index`
/// -> `expand_arith_string` -> `remove_quoted_escapes` (rubash#4682,
/// upstream `exp8.sub:30`): on the compound indexed-array path, the element
/// word was already dequoted once by `expand_words_no_vars`, so any surviving
/// SOH (`0x01`, GNU's internal `CTLESC`) in the subscript text is consumed as
/// an unquoted escape prefix during `array_expand_index`'s `expand_arith_string`
/// pass (`\001c` -> `c`, trailing `\001` dropped; a lone `\001` stays `\001`
/// so `evalexp` reports operand expected instead of empty subscript).
pub(super) fn strip_gnu_ctlesc_pairs(text: &str) -> std::borrow::Cow<'_, str> {
    const GNU_CTLESC_BYTE: u8 = 0x01;
    if !text.as_bytes().contains(&GNU_CTLESC_BYTE) || text.len() == 1 {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch as u32 == u32::from(GNU_CTLESC_BYTE) {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(ch);
        }
    }
    if out.is_empty() {
        std::borrow::Cow::Borrowed(text)
    } else {
        std::borrow::Cow::Owned(out)
    }
}

/// Pass-1 expansion products (`${x}` -> `$y`, a value's `` ` ``/`\`/quotes)
/// ride data carriers so earlier passes cannot re-read them as syntax.
/// GNU's subscript evaluator re-lexes the expanded text wholesale —
/// arrayfunc.c:1368 `array_expand_index` -> `expand_arith_string`
/// (subst.c:3981 `param_expand` + `sub_append_string` on the RAW text),
/// so `$y` produced by the first pass expands again and its value parses
/// as arithmetic (`y='`echo 1`'` -> error token `` `echo 1` `` —
/// rubash#3613). Decode the carriers back to plain source bytes between
/// passes; E400-escaped user literals stay escaped.
pub(in crate::executor) fn decode_subscript_reparse_markers(text: &str) -> String {
    crate::executor::markers::restore_bare_sentinels(
        text,
        &[
            (crate::executor::markers::ASSIGN_SQ_DOLLAR, "$"),
            (crate::executor::markers::ASSIGN_SQ_BACKTICK, "`"),
            (crate::executor::markers::ASSIGN_SQ_BACKSLASH, "\\"),
            (crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH, "\\"),
            (crate::executor::markers::ASSIGN_EXPANSION_DQUOTE, "\""),
            (crate::executor::markers::ASSIGN_EXPANSION_SQUOTE, "'"),
        ],
    )
}

/// Encode a resolved associative compound-element key for the `[key]=value`
/// token the storage helpers will parse. Keys containing `]`, `=`,
/// whitespace or quoting characters would corrupt the `[`/`]`/`=` token
/// syntax, so they travel hex-encoded behind the `\x1e` carrier
/// (ARITH_ASSOC_KEY_MARKER), which `assoc_assignment_token` decodes.
pub(super) fn encode_compound_assoc_key(key: &str) -> String {
    let safe = !key.is_empty()
        && !key.chars().any(|ch| {
            matches!(
                ch,
                '[' | ']'
                    | '='
                    | '+'
                    | '\''
                    | '"'
                    | '\\'
                    | crate::executor::markers::SUBSCRIPT_CARRIER
                    | DATA_DOLLAR
                    | '`'
                    | '$'
            ) || ch.is_ascii_whitespace()
        });
    if safe {
        key.to_string()
    } else {
        crate::executor::arithmetic::encode_arithmetic_assoc_key(key)
    }
}

/// Mark bare `'` bytes in already-expanded subscript text with the \x17
/// data carrier (CTLESC port). GNU's lexer resolves single-quoted spans
/// before expansion — expand_word_internal never treats `'` as syntax —
/// so every `'` surviving in a once-expanded operand is data produced by
/// that expansion (`dict["$k"]` with k=`'`). Escaped quotes are left for
/// mask_subscript_escapes, which resolves `\'` to the same carrier.
pub(crate) fn mark_expanded_once_data_squotes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            out.push(ch);
            if let Some(next) = chars.next() {
                out.push(next);
            }
            continue;
        }
        out.push(if ch == '\'' { LITERAL_SINGLE_QUOTE } else { ch });
    }
    out
}

/// Resolve the subscript token's quoting the way the lexer does, leaving the
/// walker a string whose remaining `$`, `` ` `` and quote characters are all
/// live syntax.
///
/// A backslash quotes the following character. In unquoted context the pair
/// collapses to the character alone; inside double quotes a backslash is
/// special before `$`, `` ` ``, `"` and `\` only (subst.c
/// `string_extract_double_quoted`) and stays literal before anything else.
/// Split a `prefix$name+suffix` subscript with exactly one plain parameter
/// read and literal text around it; `None` for every other shape.
///
/// Admission is byte-exact about what the slow path would consume rather
/// than copy: quotes and backslash (quote removal / escape processing),
/// backtick and parens/braces (substitution syntax), a second `$`, and
/// anything that is not a plain-name opener after the `$` (positionals,
/// specials, `${`, `$(`, trailing `$`). Carrier bytes (C0 controls, PUA)
/// are rejected so the mask pass, the walker arms and the tail marker
/// strips are provably identity on admitted text. Every other byte —
/// brackets, globs, `=`/`#`/`!`, whitespace, mid-word `~`, UTF-8 — is
/// literal-copied by the walker, so it rides along in prefix/suffix.
/// A leading `~` is rejected: the slow path tilde-expands on the raw text.
pub(super) fn split_subscript_plain_name(raw: &str) -> Option<(&str, &str, &str)> {
    if raw.is_empty() || raw.starts_with('~') {
        return None;
    }
    if crate::executor::markers::contains_word_marker_bytes(raw) {
        return None;
    }
    let dollar = raw.find('$')?;
    let (prefix, rest) = raw.split_at(dollar);
    if prefix.contains(['\'', '"', '\\', '`', '(', ')', '{', '}']) {
        return None;
    }
    let after = &rest[1..];
    let first = after.bytes().next()?;
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return None;
    }
    let mut len = 1;
    while len < after.len()
        && (after.as_bytes()[len].is_ascii_alphanumeric() || after.as_bytes()[len] == b'_')
    {
        len += 1;
    }
    let (name, suffix) = after.split_at(len);
    if suffix.contains(['$', '\'', '"', '\\', '`', '(', ')', '{', '}']) {
        return None;
    }
    Some((prefix, name, suffix))
}

/// Split a wholly double-quoted `"prefix$name+suffix"` subscript containing
/// exactly one plain `$name` read and literal text around it; `None` for every
/// other shape (including embedded quotes, escapes, backticks, or `$(`/`${`).
pub(super) fn split_double_quoted_subscript_plain_name(raw: &str) -> Option<(&str, &str, &str)> {
    let inner = raw.strip_prefix('"')?.strip_suffix('"')?;
    if inner.is_empty() || crate::executor::markers::contains_word_marker_bytes(inner) {
        return None;
    }
    let dollar = inner.find('$')?;
    let (prefix, rest) = inner.split_at(dollar);
    if prefix.contains(['"', '\\', '`', '(', ')', '{', '}']) {
        return None;
    }
    let after = &rest[1..];
    let first = after.bytes().next()?;
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return None;
    }
    let mut len = 1;
    while len < after.len()
        && (after.as_bytes()[len].is_ascii_alphanumeric() || after.as_bytes()[len] == b'_')
    {
        len += 1;
    }
    let (name, suffix) = after.split_at(len);
    if suffix.contains(['$', '"', '\\', '`', '(', ')', '{', '}']) {
        return None;
    }
    Some((prefix, name, suffix))
}

/// Return the inner text of a wholly double-quoted literal subscript (`"foo"`)
/// containing no expansion triggers, escapes, nested quotes, or marker bytes.
pub(super) fn wholly_double_quoted_literal(raw: &str) -> Option<&str> {
    let inner = raw.strip_prefix('"')?.strip_suffix('"')?;
    if inner.contains(['"', '\\', '$', '`'])
        || crate::executor::markers::contains_word_marker_bytes(inner)
    {
        return None;
    }
    Some(inner)
}

fn eval_plain_subscript_atom(
    atom: &str,
    env_vars: &crate::shell::var_table::VarTable,
) -> Option<i64> {
    if let Some(v) = crate::executor::arithmetic::literal_decimal_subscript(atom) {
        return i64::try_from(v).ok();
    }
    crate::executor::arithmetic::plain_variable_subscript_index(atom, env_vars)
        .and_then(|v| i64::try_from(v).ok())
}

/// Side-effect-free binary `lhs + rhs` / `lhs - rhs` indexed-subscript fast
/// path (e.g. `a[i+1]`, `a[k-1]`, `a[i+j]`) where each operand is either a
/// non-zero-led ASCII decimal literal or a plain scalar variable admitted by
/// `plain_variable_subscript_index`. Any multiple operators (`a++`, `a+b+c`,
/// `-a+1`), octal literals (`010`), `nounset`, dynamic/array/nameref variables,
/// or 64-bit overflow falls back to the full arithmetic evaluator.
pub(super) fn plain_binary_add_sub_subscript_index(
    resolved: &str,
    env_vars: &crate::shell::var_table::VarTable,
) -> Option<i128> {
    let text = resolved.trim();
    let bytes = text.as_bytes();
    let mut op_pos = None;
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'+' || b == b'-' {
            if op_pos.is_some() {
                return None;
            }
            op_pos = Some(idx);
        }
    }
    let pos = op_pos?;
    if pos == 0 || pos + 1 >= bytes.len() {
        return None;
    }
    let lhs = text[..pos].trim_end();
    let rhs = text[pos + 1..].trim_start();
    if lhs.is_empty() || rhs.is_empty() {
        return None;
    }
    let lhs_val = eval_plain_subscript_atom(lhs, env_vars)?;
    let rhs_val = eval_plain_subscript_atom(rhs, env_vars)?;
    let result = if bytes[pos] == b'+' {
        lhs_val.checked_add(rhs_val)?
    } else {
        lhs_val.checked_sub(rhs_val)?
    };
    Some(i128::from(result))
}

/// Whether `raw` is a wholly-literal subscript: non-empty ASCII bytes from
/// the closed literal set (alphanumerics plus `_. - + / : ,`). Used by
/// the literal fast lane in `expand_subscript_string_inner` and by the
/// element-write prepare path to recognize a key that needs no expansion
/// at all. See the lane's proof for why the slow path is identity here.
pub(in crate::executor) fn is_plain_literal_subscript(raw: &str) -> bool {
    !raw.is_empty()
        && raw.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b'+' | b'/' | b':' | b',')
        })
}

pub(super) fn mask_subscript_escapes(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    let mut in_single = false;
    let mut in_double = false;
    while let Some(ch) = chars.next() {
        if in_single {
            out.push(ch);
            if ch == '\'' {
                in_single = false;
            }
            continue;
        }
        if ch == '"' {
            in_double = !in_double;
            out.push(ch);
            continue;
        }
        if ch != '\\' {
            if ch == '\'' && !in_double {
                in_single = true;
            }
            out.push(ch);
            continue;
        }
        let Some(next) = chars.next() else {
            // A trailing backslash is literal.
            out.push('\\');
            break;
        };
        if next == '\n' {
            // Line continuation: the backslash and the newline both vanish.
            continue;
        }
        match next {
            '\\' => out.push(LITERAL_BACKSLASH),
            '$' => out.push(LITERAL_DOLLAR),
            '`' => out.push(LITERAL_BACKTICK),
            '\'' if !in_double => out.push(LITERAL_SINGLE_QUOTE),
            '"' => out.push(LITERAL_DOUBLE_QUOTE),
            _ if in_double => {
                out.push('\\');
                out.push(next);
            }
            _ => {
                // An escape product is QUOTED DATA for the walker's `$name`
                // scan: GNU's expand_word_internal scans left to right, so in
                // `$x\ty` the name extraction at `$` stops at the backslash
                // (subst.c:10934 param_expand's legal_variable_char loop) and
                // the escaped `t` arrives after it — key `ty`. Masking the
                // escape away first would glue the product INTO the name
                // (`$xty` — the empty-key pseudo-diagnostic of rubash#860),
                // so a name-character product rides the quote-boundary
                // marker the lexer emits for the same job (#742); the
                // embedded walker's tail strips it.
                if next == '_' || next.is_ascii_alphanumeric() {
                    out.push(crate::lexer::PARAM_NAME_END_MARKER);
                }
                out.push(next);
            }
        }
    }
    out
}

/// The concatenated contents of `text` when it is covered entirely by
/// single-quoted spans (`'a b'`, `'a''b'`); `None` when any character sits
/// outside a single-quoted span, in which case the subscript still has to be
/// expanded.
pub(in crate::executor) fn wholly_single_quoted_literal(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = text;
    let mut saw_span = false;
    while !rest.is_empty() {
        // ASSIGN_HOISTED_SQUOTE is the compound-assignment hoisted single-quote
        // sentinel (SQ_DATA, assignment_expansion.rs) and crate::executor::markers::DATA_SQUOTE is the
        // embedded-parameter walker's literal-single-quote data marker —
        // arithmetic input arrives with `'` already converted to `\x17`
        // (expand_arithmetic_special_parameters), so `$(( ${A['$(..)']}
        // ))` must treat `\x17$(..)\x17` as the same literal span. Both
        // carry the same "no expansion inside" guarantee as a literal `'`.
        let (inner, close) = if let Some(inner) = rest.strip_prefix('\'') {
            (inner, '\'')
        } else if let Some(inner) = rest.strip_prefix(ASSIGN_HOISTED_SQUOTE) {
            (inner, ASSIGN_HOISTED_SQUOTE)
        } else {
            let inner = rest.strip_prefix(crate::executor::markers::DATA_SQUOTE)?;
            (inner, crate::executor::markers::DATA_SQUOTE)
        };
        let end = inner.find(close)?;
        out.push_str(&inner[..end]);
        rest = &inner[end + 1..];
        saw_span = true;
    }
    saw_span.then_some(out)
}

/// GNU `valid_array_reference` (`arrayfunc.c:1350` ->
/// `tokenize_array_reference`, arrayfunc.c:1288): `name[sub]` is valid when
/// the base is a valid identifier and the `]` matching the first `[` is the
/// last character with a non-empty subscript.
///
/// `noexpand`/`oneword` model the `VA_NOEXPAND`/`VA_ONEWORD` flag set
/// (`arrayfunc.h:69-70`) a builtin derived for the operand:
///
/// * `VA_NOEXPAND|VA_ONEWORD` AND `base` names an existing assoc:
///   `tokenize_array_reference` closes the subscript at `strlen(t)-1` —
///   the LAST `]` — so `A[]]` keys on `]` and `A[foo]bar]` keys on
///   `foo]bar` (arrayfunc.c:1311-1314). Only len==1 (`A[]`) fails.
/// * `VA_NOEXPAND` alone AND `base` names an existing assoc:
///   `skipsubscript(t, 0, 1)` takes the FIRST `]` verbatim — `a[80's]`
///   is a valid `80's` key, but `A[]]` ends the subscript at len 1 and
///   is rejected.
/// * otherwise: `skipsubscript` runs the flag-0 quote-aware matched-pair
///   scan (subst.c:2186 -> skip_matched_pair subst.c:2086), so `'`/`"`
///   open quoting and `a[80's]` has no depth-0 `]` — invalid.
pub(crate) fn valid_array_reference_env(
    name: &str,
    noexpand: bool,
    oneword: bool,
    env_vars: &crate::shell::var_table::VarTable,
) -> bool {
    let Some(open) = name.find('[') else {
        return false;
    };
    let base = &name[..open];
    if !is_shell_name(base) {
        return false;
    }
    // tokenize_array_reference only consults the variable under VA_NOEXPAND;
    // a flag-0 caller always runs the quote-aware else-branch, even for an
    // assoc, and a flag-1 caller falls back to flag-0 when the variable is
    // unset or not associative.
    if noexpand && is_marked_var(env_vars, ASSOC_VARS, base) {
        let sub = &name[open + 1..];
        if oneword {
            // strlen(t)-1 — the last `]` closes the subscript.
            return sub.len() > 1 && sub.ends_with(']');
        }
        // skipsubscript flag-1: the FIRST `]` must be the last byte and
        // must leave a non-empty subscript (arrayfunc.c:1323-1324).
        return sub
            .find(']')
            .is_some_and(|close| close >= 1 && close == sub.len() - 1);
    }
    match scan_compound_subscript(name, open) {
        Some((close, _)) => close == name.len() - 1 && close > open + 1,
        None => false,
    }
}

/// rubash#413: whether a parsed compound-assignment element word carries no
/// unquoted expansion trigger (`$` or backtick outside quotes/escapes).
/// GNU expand_words_no_vars (arrayfunc.c:610 → subst.c:12590) field-splits
/// only what expansion PRODUCED (list_string over `$`-results); a
/// trigger-free word keeps its parsed shape — including the spaces inside an
/// element-leading `[...]` subscript span (parse.y:5635-5651, #391) — as one
/// field through quote removal and pathname expansion.
pub(super) fn compound_element_word_has_no_expansion(token: &str) -> bool {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for ch in token.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if !in_single => escaped = true,
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '$' | '`' if !in_single => return false,
            _ => {}
        }
    }
    true
}

impl Executor {
    /// GNU `execute_cmd.c:4366-4401 fix_arrayref_words`: whether the word
    /// at `index` in `cmd.words` carried `W_ARRAYREF` — i.e. its raw token
    /// passed flag-0 `valid_array_reference` (`[` outside quotes, matched
    /// `]` at the end). `builtin_arrayref_flags` (builtins/common.c:1040)
    /// and `SET_VFLAGS` (builtins/common.h:279) both consume this bit; the
    /// expanded text cannot recover it (`dict["'"]` and `dict[']'` cook to
    /// the same string).
    pub(in crate::executor) fn word_is_arrayref(&self, cmd: &CommandNode, index: usize) -> bool {
        cmd.word_metadata
            .iter()
            .find(|metadata| metadata.word_index == index)
            .is_some_and(|metadata| {
                valid_array_reference_env(&metadata.raw, false, false, &self.shell_state.env_vars)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::split_subscript_plain_name;

    #[test]
    fn plain_name_admission_pins_literal_and_syntax_split() {
        // Admitted: literal text around exactly one plain `$name` read.
        assert_eq!(split_subscript_plain_name("k$i"), Some(("k", "i", "")));
        assert_eq!(split_subscript_plain_name("$i"), Some(("", "i", "")));
        assert_eq!(
            split_subscript_plain_name("pre$i-post"),
            Some(("pre", "i", "-post"))
        );
        assert_eq!(
            split_subscript_plain_name("a$i1 b"),
            Some(("a", "i1", " b"))
        );
        // Rejected: no read, or a read the splice cannot reproduce.
        assert_eq!(split_subscript_plain_name("plain"), None);
        assert_eq!(split_subscript_plain_name(""), None);
        assert_eq!(split_subscript_plain_name("k$"), None);
        assert_eq!(split_subscript_plain_name("k$1"), None);
        assert_eq!(split_subscript_plain_name("k$?"), None);
        assert_eq!(split_subscript_plain_name("k${i}"), None);
        assert_eq!(split_subscript_plain_name("k$(x)"), None);
        assert_eq!(split_subscript_plain_name("k$i$j"), None);
        assert_eq!(split_subscript_plain_name("~$i"), None);
        assert_eq!(split_subscript_plain_name("a'$i"), None);
        assert_eq!(split_subscript_plain_name("a\"$i"), None);
        assert_eq!(split_subscript_plain_name("a\\$i"), None);
        assert_eq!(split_subscript_plain_name("`$i`"), None);
        // Mid-word tilde and glob/bracket bytes are literal data: admitted.
        assert_eq!(split_subscript_plain_name("a~$i"), Some(("a~", "i", "")));
        assert_eq!(split_subscript_plain_name("k$i*"), Some(("k", "i", "*")));
    }

    #[test]
    fn double_quoted_and_binary_subscript_helpers() {
        use super::{
            plain_binary_add_sub_subscript_index, split_double_quoted_subscript_plain_name,
            wholly_double_quoted_literal,
        };
        assert_eq!(
            split_double_quoted_subscript_plain_name(r#""k_$i""#),
            Some(("k_", "i", ""))
        );
        assert_eq!(
            split_double_quoted_subscript_plain_name(r#""$i""#),
            Some(("", "i", ""))
        );
        assert_eq!(split_double_quoted_subscript_plain_name(r#""k_\$i""#), None);
        assert_eq!(
            split_double_quoted_subscript_plain_name(r#""k_$(x)""#),
            None
        );
        assert_eq!(wholly_double_quoted_literal(r#""hello""#), Some("hello"));
        assert_eq!(wholly_double_quoted_literal(r#""k_$i""#), None);

        let mut env = crate::shell::var_table::VarTable::default();
        env.insert("i".to_string(), "10".to_string());
        env.insert("j".to_string(), "3".to_string());
        assert_eq!(plain_binary_add_sub_subscript_index("i+1", &env), Some(11));
        assert_eq!(plain_binary_add_sub_subscript_index("i - j", &env), Some(7));
        assert_eq!(plain_binary_add_sub_subscript_index("j-10", &env), Some(-7));
        assert_eq!(plain_binary_add_sub_subscript_index("i++", &env), None);
        assert_eq!(plain_binary_add_sub_subscript_index("i+010", &env), None);
        assert_eq!(plain_binary_add_sub_subscript_index("-i+1", &env), None);
    }
}
