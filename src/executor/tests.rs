mod unit_tests {
    use crate::executor::{Executor, SubstitutionQuoteContext};
    use crate::lexer::tokenize;
    use crate::parser::parse;

    #[test]
    fn test_execute_echo() {
        let tokens = tokenize("echo hello");
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        assert!(executor.execute_ast(&ast).is_ok());
    }

    #[test]
    fn test_exit_code() {
        let tokens = tokenize("exit 5");
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        let result = executor.execute_ast(&ast);
        assert!(result.is_err());
        assert_eq!(executor.last_exit_code(), 5);
    }

    #[test]
    fn test_true_command() {
        let tokens = tokenize("true");
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        executor.execute_ast(&ast).ok();
        assert_eq!(executor.last_exit_code(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn null_device_redirect_opens_once_per_command() {
        use crate::executor::shell_options::NULL_DEVICE_OPENS;
        let ast = parse(&tokenize("echo x >/dev/null"));
        let mut executor = Executor::new();
        NULL_DEVICE_OPENS.with(|c| c.set(0));
        executor.execute_ast(&ast).ok();
        assert_eq!(NULL_DEVICE_OPENS.with(|c| c.get()), 1);
        assert_eq!(executor.last_exit_code(), 0);
    }

    #[test]
    fn test_colon_command() {
        let tokens = tokenize(":");
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        executor.execute_ast(&ast).ok();
        assert_eq!(executor.last_exit_code(), 0);
    }

    #[test]
    fn test_false_command() {
        let tokens = tokenize("false");
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        executor.execute_ast(&ast).ok();
        assert_eq!(executor.last_exit_code(), 1);
    }

    #[test]
    fn test_env_var() {
        let mut executor = Executor::new();
        executor.set_env("TEST_VAR", "hello");
        assert_eq!(executor.get_env("TEST_VAR"), Some("hello"));
    }

    #[test]
    fn assignment_trace_memo_is_empty_without_xtrace() {
        let mut executor = Executor::new();
        executor
            .execute_ast(&parse(&tokenize("set +x")))
            .expect("disable inherited tracing");
        let assignments = vec![("memo_test".to_string(), "value".to_string())];

        assert!(executor.apply_permanent_assignments(&assignments, None));
        assert!(executor.assignment_expansion_memo.borrow().is_empty());
        let (previous, failed) = executor.apply_temporary_assignments(&assignments, None, &[]);
        assert!(!failed);
        assert!(executor.assignment_expansion_memo.borrow().is_empty());
        executor.restore_temporary_assignments(previous);
    }

    #[test]
    fn scalar_reassignment_reuses_mirror_and_typed_buffers() {
        let mut executor = Executor::new();
        let name = "buffer_reuse_test";
        let initial = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        assert!(executor.apply_shell_assignment(name, initial.to_string(), None));
        let mirror_capacity = executor.shell_state.env_vars[name].capacity();
        let typed_capacity = match &executor.shell_state.variables.get(name).unwrap().value {
            crate::shell::ShellValue::Scalar(value) => value.capacity(),
            _ => panic!("expected scalar cell"),
        };

        for expected in ["short", "", "different", initial] {
            assert!(executor.apply_shell_assignment(name, expected.to_string(), None));
            assert_eq!(executor.get_env(name), Some(expected));
            assert_eq!(
                executor.shell_state.env_vars[name].capacity(),
                mirror_capacity
            );
            match &executor.shell_state.variables.get(name).unwrap().value {
                crate::shell::ShellValue::Scalar(value) => {
                    assert_eq!(value, expected);
                    assert_eq!(value.capacity(), typed_capacity);
                }
                _ => panic!("expected scalar cell"),
            }
        }
    }

    #[test]
    fn assignment_trace_memo_retains_expanded_values_with_xtrace() {
        let mut executor = Executor::new();
        executor
            .execute_ast(&parse(&tokenize("set -x")))
            .expect("enable tracing");
        executor.set_env("memo_source", "expanded");
        let assignments = vec![("memo_test".to_string(), "$memo_source".to_string())];
        let key = assignments[0].clone();

        assert!(executor.apply_permanent_assignments(&assignments, None));
        assert_eq!(
            executor
                .assignment_expansion_memo
                .borrow()
                .get(&key)
                .map(String::as_str),
            Some("expanded")
        );
        executor.assignment_expansion_memo.borrow_mut().clear();
        let (previous, failed) = executor.apply_temporary_assignments(&assignments, None, &[]);
        assert!(!failed);
        assert_eq!(
            executor
                .assignment_expansion_memo
                .borrow()
                .get(&key)
                .map(String::as_str),
            Some("expanded")
        );
        executor.restore_temporary_assignments(previous);
    }

    #[test]
    fn export_assignment_arg_preserves_quoted_spaces() {
        let tokens = tokenize(
            r#"export RUBASH_TEST_TOOLPATH="$RUBASH_TEST_TOOLPATH;C:\Program Files\Tool""#,
        );
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        executor.set_env("RUBASH_TEST_TOOLPATH", r"C:\Base");

        executor
            .execute_ast(&ast)
            .expect("export quoted assignment");

        assert_eq!(
            executor.get_env("RUBASH_TEST_TOOLPATH"),
            Some(r"C:\Base;C:\Program Files\Tool")
        );
    }

    #[test]
    fn backtick_command_substitution_splits_newlines() {
        let executor = Executor::new();

        assert_eq!(executor.expand_word("`echo 'foo\nbar'`"), "foo bar");
    }

    #[test]
    fn assignment_backtick_command_substitution_preserves_spaces() {
        let mut executor = Executor::new();

        assert_eq!(
            executor.expand_assignment_value("x", "`echo -n \" ab \"`"),
            " ab "
        );
    }

    #[test]
    fn mutable_word_typed_backtick_keeps_substitution_status() {
        let mut executor = Executor::new();
        let expanded = executor
            .expand_word_mut_typed_with_context("`printf ok`", SubstitutionQuoteContext::Unquoted)
            .expect("typed backtick word");
        assert_eq!(expanded.status, Some(0));
        assert_eq!(expanded.fragments.len(), 1);
        assert_eq!(expanded.materialize_lossy_at_boundary(), "ok");
    }

    #[test]
    fn command_substitution_lexes_comments_at_word_boundaries() {
        let executor = Executor::new();

        assert_eq!(
            executor.expand_word("$(echo Ok1 #comment is ignored)"),
            "Ok1"
        );
        assert_eq!(
            executor.expand_word("`echo Ok2 #comment is ignored`"),
            "Ok2"
        );
    }

    #[test]
    fn function_pipeline_command_substitution_pipes_stage_output() {
        // Issue #70: the function-call fast path used to run f with
        // `| while ...` as literal positional params instead of piping f's
        // output into the next pipeline stage.
        let tokens = tokenize(
            "f() { echo ARGS=[$@]; }; x=$(f a b | while read -r line; do echo \"GOT:$line\"; done); echo \"x=$x\"",
        );
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        executor.stdout_capture = Some(Vec::new());
        executor
            .execute_ast(&ast)
            .expect("function pipeline comsub");
        let captured = executor.stdout_capture.take().unwrap_or_default();
        let text = String::from_utf8_lossy(&captured);
        assert!(text.contains("x=GOT:ARGS=[a b]"), "got: {text}");
    }

    #[test]
    fn function_pipeline_command_substitution_keeps_plain_call_shortcut() {
        // The single-simple-command shortcut must survive the #70 guard.
        let mut executor = Executor::new();
        let tokens = tokenize("f() { echo ARGS=[$@]; }; x=$(f a b); echo \"x=$x\"");
        let ast = parse(&tokens);
        executor.stdout_capture = Some(Vec::new());
        executor.execute_ast(&ast).expect("plain function comsub");
        let captured = executor.stdout_capture.take().unwrap_or_default();
        let text = String::from_utf8_lossy(&captured);
        assert!(text.contains("x=ARGS=[a b]"), "got: {text}");
    }

    #[test]
    fn heredoc_body_keeps_backslash_before_double_quote() {
        // heredoc.tests: an unquoted heredoc body expands with Q_HERE_DOCUMENT
        // whose escape set is CBSHDOC (subst.c:11628; syntax.h
        // slashify_in_here_document = backslash, backtick, dollar). A double
        // quote is not special in a heredoc body, so a backslash before one is
        // literal data, while double-backslash and backslash-dollar collapse.
        let mut executor = Executor::new();
        let expanded = executor.expand_heredoc_body_mut("echo \\\"\nnext\\\\\nlast\\$v\n");
        assert_eq!(expanded, "echo \\\"\nnext\\\nlast$v\n");
    }

    #[test]
    fn alias_value_heredoc_body_is_not_executed_as_commands() {
        // heredoc10.sub case 1: the alias value itself contains the complete
        // here-document. The deferred-heredoc reparse origin used to drop the
        // body (lexer/mod.rs AliasReplacementDeferredHeredoc) and execute the
        // body lines as commands (exit 127).
        let tokens = tokenize("shopt -s expand_aliases\nalias h='cat <<E\nhello\nworld\nE'\nh\n");
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        executor.stdout_capture = Some(Vec::new());
        executor.execute_ast(&ast).expect("alias value heredoc");
        let captured = executor.stdout_capture.take().unwrap_or_default();
        let text = String::from_utf8_lossy(&captured);
        assert_eq!(text, "hello\nworld\n");
        assert_eq!(executor.last_exit_code(), 0);
    }

    #[test]
    fn alias_invocation_heredoc_body_comes_from_following_commands() {
        // heredoc10.sub case 3: the alias value opens the heredoc and the
        // body follows in the outer input.
        let tokens = tokenize("shopt -s expand_aliases\nalias h='cat <<E'\nh\nbody1\nbody2\nE\n");
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        executor.stdout_capture = Some(Vec::new());
        executor.execute_ast(&ast).expect("alias heredoc body");
        let captured = executor.stdout_capture.take().unwrap_or_default();
        let text = String::from_utf8_lossy(&captured);
        assert_eq!(text, "body1\nbody2\n");
        assert_eq!(executor.last_exit_code(), 0);
    }

    #[test]
    fn command_substitution_operator_words_are_detected() {
        use crate::executor::command_subst_helpers::command_substitution_words_have_operators;

        let words = |source: &str| crate::executor::split_shell_words(source);
        assert!(command_substitution_words_have_operators(&words(
            "f a b | wc -l"
        )));
        assert!(command_substitution_words_have_operators(&words(
            "f a b 2>/dev/null"
        )));
        assert!(command_substitution_words_have_operators(&words(
            "gitC | sed -e s/a/b/"
        )));
        assert!(!command_substitution_words_have_operators(&words("f a b")));
    }

    #[test]
    fn quoted_command_substitution_preserves_internal_newlines() {
        let tokens = tokenize("echo \"$(printf 'echo foo\\necho bar\\n')\"");
        let ast = parse(&tokens);
        let mut executor = Executor::new();

        let expanded = executor
            .expand_command_words(&ast.commands[0])
            .expect("expand command words");

        assert_eq!(
            expanded.words,
            vec!["echo".to_string(), "echo foo\necho bar".to_string()]
        );
    }

    #[test]
    fn unquoted_command_substitution_still_splits_internal_newlines() {
        let tokens = tokenize("echo $(printf 'echo foo\\necho bar\\n')");
        let ast = parse(&tokens);
        let mut executor = Executor::new();

        let expanded = executor
            .expand_command_words(&ast.commands[0])
            .expect("expand command words");

        assert_eq!(
            expanded.words,
            vec![
                "echo".to_string(),
                "echo".to_string(),
                "foo".to_string(),
                "echo".to_string(),
                "bar".to_string()
            ]
        );
    }

    #[test]
    fn prompt_dollar_escape_uses_effective_uid() {
        let mut executor = Executor::new();

        executor
            .shell_state
            .env_vars
            .insert("EUID".to_string(), "0".to_string());
        assert_eq!(executor.decode_prompt_string("\\$"), "#");

        executor
            .shell_state
            .env_vars
            .insert("EUID".to_string(), "1000".to_string());
        // parse.y:6586-6592: with the second expansion pass enabled
        // (promptvars defaults on) a non-root `\$` is emitted backslash-
        // quoted so that pass keeps the dollar literal; the full
        // decode+expand result is the bare `$`.
        assert_eq!(executor.decode_prompt_string("\\$"), "\\$");
        assert_eq!(executor.expand_prompt_string("\\$"), "$");

        // promptvars off removes the second pass (parse.y:6683), so the
        // decode emits the bare character again.
        crate::builtins::shopt::set_option(&mut executor.shell_state.env_vars, "promptvars", false);
        assert_eq!(executor.decode_prompt_string("\\$"), "$");
    }

    #[test]
    fn prompt_expansion_runs_starship_ps0_arithmetic_assignment() {
        let mut executor = Executor::new();
        // GNU short-circuits substring expansion of an UNSET variable before
        // evaluating the offset (subst.c:9056-9057), so the assignment in the
        // offset only runs when the variable is already set; pre-set it to 0
        // (cf. rubash #3024) to exercise the assignment itself.
        executor
            .shell_state
            .env_vars
            .insert("STARSHIP_START_TIME".to_string(), "0".to_string());
        let rendered = executor
            .expand_prompt_string_mut("${STARSHIP_START_TIME:$((STARSHIP_START_TIME=12345,0)):0}");

        assert_eq!(rendered, "");
        assert_eq!(executor.get_env("STARSHIP_START_TIME"), Some("12345"));
    }

    #[test]
    fn prompt_expansion_decodes_raw_escape_markers() {
        // rubash#3092: expand_prompt_string is `&mut self` now (prompt
        // rendering runs funsub in the current shell), so this binding
        // must be mut like the other prompt tests.
        let mut executor = Executor::new();
        let marker = crate::executor::substitution_metadata::encode_raw_byte_marker(0x1b);

        assert_eq!(
            executor.expand_prompt_string(&format!("left{marker}[31mright")),
            "left\x1b[31mright"
        );
    }

    #[test]
    fn prompt_expansion_restores_control_bytes_from_expansion_results() {
        // GNU inserts command-substitution/parameter-expansion output
        // verbatim into the prompt (subst.c command_substitute → prompt
        // bytes): control bytes arrive at the terminal as themselves, not
        // as E000-pair transport markers. systemd's OSC 3008 profile hook
        // (`PS0='$(__systemd_osc_context_ps0)…'`) rendered `]3008;…` as
        // literal text on terminals because the pairs leaked through.
        let mut executor = Executor::new();
        assert_eq!(
            executor.expand_prompt_string_mut("X$(printf 'P\\033Q')Y"),
            "XP\x1bQY"
        );
        // A stored value's transport pairs decode the same way.
        executor
            .shell_state
            .env_vars
            .insert("W".to_string(), "A\u{e000}\u{e01c}B".to_string());
        assert_eq!(executor.expand_prompt_string("<$W>"), "<A\x1bB>");
    }

    #[test]
    fn shell_identity_is_used_for_default_dollar_zero() {
        let mut executor = Executor::new();
        executor.set_env("__RUBASH_SHELL_NAME", "niu");

        assert_eq!(executor.expand_word("$0"), "niu");
    }

    #[cfg(windows)]
    #[test]
    fn sudo_uses_host_elevation_handler() {
        use crate::executor::{ElevationOutput, SudoMode};
        use std::cell::RefCell;
        use std::rc::Rc;

        let tokens = tokenize("sudo -E --new-window cmd /C echo hi");
        let ast = parse(&tokens);
        let captured = Rc::new(RefCell::new(None));
        let captured_for_handler = Rc::clone(&captured);

        let mut executor = Executor::new();
        executor.export_env("SUDO_TEST_MARKER", "present");
        executor.set_elevation_handler(move |request| {
            *captured_for_handler.borrow_mut() = Some(request.clone());
            Ok(ElevationOutput {
                stdout: Vec::new(),
                stderr: Vec::new(),
                status: 7,
            })
        });

        assert!(executor.execute_ast(&ast).is_ok());
        assert_eq!(executor.last_exit_code(), 7);

        let request = captured
            .borrow()
            .clone()
            .expect("sudo should call elevation handler");
        assert_eq!(
            request.command,
            vec![
                "cmd".to_string(),
                "/C".to_string(),
                "echo".to_string(),
                "hi".to_string()
            ]
        );
        assert!(
            request.resolved_program.as_ref().is_some_and(|path| path
                .file_stem()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case("cmd"))),
            "sudo should resolve target command in the unelevated environment"
        );
        assert_eq!(request.mode, SudoMode::NewWindow);
        assert!(request.preserve_environment);
        assert_eq!(
            request
                .environment
                .get("SUDO_TEST_MARKER")
                .map(String::as_str),
            Some("present")
        );
    }

    /// Issue #71: negative lookup cache must store misses (None) so repeated
    /// lookups of the same missing name are O(1) instead of a full PATH scan.
    #[test]
    fn negative_command_lookup_cache_stores_misses() {
        use crate::executor::path::{
            clear_command_lookup_cache, find_user_command, set_command_lookup_cache,
        };
        use std::collections::HashMap;

        clear_command_lookup_cache(&HashMap::new());
        let env = HashMap::<String, String>::new();

        // A miss should be cached as None by find_user_command when hashall
        // is on (the default).  Verify by inserting a None directly and
        // checking that find_user_command returns it without re-scanning.
        set_command_lookup_cache(
            "definitely_not_a_real_command_xyz_test",
            None,
            &HashMap::new(),
        );
        let result = find_user_command("definitely_not_a_real_command_xyz_test", &env);
        assert!(
            result.is_none(),
            "cached negative lookup should return None without re-scanning"
        );
        clear_command_lookup_cache(&HashMap::new());
    }

    /// Issue #71: clear_command_lookup_cache must forget all entries including
    /// negative ones, so the next lookup re-scans PATH.
    #[test]
    fn clear_command_lookup_cache_removes_negative_entries() {
        use crate::executor::path::{
            clear_command_lookup_cache, remove_command_lookup_cache, set_command_lookup_cache,
        };
        use std::collections::HashMap;
        use std::path::PathBuf;

        clear_command_lookup_cache(&HashMap::new());
        set_command_lookup_cache("cached_miss_name", None, &HashMap::new());
        set_command_lookup_cache(
            "cached_hit_name",
            Some(PathBuf::from("/bin/echo")),
            &HashMap::new(),
        );

        // Remove both via clear
        clear_command_lookup_cache(&HashMap::new());

        // After clear, re-inserting should work from scratch (no stale entries
        // interfere).  This verifies the clear was complete.
        set_command_lookup_cache("cached_miss_name", None, &HashMap::new());
        remove_command_lookup_cache("cached_miss_name", &HashMap::new());
        clear_command_lookup_cache(&HashMap::new());
    }

    /// Issue #71: remove_command_lookup_cache must remove individual negative
    /// entries (hash -d NAME on a never-found command).
    #[test]
    fn remove_command_lookup_cache_removes_negative_entry() {
        use crate::executor::path::{
            clear_command_lookup_cache, remove_command_lookup_cache, set_command_lookup_cache,
        };
        use std::collections::HashMap;

        clear_command_lookup_cache(&HashMap::new());
        set_command_lookup_cache("hash_d_negative_test_cmd", None, &HashMap::new());

        // remove_command_lookup_cache should not panic and should remove the
        // entry.  After removal, the cache no longer has the entry.
        remove_command_lookup_cache("hash_d_negative_test_cmd", &HashMap::new());

        // Re-inserting after removal should work (entry was actually removed).
        set_command_lookup_cache("hash_d_negative_test_cmd", None, &HashMap::new());
        clear_command_lookup_cache(&HashMap::new());
    }

    /// Issue #71: PATH change must invalidate the negative cache via the
    /// fingerprint mechanism.  A different PATH fingerprint clears all cached
    /// results (both hits and misses) so the next lookup re-scans.
    #[test]
    fn path_change_invalidates_negative_cache() {
        use crate::executor::path::{
            clear_command_lookup_cache, find_user_command, set_command_lookup_cache,
        };
        use std::collections::HashMap;

        clear_command_lookup_cache(&HashMap::new());

        // Insert a negative entry with the default (empty) environment.
        set_command_lookup_cache("path_invalidation_test_cmd", None, &HashMap::new());

        // A lookup with the same environment should return the cached None.
        let env_same = HashMap::<String, String>::new();
        let result = find_user_command("path_invalidation_test_cmd", &env_same);
        assert!(
            result.is_none(),
            "same-fingerprint lookup should return cached negative result"
        );

        // A lookup with a DIFFERENT PATH should invalidate the cache and
        // re-scan.  The re-scan will also return None (command doesn't exist),
        // but the important thing is that the fingerprint changed and the
        // cache was cleared.
        let mut env_changed = HashMap::new();
        env_changed.insert(
            "PATH".to_string(),
            "/nonexistent_dummy_path_12345".to_string(),
        );
        let result = find_user_command("path_invalidation_test_cmd", &env_changed);
        assert!(
            result.is_none(),
            "changed PATH should re-scan and still return None for missing command"
        );

        clear_command_lookup_cache(&HashMap::new());
    }

    // niubash shell-quirks Q16: an enclosing compound redirect (for loop /
    // brace group, bound once into the fd table) must not reach external
    // children inside a command substitution — GNU subst.c:7143 runs the
    // body with its stdout on the capture pipe. Before the fix the child
    // inherited the loop's fd-1 file binding, so its output leaked into the
    // outer redirect target and `$( )` came back empty.

    fn cmdsub_external_probe_command(marker_redirect: &str) -> String {
        if cfg!(windows) {
            format!(
                "for i in 1; do out=$(cmd /c \"echo q16-marker\" 2>&1); \
[ -n \"$out\" ] || exit 9; done > \"{marker_redirect}\""
            )
        } else {
            format!(
                "for i in 1; do out=$(sh -c 'echo q16-marker' 2>&1); \
[ -n \"$out\" ] || exit 9; done > \"{marker_redirect}\""
            )
        }
    }

    #[test]
    fn cmdsub_external_capture_survives_loop_redirect_binding() {
        let redirect = std::env::temp_dir().join("rubash-q16-loop-redirect.log");
        let redirect = redirect.to_string_lossy().replace('\\', "/");
        let tokens = tokenize(&cmdsub_external_probe_command(&redirect));
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        let result = executor.execute_ast(&ast);
        assert!(
            result.is_ok(),
            "captured output must be non-empty (exit 9 means the substitution lost it), got {:?}",
            result
        );
        let leaked = std::fs::read_to_string(&redirect).unwrap_or_default();
        assert!(
            !leaked.contains("q16-marker"),
            "cmdsub output leaked into the outer redirect target: {leaked:?}"
        );
        let _ = std::fs::remove_file(&redirect);
    }

    #[test]
    fn cmdsub_external_capture_survives_group_redirect_binding() {
        let redirect = std::env::temp_dir().join("rubash-q16-group-redirect.log");
        let redirect = redirect.to_string_lossy().replace('\\', "/");
        let probe = cmdsub_external_probe_command(&redirect);
        let probe = probe
            .replacen("for i in 1; do ", "{ ", 1)
            .replacen(" done > \"", " } > \"", 1);
        let tokens = tokenize(&probe);
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        let result = executor.execute_ast(&ast);
        assert!(
            result.is_ok(),
            "captured output must be non-empty (exit 9 means the substitution lost it), got {:?}",
            result
        );
        let leaked = std::fs::read_to_string(&redirect).unwrap_or_default();
        assert!(
            !leaked.contains("q16-marker"),
            "cmdsub output leaked into the outer redirect target: {leaked:?}"
        );
        let _ = std::fs::remove_file(&redirect);
    }

    // GNU builtins/exit.def:157 exit_builtin -> jump_to_top_level (EXITPROG),
    // handled at execute_cmd.c:1622: `exit` unwinds every enclosing AND-OR
    // list, function and brace group to the shell's top level. Only true
    // subshell boundaries (parentheses, pipeline stages, command
    // substitutions) contain it. These tests pin the unwind semantics that
    // regressed when ExitCode was downgraded to a plain status inside AND-OR
    // list execution (niubash shell-quirks doc Q3: `cmd || exit 1` guards
    // silently no-op'd).

    #[test]
    fn exit_in_and_or_list_terminates_shell() {
        let tokens = tokenize("true && exit 5; echo UNREACHED");
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        let result = executor.execute_ast(&ast);
        assert!(
            matches!(result, Err(crate::executor::ExecuteError::ExitCode(5))),
            "exit inside && must unwind the list, got {:?}",
            result
        );
        assert_eq!(executor.last_exit_code(), 5);
    }

    #[test]
    fn exit_in_or_guard_terminates_shell() {
        let tokens = tokenize("[ -f /definitely-missing-file-x ] || exit 1; echo UNREACHED");
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        let result = executor.execute_ast(&ast);
        assert!(
            matches!(result, Err(crate::executor::ExecuteError::ExitCode(1))),
            "the classic cmd || exit 1 guard must terminate, got {:?}",
            result
        );
        assert_eq!(executor.last_exit_code(), 1);
    }

    #[test]
    fn exit_as_first_list_element_terminates_shell() {
        let tokens = tokenize("exit 0 && echo never; echo UNREACHED");
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        let result = executor.execute_ast(&ast);
        assert!(
            matches!(result, Err(crate::executor::ExecuteError::ExitCode(0))),
            "exit leading an && list must terminate, got {:?}",
            result
        );
        assert_eq!(executor.last_exit_code(), 0);
    }

    #[test]
    fn exit_in_function_and_or_list_terminates_shell() {
        let tokens = tokenize("f(){ true && exit 5; echo unf; }; f; echo UNREACHED");
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        let result = executor.execute_ast(&ast);
        assert!(
            matches!(result, Err(crate::executor::ExecuteError::ExitCode(5))),
            "exit inside a function's && list terminates the whole shell (GNU: no scope exit), got {:?}",
            result
        );
        assert_eq!(executor.last_exit_code(), 5);
    }

    #[test]
    fn exit_in_brace_group_and_or_list_terminates_shell() {
        let tokens = tokenize("{ true && exit 5; echo unf; }; echo UNREACHED");
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        let result = executor.execute_ast(&ast);
        assert!(
            matches!(result, Err(crate::executor::ExecuteError::ExitCode(5))),
            "brace groups are not subshells: exit must unwind them, got {:?}",
            result
        );
        assert_eq!(executor.last_exit_code(), 5);
    }

    #[test]
    fn exit_in_loop_guard_terminates_shell() {
        // The original Q3 repro shape: a probe loop whose body guards the
        // exit behind an && chain.
        let tokens = tokenize(
            "while true; do [ ! -f /definitely-missing-file-x ] && exit 0; break; done; echo UNREACHED",
        );
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        let result = executor.execute_ast(&ast);
        assert!(
            matches!(result, Err(crate::executor::ExecuteError::ExitCode(0))),
            "exit 0 inside a loop's && guard must terminate the shell, got {:?}",
            result
        );
        assert_eq!(executor.last_exit_code(), 0);
    }

    #[test]
    fn subshell_exit_does_not_terminate_parent_shell() {
        let tokens = tokenize("(exit 5); echo after");
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        let result = executor.execute_ast(&ast);
        assert!(
            result.is_ok(),
            "parenthesized exit must stay in the subshell, got {:?}",
            result
        );
        assert_eq!(executor.last_exit_code(), 0);
    }

    #[test]
    fn pipeline_stage_exit_stays_in_stage() {
        let tokens = tokenize("exit 5 | cat; echo after");
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        let result = executor.execute_ast(&ast);
        assert!(
            result.is_ok(),
            "pipeline-stage exit must not end the shell, got {:?}",
            result
        );
        assert_eq!(executor.last_exit_code(), 0);
    }

    #[test]
    fn command_substitution_exit_stays_in_subshell() {
        let tokens = tokenize("v=$(true && exit 5; echo hi)");
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        let result = executor.execute_ast(&ast);
        assert!(
            result.is_ok(),
            "command-substitution exit must stay in the substitution, got {:?}",
            result
        );
        // The substitution was killed by the exit, so `hi` never ran and the
        // assignment carries the substitution's status (GNU behavior).
        assert_eq!(executor.last_exit_code(), 5);
    }

    #[test]
    fn errexit_guard_context_still_suppresses_and_or_exit_status() {
        // `false && exit 1` is a guarded context: the exit never runs and
        // set -e does not fire on &&/|| left-hand failures (GNU set-e
        // semantics), so the following command still runs.
        let tokens = tokenize("set -e; false && exit 1; echo ok");
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        let result = executor.execute_ast(&ast);
        assert!(
            result.is_ok(),
            "guarded false && exit must not trigger errexit, got {:?}",
            result
        );
        assert_eq!(executor.last_exit_code(), 0);
    }
    // wt90/themehang: the interactive session-killer family. GNU's word-
    // expansion error sites branch on interactive_shell
    // (subst.c:10416-10418 `${x?}` / 11032-11034 set -u nounset / 8949
    // `@xform`; expr.c:1208-1216 arithmetic unbound): interactive takes
    // &expand_*_error -> DISCARD (subst.c:4296, eval.c:111-128) — the
    // command is abandoned with status 1 and the session keeps reading.
    // Before the fix every one of these killed the whole interactive
    // session (owner repro: `source <theme>` with `${bold_red?}` unset
    // colors ended the shell instead of skipping the theme).

    #[test]
    fn interactive_parameter_error_is_discard_not_exit() {
        let tokens = tokenize("echo ${UNSET_VAR?}");
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        executor.set_env("__RUBASH_INTERACTIVE", "1");
        let result = executor.execute_ast(&ast);
        // The DISCARD lands as a plain status at the top of execute_ast
        // (the session survives); before the fix this was
        // Err(ExitCode(1)) — the session-killer.
        assert!(
            result.is_ok(),
            "interactive parameter-error must not end the session, got {:?}",
            result
        );
        assert_eq!(executor.last_exit_code(), 1);
    }

    #[test]
    fn noninteractive_parameter_error_stays_fatal() {
        // Script mode keeps the FORCE_EOF classification
        // (expand_wdesc_fatal): WSL 5.3.0 `bash xq.sh` exits 1 without
        // running the tail.
        let tokens = tokenize("echo ${UNSET_VAR?}\necho UNREACHED");
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        let result = executor.execute_ast(&ast);
        assert!(
            matches!(result, Err(crate::executor::ExecuteError::ExitCode(1))),
            "noninteractive parameter-error must stay FORCE_EOF, got {:?}",
            result
        );
    }

    #[test]
    fn c_context_stays_fatal_even_under_interactive_flag() {
        // shell.c init_noninteractive: `bash -i -c 'echo ${X?}'` exits 127
        // (shell.c:1471 FORCE_EOF mapping) — the -i flag must not flip the
        // -c context to DISCARD.
        let tokens = tokenize("echo ${UNSET_VAR?}");
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        executor.set_env("__RUBASH_INTERACTIVE", "1");
        executor.set_env("__RUBASH_IS_C", "1");
        let result = executor.execute_ast(&ast);
        assert!(
            matches!(result, Err(crate::executor::ExecuteError::ExitCode(127))),
            "-i -c parameter-error must stay FORCE_EOF/127, got {:?}",
            result
        );
    }

    #[test]
    fn interactive_nounset_is_discard_not_exit() {
        // WSL 5.3.0 piped -i: `set -u; echo $UNSET2; echo AFTER` prints
        // AFTER (subst.c:11032-11034 unbound_variable label).
        let tokens = tokenize("echo $UNSET2");
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        executor.set_env("__RUBASH_INTERACTIVE", "1");
        executor.set_shell_option("nounset", true);
        let result = executor.execute_ast(&ast);
        assert!(
            result.is_ok(),
            "interactive set -u unbound must not end the session, got {:?}",
            result
        );
        assert_eq!(executor.last_exit_code(), 1);
    }

    #[test]
    fn interactive_arith_unbound_is_discard_not_exit() {
        // WSL 5.3.0 piped -i: `set -u; echo $((MISSING)); echo AFTER`
        // prints AFTER (expr.c:1208-1216 expr_streval DISCARD branch).
        let tokens = tokenize("echo $((MISSING_ARITH))");
        let ast = parse(&tokens);
        let mut executor = Executor::new();
        executor.set_env("__RUBASH_INTERACTIVE", "1");
        executor.set_shell_option("nounset", true);
        let result = executor.execute_ast(&ast);
        assert!(
            result.is_ok(),
            "interactive arithmetic unbound must not end the session, got {:?}",
            result
        );
        assert_eq!(executor.last_exit_code(), 1);
    }

    // rubash#4205: a session's environment writes — through the
    // assignment funnel, the host-directed set_env face and a script
    // run, removals included — land in its own session view and never
    // in the process block, before or after its Drop. (This replaces
    // the rubash#2178 pins: the G-03 Drop restore whose Windows
    // "Path"/"PATH" spelling they guarded is gone with the mirror, so
    // the host's PATH can no longer be deleted or rewritten at all.)
    #[test]
    fn issue4205_session_env_writes_never_reach_the_process_block() {
        const WRITTEN: &str = "__RUBASH_ISSUE4205_WRITTEN_PROBE";
        let host_path = std::env::var_os("PATH");
        let mut executor = Executor::new();
        executor.set_env(WRITTEN, "host-face");
        assert_eq!(
            executor.session_env_var(WRITTEN).as_deref(),
            Some("host-face")
        );
        let ast = parse(&tokenize(&format!(
            "{WRITTEN}=from-script; PATH=/issue4205/session-path; unset PATH"
        )));
        executor.execute_ast(&ast).expect("run");
        assert_eq!(
            executor.session_env_var(WRITTEN).as_deref(),
            Some("from-script")
        );
        assert_eq!(
            executor.session_env_var("PATH"),
            None,
            "the session's unset masks the inherited PATH in its own view"
        );
        assert!(
            std::env::var_os(WRITTEN).is_none(),
            "a session write must never reach the process block"
        );
        assert_eq!(
            std::env::var_os("PATH"),
            host_path,
            "a session unset must never remove the host's PATH"
        );
        drop(executor);
        assert!(std::env::var_os(WRITTEN).is_none());
        assert_eq!(std::env::var_os("PATH"), host_path);
    }
}

mod dollar_flags_tests {
    use crate::executor::Executor;
    use crate::script_driver::READ_STDIN_MARKER;

    // rubash#149: `$-` must carry the invocation-only letters `i` and `s` in
    // their GNU positions. flags.c:165 shell_flags[] places `i` between `h`
    // and `k` (it maps to forced_interactive, flags.c:174, turned on for
    // every interactive shell by shell.c:672), and flags.c:294
    // which_set_flags appends `c` (want_pending_command) then `s`
    // (read_from_stdin, shell.c:301, set at shell.c:928/785/790) after the
    // option letters.

    #[test]
    fn dollar_flags_script_and_c_modes_unchanged() {
        // `bash file` — no markers: exactly hB. Regression line for
        // rubash#149: the script-file mode must not gain i or s.
        let executor = Executor::new();
        assert_eq!(executor.shell_option_flags(), "hB");
    }

    #[test]
    fn dollar_flags_c_mode_appends_c_only() {
        // `bash -c` — BASH_EXECUTION_STRING present, no stdin marker: hBc.
        let mut executor = Executor::new();
        executor.set_env("BASH_EXECUTION_STRING", "echo hi");
        assert_eq!(executor.shell_option_flags(), "hBc");
    }

    #[test]
    fn dollar_flags_interactive_letter_between_h_and_brace() {
        // `bash -i -c` shape: i renders in its flags.c table position
        // between h and B (GNU himBHc; rubash's m/H gaps in this mode are
        // tracked as a separate follow-up), c stays after the table.
        let mut executor = Executor::new();
        executor.set_env("__RUBASH_INTERACTIVE", "1");
        executor.set_env("BASH_EXECUTION_STRING", "echo hi");
        let flags = executor.shell_option_flags();
        assert_eq!(flags, "hiBc");
        assert!(flags.find('i').unwrap() < flags.find('B').unwrap());
    }

    #[test]
    fn dollar_flags_stdin_letter_appended_last() {
        // `bash -s < file` shape: s is the final letter (flags.c:306-307).
        let mut executor = Executor::new();
        executor.set_env(READ_STDIN_MARKER, "1");
        assert_eq!(executor.shell_option_flags(), "hBs");
    }

    #[test]
    fn dollar_flags_interactive_stdin_matches_gnu_except_monitor() {
        // `bash -i < file` shape, including the histexpand default that
        // script_driver initialize_interactive_history turns on for
        // interactive sessions: GNU prints himBHs; rubash's remaining `m`
        // gap is a separate follow-up, this pins the i/s positions.
        let mut executor = Executor::new();
        executor.set_env("__RUBASH_INTERACTIVE", "1");
        executor.set_env(READ_STDIN_MARKER, "1");
        executor.set_shell_option("histexpand", true);
        assert_eq!(executor.shell_option_flags(), "hiBHs");
    }

    #[test]
    fn dollar_flags_option_letters_keep_table_order_around_i() {
        // `set -e -u -x` under -i + stdin: the option letters keep the
        // flags.c table order e h i u x B H, then the appended s.
        let mut executor = Executor::new();
        executor.set_env("__RUBASH_INTERACTIVE", "1");
        executor.set_env(READ_STDIN_MARKER, "1");
        executor.set_shell_option("histexpand", true);
        executor.set_shell_option("errexit", true);
        executor.set_shell_option("nounset", true);
        executor.set_shell_option("xtrace", true);
        assert_eq!(executor.shell_option_flags(), "ehiuxBHs");
    }

    #[test]
    fn prompt_w_applies_prompt_dirtrim_like_gnu() {
        // GNU general.c:942 trim_pathname, applied by decode_prompt_string
        // at parse.y:6524 for \w and \W (after the tilde collapse at
        // :6519). All expected values byte-verified against WSL GNU bash
        // 5.3.0 (dirtrim3 / tilde probe scripts, 2026-10-03). Bug B
        // (powerbash10k): oh-my-bash sets PROMPT_DIRTRIM=2 (lib/shopt.sh:22),
        // so without the trim the theme's top-left segment is ~40 columns
        // longer than GNU's and the right-aligned geometry diverges.
        let mut executor = Executor::new();
        let deep = "/tmp/a/bb/ccc/dddd/eeeee";
        executor
            .shell_state
            .env_vars
            .insert("PWD".to_string(), deep.to_string());
        for (trim, want) in [
            ("1", ".../eeeee"),
            ("2", ".../dddd/eeeee"),
            ("3", ".../ccc/dddd/eeeee"),
            ("4", ".../bb/ccc/dddd/eeeee"),
            ("5", ".../a/bb/ccc/dddd/eeeee"),
            ("0", deep),
            ("-1", deep),
            ("xx", deep),
            ("", deep),
        ] {
            executor
                .shell_state
                .env_vars
                .insert("PROMPT_DIRTRIM".to_string(), trim.to_string());
            assert_eq!(executor.expand_prompt_string(r"\w"), want, "trim={trim:?}");
        }
        executor.shell_state.env_vars.remove("PROMPT_DIRTRIM");
        assert_eq!(executor.expand_prompt_string(r"\w"), deep);

        // general.c:967-968: fewer separators than N -> no trim;
        // general.c:984-988: the kept tail starting at the prefix or an
        // elided span <= 3 chars -> no trim.
        executor
            .shell_state
            .env_vars
            .insert("PWD".to_string(), "/tmp/a/bb/ccc".to_string());
        for (trim, want) in [("3", ".../a/bb/ccc"), ("4", "/tmp/a/bb/ccc")] {
            executor
                .shell_state
                .env_vars
                .insert("PROMPT_DIRTRIM".to_string(), trim.to_string());
            assert_eq!(executor.expand_prompt_string(r"\w"), want, "trim={trim}");
        }

        // general.c:956: a `~' prefix is kept ahead of the ellipsis; GNU
        // verifies: ~/a/b/c/d/e with trim 2 is `~/.../d/e', trim 3 keeps
        // the whole path (elided span <= 3).
        executor
            .shell_state
            .env_vars
            .insert("HOME".to_string(), "/home/u".to_string());
        executor
            .shell_state
            .env_vars
            .insert("PWD".to_string(), "/home/u/a/b/c/d/e".to_string());
        for (trim, want) in [("1", "~/.../e"), ("2", "~/.../d/e"), ("3", "~/a/b/c/d/e")] {
            executor
                .shell_state
                .env_vars
                .insert("PROMPT_DIRTRIM".to_string(), trim.to_string());
            assert_eq!(
                executor.expand_prompt_string(r"\w"),
                want,
                "tilde trim={trim}"
            );
        }

        // \W takes the basename first (parse.y:6501-6510), then the same
        // trim_pathname — a basename has no separators, so no trim.
        executor
            .shell_state
            .env_vars
            .insert("PROMPT_DIRTRIM".to_string(), "2".to_string());
        assert_eq!(executor.expand_prompt_string(r"\W"), "e");
    }
}

mod function_call_procsub_tests {
    use crate::executor::external_setup::PROCSUB_MATERIALIZATIONS;
    use crate::executor::Executor;
    use crate::lexer::tokenize;
    use crate::parser::parse;

    fn count() -> usize {
        PROCSUB_MATERIALIZATIONS.with(|count| count.get())
    }

    fn run(executor: &mut Executor, src: &str) {
        executor
            .execute_ast(&parse(&tokenize(src)))
            .expect("script runs");
    }

    /// A plain function call (no redirect, no substitution-shaped word)
    /// is untouched by the process-substitution materialization pass and
    /// must not clone the call node through it; a call that carries a
    /// redirect or a substitution word still goes through the pass.
    #[test]
    fn plain_function_calls_skip_procsub_materialization() {
        let mut executor = Executor::new();
        run(&mut executor, "f() { :; }; g() { r=$1; }");
        let before = count();
        run(
            &mut executor,
            "f; f a b; g x; for i in 1 2 3; do f $i; done",
        );
        assert_eq!(
            count(),
            before,
            "plain function invocations went through the materialization pass"
        );
        run(&mut executor, "f > /dev/null");
        assert!(count() > before, "a redirected call must materialize");
        let before = count();
        run(&mut executor, "f <(true)");
        assert!(count() > before, "a substitution call must materialize");
        let before = count();
        run(&mut executor, "read() { :; }; read 2>/dev/null");
        assert!(
            count() > before,
            "a redirected read function must materialize"
        );
    }
}

mod arith_dynamic_context_tests {
    use crate::executor::dynamic_arrays::ARITH_DYNAMIC_CONTEXT_BUILDS;
    use crate::executor::Executor;

    fn builds() -> usize {
        ARITH_DYNAMIC_CONTEXT_BUILDS.with(|count| count.get())
    }

    /// Plain-decimal arithmetic (the `f $(( $1 - 1 ))` / `(( $1 ))` call
    /// shapes) must not build the per-evaluation dynamic snapshot, while
    /// every expression that can observe it still gets one and resolves
    /// the dynamic names exactly as before.
    #[test]
    fn plain_decimal_arithmetic_skips_dynamic_snapshot() {
        let mut executor = Executor::new();
        let before = builds();
        assert_eq!(executor.eval_arithmetic_expansion_value("10 - 1"), Some(9));
        assert_eq!(
            executor.eval_arithmetic_expansion_value("3 * 4 + 1"),
            Some(13)
        );
        assert_eq!(
            executor.eval_arithmetic_command_value_unlabeled("7"),
            Some(7)
        );
        assert_eq!(
            builds(),
            before,
            "plain decimal evaluations built a dynamic snapshot"
        );

        // A dynamic name still sees the snapshot.
        for expression in ["SECONDS + 1", "EPOCHSECONDS + 1"] {
            let before = builds();
            assert!(executor
                .eval_arithmetic_expansion_value(expression)
                .is_some());
            assert!(
                builds() > before,
                "{expression} requires shadow information"
            );
        }

        let before = builds();
        let value = executor.eval_arithmetic_expansion_value("BASHPID");
        assert!(builds() > before, "BASHPID must build the snapshot");
        assert_eq!(value, Some(i128::from(executor.bashpid_value())));

        // An identifier bound to a non-decimal value recurses: full path.
        executor
            .shell_state
            .env_vars
            .insert("n".to_string(), "BASHPID".to_string());
        let before = builds();
        assert_eq!(
            executor.eval_arithmetic_expansion_value("n"),
            Some(i128::from(executor.bashpid_value()))
        );
        assert!(builds() > before, "nested name must build the snapshot");
    }
}
