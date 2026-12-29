mod scanner_tests {
    use super::super::{
        scan_word_prefix_quote_state, word_has_assignment_fragment, WordPrefixScanner,
    };

    #[test]
    fn successive_prefixes_match_fresh_walks_at_every_character_boundary() {
        for word in [
            r#"π\中\"'$(ignored)'$(cat <(echo "${a=x}"))${b=y}"#,
            r#"`ignored $( "${a=x}`"$(f ${c=z})"${b=y}"#,
            r#">('(') <(echo \) "${d}") "<(literal)"\"#,
        ] {
            for quoted in [false, true] {
                let mut scanner = WordPrefixScanner::new(quoted);
                for end in (0..=word.len()).filter(|&i| word.is_char_boundary(i)) {
                    let prefix = &word[..end];
                    assert_eq!(
                        scanner.scan(prefix),
                        scan_word_prefix_quote_state(prefix, quoted),
                        "prefix={prefix:?}, quoted={quoted}"
                    );
                }
            }
        }
    }

    #[test]
    fn skipped_child_fragments_restore_the_outer_assignment_context() {
        let word = r#"$(cat <(echo "${a=x}") ${b=y})"${c=z}"${d=w}"#;
        let mut scanner = WordPrefixScanner::new(false);
        for (fragment, expected) in [
            ("${a", (true, true)),
            ("${b", (false, true)),
            ("${c", (true, false)),
            ("${d", (false, false)),
        ] {
            let start = word.find(fragment).unwrap();
            assert_eq!(scanner.scan(&word[..start]), expected);
        }
        assert!(!word_has_assignment_fragment(
            r#"$(cat <(echo "${a=x}") ${b=y})"#
        ));
        assert!(word_has_assignment_fragment(word));
    }

    #[test]
    fn final_assignment_freezes_only_earlier_reads_with_a_literal_suffix() {
        let mut executor = crate::executor::Executor::new();
        executor.set_env("NIU_PREFIX", "");
        assert_eq!(
            executor.expand_case_word("${NIU_PREFIX:-d}/${NIU_PREFIX:=x}/${NIU_PREFIX:-d}-tail"),
            "d/x/x-tail"
        );
    }

    #[test]
    fn cs_span_in_plain_word() {
        let word = "A: $(printf '<%s> ' ${w=a\\ b}) | x";
        let start = word.find("${").unwrap();
        let (dq, cs) = scan_word_prefix_quote_state(&word[..start], false);
        assert!(cs, "plain-word CS body must be inside_cs, dq={dq}");
        assert!(!dq);
    }

    // rubash#3045: the in-double `"` arm used to clear in_double
    // without consuming the quote, so a `"..."` span inside a
    // `$(...)` body left in_double stuck true and its closing `)`
    // was swallowed — a fragment after the comsub read as inside_cs.
    #[test]
    fn cs_closes_after_quoted_span_in_comsub() {
        let word = "$(echo \"${v=x}\") ${w=y}";
        let after = word.find("${w").unwrap();
        let (dq, cs) = scan_word_prefix_quote_state(&word[..after], false);
        assert!(!cs, "body after a comsub with a quoted span is outer");
        assert!(!dq);
    }

    #[test]
    fn cs_span_in_quoted_word() {
        let word = format!(
            "{}{}",
            crate::executor::markers::STORAGE_WORD_PREFIX_STR,
            "A: $(printf '<%s> ' ${w=a\\ b}) | x"
        );
        let start = word.find("${").unwrap();
        let (dq, cs) = scan_word_prefix_quote_state(&word[..start], true);
        assert!(cs);
        assert!(!dq, "CS-local quoting, not the outer dquote");
    }

    #[test]
    fn direct_dquote_body() {
        let word = format!(
            "{}{}",
            crate::executor::markers::STORAGE_WORD_PREFIX_STR,
            "${v=a\\ b}"
        );
        let start = word.find("${").unwrap();
        let (dq, cs) = scan_word_prefix_quote_state(&word[..start], true);
        assert!(dq);
        assert!(!cs);
    }

    #[test]
    fn cs_closes_and_next_body_is_outer() {
        let word = format!(
            "{}{}",
            crate::executor::markers::STORAGE_WORD_PREFIX_STR,
            "A: $(f) ${v=a\\ b}"
        );
        let start = word.find("${").unwrap();
        let (dq, cs) = scan_word_prefix_quote_state(&word[..start], true);
        assert!(!cs, "body after the CS span is outer");
        assert!(dq);
    }

    // rubash#3045: `<(...)` / `>(...)` bodies run in a forked child
    // (GNU subst.c:6362 process_substitute, subst.c:6412 make_child
    // FORK_PROCSUB), so a `${v=...}` inside one is not a top-level
    // fragment of the enclosing word — same as `$(...)`.
    #[test]
    fn procsub_span_in_plain_word() {
        let word = "<(echo \"${v=leak}\" >/dev/null) ${w=x}";
        let leak = word.find("${v").unwrap();
        let (_, cs) = scan_word_prefix_quote_state(&word[..leak], false);
        assert!(cs, "procsub body must be inside_cs");
        let after = word.find("${w").unwrap();
        let (_, cs) = scan_word_prefix_quote_state(&word[..after], false);
        assert!(!cs, "body after the procsub span is outer");
    }

    #[test]
    fn procsub_output_span_in_plain_word() {
        let word = ">(tee \"${v=leak}\" >/dev/null) ${w=x}";
        let leak = word.find("${v").unwrap();
        let (_, cs) = scan_word_prefix_quote_state(&word[..leak], false);
        assert!(cs, "output procsub body must be inside_cs");
        let after = word.find("${w").unwrap();
        let (_, cs) = scan_word_prefix_quote_state(&word[..after], false);
        assert!(!cs, "body after the output procsub span is outer");
    }

    #[test]
    fn procsub_nested_in_comsub() {
        let word = "$(cat <(echo \"${v=leak}\")) ${w=x}";
        let leak = word.find("${v").unwrap();
        let (_, cs) = scan_word_prefix_quote_state(&word[..leak], false);
        assert!(cs, "procsub nested in comsub must be inside_cs");
        let after = word.find("${w").unwrap();
        let (_, cs) = scan_word_prefix_quote_state(&word[..after], false);
        assert!(!cs, "body after the nested spans is outer");
    }
}

