//! niubash#1312: a bare (non-subscript) element of a compound array
//! assignment whose double-quoted text contains BOTH a parameter
//! expansion and a `\"` escape kept the backslash —
//! `name=M; c=(--config "x\"$name\"")` stored `x\"M\"` (len 6) where
//! GNU bash stores `x"M"` (len 4), breaking real scripts that build
//! `--config "source...=\"...\""` argument arrays. The scalar
//! assignment `a="x\"$name\""` was already correct, and so were the
//! no-expansion element `"x\"y\""` and the subscript form
//! `[1]="x\"$name\""`: the defect is specific to the expansion-bearing
//! bare-element path, whose quote removal fails to decode the
//! slashify_in_quotes escapes (`\"`, `` \` ``) the way GNU's
//! expand_words + quote removal pipeline does (syntax.h:26: inside
//! double quotes a backslash keeps its special meaning before
//! `$`, `` ` ``, `"`, `\` and newline).
//!
//! Expectations follow GNU Bash 5.3.20 semantics; the scalar,
//! no-expansion and subscript shapes are controls that were already
//! correct and must stay correct.

use std::process::Command;

fn run(script: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");
    assert!(
        output.status.success(),
        "rubash failed for {script:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn compound_dquoted_element_decodes_escaped_quotes_around_expansion() {
    // The reported shape from niubash#1312.
    assert_eq!(
        run("name=M; c=(--config \"x\\\"$name\\\"\"); printf '%s' \"${c[1]}\""),
        "x\"M\""
    );
    assert_eq!(
        run("name=M; c=(--config \"x\\\"$name\\\"\"); printf '%s' \"${#c[1]}\""),
        "4"
    );
}

#[test]
fn compound_dquoted_element_decodes_escaped_quote_before_expansion() {
    assert_eq!(
        run("name=M; c=(\"x\\\"$name\"); printf '%s' \"${c[0]}\""),
        "x\"M"
    );
}

#[test]
fn compound_dquoted_element_decodes_escaped_quote_after_expansion() {
    assert_eq!(
        run("name=M; c=(\"x$name\\\"y\"); printf '%s' \"${c[0]}\""),
        "xM\"y"
    );
}

#[test]
fn compound_dquoted_element_decodes_escaped_quote_after_braced_expansion() {
    assert_eq!(
        run("name=M; c=(\"${name}\\\"z\"); printf '%s' \"${c[0]}\""),
        "M\"z"
    );
}

#[test]
fn compound_dquoted_element_decodes_escaped_backtick_around_expansion() {
    assert_eq!(
        run("name=M; c=(\"a\\`$name\"); printf '%s' \"${c[0]}\""),
        "a`M"
    );
}

#[test]
fn compound_dquoted_element_collapses_doubled_backslash_before_expansion() {
    assert_eq!(
        run("name=M; c=(\"a\\\\$name\"); printf '%s' \"${c[0]}\""),
        "a\\M"
    );
}

#[test]
fn compound_dquoted_element_keeps_non_escape_backslash_before_expansion() {
    // `\b` is not a slashify escape: both characters survive (control —
    // the fix must decode the real escapes without eating data
    // backslashes).
    assert_eq!(
        run("name=M; c=(\"a\\b$name\"); printf '%s' \"${c[0]}\""),
        "a\\bM"
    );
}

#[test]
fn declared_compound_dquoted_element_decodes_escaped_quotes_around_expansion() {
    assert_eq!(
        run("name=M; declare -a c=(\"x\\\"$name\\\"\"); printf '%s' \"${c[0]}\""),
        "x\"M\""
    );
}

#[test]
fn scalar_assignment_control_is_unchanged() {
    assert_eq!(
        run("name=M; a=\"x\\\"$name\\\"\"; printf '%s' \"$a\""),
        "x\"M\""
    );
}

#[test]
fn compound_no_expansion_control_is_unchanged() {
    assert_eq!(run("c=(\"x\\\"y\\\"\"); printf '%s' \"${c[0]}\""), "x\"y\"");
}

#[test]
fn compound_subscript_element_control_is_unchanged() {
    assert_eq!(
        run("name=M; c=([1]=\"x\\\"$name\\\"\"); printf '%s' \"${c[1]}\""),
        "x\"M\""
    );
}

#[test]
fn compound_dquoted_element_keeps_literal_e308_user_data() {
    // A literal U+E308 typed into a wholly double-quoted element is user
    // data, not the hoisted-backslash carrier: at the dequote boundary it
    // rides as the escaped member of an E400 literal-char pair, and GNU
    // stores the character itself (bytes EE 8C 88). The blind .replace()
    // fold read the pair member as live protocol and corrupted the stored
    // value to U+E30D (bytes EE 8C 8D).
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg("name=M; a=(\"p\u{E308}q$name\"); printf '%s' \"${a[0]}\"")
        .output()
        .expect("run rubash");
    assert!(
        output.status.success(),
        "rubash failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"p\xEE\x8C\x88qM".as_slice());
}
