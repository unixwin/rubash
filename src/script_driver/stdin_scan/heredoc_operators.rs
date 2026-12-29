use super::{HeredocScanContext, HeredocScanState};

pub(super) fn scan_heredoc_operators_with_state(
    line: &str,
    state: &mut HeredocScanState,
) -> Vec<(String, bool)> {
    scan_heredoc_operators_full(line, state).0
}

/// scan_heredoc_operators_with_state plus the unterminated-quote signal of
/// the delimiter word (rubash#351): GNU read_token_word (parse.y:5419-5437)
/// reads the here-document delimiter as an ordinary WORD, so a quote that
/// never closes keeps the read open to EOF — no heredoc is declared and the
/// parser dies with `unexpected EOF while looking for matching `q''.
/// Whether the quote char at `pos` is `$'`-prefixed (ANSI-C quoting): a
/// `$` immediately before it that is not itself escaped — an odd `\` run
/// before the `$` escapes it instead (parse.y:5366-5398 backslash arm).
fn dollar_quote_prefix(chars: &[char], pos: usize) -> bool {
    if pos == 0 || chars[pos - 1] != '$' {
        return false;
    }
    let mut dollars = 0usize;
    let mut j = pos;
    while j > 0 && chars[j - 1] == '$' {
        dollars += 1;
        j -= 1;
    }
    let mut backslashes = 0usize;
    while j > 0 && chars[j - 1] == '\\' {
        backslashes += 1;
        j -= 1;
    }
    let effective_dollars = if backslashes % 2 == 1 {
        dollars.saturating_sub(1)
    } else {
        dollars
    };
    effective_dollars % 2 == 1
}

fn quote_context(chars: &[char], pos: usize) -> HeredocScanContext {
    if chars[pos] == '"' {
        HeredocScanContext::DoubleQuote
    } else {
        HeredocScanContext::SingleQuote {
            ansi: dollar_quote_prefix(chars, pos),
        }
    }
}

