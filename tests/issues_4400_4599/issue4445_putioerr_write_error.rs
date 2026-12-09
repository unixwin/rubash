//! Issue rubash#4445 regression (modernish BUG_PUTIOERR, io.t test 015,
//! split from rubash#2902): with SIGPIPE ignored, a builtin's write to a
//! broken pipe must surface as that builtin's failure — diagnostic plus
//! status 1 — not be swallowed. The sequential pipeline model buffered a
//! shell-side stage's whole output, so a producer writing into a
//! reader-less pipe (`... | true`) never saw a write error at all: the
//! write loop ran to completion and the trailing BUG marker printed.
//!
//! GNU spec (oracle bash 5.3.20 probes on the cloud host, 2026-12-09):
//!
//! ```text
//! ( trap '' PIPE; v=0
//!   while [ $((v += 1)) -lt 250 ]; do
//!       printf '%s\n' "$P" "$P" "$P" "$P" || exit
//!   done
//!   echo ITERS_DONE=$v >&2; printf '%s\n' BUG >&2 ) | true
//! # stderr carries only: printf: write error: Broken pipe
//! # no ITERS_DONE, no BUG, and the subshell's status is 1.
//! ```
//!
//! With SIGPIPE at its default disposition the element instead dies
//! silently: PIPESTATUS[0] is 141, again with no BUG and no diagnostic.

#![cfg(windows)]

use std::io::Write;
use std::process::{Command, Stdio};

fn run_stdin(script: &str) -> (Option<i32>, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("BASH_ENV")
        .env_remove("WINUXSH_ROOT")
        .spawn()
        .expect("spawn rubash");
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(script.as_bytes())
        .expect("write script to stdin");
    let output = child.wait_with_output().expect("wait for rubash");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// The io.t 015 shape: four 66-char args per printf, 250 iterations —
/// ~67,000 bytes, just past the 64KiB pipe capacity.
fn loop_script(trap_line: &str) -> String {
    let pad = "p".repeat(66);
    format!(
        "P={pad}\n\
         ( {trap_line}\n\
         v=0\n\
         while [ $((v += 1)) -lt 250 ]; do printf '%s\\n' \"$P\" \"$P\" \"$P\" \"$P\" || exit; done\n\
         echo \"ITERS_DONE=$v\" >&2\n\
         printf '%s\\n' BUG >&2 ) | true\n\
         echo \"AFTER_PS=${{PIPESTATUS[0]}}\"\n"
    )
}

/// Ignored SIGPIPE: the failing printf reports status 1 with the GNU
/// diagnostic; the loop aborts via `|| exit`; no BUG, no ITERS_DONE.
#[test]
fn ignored_sigpipe_write_error_surfaces_per_command() {
    let (code, stdout, stderr) = run_stdin(&loop_script("trap '' PIPE"));
    assert_eq!(
        code,
        Some(0),
        "script itself completes: {stdout:?} {stderr:?}"
    );
    assert!(
        stdout.contains("AFTER_PS=1"),
        "producer element must exit 1 via the failed printf: {stdout:?}"
    );
    assert!(
        stderr.contains("printf: write error: Broken pipe"),
        "missing write-error diagnostic: {stderr:?}"
    );
    assert!(!stderr.contains("BUG"), "BUG marker printed: {stderr:?}");
    assert!(
        !stderr.contains("ITERS_DONE"),
        "loop ran to completion: {stderr:?}"
    );
}

/// Default SIGPIPE: the element dies silently at the broken pipe —
/// status 141, no diagnostic, no BUG, no ITERS_DONE.
#[test]
fn default_sigpipe_element_dies_141_silently() {
    let (code, stdout, stderr) = run_stdin(&loop_script(""));
    assert_eq!(
        code,
        Some(0),
        "script itself completes: {stdout:?} {stderr:?}"
    );
    assert!(
        stdout.contains("AFTER_PS=141"),
        "producer element must die 141: {stdout:?}"
    );
    assert!(!stderr.contains("BUG"), "BUG marker printed: {stderr:?}");
    assert!(
        !stderr.contains("ITERS_DONE"),
        "loop ran to completion: {stderr:?}"
    );
    assert!(
        !stderr.contains("write error"),
        "default disposition dies without a diagnostic: {stderr:?}"
    );
}

/// Small writes still fit the pipe before the consumer exits: the
/// reader-less model must not fail ordinary `... | true` plumbing.
#[test]
fn small_writes_to_nonreading_consumer_still_succeed() {
    let script = "trap '' PIPE\n\
                  echo hi | true\n\
                  echo \"S1=$?\"\n\
                  printf 'x\\n' | true\n\
                  echo \"S2=$?\"\n";
    let (code, stdout, stderr) = run_stdin(script);
    assert_eq!(code, Some(0));
    assert!(stdout.contains("S1=0"), "echo status regressed: {stdout:?}");
    assert!(
        stdout.contains("S2=0"),
        "printf status regressed: {stdout:?}"
    );
    assert!(
        !stderr.contains("write error"),
        "spurious diagnostic: {stderr:?}"
    );
}

/// Streamed shape (external early-exit consumer): with SIGPIPE
/// ignored, the write failure is the printf's own status 1 — the
/// group body must continue to the following command instead of the
/// error unwinding the whole group with no diagnostic.
#[test]
fn streamed_write_error_continues_the_group_body() {
    let pad = "p".repeat(66);
    let script = format!(
        "P={pad}\n\
         big=\n\
         i=0\n\
         while [ $((i += 1)) -le 300 ]; do big=\"$big$P$P$P$P\"; done\n\
         trap '' PIPE\n\
         {{ printf '%s\\n' \"$big\"; echo \"PRINTF_ST=$?\" >&2; }} | head -c 1 >/dev/null\n"
    );
    let (code, stdout, stderr) = run_stdin(&script);
    assert_eq!(
        code,
        Some(0),
        "script itself completes: {stdout:?} {stderr:?}"
    );
    assert!(
        stderr.contains("PRINTF_ST=1"),
        "group body must continue with the printf status 1: {stdout:?} {stderr:?}"
    );
    assert!(
        stderr.contains("printf: write error: Broken pipe"),
        "missing write-error diagnostic: {stderr:?}"
    );
}

/// Guard: the /dev/full (ENOSPC) diagnostic arm is untouched.
#[test]
fn dev_full_diagnostic_arm_unchanged() {
    let (code, stdout, stderr) = run_stdin("printf 'x\\n' > /dev/full; echo \"F=$?\"\n");
    assert_eq!(code, Some(0));
    assert!(stdout.contains("F=1"), "status regressed: {stdout:?}");
    assert!(
        stderr.contains("printf: write error: No space left on device"),
        "diagnostic regressed: {stderr:?}"
    );
}
