use super::*;

/// parse.y:5443-5460 read_token_word PST_REGEXP: the first unescaped `(' in
/// the regex word opens parse_matched_pair (`(',`)') — when its group never
/// closes, the scan dies at EOF. Returns the line that `(' sits on (the
/// scan's start_lineno, parse.y:3901), or None when every unescaped group
/// closes. A backslash escapes the next character (LEX_PASSNEXT,
/// parse.y:3965-3984), so `\(` never opens a pair.
pub(super) fn unclosed_regex_paren_line(word: &str, base_line: usize) -> Option<usize> {
    let mut depth = 0isize;
    let mut open_line = base_line;
    let mut line = base_line;
    let mut escaped = false;
    for ch in word.chars() {
        if ch == '\n' {
            line += 1;
        }
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '(' => {
                if depth == 0 {
                    open_line = line;
                }
                depth += 1;
            }
            ')' => depth -= 1,
            _ => {}
        }
    }
    (depth > 0).then_some(open_line)
}

/// The same parse_matched_pair scan as `unclosed_regex_paren_line`, run
/// over a merged RHS argument's RAW text (rubash#1290 residual). The scan
/// GNU runs is over the raw input stream (parse.y:3901-3912): a backslash
/// protects the next character (LEX_PASSNEXT, parse.y:3965-3984), and a
/// quote character inside the scan is consumed as a nested matched pair
/// whose contents never count toward the paren depth (parse.y:4040-4051)
/// — which is also why a paren inside a quoted PREFIX of the raw form
/// (`a"(b"c') never opens a pair: shellquote has already consumed it
/// before the `(' special case (parse.y:5417). An unterminated quote
/// inside the scan swallows the rest of the text here; GNU would recurse
/// and report the quote's own EOF instead — a boundary this helper does
/// not model (the paren is still unclosed, only the wording differs).
pub(super) fn unclosed_regex_paren_line_in_raw(raw: &str, base_line: usize) -> Option<usize> {
    let mut depth = 0isize;
    let mut open_line = base_line;
    let mut line = base_line;
    let mut escaped = false;
    let mut quote: Option<char> = None;
    // Whether the open '...' quote is the $'...' ANSI form, whose
    // backslashes escape (P_ALLOWESC, parse.y:3990-3996); a plain '...'
    // treats a backslash as a literal character.
    let mut quote_dollar_single = false;
    let mut prev = '\0';
    for ch in raw.chars() {
        if ch == '\n' {
            line += 1;
        }
        match quote {
            Some('\'') => {
                if escaped {
                    escaped = false;
                } else if ch == '\\' && quote_dollar_single {
                    escaped = true;
                } else if ch == '\'' {
                    quote = None;
                }
            }
            Some(q) => {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == q {
                    quote = None;
                }
            }
            None => {
                if escaped {
                    escaped = false;
                } else {
                    match ch {
                        '\\' => escaped = true,
                        '\'' | '"' | '`' => {
                            quote_dollar_single = ch == '\'' && prev == '$';
                            quote = Some(ch);
                        }
                        '(' => {
                            if depth == 0 {
                                open_line = line;
                            }
                            depth += 1;
                        }
                        ')' => depth -= 1,
                        _ => {}
                    }
                }
            }
        }
        prev = ch;
    }
    (depth > 0).then_some(open_line)
}

/// parse.y:5466-5489 read_token_word under PST_EXTPAT (`==` / `!=` /
/// `=`): the pattern word is read with the extglob group machinery
/// armed, so a PATTERN_CHAR (`@ * + ? !`, syntax.h:90-92) directly
/// before `(` hands the group to parse_matched_pair — when the group
/// never closes, the scan dies at EOF. Returns the line the group's
/// `(` sits on, or None when every group closes. The value form (the
/// word was one unquoted fragment): only backslash escapes state; a
/// `(` counts only as a PATTERN_CHAR tail at depth 0 — inside a group
/// every paren nests, exactly as parse_matched_pair counts.
pub(super) fn unclosed_pattern_group_line(word: &str, base_line: usize) -> Option<usize> {
    let mut depth = 0isize;
    let mut open_line = base_line;
    let mut line = base_line;
    let mut escaped = false;
    let mut prev_op = false;
    for ch in word.chars() {
        if ch == '\n' {
            line += 1;
        }
        if escaped {
            escaped = false;
            prev_op = false;
            continue;
        }
        match ch {
            '\\' => {
                escaped = true;
                prev_op = false;
            }
            '(' => {
                if depth == 0 {
                    if prev_op {
                        open_line = line;
                        depth = 1;
                    }
                } else {
                    depth += 1;
                }
                prev_op = false;
            }
            ')' => {
                if depth > 0 {
                    depth -= 1;
                }
                prev_op = false;
            }
            '@' | '*' | '+' | '?' | '!' => prev_op = true,
            _ => prev_op = false,
        }
    }
    (depth > 0).then_some(open_line)
}

