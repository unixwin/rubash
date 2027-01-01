//! Braced parameter expansion (`${...}`) and funsub (`${ ...; }`) skipping.

use super::*;

impl<'a> Lexer<'a> {
    pub(in crate::lexer) fn skip_braced(&mut self, outer_double_quote: bool) {
        let start = self.position.saturating_sub(2);
        // Bash 5.3 funsub: `${ command; }` / `${|command;}` bodies are
        // command lists parsed by the real parser (parse.y:4451 parse_comsub
        // -> yyparse with DOLBRACE): a `}` only ends the body when it is a
        // LONE WORD in command position — parse.y:3465-3468
        // special_case_tokens returns the `}' token only when
        // reserved_word_acceptable(last_read_token) holds (after `;', `&',
        // `|', a newline, or a closed command construct). A `}` inside a
        // word (`\"}\" in `${ echo \"}\"; }`, `a}b`, `x=}`) is word text, and
        // a `{` opens a brace group only in command position (parse.y:3460;
        // `${ echo {; }` runs `echo {`). Same term model as
        // continuation.rs's funsub delimiter.
        if self
            .input
            .get(start + 2..start + 3)
            .is_some_and(|ch| ch == "|" || ch.chars().next().is_some_and(|c| c.is_whitespace()))
        {
            let mut depth = 1usize;
            let mut single = false;
            let mut double = false;
            let mut escaped = false;
            // Command position: true at body start and after a command
            // terminator (`;` `&` `|` newline) or a closed `{ }` group /
            // `( )` subshell.
            let mut term = true;
            let mut paren_depth = 0usize;
            // Shell_getc token-boundary state for `#` comment recognition
            // (parse.y:3631-3645): true at the body start and after a
            // blank, newline, or operator (`;` `&` `|` `(` `)` `<` `>`);
            // false inside a word. `term` above answers a different
            // question (is `}` a group closer here) — after `echo hi `
            // it is false while a `#` still comments — so the comment arm
            // needs its own state, kept in lockstep with skip_funsub_body's
            // `at_word_start` (#3813) and skip_cmd_subst's token_boundary.
            // Without it an apostrophe inside a comment (`# don't`) opened
            // a phantom single-quote that swallowed the rest of the input
            // (rubash#3823 f1).
            let mut token_boundary = true;
            // parse.y:5899 reserved_word_acceptable is a TOKEN-level
            // predicate: `term` alone sees only the last character class,
            // so a body ending in a compound command spelled by reserved
            // words (`... fi`, `... done`, `... esac`, `... ]]`) or a bare
            // `)` needs the word itself classified — the same tracker
            // extract_funsub_body_tail, skip_funsub_body,
            // db_scan_funsub_body and the continuation.rs funsub
            // delimiters carry (rubash#4017).
            let mut word = crate::lexer::classification::FunsubWordTracker::default();
            while let Some(c) = self.advance() {
                if escaped {
                    escaped = false;
                    token_boundary = false;
                    continue;
                }
                if c == '\\' && !single {
                    escaped = true;
                    // An escape makes the word quoted — never a reserved
                    // word (parse.y:3170 CHECK_FOR_RESERVED_WORD's
                    // `quoted` gate).
                    word.poison(term);
                    if !double {
                        term = false;
                    }
                    token_boundary = false;
                    continue;
                }
                if single {
                    if c == '\'' {
                        single = false;
                    }
                    continue;
                }
                if double {
                    if c == '"' {
                        double = false;
                    }
                    continue;
                }
                // parse.y:3631 shell_getc: `#` at a token start discards to
                // EOL; a quote character inside the comment is inert. The
                // newline itself is left for the next iteration (the
                // `;`/`&`/`|`/`\n` arm), which restores command position.
                if c == '#' && token_boundary {
                    while self.peek().is_some_and(|ch| ch != '\n') {
                        self.advance();
                    }
                    token_boundary = true;
                    continue;
                }
                match c {
                    '$' => {
                        // parse.y:5494 read_token_word (shellexp branch):
                        // `$' followed by `{', `(' or `'' is consumed as ONE
                        // unit at ANY word position — there is no
                        // command-position gate on it, unlike the bare `{'
                        // group opener below. A nested `${ ... }' inside a
                        // funsub body therefore never opens a bare brace
                        // group and its matching `}' never terminates the
                        // body; only a word BEGINNING with `}' does
                        // (parse.y:5400-5416). Without this arm,
                        // `${ echo X${ echo nested; }Y; }' ended the outer
                        // body at the inner funsub's `}' (341bf41b
                        // follow-up; the same rule now lives in the three
                        // sibling funsub scanners).
                        match self.peek() {
                            Some('{') => {
                                self.advance();
                                self.skip_braced(false);
                            }
                            Some('(') => {
                                // Same verdict as skip_cmd_subst's `$((` arm
                                // (GNU parse.y:4464-4473 + parse_arith_cmd
                                // parse.y:4970-4996): a `$(( cmd ) || cmd)`
                                // body is a command substitution, so the
                                // braced-word scan must not hunt a `))` pair.
                                // The verdict is taken before consuming the
                                // first `(` so the gate sees the text at the
                                // `((` opener (rubash#2930; see
                                // skip_cmd_subst's arm).
                                if self.peek_after(1) == Some('(')
                                    && dollar_double_paren_is_arithmetic(
                                        &self.input[self.position..],
                                    )
                                {
                                    self.advance();
                                    self.advance();
                                    self.skip_arith_paren();
                                } else {
                                    self.advance();
                                    self.skip_cmd_subst();
                                }
                            }
                            Some('\'') => {
                                // $'...' is one quoted unit (shellexp ->
                                // parse_matched_pair): opaque to `;' / `}'.
                                self.advance();
                                while let Some(qc) = self.advance() {
                                    if qc == '\\' {
                                        self.advance();
                                    } else if qc == '\'' {
                                        break;
                                    }
                                }
                            }
                            _ => {}
                        }
                        // The unit continues the current word
                        // (`X${...}Y', `$(x)y'); a terminator only a
                        // following `;'/`&'/newline can set. A `$` unit is
                        // expansion material: the word is quoted for
                        // reserved-word purposes (parse.y:3170).
                        word.poison(term);
                        term = false;
                        token_boundary = false;
                    }
                    '\'' => {
                        single = true;
                        word.poison(term);
                        term = false;
                        token_boundary = false;
                    }
                    '"' => {
                        double = true;
                        word.poison(term);
                        term = false;
                        token_boundary = false;
                    }
                    '(' => {
                        word.finish_into(&mut term);
                        word.note_hard_token();
                        paren_depth += 1;
                        term = false;
                        token_boundary = true;
                    }
                    ')' if paren_depth > 0 => {
                        word.finish_into(&mut term);
                        word.note_hard_token();
                        paren_depth -= 1;
                        // A closed outermost `( ... )` is a complete command.
                        term = paren_depth == 0;
                        token_boundary = true;
                    }
                    // A bare `)` (no open subshell) is a metacharacter, not
                    // word text: `)` itself is in reserved_word_acceptable
                    // (parse.y:5919), so a `}` after it is recognized.
                    ')' => {
                        word.finish_into(&mut term);
                        word.note_hard_token();
                        term = true;
                        token_boundary = true;
                    }
                    // A lone `{` opens a brace group at command position,
                    // at the FUNCTION/COPROC-name fallback position, or
                    // under PST_ALLOWOPNBRC after `function` (parse.y:
                    // 3444-3451 `{'.tokstr is the single-char "{"' whole-token gate +
                    // parse.y:5940-5943); `{x`-glued text stays word
                    // characters.
                    '{' if !word.word_active()
                        && (term || word.brace_open_ctx())
                        && paren_depth == 0
                        && crate::lexer::classification::brace_token_boundary_next(self.peek()) =>
                    {
                        word.note_brace_open();
                        word.finish_into(&mut term);
                        depth += 1;
                        // A command follows the opening brace.
                        term = true;
                        token_boundary = true;
                    }
                    '}' if (term || word.name_ctx_fallback()) && paren_depth == 0 => {
                        // parse.y:5407-5416 read_token_word: a word BEGINNING
                        // with `}` in an acceptable position (reserved_word_
                        // acceptable — including the FUNCTION/COPROC-name
                        // fallback, parse.y:5940-5943) terminates the
                        // substitution even when more characters follow
                        // (`${| REPLY=x; }-tail`). term==false covers the
                        // mid-word case (`a}b`, `\"}`) — those `}` are word
                        // text.
                        if depth > 1 {
                            // A closed `{ }` group is a complete command:
                            // the funsub's own `}` may follow without
                            // another separator (`${ { echo x; } }`).
                            word.note_hard_token();
                            depth -= 1;
                            term = true;
                            token_boundary = true;
                            continue;
                        }
                        return;
                    }
                    // `<<<` is a herestring, not a heredoc: consume all
                    // three `<` as the operator (same as skip_cmd_subst);
                    // the word after it starts fresh.
                    '<' if self.peek() == Some('<') && self.peek_after(1) == Some('<') => {
                        word.finish_into(&mut term);
                        word.note_hard_token();
                        self.advance();
                        self.advance();
                        token_boundary = true;
                        term = false;
                    }
                    // Heredoc bodies are raw lines (make_cmd.c:512): a `}`
                    // or a quote character inside the body must not move
                    // this scan (rubash#3823 h2/h3). The helper consumes
                    // the header, the body lines through the delimiter,
                    // and (for an exact delimiter line) its newline, so
                    // the next character begins a fresh token — and, at
                    // funsub level, a `}` there is the body's closer.
                    // `term` stays false inside a subshell (an inner
                    // group's `}` must not read as this funsub's closer),
                    // mirroring skip_funsub_body (#3813).
                    '<' if self.peek() == Some('<') => {
                        word.finish_into(&mut term);
                        word.note_hard_token();
                        let _header_closes = self.skip_heredoc_in_command_substitution();
                        token_boundary = true;
                        if paren_depth == 0 {
                            term = true;
                        }
                        continue;
                    }
                    // A redirection operator ends the previous word: the
                    // target word starts here, so a `#` there comments
                    // (parse.y:3631; `echo >#f` is a comment in GNU,
                    // #2033). `term` is untouched — a `}` right after `>`
                    // is the redirect's target word, not this body's
                    // closer.
                    '<' | '>' => {
                        word.finish_into(&mut term);
                        word.note_hard_token();
                        term = false;
                        token_boundary = true;
                    }
                    // A separator is a token boundary at any depth (`#`
                    // after `;` comments even inside `( ... )`), but it
                    // restores command position only at funsub level —
                    // `term` stays false inside a subshell (an inner
                    // group's `}` must not read as this funsub's closer),
                    // mirroring skip_funsub_body (#3813). The pending word
                    // is flushed first so its verdict cannot clobber the
                    // command position the separator restores.
                    ';' | '&' | '|' | '\n' if paren_depth == 0 => {
                        word.finish();
                        word.note_hard_token();
                        term = true;
                        token_boundary = true;
                    }
                    ';' | '&' | '|' | '\n' => {
                        word.finish();
                        word.note_hard_token();
                        term = false;
                        token_boundary = true;
                    }
                    ' ' | '\t' | '\r' => {
                        // Whitespace is not a token: the verdict a pending
                        // word earned (`fi` → FI, `x` → WORD) is what a
                        // following `}` sees (parse.y:5899 `term`
                        // semantics).
                        word.finish_into(&mut term);
                        token_boundary = true;
                    }
                    _ => {
                        word.push(c, term);
                        term = false;
                        token_boundary = false;
                    }
                }
            }
            return;
        }
        let context = BraceContext {
            outer_double_quote,
            // parse.y::parse_matched_pair keeps POSIX mode separate from the
            // surrounding quote state. The line tokenizer tracks runtime
            // `set -o posix` switches, mirroring GNU's lazy per-command parse.
            posix: self.posix,
            replacement_context: false,
            initial_state: DolbraceState::Param,
        };
        if let Some(scan) = scan_braced_parameter(&self.input[start..], context) {
            self.position = start + scan.end;
            return;
        }

        let mut depth = 1usize;
        let mut single = false;
        let mut double = false;
        let mut escaped = false;
        while let Some(c) = self.advance() {
            if escaped {
                escaped = false;
                continue;
            }

            if c == '\\' {
                escaped = true;
                continue;
            }

            match c {
                '\'' if !double => single = !single,
                '"' if !single => double = !double,
                '$' if !single && self.peek() == Some('{') => {
                    self.advance();
                    depth += 1;
                }
                '$' if !single && self.peek() == Some('(') => {
                    // Same verdict as skip_cmd_subst's `$((` arm (GNU
                    // parse.y:4464-4473 + parse_arith_cmd parse.y:4970-4996):
                    // non-arithmetic `$(( cmd ) || cmd)` must close at the
                    // balanced group, not swallow for a `))` pair.
                    // The verdict is taken before consuming the first `(`
                    // so the gate sees the text at the `((` opener
                    // (rubash#2930; see skip_cmd_subst's arm).
                    if self.peek_after(1) == Some('(')
                        && dollar_double_paren_is_arithmetic(&self.input[self.position..])
                    {
                        self.advance();
                        self.advance();
                        self.skip_arith_paren();
                    } else {
                        self.advance();
                        self.skip_cmd_subst();
                    }
                }
                '$' if !single && self.peek() == Some('[') => {
                    self.advance();
                    self.skip_arith_bracket();
                }
                '}' if !single && !double => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
    }
}
