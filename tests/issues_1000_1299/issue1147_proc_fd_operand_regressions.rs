//! niubash#1147 — the /proc fd emulation layer wedged external
//! command spawns on a pipe-backed fd 0 and could not enumerate fd
//! directories.
//!
//! The wedge: an external command whose argv carried a
//! `/proc/$$/fd/0` operand never spawned — the operand pass drained
//! the shell's live inherited stdin to EOF before exec, and a
//! held-open pipe (a terminal session's stdin, ble.sh's load path)
//! never delivers EOF. The child process was never created; the
//! shell froze with zero CPU. The enumeration gap was the twin
//! face: `compgen -G '/proc/$BASHPID/fd/*'` answered empty and an
//! external `ls /proc/$$/fd/` answered ENOENT, because the /proc
//! directory layer had no fd tail and glob had no fd feed.
//!
//! These pins are Windows-only: on POSIX the literal spelling is
//! served by the real procfs and none of this machinery engages.
//! GNU parity for the shapes is definitional (the operand pass must
//! not consume the shell's stdin; /proc/self/fd enumerates the
//! process's descriptors), verified against GNU bash 5.3.20 and
//! MSYS2 bash on the report's machine.

#![cfg(windows)]

use super::common;

use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::Duration;

fn minimal_path() -> String {
    let mut path = r"C:\Windows\System32".to_string();
    let git_usr_bin = r"C:\Program Files\Git\usr\bin";
    if std::path::Path::new(git_usr_bin).is_dir() {
        path.push(';');
        path.push_str(git_usr_bin);
    }
    path
}

/// Spawn rubash running `script` with its stdin a pipe whose write
/// end the TEST holds open and never writes or closes: the
/// held-open pipe shape of the report (a host process's stdin
/// relay). The returned ChildStdin must stay alive for the whole
/// run — dropping it would hand the shell the EOF the bug waited
/// for and mask the wedge.
fn spawn_held_pipe_stdin(script: &str) -> (Child, ChildStdin) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rubash"));
    cmd.args(["-c", script])
        .env_clear()
        .env("PATH", minimal_path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn rubash");
    let held = child.stdin.take().expect("child stdin pipe");
    (child, held)
}

fn spawn_null_stdin(script: &str) -> Child {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rubash"));
    cmd.args(["-c", script])
        .env_clear()
        .env("PATH", minimal_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd.spawn().expect("spawn rubash")
}

/// The report's core shape, pid spelling: an external command with
/// a `/proc/$$/fd/0` operand must SPAWN (and fail or succeed on its
/// own terms) while the shell's stdin pipe stays open. Before the
/// fix this never returned — the operand drain waited for an EOF
/// the held pipe never sends. `findstr` is the consumer: a System32
/// tool present on every Windows, outside every synthetic-path
/// consumer class.
#[test]
fn issue1147_external_fd0_operand_held_pipe_spawns() {
    let (mut child, _held) =
        spawn_held_pipe_stdin("findstr zzz /proc/$$/fd/0\necho SPAWNED-PID-FORM");
    let outcome = common::wait_bounded(&mut child, Duration::from_secs(30));
    let stdout = String::from_utf8_lossy(&outcome.stdout).into_owned();
    assert!(
        !outcome.timed_out,
        "shell wedged on the fd-0 operand drain (child pid {}); stdout: {stdout}",
        outcome.pid
    );
    assert!(
        stdout.contains("SPAWNED-PID-FORM"),
        "the external command must spawn and the script continue; stdout: {stdout}"
    );
}

/// The `self` spelling of the same face.
#[test]
fn issue1147_external_fd0_operand_self_spelling_spawns() {
    let (mut child, _held) =
        spawn_held_pipe_stdin("findstr zzz /proc/self/fd/0\necho SPAWNED-SELF-FORM");
    let outcome = common::wait_bounded(&mut child, Duration::from_secs(30));
    let stdout = String::from_utf8_lossy(&outcome.stdout).into_owned();
    assert!(
        !outcome.timed_out,
        "shell wedged on the fd-0 operand drain (child pid {}); stdout: {stdout}",
        outcome.pid
    );
    assert!(
        stdout.contains("SPAWNED-SELF-FORM"),
        "the external command must spawn and the script continue; stdout: {stdout}"
    );
}

/// The enumeration face ble.sh's load path depends on:
/// `compgen -G` over the fd directory lists the shell's actual
/// descriptors, in both the `self` and the numeric `$BASHPID`
/// spellings. Before the fix both answered empty.
#[test]
fn issue1147_compgen_fd_dir_enumerates() {
    let mut child = spawn_null_stdin(
        "compgen -G '/proc/self/fd/[0-9]*'\ncompgen -G \"/proc/$BASHPID/fd/[0-9]*\"",
    );
    let outcome = common::wait_bounded(&mut child, Duration::from_secs(30));
    let stdout = String::from_utf8_lossy(&outcome.stdout).into_owned();
    assert!(
        !outcome.timed_out,
        "compgen run timed out; stdout: {stdout}"
    );
    for fd in ["0", "1", "2"] {
        let want = format!("/proc/self/fd/{fd}");
        assert!(
            stdout.lines().any(|line| line == want),
            "compgen -G must list {want}; stdout: {stdout}"
        );
    }
    assert!(
        stdout
            .lines()
            .any(|line| line.starts_with("/proc/") && line.ends_with("/fd/0")),
        "the BASHPID spelling must enumerate too; stdout: {stdout}"
    );
}

/// The ordinary pathname-expansion face over the fd directory.
#[test]
fn issue1147_glob_fd_dir_enumerates() {
    let mut child = spawn_null_stdin("echo /proc/self/fd/[0-9]*");
    let outcome = common::wait_bounded(&mut child, Duration::from_secs(30));
    let stdout = String::from_utf8_lossy(&outcome.stdout).into_owned();
    assert!(!outcome.timed_out, "glob run timed out; stdout: {stdout}");
    assert!(
        stdout.contains("/proc/self/fd/0"),
        "glob must expand the fd directory; stdout: {stdout}"
    );
}

/// The non-hanging face must not change shape: with a regular-file
/// stdin the fd-0 operand still reaches the child (the reopen-path
/// serve), the command runs, and the script continues.
#[test]
fn issue1147_external_fd0_operand_file_stdin_served() {
    let dir = std::env::temp_dir().join("rubash-issue1147-file-stdin");
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let file_path = dir.join("stdin.txt");
    std::fs::write(&file_path, b"needle\n").expect("write stdin file");
    let file = std::fs::File::open(&file_path).expect("open stdin file");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rubash"));
    cmd.args(["-c", "findstr zzz /proc/$$/fd/0\necho FILE-FACE-DONE"])
        .env_clear()
        .env("PATH", minimal_path())
        .stdin(Stdio::from(file))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn rubash");
    let outcome = common::wait_bounded(&mut child, Duration::from_secs(30));
    let stdout = String::from_utf8_lossy(&outcome.stdout).into_owned();
    assert!(
        !outcome.timed_out,
        "file-stdin face must not wedge; stdout: {stdout}"
    );
    assert!(
        stdout.contains("FILE-FACE-DONE"),
        "the external command must run on the file face; stdout: {stdout}"
    );
}
