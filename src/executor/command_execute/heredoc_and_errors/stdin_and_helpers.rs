use super::*;

impl Executor {
    /// Expand here-document bodies and the here-string word of a simple
    /// command at the GNU do_redirections point (after word expansion,
    /// before the command runs). The expanded text is stored back with the
    /// StdinBody::Preexpanded typed carrier so the stdin paths return it
    /// verbatim instead of expanding — and re-running embedded substitutions — a
    /// second time. Quoted-delimiter bodies and `\x1d` ANSI-C bodies are
    /// left untouched: they take their own verbatim/decode paths.
    /// rubash#2681: whether this command's heredoc / here-string bodies
    /// expand in a forked child context in GNU. redir.c:348
    /// heredoc_expand runs inside do_redirections, and where
    /// do_redirections runs is decided by the command's dispatch:
    /// execute_disk_command forks first and the CHILD applies the
    /// redirects (execute_cmd.c:5522), while
    /// execute_builtin_or_function applies them in the current shell
    /// (execute_cmd.c:5606). A null command follows
    /// execute_null_command's force-fork rule instead. The bodies'
    /// expansion effects (assignments, arithmetic, function calls via
    /// substitutions) therefore persist exactly for builtin / function
    /// targets and are discarded for external ones.
    fn heredoc_bodies_expand_in_fork_context(&self, cmd: &CommandNode) -> bool {
        if let Some(effective) = Self::effective_command_word(&cmd.words) {
            return !self.command_word_runs_in_current_shell(effective);
        }
        Self::null_command_redirects_force_fork(cmd)
    }