/// The same group scan over a merged RHS argument's RAW text
/// (rubash#3229, mirroring `unclosed_regex_paren_line_in_raw`): quote
/// characters are consumed as nested matched pairs whose contents
/// never supply a PATTERN_CHAR (parse.y:4040-4051), so a quoted or
/// escaped operator never opens a group.
pub(super) fn unclosed_pattern_group_line_in_raw(raw: &str, base_line: usize) -> Option<usize> {
    let mut depth = 0isize;
    let mut open_line = base_line;
    let mut line = base_line;
    let mut escaped = false;
    let mut quote: Option<char> = None;
    let mut quote_dollar_single = false;
    let mut prev_op = false;
    let mut prev = '\0';
    for ch in raw.chars() {
        if ch == '\n' {
            line += 1;
        }
        match quote {
            Some('\'') => {
                if escaped {
                    escaped = false;
                } else if ch == '\\' && quote_dollar_single {
                    escaped = true;
                } else if ch == '\'' {
                    quote = None;
                }
                prev_op = false;
            }
            Some(q) => {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == q {
                    quote = None;
                }
                prev_op = false;
            }
            None => {
                if escaped {
                    escaped = false;
                    prev_op = false;
                } else {
                    match ch {
                        '\\' => {
                            escaped = true;
                            prev_op = false;
                        }
                        '\'' | '"' | '`' => {
                            quote_dollar_single = ch == '\'' && prev == '$';
                            quote = Some(ch);
                            prev_op = false;
                        }
                        '(' => {
                            if depth == 0 {
                                if prev_op {
                                    open_line = line;
                                    depth = 1;
                                }
                            } else {
                                depth += 1;
                            }
                            prev_op = false;
                        }
                        ')' => {
                            if depth > 0 {
                                depth -= 1;
                            }
                            prev_op = false;
                        }
                        '@' | '*' | '+' | '?' | '!' => prev_op = true,
                        _ => prev_op = false,
                    }
                }
            }
        }
        prev = ch;
    }
    (depth > 0).then_some(open_line)
}

/// The character at GNU's reader index immediately after the collected
/// argument at `index`, when that character never reached the argument
/// list. A token-initial `#' comments out the rest of the physical line
/// in rubash's lexer (scanner.rs, on parse.y:3630-3643), so a fragment
/// glued to the offending token can vanish entirely (`[[ a == (#i)bar ]]'
/// collects only `a', `==', `('). GNU's cond parser reports the `('
/// before reading that fragment, and error_token_from_text
/// (parse.y:6772-6808) derives the near token from the raw line — the
/// reader index still sits on the `#' — so consult the same raw line
/// here. Returns that one character when it is not one of
/// error_token_from_text's break characters (` \n\t;|&`); any
/// reconstruction mismatch falls back to no character (the args-only
/// behaviour).
pub(super) fn source_char_after_arg(
    args: &[CondArg],
    index: usize,
    text: &str,
    source_line_offset: usize,
) -> Option<char> {
    let line = args.get(index)?.3;
    // Only this conditional's fragments on the offending argument's own
    // physical line can anchor the span: walk back over same-line
    // fragments (a fragment whose leading whitespace carries a newline
    // starts the line's span).
    let mut start = index;
    while start > 0 && args[start - 1].3 == line && !args[start].2.contains('\n') {
        start -= 1;
    }
    let mut span = String::new();
    for (_, raw, ws, _) in &args[start..=index] {
        span.push_str(ws);
        span.push_str(raw);
    }
    let span = span.rsplit('\n').next()?;
    if span.is_empty() {
        return None;
    }
    let line_text = line
        .checked_sub(source_line_offset)
        .and_then(|in_text| super::parse_loop::source_line_by_number(text, in_text))?;
    // Anchor the search at this conditional's own `[[` so an identical
    // fragment run elsewhere on the line cannot supply the character.
    let search_from = line_text.rfind("[[")?;
    let end = search_from + line_text[search_from..].find(span)? + span.len();
    let c = line_text[end..].chars().next()?;
    (!matches!(c, ' ' | '\n' | '\t' | ';' | '|' | '&')).then_some(c)
}

