//! rubash#4120 — a shell BORN in a deleted cwd (entry poison: the
//! startup getcwd fails, GNU prints the `shell-init:` line and
//! leaves the_current_working_directory NULL) owes the cd entry
//! re-derivation diagnostic on the first `cd`: GNU's
//! change_to_directory calls get_working_directory ("chdir") and
//! prints one `chdir:` line, exactly like the mid-session resetpwd
//! poison (rubash#3574). rubash printed only the `shell-init:` line
//! because the fresh-shell seed stored the failed capture's empty
//! logical cwd as Some("") instead of None, so the cd entry gate
//! (`logical_cwd.is_none()`) never saw the poison.
//!
//! The fix stores the empty adoption as None at both fresh-shell
//! seed points (Executor::new and the in-process child seed in
//! external_finish), making the birth poison the same state as the
//! resetpwd poison for every reader.
//!
//! Deliberately NOT pinned here: the $PWD VALUE bound by a relative
//! cd from the poisoned state (GNU binds the spelled `.` / `..`
//! against the NULL base; rubash binds a resolved destination) —
//! the separate PWD-value residual already recorded with
//! rubash#3574's cells. These cells assert only the diagnostics
//! and the statuses.
//!
//! Expectations measured against GNU bash 5.3.20 (script files,
//! cloud oracle, 2026-11-30), stdout and stderr separately.
//! Unix-only.

#![cfg(unix)]

use std::path::PathBuf;
use std::process::Command;

const SHELL_INIT_DIAGNOSTIC: &str = "shell-init: error retrieving current directory: getcwd: cannot access parent directories: No such file or directory\n";
const CHDIR_DIAGNOSTIC: &str = "chdir: error retrieving current directory: getcwd: cannot access parent directories: No such file or directory\n";
const PWD_DIAGNOSTIC: &str = "pwd: error retrieving current directory: getcwd: cannot access parent directories: No such file or directory\n";
const CD_DIAGNOSTIC: &str = "cd: error retrieving current directory: getcwd: cannot access parent directories: No such file or directory\n";

struct Tree {
    base: PathBuf,
}

fn make_tree(tag: &str) -> Tree {
    let base = std::env::temp_dir().join(format!(
        "rubash4120-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("gone")).expect("create gone");
    Tree { base }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// Spawn a shell whose cwd is deleted before it starts: a /bin/sh
/// wrapper cds into `gone`, removes it, then execs rubash on the
/// inner script — the entry-poison shape of rubash#4117's S2 cell.
fn run_entry_poisoned(tree: &Tree, inner: &str) -> (String, String, Option<i32>) {
    let inner_path = tree.base.join("inner.sh");
    std::fs::write(&inner_path, inner).expect("write inner script");
    let output = Command::new("/bin/sh")
        .arg("-c")
        .arg("cd \"$0\" || exit 9; rmdir \"$0\" || exit 9; exec \"$1\" \"$2\"")
        .arg(tree.base.join("gone"))
        .arg(env!("CARGO_BIN_EXE_rubash"))
        .arg(&inner_path)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run entry-poisoned rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

/// Run a script in a healthy shell (form A: the cwd is deleted
/// mid-session by the script itself).
fn run_script(tree: &Tree, script: &str) -> (String, String, Option<i32>) {
    let case = tree.base.join("case.sh");
    std::fs::write(&case, script).expect("write fixture");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&tree.base)
        .arg(&case)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn issue4120_entry_poisoned_cd_dot_emits_chdir_line() {
    // The filed face: shell-init at startup, then exactly one
    // `chdir:` line from the cd entry re-derivation — two
    // diagnostics in total, as GNU prints.
    let tree = make_tree("dot");
    let (stdout, stderr, code) = run_entry_poisoned(&tree, "cd .\necho \"rc=$?\"\n");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "rc=0\n");
    assert_eq!(
        stderr,
        format!("{SHELL_INIT_DIAGNOSTIC}{CHDIR_DIAGNOSTIC}")
    );
}

#[test]
fn issue4120_entry_poisoned_cd_dot_twice_emits_chdir_line_once() {
    // The first cd re-derives (and the move re-selects the inode);
    // the second cd owes no second line (GNU oracle, dot2 cell).
    let tree = make_tree("dot2");
    let (stdout, stderr, code) = run_entry_poisoned(&tree, "cd .\ncd .\necho \"rc=$?\"\n");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "rc=0\n");
    assert_eq!(
        stderr,
        format!("{SHELL_INIT_DIAGNOSTIC}{CHDIR_DIAGNOSTIC}")
    );
}

#[test]
fn issue4120_entry_poisoned_cd_dotdot_emits_chdir_line() {
    let tree = make_tree("dotdot");
    let (stdout, stderr, code) = run_entry_poisoned(&tree, "cd ..\necho \"rc=$?\"\n");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "rc=0\n");
    assert_eq!(
        stderr,
        format!("{SHELL_INIT_DIAGNOSTIC}{CHDIR_DIAGNOSTIC}")
    );
}

#[test]
fn issue4120_entry_poisoned_pwd_still_fails_with_pwd_line() {
    // Guard: the pwd face of the same state was already right and
    // must not move — shell-init, then one `pwd:` line per failing
    // pwd, status 1, no stdout path.
    let tree = make_tree("pwd");
    let (stdout, stderr, code) = run_entry_poisoned(
        &tree,
        "pwd\necho \"rc-pwd=$?\"\npwd -P\necho \"rc-pwdP=$?\"\n",
    );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "rc-pwd=1\nrc-pwdP=1\n");
    assert_eq!(
        stderr,
        format!("{SHELL_INIT_DIAGNOSTIC}{PWD_DIAGNOSTIC}{PWD_DIAGNOSTIC}")
    );
}

#[test]
fn issue4120_self_poisoned_cd_dot_keeps_cd_line() {
    // Form A guard (mid-session self-poison, no resetpwd): the
    // diagnostic is the verbatim arm's `cd:` line, one per `cd .`,
    // as before the fix (GNU oracle d01/d02 cells).
    let tree = make_tree("selfdot");
    let script = "d=$(mktemp -d); cd \"$d\" || exit 9; rmdir \"$d\"\ncd .\necho \"rc=$?\"\n";
    let (stdout, stderr, code) = run_script(&tree, script);
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "rc=0\n");
    assert_eq!(stderr, CD_DIAGNOSTIC);

    let tree = make_tree("selfdot2");
    let script = "d=$(mktemp -d); cd \"$d\" || exit 9; rmdir \"$d\"\ncd .\ncd .\necho \"rc=$?\"\n";
    let (stdout, stderr, code) = run_script(&tree, script);
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "rc=0\n");
    assert_eq!(stderr, format!("{CD_DIAGNOSTIC}{CD_DIAGNOSTIC}"));
}