    /// rubash#2681: run `f` — a heredoc / here-string body expansion
    /// for a command GNU would fork — against a throwaway clone of the
    /// shell state: the in-process shape of the fork that precedes
    /// do_redirections in execute_disk_command (execute_cmd.c:5522).
    /// The child inherits the full shell state, expands the bodies
    /// there, and its mutations die with it; the boundary is the same
    /// restore_flat_subshell the `( )` regions and command-substitution
    /// children use (execute_cmd.c:1576 execute_in_subshell), so
    /// variables, functions, aliases, traps, cwd, PIPESTATUS and the
    /// process-env projection all revert together — this is a fork
    /// emulation, not a variable snapshot.
    ///
    /// Two things cross the boundary back, because the parent observes
    /// them from the child: the child's substitution/status bookkeeping
    /// is discarded with it (saved and restored here), but expansion
    /// FAILURE is how the parent learns the child's do_redirections
    /// failed — the arithmetic error latches live in ShellState and
    /// would be wiped by the restore, so they are captured before it
    /// and re-applied after it (abort_on_expansion_errors, immediately
    /// after the pre-expansion, reads them). The
    /// parameter_assignment_failure latch lives on the Executor, not in
    /// ShellState, and already survives the swap untouched.
    pub(in crate::executor) fn with_forked_heredoc_expansion<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> T,
    ) -> T {
        // Keep the script reader and the parent history builtins on the same list.
        let saved_state = self.shell_state.clone_for_child_save();
        let saved_exit_code = self.exit_code;
        let saved_substitution_status = self.last_command_substitution_status.get();
        let saved_substitution_parse_error = self.last_command_substitution_parse_error.get();
        let saved_substitution_parse_error_backtick =
            self.last_command_substitution_parse_error_backtick.get();
        let result = f(self);
        let arithmetic_error = self.shell_state.arithmetic_expansion_error.get();
        let arithmetic_fatal = self.shell_state.arithmetic_fatal_error.get();
        let arithmetic_nounset = self.shell_state.arithmetic_nounset_error.get();
        // rubash#3581: same crossing for the `bad substitution` latch —
        // GNU's do_redirections runs in the child too, and a parameter
        // error inside a heredoc body (`"${a[*]#${-y}}"`) is an
        // expand_word_error the parent must observe to abandon the
        // command (execute_cmd.c:5522 -> redir.c do_redirections).
        let parameter_bad_substitution = self.shell_state.parameter_bad_substitution.get();
        self.restore_flat_subshell(saved_state);
        self.shell_state
            .arithmetic_expansion_error
            .set(arithmetic_error);
        self.shell_state
            .arithmetic_fatal_error
            .set(arithmetic_fatal);
        self.shell_state
            .arithmetic_nounset_error
            .set(arithmetic_nounset);
        self.shell_state
            .parameter_bad_substitution
            .set(parameter_bad_substitution);
        self.exit_code = saved_exit_code;
        self.last_command_substitution_status
            .set(saved_substitution_status);
        self.last_command_substitution_parse_error
            .set(saved_substitution_parse_error);
        self.last_command_substitution_parse_error_backtick
            .set(saved_substitution_parse_error_backtick);
        result
    }

    /// Returns the exit code a `${ ...; exit N; }` funsub latched while
    /// a fork-context command's bodies expanded inside the fork
    /// boundary, if any — the child died with N during do_redirections
    /// (execute_cmd.c:5522) before the command execed, so N is the
    /// command's status, not a shell abort. `None` when the bodies
    /// expanded in the main shell (or no funsub exited): a main-shell
    /// latch stays on `current_shell_substitution_exit` for the caller
    /// to consume as a shell abort.
    pub(in crate::executor) fn preexpand_command_stdin(
        &mut self,
        cmd: &mut CommandNode,
    ) -> Option<i32> {
        // rubash#2681: for a command GNU forks, the bodies expand in
        // the child — run the whole pre-expansion (every body of the
        // command, in redirect order, so later bodies still see
        // earlier bodies' effects exactly as the child's single
        // do_redirections pass produces them) inside the fork boundary.
        let has_bodies =
            cmd.heredoc.is_some() || !cmd.heredoc_redirects.is_empty() || cmd.here_string.is_some();
        if has_bodies && self.heredoc_bodies_expand_in_fork_context(cmd) {
            // rubash#2763: with_forked_heredoc_expansion restores the
            // exit code and substitution bookkeeping but NOT
            // current_shell_substitution_exit, so a funsub `exit` inside
            // a forked body used to leak the latch into the NEXT
            // command. Take back only what the child latched and
            // restore whatever the parent held (normally nothing — the
            // word-expansion consumer above already took it).
            let saved_latch = self.current_shell_substitution_exit.take();
            self.with_forked_heredoc_expansion(|executor| {
                executor.preexpand_command_stdin_bodies(cmd)
            });
            let forked_latch = self.current_shell_substitution_exit.take();
            self.current_shell_substitution_exit.set(saved_latch);
            return forked_latch;
        }
        self.preexpand_command_stdin_bodies(cmd);
        None
    }

    fn preexpand_command_stdin_bodies(&mut self, cmd: &mut CommandNode) {
        // GNU do_redirections walks the redirect list in document
        // order, expanding each heredoc body as it is reached — an
        // earlier (even overridden) body's expansion effects are
        // visible to the bodies after it. The parser stores an
        // unnumbered `<<EOF` body in BOTH `heredoc` and
        // `heredoc_redirects` (fd == None); it is one redirection, so
        // expand it once, at its redirect-list position, and share the
        // marked result between the two fields — otherwise embedded
        // substitutions like `${ incr; }` would run twice
        // (comsub23.sub `after here-doc: 1`), and expanding the legacy
        // field ahead of the list would invert the bodies' order
        // (rubash#2681: in `cat <<C <<D`, C's `${a:=fromD}` must be
        // visible when D's body expands).
        let shared_raw = cmd.heredoc.clone();
        let mut shared_carrier: Option<crate::parser::StdinBody> = None;
        for redirect in &mut cmd.heredoc_redirects {
            if let Some(body) = redirect.body.take() {
                if redirect.fd.is_none() && shared_raw.as_deref() == Some(body.as_str()) {
                    let carrier = match &shared_carrier {
                        Some(carrier) => carrier.clone(),
                        None if Self::stdin_body_needs_expansion(&body) => {
                            crate::parser::StdinBody::Preexpanded(
                                self.expand_heredoc_body_mut(&body),
                            )
                        }
                        None => crate::parser::StdinBody::NeedsExpansion(body),
                    };
                    redirect.body = Some(carrier.to_string());
                    redirect.body_carrier = Some(carrier.clone());
                    shared_carrier = Some(carrier);
                    continue;
                }
                let carrier = if Self::stdin_body_needs_expansion(&body) {
                    let expanded = if redirect.here_string {
                        self.expand_here_string_mut(&body)
                    } else {
                        self.expand_heredoc_body_mut(&body)
                    };
                    crate::parser::StdinBody::Preexpanded(expanded)
                } else {
                    crate::parser::StdinBody::NeedsExpansion(body)
                };
                redirect.body = Some(carrier.to_string());
                redirect.body_carrier = Some(carrier);
            }
        }
        if let Some(body) = cmd.heredoc.take() {
            let carrier = match shared_carrier {
                Some(carrier) => carrier,
                None if Self::stdin_body_needs_expansion(&body) => {
                    crate::parser::StdinBody::Preexpanded(self.expand_heredoc_body_mut(&body))
                }
                None => crate::parser::StdinBody::NeedsExpansion(body),
            };
            cmd.heredoc = Some(carrier.to_string());
            cmd.heredoc_body = Some(carrier);
        }
        if let Some(word) = cmd.here_string.take() {
            let carrier = crate::parser::StdinBody::Preexpanded(self.expand_here_string_mut(&word));
            cmd.here_string = Some(carrier.to_string());
            cmd.here_string_carrier = Some(carrier);
        }
    }

    fn stdin_body_needs_expansion(body: &str) -> bool {
        !body.starts_with(crate::lexer::QUOTED_HEREDOC_MARKER)
            && !body.starts_with(STORAGE_WORD_PREFIX)
            && !body.starts_with(PREEXPANDED_STDIN_BODY)
    }
}

