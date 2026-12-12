//! niubash#1152 (engine face in rubash): inside a `case` branch, a
//! multi-line array literal was a syntax error whenever the case WORD
//! was quoted — `case "$X" in x) a+=(one<newline>two) ;;` died with
//! `syntax error near unexpected token ')'` at the array's closing
//! line, in run mode and under `-n`. GNU bash runs it (`count=2`).
//!
//! Root cause: the lexer's completeness scan
//! (`compound_residuals_advance`, src/lexer/continuation.rs) feeds
//! completed words to the case-region tracker only from the bare-word
//! buffer. A subject made solely of quoted/escaped spans (`"$X"`,
//! `'x'`, `\x`) never reaches the buffer, so it never registered: the
//! subject slot stayed open, `in` filled it instead of arming the
//! pattern region, the pattern's `)` left `seen_command_word` set, and
//! the arm body's first `name=(` failed the `opens_compound` gate —
//! the feeder cut the group mid-array and the parser met an orphaned
//! `)`. The expansion arms (`${…}`, `$(…)`, backquotes) already
//! compensated inline; the quote/backslash arms did not. The fix
//! routes a completed quoted/escaped-only word through the same
//! case-tracker flush as a buffered word at every separator arm
//! (`case_region_after_unbuffered_word`): the tracker's impure branch
//! fills the subject slot / ends the after-`in` window, and because
//! the buffer is empty a quoted `esac` can never be read as the
//! keyword — it stays subject/pattern data.
//!
//! Expectations verified against GNU bash 5.3.20 (reporter's Git Bash
//! 5.2.21 evidence agrees on every shape).

#![cfg(unix)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use rubash::lexer::{tokenize, TokenKind};

const RUBASH: &str = env!("CARGO_BIN_EXE_rubash");

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-issue1152-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn run_script(tag: &str, script: &str) -> (String, String, Option<i32>) {
    let dir = scratch(tag);
    let file = dir.join("case.sh");
    fs::write(&file, script).expect("write script");
    let output = Command::new(RUBASH)
        .arg(&file)
        .output()
        .expect("run rubash on script file");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

fn assert_case_ok(tag: &str, script: &str, expected_stdout: &str) {
    let (stdout, stderr, code) = run_script(tag, script);
    assert_eq!(code, Some(0), "{tag}: rc, stderr={stderr}");
    assert_eq!(stdout, expected_stdout, "{tag}: stdout");
    assert_eq!(stderr, "", "{tag}: stderr must be empty");
}

/// The reporter's headline reproducer (p01): double-quoted subject,
/// `a+=(` opens the first arm body and the list crosses a newline.
#[test]
fn issue1152_headline_quoted_subject_multiline_array() {
    assert_case_ok(
        "p01",
        "X=x\ncase \"$X\" in\n  x) a+=(one\n        two) ;;\nesac\necho \"count=${#a[@]}\"\n",
        "count=2\n",
    );
}

/// The headline shape must also pass parse-only mode (`rubash -n`
/// failed with the same syntax error on the shipped build).
#[test]
fn issue1152_headline_parses_under_dash_n() {
    let dir = scratch("dashn");
    let file = dir.join("case.sh");
    fs::write(
        &file,
        "X=x\ncase \"$X\" in\n  x) a+=(one\n        two) ;;\nesac\n",
    )
    .expect("write script");
    let output = Command::new(RUBASH)
        .arg("-n")
        .arg(&file)
        .output()
        .expect("run rubash -n on script file");
    assert_eq!(output.status.code(), Some(0), "dashn: rc");
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "",
        "dashn: stderr must be empty"
    );
}

/// p02: braced expansion inside the quotes is still a quoted-only
/// subject (the `${…}` unit inside quotes registers nothing bare).
#[test]
fn issue1152_braced_quoted_subject() {
    assert_case_ok(
        "p02",
        "X=x\ncase \"${X}\" in\n  x) a+=(one\n        two) ;;\nesac\necho \"count=${#a[@]}\"\n",
        "count=2\n",
    );
}

/// p03: single-quoted literal subject.
#[test]
fn issue1152_single_quoted_subject() {
    assert_case_ok(
        "p03",
        "case 'x' in\n  x) a+=(one\n        two) ;;\nesac\necho \"count=${#a[@]}\"\n",
        "count=2\n",
    );
}

/// p04: the plain (non-append) array assignment form.
#[test]
fn issue1152_plain_assign_array() {
    assert_case_ok(
        "p04",
        "X=x\ncase \"$X\" in\n  x) a=(one\n        two) ;;\nesac\necho \"count=${#a[@]}\"\n",
        "count=2\n",
    );
}

/// q04/q07: a quoted literal word and a backslash-escaped word are
/// quoted/escaped-only subjects too.
#[test]
fn issue1152_quoted_literal_and_escaped_subjects() {
    assert_case_ok(
        "q04",
        "case \"x\" in\n  x) a+=(one\n        two) ;;\nesac\necho \"count=${#a[@]}\"\n",
        "count=2\n",
    );
    assert_case_ok(
        "q07",
        "case \\x in\n  x) a+=(one\n        two) ;;\nesac\necho \"count=${#a[@]}\"\n",
        "count=2\n",
    );
}

