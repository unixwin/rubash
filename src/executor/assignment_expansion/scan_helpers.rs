use crate::executor::compound_exec::skip_braced_case_pattern_unit;
#[allow(unused_imports)]
use crate::executor::markers::{ASSIGN_DATA_DQUOTE, STORAGE_WORD_PREFIX};
use crate::executor::parameter_ops::matching_parameter_brace;
use crate::executor::support_names::is_shell_name;
use crate::lexer::dolbrace::{scan_braced_parameter_body, BraceContext, DolbraceState};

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
pub(super) fn compound_element_word_is_quoted(token_raw: &str) -> bool {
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
pub(super) enum GluedListKind {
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
pub(super) struct GluedListSpan {
    pub(super) prefix_end: usize,
    pub(super) resume: usize,
    pub(super) kind: GluedListKind,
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
pub(super) fn find_glued_list_span(chars: &[char], from: usize) -> Option<GluedListSpan> {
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
pub(super) fn dequote_compound_dquote_interior(text: &str) -> String {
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
pub(super) fn compound_element_expansion_text(expanded: &str) -> String {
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
    // protection carriers (`$`->\x1f backtick->\x1a,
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
pub(super) fn top_level_braced_parameter_regions(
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
pub(super) fn top_level_arithmetic_regions(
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

pub(super) fn preserve_prompt_escapes(value: &str) -> String {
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
pub(super) fn normalize_dollar_double_quotes(value: &str) -> std::borrow::Cow<'_, str> {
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
pub(super) fn dequote_ctlesc(value: &str) -> String {
    crate::executor::markers::dequote_ctlesc_pairs(value)
}

/// True when `word` still carries quote syntax at the WORD level. Raw
/// `'`/`"` characters inside `${...}`, `$(...)`, `$'...'`, or backtick
/// bodies belong to that expansion (the lexer keeps those bodies verbatim)
/// and do not count - GNU dequote_word only strips quote syntax the parser
/// placed on the original word.
pub(super) fn word_level_quote_syntax(word: &str) -> bool {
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