pub(in crate::executor) fn bash_style_unexpected_token_message(message: &str) -> String {
    if let Some(token) = message
        .strip_prefix("unexpected token `")
        .and_then(|rest| rest.strip_suffix('`'))
    {
        return format!("unexpected token `{token}'");
    }
    message.to_string()
}

pub(in crate::executor) fn parse_error_source_display(source: &str) -> String {
    // GNU parse.y:6867 print_offending_line echoes the physical input line
    // verbatim — leading whitespace included (`  echo )' keeps its indent)
    // — so do not trim here.
    source
        .replace(";then", "; then")
        .replace("then<W", "then <W")
}

pub(in super::super) fn unterminated_extglob(raw: &str) -> bool {
    let chars = raw.chars().collect::<Vec<_>>();
    let mut quote = None;
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if let Some(active) = quote {
            if active == '"' {
                if let Some(next) =
                    crate::parser::pathname_pattern::skip_nested_expansion(&chars, index)
                {
                    index = next;
                    continue;
                }
                if ch == '\\' {
                    index += 2;
                    continue;
                }
            }
            if ch == active {
                quote = None;
            }
            index += 1;
            continue;
        }
        if let Some(next) = crate::parser::pathname_pattern::skip_nested_expansion(&chars, index) {
            index = next;
            continue;
        }
        if ch == '\\' {
            index += 2;
            continue;
        }
        if ch == '$' && chars.get(index + 1) == Some(&'\'') {
            index += 2;
            while index < chars.len() {
                if chars[index] == '\\' {
                    index += 2;
                    continue;
                }
                if chars[index] == '\'' {
                    index += 1;
                    break;
                }
                index += 1;
            }
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            index += 1;
            continue;
        }
        if matches!(ch, '@' | '*' | '+' | '?' | '!') && chars.get(index + 1) == Some(&'(') {
            match crate::lexer::skip_extglob_group_chars(&chars, index + 1) {
                Some(end) => {
                    index = end;
                    continue;
                }
                None => return true,
            }
        }
        index += 1;
    }
    false
}

#[cfg(test)]
mod per_command_cache_equiv_tests {
    use super::*;

