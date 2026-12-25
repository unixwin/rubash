#[cfg(test)]
mod quoted_word_cases {
    use super::super::*;
    use std::collections::HashMap;

    /// rubash#4686: lib/readline/complete.c:1137 `_rl_find_completion_word`.
    /// Text before the cursor that ends inside an unclosed quote makes the
    /// completed text start right after that quote; an escaped quote opens
    /// nothing and a closed quote is abandoned.
    #[test]
    fn open_quote_starts_the_completed_text_after_the_quote() {
        assert_eq!(completion_open_quote("f 'ab/", 6), Some((3, '\'')));
        assert_eq!(completion_open_quote("f \"a\\\"b/", 8), Some((3, '"')));
        assert_eq!(completion_open_quote("f 'a\"b/", 7), Some((3, '\'')));
        assert_eq!(completion_open_quote("echo \"a\" 'b", 11), Some((10, '\'')));
        assert_eq!(completion_open_quote("f a\\\"b/", 7), None);
        assert_eq!(completion_open_quote("f \"ab\"/", 7), None);
        assert_eq!(completion_open_quote("f ab/", 5), None);
    }

    /// rubash#4686: bashline.c:4211 `bash_dequote_filename` read from the
    /// completed word's own quote (readline's rl_completion_quote_character).
    #[test]
    fn dequote_filename_reads_from_the_open_quote() {
        // `f "a\"b/` hands the generators `a\"b/` inside `"`.
        assert_eq!(dequote_filename("a\\\"b/", Some('"')), "a\"b/");
        // The `printf %q` spelling bash-completion hands compgen: one layer.
        assert_eq!(dequote_filename("\\\"ab/", Some('"')), "\"ab/");
        assert_eq!(dequote_filename("\"ab/", Some('"')), "ab/");
        // Inside double quotes a backslash survives before an ordinary
        // character; in single quotes it is always literal.
        assert_eq!(dequote_filename("a\\b", Some('"')), "a\\b");
        assert_eq!(dequote_filename("a\\b", Some('\'')), "a\\b");
        assert_eq!(dequote_filename("a\\'b/", Some('"')), "a\\'b/");
        assert_eq!(dequote_filename("a\\$b", None), "a$b");
        assert_eq!(dequote_filename("'a'b", None), "ab");
        assert_eq!(dequote_filename("a\\", Some('"')), "a\\");
        assert_eq!(dequote_filename("a\\", None), "a");
    }

    /// rubash#4686: pcomplete.c:693 `pcomp_filename_completion_function`
    /// for a compgen its completion function runs. bash-completion's
    /// `_comp_quote_compgen` hands compgen `printf %q "$cur"` (the leading
    /// `'` of a single-quoted word stripped), which pcomplete.c:746-751
    /// dequotes against the quote the completed word sits in. Each line is
    /// what GNU 5.3.20 answered on a raw pty (`_comp_compgen_filedir`).
    #[test]
    fn pcomp_filename_word_follows_the_open_quote() {
        let live = |line: &str| completion_quote_context(line, line.len(), &line[2..]);
        // f "ab/: cur `"ab/`, compgen word `\"ab/` → `ab/e`
        let context = live("f \"ab/");
        assert_eq!(context.text, "ab/");
        assert_eq!(context.quote_char, Some('"'));
        assert!(context.found_quote);
        assert_eq!(pcomp_filename_word("\\\"ab/", &context), "ab/");
        assert_eq!(
            pcomp_filename_word("\\\"a\\\\\\\"b/", &live("f \"a\\\"b/")),
            "a\"b/"
        );
        assert_eq!(
            pcomp_filename_word("\\\"a\\\\\\$b/", &live("f \"a\\$b/")),
            "a$b/"
        );
        // `"a\b/`: inside the double quotes the backslash survives the
        // first pass and quotes nothing once the quote has closed.
        assert_eq!(
            pcomp_filename_word("\\\"a\\\\b/", &live("f \"a\\b/")),
            "ab/"
        );
        assert_eq!(pcomp_filename_word("\\\"a\\ b/", &live("f \"a b/")), "a b/");
        assert_eq!(pcomp_filename_word("\\\"a\\'b/", &live("f \"a'b/")), "a'b/");
        // f 'a$b/: the word IS readline's text here.
        let context = live("f 'a$b/");
        assert_eq!(context.text, "a$b/");
        assert_eq!(context.quote_char, Some('\''));
        assert_eq!(pcomp_filename_word("a$b/", &context), "a$b/");
        // Unquoted, backslash-escaped words take the same road.
        assert_eq!(pcomp_filename_word("a\\\\\\ b/", &live("f a\\ b/")), "a b/");
        assert_eq!(pcomp_filename_word("a\\\\\\$b/", &live("f a\\$b/")), "a$b/");
        // Nothing to do for a plain word.
        let context = live("f ab/");
        assert_eq!(context.text, "ab/");
        assert_eq!(context.quote_char, None);
        assert!(!context.found_quote);
        assert_eq!(pcomp_filename_word("ab/", &context), "ab/");
    }

