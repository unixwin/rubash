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

/// Classifier veto (item: `pipeline_stage_never_reads_stdin`): a
/// stage whose argument expansion reads its stdin through
/// `$(</dev/stdin)` is a real consumer — the producer's output
/// must arrive whole, not truncated at the 65536 dead-pipe
/// capacity. GNU delivers all 70000 bytes, last byte `x`.
#[test]
fn comsub_stdin_consumer_receives_full_producer_output() {
    let script = "trap '' PIPE\n\
                  rm -f saved.txt\n\
                  { printf '%70000s' x; } | printf '%s' \"$(</dev/stdin)\" > saved.txt\n\
                  s=$(cat saved.txt)\n\
                  echo \"LEN=${#s} LAST=${s: -1}\"\n";
    let (code, stdout, stderr) = run_stdin(script);
    assert_eq!(code, Some(0), "script completes: {stdout:?} {stderr:?}");
    assert!(
        stdout.contains("LEN=70000 LAST=x"),
        "consumer must receive the full producer output: {stdout:?} {stderr:?}"
    );
}

/// Classifier veto: a here-string on the consumer stage
/// disqualifies the name-based classification, so the dead-pipe
/// budget is not armed and the producer completes (PP=0). The
/// stage's `$(</dev/stdin)` still reads the pipe — GNU expands
/// words before applying the command's own redirections — and
/// receives it whole (LEN=70000, verified against the oracle).
#[test]
fn here_string_stage_vetoes_dead_pipe_classification() {
    let script = "trap '' PIPE\n\
                  rm -f saved.txt\n\
                  { printf '%70000s' x; echo \"PP=$?\" >&2; } | printf '%s' \"$(</dev/stdin)\" <<< \"ignored\" > saved.txt\n\
                  s=$(cat saved.txt)\n\
                  echo \"LEN=${#s} LAST=${s: -1}\"\n";
    let (code, stdout, stderr) = run_stdin(script);
    assert_eq!(code, Some(0), "script completes: {stdout:?} {stderr:?}");
    assert!(
        stdout.contains("LEN=70000 LAST=x"),
        "consumer must receive the full producer output: {stdout:?} {stderr:?}"
    );
    assert!(
        stderr.contains("PP=0"),
        "producer must not be truncated by a vetoed classification: {stdout:?} {stderr:?}"
    );
}

/// Classifier veto: an assignment prefix whose raw text reads the
/// pipe (`v=$(</dev/stdin) printf ...`) likewise disqualifies the
/// name-based classification; the producer completes (PP=0).
#[test]
fn assignment_expansion_stage_vetoes_dead_pipe_classification() {
    let script = "trap '' PIPE\n\
                  { printf '%70000s' x; echo \"PP=$?\" >&2; } | v=$(</dev/stdin) printf '%s' 'ok'\n\
                  echo \" DONE\"\n";
    let (code, stdout, stderr) = run_stdin(script);
    assert_eq!(code, Some(0), "script completes: {stdout:?} {stderr:?}");
    assert!(
        stdout.contains("ok DONE"),
        "consumer output missing: {stdout:?} {stderr:?}"
    );
    assert!(
        stderr.contains("PP=0"),
        "producer must not be truncated by a vetoed classification: {stdout:?} {stderr:?}"
    );
}

/// A PIPE trap installed inside the element itself is a caught
/// disposition: the failing printf surfaces its write error with
/// status 1, the trap action runs (CAUGHT), and the body continues
/// (PST=1, AFTER) — the element exits 0. GNU oracle transcript
/// (bash 5.3.20): write error, CAUGHT, PST=1, AFTER.
#[test]
fn locally_trapped_sigpipe_in_subshell_surfaces_and_dispatches() {
    let script = "( trap 'echo CAUGHT >&2' PIPE; printf '%70000s' x; echo \"PST=$?\" >&2; echo AFTER >&2 ) | true\n\
                  echo \"PS=${PIPESTATUS[0]}\"\n";
    let (code, stdout, stderr) = run_stdin(script);
    assert_eq!(code, Some(0), "script completes: {stdout:?} {stderr:?}");
    assert!(
        stdout.contains("PS=0"),
        "element must complete normally: {stdout:?} {stderr:?}"
    );
    assert!(
        stderr.contains("printf: write error: Broken pipe"),
        "missing write-error diagnostic: {stderr:?}"
    );
    assert!(stderr.contains("CAUGHT"), "trap not dispatched: {stderr:?}");
    assert!(
        stderr.contains("PST=1"),
        "printf status must survive the trap: {stderr:?}"
    );
    assert!(stderr.contains("AFTER"), "body must continue: {stderr:?}");
}