/// q15: the array's closing paren on its own line — the error cited
/// exactly that line on the shipped build.
#[test]
fn issue1152_array_close_paren_on_own_line() {
    assert_case_ok(
        "q15",
        "X=x\ncase \"$X\" in\n  x) a+=(one\n        two\n       ) ;;\nesac\necho \"count=${#a[@]}\"\n",
        "count=2\n",
    );
}

/// q20: the `(pattern)` list form with a quoted subject.
#[test]
fn issue1152_leading_paren_pattern() {
    assert_case_ok(
        "q20",
        "X=x\ncase \"$X\" in\n  (x) a+=(one\n        two) ;;\nesac\necho \"count=${#a[@]}\"\n",
        "count=2\n",
    );
}

/// Token level: with the subject quoted, the multi-line array must
/// still lex as ONE Assignment token — on the shipped build the
/// stream split into `a+=(one`, a line-break Semicolon, `two`, and an
/// orphaned `)` Keyword.
#[test]
fn issue1152_array_lexes_as_single_assignment_token() {
    let tokens = tokenize(
        "X=x\ncase \"$X\" in\n  x) a+=(one\n        two) ;;\nesac\necho \"count=${#a[@]}\"\n",
    );
    let assignments: Vec<&str> = tokens
        .iter()
        .filter(|t| t.kind == TokenKind::Assignment && t.raw.starts_with("a+="))
        .map(|t| t.raw.as_str())
        .collect();
    assert_eq!(
        assignments.len(),
        1,
        "expected exactly one array Assignment token, got {assignments:?}"
    );
    assert!(
        assignments[0].contains("one") && assignments[0].contains("two"),
        "the single Assignment token must span the whole array list, got {:?}",
        assignments[0]
    );
}

/// Control (passed before the fix): the array in the SECOND clause —
/// the `;;` separator re-arms the pattern region on its own.
#[test]
fn issue1152_control_second_clause_array() {
    assert_case_ok(
        "q02",
        "X=x\ncase \"$X\" in\n  y) echo why;;\n  x) a+=(one\n        two) ;;\nesac\necho \"count=${#a[@]}\"\n",
        "count=2\n",
    );
}

/// Control: the array as the second command of the first clause — a
/// `;` before it resets the command-word state on its own.
#[test]
fn issue1152_control_array_after_semicolon() {
    assert_case_ok(
        "q14",
        "X=x\ncase \"$X\" in\n  x) echo first; a+=(one\n        two) ;;\nesac\necho \"count=${#a[@]}\"\n",
        "first\ncount=2\n",
    );
}

/// Control: an unquoted subject with a QUOTED PATTERN — pattern
/// quoting never mattered.
#[test]
fn issue1152_control_quoted_pattern() {
    assert_case_ok(
        "q03",
        "X=x\ncase $X in\n  \"x\") a+=(one\n        two) ;;\nesac\necho \"count=${#a[@]}\"\n",
        "count=2\n",
    );
}

/// Controls: mixed subjects with a bare segment (`"$X"y`, `y"$X"`)
/// registered through the buffer all along.
#[test]
fn issue1152_control_mixed_subjects() {
    assert_case_ok(
        "q21",
        "X=x\ncase \"$X\"y in\n  xy) a+=(one\n        two) ;;\nesac\necho \"count=${#a[@]}\"\n",
        "count=2\n",
    );
    assert_case_ok(
        "q22",
        "X=x\ncase y\"$X\" in\n  yx) a+=(one\n        two) ;;\nesac\necho \"count=${#a[@]}\"\n",
        "count=2\n",
    );
}

/// Boundary guard: a quoted `esac` as the SUBJECT is data — it fills
/// the subject slot and matches patterns like any other word; it must
/// never be read as the case terminator.
#[test]
fn issue1152_guard_quoted_esac_subject_is_data() {
    assert_case_ok(
        "esac-subject",
        "case \"esac\" in\n  e*) echo hit;;\n  *) echo miss;;\nesac\n",
        "hit\n",
    );
}

/// Boundary guard: a quoted `"esac"` as a PATTERN is data — it matches
/// the subject instead of closing the case.
#[test]
fn issue1152_guard_quoted_esac_pattern_is_data() {
    assert_case_ok(
        "esac-pattern",
        "case esac in\n  \"esac\") echo hit;;\n  *) echo miss;;\nesac\n",
        "hit\n",
    );
}

/// A quoted-word case nested inside the first case's arm body is an
/// independent case: its own quoted subject must register too.
#[test]
fn issue1152_nested_quoted_word_case() {
    assert_case_ok(
        "nested",
        "A=x\nB=y\ncase \"$A\" in\n  x) case \"$B\" in\n       y) a+=(one\n             two) ;;\n     esac ;;\nesac\necho \"count=${#a[@]}\"\n",
        "count=2\n",
    );
}