/// The near token for a virtual-newline offender, read off the raw
/// source line the way error_token_from_text does (parse.y:6772-6808).
///
/// Same root-cause family as #3031/t0416's `source_char_after_arg` (a
/// `#` comment swallows text before tokenization, so the collected
/// arguments cannot see it), but a different landing point: t0416
/// borrows ONE character glued to a real offending argument, while
/// here the offender IS the virtual newline and the whole near token
/// comes from the raw line tail. GNU's reader, on hitting the `#`
/// comment branch (parse.y:3630-3643), discards to EOL and returns the
/// `\n` with `shell_input_line_index` sitting AT it, so
/// error_token_from_text backs over the newline and the non-break run
/// behind it — comment text included: `[[ a == #x ]]` names `]]`,
/// `[[ a == #x` names `#x`, `[[ -n #x ]]` names `]]` (rubash#3227).
/// A plain newline with no swallowed text walks to the same token the
/// args-only walk names (`[[ a ==` names `==`), so this replaces
/// nothing — it only supplies what the args cannot see. Returns None
/// when the line is unavailable or carries no token (all whitespace),
/// leaving the args-only walk as the fallback.
pub(super) fn virtual_newline_source_near(
    args: &[CondArg],
    anchor: usize,
    text: &str,
    source_line_offset: usize,
) -> Option<String> {
    let line = newline_line(args, anchor);
    let line_text = line
        .checked_sub(source_line_offset)
        .and_then(|in_text| super::parse_loop::source_line_by_number(text, in_text))?;
    // error_token_from_text first backs over trailing whitespace and
    // the newline (parse.y:6787-6793); trimming here makes
    // walk_back_over_text's end-anchored walk identical to that scan.
    let trimmed = line_text.trim_end();
    if trimmed.is_empty() {
        return None;
    }
    let near = walk_back_over_text(trimmed);
    (!near.is_empty()).then_some(near)
}

/// error_token_from_text (parse.y:6772-6808): the reported token is the
/// run of non-break characters (` \n\t;|&` are the breaks) ending at
/// token_end — glued fragments BEFORE the offending one merge into it
/// whole, but past the offending token the run extends by at most the
/// single character at the reader index (see the forward step below).
pub(super) fn walk_back_near_token(
    args: &[CondArg],
    index: usize,
    source_extra: Option<char>,
) -> String {
    // Raw text (quote/escape forms intact): GNU's error_token_from_text
    // names the source form of the offending word (`syntax error near
    // `\<'', not `<').
    let orig = index;
    let mut start = index;
    // rubash#1353: an offending fragment that itself starts with a break
    // character (a single `&' or `|') BEGINS GNU's reported token — the
    // error_token_from_text scan cannot cross a break character
    // backwards, so glued predecessors stay out (`a&b' reports `&b',
    // not `a&b'; `-n x&y' reports `&y'). The `;' separator is the same
    // break-led shape (rubash#1537): `[[ a =~ (b)]]; ...' trips on the
    // `;' after the absorbed regex word and GNU reports near `;'',
    // never the glued run `(b)]];'.
    let offender_raw = &args[orig].1;
    let break_led = (offender_raw.starts_with('&')
        || offender_raw.starts_with('|')
        || offender_raw.starts_with(';'))
        && offender_raw != "&&"
        && offender_raw != "||";
    if !break_led {
        while start > 0 && args[start].2.is_empty() {
            start -= 1;
        }
    }
    // GNU's scan (parse.y:6787-6793) is anchored at the end of the token
    // the reader consumed and walks back over non-break characters
    // (" \n\t;|&" are the breaks): fragments glued BEFORE the offending
    // one merge through the walk above. The forward direction is NOT a
    // walk — token_end is fixed at shell_input_line_index + 1
    // (parse.y:6787-6789: the reader index sits on the next unread
    // character, and that one character is included when it is not
    // whitespace), so exactly ONE further character past the offending
    // token can join the report: `[[ a == (a ]]` trips on the `('
    // fragment and GNU reports `(a' (rubash#1125); `[[ a == (b) ]]`
    // reports `(b', never `(b)' — the run ends before the reader's
    // next token (rubash#1524). When the offending fragment is
    // break-led, the reader's token is the break character alone and
    // the one extra character comes from the rest of that same
    // fragment (`5&3]]' -> `&3', rubash#1353). A glued `]]' that the
    // lexer absorbed into a word fragment (`b]]', `3]]') IS part of
    // GNU's reader token and stays.
    let mut near: String = (start..orig)
        .filter_map(|i| args.get(i))
        .map(|(_, raw, _, _)| raw.as_str())
        .collect();
    let mut extra_spent = false;
    if break_led {
        let mut chars = args[orig].1.chars();
        if let Some(first) = chars.next() {
            near.push(first);
        }
        if let Some(c) = chars.next() {
            if !matches!(c, ' ' | '\t' | '\n' | ';' | '|' | '&') {
                near.push(c);
                extra_spent = true;
            }
        }
    } else {
        near.push_str(&args[orig].1);
    }
    let mut extra_taken = extra_spent;
    if !extra_taken {
        if let Some(next) = args.get(orig + 1).filter(|next| next.2.is_empty()) {
            if let Some(c) = next.1.chars().next() {
                if !matches!(c, ' ' | '\t' | '\n' | ';' | '|' | '&') {
                    near.push(c);
                    extra_taken = true;
                }
            }
        }
    }
    if !extra_taken {
        // No collected fragment carries the character at the reader
        // index — it may have been swallowed before tokenization (a
        // glued comment is the known shape). error_token_from_text
        // reads it from the raw line either way (parse.y:6787-6789);
        // `source_extra' is that character, precomputed by the caller
        // from the raw line (see source_char_after_arg).
        if let Some(c) = source_extra {
            near.push(c);
        }
    }
    near
}

