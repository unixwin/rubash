use super::*;

#[test]
fn whole_word_arithmetic_body_admits_single_substitution() {
    // parse.y:3877 parse_matched_pair: closer is the first `))` that
    // zeroes the depth seeded by `$(` + the second `(`.
    assert_eq!(
        whole_word_arithmetic_substitution_body("$((1+1))"),
        Some("1+1")
    );
    assert_eq!(
        whole_word_arithmetic_substitution_body("$(( (1+2) ))"),
        Some(" (1+2) ")
    );
    assert_eq!(whole_word_arithmetic_substitution_body("1+1))"), None);
    assert_eq!(whole_word_arithmetic_substitution_body("$((1+1"), None);
}

#[test]
fn whole_word_arithmetic_body_rejects_early_closing_rubash376() {
    // rubash#376: the first `$((` closes at its own `))`; the trailing
    // material (separator + later `$((`/literal) is ordinary word text,
    // never part of the expression.
    assert_eq!(
        whole_word_arithmetic_substitution_body("$((1+1)):$((2+2))"),
        None
    );
    assert_eq!(
        whole_word_arithmetic_substitution_body("$((1+1)) $((2+2))"),
        None
    );
    assert_eq!(whole_word_arithmetic_substitution_body("$((1+1))x"), None);
    assert_eq!(
        whole_word_arithmetic_substitution_body("$((v)):$PATH"),
        None
    );
    // Balanced `))` INSIDE the body keeps the span open (depth counting).
    assert_eq!(
        whole_word_arithmetic_substitution_body("$(( (1+2) )):$((3+4))"),
        None
    );
}

