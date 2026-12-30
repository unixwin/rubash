//! rubash#5558: a builtin writing into a dead-pipe pipeline stage from
//! inside a compound/function stage body must die the stage's SIGPIPE
//! death (PIPESTATUS 141) once the dead-pipe capture budget is spent,
//! instead of reporting the write error per command and looping on.
//!
//! The sequential pipeline driver captures a stage's output in-process;
//! for a stage whose downstream never reads (`| true`, `| :`) it arms a
//! dead-pipe capture budget (#2693/#4445): writes past the budget fail
//! with the budget's Broken pipe error. On the buffered-stdout sink
//! (echo's plain path) that error surfaced as a plain io error, which
//! the list executor reports and continues on -- an unbounded producer
//! loop sprayed the diagnostic forever and the stage never died.
//! printf reaches the chunk walk, whose disposition arm already
//! converts it; these pins hold both builtins, plus the guards that
//! keep under-capacity writes and ignored-SIGPIPE dispositions at
//! their GNU outcomes.

#![cfg(unix)]

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn run_rubash_with_timeout(script: &str, timeout: Duration) -> (String, String, Option<i32>) {
    let bin = env!("CARGO_BIN_EXE_rubash");
    let mut child = Command::new(bin)
        .arg("-c")
        .arg(script)
        .env("RUBASH_BIN", bin)
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rubash");

    let start = Instant::now();
    loop {
        match child.try_wait().expect("try_wait") {
            Some(_) => {
                let output = child.wait_with_output().expect("wait_with_output");
                return (
                    String::from_utf8_lossy(&output.stdout).into_owned(),
                    String::from_utf8_lossy(&output.stderr).into_owned(),
                    output.status.code(),
                );
            }
            None if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "rubash timed out after {:?} (dead-pipe stage producer did not die)",
                    timeout
                );
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

#[test]
fn issue5558_brace_group_loop_echo_dies_141() {
    let (stdout, stderr, code) = run_rubash_with_timeout(
        "{ while :; do echo y; done; } | :\necho \"ps:${PIPESTATUS[*]}\"",
        Duration::from_secs(15),
    );
    assert_eq!(code, Some(0), "stderr={stderr:?}");
    assert!(stdout.contains("ps:141 0"), "stdout={stdout:?}");
    assert!(!stderr.contains("Broken pipe"), "stderr={stderr:?}");
}

#[test]
fn issue5558_subshell_loop_echo_dies_141() {
    let (stdout, stderr, code) = run_rubash_with_timeout(
        "( while :; do echo y; done ) | true\necho \"ps:${PIPESTATUS[*]}\"",
        Duration::from_secs(15),
    );
    assert_eq!(code, Some(0), "stderr={stderr:?}");
    assert!(stdout.contains("ps:141 0"), "stdout={stdout:?}");
    assert!(!stderr.contains("Broken pipe"), "stderr={stderr:?}");
}

#[test]
fn issue5558_function_loop_echo_dies_141() {
    let (stdout, stderr, code) = run_rubash_with_timeout(
        "f() { while :; do echo y; done; }\nf | true\necho \"ps:${PIPESTATUS[*]}\"",
        Duration::from_secs(15),
    );
    assert_eq!(code, Some(0), "stderr={stderr:?}");
    assert!(stdout.contains("ps:141 0"), "stdout={stdout:?}");
    assert!(!stderr.contains("Broken pipe"), "stderr={stderr:?}");
}

#[test]
fn issue5558_bare_loop_echo_dies_141() {
    let (stdout, stderr, code) = run_rubash_with_timeout(
        "while :; do echo y; done | true\necho \"ps:${PIPESTATUS[*]}\"",
        Duration::from_secs(15),
    );
    assert_eq!(code, Some(0), "stderr={stderr:?}");
    assert!(stdout.contains("ps:141 0"), "stdout={stdout:?}");
    assert!(!stderr.contains("Broken pipe"), "stderr={stderr:?}");
}

#[test]
fn issue5558_brace_group_loop_printf_dies_141() {
    let (stdout, stderr, code) = run_rubash_with_timeout(
        "{ while :; do printf \"y\\n\"; done; } | true\necho \"ps:${PIPESTATUS[*]}\"",
        Duration::from_secs(30),
    );
    assert_eq!(code, Some(0), "stderr={stderr:?}");
    assert!(stdout.contains("ps:141 0"), "stdout={stdout:?}");
    assert!(!stderr.contains("Broken pipe"), "stderr={stderr:?}");
}

#[test]
fn issue5558_bounded_over_budget_echo_dies_141_without_spam() {
    // 40000 iterations x 2 bytes crosses the 64KiB dead-pipe budget:
    // the stage must die at the budget instead of completing with
    // status 0 and one Broken pipe diagnostic per remaining iteration.
    let (stdout, stderr, code) = run_rubash_with_timeout(
        "{ i=0; while [ $i -lt 40000 ]; do echo y; i=$((i+1)); done; } | true\necho \"ps:${PIPESTATUS[*]}\"",
        Duration::from_secs(30),
    );
    assert_eq!(code, Some(0), "stderr={stderr:?}");
    assert!(stdout.contains("ps:141 0"), "stdout={stdout:?}");
    assert!(!stderr.contains("Broken pipe"), "stderr={stderr:?}");
}

#[test]
fn issue5558_small_dead_pipe_write_still_succeeds() {
    // The capacity race is deliberate (#4445): a small instant write
    // into a never-read stage still lands in the pipe buffer, in GNU
    // and here -- the stage keeps status 0.
    let (stdout, stderr, code) = run_rubash_with_timeout(
        "{ echo hi; } | true\necho \"ps:${PIPESTATUS[*]}\"",
        Duration::from_secs(15),
    );
    assert_eq!(code, Some(0), "stderr={stderr:?}");
    assert!(stdout.contains("ps:0 0"), "stdout={stdout:?}");
    assert!(!stderr.contains("Broken pipe"), "stderr={stderr:?}");
}

#[test]
fn issue5558_ignored_sigpipe_stays_per_command_write_error() {
    // With SIGPIPE ignored inside the stage, GNU keeps the failure a
    // per-command write error: the producer loop runs to completion
    // (its last body command is the counter assignment, so the stage
    // reports 0), diagnostics keep flowing per failed write, and the
    // stage never takes the 141 SIGPIPE death. 2000 iterations of a
    // 101-byte line cross the 64KiB budget at ~iteration 649, so most
    // writes fail -- quickly, without the 40000-iteration slog. The
    // stage's stderr is routed to a file inside the script: ~73KB of
    // diagnostics would otherwise fill the harness's stderr pipe
    // (64KiB) and block the child on write while the harness only
    // polls for exit.
    let line = "y".repeat(100);
    let script = format!(
        "errf=$(mktemp)\n{{ trap '' PIPE; i=0; while [ $i -lt 2000 ]; do echo {line}; i=$((i+1)); done; }} 2>\"$errf\" | true\necho \"ps:${{PIPESTATUS[*]}}\"\necho \"bp=$(grep -c 'Broken pipe' \"$errf\")\"\nrm -f \"$errf\""
    );
    let (stdout, stderr, code) = run_rubash_with_timeout(&script, Duration::from_secs(30));
    assert_eq!(code, Some(0), "stderr={stderr:?}");
    assert!(stdout.contains("ps:0 0"), "stdout={stdout:?}");
    let bp_line = stdout.lines().find(|l| l.starts_with("bp=")).unwrap_or("");
    assert_ne!(bp_line, "bp=0", "stdout={stdout:?}");
    assert_ne!(bp_line, "", "stdout={stdout:?}");
}

#[test]
fn issue5558_nested_subshell_broken_pipe_does_not_abort_enclosing_group() {
    let script = "{ ( i=0; while [ $i -lt 40000 ]; do echo y; i=$((i+1)); done ) 2>/dev/null; echo survived >&2; } | true";
    let (_stdout, stderr, status) = run_rubash_with_timeout(script, Duration::from_secs(10));
    assert_eq!(
        status,
        Some(0),
        "pipeline exit status should be true's 0; stderr={stderr:?}"
    );
    assert!(
        stderr.contains("survived"),
        "enclosing group should continue after nested subshell dies from SIGPIPE; stderr={stderr:?}"
    );
}

#[test]
fn issue5558_stage_exit_trap_broken_pipe_does_not_abort_parent_script() {
    let script = "{ trap 'echo bye' EXIT; i=0; while [ $i -lt 40000 ]; do echo y; i=$((i+1)); done; } | true; echo after";
    let (stdout, stderr, status) = run_rubash_with_timeout(script, Duration::from_secs(10));
    assert_eq!(
        status,
        Some(0),
        "parent script should finish cleanly; stderr={stderr:?}"
    );
    assert_eq!(
        stdout, "after\n",
        "parent script should still run echo after"
    );
}

#[test]
fn issue5558_nested_subshell_runs_exit_trap_on_broken_pipe() {
    let script = "{ ( trap 'echo cleanup >&2' EXIT; i=0; while [ $i -lt 40000 ]; do echo y; i=$((i+1)); done ); echo sub_rc=$? >&2; } | true";
    let (_stdout, stderr, status) = run_rubash_with_timeout(script, Duration::from_secs(15));
    assert_eq!(
        status,
        Some(0),
        "pipeline exit status should be true's 0; stderr={stderr:?}"
    );
    assert!(
        stderr.contains("cleanup"),
        "nested subshell should run its installed EXIT trap on BrokenPipe; stderr={stderr:?}"
    );
    assert!(
        stderr.contains("sub_rc=141"),
        "nested subshell should report status 141 after running EXIT trap; stderr={stderr:?}"
    );
}