    #[test]
    fn comsub_prefilter_matches_full_scan_on_all_shapes() {
        let samples = [
            "",
            "plain",
            "$a",
            "\"$i\"",
            "$1",
            "$?",
            "$$",
            "$#",
            "a=$b",
            "${a#alpha}",
            "${unclosed",
            "$(echo hi)",
            "$(unclosed",
            "$'abc'",
            "$'unclosed",
            "`echo hi`",
            "`unclosed",
            "\\$(escaped",
        ];
        for raw in samples {
            let legacy = (raw.contains('$') || raw.contains('`'))
                && crate::lexer::has_unclosed_command_substitution(raw)
                && !crate::lexer::command_substitutions_balanced(raw);
            let fast = raw_may_have_unclosed_comsub(raw)
                && crate::lexer::has_unclosed_command_substitution(raw)
                && !crate::lexer::command_substitutions_balanced(raw);
            assert_eq!(fast, legacy, "mismatch for raw={raw:?}");
        }
    }

    #[test]
    fn cached_command_text_matches_uncached_and_resets_on_clone() {
        let tokens = crate::lexer::tokenize("echo hello world");
        let ast = crate::parser::parse(&tokens);
        let cmd = &ast.commands[0];
        let uncached = super::public_accessors::render_current_command_uncached(cmd);
        let cached_first = cmd
            .cached_command_text
            .get_or_init(|| super::public_accessors::render_current_command_uncached(cmd));
        assert_eq!(cached_first, uncached);

        let mut cloned = cmd.clone();
        cloned.words.push("extra".to_string());
        let cloned_uncached = super::public_accessors::render_current_command_uncached(&cloned);
        let cloned_cached = cloned
            .cached_command_text
            .get_or_init(|| super::public_accessors::render_current_command_uncached(&cloned));
        assert_eq!(cloned_cached, cloned_uncached);
        assert_ne!(cloned_cached, cached_first);
    }
}

#[cfg(test)]
mod bare_test_fastpath_tests {
    use super::*;
    use crate::lexer::tokenize;
    use crate::parser::parse;

    #[test]
    fn connected_test_leaves_keep_their_status_and_last_argument() {
        for (script, status, last) in [
            ("test $i -lt 5 && :", 0, "5"),
            ("[ $i -eq 5 ] || :", 1, "]"),
        ] {
            let ast = parse(&tokenize(script));
            let list = ast.commands[0].and_or_list.as_ref().unwrap();
            let leaf = &list.commands[0];
            let mut exec = Executor::new();
            exec.shell_state.env_vars.insert("i".into(), "3".into());
            assert!(leaf.and_or.is_some());
            exec.execute_bare_hot_test_command(leaf)
                .expect("connected leaf should use the bare test path")
                .unwrap();
            assert_eq!(exec.last_exit_code(), status);
            assert_eq!(exec.shell_state.env_vars.get("_").unwrap(), last);
        }
    }

