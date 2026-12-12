//! rubash#4421 — an escaped backtick in a parameter-expansion pattern
//! word never matched: the embedded walk turns a source `\`` into the
//! DATA_BACKTICK carrier (embedded_parameters.rs, the arm that
//! suppresses the old-style command substitution), and the pattern
//! tail of expand_parameter_pattern_word only restored CTLESC and
//! DATA_BACKSLASH, so the matcher saw U+001A where GNU sees a literal
//! backtick.
//!
//! GNU's chain: parameter_brace_remove_pattern (subst.c:5802) and the
//! patsub path (subst.c:9449) both call getpattern (subst.c:5681),
//! which expands the pattern with expand_string_for_pat
//! (subst.c:4507, W_NOSPLIT2) — expand_word_internal CTLESC-quotes an
//! unquoted `\c` (subst.c:11668-11672) — and then runs
//! quote_string_for_globbing (pathexp.c:212), which drops the CTLESC
//! on a non-glob-special character. The matcher therefore receives a
//! bare `` ` ``. Bash 5.3.8 is the oracle for every expectation below
//! (5.3.20 in the CI lane).

use std::process::Command;

fn rubash(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

fn expect(script: &str, want: &str) {
    let (stdout, stderr, code) = rubash(script);
    assert_eq!(stderr, "", "stderr: {stderr:?} script: {script}");
    assert_eq!(code, Some(0), "script: {script}");
    assert_eq!(stdout, want, "script: {script}");
}

/// Global and first-match patsub with the escaped-backtick pattern.
#[test]
fn escaped_backtick_patsub_matches() {
    expect(r#"z='p`q'; printf '%s\n' "${z//\`/X}""#, "pXq\n");
    expect(r#"z='p`q'; printf '%s\n' "${z/\`/X}""#, "pXq\n");
}

/// Shortest/longest prefix removal.
#[test]
fn escaped_backtick_prefix_removal_matches() {
    expect(r#"z='`pq'; printf '%s\n' "${z#\`}""#, "pq\n");
    expect(r#"z='`pq\`x'; printf '%s\n' "${z#\`}""#, "pq\\`x\n");
}

/// Shortest and longest suffix removal.
#[test]
fn escaped_backtick_suffix_removal_matches() {
    expect(r#"z='x`'; printf '%s\n' "${z%\`}""#, "x\n");
    expect(r#"z='x`'; printf '%s\n' "${z%%\`}""#, "x\n");
}

/// Anchored replacement (`/#`) with the escaped-backtick pattern.
#[test]
fn escaped_backtick_anchored_replacement_matches() {
    expect(r#"z='`pq'; printf '%s\n' "${z/#\`/X}""#, "Xpq\n");
    expect(r#"z='p`q'; printf '%s\n' "${z/#\`/X}""#, "p`q\n");
}

/// Single-quoted pattern span: the quote-removal path must deliver the
/// same literal backtick (same walk, same carrier).
#[test]
fn single_quoted_backtick_pattern_matches() {
    expect(r#"z='p`q'; printf '%s\n' "${z//'`'/X}""#, "pXq\n");
}

/// Control: a backtick arriving from an expansion result is plain data
/// and must keep matching (this shape passed before the fix too — it
/// guards the tail decode against touching the value pipeline).
#[test]
fn expanded_backtick_pattern_still_matches() {
    expect(r#"z='p`q'; p='`'; printf '%s\n' "${z//$p/X}""#, "pXq\n");
}
