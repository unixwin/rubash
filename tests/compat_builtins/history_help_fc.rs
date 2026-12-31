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
fn history_file_format_uses_raw_stamps() {
    check("F05", "history -s hi; history -H", "hi\n", "", 0);
    check(
        "raw-stamps",
        r"printf '#12\na\n#14\nb\n' >h; HISTTIMEFORMAT=; history -r h; history -H 2-1",
        "#14\nb\n#12\na\n",
        "",
        0,
    );
}

#[test]
fn history_ranges_preserve_original_numbers() {
    check(
        "F06",
        "history -s a; history -s b; history 2-1",
        "    2  b\n    1  a\n",
        "",
        0,
    );
    check(
        "offsets",
        "history -s a; history -s b; history -s c; history 2-3; history -- -1--2",
        "    2  b\n    3  c\n    3  c\n    2  b\n",
        "",
        0,
    );
    check(
        "bad-offset",
        "history -s a; history 1-2",
        "",
        "p: line 1: history: 2: history position out of range\n",
        1,
    );
}

#[test]
fn history_explicit_file_errors() {
    check(
        "B54",
        "history -r missing; history -w .",
        "",
        "p: line 1: history: missing: read error: No such file or directory\np: line 1: history: .: write error: Is a directory\n",
        1,
    );
}

#[test]
fn history_pending_entries_follow_the_filename_operand() {
    check(
        "B55",
        r#"printf "one\n" >entries; history -r entries; history -a /dev/stdout"#,
        "one\n",
        "",
        0,
    );
    check(
        "B56",
        "history -s x; history -a /dev/null; history -a /dev/stdout",
        "x\n",
        "",
        0,
    );
    check(
        "B57",
        "history -s x; HISTFILE=/dev/null; history -w; history -a /dev/stdout",
        "",
        "",
        0,
    );
    check(
        "implicit-read",
        r"printf 'one\n' >h; HISTFILE=h; history -r; history -a /dev/stdout",
        "",
        "",
        0,
    );
    check(
        "explicit-write",
        "history -s x; HISTFILE=/dev/null; history -w /dev/null; history -a /dev/stdout",
        "x\n",
        "",
        0,
    );
}

#[test]
fn histfilesize_assignment_preserves_the_apparent_timestamp() {
    check(
        "B58",
        r"printf '#1\na\n#2\nb\n' >hist; HISTFILE=hist; HISTFILESIZE=1; cat hist",
        "#2\nb\n",
        "",
        0,
    );
    check(
        "physical-lines",
        r"printf '#1\na\n#2\nb\n#3\nc\n' >hist; HISTFILE=hist; HISTFILESIZE=$((2)); cat hist",
        "b\n#3\nc\n",
        "",
        0,
    );
    check(
        "unmarked",
        r"printf 'a\n#2\nb\n' >hist; HISTFILE=hist; HISTFILESIZE=1; cat hist",
        "a\n#2\nb\n",
        "",
        0,
    );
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