    #[test]
    fn extended_bare_test_shapes_hit_fastpath_and_match_slow_path() {
        let cases = [
            r#"[ "$s" = "abc" ]"#,
            r#"[ "$s" = 'abc' ]"#,
            r#"[ "${s}" = "abc" ]"#,
            r#"[ ${s} = 'abc' ]"#,
            r#"[ "$s" != "def" ]"#,
            r#"[ ! "$s" = "def" ]"#,
            r#"[ ! "$s" = "abc" ]"#,
            r#"[ "$i" -lt "500" ]"#,
            r#"[ "${i}" -eq 42 ]"#,
            r#"[ "$a" = "x" -a "$b" = "y" ]"#,
            r#"[ "$a" = "x" -a "$b" = "z" ]"#,
            r#"[ "$a" = "z" -o "$b" = "y" ]"#,
            r#"[ -n "$s" -a -z "$empty" ]"#,
            r#"[ "(" "$s" = "abc" ")" ]"#,
            r#"test "$s" = "abc""#,
            r#"test ! "$s" = "def""#,
            r#"test "$a" = "x" -a "$b" = "y""#,
            r#"[ "$a" = "x" -a ! -z "$b" ]"#,
        ];

        for sc in cases {
            let tokens = tokenize(sc);
            let ast = parse(&tokens);
            let cmd = &ast.commands[0];

            let mut fast = Executor::new();
            let mut slow = Executor::new();
            for ex in [&mut fast, &mut slow] {
                ex.shell_state
                    .env_vars
                    .insert("s".to_string(), "abc".to_string());
                ex.shell_state
                    .env_vars
                    .insert("i".to_string(), "42".to_string());
                ex.shell_state
                    .env_vars
                    .insert("a".to_string(), "x".to_string());
                ex.shell_state
                    .env_vars
                    .insert("b".to_string(), "y".to_string());
                ex.shell_state
                    .env_vars
                    .insert("empty".to_string(), String::new());
            }

            // Force slow path via `set -k` so execute_bare_hot_test_command declines.
            slow.shell_state
                .env_vars
                .insert("__RUBASH_SETOPT_keyword".to_string(), "1".to_string());

            assert!(
                fast.execute_bare_hot_test_command(cmd).is_some(),
                "expected fast path hit for `{sc}`"
            );
            assert!(
                slow.execute_bare_hot_test_command(cmd).is_none(),
                "expected slow path for `{sc}`"
            );
            slow.execute_command(cmd).unwrap();

            assert_eq!(
                fast.last_exit_code(),
                slow.last_exit_code(),
                "exit code mismatch for `{sc}`"
            );
            assert_eq!(
                fast.shell_state.env_vars.get("_"),
                slow.shell_state.env_vars.get("_"),
                "$_ mismatch for `{sc}`"
            );
        }
    }

    #[test]
    fn bare_test_declines_ambiguous_or_error_shapes() {
        let mut exec = Executor::new();
        exec.shell_state
            .env_vars
            .insert("s".to_string(), "a b".to_string());
        exec.shell_state
            .env_vars
            .insert("badint".to_string(), "xyz".to_string());
        for sc in [
            r#"[ $s = "a b" ]"#,
            r#"[ "$badint" -eq 0 ]"#,
            r#"[ "$a" = "x" -a "$b" = "y" -o "$c" = "z" ]"#,
        ] {
            let tokens = tokenize(sc);
            let ast = parse(&tokens);
            let cmd = &ast.commands[0];
            assert!(
                exec.execute_bare_hot_test_command(cmd).is_none(),
                "expected slow path fallback for `{sc}`"
            );
        }
    }
}

/// A command word whose every byte is one no expansion stage reacts to:
/// ASCII alphanumerics and `_ - . / : + ,` only. Tilde, quotes, escapes,
/// braces, glob/extglob characters, `=`, blanks, every control byte (the
/// executor's in-band carriers) and all non-ASCII are excluded. An empty
/// word is not inert (it may be a quoted-empty carrier).
pub(in crate::executor) fn is_expansion_inert_literal_word(word: &str) -> bool {
    !word.is_empty()
        && word.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'/' | b':' | b'+' | b',')
        })
}

#[cfg(test)]
mod expansion_inert_literal_word_tests {
    use super::is_expansion_inert_literal_word as inert;

    #[test]
    fn plain_command_words_are_inert() {
        for word in [
            ":",
            "echo",
            "read",
            "printf",
            "/bin/true",
            "./run.sh",
            "a-b_c.d",
            "x+y,z",
        ] {
            assert!(inert(word), "{word:?}");
        }
    }

    #[test]
    fn words_any_expansion_stage_touches_are_not_inert() {
        for word in [
            "",
            "~",
            "~/bin",
            "a*",
            "a?",
            "[",
            "[[",
            "{a,b}",
            "a{",
            "$x",
            "`x`",
            "'q'",
            "\"q\"",
            "a\\b",
            "@(a)",
            "!(a)",
            "a=b",
            "a b",
            crate::executor::markers::CTLESC_STR,
            "é",
            "a\tb",
        ] {
            assert!(!inert(word), "{word:?}");
        }
    }
}
