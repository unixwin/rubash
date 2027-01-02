use super::comsub_scan::{
    command_substitution_contains_heredoc, command_substitution_function_call_is_trivial,
    command_substitution_needs_ast_execution, command_substitution_status,
    command_substitution_uses_specialized_path, command_substitution_words_contain_here_string,
    is_specialized_command_substitution_word,
};
use super::*;
#[allow(unused_imports)]
use crate::executor::markers::{ASSIGN_DATA_DQUOTE, CTLESC, DATA_DOLLAR, STORAGE_WORD_PREFIX};
#[allow(unused_imports)]
use crate::executor::parameter_core::word_contains_current_shell_command_substitution;

impl Executor {
    pub(super) fn expand_with_parameter_env<T>(
        &mut self,
        saved_parameter_state: Option<&(crate::shell::var_table::VarTable, Vec<(i64, i32)>)>,
        expand: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let Some((saved_parameter_env, saved_parameter_pipestatus)) = saved_parameter_state else {
            return expand(self);
        };

        let current_env =
            std::mem::replace(&mut self.shell_state.env_vars, saved_parameter_env.clone());
        let current_pipestatus = std::mem::replace(
            &mut self.shell_state.pipestatus,
            saved_parameter_pipestatus.clone(),
        );
        let expanded = expand(self);
        self.shell_state.env_vars = current_env;
        self.shell_state.pipestatus = current_pipestatus;
        expanded
    }

