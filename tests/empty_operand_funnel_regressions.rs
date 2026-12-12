//! niubash#1243 regression pins: the empty operand must resolve to
//! ENOENT, never to the current directory.
//!
//! The emulated coreutils arms (rm/cp/chmod/mkfifo/mkdir/touch in
//! `src/executor/external_file_builtins.rs`) share one operand funnel:
//! `shell_path_to_windows` -> `session_path` -> `cp_operand_root`.
//! An empty word survived the funnel as an empty path, and the two
//! anchoring steps then turned "nothing" into the session cwd itself:
//! `session_path` joined it onto the cwd, and the unix arm of
//! `cp_operand_root` rewrote it to "." under a dead-cwd anchor (its
//! comment even called that a normalization). Every arm drinking from
//! the funnel inherited the misresolution:
//!
//! - `rm -rf ""` removed the cwd's CONTENTS (real data loss: a
//!   packaging script's cleanup trap emptied a working tree);
//! - `cp file ""` aimed the copy at the cwd, i.e. at the source
//!   file's own path (an unrelated layout silently overwrites);
//! - `chmod 755 ""` chmod'ed the cwd directory and reported success;
//! - `mkfifo ""` reported `File exists` (the cwd exists).
//!
//! GNU coreutils resolves "" in the kernel: every open/stat of an
//! empty path fails ENOENT, `rm -f ""` is a silent success, and
//! nothing is ever created, removed, or modified. These pins drive
//! the real shell binary in a sentinel-bearing scratch directory and
//! assert exactly that, per arm.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn shell_bin() -> PathBuf {
    if let Some(path) = option_env!("CARGO_BIN_EXE_rubash") {
        return PathBuf::from(path);
    }
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(profile)
        .join(if cfg!(windows) {
            "rubash.exe"
        } else {
            "rubash"
        })
}

struct Output {
    stdout: String,
    stderr: String,
}

fn run_in_dir(dir: &Path, script: &str) -> Output {
    let output = Command::new(shell_bin())
        .args(["-c", script])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("spawn shell");
    Output {
        stdout: String::from_utf8_lossy(&output.stdout).to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).replace('\r', ""),
    }
}

