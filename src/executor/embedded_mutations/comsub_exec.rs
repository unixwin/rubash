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
        let saved_positional_params = self.shell_state.positional_window_cloned();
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
            if let Some(output) = self.run_function_command_substitution(&words) {
                self.set_positional_params(saved_positional_params);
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
        self.set_positional_params(saved_positional_params);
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

    pub(in crate::executor) fn run_ast_command_substitution_with_context(
        &mut self,
        source: &str,
        context: SubstitutionQuoteContext,
        // The untrimmed extracted body, carried only for the
        // body-error report (rubash#2785).
        body_text: &str,
    ) -> Option<SubstitutionOutput> {
        if command_substitution_contains_heredoc(source) {
            return None;
        }

        // Keep GNU's in-place line counter: the body was extracted from the
        // current word, so body diagnostics must report the original script
        // line instead of restarting at 1.
        let body_start_line = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .and_then(|line| line.parse::<usize>().ok())
            .filter(|line| *line > 0)
            .unwrap_or(1);
        let (alias_spliced, comsub_marks, nested_comsubs) =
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
        // GNU parses the body as its own input (subst.c parse_and_execute)
        // and echoes the offending line verbatim (parse.y print_offending_line
        // over the body's shell_input_line) — thread the body text so the
        // near guard slices it instead of joining tokens (`( 1 + 2)x', not
        // `( 1 + 2 ) x', rubash#2677). Tokens are seeded at body_start_line,
        // so the offset maps them back to lines of the body text.
        let mut commands = crate::parser::parse_with_options(
            &tokens,
            crate::parser::ParseLoopOptions {
                source_text: Some(source.into()),
                source_line_offset: body_start_line - 1,
                ..crate::parser::ParseLoopOptions::default()
            },
        );
        super::command_substitution::normalize_comsub_body_statement_lines(&mut commands, &tokens);
        // rubash#2751: the same body screen the typed route runs —
        // a parse-errored body executes nothing and reports once, in
        // the child shape; executing it here would run the body's
        // early commands and re-report through the execute arms
        // under the enclosing script's prefix, with the enclosing
        // command's escalation printing a second line.
        if self.report_comsub_body_error_if_any(&commands.commands, Some(body_text)) {
            return Some(SubstitutionOutput::readback(Vec::new(), 2, context));
        }
        if !command_substitution_needs_ast_execution(&commands.commands) {
            return None;
        }

        // subst.c:7143 command_substitute / execute_cmd.c:1576
        // execute_in_subshell: the body runs in a forked child, so NO shell
        // state — variables, functions, aliases, positional params, the job
        // registry (`$( sleep 5 & )` jobs stay invisible to the parent),
        // coproc names, scopes, RNG, or expansion-error latches — may leak
        // back. The typed ShellState clone is the whole boundary (the cwd
        // rides it since G-02); process resources (OS env, exit code,
        // captures) are handled separately below.
        let saved_state = self.shell_state.clone_for_child_save();
        // The forked child owns its descriptor table: `exec 2>/dev/null`
        // inside the body (modernish fatal.sh line 37) must not silence the
        // parent's stderr or xtrace after the substitution returns. The
        // flat `( )` region (ast_exec.rs) uses the same clone/restore
        // boundary; GNU has it for free from fork() (subst.c:7143
        // command_substitute -> the child's do_redirections die with the
        // child).
        let saved_fd_table = self.fd_table.saved_table();
        // The body is fresh parser input whose alias expansion GNU applies
        // at its read (subst.c:7143 parse_and_execute); it already ran at
        // stream level in comsub_body_alias_splice above, so mark the inner
        // execution streamed — saved_state rolls the marker back below.
        self.mark_alias_streamed();
        if !nested_comsubs.is_empty() {
            self.shell_state
                .record_comsub_alias_newlines(nested_comsubs);
        }
        self.shell_state
            .subshell_depth
            .set(saved_state.subshell_depth.get() + 1);
        // rubash#1115: the substitution child reseeds RANDOM
        // (variables.c:1418-1423 get_random_number); saved_state keeps
        // the parent's sequence for the restore.
        self.shell_state.random_state.reseed_fresh();
        self.shell_state.in_command_substitution.set(true);

        let saved_capture = self.stdout_capture.take();
        self.stdout_capture = Some(Vec::new());
        // GNU subst.c:7306-7313 command_substitute: the substitution
        // child's stdout is the capture pipe, never the caller's fd 1 —
        // dup2(fildes[1], 1) replaces whatever binding the parent carried,
        // so an enclosing function-call/group redirect (`f >/dev/null`,
        // `for ...; do ...; done > summary`) must not route the body's
        // writes to the outer target while the capture reads empty
        // (rubash#362: direnv path_add's `path=$(IFS=:; echo "${a[*]}")`
        // under `layout go >/dev/null` exported an EMPTY PATH). This body
        // runs in place on the caller's executor, so the same fd-1 rebind
        // the subshell path (command_list_substitution_output_typed) and
        // the function shortcut (rubash#161) apply must be bracketed here
        // too: saved_fd_table (cloned above) restores the caller's binding
        // afterwards, and body-level redirects rebind fd 1 on this table
        // for their own duration. fd 2 stays inherited — `$()` does not
        // capture stderr (GNU subst.c:7149).
        self.fd_table.entries.insert(
            1,
            crate::executor::fd_table::FdEntry {
                read: None,
                write: Some(FdWriteEndpoint::Stdout),
                closed: false,
                dynamic: false,
            },
        );
        // rubash#4530: clear any inherited fd 1 stdout_alias_generation (e.g.
        // from `exec >&3`) so builtin writes inside `$(cmd1; cmd2)` go to this
        // capture instead of bypassing it to the terminal. `saved_fd_table`
        // restores the caller's map afterwards.
        self.fd_table.stdout_alias_generation.remove(&1);
        // GNU trap.c reset_or_restore_signal_handlers (~1480): the forked
        // command-substitution child resets every inherited non-ignored
        // trap, so a parent trap cannot fire inside the substitution. The
        // in-place body below runs on this executor, but the wholesale
        // state restore at the end rolls the parent's trap table back.
        // The ERR trap is the errtrace exception (rubash#1133): under
        // `set -E` it stays live in the child, like the `( )` path.
        let termsig_scope = self.begin_inplace_comsub_termsig_scope();
        crate::builtins::trap::reset_for_subshell_child(&mut self.shell_state.env_vars);
        // Bash runs command substitution in a subshell where the -e option
        // is turned off at child entry: `$(false; echo ok)` prints ok
        // because the inner `false` does not abort the substitution
        // (set-e.tests "command subst should not inherit -e"); only the
        // substitution's final status (echo's 0) propagates to the outer
        // assignment, which then checks -e. POSIX mode (and the
        // inherit_errexit shopt it enables) is the exception:
        // `set -o posix; z=$(false;echo posix)` exits (set-e1.sub), so the
        // adjustments below are skipped there and errexit stays active.
        let posix_mode = self
            .shell_state
            .env_vars
            .get("__RUBASH_POSIX_MODE")
            .map(String::as_str)
            == Some("1");
        let inherit_errexit =
            crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "inherit_errexit");
        // GNU subst.c:7356-7362 command_substitute child: without
        // inherit_errexit (POSIX mode enables it) the child runs
        // `builtin_ignoring_errexit = 0; change_flag ('e', FLAG_OFF);
        // set_shellopts();` — it clears the -e OPTION itself, so `${-}` and
        // `$SHELLOPTS` inside the body show no errexit and an explicit
        // `set -e` inside the body re-enables it (set-e.tests
        // `x=$(set -e; false; echo bad)` prints nothing). This body runs
        // in place on the caller's executor, so the adjustments are
        // bracketed: restore_flat_subshell rolls the env pair back from
        // saved_state, and the caller's suppression counter (the
        // `builtin_ignoring_errexit` counterpart) is restored after the
        // capture, alongside the fd/exit-code restores.
        let saved_suppress_errexit = self.suppress_errexit;
        if !posix_mode && !inherit_errexit {
            self.suppress_errexit = 0;
            crate::builtins::set::set_shell_option(
                &mut self.shell_state.env_vars,
                "errexit",
                false,
            );
        }
        // Direct-stdout builtins inside the body consult the thread-local
        // capture, which belongs to an enclosing pipeline stage when this
        // substitution runs inside one; give the body its own capture.
        // GNU subst.c:7340-7341: the child ends with `rc = run_exit_trap ();
        // exit (rc);` — an EXIT trap the body installed (directly, or
        // indirectly through eval, a function, or a sourced file —
        // modernish fatal.sh via `command . "$MSH_AUX/fatal.sh"`,
        // rubash#252) runs HERE, its stdout joining the capture, and its
        // status becoming the substitution's status. It must run before
        // restore_flat_subshell, which is the in-place fork boundary that
        // discards the child's trap table.
        // errpath2 (#1541/#1542): this body runs in place on the caller's
        // executor, but GNU runs it in the forked substitution child
        // (subst.c:7143 command_substitute), whose frame folds DISCARD-class
        // statuses (evalstring.c:423-426 catch) and whose expansion-error
        // latches die with the child — this fn's own boundary comment above
        // already promises latch isolation, and the ShellState clone does
        // not cover the Executor-side latch cells. Carry the same
        // __RUBASH_COMSUB_BODY frame mark the forked-child path inserts for
        // the body's duration (restore_flat_subshell rolls the env back),
        // and bracket the discard latches explicitly.
        let saved_discard_latches = self.snapshot_discard_latches();
        self.shell_state
            .env_vars
            .insert("__RUBASH_COMSUB_BODY".to_string(), "1".to_string());
        let mut trap_status: Option<i32> = None;
        // rubash#3932: the body's single plain command takes GNU's
        // fork-suppression mark (evalstring.c:532 should_suppress_fork in
        // the forked comsub child) and exports live-1 (execute_cmd.c
        // 5816-5817). Redirects block (the comsub face passes
        // subshell==0 to should_optimize_fork); the trap gate is
        // re-checked at the spawn seam against this child's reset table.
        self.nofork_spawn_face_allows_redirects.set(false);
        self.nofork_spawn_body_walk_pending.set(true);
        self.nofork_spawn_body_candidate_pending.set(
            crate::executor::Executor::nofork_spawn_body_tail_ok(&commands.commands, false),
        );
        let (thread_captured, result) = crate::executor::shell_options::capture_stdout(|| {
            // GNU subst.c:7413 parse_and_execute ("command substitution") →
            // evalstring.c:348 indirection_level++: the body's traces render
            // one PS4 level deeper (rubash#254).
            self.with_xtrace_indirection(|executor| {
                // The GNU child adjustments (marker removed, option off,
                // counter reset) were applied above; the body itself — and
                // an explicit `set -e` inside it — decides errexit from the
                // live env, exactly like the forked child (flags.c:261-263
                // recompute exit_immediately_on_error from errexit_flag).
                let result = executor.execute_ast(&commands);
                let body_status = match &result {
                    Ok(()) => executor.exit_code,
                    Err(ExecuteError::Return(status))
                    | Err(ExecuteError::ExitCode(status))
                    | Err(ExecuteError::ExpansionFailure(status)) => *status,
                    Err(_) => 1,
                };
                // rubash#1541: a no_args DISCARD raised inside this
                // in-place body folds at the body's parse_and_execute
                // catch (builtins/evalstring.c:423-426) to
                // EXECUTION_FAILURE, and the EXIT trap below runs on
                // the CAUGHT status (subst.c:7340-7341). The walk's own
                // tail conversion cannot see this case: it is gated on
                // the reader-top frame, and this body runs nested
                // inside the caller's walk on the shared executor. A
                // too-many pending that survives to here was raised by
                // the body and never consumed (a loop abandon leaves
                // it armed past the loop's end).
                let body_status = if executor.evalerror_exit_toomany_pending.get() {
                    1
                } else if body_status == 2 && executor.command_expansion_failed.get() {
                    // rubash#1563: the same catch folds the param-assign
                    // DISCARD class (`${var:=word}` against a readonly
                    // target, subst.c's EX_BADUSAGE preset): the body's
                    // last command died on the failed bind
                    // (command_expansion_failed is reset per command, so
                    // it names that command's class), and the catch the
                    // DISCARD lands on is this body's parse_and_execute
                    // frame. A plain status-2 command (exit 2, a failing
                    // test) carries no expansion failure and keeps 2.
                    1
                } else {
                    body_status
                };
                if let Ok(exit_status) = executor.run_exit_trap_for_status(body_status) {
                    trap_status = Some(exit_status);
                }
                result
            })
        });
        let mut output = self.stdout_capture.take().unwrap_or_default();
        output.extend_from_slice(&thread_captured);
        self.stdout_capture = saved_capture;

        let status = match result {
            Ok(()) => trap_status.unwrap_or(self.exit_code),
            Err(ExecuteError::Return(status)) => trap_status.unwrap_or(status),
            Err(ExecuteError::ExitCode(status)) | Err(ExecuteError::ExpansionFailure(status)) => {
                trap_status.unwrap_or(status)
            }
            Err(_) => trap_status.unwrap_or(1),
        };

        // GNU parse.y: a syntax error inside the substitution body is a
        // read-time failure of the ENCLOSING command — after this command
        // finishes, the reader stops (`$( esac ; ...)` in a case pattern:
        // the `*)` arm still prints `ok 2`, `echo we should not see this`
        // never runs). The body ran in place, so its parse_error latch is
        // already ours — propagate it to the abort flag the commands loop checks.
        if self.parse_error_occurred {
            self.latch_command_substitution_parse_error();
        }

        self.restore_flat_subshell(saved_state);
        self.restore_discard_latches(&saved_discard_latches);
        self.end_inplace_comsub_termsig_scope(termsig_scope);
        self.fd_table = saved_fd_table;
        // rubash#846: the substitution body ran in a fork-equivalent child
        // frame (GNU subst.c:7143 command_substitute has no :1831-style
        // invert step), so an inner compound's own redirect failure arrives
        // here as plain status — never flipped. Discard the mark; the
        // parent judges the enclosing command by status only.
        self.compound_redirect_failed.set(false);
        // rubash#485: GNU subst.c command_substitute reaps the substitution
        // child in the parent and its exit status becomes the shell's
        // last_command_exit_value BEFORE the enclosing command runs, so a
        // later `$?` on the same command line (word list, later assignment
        // RHS on the same simple command) sees the substitution's status:
        // `echo "$(exit 3)" $?` -> " 3", and a SUCCESSFUL substitution
        // clobbers it just the same (`false; echo "$(true) $?"` -> " 0").
        // The enclosing command's own status then overwrites it when it runs.
        self.exit_code = status;
        self.suppress_errexit = saved_suppress_errexit;
        self.last_command_substitution_status.set(Some(status));

        Some(SubstitutionOutput::readback(output, status, context))
    }

    pub(in crate::executor) fn run_function_command_substitution(
        &mut self,
        words: &[String],
    ) -> Option<String> {
        let name = words.first()?;
        if !self.shell_state.functions.contains_key(name) {
            return None;
        }
        // A function call is only a shortcut when the substitution body is a
        // single simple command. GNU subst.c parses the body into a command
        // list first: `$(f a b | wc -l)` must pipe f's output through wc,
        // not run f with `| wc -l` in its positional params (issue #70).
        if command_substitution_words_have_operators(words) {
            return None;
        }

        let args = words[1..]
            .iter()
            .flat_map(|word| self.expand_command_substitution_arg_values(word))
            .collect::<Vec<_>>();
        let mut call = CommandNode::new();
        call.words = words.to_vec();

        // `$(f)` runs the function inside the substitution's subshell — a
        // forked child in GNU — so variable/scope/job mutations of the call
        // die with the substitution. Whole-state clone, not a field list.
        let saved_state = self.shell_state.clone_for_child_save();
        // GNU subst.c:7143 command_substitute forks a child whose
        // execute_in_subshell frame carries the parent's subshell level + 1
        // (execute_cmd.c:1576). The in-place call must carry that level too:
        // without it the shared-process boundary poll treats the body as the
        // parent shell and can consume a signal that belongs to the comsub
        // conduit before the foreground wait records it.
        self.shell_state
            .subshell_depth
            .set(saved_state.subshell_depth.get() + 1);
        self.shell_state.in_command_substitution.set(true);
        // rubash#1115: the substitution child reseeds RANDOM
        // (variables.c:1418-1423 get_random_number); saved_state keeps
        // the parent's sequence for restore_flat_subshell.
        self.shell_state.random_state.reseed_fresh();
        let saved_capture = self.stdout_capture.take();
        self.stdout_capture = Some(Vec::new());
        // GNU subst.c:7306-7313 command_substitute: the substitution child's
        // stdout is the capture pipe, never the caller's fd 1 — dup2
        // (fildes[1], 1) replaces whatever binding the parent carried. This
        // shortcut runs the function on the caller's own executor, so the
        // same replacement must be bracketed around the call (identical to
        // the fd-1 rebind in command_list_substitution_output_typed,
        // niubash shell-quirks Q16). Without it, an enclosing `exec > f` /
        // `source f > f` fd-1 file binding routes the function's stdout to
        // the outer file while the capture reads an empty pipe (rubash#161:
        // bash-it alias reload empty, nvm `nvm ls` missing default aliases).
        // fd 2 stays inherited — `$()` does not capture stderr (GNU
        // subst.c:7149) — but a forked child's descriptor changes all die
        // with the child, so snapshot the whole table here: an
        // `exec 2>/dev/null` inside the function must not silence the
        // caller's stderr after the substitution returns.
        let saved_fd_table = self.fd_table.saved_table();
        let _saved_fd1 = self.fd_table.entries.insert(
            1,
            crate::executor::fd_table::FdEntry {
                read: None,
                write: Some(FdWriteEndpoint::Stdout),
                closed: false,
                dynamic: false,
            },
        );
        // The fresh fd 1 is the LIVE alias of this capture, exactly like the
        // subshell rebind in command_list_substitution_output_typed
        // (command_substitution.rs). An alias-generation record left on fd 1
        // by an enclosing `1>&N` dup (fd_table dup_output propagates the
        // source's record onto fd 1) reroutes the function body's stdout
        // writes to that snapshot's capture generation instead of the
        // substitution's own buffer — the #335 residue: inside nvm's
        // `{ provided="$(nvm_rc_version 3>&1 1>&4)"; } 4>&1` every nested
        // `$(func)` fast-path capture leaked one level up and read back
        // empty. GNU subst.c:7306-7313 command_substitute dup2's the pipe
        // onto fd 1: the child's fd 1 is a NEW open file description and
        // inherits none of the parent fd 1's dup2 aliases.
        self.fd_table.stdout_alias_generation.remove(&1);
        // GNU subst.c:7356-7362 command_substitute child (this shortcut is
        // the `$(f)` instance of that child): without inherit_errexit (POSIX
        // mode enables it) the child resets builtin_ignoring_errexit and
        // turns the -e OPTION itself off — change_flag('e', FLAG_OFF)
        // clears errexit_flag (flags.c:171), exit_immediately_on_error
        // follows (flags.c:261-263), and set_shellopts() re-renders. The
        // function body therefore runs to completion under a parent
        // `set -e` (`set -e; f() { false; echo inner; }; echo $(f)` captures
        // `inner`), and an explicit `set -e` inside the body re-enables it.
        // The in-place call is bracketed: restore_flat_subshell rolls the
        // env pair back from saved_state and the caller's suppression
        // counter is restored after the capture.
        let posix_mode = self.posix_mode_enabled();
        let inherit_errexit =
            crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "inherit_errexit");
        let saved_suppress_errexit = self.suppress_errexit;
        if !posix_mode && !inherit_errexit {
            self.suppress_errexit = 0;
            crate::builtins::set::set_shell_option(
                &mut self.shell_state.env_vars,
                "errexit",
                false,
            );
        }
        // Direct-stdout builtins inside the function consult the thread-local
        // capture, which belongs to an enclosing pipeline stage when this
        // substitution runs inside one; give the call its own capture.
        // GNU trap.c reset_or_restore_signal_handlers (~1480): the forked
        // command-substitution child resets every inherited non-ignored
        // trap, so a parent trap cannot fire inside the substitution. The
        // in-place call runs on this executor, but the wholesale state
        // restore at the end rolls the parent's trap table back.
        let termsig_scope = self.begin_inplace_comsub_termsig_scope();
        crate::builtins::trap::reset_for_subshell(&mut self.shell_state.env_vars);
        // errpath2 (#1541/#1542): this body runs in place on the caller's
        // executor, but GNU runs it in the forked substitution child
        // (subst.c:7143 command_substitute), whose frame folds DISCARD-class
        // statuses (evalstring.c:423-426 catch) and whose expansion-error
        // latches die with the child — this fn's own boundary comment above
        // already promises latch isolation, and the ShellState clone does
        // not cover the Executor-side latch cells. Carry the same
        // __RUBASH_COMSUB_BODY frame mark the forked-child path inserts for
        // the body's duration (restore_flat_subshell rolls the env back),
        // and bracket the discard latches explicitly.
        let saved_discard_latches = self.snapshot_discard_latches();
        self.shell_state
            .env_vars
            .insert("__RUBASH_COMSUB_BODY".to_string(), "1".to_string());
        let (thread_captured, result) = crate::executor::shell_options::capture_stdout(|| {
            // GNU runs `$(f)` through command_substitute → parse_and_execute
            // → evalstring, whose reader bumps indirection_level
            // (builtins/evalstring.c:348), so the whole substitution — the
            // invocation head line and the body's traces alike — renders one
            // PS4 level deeper (`++ f`, `++ echo ...`). execute_cmd.c:4649
            // still prints the head before the function dispatch (issue
            // #247); the fast path bypasses execute_materialized_command, so
            // trace the head here from the (provably trivial) words.
            self.with_xtrace_indirection(|executor| {
                if executor.xtrace_enabled() {
                    let prefix = executor.xtrace_prefix();
                    let mut trace = Vec::new();
                    for line in executor.xtrace_command_lines(&call) {
                        writeln!(trace, "{prefix}{line}").ok();
                    }
                    executor.xtrace_write(&trace);
                }
                executor.execute_function(name, &args, &call)
            })
        });
        self.fd_table = saved_fd_table;
        // GNU subst.c:7340-7341: the child ends with `rc = run_exit_trap ();
        // exit (rc);` — an EXIT trap the function installed runs HERE, its
        // stdout joining the capture and its status becoming the
        // substitution's status (rubash#1104: `x=$(f)` with `trap ... EXIT`
        // inside f captures the trap output). It must run before
        // restore_flat_subshell, the in-place fork boundary that discards
        // the child's trap table — the same shape as the AST substitution
        // tail above. A bare `return` from the EXIT action cannot re-fire
        // anything (no function frame is exiting here); absorb it into the
        // status like the body-result arms do.
        let body_status = match &result {
            Ok(()) => self.exit_code,
            Err(ExecuteError::Return(status))
            | Err(ExecuteError::ExitCode(status))
            | Err(ExecuteError::ExpansionFailure(status)) => *status,
            Err(_) => 1,
        };
        // rubash#1541: same parse_and_execute catch fold as the AST
        // substitution above — the trap below runs on the caught status.
        // rubash#1563: the param-assign DISCARD class folds there too
        // (see the AST substitution tail for the discriminator).
        let body_status = if self.evalerror_exit_toomany_pending.get()
            || (body_status == 2 && self.command_expansion_failed.get())
        {
            1
        } else {
            body_status
        };
        let mut trap_status: Option<i32> = None;
        let (trap_thread_captured, _) = crate::executor::shell_options::capture_stdout(|| {
            if let Ok(exit_status) = self.run_exit_trap_for_status(body_status) {
                trap_status = Some(exit_status);
            }
        });
        let mut output = self.stdout_capture.take().unwrap_or_default();
        output.extend_from_slice(&thread_captured);
        output.extend_from_slice(&trap_thread_captured);
        self.stdout_capture = saved_capture;
        let status = match result {
            Ok(()) => trap_status.unwrap_or(self.exit_code),
            Err(ExecuteError::Return(status)) => trap_status.unwrap_or(status),
            Err(ExecuteError::ExitCode(status)) | Err(ExecuteError::ExpansionFailure(status)) => {
                trap_status.unwrap_or(status)
            }
            Err(_) => trap_status.unwrap_or(1),
        };
        self.restore_flat_subshell(saved_state);
        self.restore_discard_latches(&saved_discard_latches);
        self.end_inplace_comsub_termsig_scope(termsig_scope);
        // Same rubash#485 reap contract as the AST substitution tail above:
        // the substitution's status is the executor's $? the moment the
        // child is reaped, before the enclosing command runs.
        self.exit_code = status;
        self.suppress_errexit = saved_suppress_errexit;
        self.last_command_substitution_status.set(Some(status));

        Some(
            bytes_to_shell_text(&output)
                .trim_capture_terminator()
                .to_string(),
        )
    }

    fn begin_inplace_comsub_termsig_scope(
        &mut self,
    ) -> (Option<i32>, Option<i32>, Option<i32>, bool, bool) {
        let saved_termsig_death = self.termsig_death_pending.take();
        let saved_termsig_trap_status = self.termsig_death_trap_status.take();
        let saved_comsub_termsig = self.comsub_termsig_pending.replace(None);
        let saved_comsub_drain_permit = self.comsub_drain_permit.replace(true);
        let saved_comsub_parent_exit_armed = self.comsub_parent_exit_armed.replace(
            self.comsub_parent_exit_armed.get()
                || crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, "EXIT")
                    .is_some(),
        );
        (
            saved_termsig_death,
            saved_termsig_trap_status,
            saved_comsub_termsig,
            saved_comsub_drain_permit,
            saved_comsub_parent_exit_armed,
        )
    }

    fn end_inplace_comsub_termsig_scope(
        &mut self,
        (
            saved_termsig_death,
            saved_termsig_trap_status,
            saved_comsub_termsig,
            saved_comsub_drain_permit,
            saved_comsub_parent_exit_armed,
        ): (Option<i32>, Option<i32>, Option<i32>, bool, bool),
    ) {
        self.comsub_drain_permit.set(saved_comsub_drain_permit);
        self.comsub_parent_exit_armed
            .set(saved_comsub_parent_exit_armed);
        let child_termsig = self
            .comsub_termsig_pending
            .replace(saved_comsub_termsig)
            .or_else(|| self.termsig_death_pending.take());
        self.termsig_death_pending = saved_termsig_death;
        self.termsig_death_trap_status = saved_termsig_trap_status;
        if let Some(sig) = child_termsig {
            self.handoff_comsub_termsig_to_parent(sig);
        }
    }
}
