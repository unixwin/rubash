use super::*;

/// Byte ranges `[start, end)` of every top-level `${...}` braced-parameter
/// region in `value` (closing `}` inclusive), skipping single-quoted text and
/// whole command-substitution bodies — the same `${` + matching_parameter_brace
/// walk the `:=` pre-scan uses (apply_parameter_assignment_expansions_in_word).
/// A `${` without a matching `}` is left unrecorded (the walker reports it).
pub(in super::super) fn top_level_braced_parameter_regions(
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
pub(in super::super) fn top_level_arithmetic_regions(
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

pub(in super::super) fn preserve_prompt_escapes(value: &str) -> String {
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
pub(in super::super) fn normalize_dollar_double_quotes(value: &str) -> std::borrow::Cow<'_, str> {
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
pub(in super::super) fn dequote_ctlesc(value: &str) -> String {
    crate::executor::markers::dequote_ctlesc_pairs(value)
}

/// True when `word` still carries quote syntax at the WORD level. Raw
/// `'`/`"` characters inside `${...}`, `$(...)`, `$'...'`, or backtick
/// bodies belong to that expansion (the lexer keeps those bodies verbatim)
/// and do not count - GNU dequote_word only strips quote syntax the parser
/// placed on the original word.
pub(in super::super) fn word_level_quote_syntax(word: &str) -> bool {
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
