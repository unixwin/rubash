//! Regression pins for rubash#4725:
//! - `trap ... CONT` must fire when `kill -CONT $$` (or a cross-process
//!   `kill -CONT <pid>`) delivers SIGCONT to a rubash shell.
//! - Untrapped `SIGCONT` (default disposition or after `trap - CONT`) and
//!   explicitly ignored `trap '' CONT` must remain non-fatal no-ops rather
//!   than exiting with `128 + SIGCONT`.

use std::process::{Command, Stdio};

fn run_rubash(script: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .stdin(Stdio::null())
        .output()
        .expect("run rubash")
}

#[test]
fn issue4725_trap_sigcont_fires_on_self_kill() {
    let out = run_rubash("trap 'echo cont' CONT; kill -CONT $$; echo aftercont");
    assert!(
        out.status.success(),
        "expected exit 0, got {:?}, stderr={}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        "cont\naftercont\n"
    );
}

#[test]
fn issue4725_untrapped_sigcont_is_non_fatal() {
    let out = run_rubash("kill -CONT $$; echo alive");
    assert!(
        out.status.success(),
        "expected exit 0, got {:?}, stderr={}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        "alive\n"
    );
}

#[test]
fn issue4725_ignored_and_reset_sigcont_are_non_fatal() {
    let ignored = run_rubash("trap '' CONT; kill -CONT $$; echo ignored");
    assert!(
        ignored.status.success(),
        "expected exit 0, got {:?}, stderr={}",
        ignored.status.code(),
        String::from_utf8_lossy(&ignored.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&ignored.stdout).replace("\r\n", "\n"),
        "ignored\n"
    );

    let reset = run_rubash("trap 'echo cont' CONT; trap - CONT; kill -CONT $$; echo reset");
    assert!(
        reset.status.success(),
        "expected exit 0, got {:?}, stderr={}",
        reset.status.code(),
        String::from_utf8_lossy(&reset.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&reset.stdout).replace("\r\n", "\n"),
        "reset\n"
    );
}
