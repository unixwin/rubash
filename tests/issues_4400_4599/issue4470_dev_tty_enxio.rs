//! Issue rubash#4470: /dev/tty was a fake implementation — with no
//! controlling terminal, `echo x > /dev/tty` returned rc=0 and landed
//! the bytes wherever the Windows console mapping pointed (reported as
//! stdout pollution), and `read x < /dev/tty` blocked forever. GNU
//! semantics (oracle probes, Git Bash, 2026-12-14; the winlayer-fs
//! FS-D3 differential, both sides `test -t` notty):
//!
//! ```text
//! $ echo x > /dev/tty; echo "rc=$?"
//! bash: line 1: /dev/tty: No such device or address   (ENXIO)
//! rc=1
//! $ read x < /dev/tty; echo "rc=$?"
//! bash: line 1: /dev/tty: No such device or address
//! rc=1                                                (immediate)
//! ```
//!
//! POSIX open(2) resolves /dev/tty through the process's
//! controlling-terminal association and fails ENXIO when there is
//! none. The fix judges "has a controlling terminal" the way every
//! other terminal face of the shell already does (`test -t`:
//! GetConsoleMode on a standard handle) and gates every /dev/tty open
//! face on it; without one, the open fails ENXIO before the
//! `\\.\CON` mapping can bind. Children under `cargo test` always
//! have piped stdio, so these pins hold on console hosts and headless
//! CI alike — no gating needed (unlike the niubash#519 device-mode
//! legs, which need a real console and hand one in via stdin).

#![cfg(windows)]

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Run `script` under rubash with all three std handles piped — the
/// no-controlling-terminal shape the issue's AC is written against.
fn rubash(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env_remove("BASH_ENV")
        .env_remove("WINUXSH_ROOT")
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

const ENXIO: &str = "/dev/tty: No such device or address";

/// AC 1 (write face): `echo x > /dev/tty` fails with ENXIO and the
/// byte never reaches stdout — no rc=0, no fall-through.
#[test]
fn dev_tty_write_fails_enxio_without_stdout_pollution() {
    let (stdout, stderr, code) = rubash("echo x > /dev/tty; echo \"rc=$?\"");
    assert_eq!(code, Some(0), "script completes: {stdout:?} {stderr:?}");
    assert_eq!(stdout, "rc=1\n", "echo itself failed rc=1: {stdout:?}");
    assert!(
        stderr.contains(ENXIO),
        "GNU ENXIO diagnostic expected: {stderr:?}"
    );
    assert!(!stdout.contains('x'), "no byte falls to stdout: {stdout:?}");
}

/// AC 2 (read face): `read x < /dev/tty` fails ENXIO immediately —
/// never an infinite block on the console input buffer.
#[test]
fn dev_tty_read_fails_enxio_without_blocking() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg("read x < /dev/tty; echo \"rc=$?\"")
        .env_remove("BASH_ENV")
        .env_remove("WINUXSH_ROOT")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rubash");
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        match child.try_wait().expect("poll rubash") {
            Some(status) => break Some(status),
            None if Instant::now() >= deadline => break None,
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let Some(status) = status else {
        // The bug shape: an unbounded block. Kill and fail loudly.
        let _ = child.kill();
        let _ = child.wait();
        panic!("read x < /dev/tty must fail ENXIO, not block forever");
    };
    let output = child.wait_with_output().expect("collect output");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(
        status.code(),
        Some(0),
        "script completes: {stdout:?} {stderr:?}"
    );
    assert_eq!(stdout, "rc=1\n", "read itself failed rc=1: {stdout:?}");
    assert!(
        stderr.contains(ENXIO),
        "GNU ENXIO diagnostic expected: {stderr:?}"
    );
}

/// The same ENXIO verdict across the redirect faces the open ladders
/// serve: append, `exec` binds (write / readwrite / input), `2>`,
/// `&>`, and an external child's output target — one GNU shape, no
/// per-face drift (the registry-class point of the fix).
#[test]
fn dev_tty_enxio_across_redirect_faces() {
    // (redirect face, optional fd-teardown) — the teardown runs AFTER
    // the status capture so a closing `exec 3>&-` cannot reset $?.
    let faces = [
        ("echo x >>/dev/tty", ""),
        ("exec 3>/dev/tty", "exec 3>&-;"),
        ("exec 3<>/dev/tty", "exec 3>&- 3<&-;"),
        ("exec 4</dev/tty", "exec 4<&-;"),
        ("echo x 2>/dev/tty", ""),
        ("echo x &>/dev/tty", ""),
        ("eval 'ls' >/dev/tty", ""),
    ];
    for (face, teardown) in faces {
        let script = if teardown.is_empty() {
            format!("{face}; echo \"rc=$?\"")
        } else {
            format!("{face}; s=$?; {teardown} echo \"rc=$s\"")
        };
        let (stdout, stderr, code) = rubash(&script);
        assert_eq!(code, Some(0), "{face}: script completes: {stderr:?}");
        assert_eq!(
            stdout, "rc=1\n",
            "{face}: the redirect itself must fail rc=1"
        );
        assert!(
            stderr.contains(ENXIO),
            "{face}: GNU ENXIO diagnostic expected: {stderr:?}"
        );
    }
}

/// The byte that never landed anywhere (the writes fail at the open,
/// redir.c's redirection_error channel) and the shell stays coherent:
/// a redirect that fails does not run its command — `echo`'s output
/// line is absent, and a later redirect of the same command still
/// reports through fd 2. The write-through-to-stdout bug made the
/// command run with its bytes misdelivered; this pins the GNU
/// command-not-run shape.
#[test]
fn dev_tty_failed_open_does_not_run_the_command() {
    let (stdout, stderr, code) =
        rubash("{ echo MARK > /dev/tty; echo SAW=$?; } 2>/dev/null; echo done");
    assert_eq!(code, Some(0));
    // The failed redirect suppresses the element: no MARK, no SAW
    // (GNU: a failed open fails the whole simple command).
    assert!(
        !stdout.contains("MARK") && !stdout.contains("SAW=0"),
        "command must not run after the failed open: {stdout:?}"
    );
    assert!(
        stdout.contains("done"),
        "later commands still run: {stdout:?}"
    );
    let _ = stderr;
}