/// rubash#1560: the near for an offending token that a glued break
/// character (`;' `|' `&') immediately follows. error_token_from_text
/// (parse.y:6772-6808) is anchored at the reader index when
/// report_syntax_error runs, on that character: the backward walk stops
/// ON it and reports it alone (`[[ a =~ (b)]] && echo T; ...' reports near
/// `;'', not `T''; `[[ (-n a||b) ]]' reports near `|''). A spaced one
/// starts a fresh token run (its leading whitespace is non-empty) and the
/// near stays the offending token's own.
pub(super) fn glued_break_near(args: &[CondArg], offender_index: usize) -> Option<String> {
    let next = args.get(offender_index + 1)?;
    let first = next.1.chars().next()?;
    (next.2.is_empty() && matches!(first, ';' | '|' | '&')).then(|| first.to_string())
}

/// The near token for a `]]' (COND_END) offender. error_token_from_text
/// (parse.y:6772-6808) walks the SOURCE TEXT backward from the end of
/// the offending token over non-break characters (` \n\t;|&' break),
/// stopping ON the first break character — which is therefore part of
/// the report when it is not whitespace (`&]]'), and glued word
/// fragments before it join the run (`(]]'). The collected arguments'
/// (leading_ws, raw) pairs reconstruct that source text exactly over
/// the span the walk can reach. Falls back to the bare `]]' when the
/// closer is the virtual end-of-arguments token rather than a
/// collected argument (rubash#1554).
pub(super) fn end_near_token(args: &[CondArg]) -> String {
    if !args.last().is_some_and(|(_, raw, _, _)| raw == "]]") {
        return "]]".to_string();
    }
    let text: String = args
        .iter()
        .flat_map(|(_, raw, ws, _)| [ws.as_str(), raw.as_str()])
        .collect();
    walk_back_over_text(&text)
}

/// error_token_from_text's backward walk over a reconstructed source
/// text (parse.y:6772-6808): from the text's end, walk back over
/// non-break characters (` \n\t;|&' break), landing ON the break
/// character that stopped the walk — which therefore stays in the
/// report when it is not whitespace.
pub(super) fn walk_back_over_text(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let bytes = text.as_bytes();
    let token_end = bytes.len();
    let mut i = token_end - 1;
    // Backward over the non-break run (parse.y:6787-6793): `i' lands on
    // the break character that stopped the walk, or on the first byte.
    while i > 0 && !matches!(bytes[i], b' ' | b'\n' | b'\t' | b';' | b'|' | b'&') {
        i -= 1;
    }
    // Forward over whitespace only (parse.y:6795-6796): a non-whitespace
    // break character stays as the report's first character.
    while i < token_end && matches!(bytes[i], b' ' | b'\n' | b'\t' | b'\r' | 0x0b | 0x0c) {
        i += 1;
    }
    text[i..token_end].to_string()
}
