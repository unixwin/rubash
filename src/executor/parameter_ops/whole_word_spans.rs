/// When `word` is exactly one `$((...))` arithmetic expansion, return its
/// body — the text between the opening `$((` and ITS closing `))`. GNU
/// parse.y:5516 read_token_word hands every `$((` to parse.y:4451
/// parse_comsub, which (parse.y:4462-4470) delegates to parse.y:3877
/// parse_matched_pair(P_ARITH): the span closes at the FIRST `))` that
/// returns the paren depth — seeded by the `$(` plus the second `(` — to
/// zero, with quotes and backslash escapes opaque to the count
/// (parse.y:3999-4000 LEX_PASSNEXT, parse.y:4041-4046 push_delimiter).
/// After the span the word walk continues (parse.y:5521 `goto
/// next_character`), so a later `$((`/`$param` in the same word is an
/// independent expansion event. The naive `strip_prefix("$((") +
/// strip_suffix("))")` admission — which pairs the FIRST `$((` with the
/// LAST `))` of the word — glues the in-between material into one merged
/// expression (rubash#376: `"$((1+1)):$((2+2))"` evaluated `1+1)):4`
/// instead of printing `2:4`). This is the whole-word admission for the
/// `$((...))` fast paths: `Some(body)` only when the first balanced
/// closer is the word's final characters, `None` when it closes early
/// (the caller falls through to the embedded walker, which already
/// anchors each `$((` independently).
pub(in crate::executor) fn whole_word_arithmetic_substitution_body(word: &str) -> Option<&str> {
    // GNU parse.y:4976: the `$((` verdict precedes the span capture — a
    // construct whose group closes before anything but `)` (e.g.
    // `$((echo hi) 2>&1)`) is a command substitution, not arithmetic, and
    // must decline here so the `$(`/embedded-walker fallbacks run it
    // (issue #512).
    // expw hotspot H2: the `$((` prefix is a precondition of the strip
    // below; testing it first keeps every non-arithmetic quoted word off
    // the verdict scanner entirely.
    let rest = word.strip_prefix("$((")?;
    if !crate::lexer::dollar_double_paren_is_arithmetic(word.get(1..)?) {
        return None;
    }
    let bytes = rest.as_bytes();
    // Same scan contract as the embedded walker's collector
    // (embedded_mutations.rs collect_dollar_paren_arithmetic_expansion):
    // depth starts at 2 — the `$(` plus the second `(`.
    let mut depth: usize = 2;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut index = 0usize;
    while index < bytes.len() {
        let ch = bytes[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if single {
            single = ch != b'\'';
            index += 1;
            continue;
        }
        if double {
            if ch == b'\\' {
                escaped = true;
            } else if ch == b'"' {
                double = false;
            }
            index += 1;
            continue;
        }
        match ch {
            b'\\' => escaped = true,
            b'\'' => single = true,
            b'"' => double = true,
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    // `bytes[index - 1]` is the first `)` of the `))` pair;
                    // the closer must be the word's final two characters.
                    return (index + 1 == bytes.len()).then_some(&rest[..index - 1]);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// Whether a parameter default/alternate word contains a backslash-escaped
/// IFS whitespace character. In an unquoted word such an escape keeps the
/// whitespace literal and suppresses field splitting (parse.y parameter
/// scanner), which the String-based operator path cannot express because it
/// unescapes the whitespace to a real separator before field splitting runs.
pub(in crate::executor) fn parameter_word_has_escaped_whitespace(word: &str) -> bool {
    word.as_bytes()
        .windows(2)
        .any(|pair| pair[0] == b'\\' && matches!(pair[1], b' ' | b'\t' | b'\n'))
}

pub(in crate::executor) fn command_substitution_spans_whole_word(word: &str) -> bool {
    let Some(rest) = word.strip_prefix("$(") else {
        return false;
    };

    let chars: Vec<(usize, char)> = rest.char_indices().collect();
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut index = 0usize;
    while index < chars.len() {
        let (offset, ch) = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if ch == '\\' && !single {
            escaped = true;
            index += 1;
            continue;
        }
        // Inside double quotes, `$(...)` is a nested command substitution
        // (GNU parse.y `xparse_dolparen` / subst.c
        // `extract_command_substitution`): a `"` inside the nested `$(...)`
        // does NOT close the outer double quote.  Skip the nested `$(...)`
        // as a unit *before* the `"` toggle below so the outer `double`
        // state is preserved.
        if double
            && ch == '$'
            && chars.get(index + 1).is_some_and(|(_, next)| *next == '(')
            && chars.get(index + 2).is_none_or(|(_, next)| *next != '(')
        {
            if let Some(next_index) = skip_nested_dollar_paren_whole_word(&chars, index) {
                index = next_index;
                continue;
            }
        }
        match ch {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '(' if !single && !double => depth += 1,
            ')' if !single && !double => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return offset + ch.len_utf8() == rest.len();
                }
            }
            _ => {}
        }
        index += 1;
    }
    false
}

/// Skip a nested `$(...)` command substitution that appears inside double
/// quotes, returning the character index just past the matching `)`.
/// The nested `$(...)` has its own independent quote state so a `"` inside
/// it does not affect the caller's `double` flag.  Mirrors GNU
/// `xparse_dolparen` (parse.y) and `extract_command_substitution` (subst.c).
fn skip_nested_dollar_paren_whole_word(chars: &[(usize, char)], start: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut cursor = start + 2; // skip `$(``
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    while cursor < chars.len() {
        let (_, ch) = chars[cursor];
        if escaped {
            escaped = false;
            cursor += 1;
            continue;
        }
        if ch == '\\' && !single {
            escaped = true;
            cursor += 1;
            continue;
        }
        if ch == '\'' && !double {
            single = !single;
            cursor += 1;
            continue;
        }
        // Recursively skip nested `$(...)` inside double quotes.
        if double
            && ch == '$'
            && chars.get(cursor + 1).is_some_and(|(_, next)| *next == '(')
            && chars.get(cursor + 2).is_none_or(|(_, next)| *next != '(')
        {
            if let Some(next_cursor) = skip_nested_dollar_paren_whole_word(chars, cursor) {
                cursor = next_cursor;
                continue;
            }
        }
        if ch == '"' && !single {
            double = !double;
            cursor += 1;
            continue;
        }
        if !single
            && !double
            && ch == '$'
            && chars.get(cursor + 1).is_some_and(|(_, next)| *next == '(')
            && chars.get(cursor + 2).is_none_or(|(_, next)| *next != '(')
        {
            depth += 1;
            cursor += 2;
            continue;
        }
        if !single && !double && ch == '(' {
            depth += 1;
        }
        if !single && !double && ch == ')' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(cursor + 1);
            }
        }
        cursor += 1;
    }
    None
}

pub(in crate::executor) fn backtick_substitution_spans_whole_word(word: &str) -> bool {
    let Some(rest) = word.strip_prefix('`') else {
        return false;
    };

    let mut escaped = false;
    for (index, ch) in rest.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '`' {
            return index + ch.len_utf8() == rest.len();
        }
    }
    false
}
