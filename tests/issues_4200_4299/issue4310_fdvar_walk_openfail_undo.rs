//! Issue rubash#4310: the dynamic fd-var walk's open-failure path
//! leaked earlier binds for disk commands. The walk returns
//! `Ok(true)` (redirect_failed) on an open failure and the applier's
//! call site in `execute_command` returns `Ok(())` without dispatch,
//! so the dispatch-class undo never ran: `cat {v}>ok4.txt
//! {w}>/missing` left `v=10` in the parent. GNU bash 5.3.20 applies a
//! disk command's redirects in the forked child, so the bind dies
//! with the child (`v` unset) while the earlier file stays created.
//! The walk now undoes its own binds on the failed path for disk
//! commands only; in-process commands (builtins, functions, exec,
//! `[[ ]]`) keep their earlier binds, as GNU's redir_varassign
//! persists in the shell's own process.

use std::path::{Path, PathBuf};
use std::process::Command;

fn rubash_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rubash"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-issue4310-{tag}-{}", std::process::id()));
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

fn assert_diag_count(run: &Run, needle: &str, expected: usize) {
    let count = run.stderr.matches(needle).count();
    assert_eq!(
        count, expected,
        "expected {expected} occurrence(s) of {needle:?}, got stderr: {:?}",
        run.stderr
    );
}

#[test]
fn issue4310_openfail_disk_good_first_undoes_bind_keeps_file() {
    let dir = scratch("disk-good-first");
    let run = run_script(
        &dir,
        "cat {v}>ok4.txt {w}>/definitely/missing/dir/x\nrc=$?\necho \"rc=$rc v=${v:-unset} w=${w:-unset}\"\necho after\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1 v=unset w=unset\nafter\n");
    assert_diag_count(&run, "No such file or directory", 1);
    assert!(
        dir.join("ok4.txt").exists(),
        "the earlier redirect's file must stay created (only the bind is undone)"
    );
}

#[test]
fn issue4310_openfail_disk_two_binds_both_undone() {
    let dir = scratch("disk-two-binds");
    let run = run_script(
        &dir,
        "cat {v}>ok1.txt {u}>ok2.txt {w}>/definitely/missing/dir/x\nrc=$?\necho \"rc=$rc v=${v:-unset} u=${u:-unset} w=${w:-unset}\"\necho after\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1 v=unset u=unset w=unset\nafter\n");
    assert_diag_count(&run, "No such file or directory", 1);
    assert!(dir.join("ok1.txt").exists());
    assert!(dir.join("ok2.txt").exists());
}

#[test]
fn issue4310_openfail_disk_input_side_undoes_bind() {
    let dir = scratch("disk-input-side");
    let run = run_script(
        &dir,
        "cat {v}>ok.txt {w}</definitely/missing/dir/x\nrc=$?\necho \"rc=$rc v=${v:-unset} w=${w:-unset}\"\necho after\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1 v=unset w=unset\nafter\n");
    assert_diag_count(&run, "No such file or directory", 1);
    assert!(dir.join("ok.txt").exists());
}

#[test]
fn issue4310_openfail_disk_dir_target_undoes_bind() {
    let dir = scratch("disk-dir-target");
    let run = run_script(
        &dir,
        "mkdir adir\ncat {v}>ok.txt {w}>adir\nrc=$?\necho \"rc=$rc v=${v:-unset} w=${w:-unset}\"\necho after\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1 v=unset w=unset\nafter\n");
    assert_diag_count(&run, "Is a directory", 1);
    assert!(dir.join("ok.txt").exists());
}

#[test]
fn issue4310_openfail_disk_bad_first_binds_nothing() {
    let dir = scratch("disk-bad-first");
    let run = run_script(
        &dir,
        "cat {w}>/definitely/missing/dir/x {v}>ok5.txt\nrc=$?\necho \"rc=$rc v=${v:-unset} w=${w:-unset}\"\necho after\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1 v=unset w=unset\nafter\n");
    assert_diag_count(&run, "No such file or directory", 1);
    assert!(
        !dir.join("ok5.txt").exists(),
        "the walk stops at the failing entry: the later target is never created"
    );
}

#[test]
fn issue4310_openfail_builtin_good_first_keeps_bind() {
    let dir = scratch("builtin-good-first");
    let run = run_script(
        &dir,
        "echo hi {v}>ok.txt {w}>/definitely/missing/dir/x\nrc=$?\necho \"rc=$rc v=${v:-unset} w=${w:-unset}\"\necho after\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1 v=10 w=unset\nafter\n");
    assert_diag_count(&run, "No such file or directory", 1);
    assert!(dir.join("ok.txt").exists());
}

#[test]
fn issue4310_openfail_function_good_first_keeps_bind() {
    let dir = scratch("function-good-first");
    let run = run_script(
        &dir,
        "f() { echo in-f; }\nf {v}>ok.txt {w}>/definitely/missing/dir/x\nrc=$?\necho \"rc=$rc v=${v:-unset} w=${w:-unset}\"\necho after\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1 v=10 w=unset\nafter\n");
    assert_diag_count(&run, "No such file or directory", 1);
    assert!(dir.join("ok.txt").exists());
}

#[test]
fn issue4310_openfail_cond_good_first_keeps_bind() {
    let dir = scratch("cond-good-first");
    let run = run_script(
        &dir,
        "[[ x = x ]] {v}>ok.txt {w}>/definitely/missing/dir/x\nrc=$?\necho \"rc=$rc v=${v:-unset} w=${w:-unset}\"\necho after\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1 v=10 w=unset\nafter\n");
    assert_diag_count(&run, "No such file or directory", 1);
    assert!(dir.join("ok.txt").exists());
}
