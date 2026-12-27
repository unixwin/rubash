//! expw dossier unit pins: each word-expansion fast path (H2..H7) must
//! answer exactly what the general path it skips would answer. These are
//! equivalence guards — they pass before and after the patch in spirit,
//! and compile only against the patched helpers. The fail-first pins
//! (allocation budgets) live in tests/expw_alloc_pins.rs.

use crate::executor::command_prepare::{
    ctlesc_transparent_procsub_opener, is_quoted_literal_word, raw_word_is_quoted,
};
use crate::executor::expand_braced_indices::parameter_char_length;
use crate::executor::glob::{pathname_expand_word, pathname_word_may_glob, PathnameExpansion};
use crate::executor::markers::CTLESC;
use crate::executor::parameter_ops::{
    matching_parameter_brace_in_context, matching_parameter_brace_slow, parameter_substring,
    whole_word_arithmetic_substitution_body,
};

/// Deterministic word corpus over the bytes every fast path reacts to.
fn corpus(alphabet: &[char], max_len: usize, limit: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut frontier = vec![String::new()];
    for _ in 0..max_len {
        let mut next = Vec::new();
        for prefix in &frontier {
            for &ch in alphabet {
                let mut word = prefix.clone();
                word.push(ch);
                next.push(word);
            }
        }
        out.extend(next.iter().cloned());
        frontier = next;
        if out.len() >= limit {
            break;
        }
    }
    out.truncate(limit);
    out
}

/// H2: the `((` byte gate never changes the verdict.
#[test]
fn h2_dollar_double_paren_gate_is_exact() {
    for word in corpus(&['(', ')', 'x', '1', '+', ' ', '"', '\''], 6, 60_000) {
        let gated = crate::lexer::dollar_double_paren_is_arithmetic(&word);
        if !word.starts_with("((") {
            assert!(!gated, "{word:?} has no (( prefix");
        }
    }
    assert!(crate::lexer::dollar_double_paren_is_arithmetic("((1+2))"));
    assert!(!crate::lexer::dollar_double_paren_is_arithmetic(
        "((echo hi) 2>&1)"
    ));
    assert!(!crate::lexer::dollar_double_paren_is_arithmetic(" b c d"));
}

#[test]
fn h2_whole_word_arithmetic_body() {
    assert_eq!(
        whole_word_arithmetic_substitution_body("$((i+1))"),
        Some("i+1")
    );
    assert_eq!(
        whole_word_arithmetic_substitution_body("$((echo hi) 2>&1)"),
        None
    );
    assert_eq!(whole_word_arithmetic_substitution_body("a b c d e f"), None);
    assert_eq!(whole_word_arithmetic_substitution_body("$(echo)"), None);
    assert_eq!(whole_word_arithmetic_substitution_body(""), None);
}

/// H3: identical to `value.replace(CTLESC, "")` + `contains("<(")` /
/// `contains(">(")` over a corpus that interleaves CTLESC everywhere.
#[test]
fn h3_ctlesc_transparent_opener_matches_replace_form() {
    let alphabet = ['<', '>', '(', ')', CTLESC, 'a', '\\'];
    for value in corpus(&alphabet, 6, 150_000) {
        let stripped = value.replace(CTLESC, "");
        let expected = stripped.contains("<(") || stripped.contains(">(");
        assert_eq!(
            ctlesc_transparent_procsub_opener(&value),
            expected,
            "{value:?}"
        );
    }
}

/// H4: `pathname_word_may_glob == false` implies `NoMatch` from the real
/// gated pipeline (with the default option set and with every glob
/// option on), so the caller may skip building the fd list.
#[test]
fn h4_glob_pre_admission_is_sound() {
    let cwd = std::env::temp_dir();
    let mut quiet: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut loud = quiet.clone();
    // Every glob-relevant shopt on (the serialized shopt state, see
    // builtins/shopt.rs SHOPT_STATE / state_contains).
    loud.insert(
        "__RUBASH_SHOPT_STATE".to_string(),
        [
            "nullglob",
            "failglob",
            "dotglob",
            "globstar",
            "extglob",
            "nocaseglob",
        ]
        .join(crate::executor::markers::DATA_DOLLAR_STR),
    );
    quiet.insert("IFS".to_string(), " \t\n".to_string());
    let alphabet = [
        'a', '.', '/', '*', '?', '[', ']', '(', '+', '@', '!', '-', '\\', CTLESC,
    ];
    for word in corpus(&alphabet, 4, 50_000) {
        if pathname_word_may_glob(&word) {
            continue;
        }
        for env in [&quiet, &loud] {
            assert!(
                matches!(
                    pathname_expand_word(&word, env, &cwd, &[]),
                    PathnameExpansion::NoMatch
                ),
                "{word:?} was declined by the pre-admission but globbed"
            );
        }
    }
    assert!(!pathname_word_may_glob(""));
    assert!(!pathname_word_may_glob("alpha.beta/gamma"));
    assert!(pathname_word_may_glob("*.txt"));
    assert!(pathname_word_may_glob("a[1]"));
    assert!(pathname_word_may_glob("@(x)"));
}

/// H5: ASCII length is the byte length.
#[test]
fn h5_ascii_char_length() {
    for word in corpus(&['a', ' ', '\u{1}', '~', '\u{7f}'], 5, 5_000) {
        assert_eq!(parameter_char_length(&word), word.len(), "{word:?}");
    }
}

