use super::{consume_nested_dollar_unit, push_funsub_heredoc};

/// The body scan of `extract_funsub_body` with the introducer already
/// consumed: the iterator sits at the first body character (the blank after
/// `${' or the first byte after `${|'). Consumes through the terminating
/// `}' (exclusive) and returns the verbatim body text, or None when the
/// input ended unterminated.
pub(in crate::executor::command_substitution) fn extract_funsub_body_tail(
    chars: &mut std::iter::Peekable<impl Iterator<Item = char>>,
) -> Option<String> {
    let mut body = String::new();
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut brace_depth = 0usize;
    let mut paren_depth = 0usize;
    // Command position: true at body start and after a command terminator
    // (`;` `&` `|` newline) or a closed `{ }` group / `( )` subshell — the
    // same term model continuation.rs's funsub delimiter carries.
    let mut term = true;
    // Shell_getc token-boundary state for `#` comment recognition
    // (parse.y:3631-3645): true at the body start and after a blank,
    // newline, or operator (`;` `&` `|` `(` `)` `<` `>`); false inside
    // a word. `term` above answers a different question (is `}` a group
    // closer here) — after `echo hi ` it is false while a `#` still
    // comments — so the comment arm needs its own state (same split as
    // skip_funsub_body's `at_word_start`, #3813). Without it an
    // apostrophe inside a comment (`# don't`) opened a phantom
    // single-quote that swallowed the rest of the input (rubash#3823 f1).
    let mut at_word_start = true;
    // parse.y:5899 reserved_word_acceptable is a TOKEN-level predicate:
    // `term` alone sees only the last character class, so a body ending
    // in a compound command spelled by reserved words (`... fi`,
    // `... done`, `... esac`, `... ]]`) or a bare `)` needs the word
    // itself classified — the same tracker the other funsub extent
    // scanners carry (continuation.rs, alias_stream.rs, skip.rs,
    // embedded_mutations.rs).
    let mut word = crate::lexer::classification::FunsubWordTracker::default();
    while let Some(ch) = chars.next() {
        if escaped {
            body.push(ch);
            escaped = false;
            at_word_start = false;
            continue;
        }
        if ch == '\\' && !single {
            body.push(ch);
            escaped = true;
            // An escape makes the word quoted — never a reserved word
            // (parse.y:3170 CHECK_FOR_RESERVED_WORD's `quoted` gate).
            word.poison(term);
            if !double {
                term = false;
            }
            at_word_start = false;
            continue;
        }
        if single {
            if ch == '\'' {
                single = false;
            }
            body.push(ch);
            continue;
        }
        if double {
            if ch == '"' {
                double = false;
            }
            body.push(ch);
            continue;
        }
        // parse.y:3631 shell_getc: `#` at a token start discards to EOL;
        // a quote character inside the comment is inert. The comment is
        // pushed verbatim into the body (the re-parse below is the real
        // parser, which recognizes it); only the extent scan must not
        // quote-track through it. The newline itself is left for the next
        // iteration (the `;`/`&`/`|`/`\n` arm), which restores command
        // position.
        if ch == '#' && at_word_start {
            body.push(ch);
            while chars.peek().is_some_and(|&next| next != '\n') {
                if let Some(c) = chars.next() {
                    body.push(c);
                }
            }
            continue;
        }
        let mut word_text = false;
        match ch {
            '$' => {
                // parse.y:5494 read_token_word (shellexp branch): a `$'
                // unit is one word element at any position — see
                // consume_nested_dollar_unit. Without this arm
                // `${ echo X${ echo nested; }Y; }' ended the outer body at
                // the inner funsub's `}' (341bf41b follow-up).
                body.push(ch);
                // A `$` unit is expansion material: the word is quoted
                // for reserved-word purposes (parse.y:3170).
                word.poison(term);
                consume_nested_dollar_unit(chars, &mut body);
                term = false;
                at_word_start = false;
                continue;
            }
            '\'' => {
                single = true;
                word.poison(term);
                term = false;
                at_word_start = false;
            }
            '"' => {
                double = true;
                word.poison(term);
                term = false;
                at_word_start = false;
            }
            '(' => {
                word.finish_into(&mut term);
                word.note_hard_token();
                paren_depth += 1;
                term = false;
                at_word_start = true;
            }
            ')' if paren_depth > 0 => {
                word.finish_into(&mut term);
                word.note_hard_token();
                paren_depth -= 1;
                // A closed outermost `( )` is a complete command.
                term = paren_depth == 0;
                at_word_start = true;
            }
            // A bare `)` (no open subshell) is a metacharacter, not word
            // text: `)` itself is in reserved_word_acceptable
            // (parse.y:5919), so a `}` after it is recognized.
            ')' => {
                word.finish_into(&mut term);
                word.note_hard_token();
                term = true;
                at_word_start = true;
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
                    chars.peek().copied(),
                ) =>
            {
                word.note_brace_open();
                brace_depth += 1;
                // A command follows the opening brace.
                term = true;
            }
            '}' if (term || word.name_ctx_fallback()) && paren_depth == 0 => {
                // parse.y:5407-5416 read_token_word: a word BEGINNING with
                // `}` in an acceptable position (reserved_word_acceptable —
                // including the FUNCTION/COPROC-name fallback,
                // parse.y:5940-5943) terminates the substitution even when
                // more characters follow (`${| REPLY=x; }-tail`); the
                // fallback arm covers `${ coproc c }`/`${ function f }`.
                // term==false covers the mid-word case (`a}b`, `\"}`) —
                // those `}` are word text.
                if brace_depth > 0 {
                    // A closed `{ }` group is a complete command: the
                    // funsub's own `}` may follow without another
                    // separator (`${ { echo x; } }`).
                    word.note_hard_token();
                    brace_depth -= 1;
                    term = true;
                    at_word_start = true;
                } else {
                    return Some(body);
                }
            }
            // Heredoc bodies are raw lines (make_cmd.c:512): a `}` or a
            // quote character inside the body must not move this scan
            // (rubash#3823 h2/h3). A second `<` starts the heredoc (the
            // helper copies the header and body lines verbatim); a third
            // `<` makes `<<<`, a herestring with no body to skip, and
            // stays for the next iteration's plain `<` arm.
            '<' if chars.peek() == Some(&'<') => {
                word.finish_into(&mut term);
                word.note_hard_token();
                body.push(ch);
                if let Some(second) = chars.next() {
                    body.push(second);
                }
                if chars.peek() == Some(&'<') {
                    // `<<<` herestring: mid-operator, not a token start.
                    at_word_start = false;
                    term = false;
                    continue;
                }
                push_funsub_heredoc(chars, &mut body);
                // A heredoc terminator ends on its own line, so the next
                // character begins a fresh token — and, at funsub level,
                // a `}` there is the body's closer. `term` stays false
                // inside a subshell (an inner group's `}` must not read
                // as this funsub's closer), mirroring skip_funsub_body
                // (#3813).
                at_word_start = true;
                if paren_depth == 0 {
                    term = true;
                }
                continue;
            }
            // A redirection operator ends the previous word: the target
            // word starts here, so a `#` there comments (parse.y:3631;
            // `echo >#f` is a comment in GNU, #2033). `term` is
            // untouched — a `}` right after `>` is the redirect's target
            // word, not this body's closer.
            '<' | '>' => {
                word.finish_into(&mut term);
                word.note_hard_token();
                term = false;
                at_word_start = true;
            }
            ';' | '&' | '|' | '\n' => {
                word.finish_into(&mut term);
                word.note_hard_token();
                // `term` stays false inside a subshell (an inner group's
                // `}` must not read as this funsub's closer), but the
                // token boundary is real at any depth: `#` after `;`
                // comments even inside `( ... )`.
                if paren_depth == 0 {
                    term = true;
                }
                at_word_start = true;
            }
            ' ' | '\t' | '\r' => {
                // Whitespace is not a token: the verdict a pending
                // word earned (`fi` → FI, `x` → WORD) is what a
                // following `}` sees (parse.y:5899 `term` semantics).
                word.finish_into(&mut term);
                at_word_start = true;
            }
            // A backquote span is one word element (parse.y:5494's
            // backquote branch → parse_matched_pair P_COMMAND): consume
            // it whole so `;`/`}`/quotes inside cannot move this scan.
            '`' => {
                word.poison(term);
                term = false;
                at_word_start = false;
                body.push(ch);
                while let Some(inner) = chars.next() {
                    body.push(inner);
                    match inner {
                        '\\' => {
                            if let Some(escaped_inner) = chars.next() {
                                body.push(escaped_inner);
                            }
                        }
                        '`' => break,
                        _ => {}
                    }
                }
                continue;
            }
            _ => {
                word.push(ch, term);
                word_text = true;
            }
        }
        if word_text {
            term = false;
            at_word_start = false;
        }
        body.push(ch);
    }
    None
}

