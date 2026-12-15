//! rubash#4475 — ulimit must not accept (and read back) values it cannot
//! enforce: `ulimit -n 99999999` was silently accepted rc=0 and read back
//! above the hard limit the shell itself reports (1048576), and a
//! guard-style `ulimit -f 1 || exit` sailed through because `-f`'s set
//! was accepted-and-ignored bookkeeping.
//!
//! Windows faces only: there the emulation's one enforced resource is
//! `-n` (the fd allocator consults the cell's soft side), so every other
//! resource's set is refused with the Git Bash oracle's "cannot modify
//! limit: Invalid argument" rc 1 and a `-n` hard raise is refused with
//! "Operation not permitted". The unix faces of the same AC are carried
//! by the kernel-backed `ulimit -f` + dd SIGXFSZ pins (rubash#1493,
//! rubash#2697, rubash#2769), where the set legitimately succeeds and
//! the kernel does the guarding.

#![cfg(windows)]

use std::path::PathBuf;
use std::process::Command;

struct ScratchDir(PathBuf);

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch_dir(tag: &str) -> ScratchDir {
    let dir = std::env::temp_dir().join(format!(
        "rubash-4475-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    ScratchDir(dir)
}

/// The issue's title scenario: the guard must trip. GNU stops the script
/// because the set fails; rubash now refuses the unenforceable set the
/// same way (rc 1), so the `||` arm runs and the guarded body is not
/// reached.
#[test]
fn guard_script_trips_on_unenforceable_file_size_set() {
    let dir = scratch_dir("guard");
    let script = dir.0.join("guard.sh");
    std::fs::write(
        &script,
        "ulimit -f 1 || { echo GUARD-TRIPPED; exit 1; }\necho REACHED-PAST-GUARD\n",
    )
    .expect("write script");

    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("guard.sh")
        .current_dir(&dir.0)
        .output()
        .expect("run rubash");

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(stdout, "GUARD-TRIPPED\n", "stdout: {stdout:?}");
    assert!(
        stderr.contains("ulimit: file size: cannot modify limit: Invalid argument"),
        "stderr: {stderr:?}"
    );
    assert_eq!(output.status.code(), Some(1), "the guard's exit 1 must win");
    assert!(
        !stdout.contains("REACHED-PAST-GUARD"),
        "the guarded body must not run"
    );
}

/// The issue's seed probe: a top-level `-n` set above the self-reported
/// hard limit must fail with the Git Bash oracle's errno text, and the
/// read-back must stay at the enforced defaults — never echo the
/// rejected value.
#[test]
fn set_above_hard_limit_is_rejected_and_readback_unchanged() {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args([
            "-c",
            "ulimit -n 99999999\necho \"rc=$?\"\necho \"soft=$(ulimit -Sn)\"\necho \"hard=$(ulimit -Hn)\"",
            "rubash4475",
        ])
        .output()
        .expect("run rubash");

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(
        stdout, "rc=1\nsoft=10240\nhard=1048576\n",
        "stdout: {stdout:?}"
    );
    assert!(
        stderr.contains("open files: cannot modify limit: Operation not permitted"),
        "stderr: {stderr:?}"
    );
}

/// The one enforced resource still sets for real: a plain no-flag set
/// within the hard moves soft|hard and the read-back reflects it (the
/// fd allocator consumes the cell — see the rubash#773 exhaustion pins).
#[test]
fn open_files_set_within_hard_still_succeeds_and_reads_back() {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args([
            "-c",
            "ulimit -n 2048\necho \"rc=$?\"\necho \"soft=$(ulimit -Sn)\"\necho \"hard=$(ulimit -Hn)\"",
            "rubash4475",
        ])
        .output()
        .expect("run rubash");

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert_eq!(stdout, "rc=0\nsoft=2048\nhard=2048\n", "stdout: {stdout:?}");
}
