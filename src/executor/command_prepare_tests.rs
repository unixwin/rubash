use super::mark_literal_ifs_chars;
use super::materialize_expanded_command_word;
use super::segment_alternate_raw;
use super::AlternatePiece;
use super::{ifs_literal_marks_possible, mark_quoted_ifs_from_raw, raw_has_ifs_quote_bytes};

#[test]
fn materializes_payload_at_single_boundary() {
    // The payload introducer is the registry-zone sentinel U+E319
    // (rubash#840): <sentinel><hex><hex>`;` decodes to the byte.
    assert_eq!(
        materialize_expanded_command_word(&format!(
            "prefix{}41;suffix",
            crate::executor::markers::COMSUB_PAYLOAD_SENTINEL
        )),
        "prefixAsuffix"
    );
}

/// rubash#840 divergence 2: the retired ASCII `__RUBASH_CSB1_<hex>;`
/// form is plain typeable text — a typed lookalike is user data and
/// passes this boundary verbatim where GNU prints it literally.
#[test]
fn typed_ascii_lookalike_passes_verbatim() {
    assert_eq!(
        materialize_expanded_command_word("prefix__RUBASH_CSB1_41;suffix"),
        "prefix__RUBASH_CSB1_41;suffix"
    );
}

#[test]
fn leaves_ordinary_command_word_bytes_unchanged() {
    assert_eq!(
        materialize_expanded_command_word(&format!(
            "{}{}{}",
            "plain",
            crate::executor::markers::PROTECTED_BACKSLASH_STR,
            "word"
        )),
        "plain\\word"
    );
}

#[test]
fn materializes_pathname_marker_before_payload_decode() {
    assert_eq!(
        materialize_expanded_command_word(&format!(
            "{}{}{}{}",
            "prefix",
            crate::executor::markers::PROTECTED_BACKSLASH_STR,
            crate::executor::markers::COMSUB_PAYLOAD_SENTINEL,
            "41;suffix"
        )),
        "prefix\\Asuffix"
    );
}

/// rubash#416/#417: the DATA_DOLLAR carrier (U+001F) in a COOKED word is
/// the transport of a quoted `$`; the brace-group detector must skip the
/// body it opens exactly like a literal `${...}` (GNU braces.c:679-680
/// brace_gobbler "treat ${...} like an escaped brace"). A false positive
/// made expand_braces_with_optional_raw run remove_shell_quotes over
/// cooked DATA and eat backslashes: the cooked form of the single-quoted
/// word `a\nb${VAR}c` lost its backslash and reached sed as `anb...`.
#[test]
fn word_contains_brace_group_skips_data_dollar_carrier_bodies() {
    use super::word_contains_brace_group;
    use crate::executor::markers::DATA_DOLLAR;
    // Cooked single-quoted `a\nb${VAR}c`: the carrier-opened body is
    // parameter text, so the word carries NO brace group.
    let cooked = format!("a\\nb{DATA_DOLLAR}{{VAR}}c");
    assert!(!word_contains_brace_group(&cooked));
    // ...and the real brace group in the same word is still detected.
    assert!(word_contains_brace_group(&format!("{cooked}{{a,b}}")));
    // Literal `${` keeps its skip; a plain `{a,b}` is a real group.
    assert!(!word_contains_brace_group("${VAR}"));
    assert!(word_contains_brace_group("{a,b}"));
}

/// rubash#607 literal fast-path contract: for every admitted shape the
/// fast output must equal the real pipeline output field-for-field
/// (compared via Debug rendering — deliberately sensitive), and every
/// excluded shape must fall through. This is the anti-rot pin: any
/// future pipeline special-casing, new struct field with expansion
/// semantics, or admission bug fails here instead of shipping a silent
/// divergence. (Behavioral equivalence across the whole suite is also
/// covered by the serial failure-set gate.)
#[test]
fn literal_fast_path_matches_pipeline() {
    use super::Executor;
    let mut executor = Executor::new();
    // Admitted: plain builtins, externals, paths, punctuation words.
    for word in [
        ":",
        "true",
        "false",
        "pwd",
        "ls",
        "x",
        "a-b_c.d,e:f@g%h+i/j",
        "-",
        "--",
        "declare",
        "unset",
        "export",
    ] {
        let node = single_word_node(word).expect("one command");
        let fast = Executor::try_expand_literal_command(&node)
            .unwrap_or_else(|| panic!("{word:?} should admit"));
        let slow = executor
            .expand_command_words(&node)
            .unwrap_or_else(|_| panic!("{word:?} pipeline failed"));
        assert_eq!(
            format!("{fast:?}"),
            format!("{slow:?}"),
            "fast/slow divergence on {word:?}"
        );
    }
    // Excluded: expansion-error shapes, dispatch verbs, non-literals.
    for word in ["[", "[[", "command", "eval", "*", "$x", "a b"] {
        let node = single_word_node(word).expect("one command");
        assert!(
            Executor::try_expand_literal_command(&node).is_none(),
            "{word:?} should fall through"
        );
    }
    assert!(single_word_node("").is_none());
    // Structured nodes never admit, however literal the word looks.
    for src in [": >out", "x=1", "echo hi", "a[0]=v"] {
        let tokens = crate::lexer::tokenize(src);
        let ast = crate::parser::parse(&tokens);
        let node = &ast.commands[0];
        assert!(
            Executor::try_expand_literal_command(node).is_none(),
            "{src:?} should fall through"
        );
    }
}

