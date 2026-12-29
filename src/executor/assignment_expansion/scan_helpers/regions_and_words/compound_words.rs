use super::super::*;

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
