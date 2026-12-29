use super::{
    db_scan_bracket_hunt, db_scan_comsub_body, db_scan_dolbrace_body, db_scan_quote_unit,
    db_skip_dparen_span, DbScan,
};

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