/// parse.y:4475-4516 (parse_comsub / xparse_dolparen SX_FUNSUB,
/// parse.y:4713-4743) + parse.y:5407-5416 read_token_word's
/// PST_FUNSUBST `}` special case + parse.y:5899-5947
/// reserved_word_acceptable: the funsub body's closing `}` is recognized
/// iff the token before it is command-position-acceptable — a command
/// terminator (`;`, `&`, `|`, newline), a closed compound command (`)`
/// `}` `]]` `))`), or one of the reserved words themselves. A body that
/// merely ends in word text (`${ echo x }`) leaves last_read_token a
/// WORD, so GNU reads on to EOF ("unexpected EOF"); rubash's executor
/// cannot raise that read-time error, so such bodies fall back to the
/// existing parameter diagnostics instead of silently substituting.
///
/// The verdict is the same scan that extracts the body: append the
/// synthetic closing `}` and ask whether extract_funsub_body_tail would
/// have stopped on it — one mechanism for `;`/newline tails, compound
/// tails, and the empty/whitespace bodies of #3972 alike.
pub(in crate::executor) fn funsub_body_is_terminated(body: &str) -> bool {
    let mut chars = body.chars().chain(std::iter::once('}')).peekable();
    extract_funsub_body_tail(&mut chars).is_some()
}