mod secondary_assignment_tests {
    use super::super::*;

    #[test]
    fn only_eager_nested_targets_are_collected() {
        // GNU subst.c:10346-10438 expands a default word only if selected.
        for text in [
            "a",
            "x:=literal",
            "v:=${other:=later}",
            "a[${i}]",
            "x:-${n:=1}",
        ] {
            assert!(secondary_assignment_targets(&secondary_assignment_texts(text)).is_empty());
        }
        let eager = secondary_assignment_texts("a[${i:=1}]");
        assert_eq!(secondary_assignment_targets(&eager), ["i"]);
        assert_eq!(parameter_assignment_target("v=x:=y"), Some("v"));
    }
}

mod expw_default_subst_fastpath_tests {
    use super::super::*;
    use crate::lexer::tokenize;
    use crate::parser::parse;

    /// Compare `expand_braced_parameter_fragment_in_word` (new fast paths) against
    /// `expand_braced_parameter_word` (unmodified read-only reference path) on
    /// pure `${...}` expressions to guarantee byte-for-byte equivalence.
    fn assert_expw_equiv(setup: &str, exprs: &[&str]) {
        let mut ex = Executor::new();
        if !setup.is_empty() {
            let ast = parse(&tokenize(setup));
            ex.execute_ast(&ast).expect("setup");
        }
        for expr in exprs {
            let name = expr
                .strip_prefix("${")
                .and_then(|s| s.strip_suffix('}'))
                .expect("expr must be ${...}");
            let fast = ex
                .expand_braced_parameter_fragment_in_word(name, SubstitutionQuoteContext::Unquoted);
            let reference = ex.expand_braced_parameter_word(expr, name);
            assert_eq!(fast, reference, "mismatch on {expr} with setup={setup:?}");
        }
    }

    #[test]
    fn expw_len_subst_and_default_alt_fastpaths_match_reference() {
        let setup = r#"x="hello_world_foo_bar"; empty=""; slash="a/b/c""#;
        assert_expw_equiv(
            setup,
            &[
                "${#x}",
                "${#empty}",
                "${#unset_var}",
                "${x/world/WORLD}",
                "${x//_/--}",
                "${x/missing/X}",
                "${x/hello_}",
                "${x//_}",
                "${slash/b/X/Y}",
                "${x/world/a&b}",
                "${x/#hello/HI}",
                "${x/%bar/BAR}",
                "${x:-fallback}",
                "${empty:-fallback}",
                "${unset_var:-fallback}",
                "${empty-fallback}",
                "${unset_var-fallback}",
                "${x:+alt}",
                "${empty:+alt}",
                "${unset_var:+alt}",
                "${empty+alt}",
                "${unset_var+alt}",
            ],
        );
    }

    #[test]
    fn expw_fastpaths_respect_nocasematch_and_special_vars() {
        assert_expw_equiv(
            r#"shopt -s nocasematch; x="Hello_World""#,
            &["${x/hello/HI}", "${x//o/O}"],
        );
        assert_expw_equiv(
            r#"arr=(one two); declare -n ref=x; x="hello_world"; declare u"#,
            &["${#arr}", "${#ref}", "${#u}", "${ref/world/W}", "${u:-fb}"],
        );
    }
}