/// H5: the printable-ASCII substring fast path agrees with a direct
/// character-indexed reference over every offset/length in range.
#[test]
fn h5_ascii_substring_matches_reference() {
    fn reference(value: &str, offset: isize, length: Option<isize>) -> String {
        let chars: Vec<char> = value.chars().collect();
        let count = chars.len();
        let start = if offset < 0 {
            match count.checked_sub(offset.unsigned_abs()) {
                Some(start) => start,
                None => return String::new(),
            }
        } else {
            let start = offset as usize;
            if start > count {
                return String::new();
            }
            start
        };
        let take = match length {
            Some(length) if length < 0 => (count - start).saturating_sub(length.unsigned_abs()),
            Some(length) => length as usize,
            None => usize::MAX,
        };
        let end = start.saturating_add(take).min(count);
        chars[start..end].iter().collect()
    }
    for value in ["", "a", "abcdefgh", "alpha:beta:gamma:delta", "x y~z"] {
        for offset in -12isize..=12 {
            assert_eq!(
                parameter_substring(value, offset, None),
                reference(value, offset, None),
                "{value:?} {offset}"
            );
            for length in -12isize..=12 {
                assert_eq!(
                    parameter_substring(value, offset, Some(length)),
                    reference(value, offset, Some(length)),
                    "{value:?} {offset} {length}"
                );
            }
        }
    }
}

/// H6: the first-reactive-byte shortcut on fixed shapes (the general
/// walk's verdicts, recorded from the pre-patch implementation).
#[test]
fn h6_raw_word_is_quoted_table() {
    let cases: &[(&str, bool)] = &[
        ("abc", false),
        ("\"a b\"", true),
        ("'a b'", true),
        ("a\"b\"", true),
        ("\\\"x", false),
        ("\\\"x\"y\"", true),
        ("$v", false),
        ("$v\"x\"", true),
        ("${v:-\"x\"}", false),
        ("$(echo \"x\")", false),
        ("`echo \"x\"`", false),
        ("$'a\\tb'", false),
        ("$'a'\"b\"", true),
        ("$\"loc\"", true),
        ("\\\\", false),
    ];
    for (raw, expected) in cases {
        assert_eq!(raw_word_is_quoted(Some(raw)), *expected, "{raw:?}");
    }
    assert!(!raw_word_is_quoted(None));
}

/// H7: the memoized close scan equals a fresh scan in every context,
/// including on the second (cache-hit) call.
#[test]
fn h7_brace_scan_memo_matches_fresh_scan() {
    let alphabet = ['a', '}', '{', '$', '[', ']', '\'', '"', '\\', ':', '-'];
    let words = corpus(&alphabet, 5, 120_000);
    for round in 0..2 {
        for word in &words {
            for (outer, posix) in [(false, false), (true, false), (false, true), (true, true)] {
                assert_eq!(
                    matching_parameter_brace_in_context(word, outer, posix),
                    matching_parameter_brace_slow(word, outer, posix),
                    "round {round}: {word:?} outer={outer} posix={posix}"
                );
            }
        }
    }
}

/// H10: the quoted-literal admission accepts only inert characters
/// inside balanced quote delimiters, and only when the cooked word is
/// exactly the raw word with its delimiters removed.
#[test]
fn h10_quoted_literal_admission_table() {
    let cases: &[(&str, &str, bool)] = &[
        ("\"a b c\"", "a b c", true),
        ("'p  q'", "p  q", true),
        ("a\"b c\"d", "ab cd", true),
        ("\"x\"'y'", "xy", true),
        // a dequoted `-n` matches; the lexer's real cooked form carries
        // a CTLESC and declines (see quoted_literal_fast_path_matches_pipeline)
        ("\"-n\"", "-n", true),
        ("\"-n\"", "\u{11}-n", false),
        ("\"1,2:3/4%5\"", "1,2:3/4%5", true),
        ("\"a+b\"", "a+b", false),
        // plain words belong to the unquoted literal path
        ("abc", "abc", false),
        // empty quoted words are quoted nulls
        ("\"\"", "", false),
        ("''", "", false),
        // expansion, escape, glob, brace, tilde, assignment, subscript
        ("\"$v\"", "$v", false),
        ("\"a\\b\"", "a\\b", false),
        ("\"`x`\"", "`x`", false),
        ("\"*\"", "*", false),
        ("\"a?\"", "a?", false),
        ("\"[a]\"", "[a]", false),
        ("\"{a,b}\"", "{a,b}", false),
        ("\"~/x\"", "~/x", false),
        ("\"a=b\"", "a=b", false),
        ("\"@(x)\"", "@(x)", false),
        ("\"<(x)\"", "<(x)", false),
        ("\"a\tb\"", "a\tb", false),
        // a quote character as data declines
        ("\"it's\"", "it's", false),
        ("'a\"b'", "a\"b", false),
        // unbalanced, or a cooked word that differs (lexer markers)
        ("\"abc", "abc", false),
        ("\"abc\"", "ab", false),
        ("\"abc\"", "abcd", false),
        ("\"x*y\"", "x\u{11}*y", false),
    ];
    for (raw, word, expected) in cases {
        assert_eq!(
            is_quoted_literal_word(raw, word),
            *expected,
            "raw={raw:?} word={word:?}"
        );
    }
}