/// Literal-word fast-path admission contract (fix/literal-word-expand):
/// every admitted shape must expand to itself through both entries
/// (expand_word_mut in both quote contexts, and the full
/// expand_command_words pipeline on `[ 1 -eq 2 ]`-shaped commands),
/// and every excluded shape must fall through. Anti-rot pin:
/// widening the whitelist without updating this test ships a silent
/// divergence (behavioral equivalence across the suite is also covered
/// by the serial failure-set gate).
#[test]
fn literal_word_fast_path_admission() {
    use crate::executor::assignment_helpers::is_expand_fast_literal_word;
    // Admitted: the single-byte test operators plus the pre-existing
    // alnum/punctuation class.
    for word in [
        "[",
        "]",
        "=",
        "1",
        "2",
        "-eq",
        "-n",
        "--",
        "true",
        ":",
        "a-b_c.d,e:f@g%h+i/j",
    ] {
        assert!(is_expand_fast_literal_word(word), "{word:?} should admit");
    }
    // Excluded: empty, and any byte with expansion meaning. Longer
    // words carrying `[`/`]`/`=` keep the slow path (glob, subscript,
    // and assignment arms own those shapes).
    for word in [
        "", "$x", "$@", "${x}", "`x`", "$(x)", "$((1+1))", "'a'", "\"a\"", "a\\b", "a b", "a=b",
        "[a]", "a]", "~", "~/x", "*", "?", "{a,b}", "a(b)", "a<b", "a|b", "a;b", "a&b", "a#b",
        "a!b", "\u{00e9}",
    ] {
        assert!(
            !is_expand_fast_literal_word(word),
            "{word:?} should fall through"
        );
    }
}

#[test]
fn literal_word_fast_path_expands_to_itself() {
    use super::Executor;
    use crate::executor::substitution_metadata::SubstitutionQuoteContext;
    let mut executor = Executor::new();
    for word in ["[", "]", "=", "1", "-eq", "2", "-n", "--", "true"] {
        assert_eq!(executor.expand_word_mut(word), word);
        assert_eq!(
            executor.expand_word_mut_with_context(word, SubstitutionQuoteContext::Unquoted),
            word,
            "{word:?} unquoted"
        );
        assert_eq!(
            executor.expand_word_mut_with_context(word, SubstitutionQuoteContext::DoubleQuoted),
            word,
            "{word:?} double-quoted"
        );
    }
    // The `[ ... ]` hot shape goes through the full per-word pipeline
    // and comes out byte-identical.
    for src in ["[ 1 -eq 2 ]", "[ x = y ]", "[ -n foo ]", "[ 1 = 1 ]"] {
        let tokens = crate::lexer::tokenize(src);
        let ast = crate::parser::parse(&tokens);
        let expanded = executor
            .expand_command_words(&ast.commands[0])
            .expect("pipeline failed");
        let expected: Vec<String> = src.split_whitespace().map(str::to_string).collect();
        assert_eq!(expanded.words, expected, "pipeline changed {src:?}");
    }
}

/// The `[ 1 -eq 2 ]` hot shape must actually REACH the per-word fast
/// path: admission needs raw == word, no quotes, and no process
/// substitutions alongside the predicate. A future lexer/parser change
/// that decorates these tokens would silently reroute them to the slow
/// path with no behavioral test failing — pin the routing here.
#[test]
fn test_hot_shape_takes_literal_fast_path() {
    use crate::executor::assignment_helpers::is_expand_fast_literal_word;
    let src = "[ 1 -eq 2 ]";
    let tokens = crate::lexer::tokenize(src);
    let ast = crate::parser::parse(&tokens);
    let cmd = &ast.commands[0];
    assert_eq!(cmd.words, vec!["[", "1", "-eq", "2", "]"]);
    assert!(cmd.process_substitutions.is_empty());
    for (index, word) in cmd.words.iter().enumerate() {
        let raw = cmd
            .word_metadata
            .get(index)
            .map(|metadata| metadata.raw.as_str());
        assert_eq!(raw, Some(word.as_str()), "word {word:?} raw changed");
        assert!(
            is_expand_fast_literal_word(word),
            "hot-shape word {word:?} no longer admitted"
        );
    }
}

