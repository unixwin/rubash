//! Raw-word quote tracking for IFS protection marking.

use super::*;

pub(in crate::executor) fn mark_quoted_ifs_from_raw(
    raw: &str,
    cooked_with_marks: &str,
    ifs: &str,
    posix: bool,
) -> String {
    mark_quoted_ifs_from_raw_checked(raw, cooked_with_marks, ifs, posix).0
}

/// Same as [`mark_quoted_ifs_from_raw`], returning `(marked, simulation_ok)`
/// where `simulation_ok` is `true` iff the raw-to-cooked quote-removal
/// simulation matched `cooked` and quoted IFS/expansion-site marks were
/// applied (rubash#3263: callers must not infer simulation success from the
/// mere presence of `IFS_GLUE`, because `mark_literal_ifs_chars` places
/// `IFS_GLUE` on literal non-whitespace IFS chars even when the quoted-IFS
/// simulation bails out).
pub(in crate::executor) fn mark_quoted_ifs_from_raw_checked(
    raw: &str,
    cooked_with_marks: &str,
    ifs: &str,
    posix: bool,
) -> (String, bool) {
    use crate::executor::markers::{
        ANSI_C_IFS_GUARD, CTLESC, DATA_BACKSLASH, DATA_BACKTICK, DATA_DOLLAR, DATA_DQUOTE,
        DATA_SQUOTE, IFS_GLUE, PARAM_NAME_END_MARKER, QUOTED_EXPANSION_SITE, QUOTED_NULL_MARKER,
    };

    const fn is_name_start(c: char) -> bool {
        c == '_' || c.is_ascii_alphabetic()
    }
    const fn is_name_byte(c: char) -> bool {
        c.is_ascii_alphanumeric() || c == '_'
    }

    if let Some(fast) = try_mark_quoted_ifs_fast(raw, cooked_with_marks, ifs) {
        return fast;
    }

    // Strip existing \x1c marks to get the base cooked word for comparison.
    let cooked: std::borrow::Cow<'_, str> =
        if cooked_with_marks.bytes().any(|b| b == IFS_GLUE as u8) {
            std::borrow::Cow::Owned(cooked_with_marks.replace(IFS_GLUE, ""))
        } else {
            std::borrow::Cow::Borrowed(cooked_with_marks)
        };

    let raw_chars: Vec<char> = raw.chars().collect();
    let mut simulated = String::with_capacity(raw.len());
    // Positions in `simulated` that were inside quotes and are IFS chars.
    let mut quoted_ifs_positions = Vec::new();
    // rubash#2706: byte positions in `simulated` of expansion
    // introducers (`$`, backtick) whose site is inside a quoted span.
    // GNU's walk tracks each site's quoting itself and adds a quoted
    // site's result through add_quoted_string (subst.c:11862); the
    // cooked word has lost the quote characters, so the site verdict
    // is carried in-band as QUOTED_EXPANSION_SITE and the expansion
    // walkers IFS-protect that one result span. `$@`/`$*` sites are
    // NOT recorded: their results are assembled by the positional
    // junction machinery, not spliced as one string.
    let mut quoted_expansion_sites = Vec::new();
    // rubash#4682: byte positions in `simulated` where an empty quoted span
    // (`''`, `""`, `$''`, `$""`) occurred, so field splitting preserves the
    // quoted-null anchor when adjacent to an unquoted expansion.
    let mut quoted_null_positions = Vec::new();
    let mut single_open_pos: Option<usize> = None;
    let mut double_open_pos: Option<usize> = None;
    let mut index = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    // The walk's pending_name: the emitted tail is an unbraced `$name`, so
    // the next trigger arm emits PARAM_NAME_END_MARKER first (outer `$` /
    // `'` / `"` / `\` arms, and the closing `"` of a double-quote span).
    let mut pending_name = false;

    // Push one quoted-span char, recording its position when it is an IFS
    // char. The position is the BYTE offset in `simulated` (which the
    // equality guard below pins to `cooked`), and the apply loop counts in
    // the same byte units (`ch.len_utf8()`) — a char-count basis desyncs the
    // moment a multi-byte char precedes the IFS char (rubash#876: with
    // IFS=' :', `"é a"$w` recorded the space at byte 2 but applied at char
    // 1, so the quoted space split). `recorded=false` covers the one shape
    // that protects itself and must never take a second glue: the
    // ANSI_C_IFS_GUARD blank pair — split sites convert the guard to
    // IFS_GLUE, and a doubled glue would spend the first glue on the second
    // and re-release the blank.
    fn push_quoted_char(
        simulated: &mut String,
        quoted_ifs_positions: &mut Vec<usize>,
        ch: char,
        ifs: &str,
        recorded: bool,
    ) {
        if recorded && ifs.contains(ch) {
            quoted_ifs_positions.push(simulated.len());
        }
        simulated.push(ch);
    }

    while index < raw_chars.len() {
        let ch = raw_chars[index];
        if ch == '\\' {
            // Backslash: quote-state dispatch, arm-for-arm with the lexer
            // walk (lexer/quotes.rs remove_shell_quotes `\` arm and
            // remove_double_quoted_into_cursor `\` arm).
            if pending_name && !in_single && !in_double {
                simulated.push(PARAM_NAME_END_MARKER);
                pending_name = false;
            }
            let next = raw_chars.get(index + 1).copied();
            if in_single {
                // Single-quote span: a backslash is ordinary span data.
                // GNU calls string_extract_single_quoted with allowesc=0
                // (subst.c:1088, subst.c:11887), so the backslash neither
                // escapes nor consumes the following byte; the extracted
                // span is then quoted byte-by-byte by quote_string
                // (subst.c:4773). Consume only the backslash here and let
                // the next byte take its normal single-quoted arm, so an
                // IFS byte after `\` is recorded as quoted and a closing
                // quote still closes the span.
                push_quoted_char(&mut simulated, &mut quoted_ifs_positions, ch, ifs, true);
                index += 1;
                continue;
            }
            if in_double {
                // The walk's dquote `\` arm clears a pending name silently
                // (no PARAM_NAME_END_MARKER inside the span).
                pending_name = false;
                match next {
                    Some('\\') => simulated.push(DATA_BACKSLASH),
                    Some('"') => simulated.push(DATA_DQUOTE),
                    Some('$') => simulated.push(DATA_DOLLAR),
                    Some('`') => simulated.push(DATA_BACKTICK),
                    // \<newline> line continuation: both bytes drop.
                    Some('\n') => {
                        index += 2;
                        continue;
                    }
                    // Any other escaped char keeps the backslash; the
                    // payload is processed by the default arm on the next
                    // iteration (walk dquote `\` else arm).
                    _ => {
                        simulated.push(ch);
                        index += 1;
                        continue;
                    }
                }
                index += 2;
                continue;
            }
            // Outside quotes (walk outer `\` arm).
            match next {
                // The five expansion-trigger bytes cook to their carriers and
                // consume BOTH bytes — leaving the escaped char to the next
                // iteration would let a data `\'` toggle the quote state and
                // desync every later arm (probe 2026-10-19:
                // `\'${x//"'"/...}}\'` bailed its quoted trailing space).
                Some(c @ ('$' | '`' | '\'' | '"' | '\\')) => {
                    simulated.push(match c {
                        '$' => DATA_DOLLAR,
                        '`' => DATA_BACKTICK,
                        '\'' => DATA_SQUOTE,
                        '"' => DATA_DQUOTE,
                        _ => DATA_BACKSLASH,
                    });
                    index += 2;
                    continue;
                }
                // Escaped IFS whitespace is quoted data: it travels as the
                // ANSI_C_IFS_GUARD pair and is self-guarded at split time
                // (rubash#742) — no extra mark recorded.
                Some(b @ (' ' | '\t' | '\n')) => {
                    simulated.push(ANSI_C_IFS_GUARD);
                    simulated.push(b);
                    index += 2;
                    continue;
                }
                // GNU parse.y:5694-5706 got_escaped_character marks
                // pattern-significant escaped chars with CTLESC.
                Some(
                    b @ ('*' | '?' | '[' | ']' | '@' | '+' | '!' | '(' | ')' | '|' | '/' | '-'
                    | '^' | '.' | '=' | ':'),
                ) => {
                    simulated.push(CTLESC);
                    push_quoted_char(&mut simulated, &mut quoted_ifs_positions, b, ifs, true);
                    index += 2;
                    continue;
                }
                // Any other escaped char is quoted data (push the char, drop
                // the backslash).
                Some(b) => {
                    push_quoted_char(&mut simulated, &mut quoted_ifs_positions, b, ifs, true);
                    index += 2;
                    continue;
                }
                // Trailing backslash: the walk pushes it verbatim.
                None => simulated.push(ch),
            }
            index += 1;
            continue;
        }
        if ch == '$' {
            if in_single {
                // Single-quote span: `$` is span data cooked to DATA_DOLLAR.
                simulated.push(DATA_DOLLAR);
                index += 1;
                continue;
            }
            // Outer walk `$` arm: a pending unbraced name ends here.
            if !in_double && pending_name {
                simulated.push(PARAM_NAME_END_MARKER);
            }
            pending_name = false;
            match raw_chars.get(index + 1) {
                Some('{') => {
                    if in_double {
                        quoted_expansion_sites.push(simulated.len());
                    }
                    // ${...} — verbatim copy through the cook's own span
                    // boundary. The walk routes `${` to
                    // copy_braced_parameter_unquoted (outer) /
                    // copy_braced_parameter_after_dollar (inside "..."):
                    // the same cursor functions own the end here (GNU
                    // parse.y:3877 parse_matched_pair P_FIRSTCLOSE|
                    // P_DOLBRACE — '...'/"..."/`...`/$'...' spans, $(...)/
                    // <(...)/>(...) units and nested ${...} are skipped
                    // opaquely, and a bare `{` never nests). The previous
                    // naive `{`/`}` depth scan counted a `}` inside those
                    // opaque regions, closed the span early, re-walked the
                    // tail as outer text, desynced `simulated` from
                    // `cooked` and bailed the whole mark pass — the quoted
                    // IFS char then split ("a b"${x:-'}'}$w → <a> <bVp>
                    // <q>, rubash#977).
                    let byte_index = raw_chars[..index]
                        .iter()
                        .map(|c| c.len_utf8())
                        .sum::<usize>();
                    let rest = if in_double {
                        crate::lexer::quotes::copy_braced_parameter_after_dollar_cursor(
                            &mut simulated,
                            &raw[byte_index..],
                            posix,
                        )
                    } else {
                        crate::lexer::quotes::copy_braced_parameter_unquoted_cursor(
                            &mut simulated,
                            &raw[byte_index..],
                        )
                    };
                    index += raw[byte_index..raw.len() - rest.len()].chars().count();
                    continue;
                }
                Some('(') => {
                    if in_double {
                        quoted_expansion_sites.push(simulated.len());
                    }
                    // $(...) — verbatim span copy, case-aware (arm-for-arm
                    // with lexer/quotes.rs copy_dollar_paren_body_raw; GNU
                    // parse.y:4451 parse_comsub + parse.y:3465-3468
                    // special_case_tokens via update_command_substitution_case_depth).
                    // The naive depth count closed early on pattern parens in
                    // `$(case x in ...)` (rubash#880): the tail was re-walked
                    // as outer text, so a `\`/`"`/`'` there desynced the cook
                    // and the equality guard bailed, splitting quoted IFS.
                    simulated.push(ch);
                    simulated.push('(');
                    index += 2;
                    copy_comsub_body_verbatim_for_ifs_marking(
                        &mut simulated,
                        &raw_chars,
                        &mut index,
                    );
                    continue;
                }
                // $'...' — the cook decodes the span through the ANSI-C
                // pipeline and quotes every decoded byte
                // (escape_decoded_ansi_c_quotes): decoded quote/dollar/
                // backtick chars arrive as their carriers, decoded blanks as
                // ANSI_C_IFS_GUARD pairs (self-guarded), decoded glob chars
                // as CTLESC pairs. Span extraction keeps `\`+char pairs for
                // the decoder (decode_ansi_c_span_cursor).
                Some('\'') if !in_double => {
                    let mut body = String::new();
                    index += 2;
                    let mut escaped = false;
                    while index < raw_chars.len() {
                        let c = raw_chars[index];
                        if escaped {
                            escaped = false;
                            body.push('\\');
                            body.push(c);
                            index += 1;
                            continue;
                        }
                        if c == '\\' {
                            escaped = true;
                            index += 1;
                            continue;
                        }
                        if c == '\'' {
                            index += 1;
                            break;
                        }
                        body.push(c);
                        index += 1;
                    }
                    if escaped {
                        body.push('\\');
                    }
                    let decoded = crate::lexer::quotes::escape_decoded_ansi_c_quotes(
                        &crate::lexer::ansi::decode_ansi_c_quoted(&body),
                    );
                    if decoded.is_empty() {
                        quoted_null_positions.push(simulated.len());
                    }
                    let mut guarded = false;
                    for c in decoded.chars() {
                        // A char right behind ANSI_C_IFS_GUARD is already
                        // protected; a second mark would double-guard it.
                        push_quoted_char(
                            &mut simulated,
                            &mut quoted_ifs_positions,
                            c,
                            ifs,
                            !guarded,
                        );
                        guarded = c == ANSI_C_IFS_GUARD;
                    }
                    continue;
                }
                // $"..." — locale quoting: the `$` drops and the span cooks
                // with the double-quote rules (walk dispatches into
                // remove_double_quoted_into_cursor).
                Some('"') if !in_double => {
                    index += 2;
                    in_double = true;
                    double_open_pos = Some(simulated.len());
                    continue;
                }
                _ => {}
            }
            if in_double {
                // Double-quote span `$` rules (walk dquote `$` arm).
                match raw_chars.get(index + 1) {
                    // Special parameters travel as the raw pair.
                    Some(c @ ('?' | '$' | '!' | '#' | '-' | '@' | '*' | '0'..='9')) => {
                        // rubash#2706: record the quoted site (except
                        // $@/$* — positional junction machinery, see
                        // the quoted_expansion_sites declaration).
                        if !matches!(c, '@' | '*') {
                            quoted_expansion_sites.push(simulated.len());
                        }
                        simulated.push(ch);
                        simulated.push(*c);
                        index += 2;
                    }
                    Some(c) if is_name_start(*c) => {
                        quoted_expansion_sites.push(simulated.len());
                        simulated.push(ch);
                        pending_name = true;
                        index += 1;
                    }
                    // A `$` that starts no expansion is literal data
                    // (GNU parse.y skip_double_quoted) — DATA_DOLLAR.
                    _ => {
                        simulated.push(DATA_DOLLAR);
                        index += 1;
                    }
                }
                continue;
            }
            // Outside quotes: `$` copies raw; a name-start follower arms
            // pending_name so the next trigger emits PARAM_NAME_END_MARKER
            // (walk outer `$` arm; the name bytes themselves flow through
            // the default arm).
            simulated.push(ch);
            pending_name = raw_chars.get(index + 1).is_some_and(|c| is_name_start(*c));
            index += 1;
            continue;
        }
        if ch == '`' && !in_single {
            // Backtick span — the walker routes both the outer `` ` `` arm
            // and the dquote preserve_backticks arm through
            // copy_backtick_body_cursor(dq=in_double): `\<newline>` and
            // `\<CRLF>` elide under either flag, and `\"` folds to a bare
            // `"` only in the dquote arm (GNU subst.c:921-931
            // string_extract_double_quoted stripdq; rubash#880). Simulate
            // the same rewrites so the equality guard below sees the cooked
            // bytes the walker produced (no PARAM_NAME_END_MARKER emission).
            if in_double {
                quoted_expansion_sites.push(simulated.len());
            }
            pending_name = false;
            simulated.push(ch);
            index += 1;
            while index < raw_chars.len() && raw_chars[index] != '`' {
                if raw_chars[index] == '\\' {
                    match raw_chars.get(index + 1).copied() {
                        // dq fold: \" → " (the dquote scan already consumed
                        // the escape; the cooked body holds a bare 0x22, not
                        // a DATA_DQUOTE carrier — the fold produced real
                        // data, so the simulator must push the same byte).
                        Some('"') if in_double => {
                            simulated.push('"');
                            index += 2;
                            continue;
                        }
                        // \<newline> / \<CRLF> elision
                        // (copy_backtick_body_cursor swallows the bytes
                        // under either dq flag).
                        Some('\n') => {
                            index += 2;
                            continue;
                        }
                        Some('\r') if raw_chars.get(index + 2) == Some(&'\n') => {
                            index += 3;
                            continue;
                        }
                        // Any other escaped char travels as a verbatim
                        // pair — consumed together so an escaped `` ` ``
                        // cannot close the span early.
                        Some(escaped) => {
                            simulated.push(raw_chars[index]);
                            simulated.push(escaped);
                            index += 2;
                            continue;
                        }
                        // Trailing backslash: pushed verbatim.
                        None => {
                            simulated.push(raw_chars[index]);
                            index += 1;
                            continue;
                        }
                    }
                }
                simulated.push(raw_chars[index]);
                index += 1;
            }
            if index < raw_chars.len() {
                simulated.push(raw_chars[index]);
                index += 1;
            }
            continue;
        }
        if ch == '\'' && !in_double {
            if pending_name {
                simulated.push(PARAM_NAME_END_MARKER);
            }
            pending_name = false;
            if in_single {
                if single_open_pos.take() == Some(simulated.len()) {
                    quoted_null_positions.push(simulated.len());
                }
                in_single = false;
            } else {
                single_open_pos = Some(simulated.len());
                in_single = true;
            }
            index += 1; // drop the quote
            continue;
        }
        if ch == '"' && !in_single {
            if in_double {
                // Closing `"` of a double-quote span (walk dquote `"` arm).
                if pending_name {
                    simulated.push(PARAM_NAME_END_MARKER);
                }
                pending_name = false;
                if double_open_pos.take() == Some(simulated.len()) {
                    quoted_null_positions.push(simulated.len());
                }
                in_double = false;
            } else {
                // Opening `"` (walk outer `"` arm).
                if pending_name {
                    simulated.push(PARAM_NAME_END_MARKER);
                }
                pending_name = false;
                double_open_pos = Some(simulated.len());
                in_double = true;
            }
            index += 1; // drop the quote
            continue;
        }
        // Regular char, by span context.
        if in_single {
            // Single-quote span: only the three expansion-trigger bytes cook
            // to carriers (walk `'` span loop); everything else is quoted
            // data.
            match ch {
                '`' => simulated.push(DATA_BACKTICK),
                '"' => simulated.push(DATA_DQUOTE),
                _ => push_quoted_char(&mut simulated, &mut quoted_ifs_positions, ch, ifs, true),
            }
            index += 1;
            continue;
        }
        if in_double {
            // Double-quote span: `'` cooks to DATA_SQUOTE and the glob set
            // to CTLESC pairs (walk dquote arms); everything else is quoted
            // data. pending_name continues only through name bytes.
            match ch {
                '\'' => {
                    pending_name = false;
                    simulated.push(DATA_SQUOTE);
                }
                '*' | '?' | '[' | '@' | '+' | '!' => {
                    pending_name = false;
                    simulated.push(CTLESC);
                    push_quoted_char(&mut simulated, &mut quoted_ifs_positions, ch, ifs, true);
                }
                _ => push_quoted_char(&mut simulated, &mut quoted_ifs_positions, ch, ifs, true),
            }
            if !matches!(ch, '*' | '?' | '[' | '@' | '+' | '!' | '\'') {
                pending_name = pending_name && is_name_byte(ch);
            }
            index += 1;
            continue;
        }
        // Outside quotes: literal character (mark_literal_ifs_chars owns
        // the literal IFS marks; nothing recorded here). pending_name
        // continues only through name bytes (walk span arm's name-run
        // logic).
        pending_name = pending_name && is_name_byte(ch);
        simulated.push(ch);
        index += 1;
    }
    // Only apply if our simulation matches the actual cooked word.
    if simulated != cooked.as_ref() {
        return (cooked_with_marks.to_string(), false);
    }
    if quoted_ifs_positions.is_empty()
        && quoted_expansion_sites.is_empty()
        && quoted_null_positions.is_empty()
    {
        return (cooked_with_marks.to_string(), true);
    }
    // Apply \x1c marks at the recorded positions. The cooked_with_marks may
    // already have marks from mark_literal_ifs_chars; we need to account for
    // them when mapping positions — and a char those marks already protect
    // must NOT be marked again: the splitter consumes each glue as "protect
    // the next char", so a doubled glue spends the first glue on the second
    // and releases the IFS char itself (rubash#868 battery: IFS=:,
    // `"a:b"$w` split its quoted colon through exactly that double mark).
    // Positions are byte offsets in `cooked` (== `simulated`, rubash#876):
    // IFS_GLUE is skipped without advancing the counter, every other char
    // advances it by its UTF-8 length, so the counter always names the byte
    // offset of the current char.
    // All three position vectors record monotonic `simulated.len()` offsets,
    // so linear cursors replace three HashSet allocations.
    #[inline]
    fn cursor_matches(positions: &[usize], cursor: &mut usize, target: usize) -> bool {
        while *cursor < positions.len() && positions[*cursor] < target {
            *cursor += 1;
        }
        *cursor < positions.len() && positions[*cursor] == target
    }
    let mut result = String::with_capacity(
        cooked_with_marks.len()
            + quoted_ifs_positions.len()
            + quoted_expansion_sites.len() * QUOTED_EXPANSION_SITE.len_utf8()
            + quoted_null_positions.len() * QUOTED_NULL_MARKER.len_utf8(),
    );
    let mut cooked_pos = 0usize;
    let mut prev_glued = false;
    let mut qi = 0usize;
    let mut si = 0usize;
    let mut ni = 0usize;
    let mut emitted_null_pos: Option<usize> = None;
    for ch in cooked_with_marks.chars() {
        if !prev_glued
            && cursor_matches(&quoted_null_positions, &mut ni, cooked_pos)
            && emitted_null_pos != Some(cooked_pos)
        {
            result.push(QUOTED_NULL_MARKER);
            emitted_null_pos = Some(cooked_pos);
        }
        if ch == IFS_GLUE {
            result.push(ch);
            // Next char is the protected one; don't advance cooked_pos yet.
            prev_glued = true;
            continue;
        }
        // rubash#2706: the site marker goes immediately before the
        // expansion introducer so the walkers' one-shot flag attaches
        // to exactly that expansion.
        if cursor_matches(&quoted_expansion_sites, &mut si, cooked_pos) {
            result.push(QUOTED_EXPANSION_SITE);
        }
        if cursor_matches(&quoted_ifs_positions, &mut qi, cooked_pos) && !prev_glued {
            result.push(IFS_GLUE);
        }
        result.push(ch);
        prev_glued = false;
        cooked_pos += ch.len_utf8();
    }
    if cursor_matches(&quoted_null_positions, &mut ni, cooked_pos)
        && emitted_null_pos != Some(cooked_pos)
    {
        result.push(QUOTED_NULL_MARKER);
    }
    (result, true)
}