/// Same caught-disposition rule for a brace-group element.
#[test]
fn locally_trapped_sigpipe_in_brace_group_surfaces_and_dispatches() {
    let script = "{ trap 'echo CAUGHT >&2' PIPE; printf '%70000s' x; echo \"PST=$?\" >&2; echo AFTER >&2; } | true\n\
                  echo \"PS=${PIPESTATUS[0]}\"\n";
    let (code, stdout, stderr) = run_stdin(script);
    assert_eq!(code, Some(0), "script completes: {stdout:?} {stderr:?}");
    assert!(
        stdout.contains("PS=0"),
        "element must complete normally: {stdout:?} {stderr:?}"
    );
    assert!(
        stderr.contains("printf: write error: Broken pipe"),
        "missing write-error diagnostic: {stderr:?}"
    );
    assert!(stderr.contains("CAUGHT"), "trap not dispatched: {stderr:?}");
    assert!(
        stderr.contains("PST=1"),
        "printf status must survive the trap: {stderr:?}"
    );
    assert!(stderr.contains("AFTER"), "body must continue: {stderr:?}");
}

/// Same caught-disposition rule for a function element, and the
/// locally installed trap must not leak into the parent shell.
#[test]
fn locally_trapped_sigpipe_in_function_surfaces_and_dispatches() {
    let script = "f() { trap 'echo CAUGHT >&2' PIPE; printf '%70000s' x; echo \"PST=$?\" >&2; echo AFTER >&2; }\n\
                  f | true\n\
                  echo \"PS=${PIPESTATUS[0]}\"\n\
                  trap -p PIPE\n";
    let (code, stdout, stderr) = run_stdin(script);
    assert_eq!(code, Some(0), "script completes: {stdout:?} {stderr:?}");
    assert!(
        stdout.contains("PS=0"),
        "element must complete normally: {stdout:?} {stderr:?}"
    );
    assert!(
        !stdout.contains("trap --"),
        "element-local trap leaked into the parent: {stdout:?}"
    );
    assert!(
        stderr.contains("printf: write error: Broken pipe"),
        "missing write-error diagnostic: {stderr:?}"
    );
    assert!(stderr.contains("CAUGHT"), "trap not dispatched: {stderr:?}");
    assert!(
        stderr.contains("PST=1"),
        "printf status must survive the trap: {stderr:?}"
    );
    assert!(stderr.contains("AFTER"), "body must continue: {stderr:?}");
}