/// `[ $VAR -op N ]` variable-operand fast path: admission (shape,
/// operator, raw == word, scalar canonical binding) and construction
/// identical to the slow pipeline. Every doubt shape declines —
/// quoting, braces, positionals, unset/non-canonical/splittable
/// values, arrays, namerefs, string operators, wrong arity — so GNU
/// diagnostics (`integer expected`, `too many arguments`, `unary
/// operator expected`) keep coming from the real pipeline.
#[test]
fn test_var_int_fast_path_admits_and_constructs() {
    use super::Executor;
    let mut executor = Executor::new();
    executor
        .shell_state
        .env_vars
        .insert("TVI_I".into(), "5".into());
    executor
        .shell_state
        .env_vars
        .insert("TVI_N".into(), "-3".into());
    executor
        .shell_state
        .env_vars
        .insert("TVI_PLUS".into(), "+12".into());
    executor
        .shell_state
        .env_vars
        .insert("TVI_PAD".into(), "007".into());
    executor
        .shell_state
        .env_vars
        .insert("TVI_SP".into(), "1 2".into());
    executor
        .shell_state
        .env_vars
        .insert("TVI_EMPTY".into(), String::new());
    executor
        .shell_state
        .env_vars
        .insert("TVI_A".into(), "5".into());
    crate::executor::mark_env_name(
        &mut executor.shell_state.env_vars,
        crate::executor::types::ARRAY_VARS,
        "TVI_A",
    );
    executor
        .shell_state
        .env_vars
        .insert("TVI_REF".into(), "TVI_I".into());
    crate::executor::mark_env_name(
        &mut executor.shell_state.env_vars,
        crate::executor::types::NAMEREF_VARS,
        "TVI_REF",
    );
    // (source, expected expanded words)
    for (src, expected) in [
        ("[ $TVI_I -lt 15000 ]", vec!["[", "5", "-lt", "15000", "]"]),
        ("[ 1 -lt $TVI_I ]", vec!["[", "1", "-lt", "5", "]"]),
        ("[ $TVI_I -eq $TVI_N ]", vec!["[", "5", "-eq", "-3", "]"]),
        ("test $TVI_I -ge 5", vec!["test", "5", "-ge", "5"]),
        ("[ $TVI_I -ne 6 ]", vec!["[", "5", "-ne", "6", "]"]),
        ("[ $TVI_I -le 5 ]", vec!["[", "5", "-le", "5", "]"]),
        ("[ $TVI_I -gt 4 ]", vec!["[", "5", "-gt", "4", "]"]),
    ] {
        let tokens = crate::lexer::tokenize(src);
        let ast = crate::parser::parse(&tokens);
        assert_eq!(ast.commands.len(), 1, "{src:?} parses to one command");
        let cmd = &ast.commands[0];
        let Some(expanded) = executor.try_expand_test_var_int_command(cmd) else {
            panic!("{src:?} declined (words={:?})", cmd.words);
        };
        let expected: Vec<String> = expected.into_iter().map(str::to_string).collect();
        assert_eq!(expanded.words, expected, "{src:?} words changed");
        // The live pipeline must agree field-for-field — a future
        // CommandNode field with expansion semantics fails here
        // instead of shipping a divergence.
        let piped = executor.expand_command_words(cmd).expect("pipeline failed");
        assert_eq!(
            format!("{expanded:?}"),
            format!("{piped:?}"),
            "{src:?} fast != pipeline node"
        );
    }
    // Declined shapes keep the slow path (admission unchanged).
    for src in [
        "[ \"$TVI_I\" -lt 15000 ]",
        "[ ${TVI_I} -lt 15000 ]",
        "[ $1 -lt 15000 ]",
        "[ $@ -lt 15000 ]",
        "[ $TVI_UNSET -lt 15000 ]",
        "[ $TVI_PLUS -lt 15000 ]",
        "[ $TVI_PAD -lt 15000 ]",
        "[ $TVI_SP -lt 15000 ]",
        "[ $TVI_EMPTY -lt 15000 ]",
        "[ $TVI_A -lt 15000 ]",
        "[ $TVI_REF -lt 15000 ]",
        "[ $TVI_I = 5 ]",
        "[ $TVI_I -lt ]",
        "[ $TVI_I -lt 1 2 ]",
        "[[ $TVI_I -lt 15000 ]]",
        "[ $TVI_I -lt 15000",
    ] {
        let tokens = crate::lexer::tokenize(src);
        let ast = crate::parser::parse(&tokens);
        if ast.commands.len() != 1 {
            continue;
        }
        let cmd = &ast.commands[0];
        assert!(
            executor.try_expand_test_var_int_command(cmd).is_none(),
            "{src:?} admitted (words={:?})",
            cmd.words
        );
    }
}