pub(super) fn scan_heredoc_operators_full(
    line: &str,
    state: &mut HeredocScanState,
) -> (Vec<(String, bool)>, Option<char>) {
    // perf21 byte admission: an empty context stack plus a line with no
    // byte that can declare `<<` or open a context cannot move the state,
    // so skip the char materialization entirely (GNU read_token streams
    // the input once; this walk is the gather's per-line substitute).
    if state.contexts.is_empty()
        && !line
            .bytes()
            .any(|b| matches!(b, b'<' | b'(' | b'\'' | b'"' | b'`' | b'$'))
    {
        return (Vec::new(), None);
    }
    // GNU read_token_word (parse.y:5419-5437) reads the heredoc delimiter
    // as an ordinary WORD: a quote that never closes keeps reading lines
    // until EOF, where the word read FAILS with `unexpected EOF while
    // looking for matching `q'' and NO heredoc is ever declared — the
    // redirection never gathers a body (rubash#351: `cat <<'E` + line `E`
    // was silently accepted as delimiter E with an EOF warning). An
    // unterminated quote in the delimiter therefore suppresses the
    // declaration and is reported for the EOF diagnostic.
    let mut unclosed_delimiter_quote: Option<char> = None;
    let chars: Vec<char> = line.chars().collect();
    let mut declarations = Vec::new();
    let mut expect_delim: Option<bool> = None;
    let mut i = 0usize;
    // Command-position tracking for the `((` dispatch, mirroring GNU
    // parse_dparen's reserved_word_acceptable gate: a line start, an
    // operator boundary, or a command keyword puts a following `((` in
    // command position.
    let mut at_command = true;
    'line: while i < chars.len() {
        // Resume inside whatever an earlier line (or span of this line)
        // left open: `<<` is an operator only at token level
        // (parse.y:3692-3701); every other context consumes its span
        // without declarations (rubash#3962).
        match state.contexts.last().copied() {
            Some(HeredocScanContext::SingleQuote { ansi }) => {
                while i < chars.len() {
                    let ch = chars[i];
                    i += 1;
                    if ch == '\'' {
                        state.contexts.pop();
                        break;
                    }
                    if ansi && ch == '\\' {
                        i += 1;
                    }
                }
                continue 'line;
            }
            Some(HeredocScanContext::DoubleQuote) => {
                while i < chars.len() {
                    match chars[i] {
                        '"' => {
                            state.contexts.pop();
                            i += 1;
                            break;
                        }
                        '\\' => i += 2,
                        '$' if chars.get(i + 1) == Some(&'(') && chars.get(i + 2) == Some(&'(') => {
                            state.contexts.push(HeredocScanContext::Arith(2));
                            i += 3;
                            break;
                        }
                        '$' if chars.get(i + 1) == Some(&'(') => {
                            state.contexts.push(HeredocScanContext::Live);
                            i += 2;
                            break;
                        }
                        '$' if chars.get(i + 1) == Some(&'{') => {
                            state.contexts.push(HeredocScanContext::Brace);
                            i += 2;
                            break;
                        }
                        '`' => {
                            state.contexts.push(HeredocScanContext::Backquote);
                            i += 1;
                            break;
                        }
                        _ => i += 1,
                    }
                }
                continue 'line;
            }
            Some(HeredocScanContext::Backquote) => {
                while i < chars.len() {
                    let ch = chars[i];
                    i += 1;
                    if ch == '`' {
                        state.contexts.pop();
                        break;
                    }
                    if ch == '\\' {
                        i += 1;
                    }
                }
                continue 'line;
            }
            Some(HeredocScanContext::Brace) => {
                while i < chars.len() {
                    match chars[i] {
                        '}' => {
                            state.contexts.pop();
                            i += 1;
                            break;
                        }
                        '\\' => i += 2,
                        '$' if chars.get(i + 1) == Some(&'(') && chars.get(i + 2) == Some(&'(') => {
                            state.contexts.push(HeredocScanContext::Arith(2));
                            i += 3;
                            break;
                        }
                        '$' if chars.get(i + 1) == Some(&'(') => {
                            state.contexts.push(HeredocScanContext::Live);
                            i += 2;
                            break;
                        }
                        '$' if chars.get(i + 1) == Some(&'{') => {
                            state.contexts.push(HeredocScanContext::Brace);
                            i += 2;
                            break;
                        }
                        '`' => {
                            state.contexts.push(HeredocScanContext::Backquote);
                            i += 1;
                            break;
                        }
                        '\'' | '"' => {
                            state.contexts.push(quote_context(&chars, i));
                            i += 1;
                            break;
                        }
                        _ => i += 1,
                    }
                }
                continue 'line;
            }
            Some(HeredocScanContext::Arith(_)) => {
                // Arithmetic body: parens nest the span; `<<` is the
                // shift operator, never a heredoc. Quotes, `` ` ``,
                // `$(`/`${`/`$((` open real nested contexts (a `<<`
                // inside `$(` is live — its body gathers from this
                // stream).
                while i < chars.len() {
                    match chars[i] {
                        '\\' => i += 2,
                        '(' => {
                            if let Some(HeredocScanContext::Arith(d)) = state.contexts.last_mut() {
                                *d += 1;
                            }
                            i += 1;
                        }
                        ')' => {
                            let depth = match state.contexts.last_mut() {
                                Some(HeredocScanContext::Arith(d)) => {
                                    *d -= 1;
                                    *d
                                }
                                _ => 0,
                            };
                            i += 1;
                            if depth == 0 {
                                state.contexts.pop();
                                at_command = true;
                                break;
                            }
                        }
                        '$' if chars.get(i + 1) == Some(&'(') && chars.get(i + 2) == Some(&'(') => {
                            // Nested `$((` is still shift-suppressed
                            // arithmetic: fold it into this depth.
                            if let Some(HeredocScanContext::Arith(d)) = state.contexts.last_mut() {
                                *d += 2;
                            }
                            i += 3;
                        }
                        '$' if chars.get(i + 1) == Some(&'(') => {
                            state.contexts.push(HeredocScanContext::Live);
                            i += 2;
                            break;
                        }
                        '$' if chars.get(i + 1) == Some(&'{') => {
                            state.contexts.push(HeredocScanContext::Brace);
                            i += 2;
                            break;
                        }
                        '`' => {
                            state.contexts.push(HeredocScanContext::Backquote);
                            i += 1;
                            break;
                        }
                        '\'' | '"' => {
                            state.contexts.push(quote_context(&chars, i));
                            i += 1;
                            break;
                        }
                        _ => i += 1,
                    }
                }
                continue 'line;
            }
            Some(HeredocScanContext::Live) | None => {}
        }
        // Token level — also inside a Live context, where `<<` is a real
        // heredoc operator whose body this reader gathers.
        match chars[i] {
            ' ' | '\t' => i += 1,
            '#' => break,
            '$' if chars.get(i + 1) == Some(&'(') && chars.get(i + 2) == Some(&'(') => {
                // `$((` arithmetic expansion at token boundary: the body
                // is arithmetic text (parse.y read_token_word ->
                // parse_matched_pair), so `<<` there never declares.
                state.contexts.push(HeredocScanContext::Arith(2));
                i += 3;
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                // `$(` command substitution: operator-live — a `<<`
                // inside declares a heredoc gathered from this input
                // (parse.y:3120 gather_here_documents).
                state.contexts.push(HeredocScanContext::Live);
                i += 2;
                at_command = true;
            }
            '$' if chars.get(i + 1) == Some(&'{') => {
                state.contexts.push(HeredocScanContext::Brace);
                i += 2;
            }
            '(' if chars.get(i + 1) == Some(&'(') && at_command => {
                // Command-position `((` arithmetic command: parse_dparen
                // consumes the whole body before read_token's redirection
                // branch ever runs (parse.y:3727-3728).
                state.contexts.push(HeredocScanContext::Arith(2));
                i += 2;
            }
            '(' => {
                // Subshell `(`, procsub `<(`/`>(` (the `<`/`>` already
                // scanned) or function-header parens: the `)` closer
                // tracks the context so text after it scans token-level
                // again.
                state.contexts.push(HeredocScanContext::Live);
                i += 1;
                at_command = true;
            }
            ')' => {
                if matches!(state.contexts.last(), Some(HeredocScanContext::Live)) {
                    state.contexts.pop();
                }
                i += 1;
                at_command = true;
            }
            '<' => {
                if chars.get(i + 1) == Some(&'<') {
                    match chars.get(i + 2) {
                        Some(&'<') => i += 3, // <<< herestring: no body
                        Some(&'-') => {
                            expect_delim = Some(true);
                            i += 3;
                        }
                        _ => {
                            expect_delim = Some(false);
                            i += 2;
                        }
                    }
                } else {
                    i += 1;
                }
                at_command = false;
            }
            '>' | '|' | '&' | ';' => {
                i += 1;
                at_command = true;
            }
            _ => {
                // One word, honoring quoting; comparison text is dequoted.
                let mut word = String::new();
                'word: while i < chars.len() {
                    match chars[i] {
                        ' ' | '\t' | '<' | '>' | '|' | '&' | ';' | '(' | ')' => break,
                        '$' if chars.get(i + 1) == Some(&'(') && chars.get(i + 2) == Some(&'(') => {
                            // `$((` arithmetic expansion is one atomic word
                            // piece (read_token_word -> parse_matched_pair):
                            // consume the whole span into the word so its
                            // shift operators never lex as `<<` redirections
                            // (parse.y:3727 keeps the body away from
                            // read_token's redirection branch). A span still
                            // open at end of line propagates its depth into
                            // the carried state so continuation lines keep
                            // the suppression; a nested `$(`/`${`/quote
                            // left open propagates as its own context.
                            let mut depth = 2i64;
                            word.push('$');
                            i += 1;
                            while i < chars.len() && depth > 0 {
                                match chars[i] {
                                    '\\' => {
                                        word.push(chars[i]);
                                        i += 1;
                                        if i < chars.len() {
                                            word.push(chars[i]);
                                            i += 1;
                                        }
                                    }
                                    '\'' | '"' | '`' => {
                                        let q = chars[i];
                                        let q_pos = i;
                                        word.push(q);
                                        i += 1;
                                        let mut closed = false;
                                        while i < chars.len() {
                                            let ch = chars[i];
                                            word.push(ch);
                                            i += 1;
                                            if ch == q {
                                                closed = true;
                                                break;
                                            }
                                            if q != '\'' && ch == '\\' && i < chars.len() {
                                                word.push(chars[i]);
                                                i += 1;
                                            }
                                        }
                                        if !closed {
                                            state.contexts.push(HeredocScanContext::Arith(depth));
                                            state.contexts.push(if q == '`' {
                                                HeredocScanContext::Backquote
                                            } else {
                                                quote_context(&chars, q_pos)
                                            });
                                            break 'word;
                                        }
                                    }
                                    '$' if chars.get(i + 1) == Some(&'(')
                                        && chars.get(i + 2) != Some(&'(') =>
                                    {
                                        // `$(` inside arith nests a live
                                        // command substitution — stack it
                                        // so its `<<` still declares.
                                        state.contexts.push(HeredocScanContext::Arith(depth));
                                        state.contexts.push(HeredocScanContext::Live);
                                        i += 2;
                                        break 'word;
                                    }
                                    '$' if chars.get(i + 1) == Some(&'{') => {
                                        state.contexts.push(HeredocScanContext::Arith(depth));
                                        state.contexts.push(HeredocScanContext::Brace);
                                        i += 2;
                                        break 'word;
                                    }
                                    '(' => {
                                        depth += 1;
                                        word.push(chars[i]);
                                        i += 1;
                                    }
                                    ')' => {
                                        depth -= 1;
                                        word.push(chars[i]);
                                        i += 1;
                                    }
                                    _ => {
                                        word.push(chars[i]);
                                        i += 1;
                                    }
                                }
                            }
                            if depth > 0 {
                                state.contexts.push(HeredocScanContext::Arith(depth));
                                break 'word;
                            }
                        }
                        '$' if chars.get(i + 1) == Some(&'{') => {
                            // `${` inside a word — one atomic word piece;
                            // a `<<` inside is expansion text
                            // (parse.y:3877 parse_matched_pair). Nested
                            // `${` and quoted/`` ` `` spans consume into
                            // the word; a nested `$(` is operator-live so
                            // it stacks under the brace context, and a
                            // span still open at end of line carries as
                            // a context.
                            word.push('$');
                            word.push('{');
                            i += 2;
                            let mut depth = 1i64;
                            while i < chars.len() && depth > 0 {
                                match chars[i] {
                                    '\\' => {
                                        word.push(chars[i]);
                                        i += 1;
                                        if i < chars.len() {
                                            word.push(chars[i]);
                                            i += 1;
                                        }
                                    }
                                    '$' if chars.get(i + 1) == Some(&'{') => {
                                        word.push('$');
                                        word.push('{');
                                        depth += 1;
                                        i += 2;
                                    }
                                    '$' if chars.get(i + 1) == Some(&'(')
                                        && chars.get(i + 2) != Some(&'(') =>
                                    {
                                        state.contexts.push(HeredocScanContext::Brace);
                                        state.contexts.push(HeredocScanContext::Live);
                                        i += 2;
                                        break 'word;
                                    }
                                    '}' => {
                                        depth -= 1;
                                        word.push(chars[i]);
                                        i += 1;
                                    }
                                    '\'' | '"' | '`' => {
                                        let q = chars[i];
                                        let q_pos = i;
                                        word.push(q);
                                        i += 1;
                                        let mut closed = false;
                                        while i < chars.len() {
                                            let ch = chars[i];
                                            word.push(ch);
                                            i += 1;
                                            if ch == q {
                                                closed = true;
                                                break;
                                            }
                                            if q != '\'' && ch == '\\' && i < chars.len() {
                                                word.push(chars[i]);
                                                i += 1;
                                            }
                                        }
                                        if !closed {
                                            state.contexts.push(HeredocScanContext::Brace);
                                            state.contexts.push(if q == '`' {
                                                HeredocScanContext::Backquote
                                            } else {
                                                quote_context(&chars, q_pos)
                                            });
                                            break 'word;
                                        }
                                    }
                                    _ => {
                                        word.push(chars[i]);
                                        i += 1;
                                    }
                                }
                            }
                            if depth > 0 {
                                state.contexts.push(HeredocScanContext::Brace);
                                break 'word;
                            }
                        }
                        '`' => {
                            // Backquote body: verbatim text for the inner
                            // reparse — a `<<` inside is that reparse's
                            // operator, never an outer declaration.
                            word.push('`');
                            i += 1;
                            let mut closed = false;
                            while i < chars.len() {
                                let ch = chars[i];
                                word.push(ch);
                                i += 1;
                                if ch == '`' {
                                    closed = true;
                                    break;
                                }
                                if ch == '\\' && i < chars.len() {
                                    word.push(chars[i]);
                                    i += 1;
                                }
                            }
                            if !closed {
                                state.contexts.push(HeredocScanContext::Backquote);
                                break 'word;
                            }
                        }
                        '\\' => {
                            i += 1;
                            if i < chars.len() {
                                word.push(chars[i]);
                                i += 1;
                            }
                        }
                        '\'' | '"' => {
                            let q = chars[i];
                            let q_pos = i;
                            i += 1;
                            while i < chars.len() && chars[i] != q {
                                if q == '"' && chars[i] == '\\' && i + 1 < chars.len() {
                                    i += 1;
                                }
                                word.push(chars[i]);
                                i += 1;
                            }
                            // Only the DELIMITER word (expect_delim still
                            // pending) carries the heredoc contract; an
                            // unclosed quote in any other word is the
                            // generic quote oracle's business (heredoc
                            // bodies are literal data).
                            if i >= chars.len() && expect_delim.is_some() {
                                unclosed_delimiter_quote = Some(q);
                            }
                            if i >= chars.len() {
                                // The quote keeps the WORD open across
                                // the line — carry its context so the
                                // continuation is not judged at token
                                // level (rubash#3962).
                                state.contexts.push(quote_context(&chars, q_pos));
                            }
                            i += 1;
                        }
                        _ => {
                            word.push(chars[i]);
                            i += 1;
                        }
                    }
                }
                // A following `((` is in command position only after these
                // keywords (GNU reserved_word_acceptable word set).
                at_command = i >= chars.len()
                    || matches!(
                        word.as_str(),
                        "if" | "then"
                            | "else"
                            | "elif"
                            | "while"
                            | "until"
                            | "do"
                            | "in"
                            | "case"
                            | "!"
                            | "time"
                            | "coproc"
                            | "function"
                    );
                if let Some(strip_tabs) = expect_delim.take() {
                    if !word.is_empty() && unclosed_delimiter_quote.is_none() {
                        declarations.push((word, strip_tabs));
                    }
                }
            }
        }
    }
    (declarations, unclosed_delimiter_quote)
}