/// Fast path for the two dominant quoted-word shapes in shell loops:
/// 1. Whole double-quoted simple variable (`"$var"` / `"$1"` / `"$?"` etc.)
///    under standard whitespace IFS (`" \t\n"`).
/// 2. Whole non-empty plain ASCII literal `'...'` or `"..."` with no escapes,
///    expansions, glob metacharacters (in `"..."`), or IFS characters.
fn try_mark_quoted_ifs_fast(
    raw: &str,
    cooked_with_marks: &str,
    ifs: &str,
) -> Option<(String, bool)> {
    use crate::executor::markers::{PARAM_NAME_END_MARKER, QUOTED_EXPANSION_SITE};

    let bytes = raw.as_bytes();
    if bytes.len() < 3 {
        return None;
    }
    let first = bytes[0];
    let last = bytes[bytes.len() - 1];
    if first != last {
        return None;
    }
    let inner = &raw[1..raw.len() - 1];
    let inner_bytes = inner.as_bytes();

    if first == b'"' {
        // Shape 1: `"$var"` or `"$1"` / `"$?"` / `"$$"` / `"$!"` / `"$#"` / `"$-"` / `"$0"`.
        if inner_bytes.len() >= 2 && inner_bytes[0] == b'$' && ifs == " \t\n" {
            let tail = &inner_bytes[1..];
            if tail.len() == 1 && matches!(tail[0], b'?' | b'$' | b'!' | b'#' | b'-' | b'0'..=b'9')
            {
                if cooked_with_marks == inner {
                    let mut out = String::with_capacity(
                        QUOTED_EXPANSION_SITE.len_utf8() + cooked_with_marks.len(),
                    );
                    out.push(QUOTED_EXPANSION_SITE);
                    out.push_str(cooked_with_marks);
                    return Some((out, true));
                }
                return None;
            }
            if (tail[0] == b'_' || tail[0].is_ascii_alphabetic())
                && tail[1..]
                    .iter()
                    .all(|&b| b == b'_' || b.is_ascii_alphanumeric())
            {
                if cooked_with_marks.strip_suffix(PARAM_NAME_END_MARKER) == Some(inner) {
                    let mut out = String::with_capacity(
                        QUOTED_EXPANSION_SITE.len_utf8() + cooked_with_marks.len(),
                    );
                    out.push(QUOTED_EXPANSION_SITE);
                    out.push_str(cooked_with_marks);
                    return Some((out, true));
                }
                return None;
            }
        }
        // Shape 2a: plain ASCII `"literal"` without escapes, expansions, quotes,
        // glob metacharacters, or IFS characters.
        if inner.is_ascii()
            && !inner_bytes.iter().any(|&b| {
                matches!(
                    b,
                    b'"' | b'\'' | b'\\' | b'$' | b'`' | b'*' | b'?' | b'[' | b'@' | b'+' | b'!'
                )
            })
            && !ifs.as_bytes().iter().any(|b| inner_bytes.contains(b))
            && cooked_with_marks == inner
        {
            return Some((cooked_with_marks.to_string(), true));
        }
    } else if first == b'\'' {
        // Shape 2b: plain ASCII `'literal'` without quotes, backticks, or IFS characters.
        if inner.is_ascii()
            && !inner_bytes
                .iter()
                .any(|&b| matches!(b, b'\'' | b'"' | b'`'))
            && !ifs.as_bytes().iter().any(|b| inner_bytes.contains(b))
            && cooked_with_marks == inner
        {
            return Some((cooked_with_marks.to_string(), true));
        }
    }
    None
}
