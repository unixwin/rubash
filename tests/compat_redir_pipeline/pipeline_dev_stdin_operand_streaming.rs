//! An fd-0 operand (`/dev/stdin`, `/dev/fd/0`) naming the stage's OWN
//! live stream must stream, never drain. Two Windows faces of the
//! niubash#1497 family (rubash#206/#761/#4925):
//!
//! 1. A stage redirected from a device (`cat /dev/stdin < /dev/urandom`):
//!    the concurrent spawner's Fix 2a fallback (#5461) declined the whole
//!    pipeline to the sequential driver whenever a member carried a
//!    non-file input target plus an fd-0 operand, and the sequential
//!    driver has no backpressure — it read the unbounded device to
//!    completion before the consumer started.
//! 2. A middle stage fed by the pipeline itself (`yes | cat /dev/stdin`):
//!    no redirect is involved, but the spawner still computed
//!    `DevOperandStdin::Reader` for the stage, and materialization
//!    drained the live pipe reader into a temp file — upstream ran to
//!    EOF before the child existed, which an unbounded producer never
//!    reaches.
//!
//! GNU hands the child the literal word and the real descriptor
//! (execute_cmd.c:2620 execute_pipeline connects the members;
//! shell_execve passes argv unchanged), so the child resolves
//! `/dev/stdin` against the fd 0 it already owns. The fix keeps the
//! word literal (`DevOperandStdin::OwnStream`) on both faces; a regular
//! file redirect keeps the #5461 Fix 2b path delivery (the S5 guard
//! below).
//!
//! Rework (captain adjudication of the CodeRabbit Major on #5569): on
//! the pipeline-feed face, OwnStream is now class-gated. A consumer
//! whose class resolves the literal (WinuxCmd runtime, POSIX-layer
//! programs — `consumer_resolves_dev_stdin`) keeps the stream; a
//! native consumer with no such layer cannot open the literal at all,
//! so it receives a bounded spool of the feed as a temp path
//! (`DevOperandStdin::Spooled`, cap `PIPELINE_FEED_SPOOL_CAP`) — the
//! delivery base gave it — and an unbounded feed fails the stage
//! loudly instead of draining forever. The spool logic is
//! unit-tested in `dev_fd_operands::tests`; the finite-feed shape is
//! pinned below with a resolving consumer, and the non-resolving
//! consumer's Windows face is pending the captain's X299
//! re-verification, like the rest of this file.
//!
//! Caliber: these pins are GREEN on Linux main (the Unix spawner never
//! drained) and RED on Windows main — the captain's X299 A/B measured
//! main hanging the full timeout on the first case (12.7 s at an 18.8
//! MB plateau, vs the fixed build's shape in the sibling suite). The
//! Windows face is pending the captain's X299 re-verification. The 10 s
//! watchdog only bounds the regression case; a correct run finishes in
//! milliseconds.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "rubash-devstdin-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        Scratch { dir }
    }

    fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Run `-c script` in `dir`, failing instead of waiting forever when the
/// pipeline regresses to a drain (harness shape shared with
/// pipeline_stderr_redirect_streaming). Stdout comes back as raw bytes:
/// the urandom shapes are binary, and a lossy String conversion would
/// expand invalid sequences and corrupt the byte count.
fn run(s: &Scratch, script: &str) -> (Vec<u8>, String, i32) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .current_dir(s.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn shell");

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        // Fail early if a regression collects the unbounded producer.
        #[cfg(target_os = "linux")]
        if let Ok(status) = fs::read_to_string(format!("/proc/{}/status", child.id())) {
            let rss_kib = status
                .lines()
                .find_map(|line| line.strip_prefix("VmRSS:"))
                .and_then(|rss| rss.split_whitespace().next()?.parse::<usize>().ok());
            if rss_kib.is_some_and(|rss| rss > 96 * 1024) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("pipeline exceeded 96 MiB RSS: {script}");
            }
        }
        match child.try_wait().expect("poll shell") {
            Some(_) => break,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("pipeline did not terminate: {script}");
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    }

    let output = child.wait_with_output().expect("collect output");
    (
        output.stdout,
        String::from_utf8_lossy(&output.stderr).to_string(),
        output.status.code().unwrap_or(-1),
    )
}

#[test]
fn device_redirect_stdin_operand_streams_from_urandom() {
    let s = Scratch::new("urandom");
    let (out, err, rc) = run(&s, "cat /dev/stdin < /dev/urandom | head -c 6");
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out.len(), 6, "stdout: {out:?}, stderr: {err}");
}

#[test]
fn device_redirect_stdin_operand_streams_from_zero() {
    let s = Scratch::new("zero");
    let (out, err, rc) = run(&s, "cat /dev/stdin < /dev/zero | head -c 6");
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out, [0u8; 6], "stdout: {out:?}, stderr: {err}");
}

#[test]
fn device_redirect_fd0_operand_streams_from_urandom() {
    let s = Scratch::new("fd0");
    let (out, err, rc) = run(&s, "cat /dev/fd/0 < /dev/urandom | head -c 6");
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out.len(), 6, "stdout: {out:?}, stderr: {err}");
}

#[test]
fn pipeline_feed_stdin_operand_streams() {
    let s = Scratch::new("feed");
    let (out, err, rc) = run(&s, "yes | cat /dev/stdin | head -c 6");
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out, b"y\ny\ny\n");
}

#[test]
fn pipestatus_for_pipeline_feed_stdin_operand() {
    let s = Scratch::new("psfeed");
    let (out, err, rc) = run(
        &s,
        "yes | cat /dev/stdin | head -c 6\necho \"ps=${PIPESTATUS[*]}\"",
    );
    assert_eq!(rc, 0, "stderr: {err}");
    // GNU shape (captain probe, bash 5.2.21 screening): cat's buffered
    // write meets the reader head already closed, so cat takes the
    // SIGPIPE death too — 141 141 0, with and without the operand.
    assert_eq!(
        String::from_utf8_lossy(&out),
        "y\ny\ny\nps=141 141 0\n",
        "stderr: {err}"
    );
}

// The CodeRabbit shape on #5569: a FINITE pipeline feed read through
// the operand must deliver its bytes, not a failed open. The consumer
// here resolves the literal; the non-resolving class takes the
// bounded spool to the same bytes (unit-tested, Windows face pending
// X299 re-verification).
#[test]
fn pipeline_feed_stdin_operand_finite_feed() {
    let s = Scratch::new("finitefeed");
    let (out, err, rc) = run(&s, "printf '1\\n2\\n3\\n' | cat /dev/stdin");
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out, b"1\n2\n3\n");
}

// S5 guard (#5461 Fix 2b): a regular-file redirect still delivers the
// operand by path — the OwnStream reroute must not reach this arm.
#[test]
fn file_redirect_stdin_operand_keeps_path_delivery() {
    let s = Scratch::new("file");
    fs::write(s.path().join("input.txt"), b"aaa").unwrap();
    let (out, err, rc) = run(&s, "cat /dev/stdin < input.txt | head -c 3");
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out, b"aaa");
}