/// A PIPE trap inherited by a function element was reset at the
/// fork boundary (GNU): the element dies silently with 141 — the
/// parent's handler does not fire inside the element and the body
/// does not continue.
#[test]
fn inherited_trapped_sigpipe_in_function_element_still_dies_141() {
    let script = "f() { printf '%70000s' x; echo \"PST=$?\" >&2; echo AFTER >&2; }\n\
                  trap 'echo PARENT >&2' PIPE\n\
                  f | true\n\
                  echo \"PS=${PIPESTATUS[0]}\"\n";
    let (code, stdout, stderr) = run_stdin(script);
    assert_eq!(code, Some(0), "script completes: {stdout:?} {stderr:?}");
    assert!(
        stdout.contains("PS=141"),
        "element must die 141: {stdout:?} {stderr:?}"
    );
    assert!(
        stderr.is_empty(),
        "element must die silently (no parent trap, no continuation): {stderr:?}"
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

// rubash#4445 follow-up: the inline echo/printf slot arms render their
// payload in memory and hand the driver the whole stage output, so the
// consumer-boundary reconstruction rewrote a past-capacity producer to
// the SIGPIPE shape (141) without consulting the disposition — while the
// compound, subshell, and function funnels above already fold the
// failure per command. The simple-command element is the issue's own
// standalone reduction ("write more than a pipe buffer to a reader-less
// pipe via a builtin (echo/printf)"). GNU oracle transcripts (bash
// 5.3.20, Git Bash host, 140000 bytes — past both the Linux 64 KiB pipe
// model and the local MSYS buffer):
//
// ```text
// trap '' PIPE; printf '%140000s' x | true; echo "P0=${PIPESTATUS[0]}"
//   probe.sh: line N: printf: write error: Broken pipe
//   P0=1
// trap 'echo CAUGHT >&2' PIPE; printf '%140000s' x | true; echo "P0=…"
//   P0=141            (parent trap does NOT dispatch, no diagnostic)
// printf '%140000s' x | true | cat; echo "${PIPESTATUS[*]}"
//   probe.sh: line N: printf: write error: Broken pipe
//   1 0 0
// trap '' PIPE; set -o pipefail; printf '%140000s' x | true; echo "PF=$?"
//   probe.sh: line N: printf: write error: Broken pipe
//   PF=1
// ```

/// Ignored SIGPIPE on a simple `printf` element — the issue's standalone
/// reduction: the write error surfaces with the GNU diagnostic and
/// PIPESTATUS 1 (this was a silent 141 before the fix).
#[test]
fn ignored_sigpipe_simple_printf_stage_surfaces_write_error() {
    let (code, stdout, stderr) = run_stdin(
        "trap '' PIPE\n\
         printf '%140000s' x | true\n\
         echo \"P0=${PIPESTATUS[0]}\"\n",
    );
    assert_eq!(
        code,
        Some(0),
        "script itself completes: {stdout:?} {stderr:?}"
    );
    assert!(
        stdout.contains("P0=1"),
        "element must fold to status 1: {stdout:?} {stderr:?}"
    );
    assert!(
        stderr.contains("printf: write error: Broken pipe"),
        "missing write-error diagnostic: {stderr:?}"
    );
}

/// Same ignored-disposition verdict for a simple `echo` element.
#[test]
fn ignored_sigpipe_simple_echo_stage_surfaces_write_error() {
    let (code, stdout, stderr) = run_stdin(
        "trap '' PIPE\n\
         big=$(printf '%140000s' x)\n\
         echo \"$big\" | true\n\
         echo \"P0=${PIPESTATUS[0]}\"\n",
    );
    assert_eq!(
        code,
        Some(0),
        "script itself completes: {stdout:?} {stderr:?}"
    );
    assert!(
        stdout.contains("P0=1"),
        "element must fold to status 1: {stdout:?} {stderr:?}"
    );
    assert!(
        stderr.contains("echo: write error: Broken pipe"),
        "missing write-error diagnostic: {stderr:?}"
    );
}

/// An inherited CAUGHT trap resets in the element's fork: the simple
/// element dies silently at 141 and the parent's trap does NOT dispatch
/// (GNU oracle: P0=141, stderr empty).
#[test]
fn inherited_trapped_sigpipe_simple_stage_still_dies_141() {
    let (code, stdout, stderr) = run_stdin(
        "trap 'echo CAUGHT >&2' PIPE\n\
         printf '%140000s' x | true\n\
         echo \"P0=${PIPESTATUS[0]}\"\n",
    );
    assert_eq!(
        code,
        Some(0),
        "script itself completes: {stdout:?} {stderr:?}"
    );
    assert!(
        stdout.contains("P0=141"),
        "element must die 141: {stdout:?} {stderr:?}"
    );
    assert!(
        !stderr.contains("CAUGHT"),
        "parent trap must not dispatch in the element: {stderr:?}"
    );
    assert!(
        !stderr.contains("write error"),
        "default-disposition death stays silent: {stderr:?}"
    );
}

/// Default SIGPIPE on a simple element stays the silent 141 death —
/// the reconstruction's verdict is unchanged for the untrapped face.
#[test]
fn default_sigpipe_simple_stage_dies_141_silently() {
    let (code, stdout, stderr) = run_stdin(
        "printf '%140000s' x | true\n\
         echo \"P0=${PIPESTATUS[0]}\"\n",
    );
    assert_eq!(
        code,
        Some(0),
        "script itself completes: {stdout:?} {stderr:?}"
    );
    assert!(
        stdout.contains("P0=141"),
        "element must die 141: {stdout:?} {stderr:?}"
    );
    assert!(
        !stderr.contains("write error"),
        "default disposition dies without a diagnostic: {stderr:?}"
    );
}

/// The folded status propagates through a middle never-reading member:
/// GNU reports PIPESTATUS `1 0 0` with the diagnostic.
#[test]
fn ignored_sigpipe_simple_stage_propagates_through_middle_member() {
    let (code, stdout, stderr) = run_stdin(
        "trap '' PIPE\n\
         printf '%140000s' x | true | cat\n\
         echo \"PS=${PIPESTATUS[*]}\"\n",
    );
    assert_eq!(
        code,
        Some(0),
        "script itself completes: {stdout:?} {stderr:?}"
    );
    assert!(
        stdout.contains("PS=1 0 0"),
        "element status must propagate: {stdout:?} {stderr:?}"
    );
    assert!(
        stderr.contains("printf: write error: Broken pipe"),
        "missing write-error diagnostic: {stderr:?}"
    );
}

/// Under `set -o pipefail` the folded element status is the pipeline's
/// status: GNU reports PF=1 (was 141 before the fix).
#[test]
fn ignored_sigpipe_simple_stage_folds_under_pipefail() {
    let (code, stdout, stderr) = run_stdin(
        "trap '' PIPE\n\
         set -o pipefail\n\
         printf '%140000s' x | true\n\
         echo \"PF=$?\"\n",
    );
    assert_eq!(
        code,
        Some(0),
        "script itself completes: {stdout:?} {stderr:?}"
    );
    assert!(
        stdout.contains("PF=1"),
        "pipefail must see the folded status 1: {stdout:?} {stderr:?}"
    );
    assert!(
        stderr.contains("printf: write error: Broken pipe"),
        "missing write-error diagnostic: {stderr:?}"
    );
}

/// At exactly the pipe capacity the whole write completes and the
/// element succeeds — the verdict only applies past the capacity
/// (GNU Linux oracle: `printf '%65536s' x | true` → PIPESTATUS 0).
#[test]
fn at_capacity_write_still_succeeds() {
    let (code, stdout, stderr) = run_stdin(
        "trap '' PIPE\n\
         printf '%65536s' x | true\n\
         echo \"P0=${PIPESTATUS[0]}\"\n",
    );
    assert_eq!(
        code,
        Some(0),
        "script itself completes: {stdout:?} {stderr:?}"
    );
    assert!(
        stdout.contains("P0=0"),
        "capacity-exact write must succeed: {stdout:?} {stderr:?}"
    );
    assert!(
        !stderr.contains("write error"),
        "spurious diagnostic: {stderr:?}"
    );
}

/// The folded diagnostic rides the element's own fd-2 binding: a
/// `2>err` stage routes it into the file (GNU transcript verified:
/// err.txt carries the diagnostic, P0=1).
#[test]
fn ignored_sigpipe_simple_stage_diagnostic_follows_fd2_redirect() {
    let (code, stdout, stderr) = run_stdin(
        "trap '' PIPE\n\
         rm -f issue4445_err.txt\n\
         printf '%140000s' x 2>issue4445_err.txt | true\n\
         echo \"P0=${PIPESTATUS[0]}\"\n\
         echo \"ERR=[$(cat issue4445_err.txt)]\"\n",
    );
    assert_eq!(
        code,
        Some(0),
        "script itself completes: {stdout:?} {stderr:?}"
    );
    assert!(
        stdout.contains("P0=1"),
        "element must fold to status 1: {stdout:?} {stderr:?}"
    );
    assert!(
        stdout.contains("ERR=[") && stdout.contains("printf: write error: Broken pipe"),
        "diagnostic must land in the stage's fd-2 file: {stdout:?} {stderr:?}"
    );
    assert!(
        !stderr.contains("write error"),
        "diagnostic must not leak to the ambient stderr: {stdout:?} {stderr:?}"
    );
}