/// Whole-word `$(( ... ))` argument fast path (`f $(( $1 - 1 ))`):
/// admission (side-effect-free integer grammar over `$1`..`$9`
/// positionals holding canonical non-negative decimals) and construction
/// identical to the slow pipeline. Every doubt shape declines.
#[test]
fn arith_arg_fast_path_admits_and_constructs() {
    use super::Executor;
    let mut executor = Executor::new();
    executor.shell_state.positional_params = vec![
        "10".to_string(),
        "3".to_string(),
        "-4".to_string(),
        "007".to_string(),
        "x=5".to_string(),
        String::new(),
    ];
    // A digit in IFS disables the fast path. None of these results contain 8,
    // so the slow path still has the same field boundaries.
    let mut slow = Executor::new();
    slow.shell_state.positional_params = executor.shell_state.positional_params.clone();
    slow.shell_state.env_vars.insert("IFS".into(), "8".into());
    for (src, expected) in [
        ("f $(( $1 - 1 ))", vec!["f", "9"]),
        ("f $(( $1 * $2 + 1 ))", vec!["f", "31"]),
        ("f a $(( $1 / $2 )) b", vec!["f", "a", "3", "b"]),
        ("f $(( 2 - 5 ))", vec!["f", "-3"]),
        ("f $(( $1 > $2 ? 1 : 0 ))", vec!["f", "1"]),
        ("f $(( $1 % $2 )) $(( $2 << 2 ))", vec!["f", "1", "12"]),
    ] {
        let tokens = crate::lexer::tokenize(src);
        let ast = crate::parser::parse(&tokens);
        assert_eq!(ast.commands.len(), 1, "{src:?} parses to one command");
        let cmd = &ast.commands[0];
        let Some(expanded) = executor.try_expand_arith_arg_command(cmd) else {
            panic!("{src:?} declined (words={:?})", cmd.words);
        };
        let expected: Vec<String> = expected.into_iter().map(str::to_string).collect();
        assert_eq!(expanded.words, expected, "{src:?} words changed");
        assert!(slow.try_expand_arith_arg_command(cmd).is_none(), "{src:?}");
        let piped = slow.expand_command_words(cmd).expect("pipeline failed");
        assert_eq!(
            expanded.words, piped.words,
            "{src:?} fast words != pipeline words"
        );
    }
    // Declined shapes keep the slow path (admission unchanged).
    for src in [
        "f \"$(( $1 - 1 ))\"",
        "f $(( $3 + 1 ))",
        "f $(( $4 + 1 ))",
        "f $(( $5 + 1 ))",
        "f $(( $6 + 1 ))",
        "f $(( $7 + 1 ))",
        "f $(( $1 / 0 ))",
        "f $(( x + 1 ))",
        "f $(( $x + 1 ))",
        "f $(( i++ ))",
        "f $(( i = 3 ))",
        "f $(( 1 == 1 ))",
        "f $(( 3--1 ))",
        "f $(( (1 + 2) ))",
        "f $(( ))",
        "f $(( 1 + 1 )) $x",
        "f $(( $1 - 1 ))$x",
        "f $(( 1 + 1 )) > out",
        "FOO=1 f $(( 1 + 1 ))",
        "eval $(( 1 + 1 ))",
        "declare $(( 1 + 1 ))",
        "$(( 1 + 1 ))",
        "f $(( ${1} - 1 ))",
    ] {
        let tokens = crate::lexer::tokenize(src);
        let ast = crate::parser::parse(&tokens);
        if ast.commands.len() != 1 {
            continue;
        }
        let cmd = &ast.commands[0];
        assert!(
            executor.try_expand_arith_arg_command(cmd).is_none(),
            "{src:?} admitted (words={:?})",
            cmd.words
        );
    }
    // A digit or `-` in IFS can split the numeric result: decline.
    executor
        .shell_state
        .env_vars
        .insert("IFS".into(), "1".into());
    let tokens = crate::lexer::tokenize("f $(( $1 - 1 ))");
    let ast = crate::parser::parse(&tokens);
    assert!(
        executor
            .try_expand_arith_arg_command(&ast.commands[0])
            .is_none(),
        "digit IFS admitted"
    );
}

