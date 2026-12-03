//! Issue rubash#4252: on macOS, when an exiting parent shell spawned an
//! output process substitution (`>(...)`) and a pipe-capturing caller
//! (`Command::output()`) waited for pipe EOF before calling `waitpid`,
//! the parent sat as an unreaped zombie while the child initialized.
//! `stamped_spawner_gone` used `kill(pid, 0)` on non-Linux Unix, which
//! reported the zombie as alive, rejecting respawn provenance and
//! skipping `stdio_aliases` cleanup; combined with non-CLOEXEC stdio
//! staging duplicates landing on fd 10+, `{ true; } 8>/dev/null 8>&10-`
//! saw fd 10 open and emitted empty stderr.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-issue4252-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn run_script(dir: &Path, body: &str) -> (String, String, Option<i32>) {
    std::fs::write(dir.join("probe.sh"), body).expect("write probe.sh");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("probe.sh")
        .current_dir(dir)
        .output()
        .expect("run rubash probe.sh");
    let stdout = String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n");
    let stderr = String::from_utf8_lossy(&output.stderr).replace("\r\n", "\n");
    (stdout, stderr, output.status.code())
}

#[test]
fn issue4252_output_procsub_fd10_diag_captured_across_immediate_exit() {
    let dir = scratch("fd10_diag");
    let (out, err, code) = run_script(&dir, "echo hi > >({ true; } 8>/dev/null 8>&10-)\n");
    assert_eq!(out, "");
    assert_eq!(
        err,
        "probe.sh: redirection error: cannot duplicate fd: Bad file descriptor\n\
         probe.sh: line 1: 10: Bad file descriptor\n"
    );
    assert_eq!(code, Some(0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4252_output_procsub_stdout_and_stderr_captured_after_exit() {
    let dir = scratch("stdio_capture");
    let (out, err, code) = run_script(
        &dir,
        "echo hi > >(echo procsub_stdout; echo procsub_stderr >&2)\n",
    );
    assert_eq!(out, "procsub_stdout\n");
    assert_eq!(err, "procsub_stderr\n");
    assert_eq!(code, Some(0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4252_output_procsub_captured_in_comsub_without_wait() {
    let dir = scratch("comsub_capture");
    let (out, err, code) = run_script(
        &dir,
        "o=$(echo hi > >(echo comsub_ok))\nprintf 'o=[%s]\\n' \"$o\"\n\
         e=$( { echo hi > >({ true; } 8>/dev/null 8>&99-); } 2>&1 )\nprintf 'e=[%s]\\n' \"$e\"\n",
    );
    assert_eq!(out, "o=[comsub_ok]\ne=[probe.sh: redirection error: cannot duplicate fd: Bad file descriptor\nprobe.sh: line 3: 99: Bad file descriptor]\n", "stderr: {err}");
    assert_eq!(err, "");
    assert_eq!(code, Some(0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4252_slow_output_procsub_does_not_block_shell_exit() {
    let dir = scratch("nonblocking");
    std::fs::write(dir.join("probe.sh"), "echo hi > >(sleep 10)\n").expect("write probe.sh");
    let start = Instant::now();
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("probe.sh")
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn rubash");
    let status = child.wait().expect("wait for rubash");
    let elapsed = start.elapsed();
    assert_eq!(status.code(), Some(0));
    assert!(
        elapsed < Duration::from_secs(5),
        "shell exit took {:?}; must not block on slow procsub body",
        elapsed
    );
    let _ = std::fs::remove_dir_all(&dir);
}
