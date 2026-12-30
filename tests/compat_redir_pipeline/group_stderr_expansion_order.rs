//! `{ cmd; } 2>e` as a pipeline element: what the expansion of `cmd`'s words
//! writes to fd 2 belongs in `e`. The group used to be rewritten to
//! `cmd 2>e`, which expands the words before it opens `e`.
//!
//! GNU execute_cmd.c:1576 execute_in_subshell applies the group's
//! redirections before its body; execute_cmd.c:4617 execute_simple_command
//! expands a simple command's words before that command's own.
//!
//! Expectations measured against GNU bash 5.3.20.

#![cfg(unix)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Run `body` in a fresh directory. Returns stdout, then stderr. Panics after
/// 10 s, which only a pipeline that never ends reaches.
fn run(tag: &str, body: &str) -> (String, String) {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = Scratch(std::env::temp_dir().join(format!(
        "rubash-group-stderr-{tag}-{}-{nanos}",
        std::process::id()
    )));
    fs::create_dir_all(&dir.0).unwrap();
    fs::write(dir.0.join("in"), "line 1\nline 2\nline 3\n").unwrap();
    fs::write(dir.0.join("case.sh"), body).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("case.sh")
        .current_dir(&dir.0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run shell");
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().expect("poll shell").is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("did not terminate: {body}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().expect("collect output");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn expansion_errors_go_to_the_groups_stderr_file() {
    for (body, message) in [
        (
            "set -u; { echo $nope; } 2>e | cat",
            "nope: unbound variable",
        ),
        (
            "set -u; { echo $nope; } 2>>e | cat",
            "nope: unbound variable",
        ),
        (
            "set -u; { cat <<<$nope; } 2>e | cat",
            "nope: unbound variable",
        ),
        ("{ echo ${nope?gone}; } 2>e | cat", "nope: gone"),
        ("{ echo ${x!bad}; } 2>e | cat", "${x!bad}: bad substitution"),
        (
            "{ echo $((1/0)); } 2>e | cat",
            "1/0: division by 0 (error token is \"0\")",
        ),
        (
            "{ A=$((1/0)) env; } 2>e | cat",
            "1/0: division by 0 (error token is \"0\")",
        ),
        (
            "shopt -s failglob; { echo no*such; } 2>e | cat",
            "no match: no*such",
        ),
    ] {
        let script = format!("{body}\necho \"${{PIPESTATUS[*]}}\"\ncat e\n");
        let (stdout, stderr) = run("error", &script);
        assert_eq!(
            stdout,
            format!("1 0\ncase.sh: line 1: {message}\n"),
            "{body}: {stderr}"
        );
        assert_eq!(stderr, "", "{body}");
    }
}

#[test]
fn an_expansion_error_in_the_last_element_goes_to_its_file() {
    let (stdout, stderr) = run(
        "last",
        "set -u; : | { cat $nope; } 2>e; echo \"${PIPESTATUS[*]}\"; cat e\n",
    );
    assert_eq!(stdout, "0 1\ncase.sh: line 1: nope: unbound variable\n");
    assert_eq!(stderr, "");
}

#[test]
fn a_substitutions_stderr_goes_to_the_groups_file_once() {
    for (body, want) in [
        ("{ echo a$(echo err >&2)b; } 2>e | cat", "ab\n[err]\n"),
        ("{ x=$(echo err >&2); } 2>e | cat", "[err]\n"),
    ] {
        let (stdout, stderr) = run("comsub", &format!("{body}; echo \"[$(cat e)]\"\n"));
        assert_eq!(stdout, want, "{body}");
        assert_eq!(stderr, "", "{body}");
    }
}

/// Keeping the group must not cost an endless member its live pipe.
#[test]
fn an_endless_member_in_a_group_with_a_stderr_file_still_streams() {
    for (pipeline, want) in [
        (
            "{ yes $n; } 2>/dev/null | { read x; echo $x; }",
            "1\n141 0\n",
        ),
        (
            "{ yes $((n)); } 2>/dev/null | { read x; echo $x; }",
            "1\n141 0\n",
        ),
        (
            "{ yes $(echo 1); } 2>/dev/null | { read x; echo $x; }",
            "1\n141 0\n",
        ),
        (
            "{ yes $n; } 2>/dev/null | { head -$n; } 2>/dev/null",
            "1\n141 0\n",
        ),
        ("yes 1 | { head -$n; } 2>/dev/null | cat", "1\n141 0 0\n"),
        (
            "yes 1 | { head -$(echo 1); } 2>/dev/null | cat",
            "1\n141 0 0\n",
        ),
    ] {
        let script = format!("set -u; n=1; {pipeline}; echo \"${{PIPESTATUS[*]}}\"\n");
        let (stdout, stderr) = run("endless", &script);
        assert_eq!(stdout, want, "{pipeline}: {stderr}");
    }
}
