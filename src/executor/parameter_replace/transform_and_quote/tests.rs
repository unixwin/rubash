use super::*;

#[test]
fn glob_replacement_matches_empty_value() {
    assert_eq!(
        replace_parameter_pattern("", "*", "w", false, false, true, false),
        "w"
    );
}

#[test]
fn ampersand_expansion_follows_shopt() {
    // shopt patsub_replacement on: & copies the match (subst.c:9252).
    assert_eq!(
        replace_parameter_pattern("abcd", "b", "x&y", false, false, true, false),
        "axbycd"
    );
    // shopt off: & stays literal (no MATCH_EXPREP, subst.c:9430-9431).
    assert_eq!(
        replace_parameter_pattern("abcd", "b", "x&y", false, false, false, false),
        "ax&ycd"
    );
}

#[test]
fn escaped_ampersand_and_backslash_are_literal() {
    // strcreplace flags=2 (stringlib.c:223-226): \& -> &, \\ -> \.
    assert_eq!(
        replace_parameter_pattern("abcd", "b", "\\&", false, false, true, false),
        "a&cd"
    );
    assert_eq!(
        replace_parameter_pattern("abcd", "b", "\\\\", false, false, true, false),
        "a\\cd"
    );
}

#[test]
fn global_substitution_treats_hash_anchor_as_literal() {
    // subst.c:9452-9453: MATCH_GLOBREP forces MATCH_ANY, so a leading
    // `#` in a `//` substitution is a literal pattern character.
    assert_eq!(
        replace_parameter_pattern("abc", "#abc", "foo", true, false, true, false),
        "abc"
    );
    assert_eq!(
        replace_parameter_pattern("abc", "#a", "foo", false, false, true, false),
        "foobc"
    );
}

#[test]
fn anchored_empty_pattern_inserts_replacement() {
    // pat_subst:9197-9229: null pattern + MATCH_BEG prefixes REP with
    // `&` expanding to the empty match.
    assert_eq!(
        replace_parameter_pattern("one", "#", "&two", false, false, true, false),
        "twoone"
    );
    assert_eq!(
        replace_parameter_pattern("one", "%", "&two", false, false, true, false),
        "onetwo"
    );
}

#[test]
fn shortest_suffix_glob_preserves_quoted_value_apostrophe() {
    assert_eq!(
        remove_matching_suffix("x'a'y", "*a*", MatchLength::Shortest, false),
        "x'"
    );
}

#[test]
fn issue_608_literal_removal_single_candidate() {
    // GNU bash 5.3.20 verdicts (subst.c match_upattern): a
    // plain-literal pattern can only match the single fragment of
    // exactly its own length, for both match lengths — the fast
    // path must reproduce the boundary walk exactly.
    let v = "abcdefghijklmnopqrstuvwxyz";
    assert_eq!(
        remove_matching_prefix(v, "Q", MatchLength::Shortest, false),
        v
    );
    assert_eq!(
        remove_matching_prefix(v, "Q", MatchLength::Longest, false),
        v
    );
    assert_eq!(
        remove_matching_suffix(v, "Q", MatchLength::Shortest, false),
        v
    );
    assert_eq!(
        remove_matching_suffix(v, "Q", MatchLength::Longest, false),
        v
    );
    assert_eq!(
        remove_matching_prefix(v, "a", MatchLength::Shortest, false),
        "bcdefghijklmnopqrstuvwxyz"
    );
    assert_eq!(
        remove_matching_prefix(v, "abc", MatchLength::Longest, false),
        "defghijklmnopqrstuvwxyz"
    );
    assert_eq!(
        remove_matching_suffix(v, "xyz", MatchLength::Longest, false),
        "abcdefghijklmnopqrstuvw"
    );
    assert_eq!(
        remove_matching_suffix(v, "z", MatchLength::Shortest, false),
        "abcdefghijklmnopqrstuvwxy"
    );
    // Empty pattern matches only the empty fragment: no-op.
    assert_eq!(
        remove_matching_prefix(v, "", MatchLength::Shortest, false),
        v
    );
    assert_eq!(
        remove_matching_suffix(v, "", MatchLength::Longest, false),
        v
    );
    // A pattern longer than the value can never match.
    assert_eq!(
        remove_matching_prefix("ab", "abc", MatchLength::Shortest, false),
        "ab"
    );
    assert_eq!(
        remove_matching_suffix("ab", "abc", MatchLength::Shortest, false),
        "ab"
    );
    // A literal containing a space is still the literal class.
    assert_eq!(
        remove_matching_prefix("a b c", "a ", MatchLength::Shortest, false),
        "b c"
    );
    // Multibyte value: the single candidate is a byte length, so a
    // match must land on a char boundary.
    assert_eq!(
        remove_matching_prefix("héllo", "h", MatchLength::Shortest, false),
        "éllo"
    );
    assert_eq!(
        remove_matching_suffix("héllo", "o", MatchLength::Shortest, false),
        "héll"
    );
    // Case stays sensitive even though pat_subst honors nocasematch
    // elsewhere: GNU removal matching does not fold (verified
    // against the 5.3.20 oracle with nocasematch set).
    assert_eq!(
        remove_matching_prefix("ABC", "a", MatchLength::Shortest, false),
        "ABC"
    );
    assert_eq!(
        remove_matching_suffix("ABC", "c", MatchLength::Shortest, false),
        "ABC"
    );
    // Glob patterns keep the general walk (GNU verdicts).
    assert_eq!(
        remove_matching_prefix("aXbXc", "*X", MatchLength::Shortest, false),
        "bXc"
    );
    assert_eq!(
        remove_matching_prefix("aXbXc", "*X", MatchLength::Longest, false),
        "c"
    );
    assert_eq!(
        remove_matching_suffix("aXbXc", "X*", MatchLength::Shortest, false),
        "aXb"
    );
    assert_eq!(
        remove_matching_suffix("aXbXc", "X*", MatchLength::Longest, false),
        "a"
    );
}