    pub(in crate::executor) fn expand_current_shell_braced_substitution(
        &mut self,
        chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    ) -> Option<String> {
        let pipe_output = chars.peek().copied() == Some('|');
        if pipe_output {
            chars.next();
        } else if !chars.peek().is_some_and(|ch| ch.is_whitespace()) {
            return None;
        }

        // GNU parse.y:4451 parse_comsub parses the funsub body with the
        // real parser (yyparse, DOLBRACE), so the closing `}` must be a
        // LONE WORD in command position (parse.y:3465-3468
        // special_case_tokens + reserved_word_acceptable): after `;`, `&`,
        // `|`, a newline, or a closed `{ }`/`( )` command construct, and
        // with a word-breaking char or end of input following. A `}` inside
        // a word (`\"}` in `${ echo \"}\"; }`, `a}b`, `x=}`) is word text,
        // and a `{` opens a brace group only in command position. Same
        // term model as continuation.rs's funsub delimiter and
        // extract_funsub_body.
        let mut depth = 1usize;
        let mut source = String::new();
        let mut single = false;
        let mut double = false;
        let mut escaped = false;
        let mut closed = false;
        let mut term = true;
        let mut paren_depth = 0usize;
        // Shell_getc token-boundary state for `#` comment recognition
        // (parse.y:3631-3645): true at the body start and after a blank,
        // newline, or operator (`;` `&` `|` `(` `)` `<` `>`); false inside
        // a word. `term` above answers a different question (is `}` a
        // group closer here) — after `echo hi ` it is false while a `#`
        // still comments — so the comment arm needs its own state, the
        // same split as extract_funsub_body_tail's `at_word_start`
        // (command_substitution.rs, rubash#3823). Without it an apostrophe
        // inside a comment (`# don't`) opened a phantom single-quote that
        // swallowed the closing `}`.
        let mut at_word_start = true;
        // parse.y:5899 reserved_word_acceptable is a TOKEN-level predicate:
        // `term` alone sees only the last character class, so a body ending
        // in a compound command spelled by reserved words (`... fi`,
        // `... done`, `... esac`, `... ]]`) or a bare `)` needs the word
        // itself classified — the same tracker extract_funsub_body_tail
        // and the other funsub extent scanners carry (rubash#4017).
        let mut word = crate::lexer::classification::FunsubWordTracker::default();
        // `while let` (not `for ... in chars.by_ref()`): the lone-`}` check
        // needs chars.peek() while the loop owns the iterator.
        while let Some(source_ch) = chars.next() {
            if escaped {
                source.push(source_ch);
                escaped = false;
                at_word_start = false;
                continue;
            }
            if source_ch == '\\' && !single {
                source.push(source_ch);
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
                if source_ch == '\'' {
                    single = false;
                }
                source.push(source_ch);
                continue;
            }
            if double {
                if source_ch == '"' {
                    double = false;
                }
                source.push(source_ch);
                continue;
            }
            // parse.y:3631 shell_getc: `#` at a token start discards to
            // EOL; a quote character inside the comment is inert. The
            // comment is pushed verbatim into the body (the re-parse in
            // expand_current_shell_command_substitution is the real
            // parser, which recognizes it); only the extent scan must not
            // quote-track through it. The newline itself is left for the
            // next iteration's separator arm, which restores command
            // position.
            if source_ch == '#' && at_word_start {
                source.push(source_ch);
                while chars.peek().is_some_and(|&next| next != '\n') {
                    if let Some(c) = chars.next() {
                        source.push(c);
                    }
                }
                continue;
            }
            let mut word_text = false;
            match source_ch {
                '$' => {
                    // parse.y:5494 read_token_word (shellexp branch): a `$'
                    // unit is one word element at any position — see
                    // consume_nested_dollar_unit. Without this arm
                    // `${ echo X${ echo nested; }Y; }' ended the outer body
                    // at the inner funsub's `}' (341bf41b follow-up).
                    // A `$` unit is expansion material: the word is quoted
                    // for reserved-word purposes (parse.y:3170).
                    source.push(source_ch);
                    word.poison(term);
                    super::command_substitution::consume_nested_dollar_unit(chars, &mut source);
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
                    // A closed outermost `( ... )` is a complete command.
                    term = paren_depth == 0;
                    at_word_start = true;
                }
                // A bare `)` (no open subshell) is a metacharacter, not
                // word text: `)` itself is in reserved_word_acceptable
                // (parse.y:5919), so a `}` after it is recognized.
                ')' => {
                    word.finish_into(&mut term);
                    word.note_hard_token();
                    term = true;
                    at_word_start = true;
                }
                // A lone `{` opens a brace group at command position, at
                // the FUNCTION/COPROC-name fallback position, or under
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
                    depth += 1;
                    // A command follows the opening brace.
                    term = true;
                }
                '}' if (term || word.name_ctx_fallback()) && paren_depth == 0 => {
                    // parse.y:5407-5416 read_token_word: a word BEGINNING
                    // with `}` in an acceptable position (reserved_word_
                    // acceptable — including the FUNCTION/COPROC-name
                    // fallback, parse.y:5940-5943) terminates the
                    // substitution even when more characters follow;
                    // term==false covers the mid-word case (`a}b`, `\"}`)
                    // — those `}` are word text.
                    if depth > 1 {
                        // A closed `{ }` group is a complete command: the
                        // funsub's own `}` may follow without another
                        // separator.
                        word.note_hard_token();
                        depth -= 1;
                        term = true;
                        at_word_start = true;
                    } else {
                        closed = true;
                        break;
                    }
                }
                // Heredoc bodies are raw lines (make_cmd.c:512): a `}` or
                // a quote character inside the body must not move this
                // scan (rubash#3823 h2/h3). A second `<` starts the
                // heredoc (the helper copies the header and body lines
                // verbatim); a third `<` makes `<<<`, a herestring with
                // no body to skip, and stays for the next iteration's
                // plain `<` arm.
                '<' if chars.peek() == Some(&'<') => {
                    word.finish_into(&mut term);
                    word.note_hard_token();
                    source.push(source_ch);
                    if let Some(second) = chars.next() {
                        source.push(second);
                    }
                    if chars.peek() == Some(&'<') {
                        // `<<<` herestring: mid-operator, not a token start.
                        at_word_start = false;
                        term = false;
                        continue;
                    }
                    super::command_substitution::push_funsub_heredoc(chars, &mut source);
                    // A heredoc terminator ends on its own line, so the
                    // next character begins a fresh token — and, at funsub
                    // level, a `}` there is the body's closer. `term`
                    // stays false inside a subshell (an inner group's `}`
                    // must not read as this funsub's closer), mirroring
                    // extract_funsub_body_tail (#3823).
                    at_word_start = true;
                    if paren_depth == 0 {
                        term = true;
                    }
                    continue;
                }
                // A redirection operator ends the previous word: the
                // target word starts here, so a `#` there comments
                // (parse.y:3631; `echo >#f` is a comment in GNU, #2033).
                // `term` is untouched — a `}` right after `>` is the
                // redirect's target word, not this body's closer.
                '<' | '>' => {
                    word.finish_into(&mut term);
                    word.note_hard_token();
                    term = false;
                    at_word_start = true;
                }
                ';' | '&' | '|' | '\n' => {
                    word.finish_into(&mut term);
                    word.note_hard_token();
                    // A separator is a token boundary at any depth (`#`
                    // after `;` comments even inside `( ... )`), but it
                    // restores command position only at funsub level —
                    // `term` stays false inside a subshell (an inner
                    // group's `}` must not read as this funsub's closer),
                    // mirroring extract_funsub_body_tail (#3823).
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
                // backquote branch → parse_matched_pair P_COMMAND):
                // consume it whole so `;`/`}`/quotes inside cannot move
                // this scan.
                '`' => {
                    word.poison(term);
                    term = false;
                    at_word_start = false;
                    source.push(source_ch);
                    while let Some(inner) = chars.next() {
                        source.push(inner);
                        match inner {
                            '\\' => {
                                if let Some(escaped_inner) = chars.next() {
                                    source.push(escaped_inner);
                                }
                            }
                            '`' => break,
                            _ => {}
                        }
                    }
                    continue;
                }
                _ => {
                    word.push(source_ch, term);
                    word_text = true;
                }
            }
            if word_text {
                term = false;
                at_word_start = false;
            }
            source.push(source_ch);
        }

        if closed {
            Some(protect_command_substitution_output(
                &self.expand_current_shell_command_substitution(&source, pipe_output),
            ))
        } else {
            let mut literal = if pipe_output {
                "${|".to_string()
            } else {
                "${".to_string()
            };
            literal.push_str(&source);
            Some(literal)
        }
    }
}

mod ast_and_func;
mod current_shell_and_typed;