#[test]
fn whole_word_arithmetic_body_quotes_and_escapes_are_opaque() {
    // parse.y:3999-4000 LEX_PASSNEXT, parse.y:4041-4046 push_delimiter:
    // quotes and backslash escapes keep their `)`s out of the count.
    assert_eq!(
        whole_word_arithmetic_substitution_body(r#"$((1")"+1))"#),
        Some(r#"1")"+1"#)
    );
    assert_eq!(
        whole_word_arithmetic_substitution_body(r"$((1\)+1))"),
        Some(r"1\)+1")
    );
    // A quoted `))` does not close; the real closer at the end does.
    assert_eq!(
        whole_word_arithmetic_substitution_body(r#"$(( '))' + 1 ))"#),
        Some(r#" '))' + 1 "#)
    );
}

#[test]
fn matching_parameter_brace_skips_escaped_closing_brace() {
    let input = "foo:-string \\\\\\}}";

    assert_eq!(matching_parameter_brace(input), Some(input.len() - 1));
    assert!(braced_parameter_spans_whole_word("${foo:-string \\\\\\}}"));
}

#[test]
fn matching_parameter_brace_closes_after_even_backslashes() {
    let input = "foo:-string \\\\}}";

    assert_eq!(matching_parameter_brace(input), Some(input.len() - 2));
}

#[test]
fn matching_parameter_brace_closes_at_first_brace_in_bracket_pattern() {
    // GNU parse.y P_FIRSTCLOSE: the first unquoted '}' closes, even
    // inside a bracket pattern.  The remaining `]}` is literal text.
    assert_eq!(matching_parameter_brace("o%[}]}"), Some(3));
}

#[test]
fn matching_parameter_brace_accepts_nested_array_subscript() {
    assert_eq!(matching_parameter_brace("A[${i}]}"), Some(7));
}

#[test]
fn matching_parameter_brace_skips_quoted_brace_in_patsub_replacement() {
    let single_quoted = "y//a/'${B}'}";
    assert_eq!(
        matching_parameter_brace_in_context(single_quoted, true, false),
        Some(single_quoted.len() - 1)
    );
    assert_eq!(
        matching_parameter_brace_in_context(single_quoted, false, false),
        Some(single_quoted.len() - 1)
    );
    let sq_brace = "y//a/'}'}";
    assert_eq!(
        matching_parameter_brace_in_context(sq_brace, true, false),
        Some(sq_brace.len() - 1)
    );
    let dq_brace = r#"y//a/"}"}"#;
    assert_eq!(
        matching_parameter_brace_in_context(dq_brace, true, false),
        Some(dq_brace.len() - 1)
    );
}

#[test]
fn matching_parameter_brace_plain_body_fast_arm_matches_scanner() {
    // The inert-prefix fast arm returns the first `}`; every one of
    // these has no byte that GNU's extract_dollar_brace_string
    // (subst.c:1825) reacts to before the closer, so the first `}` is
    // the terminator under all quote/POSIX settings.
    assert_eq!(matching_parameter_brace("s}"), Some(1));
    assert_eq!(matching_parameter_brace("s:5:10}"), Some(6));
    assert_eq!(matching_parameter_brace("s//a/X}"), Some(6));
    assert_eq!(matching_parameter_brace("s#abc}"), Some(5));
    assert_eq!(matching_parameter_brace("s%%x*z}"), Some(6));
    assert_eq!(matching_parameter_brace("#s}"), Some(2));
    assert_eq!(matching_parameter_brace("s^^}"), Some(3));
    assert_eq!(matching_parameter_brace("u:-dflt}"), Some(7));
    assert_eq!(matching_parameter_brace("s: -5}"), Some(5));
    // A `}` that a special byte could hide/nest stays on the slow arm.
    assert_eq!(matching_parameter_brace("s:-'a'}"), Some(6));
    assert_eq!(matching_parameter_brace("s:-${x}}"), Some(7));
    // An escaped `}` is not a terminator (slow arm keeps the escape).
    assert_eq!(matching_parameter_brace(r"s:-a\}"), None);
}

#[test]
fn encoded_backslash_does_not_split_escaped_slash_pattern() {
    assert_eq!(
        parse_parameter_replacement(&format!(
            "{}{}{}",
            "v/b",
            crate::executor::markers::DATA_BACKSLASH_STR,
            "//x"
        )),
        Some((
            "v",
            format!("{}{}/", "b", crate::executor::markers::DATA_BACKSLASH_STR).as_str(),
            "x",
            false
        ))
    );
}

#[test]
fn global_replacement_accepts_slash_at_pattern_start() {
    assert_eq!(
        parse_parameter_replacement("v////-"),
        Some(("v", "/", "-", true))
    );
    assert_eq!(
        parse_parameter_replacement("v///r/-"),
        Some(("v", "/r", "-", true))
    );
}

#[test]
fn slash_after_another_operator_is_not_substitution() {
    // subst.c:9805-9880: `/` is the substitution separator only when it
    // terminates the name extract; `${v#"$x/"}` is prefix removal.
    assert_eq!(parse_parameter_replacement("y#\"$Z/\""), None);
    assert_eq!(parse_parameter_replacement("v%a/b"), None);
    assert_eq!(parse_parameter_replacement("v:1:2"), None);
    assert_eq!(parse_parameter_replacement("v=x/y"), None);
}

#[test]
fn separator_skips_quoted_and_nested_slashes() {
    // subst.c:2199 skip_to_delim + subst.c:9408: quotes, backquotes,
    // $(...)/${...} and process substitutions are skipped as units.
    assert_eq!(
        parse_parameter_replacement("v/a'/'c/X"),
        Some(("v", "a'/'c", "X", false))
    );
    assert_eq!(
        parse_parameter_replacement("v/a\"/\"b/Z"),
        Some(("v", "a\"/\"b", "Z", false))
    );
    assert_eq!(
        parse_parameter_replacement("w/$(x/y)/r"),
        Some(("w", "$(x/y)", "r", false))
    );
    assert_eq!(
        parse_parameter_replacement("w/`x/y`/r"),
        Some(("w", "`x/y`", "r", false))
    );
    assert_eq!(
        parse_parameter_replacement("w/${n/y}/r"),
        Some(("w", "${n/y}", "r", false))
    );
}

#[test]
fn single_char_special_parameter_names() {
    // subst.c:9815-9821 / 9837-9862: `@` alone, and `-`/`?`/`#` plus
    // name text up to the next terminator, are valid patsub names.
    assert_eq!(
        parse_parameter_replacement("@/a/b"),
        Some(("@", "a", "b", false))
    );
    assert_eq!(
        parse_parameter_replacement("#/x/y"),
        Some(("#", "x", "y", false))
    );
    assert_eq!(
        parse_parameter_replacement("?/x/y"),
        Some(("?", "x", "y", false))
    );
    assert_eq!(
        parse_parameter_replacement("-/x/y"),
        Some(("-", "x", "y", false))
    );
    assert_eq!(
        parse_parameter_replacement("1/a/b"),
        Some(("1", "a", "b", false))
    );
}

#[test]
fn substring_byte_mode_indexes_in_bytes() {
    assert_eq!(parameter_substring_bytes("abcdef", 1, Some(3)), "bcd");
    assert_eq!(parameter_substring_bytes("abcdef", -2, None), "ef");
    assert_eq!(parameter_substring_bytes("abcdef", 0, Some(-2)), "abcd");
    assert_eq!(parameter_substring_bytes("abcdef", 6, None), "");
    assert_eq!(parameter_substring_bytes("abcdef", 9, None), "");
}

#[test]
fn substring_byte_mode_cuts_mid_sequence() {
    // A 3-byte character sequence: cutting two bytes must land mid-way
    // through the first character rather than back off to a boundary.
    let value = "ಇಳಿಕೆ";
    let byte_total = value.len();
    let cut = parameter_substring_bytes(value, 0, Some(2));
    assert_eq!(
        crate::executor::substitution_metadata::shell_text_to_raw_bytes(&cut),
        value.as_bytes()[..2].to_vec(),
    );
    let whole = parameter_substring_bytes(value, 0, Some(byte_total as isize));
    assert_eq!(
        crate::executor::substitution_metadata::shell_text_to_raw_bytes(&whole),
        value.as_bytes().to_vec(),
    );
    let past_end = parameter_substring_bytes(value, 1, Some(byte_total as isize));
    assert_eq!(
        crate::executor::substitution_metadata::shell_text_to_raw_bytes(&past_end),
        value.as_bytes()[1..].to_vec(),
    );
}