#[test]
fn issue_608_normalize_backslashes_marker_free_is_identity() {
    // Patterns without either internal backslash marker are already
    // normalized; the rewrite passes must not fire.
    assert_eq!(normalize_parameter_pattern_backslashes("abc"), "abc");
    assert_eq!(normalize_parameter_pattern_backslashes("a/b?c"), "a/b?c");
    // Marker-carrying patterns still normalize to a real backslash.
    let data_marked = format!("a{}b", crate::executor::markers::DATA_BACKSLASH);
    assert_eq!(
        normalize_parameter_pattern_backslashes(&data_marked),
        "a\\b"
    );
    let literal_marked = format!("a{}b", crate::executor::markers::PATTERN_LITERAL_BACKSLASH);
    assert_eq!(
        normalize_parameter_pattern_backslashes(&literal_marked),
        "a\\b"
    );
}

#[test]
fn issue_3963_literal_backslash_markers_convert_one_for_one() {
    // rubash#3963: each literal-backslash marker is ONE literal
    // backslash (the decoder already consumed the source `\\`
    // pair), so two markers normalize to two real backslashes and
    // the literal search matches a backslash PAIR in the value,
    // exactly like GNU pat_subst. Byte-compared against GNU
    // bash 5.3.20 (script-file mode): `x='a\\b\c'`,
    // `${x//\\\\/@}` is `a@b\c`, not `a@@b@c`.
    let pair = crate::executor::markers::PATTERN_LITERAL_BACKSLASH_STR.repeat(2);
    assert_eq!(normalize_parameter_pattern_backslashes(&pair), "\\\\");
    assert_eq!(
        replace_parameter_pattern("a\\\\b\\c", &pair, "@", true, false, false, false),
        "a@b\\c"
    );
    assert_eq!(
        replace_parameter_pattern("a\\\\b\\c", &pair, "@", false, false, false, false),
        "a@b\\c"
    );
    // A value with three backslashes: the pair matches once and the
    // scan resumes past it, leaving the third backslash.
    assert_eq!(
        replace_parameter_pattern("a\\\\\\b", &pair, "@", true, false, false, false),
        "a@\\b"
    );
}

#[test]
fn global_replace_matches_empty_extglob_spans() {
    // rubash#1091: GNU subst.c pat_subst global loop + match_upattern
    // MATCH_ANY (p1 ranges down to p itself) replaces the empty match
    // at every gap, copying one character past it (pat_subst:9286-9304)
    // — `*(a)`/`?(x)` are not skips. Byte-compared against GNU 5.3.20
    // (script-file mode).
    assert_eq!(
        replace_parameter_pattern("abac", "*(a)", "Q", true, false, false, true),
        "QQbQQc"
    );
    assert_eq!(
        replace_parameter_pattern("x", "*(y)", "Q", true, false, false, true),
        "Qx"
    );
    assert_eq!(
        replace_parameter_pattern("aaab", "*(a)", "Q", true, false, false, true),
        "QQb"
    );
    assert_eq!(
        replace_parameter_pattern("abc", "?(x)", "Q", true, false, false, true),
        "QaQbQc"
    );
    assert_eq!(
        replace_parameter_pattern("ab", "*(b)", "Q", true, false, false, true),
        "QaQ"
    );
    assert_eq!(
        replace_parameter_pattern("abac", "*(z)", "Q", true, false, false, true),
        "QaQbQaQc"
    );
    // Single (non-global) replacement keeps longest-at-leftmost: an
    // empty seed never beats a longer match at the same start, and a
    // zero-length single match inserts without consuming.
    assert_eq!(
        replace_parameter_pattern("abac", "*(a)", "Q", false, false, false, true),
        "Qbac"
    );
    assert_eq!(
        replace_parameter_pattern("abc", "?(x)", "Q", false, false, false, true),
        "Qabc"
    );
    // `+(...)` never matches empty: no seed, behavior unchanged.
    assert_eq!(
        replace_parameter_pattern("aaab", "+(a)", "Q", true, false, false, true),
        "Qb"
    );
    assert_eq!(
        replace_parameter_pattern("abac", "*", "Q", true, false, false, true),
        "Q"
    );
    assert_eq!(
        replace_parameter_pattern("abac", "?", "Q", true, false, false, true),
        "QQQQ"
    );
}

#[test]
fn literal_extglob_widths_preserve_longest_and_optional_matches() {
    let replace =
        |value, pattern| replace_parameter_pattern(value, pattern, "<&>", true, true, true, true);
    assert_eq!(replace("xABa", "@(a|ab)"), "x<AB><a>");
    assert_eq!(replace("abz", "?(a|ab)"), "<ab><>z");
    assert_eq!(replace("aba", "@(a|b)a"), "a<ba>");
    assert_eq!(replace("axxxb", "@(a*|b)"), "<axxxb>");
    assert_eq!(replace("abc", "@(a|@(bc|d))"), "<a><bc>");
}
