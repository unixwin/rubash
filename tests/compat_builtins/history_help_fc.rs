//! C98 command-line checks. Keep stdout, stderr and status independent.

use std::process::{Command, Stdio};
use std::time::Duration;

fn check(tag: &str, script: &str, stdout: &str, stderr: &str, status: i32) {
    let dir = std::env::temp_dir().join(format!("rubash-c98-{}-{tag}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["--noprofile", "--norc", "-c", script, "p"])
        .current_dir(&dir)
        .env_clear()
        .env("HOME", &dir)
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .env("TERM", "dumb")
        .env("TZ", "UTC")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let result = super::common::wait_bounded(&mut child, Duration::from_secs(10));
    std::fs::remove_dir_all(dir).unwrap();
    assert!(!result.timed_out, "{script}");
    assert_eq!(result.stderr, stderr.as_bytes(), "{script}");
    assert_eq!(result.stdout, stdout.as_bytes(), "{script}");
    assert_eq!(result.code, Some(status), "{script}");
}

#[test]
fn fc_deletes_only_the_successfully_edited_selection() {
    check(
        "F07",
        "history -s 'echo x'; history -s :; fc -D -e : 1; history",
        "x\n    1  echo x\n",
        "echo x\n",
        0,
    );
    check(
        "edit-failure",
        "history -s 'echo a'; history -s :; fc -D -e false 1; echo rc=$?; history",
        "rc=1\n    1  echo a\n",
        "",
        0,
    );
    check(
        "edit-first",
        "history -s 'echo a'; history -s 'echo b'; history -s :; fc -D -e : 1; history",
        "a\n    1  echo b\n    2  echo a\n",
        "echo a\n",
        0,
    );
}

#[test]
fn help_single_column() {
    check(
        "F08",
        "help -L | grep '^ echo '",
        " echo [-neE] [arg ...]\n",
        "",
        0,
    );
}

#[test]
fn help_glob_misses_are_independent() {
    check(
        "B41",
        "help -s 'ZZ*' ':'",
        "Shell commands matching pattern 'ZZ*':\n:: :\n",
        "p: line 1: help: no help topics match 'ZZ*'.\n",
        0,
    );
    check(
        "two-globs",
        "help -s 'ech*' 'ZZ*'",
        "Shell commands matching pattern 'ech*':\n\necho: echo [-neE] [arg ...]\nShell commands matching pattern 'ZZ*':\n",
        "p: line 1: help: no help topics match 'ZZ*'.\n",
        0,
    );
    check(
        "no-match",
        "help -s 'AA*' 'ZZ*'",
        "Shell commands matching pattern 'AA*':\nShell commands matching pattern 'ZZ*':\n",
        "p: line 1: help: no help topics match 'AA*'.\np: line 1: help: no help topics match 'ZZ*'.\n",
        1,
    );
}