    /// A fixture with the quoted-name shapes of bash-completion's `_filedir`
    /// fixture that Windows filenames allow, plus an environment whose
    /// session cwd (PWD) is that directory.
    fn quoted_fixture(tag: &str) -> (std::path::PathBuf, crate::shell::var_table::VarTable) {
        let dir = std::env::temp_dir().join(format!("rubash4686-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (sub, file) in [
            ("q b", "i"),
            ("q$b", "h"),
            ("q&b", "f"),
            ("q'b", "e"),
            ("qab", "z"),
        ] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
            std::fs::write(dir.join(sub).join(file), "x").unwrap();
        }
        let mut env = crate::shell::var_table::VarTable::default();
        env.insert(
            "PWD".to_string(),
            dir.display().to_string().replace('\\', "/"),
        );
        (dir, env)
    }

    /// rubash#4686: `compgen -f` inside a completion attempt answers for a
    /// quoted word the way GNU does — the bash-completion `_filedir` unit
    /// faces test_7..14 and test_25 (GNU matches from a raw pty).
    #[test]
    fn compgen_file_action_inside_an_attempt_matches_the_open_quote_word() {
        let (dir, env) = quoted_fixture("compgen");
        let aliases = HashMap::new();
        let (fns, jobs): (Vec<String>, Vec<JobCandidate>) = (Vec::new(), Vec::new());
        let underlay = crate::shell::var_table::TempenvListingUnderlay::new();
        // (typed line, compgen word as `_comp_quote_compgen` spells it, GNU's match)
        for (line, word, expected) in [
            ("f \"q b/", "\\\"q\\ b/", "q b/i"),
            ("f \"q\\$b/", "\\\"q\\\\\\$b/", "q$b/h"),
            ("f \"q&b/", "\\\"q\\&b/", "q&b/f"),
            ("f \"q'b/", "\\\"q\\'b/", "q'b/e"),
            ("f 'q$b/", "q$b/", "q$b/h"),
            ("f q\\ b/", "q\\\\\\ b/", "q b/i"),
            ("f \"qab/", "\\\"qab/", "qab/z"),
        ] {
            let dynamic = CompgenDynamic {
                completion_quote: Some(completion_quote_context(line, line.len(), &line[2..])),
                ..Default::default()
            };
            let mut out = Vec::new();
            let mut err = Vec::new();
            let status = execute_compgen_with_dynamic(
                &["-f".to_string(), "--".to_string(), word.to_string()],
                &env,
                &aliases,
                &fns,
                &jobs,
                "compgen",
                Some(dynamic),
                &underlay,
                &mut out,
                &mut err,
            )
            .unwrap();
            assert_eq!(
                String::from_utf8_lossy(&out),
                format!("{expected}\n"),
                "{line:?} / {word:?}"
            );
            assert_eq!(status, EXECUTION_SUCCESS, "{line:?} / {word:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// rubash#4686: `compgen -d` (CA_DIRECTORY, e.g. `_comp_cmd_cd` / `test_cd.py`)
    /// inside a completion attempt must use `pcomp_filename_word` just like
    /// `compgen -f` (GNU pcomplete.c:693 `pcomp_filename_completion_function`).
    #[test]
    fn compgen_directory_action_inside_an_attempt_matches_the_open_quote_word() {
        let (dir, env) = quoted_fixture("compgen-dir");
        for sub in ["q b", "q$b", "q&b", "q'b", "qab"] {
            std::fs::create_dir_all(dir.join(sub).join("sub")).unwrap();
        }
        let aliases = HashMap::new();
        let (fns, jobs): (Vec<String>, Vec<JobCandidate>) = (Vec::new(), Vec::new());
        let underlay = crate::shell::var_table::TempenvListingUnderlay::new();
        for (line, word, expected) in [
            ("d \"q b/", "\\\"q\\ b/", "q b/sub"),
            ("d \"q\\$b/", "\\\"q\\\\\\$b/", "q$b/sub"),
            ("d \"q&b/", "\\\"q\\&b/", "q&b/sub"),
            ("d \"q'b/", "\\\"q\\'b/", "q'b/sub"),
            ("d 'q$b/", "q$b/", "q$b/sub"),
            ("d q\\ b/", "q\\\\\\ b/", "q b/sub"),
            ("d \"qab/", "\\\"qab/", "qab/sub"),
        ] {
            let dynamic = CompgenDynamic {
                completion_quote: Some(completion_quote_context(line, line.len(), &line[2..])),
                ..Default::default()
            };
            let mut out = Vec::new();
            let mut err = Vec::new();
            let status = execute_compgen_with_dynamic(
                &["-d".to_string(), "--".to_string(), word.to_string()],
                &env,
                &aliases,
                &fns,
                &jobs,
                "compgen",
                Some(dynamic),
                &underlay,
                &mut out,
                &mut err,
            )
            .unwrap();
            assert_eq!(
                String::from_utf8_lossy(&out),
                format!("{expected}\n"),
                "{line:?} / {word:?}"
            );
            assert_eq!(status, EXECUTION_SUCCESS, "{line:?} / {word:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// rubash#4686: standalone `compgen -f` / `compgen -d` (outside a live
    /// completion attempt) must preserve literal quote characters in filenames
    /// instead of stripping them via `dequote_completion_word`.
    #[test]
    fn compgen_standalone_file_and_directory_preserve_literal_quotes() {
        let (dir, env) = quoted_fixture("compgen-standalone");
        let aliases = HashMap::new();
        let (fns, jobs): (Vec<String>, Vec<JobCandidate>) = (Vec::new(), Vec::new());
        let underlay = crate::shell::var_table::TempenvListingUnderlay::new();

        for (flag, word, expected) in [
            ("-f", "q'b/e", Some("q'b/e\n")),
            ("-d", "q'b", Some("q'b\n")),
            ("-f", "\"\"", None),
        ] {
            let mut out = Vec::new();
            let mut err = Vec::new();
            let status = execute_compgen_with_dynamic(
                &[flag.to_string(), "--".to_string(), word.to_string()],
                &env,
                &aliases,
                &fns,
                &jobs,
                "compgen",
                None,
                &underlay,
                &mut out,
                &mut err,
            )
            .unwrap();
            match expected {
                Some(want) => {
                    assert_eq!(String::from_utf8_lossy(&out), want, "{flag} {word:?}");
                    assert_eq!(status, EXECUTION_SUCCESS, "{flag} {word:?}");
                }
                None => {
                    assert_eq!(String::from_utf8_lossy(&out), "", "{flag} {word:?}");
                    assert_eq!(status, EXECUTION_FAILURE, "{flag} {word:?}");
                }
            }
        }

        #[cfg(unix)]
        {
            std::fs::create_dir_all(dir.join("q\"b")).unwrap();
            std::fs::write(dir.join("q\"b").join("e\""), "x").unwrap();
            for (flag, word, want) in [("-f", "q\"b/e", "q\"b/e\"\n"), ("-d", "q\"b", "q\"b\n")] {
                let mut out = Vec::new();
                let mut err = Vec::new();
                let status = execute_compgen_with_dynamic(
                    &[flag.to_string(), "--".to_string(), word.to_string()],
                    &env,
                    &aliases,
                    &fns,
                    &jobs,
                    "compgen",
                    None,
                    &underlay,
                    &mut out,
                    &mut err,
                )
                .unwrap();
                assert_eq!(String::from_utf8_lossy(&out), want, "{flag} {word:?}");
                assert_eq!(status, EXECUTION_SUCCESS, "{flag} {word:?}");
            }
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