/// A scratch directory holding `sentinel.txt` and `d/inner.txt` — the
/// canaries every assertion below checks for survival.
fn scratch(tag: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("rubash-empty-operand-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("d")).expect("scratch dir");
    std::fs::write(dir.join("sentinel.txt"), b"sentinel\n").expect("sentinel");
    std::fs::write(dir.join("d").join("inner.txt"), b"inner\n").expect("inner");
    dir
}

fn assert_sentinels_intact(dir: &Path) {
    assert_eq!(
        std::fs::read(dir.join("sentinel.txt")).expect("sentinel must survive"),
        b"sentinel\n",
        "sentinel.txt must be untouched"
    );
    assert_eq!(
        std::fs::read(dir.join("d").join("inner.txt")).expect("inner must survive"),
        b"inner\n",
        "d/inner.txt must be untouched"
    );
}

#[test]
fn rm_rf_empty_operand_removes_nothing() {
    let dir = scratch("rm-rf");
    let out = run_in_dir(&dir, "rm -rf \"\"; echo rc=$?");
    assert_eq!(out.stdout.trim(), "rc=0", "stderr={:?}", out.stderr);
    assert_sentinels_intact(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rm_rf_single_quoted_empty_word_removes_nothing() {
    let dir = scratch("rm-rf-sq");
    let out = run_in_dir(&dir, "rm -rf ''; echo rc=$?");
    assert_eq!(out.stdout.trim(), "rc=0", "stderr={:?}", out.stderr);
    assert_sentinels_intact(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rm_rf_empty_variable_expansion_removes_nothing() {
    let dir = scratch("rm-rf-var");
    let out = run_in_dir(&dir, "EMPTY=; rm -rf \"$EMPTY\"; echo rc=$?");
    assert_eq!(out.stdout.trim(), "rc=0", "stderr={:?}", out.stderr);
    assert_sentinels_intact(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rm_plain_empty_operand_is_enoent() {
    let dir = scratch("rm-plain");
    let out = run_in_dir(&dir, "rm \"\"; echo rc=$?");
    assert_eq!(out.stdout.trim(), "rc=1", "stderr={:?}", out.stderr);
    assert!(
        out.stderr.contains("cannot remove ''") && out.stderr.contains("No such file or directory"),
        "stderr={:?}",
        out.stderr
    );
    assert_sentinels_intact(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rm_force_empty_operand_is_silent_and_removes_nothing() {
    let dir = scratch("rm-f");
    let out = run_in_dir(&dir, "rm -f \"\"; echo rc=$?");
    assert_eq!(out.stdout.trim(), "rc=0", "stderr={:?}", out.stderr);
    assert_eq!(out.stderr, "", "rm -f \"\" must be silent");
    assert_sentinels_intact(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cp_empty_destination_creates_and_modifies_nothing() {
    let dir = scratch("cp-dest");
    // Source inside d/: the pre-fix resolution aimed the copy at the
    // cwd, which would have CREATED ./inner.txt next to the sentinel.
    let out = run_in_dir(&dir, "cp d/inner.txt \"\"; echo rc=$?");
    assert_eq!(out.stdout.trim(), "rc=1", "stderr={:?}", out.stderr);
    assert!(
        out.stderr.contains("''") && out.stderr.contains("No such file or directory"),
        "stderr={:?}",
        out.stderr
    );
    assert!(
        !dir.join("inner.txt").exists(),
        "no copy may appear in the cwd"
    );
    assert_sentinels_intact(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cp_empty_source_is_enoent_and_creates_nothing() {
    let dir = scratch("cp-src");
    let out = run_in_dir(&dir, "cp \"\" dest; echo rc=$?");
    assert_eq!(out.stdout.trim(), "rc=1", "stderr={:?}", out.stderr);
    assert!(
        out.stderr.contains("''") && out.stderr.contains("No such file or directory"),
        "stderr={:?}",
        out.stderr
    );
    assert!(!dir.join("dest").exists(), "dest must not be created");
    assert_sentinels_intact(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn chmod_empty_operand_is_enoent_not_silent_success() {
    let dir = scratch("chmod");
    let out = run_in_dir(&dir, "chmod 755 \"\"; echo rc=$?");
    assert_eq!(out.stdout.trim(), "rc=1", "stderr={:?}", out.stderr);
    assert!(
        out.stderr.contains("cannot access ''") && out.stderr.contains("No such file or directory"),
        "stderr={:?}",
        out.stderr
    );
    assert_sentinels_intact(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mkfifo_empty_operand_is_enoent() {
    let dir = scratch("mkfifo");
    let out = run_in_dir(&dir, "mkfifo \"\"; echo rc=$?");
    assert_eq!(out.stdout.trim(), "rc=1", "stderr={:?}", out.stderr);
    assert!(
        out.stderr.contains("''") && out.stderr.contains("No such file or directory"),
        "stderr={:?}",
        out.stderr
    );
    assert_sentinels_intact(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mkdir_p_empty_operand_is_enoent() {
    let dir = scratch("mkdir");
    let out = run_in_dir(&dir, "mkdir -p \"\"; echo rc=$?");
    assert_eq!(out.stdout.trim(), "rc=1", "stderr={:?}", out.stderr);
    assert!(
        out.stderr.contains("No such file or directory"),
        "stderr={:?}",
        out.stderr
    );
    assert_sentinels_intact(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn touch_empty_operand_is_enoent() {
    let dir = scratch("touch");
    let out = run_in_dir(&dir, "touch \"\"; echo rc=$?");
    assert_eq!(out.stdout.trim(), "rc=1", "stderr={:?}", out.stderr);
    assert!(
        out.stderr.contains("No such file or directory"),
        "stderr={:?}",
        out.stderr
    );
    assert_sentinels_intact(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}
