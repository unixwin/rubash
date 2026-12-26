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
pub(in crate::executor::assignment_expansion) fn dequote_compound_dquote_interior(
    text: &str,
) -> String {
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
