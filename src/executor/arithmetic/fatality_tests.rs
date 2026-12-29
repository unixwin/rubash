use super::arithmetic_expansion_is_fatal;

#[test]
fn invalid_literals_are_fatal_arithmetic_expansion_errors() {
    assert!(arithmetic_expansion_is_fatal("08"));
    assert!(arithmetic_expansion_is_fatal("2#2"));
}

/// Word-expansion probe evidence (GNU Bash 5.2.37, 2026-08-24):
/// `$((1/0)); echo after` never reaches `after`, status 1. Only
/// command-context evaluation (`let`, `(( ))`) keeps running.
#[test]
fn division_by_zero_in_word_expansion_is_fatal() {
    assert!(arithmetic_expansion_is_fatal("1/0"));
}
