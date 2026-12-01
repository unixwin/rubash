//! Issue rubash#4304: the dynamic fd-var walk kept binding later entries
//! after an arithmetic error in an earlier redirect target
//! (`echo hi {w}>$((8#8)) {v}>ok.txt` bound v=10 and created ok.txt).
//! GNU bash 5.3.20 stops the walk at the first error: no later entry
//! binds, no file is created, the command fails at rc=1 and the script
//! continues (DISCARD). The walk now raises the gate's verdict for the
//! recorded arithmetic error, and undoes earlier binds for a disk
//! command (whose delivery the gate would have undone); builtins and
//! functions keep their earlier binds, as GNU does.

use std::path::{Path, PathBuf};
use std::process::Command;

fn rubash_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rubash"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-issue4304-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// Run `script` as a script file in `dir`; stdout/stderr go to files so
/// a diagnostic's routing is observable exactly.
fn run_script(dir: &Path, script: &str) -> Run {
    std::fs::write(dir.join("case.sh"), script).expect("write case.sh");
    let output = Command::new(rubash_bin())
        .arg("case.sh")
        .current_dir(dir)
        .output()
        .expect("spawn rubash");
    Run {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// The arithmetic diagnostic appears exactly once and no second
/// `ambiguous redirect` line is printed for the same word.
fn assert_single_arith_diagnostic(run: &Run) {
    let arith_lines = run
        .stderr
        .lines()
        .filter(|line| line.contains("value too great for base"))
        .count();
    assert_eq!(
        arith_lines, 1,
        "expected exactly one arithmetic diagnostic, got stderr: {:?}",
        run.stderr
    );
    assert!(
        !run.stderr.contains("ambiguous redirect"),
        "arithmetic error must not be re-reported as ambiguous redirect, got stderr: {:?}",
        run.stderr
    );
}

#[test]
fn issue4304_fdvar_walk_stops_at_arith_error_bad_first() {
    let dir = scratch("bad-first");
    let run = run_script(
        &dir,
        "echo hi {w}>$((8#8)) {v}>ok.txt\necho \"rc=$? v=${v:-unset} w=${w:-unset}\"\necho after\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1 v=unset w=unset\nafter\n");
    assert_single_arith_diagnostic(&run);
    // GNU binds nothing past the error: v stays unset and no file is created.
    assert!(
        !dir.join("ok.txt").exists(),
        "the later fd-var entry must not bind or create its file"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4304_fdvar_walk_stops_at_arith_error_good_first_still_binds() {
    let dir = scratch("good-first");
    let run = run_script(
        &dir,
        "echo hi {v}>ok.txt {w}>$((8#8))\necho \"rc=$? v=${v:-unset} w=${w:-unset}\"\necho after\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1 v=10 w=unset\nafter\n");
    assert_single_arith_diagnostic(&run);
    // The good entry before the error still binds (v=10) and creates its file.
    assert_eq!(
        std::fs::read_to_string(dir.join("ok.txt")).expect("read ok.txt"),
        ""
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4304_fdvar_walk_stops_at_arith_error_disk_good_first_undone() {
    let dir = scratch("disk-good-first");
    let run = run_script(
        &dir,
        "cat {v}>ok.txt {w}>$((8#8)) </dev/null\necho \"rc=$? v=${v:-unset} w=${w:-unset}\"\necho after\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1 v=unset w=unset\nafter\n");
    assert_single_arith_diagnostic(&run);
    // The good entry's file is still created, but the bind is undone for
    // a disk command, as the gate's dispatch undo did before this fix.
    assert!(
        dir.join("ok.txt").exists(),
        "the good entry's file is created even though its bind is undone"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4304_fdvar_walk_stops_at_arith_error_disk_bad_first() {
    let dir = scratch("disk-bad-first");
    let run = run_script(
        &dir,
        "cat {w}>$((8#8)) {v}>ok.txt </dev/null\necho \"rc=$? v=${v:-unset} w=${w:-unset}\"\necho after\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1 v=unset w=unset\nafter\n");
    assert_single_arith_diagnostic(&run);
    assert!(
        !dir.join("ok.txt").exists(),
        "the later fd-var entry must not bind or create its file"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4304_fdvar_walk_stops_at_arith_error_sameline() {
    let dir = scratch("sameline");
    let run = run_script(
        &dir,
        "echo hi {w}>$((8#8)) {v}>ok.txt; echo after-same-line\necho \"v=${v:-unset} w=${w:-unset}\"\n",
    );
    assert_eq!(run.code, Some(0));
    // The rest of the failing command's logical line is abandoned.
    assert_eq!(run.stdout, "v=unset w=unset\n");
    assert_single_arith_diagnostic(&run);
    assert!(
        !dir.join("ok.txt").exists(),
        "the later fd-var entry must not bind or create its file"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4304_fdvar_walk_stops_at_arith_error_posix_no_file() {
    let dir = scratch("posix");
    let run = run_script(
        &dir,
        "set -o posix\necho hi {w}>$((8#8)) {v}>ok.txt\necho after\n",
    );
    assert_eq!(run.code, Some(1));
    assert_eq!(run.stdout, "");
    assert_single_arith_diagnostic(&run);
    assert!(
        !dir.join("ok.txt").exists(),
        "the later fd-var entry must not bind or create its file"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4304_fdvar_walk_stops_at_arith_error_exec_bad_first() {
    let dir = scratch("exec-bad-first");
    let run = run_script(
        &dir,
        "exec {w}>$((8#8)) {v}>ok.txt\necho after\necho \"rc=$?\"\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "after\nrc=0\n");
    assert_single_arith_diagnostic(&run);
    assert!(
        !dir.join("ok.txt").exists(),
        "the later fd-var entry must not bind or create its file"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
