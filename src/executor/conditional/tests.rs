//! Unit tests for conditional pattern matching, numeric fast paths,
//! regex compilation caching, and zero-alloc fast-path equivalence.

#[cfg(test)]
mod conditional_pattern_tests {
    //! GNU `[[ a -op b ]]` comparison verdict (test.c:357 arithcomp compares
    //! the two `intmax_t` results). Shared by the literal whitelist and the
    //! full expand+eval path so the two spellings cannot drift.
    //!
    //! rubash#1092: the unquoted `[[ == ]]` RHS keeps `\\` as a literal
    //! backslash for the matcher (GNU execute_cmd.c COND_BINARY
    //! patmatch arm + subst.c:4077 cond_expand_word special=1: no quote
    //! removal; sm_loop.c:121 `\\` arm), while expansion-produced `\`
    //! keeps its escape meaning. Cooked RHS spellings below mimic the
    //! lexer: unquoted `a\\b` cooks to `a\x14b` (DATA_BACKSLASH),
    //! `'a\b'` cooks to `a\b` (span bytes verbatim).
    use crate::executor::Executor;

    #[test]
    fn cond_rhs_double_backslash_is_literal_backslash() {
        let mut executor = Executor::new();
        // `[[ ab == a\\b ]]`: no match (GNU rc=1).
        assert!(!executor.conditional_string_binary("ab", "==", "a\u{14}b"));
        // `[[ 'a\b' == a\\b ]]`: match (GNU rc=0).
        assert!(executor.conditional_string_binary("a\\b", "==", "a\u{14}b"));
        // `[[ ab == a\b ]]` (cooked `ab`, like GNU's
        // pass_next_character consuming the quote): match.
        assert!(executor.conditional_string_binary("ab", "==", "ab"));
        // `!=` is the negation over the same pattern reading.
        assert!(executor.conditional_string_binary("ab", "!=", "a\u{14}b"));
        assert!(!executor.conditional_string_binary("a\\b", "!=", "a\u{14}b"));
    }

    #[test]
    fn cond_rhs_expansion_backslash_keeps_escape_meaning() {
        let mut executor = Executor::new();
        executor.set_env("x", "a\\b");
        // x='a\b'; `[[ ab == $x ]]` matches (GNU rc=0): the value's `\`
        // is an escape quoting `b`, unlike lex-level `\\`.
        assert!(executor.conditional_string_binary("ab", "==", "$x"));
        // ...and it does not match a literal-backslash word.
        assert!(!executor.conditional_string_binary("a\\b", "==", "$x"));
    }
}

#[cfg(test)]
mod conditional_numeric_fast_tests {
    use crate::executor::Executor;

    #[test]
    fn compiled_operands_reload_bindings_and_decline_side_effects() {
        let mut executor = Executor::new();
        executor.set_env("n", "5");
        assert_eq!(
            executor.try_fast_numeric_status("n*2+1", "-eq", "n+6"),
            Some(0)
        );
        executor.set_env("n", "6");
        assert_eq!(
            executor.try_fast_numeric_status("n*2+1", "-eq", "n+6"),
            Some(1)
        );

        for operand in [
            "n++", "++n", "n+=1", "n/0", "RANDOM+1", "$n+1", "n[0]+1", "n+",
        ] {
            assert_eq!(
                executor.try_fast_numeric_status("n+1", "-eq", operand),
                None,
                "{operand}"
            );
        }
        // The left write must happen exactly once, before the right read.
        assert_eq!(
            executor.conditional_numeric_binary_status("n++", "-eq", "n-1"),
            0
        );
        assert_eq!(executor.try_fast_numeric_status("n+1", "-eq", "8"), Some(0));

        for value in ["010", "1+1", "9223372036854775808"] {
            executor.set_env("n", value);
            assert_eq!(executor.try_fast_numeric_status("n+1", "-eq", "9"), None);
        }
    }

    #[test]
    fn plain_variable_operands_match_slow_arithmetic() {
        let mut executor = Executor::new();
        executor.set_env("cft_i", "5");
        assert_eq!(
            executor.conditional_numeric_binary_status("cft_i", "-lt", "50000"),
            0
        );
        assert_eq!(
            executor.conditional_numeric_binary_status("$cft_i", "-lt", "50000"),
            0
        );
        assert_eq!(
            executor.conditional_numeric_binary_status("$cft_i", "-gt", "50000"),
            1
        );

        executor.set_env("cft_i", "010");
        assert_eq!(
            executor.conditional_numeric_binary_status("cft_i", "-eq", "8"),
            0
        );
        executor.set_env("cft_i", "1+1");
        assert_eq!(
            executor.conditional_numeric_binary_status("$cft_i", "-eq", "2"),
            0
        );
    }
}

#[cfg(test)]
mod conditional_regex_cache_tests {
    use super::super::*;
    use std::rc::Rc;

    fn clear_cache() {
        CONDITIONAL_REGEX_CACHE.with(|cache| cache.borrow_mut().clear());
    }

