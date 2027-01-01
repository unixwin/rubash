//! Regression tests for unixwin/niubash#1520:
//! When a script file routes through the grouped driver (e.g. because its
//! text contains `source` or `eval`, even inside a comment), a comment-only
//! or blank reader unit following an errexit-suppressed non-zero command
//! (such as `[ -z "$X" ] && Y=1` under `set -e`) executes zero commands and
//! must preserve `errexit_suppressed_terminal` instead of triggering `set -e`
//! on the stale `$?`.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

fn scratch_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rubash-errexit-comment-unit-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn run_script_file(tag: &str, body: &str) -> Output {
    let dir = scratch_dir(tag);
    let script_path = dir.join("repro.sh");
    std::fs::write(&script_path, body).expect("write script");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&dir)
        .arg(&script_path)
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    output
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn comment_line_after_suppressed_and_list_does_not_trigger_errexit() {
    let script = "\
#!/usr/bin/env bash
set -euo pipefail
# source
X=\"a\"
[ -z \"$X\" ] && Y=1
# c
echo HELLO
";
    let output = run_script_file("niubash-1520-source-comment", script);
    assert!(
        output.status.success(),
        "expected exit 0, got {:?}, stderr={:?}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(stdout(&output), "HELLO\n");
    assert!(output.stderr.is_empty());
}

#[test]
fn blank_and_multiple_comment_lines_after_suppressed_list_preserve_suppression() {
    let script = "\
set -euo pipefail
# eval
X=\"a\"
[ -z \"$X\" ] && Y=1

# c1
   # c2

echo HELLO
";
    let output = run_script_file("niubash-1520-eval-blank-comments", script);
    assert!(
        output.status.success(),
        "expected exit 0, got {:?}, stderr={:?}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(stdout(&output), "HELLO\n");
    assert!(output.stderr.is_empty());
}

#[test]
fn stdin_grouped_script_comment_after_suppressed_list_does_not_trigger_errexit() {
    let script = "\
set -euo pipefail
X=\"a\"
[ -z \"$X\" ] && Y=1
# c
echo HELLO
";
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rubash");
    child
        .stdin
        .as_mut()
        .expect("stdin")
        .write_all(script.as_bytes())
        .expect("write stdin");
    let output = child.wait_with_output().expect("wait rubash");
    assert!(
        output.status.success(),
        "expected exit 0, got {:?}, stderr={:?}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(stdout(&output), "HELLO\n");
    assert!(output.stderr.is_empty());
}

#[test]
fn unsuppressed_failure_after_comment_still_triggers_errexit() {
    let script = "\
set -euo pipefail
# source
X=\"a\"
[ -z \"$X\" ] && Y=1
# c
false
echo AFTER
";
    let output = run_script_file("niubash-1520-still-exits-on-false", script);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "");
    assert!(output.stderr.is_empty());
}
