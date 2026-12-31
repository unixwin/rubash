//! Selected GNU Bash 5.4-devel diagnostics and reusable output (T73 B42–B47).
use std::process::Command;

fn check(script: &str, stdout: &str, stderr: &str, status: i32) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["--noprofile", "--norc", "-c", script, "p"])
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .env("TERM", "dumb")
        .output()
        .expect("run rubash");
    assert_eq!(output.stdout, stdout.as_bytes(), "stdout for {script}");
    assert_eq!(output.stderr, stderr.as_bytes(), "stderr for {script}");
    assert_eq!(output.status.code(), Some(status), "status for {script}");
}

#[test]
fn break_lists_select_outside_a_loop() {
    check(
        "break",
        "",
        "p: line 1: break: only meaningful in a `for', `while', `until', or `select' loop\n",
        0,
    );
    check("set -o posix; break", "", "", 0);
    check(
        "continue",
        "",
        "p: line 1: continue: only meaningful in a `for', `while', or `until' loop\n",
        0,
    );
}

#[test]
fn select_eof_newline_follows_the_menu() {
    check("select x in a; do :; done </dev/null", "", "1) a\n#? \n", 1);
}
