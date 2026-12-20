use super::{db_scan_bracket_hunt, db_scan_dolbrace_body, db_scan_quote_unit, DbScan};

/// A `${ command; }` funsub body scan (parse.y:5506 FUNSUB_CHAR ->
/// parse_comsub PST_FUNSUBST): the body is command text, so `#`
/// comments at token boundaries and heredoc bodies are opaque
/// (parse.y:3631 shell_getc, make_cmd.c:512) and the body closes at a
/// `}` that is a lone word in command position (parse.y:5400-5416),
/// not the first unquoted `}`. The term/paren model mirrors
/// alias_stream::skip_funsub_body and extract_funsub_body_tail. Same
/// DbScan contract as db_scan_comsub_body: a `$[` hunt opened inside
/// owns the EOF.
pub(super) fn db_scan_funsub_body(
    chars: &[char],
    mut i: usize,
    mut line: usize,
    root_line: usize,
) -> (DbScan, usize, usize) {
    let mut depth = 1usize;
    let mut paren_depth = 0usize;
    // Command position: true at body start and after a command
    // terminator (`;` `&` `|` newline) or a closed `{ }` group /
    // `( )` subshell — only at funsub level, never inside `( ... )`.
    let mut term = true;
    // shell_getc token boundary for `#` comment recognition
    // (parse.y:3631-3645): false inside a word, true after blanks,
    // separators and operators at any depth.
    let mut at_word_start = true;
    // parse.y:5899 reserved_word_acceptable is a TOKEN-level predicate:
    // `term` alone sees only the last character class, so a body ending
    // in a compound command spelled by reserved words (`... fi`,
    // `... done`, `... esac`, `... ]]`) or a bare `)` needs the word
    // itself classified — the same tracker extract_funsub_body_tail,
    // skip_funsub_body and the continuation.rs funsub delimiters carry
    // (rubash#4017).
    let mut word = crate::lexer::classification::FunsubWordTracker::default();
    let mut escaped = false;
    while i < chars.len() {
        let ch = chars[i];
        if escaped {
            escaped = false;
            at_word_start = false;
            i += 1;
            continue;
        }
        if ch == '\\' {
            // An escape makes the word quoted — never a reserved word
            // (parse.y:3170 CHECK_FOR_RESERVED_WORD's `quoted` gate).
            word.poison(term);
            escaped = true;
            at_word_start = false;
            i += 1;
            continue;
        }
        if ch == '\n' {
            line += 1;
            word.finish_into(&mut term);
            word.note_hard_token();
            if paren_depth == 0 {
                term = true;
            }
            at_word_start = true;
            i += 1;
            continue;
        }
        // parse.y:3631 shell_getc: `#` at a token start discards to EOL;
        // a quote character inside the comment is inert. The newline is
        // left for the next iteration, which restores command position.
        if ch == '#' && at_word_start {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        // Heredoc bodies are raw lines (make_cmd.c:512): a `}` or a
        // quote character inside the body must not move this scan.
        // `<<<` is a herestring — no body to skip.
        if ch == '<' && chars.get(i + 1) == Some(&'<') && chars.get(i + 2) != Some(&'<') {
            word.finish_into(&mut term);
            word.note_hard_token();
            let (next, _closure) =
                crate::lexer::heredoc_scan::skip_heredoc_in_chars_with_closure(chars, i);
            if next > i {
                line += chars[i..next].iter().filter(|c| **c == '\n').count();
                i = next;
                at_word_start = true;
                if paren_depth == 0 {
                    term = true;
                }
                continue;
            }
        }
        if ch == '<' && chars.get(i + 1) == Some(&'<') && chars.get(i + 2) == Some(&'<') {
            word.finish_into(&mut term);
            word.note_hard_token();
            i += 3;
            at_word_start = true;
            term = false;
            continue;
        }
        match ch {
            '\'' | '"' | '`' => {
                word.poison(term);
                let quote = ch;
                let (event, next, next_line) = db_scan_quote_unit(chars, i, line, quote, false);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(mut report) => {
                        report.construct_line = root_line;
                        return (DbScan::Report(report), i, line);
                    }
                }
                term = false;
                at_word_start = false;
            }
            '$' if chars.get(i + 1) == Some(&'$') => {
                i += 2;
                continue;
            }
            '$' if chars.get(i + 1) == Some(&'\'') => {
                word.poison(term);
                let (event, next, next_line) = db_scan_quote_unit(chars, i + 1, line, '\'', true);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
                term = false;
                at_word_start = false;
            }
            '$' if chars.get(i + 1) == Some(&'[') => {
                word.poison(term);
                let (event, next, next_line) =
                    db_scan_bracket_hunt(chars, i + 2, line, line, root_line);
                return match event {
                    DbScan::Closed => (DbScan::Closed, next, next_line),
                    DbScan::Defer => (DbScan::Defer, i, line),
                    DbScan::Report(report) => (DbScan::Report(report), i, line),
                };
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                word.poison(term);
                if chars.get(i + 2) == Some(&'(') {
                    // `$((` arithmetic command: its own scan owns any EOF
                    // (`)' — a1); skip opaquely when it balances.
                    match db_skip_dparen_span(chars, i + 2, line) {
                        Some((next, next_line)) => {
                            i = next;
                            line = next_line;
                            term = false;
                            at_word_start = false;
                            continue;
                        }
                        None => return (DbScan::Defer, i, line),
                    }
                }
                let (event, next, next_line) = db_scan_comsub_body(chars, i + 2, line, root_line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
                term = false;
                at_word_start = false;
            }
            '$' if chars.get(i + 1) == Some(&'{') => {
                word.poison(term);
                let (event, next, next_line) = db_scan_dolbrace_body(chars, i + 2, line, root_line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
                term = false;
                at_word_start = false;
            }
            '(' => {
                word.finish_into(&mut term);
                word.note_hard_token();
                paren_depth += 1;
                term = false;
                at_word_start = true;
                i += 1;
            }
            ')' if paren_depth > 0 => {
                word.finish_into(&mut term);
                word.note_hard_token();
                paren_depth -= 1;
                term = paren_depth == 0;
                at_word_start = true;
                i += 1;
            }
            // A bare `)` (no open subshell) is a metacharacter, not word
            // text: `)` itself is in reserved_word_acceptable
            // (parse.y:5919), so a `}` after it is recognized.
            ')' => {
                word.finish_into(&mut term);
                word.note_hard_token();
                term = true;
                at_word_start = true;
                i += 1;
            }
            // A lone `{` opens a brace group at command position, at the
            // FUNCTION/COPROC-name fallback position, or under
            // PST_ALLOWOPNBRC after `function` (parse.y:3444-3451
            // `{'.tokstr is the single-char "{"' whole-token gate + parse.y:5940-5943);
            // `{x`-glued text stays word characters.
            '{' if !word.word_active()
                && (term || word.brace_open_ctx())
                && paren_depth == 0
                && crate::lexer::classification::brace_token_boundary_next(
                    chars.get(i + 1).copied(),
                ) =>
            {
                word.note_brace_open();
                word.finish_into(&mut term);
                depth += 1;
                term = true;
                at_word_start = true;
                i += 1;
            }
            '}' if (term || word.name_ctx_fallback()) && paren_depth == 0 => {
                // parse.y:5407-5416: a word beginning with `}` in an
                // acceptable position (reserved_word_acceptable —
                // including the FUNCTION/COPROC-name fallback,
                // parse.y:5940-5943) terminates the substitution;
                // term==false covers mid-word `}` (`a}b`, `\"}`) as word
                // text.
                if depth > 1 {
                    word.note_hard_token();
                    depth -= 1;
                    term = true;
                    at_word_start = true;
                    i += 1;
                    continue;
                }
                return (DbScan::Closed, i + 1, line);
            }
            ';' | '&' | '|' => {
                word.finish_into(&mut term);
                word.note_hard_token();
                // A separator is a token boundary at any depth, but it
                // restores command position only at funsub level.
                if paren_depth == 0 {
                    term = true;
                }
                at_word_start = true;
                i += 1;
            }
            ' ' | '\t' | '\r' => {
                // Whitespace is not a token: the verdict a pending
                // word earned (`fi` → FI, `x` → WORD) is what a
                // following `}` sees (parse.y:5899 `term` semantics).
                word.finish_into(&mut term);
                at_word_start = true;
                i += 1;
            }
            '<' | '>' => {
                word.finish_into(&mut term);
                word.note_hard_token();
                at_word_start = true;
                term = false;
                i += 1;
            }
            _ => {
                word.push(ch, term);
                term = false;
                at_word_start = false;
                i += 1;
            }
        }
    }
    (DbScan::Defer, i, line)
}

/// A `$( ` command-substitution body scan. The body is a command context
/// (heredocs, comments), but for the `$[`-family verdict the only states that
/// matter are: a `$[` hunt opened inside (it owns the EOF — t4 probe:
/// `echo $(echo $[1+2` -> `]'` at the `$[` line) or the body ran off the
/// input with no hunt (the comsub family's `)'` report owns it — Defer).
pub(super) fn db_scan_comsub_body(
    chars: &[char],
    mut i: usize,
    mut line: usize,
    root_line: usize,
) -> (DbScan, usize, usize) {
    let mut depth = 1usize;
    let mut escaped = false;
    let mut comment_start = true;
    while i < chars.len() {
        let ch = chars[i];
        if escaped {
            escaped = false;
            comment_start = false;
            i += 1;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if ch == '\n' {
            line += 1;
            comment_start = true;
            i += 1;
            continue;
        }
        if ch == '#' && comment_start {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        comment_start = ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
        // Top-level heredoc inside the body: the body is raw text.
        if ch == '<' && chars.get(i + 1) == Some(&'<') && chars.get(i + 2) != Some(&'<') {
            let (next, _closure) =
                crate::lexer::heredoc_scan::skip_heredoc_in_chars_with_closure(chars, i);
            if next > i {
                line += chars[i..next].iter().filter(|c| **c == '\n').count();
                i = next;
                comment_start = true;
                continue;
            }
        }
        if ch == '<' && chars.get(i + 1) == Some(&'<') && chars.get(i + 2) == Some(&'<') {
            i += 3;
            comment_start = false;
            continue;
        }
        match ch {
            '\'' | '"' | '`' => {
                let quote = ch;
                let (event, next, next_line) = db_scan_quote_unit(chars, i, line, quote, false);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(mut report) => {
                        report.construct_line = root_line;
                        return (DbScan::Report(report), i, line);
                    }
                }
            }
            '$' if chars.get(i + 1) == Some(&'[') => {
                let (event, next, next_line) =
                    db_scan_bracket_hunt(chars, i + 2, line, line, root_line);
                return match event {
                    DbScan::Closed => (DbScan::Closed, next, next_line),
                    DbScan::Defer => (DbScan::Defer, i, line),
                    DbScan::Report(report) => (DbScan::Report(report), i, line),
                };
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                if chars.get(i + 2) == Some(&'(') {
                    // `$((` arithmetic command: its own scan owns any EOF
                    // (`)' — a1); skip opaquely when it balances.
                    match db_skip_dparen_span(chars, i + 2, line) {
                        Some((next, next_line)) => {
                            i = next;
                            line = next_line;
                            continue;
                        }
                        None => return (DbScan::Defer, i, line),
                    }
                }
                let (event, next, next_line) = db_scan_comsub_body(chars, i + 2, line, root_line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
            }
            '$' if chars.get(i + 1) == Some(&'{') => {
                let (event, next, next_line) = db_scan_dolbrace_body(chars, i + 2, line, root_line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
            }
            '$' if chars.get(i + 1) == Some(&'$') => {
                i += 2;
                continue;
            }
            '$' if chars.get(i + 1) == Some(&'\'') => {
                let (event, next, next_line) = db_scan_quote_unit(chars, i + 1, line, '\'', true);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
            }
            '(' => {
                depth += 1;
                i += 1;
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return (DbScan::Closed, i + 1, line);
                }
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
    (DbScan::Defer, i, line)
}

/// A double-quoted span: the whole span is consumed by read_token_word's
/// shellquote arm (parse.y:5419-5437). A `$[` hunt opened INSIDE the span
/// runs the same parse_matched_pair grouping scan as an unquoted hunt —
/// the span's closing quote does NOT bound it; inside the hunt a quote
/// character recurses as a unit (parse.y:4040-4051), so the hunt is
/// delegated to `db_scan_bracket_hunt` verbatim (rubash#2227). Verdicts:
/// `echo "$[1+2"` -> `"'` (the span's closing quote OPENS a quote unit
/// inside the hunt and that unit's EOF names the quote at the UNIT's
/// line — the w1-w4/q12 probes sit on one line, where the unit's line
/// and the span's line coincide); `echo "a $[1+<newline>2"` -> `"'` at
/// line 2, the unit's line, not the span's (#2227 face 2, GNU 5.3.20);
/// `echo "$[1+2" "` -> `]'` (the trailing quote CLOSES the unit the
/// first one opened and the hunt then dies at EOF — the verdict the q6
/// detour through `db_tail_has_unclosed_quote` used to defer to the
/// generic close-char family now comes straight from the hunt). An
/// unclosed backtick inside the span still reports itself via Defer
/// (q13/a7: parse.y:4157 open=='"' arm — the generic quote family owns
/// that verdict, exactly as before). A `'` inside a dquote is DATA
/// (bash dquote rules) — no quote recursion at the span level. If the
/// span itself never closes, the quote family owns the verdict: Defer.
pub(super) fn db_scan_dquote_span(
    chars: &[char],
    open: usize,
    mut line: usize,
) -> (DbScan, usize, usize) {
    let span_line = line;
    let mut i = open + 1;
    let mut escaped = false;
    while i < chars.len() {
        let ch = chars[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if ch == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if ch == '`' {
            // parse.y:4157: backticks inside a dquote span recurse as units;
            // EOF names the backtick (q13) — yielded to the quote family.
            let (event, next, next_line) = db_scan_quote_unit(chars, i, line, '`', false);
            match event {
                DbScan::Closed => {
                    i = next;
                    line = next_line;
                    continue;
                }
                _ => return (DbScan::Defer, i, line),
            }
        }
        // The span's closing quote ends the span when no hunt is open.
        if ch == '"' {
            return (DbScan::Closed, i + 1, line);
        }
        if ch == '$' && chars.get(i + 1) == Some(&'[') {
            // The hunt's root is the span: GNU's failed parse starts at
            // the quoted word, so the prefix cut uses the span's line
            // even when the EOF verdict names a unit inside the hunt.
            let (event, next, next_line) =
                db_scan_bracket_hunt(chars, i + 2, line, line, span_line);
            match event {
                DbScan::Closed => {
                    i = next;
                    line = next_line;
                    continue;
                }
                DbScan::Report(report) => return (DbScan::Report(report), i, line),
                _ => return (DbScan::Defer, i, line),
            }
        }
        i += 1;
    }
    // EOF: the span itself is unclosed — the quote family owns the verdict
    // (its `"'` report matches GNU for `echo "$[1+2`).
    (DbScan::Defer, i, line)
}

/// Opaque `$(( ... ))` arithmetic-command span: quotes and backticks are
/// units, parens count, `$`-constructs are plain data (their EOF belongs to
/// the dparen family — a1/a3: `echo $(( $[1` names `)'). Returns the index
/// just past the closing `))` or None when the span never closes.
fn db_skip_dparen_span(chars: &[char], open: usize, mut line: usize) -> Option<(usize, usize)> {
    // `open` sits at the FIRST `(` of `((`; consume both.
    let mut i = open + 2;
    let mut depth = 2usize;
    let mut escaped = false;
    while i < chars.len() {
        let ch = chars[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if ch == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        match ch {
            '\'' | '"' | '`' => {
                let (event, next, next_line) = db_scan_quote_unit(chars, i, line, ch, false);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    _ => return None,
                }
            }
            '(' => {
                depth += 1;
                i += 1;
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((i + 1, line));
                }
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
    None
}
