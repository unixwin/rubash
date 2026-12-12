//! niubash#1182 (fixed in rubash): inside a `{ ... }` brace group, a
//! `function` definition whose name is not a POSIX identifier — it
//! contains `/`, `:`, `.` or `-` — broke the parse. The lexer's
//! brace-fold scan (`skip_brace`) gated its `function NAME` chain on
//! the close-acceptability tracker's `word_plain` flag, which drops at
//! the first non-identifier byte, so the definition body's `{` was
//! never counted as a nested opener while its `}` still counted as a
//! closer: the enclosing group folded one `}` early and the parser
//! blamed the function body's `{` ("syntax error: unexpected end of
//! file from `{' command on line 2"), silently dropping the rest of
//! the script (the reporter's `atuin init bash` output lost ~360
//! trailing lines this way).
//!
//! GNU bash 5.3.20 oracle behavior (measured on the pristine-tarball
//! oracle): the minimal repro sources cleanly, `type -t a/b` reports
//! `function`, the function is callable by name, and the script tail
//! after the group runs. An unclosed group still reports the EOF
//! error (rc 2) — the negative pin below keeps that.

use std::path::PathBuf;
use std::process::Command;

fn rubash(args: &[&str], dir: &std::path::Path) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-niubash1182-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn write(dir: &std::path::Path, name: &str, body: &str) {
    std::fs::write(dir.join(name), body).expect("write script");
}

const REPRO: &str = "{\nfunction a/b {\n    echo X\n}\n}\necho AFTER_GROUP\n";

#[test]
fn group_function_keyword_slash_name_sources_cleanly() {
    let dir = scratch("repro");
    write(&dir, "repro.sh", REPRO);
    let (stdout, stderr, code) = rubash(&["-c", ". ./repro.sh; type -t a/b; a/b"], &dir);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "AFTER_GROUP\nfunction\nX\n");
    assert!(stderr.is_empty(), "stderr: {stderr}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn group_function_keyword_each_nonposix_char() {
    let dir = scratch("chars");
    for (tag, name) in [
        ("slash", "a/b"),
        ("colon", "a:b"),
        ("dot", "a.b"),
        ("dash", "a-b"),
    ] {
        let file = format!("{tag}.sh");
        write(
            &dir,
            &file,
            &format!("{{\nfunction {name} {{\n    echo HIT-{tag}\n}}\n}}\n"),
        );
        let driver = format!(". ./{file}; type -t {name}; {name}");
        let (stdout, stderr, code) = rubash(&["-c", &driver], &dir);
        assert_eq!(code, Some(0), "{tag} stderr: {stderr}");
        assert_eq!(stdout, format!("function\nHIT-{tag}\n"), "{tag}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn atuin_shaped_nested_group_keeps_its_tail() {
    let dir = scratch("atuin");
    write(
        &dir,
        "init.sh",
        "true && {\n    function ble/complete/auto-complete/source:atuin-history {\n        echo Y\n    }\n    echo INSIDE_AFTER\n}\necho TAIL_RAN\n",
    );
    let (stdout, stderr, code) = rubash(
        &[
            "-c",
            ". ./init.sh; type -t ble/complete/auto-complete/source:atuin-history",
        ],
        &dir,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "INSIDE_AFTER\nTAIL_RAN\nfunction\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn noexec_and_execute_agree_on_the_repro() {
    let dir = scratch("noexec");
    write(&dir, "repro.sh", REPRO);
    let (_, stderr, code) = rubash(&["-n", "repro.sh"], &dir);
    assert_eq!(code, Some(0), "-n stderr: {stderr}");
    let (stdout, stderr, code) = rubash(&["repro.sh"], &dir);
    assert_eq!(code, Some(0), "exec stderr: {stderr}");
    assert_eq!(stdout, "AFTER_GROUP\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn group_function_keyword_controls_stay_green() {
    let dir = scratch("controls");
    // Top-level keyword form with a slash name (no group).
    let (stdout, stderr, code) = rubash(&["-c", "function a/b { echo X; }; type -t a/b"], &dir);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "function\n");
    // Group with a POSIX name.
    let (stdout, stderr, code) = rubash(&["-c", "{ function a_b { echo X; } }; type -t a_b"], &dir);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "function\n");
    // Slash-name definition inside a function body (no brace group).
    let (stdout, stderr, code) = rubash(
        &["-c", "f() { function a/b { echo X; } }; f; type -t a/b"],
        &dir,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "function\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn one_line_group_function_keyword_slash_name() {
    let dir = scratch("oneline");
    let (stdout, stderr, code) = rubash(&["-c", "{ function a/b { echo X; }; }; a/b"], &dir);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "X\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn group_function_keyword_name_newline_before_body() {
    let dir = scratch("nlbody");
    write(&dir, "nl.sh", "{\nfunction a/b\n{\n    echo NLBODY\n}\n}\n");
    let (stdout, stderr, code) = rubash(&["-c", ". ./nl.sh; a/b"], &dir);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "NLBODY\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn group_function_body_with_inner_group_counts_depth() {
    let dir = scratch("inner");
    let (stdout, stderr, code) =
        rubash(&["-c", "{ function a/b { { echo INNER; }; }; a/b; }"], &dir);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "INNER\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unclosed_group_still_reports_eof_error() {
    let dir = scratch("unclosed");
    write(&dir, "bad.sh", "{\nfunction a/b { echo X; }\n");
    let (_, stderr, code) = rubash(&["bad.sh"], &dir);
    assert_eq!(code, Some(2), "stderr: {stderr}");
    assert!(
        stderr.contains("unexpected end of file"),
        "stderr: {stderr}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
