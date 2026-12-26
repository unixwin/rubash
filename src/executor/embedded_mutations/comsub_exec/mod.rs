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

    fn expand_current_shell_command_substitution(
        &mut self,
        source: &str,
        pipe_output: bool,
    ) -> String {
        // The body text was cut out of the current word, so its tokens would
        // restart at line 1. GNU parse.y keeps the in-place line counter for
        // command substitutions — diagnostics inside the body report the
        // original script line of the substitution (comsub2.tests: line 68).
        let body_start_line = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .and_then(|line| line.parse::<usize>().ok())
            .filter(|line| *line > 0)
            .unwrap_or(1);
        let (alias_spliced, comsub_marks, _nested_comsubs) =
            self.comsub_body_alias_splice_extracted_marked(source);
        // GNU's parse_and_execute reads the backtick body as a LINE — the
        // body is newline-terminated at its parse (subst.c string_locale),
        // so a 1-line unterminated `case x in` body reports its EOF on the
        // NEXT line (`command substitution: line 2: ... on line 1`, issue
        // #515). A `$(` body keeps the verbatim text (the outer parse owns
        // its EOF shape). The terminator is withheld when the body ends
        // with an active backslash: it would be quoted into a line
        // continuation instead of terminating (see
        // backtick_body_ends_with_active_backslash in
        // command_substitution.rs).
        let newline_terminated;
        let source: &str = if self.backtick_body_diagnostic.get()
            && !alias_spliced.ends_with('\n')
            && !super::command_substitution::backtick_body_ends_with_active_backslash(
                &alias_spliced,
            ) {
            newline_terminated = format!("{alias_spliced}\n");
            &newline_terminated
        } else {
            &alias_spliced
        };
        let tokens = crate::lexer::tokenize_comsub_body_marked(
            source,
            self.posix_mode_enabled(),
            body_start_line,
            true,
            &comsub_marks,
        );
        let mut commands = crate::parser::parse(&tokens);
        super::command_substitution::normalize_comsub_body_statement_lines(&mut commands, &tokens);

        // GNU subst.c function_substitute: a funsub `${ ...; }` redirects the
        // body's stdout to the anonymous capture file (its expansion value);
        // a valsub `${| ...; }` does NOT redirect stdout — the body writes to
        // the caller's real stdout — and instead makes REPLY a fresh local of
        // the body frame (subst.c:7054 make_local_variable +
        // uw_unbind_localvar), whose final value is the expansion value.
        // GNU subst.c:7020-7030 function_substitute: unless inherit_errexit
        // is set (POSIX mode enables it), the nofork comsub clears the -e
        // flag itself for the body — `set -e; ${ false; echo x; }` still
        // prints x (comsub22.sub), and an explicit `set -e` inside the body
        // re-enables it. The flag lives in env_vars, so save/restore around
        // the body like uw_restore_errexit does.
        let inherit_errexit = self.posix_mode_enabled()
            || crate::builtins::shopt::option_enabled(
                &self.shell_state.env_vars,
                "inherit_errexit",
            );
        let saved_errexit_opt = self.shell_state.env_vars.shell_option_enabled("errexit");
        if !inherit_errexit {
            crate::builtins::set::set_shell_option(
                &mut self.shell_state.env_vars,
                "errexit",
                false,
            );
        }

        // The body's alias expansion already ran at stream level in
        // comsub_body_alias_splice (parse.y alias_expand_token on the fresh
        // input); executor-level expansion must not fire a second time.
        let saved_alias_streamed = self.mark_alias_streamed();
        let (captured, body_reply, result);
        if pipe_output {
            self.shell_state.local_var_scopes.push(HashMap::new());
            self.shell_state.local_attr_scopes.push(HashMap::new());
            self.shell_state.local_typed_scopes.push(HashMap::new());
            if let Some(scope) = self.shell_state.local_var_scopes.last_mut() {
                scope.insert(
                    "REPLY".to_string(),
                    self.shell_state.env_vars.get("REPLY").cloned(),
                );
            }
            if let Some(typed) = self.shell_state.local_typed_scopes.last_mut() {
                typed.insert(
                    "REPLY".to_string(),
                    self.shell_state.variables.get("REPLY").cloned(),
                );
            }
            // Fresh local: the body sees REPLY unset; restore_function_locals
            // brings the caller's value (or unset) back afterwards.
            self.shell_state.env_vars.remove("REPLY");
            self.shell_state.variables.remove("REPLY");
            self.shell_state.function_depth += 1;
            let r = self.execute_ast(&commands);
            self.shell_state.function_depth -= 1;
            body_reply = self.shell_state.env_vars.get("REPLY").cloned();
            self.restore_function_locals();
            captured = Vec::new();
            result = r;
        } else {
            let saved_capture = self.stdout_capture.take();
            // rubash#4526: duplicate fd 1's kernel handle via saved_entry(1)
            // before rebinding fd 1 to Stdout for the funsub body, so an
            // enclosing stdout redirect (`{ x=${ echo fun; }; } > out`) does
            // not steal body writes and closing a shared alias (`exec 3>&-`)
            // inside the body cannot retire the restored fd 1 endpoint.
            let saved_fd1 = match self.fd_table.saved_entry(1) {
                Ok(entry) => entry,
                Err(_) => self.fd_table.entries.get(&1).cloned(),
            };
            self.fd_table.entries.insert(
                1,
                crate::executor::fd_table::FdEntry {
                    read: None,
                    write: Some(FdWriteEndpoint::Stdout),
                    closed: false,
                    dynamic: false,
                },
            );
            // rubash#4530: clear any inherited fd 1 stdout_alias_generation
            // (e.g. after `exec >&3`) so builtin writes inside `${ cmd; }`
            // route into this capture rather than the terminal.
            let saved_alias_gen = self.fd_table.stdout_alias_generation.remove(&1);
            self.stdout_capture = Some(Vec::new());
            // Direct-stdout builtins inside the body consult the thread-local
            // capture, which belongs to an enclosing pipeline stage when this
            // substitution runs inside one; give the body its own capture.
            let (thread_captured, r) = crate::executor::shell_options::capture_stdout(|| {
                self.execute_current_shell_body(&commands)
            });
            let mut cap = self.stdout_capture.take().unwrap_or_default();
            cap.extend_from_slice(&thread_captured);
            self.stdout_capture = saved_capture;
            match saved_fd1 {
                Some(entry) => {
                    self.fd_table.entries.insert(1, entry);
                }
                None => {
                    self.fd_table.entries.remove(&1);
                }
            }
            if let Some(alias_gen) = saved_alias_gen {
                self.fd_table.stdout_alias_generation.insert(1, alias_gen);
            }
            captured = cap;
            body_reply = None;
            result = r;
        }
        self.resume_alias_streamed(saved_alias_streamed);

        if !inherit_errexit {
            crate::builtins::set::set_shell_option(
                &mut self.shell_state.env_vars,
                "errexit",
                saved_errexit_opt,
            );
        }

        // `exit N` inside the body aborts the enclosing (sub)shell with N
        // (comsub26.sub line 32: the subshell never prints and $? = 42).
        if let Err(crate::executor::ExecuteError::ExitCode(code)) = &result {
            self.current_shell_substitution_exit.set(Some(*code));
        }
        let status = command_substitution_status(result, self.exit_code);

        // The body's own exit status is $? for expansions later on the same
        // command line (comsub26.sub line 35: `echo ${ ...; return 42; } $?`
        // prints `var=inside 42`); the finished command then overwrites $?
        // with its own status as usual.
        self.exit_code = status;
        self.last_command_substitution_status.set(Some(status));

        if pipe_output {
            body_reply.unwrap_or_default()
        } else {
            bytes_to_shell_text(&captured)
                .trim_capture_terminator()
                .to_string()
        }
    }

    /// Bash 5.3 nofork command substitution (subst.c): the `${ command; }` /
    /// `${| command; }` body runs in the current shell but with a
    /// function-like variable frame — `local` scopes to the body and `return`
    /// ends only the body, while plain assignments still mutate the current
    /// environment (comsub2.tests: `outside: 42` vs `outside:` empty).
    fn execute_current_shell_body(
        &mut self,
        commands: &crate::parser::Ast,
    ) -> Result<(), ExecuteError> {
        self.shell_state.local_var_scopes.push(HashMap::new());
        self.shell_state.local_attr_scopes.push(HashMap::new());
        self.shell_state.local_typed_scopes.push(HashMap::new());
        self.shell_state.function_depth += 1;
        // GNU subst.c:7101 parses the funsub body with parse_and_execute
        // ("nofork comsub") → evalstring.c:348 indirection_level++, so the
        // in-place body's traces render one PS4 level deeper (rubash#254).
        let result = self.with_xtrace_indirection(|executor| executor.execute_ast(commands));
        self.shell_state.function_depth -= 1;
        self.restore_function_locals();
        result
    }

    pub(in crate::executor) fn expand_command_substitution_mut_typed_with_context(
        &mut self,
        source: &str,
        context: SubstitutionQuoteContext,
    ) -> SubstitutionOutput {
        // rubash#815 profiler: the command-substitution frame (subst.c:7143
        // command_substitute) for the assignment/parameter expansion
        // dispatch — this entry runs shortcut bodies (function calls,
        // heredocs, word lists) in the current shell, so the frame must open
        // here rather than at the child-executor path. enter_comsub
        // deduplicates against the &self wrapper entry this function calls
        // into for its specialized routes.
        let _profiler_comsub = super::profiler::enter_comsub();
        // rubash#1551: this dispatcher is a comsub fork face of its own
        // (its shortcut routes run bodies without reaching the &self
        // wrapper's bracket), so the hash-table mirror fork bracket
        // opens here too; routes that fall through to
        // expand_command_substitution_with_context nest a second,
        // inner bracket harmlessly.
        let _hashed_fork =
            crate::executor::path::hashed_cache_fork_guard(&self.shell_state.env_vars);
        // GNU command_substitute (subst.c:7143) runs the body in a subshell:
        // arithmetic subscript writes queued inside never reach the parent
        // environment. Scope the deferred-write queue to this substitution.
        let _subscript_writes_guard =
            crate::executor::expand_braced_indices::PendingSubscriptWritesGuard::new();
        // GNU make_cmd.c:602-611: a heredoc inside a command substitution
        // where the `)` closes on the delimiter line (e.g. `EOF)`) is
        // "delimited by end-of-file" and gets a warning. Both heredoc and
        // plain bodies trim here on master; the raw text still rides along
        // to the body-error report (rubash#2785). Also count leading
        // newlines to adjust the comsub start line
        // for heredoc warning line numbers (GNU reports the line of the
        // `cat` command, not the line of the outer `$(`).
        let leading_newlines = source.chars().take_while(|ch| *ch == '\n').count();
        // rubash#2785: the untrimmed body text rides along to the
        // body-error report — trimming here destroyed the evidence
        // that a closing `)` was separated from the body's last
        // token by a blank (the conditional near-token walk).
        let raw_source = source;
        let source = source.trim();
        // Store leading newlines for the heredoc path to adjust warning
        // line numbers: when `$(` is at end of line, the comsub body starts
        // on the next line, and the `cat` command line is
        // current_line + leading_newlines.
        self.comsub_leading_newlines.set(leading_newlines);
        // The heredoc word shortcut bypasses the execute_cmd.c:4649 head
        // line (`++ cat`); under `set -x` it is disqualified so the body
        // reaches a real-executor path (rubash#254).
        if !self.xtrace_enabled() {
            if let Some(output) =
                self.command_substitution_heredoc_output_mut_typed(source, context)
            {
                return output;
            }
        }
        // rubash#703 followup: the lexer marks a heredoc whose `)` closes on
        // the delimiter line by splicing an IFS_GLUE byte before that `)`
        // (lexer/mod.rs, make_cmd.c:602-611 shape). The typed path above
        // already consumed that signal; it must not survive into the real
        // parser, where the terminator line reads `EOF\x1c` and stops
        // matching its delimiter — the heredoc then runs to end of body and
        // the delimiter leaks into the substitution output
        // (`x=$(cat <<EOF | cat` + `body` + `EOF)` printed `body` AND `EOF`).
        // The marker is lexer-inserted bookkeeping, never body text (the
        // typed path strips it the same way).
        let cleaned;
        let source: &str = if source.contains(crate::executor::markers::IFS_GLUE) {
            cleaned = source.replace(crate::executor::markers::IFS_GLUE, "");
            &cleaned
        } else {
            source
        };
        // GNU applies alias expansion while reading the substitution body
        // (parse.y alias_expand_token + push_string): expand once at stream
        // level for this body's own word scan; downstream real-parser paths
        // receive the raw source and splice for themselves at their own
        // parse boundary.
        let words = split_shell_words(&self.comsub_body_alias_splice_extracted(source));
        // GNU subst.c:7143 command_substitute feeds the body to
        // parse_and_execute, so the real parser owns each word's quoting:
        // `"$x"` stays one field, `""` stays one empty argument, and `"*"`
        // never reaches pathname expansion. The function-call shortcut
        // re-splits the body with split_shell_words, which erases that
        // quote state — the stored word `$x` then looks unquoted and
        // field-splits (issue #116). Keep the shortcut only for bodies the
        // text split provably cannot misread: whitespace-separated plain
        // words with no quoting, expansion, escape, redirection, or
        // command-syntax characters. Everything else falls through to the
        // real parser/executor paths below.
        // rubash#1473: the in-shell function shortcut dispatches the call
        // directly, so it can express none of the substitution child's
        // trace semantics — GNU subst.c:7143 command_substitute runs the
        // body through parse_and_execute in the child, where an inherited
        // DEBUG trap (functrace, trap.c reset_or_restore_signal_handlers)
        // fires per inner command with the INNER command text (the
        // shortcut produced only the function-entry fire, reading the
        // OUTER command's __RUBASH_LAST_COMMAND), an inherited ERR trap
        // (set -E) fires inside the child, and every simple command gets
        // its execute_cmd.c:4649 xtrace head line. Disqualify the
        // shortcut under exactly the conditions that disqualify the
        // &self shortcut family in expand_command_substitution_inner;
        // the body then reaches the real child executor below.
        let comsub_trap_context_disqualifies = self.xtrace_enabled()
            || self.err_trap_inherited_into_comsub()
            || (crate::builtins::set::shell_option_enabled(
                &self.shell_state.env_vars,
                "functrace",
            ) && crate::builtins::trap::active_trap_action_ref(
                &self.shell_state.env_vars,
                "DEBUG",
            )
            .is_some());
        if command_substitution_function_call_is_trivial(source, &words)
            && !comsub_trap_context_disqualifies
        {
            // GNU subst.c:7143 command_substitute isolates the caller's $@.
            // A missed function lookup changes nothing. A hit already saves
            // and restores both the positional vector and its shift offset
            // with the rest of ShellState in run_function_command_substitution.
            if let Some(output) = self.run_function_command_substitution(&words) {
                let status = self.last_command_substitution_status.get().unwrap_or(0);
                // Shell text -> raw capture bytes: decode marker pairs once
                // so readback/assignment_text encode exactly once.
                return SubstitutionOutput::readback(
                    crate::executor::substitution_metadata::shell_text_to_raw_bytes(&output),
                    status,
                    context,
                );
            }
        }
        if command_substitution_words_contain_here_string(&words) {
            // The words were already stream-expanded above; pass the raw
            // source so run_ast's own splice performs the single expansion
            // (re-expanding joined words would expand the alias a second
            // time — parse.y never re-reads pushed text twice).
            if let Some(output) =
                self.run_ast_command_substitution_with_context(source, context, raw_source)
            {
                return output;
            }
        }
        if command_substitution_uses_specialized_path(self, source, &words) {
            let output = self.expand_command_substitution_with_context(source, context);
            let status = self.last_command_substitution_status.get().unwrap_or(0);
            // rubash#485: the &self wrapper cannot write exit_code; publish
            // the reaped substitution's status here (see the AST tail).
            self.exit_code = status;
            return SubstitutionOutput::readback(
                crate::executor::substitution_metadata::shell_text_to_raw_bytes(&output),
                status,
                context,
            );
        }
        // A command list (`echo a; echo b`, `a && b`) must run as an AST, not
        // through the single-command specialized dispatch below: routing
        // `echo mn; echo op` to the echo shortcut treats `;` as an argument
        // and yields `mn; echo op` instead of `mn\nop` (comsub.tests
        // `ab$(echo mn; echo op)yz`). A quoted `a;b` argument is harmless to
        // route here too: the AST still prints it correctly. Newlines in the
        // raw source are command separators the same way (old-style
        // backticks span lines: `echo ab\ncd` runs two commands).
        if words
            .iter()
            .any(|word| word.contains(';') || matches!(word.as_str(), "&&" | "||"))
            || source.contains('\n')
        {
            if let Some(output) =
                self.run_ast_command_substitution_with_context(source, context, raw_source)
            {
                return output;
            }
        }
        // Simple builtins that the non-mut special-case dispatch handles with
        // proper quote stripping (echo/printf/cat/...). Prefer that path so
        // nested `"$(...)"` arguments do not leak quote characters through
        // the full-AST execution path.
        if is_specialized_command_substitution_word(&words) {
            let output = self.expand_command_substitution_with_context(source, context);
            let status = self.last_command_substitution_status.get().unwrap_or(0);
            self.exit_code = status;
            return SubstitutionOutput::readback(
                crate::executor::substitution_metadata::shell_text_to_raw_bytes(&output),
                status,
                context,
            );
        }
        if let Some(output) =
            self.run_ast_command_substitution_with_context(source, context, raw_source)
        {
            return output;
        }
        let output = self.expand_command_substitution_with_context(source, context);
        let status = self.last_command_substitution_status.get().unwrap_or(0);
        self.exit_code = status;
        SubstitutionOutput::readback(
            crate::executor::substitution_metadata::shell_text_to_raw_bytes(&output),
            status,
            context,
        )
    }

    pub(in crate::executor) fn expand_command_substitution_mut_with_context(
        &mut self,
        source: &str,
        context: SubstitutionQuoteContext,
    ) -> String {
        self.expand_command_substitution_mut_typed_with_context(source, context)
            .text_lossy()
    }
}

mod ast_and_func;
