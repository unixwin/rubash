//! POSIX-pty execution-level regression for rubash#4412: the
//! interactive prompt must be emitted exactly once per prompt cycle.
//!
//! GNU anchor (bash 5.3.20, same pexpect wiring): one prompt emission
//! per cycle. Pre-fix, the REPL rendered the prompt on stderr and the
//! tty editor's first repaint painted it again; the duplicate stayed
//! in an expect-style driver's buffer and poisoned the next status
//! probe — the failure that errored 2272 of 2296 bash-completion
//! suite cases at fixture setup (rubash#2905) before any completion
//! behavior could be tested.
//!
//! The driver skips itself (exit 2) where python3 or the pty module
//! is unavailable (the face is Unix-pty only).

use std::process::{Command, Stdio};

const DRIVER: &str = "tests/interactive/support/pty_prompt_probe.py";

fn python_interpreter() -> Option<String> {
    for candidate in ["python3", "python"] {
        let ok = Command::new(candidate)
            .arg("-c")
            .arg("import pty")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        if ok {
            return Some(candidate.to_string());
        }
    }
    None
}

/// Run the named legs through the pty driver and require every one to
/// report PASS. The driver prints `leg=PASS` / `leg=FAIL detail` lines
/// and exits 2 (with a `SKIP` line) when no POSIX pty is available.
fn run_pty_legs(legs: &[&str]) {
    let Some(python) = python_interpreter() else {
        eprintln!("skip: python3 with pty module not available");
        return;
    };
    let mut cmd = Command::new(&python);
    cmd.arg(env!("CARGO_MANIFEST_DIR").to_string() + "/" + DRIVER)
        .arg(env!("CARGO_BIN_EXE_rubash"))
        .args(legs)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = cmd
        .output()
        .expect("failed to spawn the pty driver (is python3 on PATH?)");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    eprintln!("driver output:\n{stdout}");
    if !stderr.trim().is_empty() {
        eprintln!("driver stderr:\n{stderr}");
    }
    if stdout.trim_start().starts_with("SKIP") {
        eprintln!("skip: pty driver reports unavailable dependencies");
        return;
    }
    assert!(
        output.status.success(),
        "pty prompt legs failed (see driver output above)"
    );
    for leg in legs {
        assert!(
            stdout.contains(&format!("{leg}=PASS")),
            "leg {leg} did not report PASS (driver output above)"
        );
    }
}

/// rubash#4412: one prompt emission per cycle across a startup read
/// and two echo round-trips, each command's output readable before
/// the following prompt.
#[test]
fn pty_prompt_emitted_once_per_cycle_4412() {
    run_pty_legs(&["single-prompt"]);
}