    fn test_key(
        pattern: &str,
        case_insensitive: bool,
        byte_mode: bool,
    ) -> ConditionalRegexCacheKey {
        ConditionalRegexCacheKey::new(pattern, byte_mode, case_insensitive)
    }

    fn test_lookup(
        pattern: &str,
        case_insensitive: bool,
        byte_mode: bool,
    ) -> Option<ConditionalRegexCompileResult> {
        conditional_regex_cache_lookup(pattern, byte_mode, case_insensitive)
    }

    #[test]
    fn cache_hit_returns_same_rc_for_identical_inputs() {
        clear_cache();
        let executor = Executor::new();
        let pattern = "^(abc)([0-9]+)$";

        let first = executor
            .compile_conditional_regex(pattern)
            .expect("valid pattern should compile");
        let second = executor
            .compile_conditional_regex(pattern)
            .expect("cached pattern should compile");

        assert!(
            Rc::ptr_eq(&first, &second),
            "cache hit must hand out the same Rc instead of cloning the compiled regex"
        );
    }

    #[test]
    fn cache_separates_case_insensitive_and_byte_mode_keys() {
        clear_cache();
        let executor = Executor::new();
        let pattern = "^(abc)$";

        let cs_text = Rc::new(
            executor
                .compile_conditional_regex_uncached(pattern, false, false)
                .expect("compile case-sensitive text"),
        );
        let ci_text = Rc::new(
            executor
                .compile_conditional_regex_uncached(pattern, true, false)
                .expect("compile case-insensitive text"),
        );
        let cs_bytes = Rc::new(
            executor
                .compile_conditional_regex_uncached(pattern, false, true)
                .expect("compile case-sensitive bytes"),
        );

        conditional_regex_cache_store(test_key(pattern, false, false), Ok(cs_text.clone()));
        conditional_regex_cache_store(test_key(pattern, true, false), Ok(ci_text.clone()));
        conditional_regex_cache_store(test_key(pattern, false, true), Ok(cs_bytes.clone()));

        let hit_cs_text = test_lookup(pattern, false, false)
            .expect("case-sensitive text entry")
            .expect("stored case-sensitive text compile");
        let hit_ci_text = test_lookup(pattern, true, false)
            .expect("case-insensitive text entry")
            .expect("stored case-insensitive text compile");
        let hit_cs_bytes = test_lookup(pattern, false, true)
            .expect("case-sensitive byte entry")
            .expect("stored case-sensitive byte compile");

        assert!(Rc::ptr_eq(&hit_cs_text, &cs_text));
        assert!(Rc::ptr_eq(&hit_ci_text, &ci_text));
        assert!(Rc::ptr_eq(&hit_cs_bytes, &cs_bytes));
        assert!(hit_cs_text.captures("ABC", b"ABC").is_none());
        assert!(hit_ci_text.captures("ABC", b"ABC").is_some());
        assert!(matches!(&*hit_cs_bytes, CompiledConditionalRegex::Bytes(_)));
        assert!(matches!(&*hit_cs_text, CompiledConditionalRegex::Text(_)));
    }

    #[test]
    fn cache_evicts_least_recently_used_entry_at_capacity() {
        clear_cache();
        let executor = Executor::new();
        let compiled = Rc::new(
            executor
                .compile_conditional_regex_uncached("^a$", false, false)
                .expect("compile cache-fill pattern"),
        );
        let key = |index: usize| test_key(&format!("^p{index}$"), false, false);

        for index in 0..CONDITIONAL_REGEX_CACHE_CAP {
            conditional_regex_cache_store(key(index), Ok(compiled.clone()));
        }
        assert_eq!(
            CONDITIONAL_REGEX_CACHE.with(|cache| cache.borrow().len()),
            CONDITIONAL_REGEX_CACHE_CAP
        );

        // Refresh entry 0, then insert one more entry. Entry 1 is now the
        // least-recently-used tail and must be the one evicted.
        assert!(test_lookup("^p0$", false, false).is_some());
        conditional_regex_cache_store(key(CONDITIONAL_REGEX_CACHE_CAP), Ok(compiled));

        assert_eq!(
            CONDITIONAL_REGEX_CACHE.with(|cache| cache.borrow().len()),
            CONDITIONAL_REGEX_CACHE_CAP
        );
        assert!(test_lookup("^p0$", false, false).is_some());
        assert!(test_lookup("^p1$", false, false).is_none());
        assert!(test_lookup(&format!("^p{CONDITIONAL_REGEX_CACHE_CAP}$"), false, false).is_some());
    }

    #[test]
    fn invalid_patterns_fail_with_lightweight_error_and_are_cached() {
        clear_cache();
        let executor = Executor::new();
        let case_insensitive =
            crate::builtins::shopt::option_enabled(&executor.shell_state.env_vars, "nocasematch");
        let byte_mode = conditional_regex_byte_mode();

        for pattern in ["[[:invalid:]]", "*abc", "a{,2}", "("] {
            let first = executor.compile_conditional_regex(pattern);
            assert!(
                matches!(first, Err(ConditionalRegexCompileError)),
                "pattern {pattern:?} should fail with the lightweight error type"
            );
            let cached = test_lookup(pattern, case_insensitive, byte_mode)
                .expect("failure should be cached");
            assert!(
                matches!(cached, Err(ConditionalRegexCompileError)),
                "cached failure for {pattern:?} should use the lightweight error type"
            );
            let second = executor.compile_conditional_regex(pattern);
            assert!(
                matches!(second, Err(ConditionalRegexCompileError)),
                "cache hit for {pattern:?} should fail cleanly"
            );
        }
    }
}

