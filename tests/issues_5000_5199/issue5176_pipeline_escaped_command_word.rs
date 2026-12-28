//! rubash#5176: a backslash-escaped command word is not dequoted inside
//! pipeline elements. The standalone forms work (`\echo h`, `\cat <<< h`)
//! because the plain dispatch applies the #4755 rule (b) fallback — a word
//! carrying an unquoted DATA_BACKSLASH whose literal form resolves nowhere
//! is re-dispatched under its GNU dequoted form. The pipeline stage routes
//! (`expand_stage_first_word` consumers: the sequential stage executor and
//! both concurrent spec builders) never applied that fallback, so every
//! escaped command word in a pipeline element died as command-not-found:
//! `echo h | \cat`, `\echo h | cat`, `x=$(\builtin echo h | cat)`,
//! `printf 'b\na\n' | \sort`, and `echo h | c\at` all failed with 127 in
//! the escaped element (silently rc=0 overall when the last stage was
//! fine). GNU bash 5.3.20 runs all five with empty stderr.
//!
//! The literal form always wins when it resolves (#2919 contract): a real
//! PATH entry whose name contains a backslash must run unchanged.

#![cfg(unix)]

use std::process::{Command, Stdio};

fn run_rubash(script: &str) -> (String, String, Option<i32>) {
    let bin = env!("CARGO_BIN_EXE_rubash");
    let output = Command::new(bin)
        .arg("-c")
        .arg(script)
        .env("RUBASH_BIN", bin)
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

fn assert_clean(script: &str, expected_stdout: &str) {
    let (stdout, stderr, code) = run_rubash(script);
    assert_eq!(stdout, expected_stdout, "stdout for {script:?}");
    assert_eq!(stderr, "", "stderr for {script:?}");
    assert_eq!(code, Some(0), "exit code for {script:?}");
}

#[test]
fn escaped_external_command_in_second_pipeline_element() {
    assert_clean("echo h | \\cat", "h\n");
    assert_clean(
        "echo h | \\cat; echo \"pipestatus=${PIPESTATUS[*]}\"",
        "h\npipestatus=0 0\n",
    );
}

#[test]
fn escaped_builtin_in_first_pipeline_element() {
    assert_clean("\\echo h | cat; echo \"rc=$?\"", "h\nrc=0\n");
}

#[test]
fn escaped_builtin_prefix_inside_command_substitution_pipeline() {
    assert_clean("x=$(\\builtin echo h | cat); echo \"[$x]\"", "[h]\n");
}

#[test]
fn escaped_external_sort_in_second_pipeline_element() {
    assert_clean("printf 'b\\na\\n' | \\sort", "a\nb\n");
}

#[test]
fn midword_escaped_command_in_second_pipeline_element() {
    assert_clean(
        "echo h | c\\at; echo \"pipestatus=${PIPESTATUS[*]}\"",
        "h\npipestatus=0 0\n",
    );
}

#[test]
fn standalone_escaped_command_word_control() {
    // The standalone path already dequotes via the #4755 fallback; the
    // pipeline fix must not disturb it.
    assert_clean("\\echo h", "h\n");
    assert_clean("\\cat <<< h", "h\n");
}

#[test]
fn literal_backslash_path_entry_still_wins_in_pipeline() {
    // #2919 contract: when the literal word (backslash included) resolves,
    // it is dispatched unchanged — the dequoted form is only a fallback
    // for a literal miss.
    use std::os::unix::fs::PermissionsExt;

    let dir = std::env::temp_dir().join(format!("rubash5176-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let entry = dir.join("a\\b");
    std::fs::write(&entry, "#!/bin/sh\necho literal\n").expect("write literal entry");
    std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o755))
        .expect("chmod literal entry");

    let bin = env!("CARGO_BIN_EXE_rubash");
    let path = format!(
        "{}:{}",
        dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let output = Command::new(bin)
        .arg("-c")
        .arg("echo h | a\\b")
        .env("RUBASH_BIN", bin)
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .env("PATH", path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "literal\n",
        "literal backslash entry must run unchanged"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn escaped_builtin_with_fd0_redirect_routes_to_builtin() {
    let (stdout, stderr, code) =
        run_rubash("echo h | \\read x </dev/null; echo \"pipestatus=${PIPESTATUS[*]}\"");
    assert_eq!(stdout, "pipestatus=0 1\n");
    assert_eq!(stderr, "");
    assert_eq!(code, Some(0));
}

#[test]
fn escaped_function_beats_path_in_pipeline() {
    assert_clean(
        "sort() { printf 'FUNCTION\\n'; }; printf 'b\\na\\n' | \\sort",
        "FUNCTION\n",
    );
}

#[test]
fn escaped_exec_respects_function_precedence_in_sandwich_pipeline() {
    assert_clean(
        "exec() { printf 'EXEC_FN:%s\\n' \"$*\"; }; f() { cat; }; \\exec echo hi | f",
        "EXEC_FN:echo hi\n",
    );
}