/// Proof pin for the ARRAYREF-marks argument in
/// `try_expand_literal_words_command`: no word the shared whitelist
/// admits can ever satisfy `split_assignment_word` (leading-word skip)
/// or `valid_array_reference` (operand marks). Exhaustive over every
/// 1- and 2-byte string drawn from the whitelist's own byte set plus
/// the bracket/equals bytes, so a future whitelist widening that
/// admits a reference-shaped word fails here instead of silently
/// breaking the fast path's no-marks premise.
#[test]
fn literal_words_carry_no_arrayref_marks() {
    use crate::executor::assignment_helpers::is_expand_fast_literal_word;
    use crate::executor::assignment_helpers::split_assignment_word;
    let mut bytes: Vec<u8> = Vec::new();
    bytes.extend(b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789");
    bytes.extend(b"_.,:@%+-/[]=");
    let check = |word: &str| {
        if is_expand_fast_literal_word(word) {
            assert!(
                split_assignment_word(word).is_none(),
                "{word:?} splits as assignment"
            );
            assert!(
                !crate::builtins::arrayref::valid_array_reference(word, false, false, false),
                "{word:?} is a valid array reference"
            );
            assert!(
                !crate::builtins::arrayref::valid_array_reference(word, true, false, false),
                "{word:?} is a valid array reference (noexpand)"
            );
        }
    };
    for &b in &bytes {
        check(std::str::from_utf8(&[b]).unwrap());
    }
    for &a in &bytes {
        for &b in &bytes {
            check(std::str::from_utf8(&[a, b]).unwrap());
        }
    }
    // Documented singletons and near-miss shapes.
    for word in [
        "[", "]", "=", "==", "[a]", "a]", "a=b", "a[", "[", "]]", "a[0]",
    ] {
        if is_expand_fast_literal_word(word) {
            check(word);
        }
    }
}

fn single_word_node(word: &str) -> Option<crate::parser::CommandNode> {
    let tokens = crate::lexer::tokenize(word);
    let ast = crate::parser::parse(&tokens);
    if ast.commands.len() != 1 {
        return None;
    }
    ast.commands.into_iter().next()
}

/// Multi-word twin of `test_hot_shape_takes_literal_fast_path`: the
/// command-level fast path must admit exactly the all-literal shapes
/// and construct the same node the slow pipeline would. Admission is
/// pinned per word (raw == word, shared whitelist); construction is
/// pinned field-for-field (words clone, metadata only per the shared
/// predicate, routing fields carried). Dispatch-verb shapes are
/// covered on purpose: a literal `[`, `[[`, `command`, `declare`,
/// `export`, `unset`, `eval` widens nothing — the whitelist admits
/// only syntax-free words, so the pipeline provably returns them
/// unchanged and any future divergence fails here first.
#[test]
fn multiword_literal_fast_path_admits_and_constructs() {
    use super::Executor;
    let mut executor = Executor::new();
    // (source, expect_admitted)
    let shapes = [
        ("[ 1 -eq 2 ]", true),
        ("[ x = y ]", true),
        ("[ -n foo ]", true),
        ("test 1 -eq 2", true),
        // `[[`/`]]` are not in the shared whitelist (longer bracket
        // words keep the slow path by design) — `[[ ... ]]` stays slow.
        ("[[ -n foo ]]", false),
        ("true 1 2 3", true),
        ("command true", true),
        ("declare -a foo", true),
        ("export foo", true),
        ("unset foo", true),
        ("eval true", true),
        ("echo a b c", true),
        ("[ $x -eq 2 ]", false),
        // expw H10: a quoted literal operand is admitted (the field-for-
        // field pipeline comparison below proves the constructed node).
        ("[ \"a\" = b ]", true),
        ("echo a > out", false),
        ("A=1 true", false),
        ("echo a$b", false),
        ("unset 'a[1]'", false),
    ];
    for (src, admitted) in shapes {
        let tokens = crate::lexer::tokenize(src);
        let ast = crate::parser::parse(&tokens);
        assert_eq!(ast.commands.len(), 1, "{src:?} parses to one command");
        let cmd = &ast.commands[0];
        let fast = executor.try_expand_literal_words_command(cmd);
        assert_eq!(
            fast.is_some(),
            admitted,
            "{src:?} admission changed (words={:?})",
            cmd.words
        );
        if let Some(expanded) = fast {
            let expected: Vec<String> = src
                .split_whitespace()
                .map(|word| word.replace(['"', '\''], ""))
                .collect();
            assert_eq!(
                expanded.words, expected,
                "{src:?} words changed: {:?}",
                expanded.words
            );
            let keep_metadata = Executor::preserves_word_metadata(cmd);
            assert_eq!(
                expanded.word_metadata.is_empty(),
                !keep_metadata,
                "{src:?} metadata handling changed"
            );
            assert_eq!(expanded.line, cmd.line, "{src:?} line dropped");
            // The live pipeline must agree field-for-field (words,
            // metadata, routing, compound slots, line info) — a
            // future CommandNode field with expansion semantics fails
            // here instead of shipping a divergence.
            let piped = executor.expand_command_words(cmd).expect("pipeline failed");
            assert_eq!(
                format!("{expanded:?}"),
                format!("{piped:?}"),
                "{src:?} fast != pipeline node"
            );
        }
    }
}

/// expw H10: every quoted-literal command the multi-word fast path
/// admits must produce the node the full pipeline produces, field for
/// field; shapes outside the whitelist (and `[[`) must decline.
#[test]
fn quoted_literal_fast_path_matches_pipeline() {
    use super::Executor;
    let mut executor = Executor::new();
    let shapes = [
        (": \"a b c d e f\"", true),
        ("printf %s \"a b\" 'p  q' x\"y z\"w", true),
        ("\"echo\" \"hi there\"", true),
        ("[ \"a b\" = \"a b\" ]", true),
        // The lexer CTLESC-marks a quoted leading `-` (test operand
        // protection), so the cooked word differs from the dequoted raw
        // and the admission declines.
        ("test \"-n\" = \"-n\"", false),
        ("eval \"echo hi\"", true),
        ("declare \"q\"", true),
        ("unset \"q\"", true),
        ("echo \"1,2:3/4%5\"", true),
        // a quoted `+` is CTLESC-marked by the lexer: not admitted
        ("echo \"1,2:3/4%5+6\"", false),
        ("echo \"\"", false),
        ("echo \"$v\"", false),
        ("echo \"a*\"", false),
        ("echo \"~/a\"", false),
        ("echo \"{a,b}\"", false),
        ("echo \"a=b\"", false),
        ("echo \"it's\"", false),
        ("echo \"a\\b\"", false),
        ("[[ \"a\" == a ]]", false),
    ];
    for (src, admitted) in shapes {
        let tokens = crate::lexer::tokenize(src);
        let ast = crate::parser::parse(&tokens);
        assert_eq!(ast.commands.len(), 1, "{src:?} parses to one command");
        let cmd = &ast.commands[0];
        let fast = executor.try_expand_literal_words_command(cmd);
        assert_eq!(fast.is_some(), admitted, "{src:?} (words={:?})", cmd.words);
        if let Some(expanded) = fast {
            let piped = executor.expand_command_words(cmd).expect("pipeline failed");
            assert_eq!(
                format!("{expanded:?}"),
                format!("{piped:?}"),
                "{src:?} fast != pipeline node"
            );
        }
    }
}

// rubash#875: the raw-skip helpers return beyond-the-buffer sentinels for
// unclosed spans whose trailing escape hop (`index += 2`) lands one past
// the end. The `$()` and backtick copy loops in mark_literal_ifs_chars
// must clamp to the buffer (the braced branch has clamped since the #743
// followup); before the clamp each of these words panicked the shell at
// chars[len] (release-journey P7 panic, run 39233051251: a theme script
// sets IFS, and an unquoted `$(...` expansion word reaches the marker).
#[test]
fn unclosed_command_substitution_with_quoted_trailing_backslash_does_not_panic() {
    // The word is $("a\ : the double quote opens a quoted span whose
    // trailing backslash sends skip_raw_quote to len+1; the copy loop
    // must stop at the buffer edge instead of indexing chars[len].
    let _ = mark_literal_ifs_chars(r#"$("a\"#, " \t\n");
}

#[test]
fn unclosed_backtick_with_trailing_backslash_does_not_panic() {
    // The word is `a\ : the escape hop inside the unclosed backtick span
    // lands one past the buffer; the copy loop must stop at the edge.
    let _ = mark_literal_ifs_chars(r#"`a\"#, " \t\n");
}

#[test]
fn alternate_raw_unclosed_command_substitution_does_not_panic() {
    // The `${a+'$('\'}` alternate word (braces.tests:59): inside the
    // enclosing `"${...}"` the `'` is literal, so `$(` opens a raw
    // command-substitution scan whose quoted tail runs off the buffer —
    // skip_raw_command_substitution returns len+1 and the piece copy
    // must clamp to the buffer instead of slicing past it.
    let pieces = segment_alternate_raw("'$('\\'", true);
    assert_eq!(pieces.len(), 1);
    match &pieces[0] {
        AlternatePiece::Unquoted(text) => assert_eq!(text, "'$('\\'"),
        AlternatePiece::Quoted(text) => panic!("unexpected quoted piece {text:?}"),
    }
}

#[test]
fn clamped_marker_keeps_ordinary_words_intact() {
    // The clamp only bounds the copy loop; ordinary words must come out
    // byte-identical, closed substitution bodies included.
    assert_eq!(mark_literal_ifs_chars("plain", " "), "plain");
    assert_eq!(mark_literal_ifs_chars("$(echo a b)", " "), "$(echo a b)");
}

#[test]
fn ifs_marking_skip_admission_matches_identity() {
    // Whitelist unit pins for the expand_command_word skip: default and
    // blank IFS never insert literal marks; quote-free raws never record
    // quoted positions — and the skipped passes agree (identity).
    assert!(!ifs_literal_marks_possible(" \t\n"));
    assert!(!ifs_literal_marks_possible(""));
    assert!(!ifs_literal_marks_possible(" \t\n "));
    assert!(ifs_literal_marks_possible(":"));
    assert!(ifs_literal_marks_possible(" :"));
    assert!(!raw_has_ifs_quote_bytes("BK_V$i=x"));
    assert!(!raw_has_ifs_quote_bytes("export"));
    assert!(raw_has_ifs_quote_bytes("\"a b\"$w"));
    assert!(raw_has_ifs_quote_bytes("a\\b"));
    assert!(raw_has_ifs_quote_bytes("$'a b'"));
    assert_eq!(mark_literal_ifs_chars("BK_V$i=x", " \t\n"), "BK_V$i=x");
    assert_eq!(
        mark_quoted_ifs_from_raw("BK_V$i=x", "BK_V$i=x", " \t\n", false),
        "BK_V$i=x"
    );
}

#[test]
fn mark_quoted_ifs_from_raw_checked_reports_simulation_bail() {
    // rubash#3263: when mark_literal_ifs_chars places IFS_GLUE on `,` in
    // the same word, a simulation bail in mark_quoted_ifs_from_raw_checked
    // must still report `false` so callers do not falsely trust
    // unprotected quoted IFS whitespace.
    let ifs = " ,";
    let raw = r#"" a $[1+2]",$v"#;
    let cooked = " a $[1+2],$v";
    let lit_marked = mark_literal_ifs_chars(cooked, ifs);
    assert!(lit_marked.contains(crate::executor::markers::IFS_GLUE));
    let (out, ok) = super::mark_quoted_ifs_from_raw_checked(raw, &lit_marked, ifs, false);
    assert!(!ok, "divergent simulation must report false");
    assert_eq!(out, lit_marked);

    // Matching simulation reports `true` and marks the quoted space too.
    let raw_ok = r#"" a b",$v"#;
    let cooked_ok = " a b,$v";
    let lit_ok = mark_literal_ifs_chars(cooked_ok, ifs);
    let (out_ok, ok2) = super::mark_quoted_ifs_from_raw_checked(raw_ok, &lit_ok, ifs, false);
    assert!(ok2, "matching simulation must report true");
    assert_ne!(out_ok, lit_ok);
}

#[test]
fn skip_raw_command_substitution_does_not_skip_closer_after_quote_or_backtick() {
    // rubash#4489: skip_raw_quote / skip_raw_backtick already return the
    // index right after the closing delimiter; falling through to
    // `index += 1` skipped a `)` immediately following the quote/backtick
    // and desynced the enclosing span scan.
    for (raw, expected_end) in [
        ("$(printf '')tail", 12usize),
        ("$(printf \"\")tail", 12usize),
        ("$(echo `true`)tail", 14usize),
    ] {
        let chars: Vec<char> = raw.chars().collect();
        assert_eq!(
            super::skip_raw_command_substitution(&chars, 2),
            expected_end,
            "raw={raw}"
        );
    }
    assert!(super::raw_word_is_partially_quoted(Some(
        "$(printf '')\"\""
    )));
    assert!(super::raw_word_is_partially_quoted(Some(
        "$(printf \"\")\"\""
    )));
    assert!(super::raw_word_is_partially_quoted(Some(
        "$(echo `true`)\"\""
    )));
}

#[test]
fn ifs_unset_preserves_quoted_whitespace_and_newline_in_argv_and_for_list() {
    // rubash#4683 Item 3: when IFS is unset, POSIX/GNU field splitting uses
    // the default whitespace set `" \t\n"`. The pre-expansion quoted-IFS
    // marking passes in command-word and `for`-list expansion must use the
    // same `" \t\n"` fallback (not `""`) so quoted spaces/tabs/newlines stay
    // protected while unquoted whitespace still splits.
    let run_capture = |script: &str| -> String {
        let mut exec = crate::executor::Executor::new();
        let tokens = crate::lexer::tokenize(script);
        let ast = crate::parser::parse(&tokens);
        exec.execute_ast(&ast).expect("execute_ast");
        exec.shell_state
            .env_vars
            .get("OUT")
            .cloned()
            .unwrap_or_default()
    };

    // 1. Single-quoted newline in command argv (glob4.sub `define` shape)
    assert_eq!(
        run_capture("PRE=x; unset IFS; printf -v OUT '<%s>' 'define'${PRE}'\\\n/'"),
        "<definex\\\n/>"
    );
    // 2. Double-quoted newline in command argv (prefix and suffix)
    assert_eq!(
        run_capture("PRE=x; unset IFS; printf -v OUT '<%s>' ${PRE}\"\nb\""),
        "<x\nb>"
    );
    assert_eq!(
        run_capture("PRE=x; unset IFS; printf -v OUT '<%s>' \"a\n\"${PRE}"),
        "<a\nx>"
    );
    // 3. Single-quoted space in command argv
    assert_eq!(
        run_capture("PRE=x; unset IFS; printf -v OUT '<%s>' 'a'${PRE}' b'"),
        "<ax b>"
    );
    // 4. Unquoted whitespace still splits while quoted newline stays intact
    assert_eq!(
        run_capture("PRE='x y'; unset IFS; printf -v OUT '<%s>' 'define'${PRE}'\\\n/'"),
        "<definex><y\\\n/>"
    );
    // 5. Same shape in `for` word list (command_words.rs)
    assert_eq!(
        run_capture(
            "PRE='x y'; unset IFS; OUT=''; for w in 'define'${PRE}'\\\n/'; do OUT+=\"<$w>\"; done"
        ),
        "<definex><y\\\n/>"
    );
    // 6. Explicitly empty IFS="" still disables all splitting
    assert_eq!(
        run_capture("PRE='x y'; IFS=''; printf -v OUT '<%s>' 'define'${PRE}'\\\n/'"),
        "<definex y\\\n/>"
    );
}

#[test]
fn quoted_ifs_literal_fast_path_respects_cooking_and_ifs() {
    use super::mark_quoted_ifs_from_raw_checked as mark;
    use crate::executor::markers::{CTLESC, DATA_DOLLAR, IFS_GLUE};

    // A single-quoted dollar cooks to DATA_DOLLAR, never a bare '$'.
    assert_eq!(mark("'$x'", "$x", " \t\n", false), ("$x".into(), false));
    let cooked = format!("{DATA_DOLLAR}x");
    assert_eq!(mark("'$x'", &cooked, " \t\n", false), (cooked, true));

    // A double-quoted '-' cooks with CTLESC; single-quoted '-' stays literal.
    assert_eq!(mark("'a-b'", "a-b", " \t\n", false), ("a-b".into(), true));
    assert_eq!(
        mark("'a-b'", "a-b", "-", false),
        (format!("a{IFS_GLUE}-b"), true)
    );
    assert_eq!(
        mark("\"a-b\"", "a-b", " \t\n", false),
        ("a-b".into(), false)
    );
    let dquote_dash = format!("a{CTLESC}-b");
    assert_eq!(
        mark("\"a-b\"", &dquote_dash, "-", false),
        (format!("a{CTLESC}{IFS_GLUE}-b"), true)
    );

    // The simulation compares against cooked text with existing glue stripped.
    let inner = format!("a{IFS_GLUE}b");
    for quote in ['\'', '"'] {
        let plain = format!("{quote}a.b{quote}");
        assert_eq!(mark(&plain, "a.b", " \t\n", false), ("a.b".into(), true));
        assert_eq!(
            mark(&plain, "a.b", ".", false),
            (format!("a{IFS_GLUE}.b"), true)
        );

        let raw = format!("{quote}{inner}{quote}");
        assert_eq!(mark(&raw, &inner, " \t\n", false), (inner.clone(), false));
    }
}

/// `for w in $l` over a plain scalar under the default IFS bypasses the
/// expansion walker; every doubt shape still goes through it (same fields
/// either way).
#[test]
fn for_list_plain_scalar_skips_walker_and_refusals_use_it() {
    use super::Executor;
    use crate::executor::command_words::FOR_WALKER_ENTRIES;
    let mut executor = Executor::new();
    for (name, value) in [
        ("FL_L", "a b  c\td\ne"),
        ("FL_LEAD", "  x y  "),
        ("FL_EMPTY", ""),
        ("FL_GLOB", "* ?x"),
        ("FL_BS", "a\\ b"),
        ("FL_UTF", "caf\u{e9} b"),
    ] {
        executor
            .shell_state
            .env_vars
            .insert(name.into(), value.into());
    }
    let run = |executor: &mut Executor, word: &str| {
        let before = FOR_WALKER_ENTRIES.with(|count| count.get());
        let fields = executor
            .expand_for_word_values_result(word, Some(word), None)
            .expect("expansion failed");
        let after = FOR_WALKER_ENTRIES.with(|count| count.get());
        (fields, after - before)
    };
    let strs = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    // Fast: no walker entry.
    assert_eq!(
        run(&mut executor, "$FL_L"),
        (strs(&["a", "b", "c", "d", "e"]), 0)
    );
    assert_eq!(
        run(&mut executor, "${FL_L}"),
        (strs(&["a", "b", "c", "d", "e"]), 0)
    );
    assert_eq!(run(&mut executor, "$FL_LEAD"), (strs(&["x", "y"]), 0));
    assert_eq!(run(&mut executor, "$FL_EMPTY"), (strs(&[]), 0));
    // Refused: still the walker.
    assert_eq!(run(&mut executor, "$FL_BS").1, 1);
    assert_eq!(run(&mut executor, "$FL_UTF").1, 1);
    assert_eq!(run(&mut executor, "$FL_UNSET").1, 1);
    assert_eq!(run(&mut executor, "${FL_L:-x}").1, 1);
    // GNU variables.c:1432 get_random draws on every lookup. Refusing
    // the fast path must leave the first draw for the walker.
    executor.shell_state.random_state.rseed.set(42);
    executor.shell_state.random_state.last_value.set(0);
    let saved = executor.shell_state.random_state.clone_state();
    let first = executor.next_random_value();
    let second = executor.next_random_value();
    executor.shell_state.random_state.restore_state(&saved);
    assert_eq!(run(&mut executor, "$RANDOM"), (vec![first.to_string()], 1));
    assert_eq!(executor.next_random_value(), second);
    assert_eq!(run(&mut executor, "\"$FL_L\"").1, 1);
    // A glob metacharacter value is refused (pattern may match).
    assert_eq!(run(&mut executor, "$FL_GLOB").1, 1);
    // Non-default IFS is refused.
    executor
        .shell_state
        .env_vars
        .insert("IFS".into(), ":".into());
    assert_eq!(run(&mut executor, "$FL_L").1, 1);
}

#[test]
fn literal_argv_preserves_unexpanded_stdin() {
    let executor = super::Executor::new();
    for source in ["read -r x <<< \"$v\"", "read x <<EOF\n$v\nEOF\n"] {
        let ast = crate::parser::parse(&crate::lexer::tokenize(source));
        let cmd = &ast.commands[0];
        executor
            .pipeline_stage_word_memo
            .replace(Some(std::collections::HashMap::new()));
        let expanded = executor.try_expand_literal_words_command(cmd).unwrap();
        assert!(executor.pipeline_stage_word_memo.borrow().is_none());
        assert_eq!(expanded.words, cmd.words);
        assert_eq!(expanded.here_string, cmd.here_string);
        assert_eq!(expanded.heredoc, cmd.heredoc);
        assert_eq!(expanded.heredoc_delimiter, cmd.heredoc_delimiter);
        assert_eq!(expanded.redirects.len(), cmd.redirects.len());
        assert_eq!(
            expanded.heredoc_redirects.len(),
            cmd.heredoc_redirects.len()
        );
        assert_eq!(expanded.first_element_redirect, cmd.first_element_redirect);
    }
    for source in ["read $name <<< x", "IFS=: read x <<< a:b"] {
        let ast = crate::parser::parse(&crate::lexer::tokenize(source));
        assert!(executor
            .try_expand_literal_words_command(&ast.commands[0])
            .is_none());
    }
}