#[cfg(test)]
mod cond_zero_alloc_equiv_tests {
    use super::super::*;
    use crate::lexer::tokenize;
    use crate::parser::parse;

    /// Legacy `execute_conditional_command` path (without the plain unary/binary
    /// fast path) retained in tests to verify exact behavioral equivalence.
    fn execute_conditional_command_legacy(
        executor: &mut Executor,
        command: &crate::parser::ConditionalCommand,
    ) -> i32 {
        let span_targets: Vec<(String, Vec<String>)> = command
            .args
            .iter()
            .zip(&command.arg_metadata)
            .filter_map(|(arg, metadata)| {
                if metadata.process_substitutions.is_empty() {
                    None
                } else {
                    Some((
                        arg.clone(),
                        metadata
                            .process_substitutions
                            .iter()
                            .map(|substitution| substitution.target.clone())
                            .collect(),
                    ))
                }
            })
            .collect();
        let raw_entries: Vec<(String, String)> = command
            .args
            .iter()
            .zip(&command.arg_metadata)
            .filter(|&(_arg, metadata)| !metadata.raw.is_empty())
            .map(|(arg, metadata)| (arg.clone(), metadata.raw.clone()))
            .collect();
        let _raw_guard = ConditionalArgRawsGuard::push(raw_entries);
        let saved_span_targets =
            std::mem::replace(&mut executor.conditional_procsub_span_targets, span_targets);
        let status = if let Some(status) =
            executor.conditional_status_with_metadata(&command.args, &command.arg_metadata)
        {
            status
        } else {
            let words = conditional_structure_words(&command.args, &command.arg_metadata);
            executor.execute_conditional(&command.args, &words)
        };
        executor.conditional_procsub_span_targets = saved_span_targets;
        status
    }

    fn assert_cond_matches_legacy(setup: &str, cond_script: &str, expect_fast: bool) {
        let mut ex_new = Executor::new();
        let mut ex_old = Executor::new();
        if !setup.is_empty() {
            let setup_ast = parse(&tokenize(setup));
            ex_new.execute_ast(&setup_ast).expect("setup new");
            ex_old.execute_ast(&setup_ast).expect("setup old");
        }
        let cond_ast = parse(&tokenize(cond_script));
        let cond_cmd = cond_ast
            .commands
            .iter()
            .find_map(|c| c.conditional_command.as_ref())
            .expect("expected ConditionalCommand");
        if expect_fast {
            assert!(
                ex_new
                    .try_fast_plain_conditional_command(cond_cmd)
                    .is_some(),
                "expected fast path for {cond_script}"
            );
        }
        let new_status = ex_new.execute_conditional_command(cond_cmd);
        let old_status = execute_conditional_command_legacy(&mut ex_old, cond_cmd);
        assert_eq!(
            new_status, old_status,
            "mismatch for setup={setup:?} cond={cond_script:?}"
        );
    }

    #[test]
    fn cond_zero_alloc_fast_path_matches_legacy_on_unary_and_binary() {
        let setup = r#"s="foobar123"; empty=""; pat="foo*""#;
        for (cond, expect_fast) in [
            ("[[ -n $s ]]", true),
            ("[[ -z $s ]]", true),
            ("[[ -n $empty ]]", true),
            ("[[ -z $empty ]]", true),
            ("[[ -n literal ]]", true),
            ("[[ $s == foo* ]]", true),
            ("[[ $s == bar* ]]", true),
            ("[[ $s != bar ]]", true),
            ("[[ $s != foo* ]]", true),
            ("[[ $s == $pat ]]", true),
            ("[[ $s = foobar123 ]]", true),
            (r#"[[ $s == "foo*" ]]"#, false),
            (r#"[[ $s == 'foo*' ]]"#, false),
            ("[[ $unset_var == '' ]]", false),
            ("[[ -n $unset_var ]]", false),
        ] {
            assert_cond_matches_legacy(setup, cond, expect_fast);
        }
    }

    #[test]
    fn cond_zero_alloc_respects_nocasematch_extglob_and_special_vars() {
        assert_cond_matches_legacy(
            r#"shopt -s nocasematch; s="foobar123""#,
            "[[ $s == FOO* ]]",
            true,
        );
        assert_cond_matches_legacy(
            r#"shopt -s extglob; s="foobar123""#,
            "[[ $s == @(foo|bar)* ]]",
            false,
        );
        assert_cond_matches_legacy(
            r#"arr=(one two); declare -n ref=arr"#,
            "[[ $ref == one ]]",
            false,
        );
        assert_cond_matches_legacy(r#"declare x"#, "[[ -z $x ]]", false);
    }
}
