//! Issue rubash#4315: with `shopt -s failglob`, a `case` command whose
//! redirect target failed to glob was aborted correctly (GNU's
//! `no match: zzz*` diagnostic, rc=1, body never runs) but the `case`
//! prepare path then still acted on the unexpanded word as a literal
//! filename: the truncate-output forms created a literal file named
//! `zzz*`, and the input form reported the same word a second time
//! (`zzz*: No such file or directory` from the compound fd-0 probe
//! open). GNU creates nothing and reports once. The case prepare arms
//! now consult `redirect_failglob_aborted` right after expansion like
//! the compound and brace-group prepares, and the compound fd-0 input
//! channel declines its probe diagnostic when the failglob verdict is
//! recorded, letting the fd-0 bind raise it instead (the same
//! decline/raise pair as the #4303 arithmetic verdict).

use std::path::{Path, PathBuf};
use std::process::Command;

fn rubash_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rubash"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-issue4315-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

struct Run {
    stdout: String,
    stderr: String,
}

/// Run `script` as a script file in `dir` (the scratch dir starts
/// empty, so the `zzz*` pattern matches nothing).
fn run_script(dir: &Path, script: &str) -> Run {
    std::fs::write(dir.join("case.sh"), script).expect("write case.sh");
    let output = Command::new(rubash_bin())
        .arg("case.sh")
        .current_dir(dir)
        .output()
        .expect("spawn rubash");
    Run {
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// The failglob diagnostic appears exactly once and the failed word is
/// never opened as a literal target (no second diagnostic, no file).
fn assert_single_failglob_diagnostic(run: &Run) {
    let no_match_lines = run
        .stderr
        .lines()
        .filter(|line| line.contains("no match: zzz*"))
        .count();
    assert_eq!(
        no_match_lines, 1,
        "expected exactly one failglob diagnostic, got stderr: {:?}",
        run.stderr
    );
    assert!(
        !run.stderr.contains("No such file or directory"),
        "the failed word must not be opened as a literal target, got stderr: {:?}",
        run.stderr
    );
}

#[test]
fn issue4315_case_stderr_redirect_failglob_creates_no_literal_file() {
    let dir = scratch("case-err");
    let run = run_script(
        &dir,
        "shopt -s failglob\ncase x in (x) echo BODY-RAN;; esac 2>zzz*\necho rc=$?\n",
    );
    assert_eq!(run.stdout, "rc=1\n", "stdout: {:?}", run.stdout);
    assert_single_failglob_diagnostic(&run);
    assert!(
        !dir.join("zzz*").exists(),
        "the literal target must not be created"
    );
}

#[test]
fn issue4315_case_stdout_redirect_failglob_creates_no_literal_file() {
    let dir = scratch("case-out");
    let run = run_script(
        &dir,
        "shopt -s failglob\ncase x in (x) echo BODY-RAN;; esac >zzz*\necho rc=$?\n",
    );
    assert_eq!(run.stdout, "rc=1\n", "stdout: {:?}", run.stdout);
    assert_single_failglob_diagnostic(&run);
    assert!(
        !dir.join("zzz*").exists(),
        "the literal target must not be created"
    );
}

#[test]
fn issue4315_case_input_redirect_failglob_reports_once() {
    let dir = scratch("case-input");
    let run = run_script(
        &dir,
        "shopt -s failglob\ncase x in (x) echo BODY-RAN;; esac <zzz*\necho rc=$?\n",
    );
    assert_eq!(run.stdout, "rc=1\n", "stdout: {:?}", run.stdout);
    assert_single_failglob_diagnostic(&run);
    assert!(
        !dir.join("zzz*").exists(),
        "the literal target must not be created"
    );
}

#[test]
fn issue4315_case_append_redirect_failglob_reports_once() {
    let dir = scratch("case-append");
    let run = run_script(
        &dir,
        "shopt -s failglob\ncase x in (x) echo BODY-RAN;; esac 2>>zzz*\necho rc=$?\n",
    );
    assert_eq!(run.stdout, "rc=1\n", "stdout: {:?}", run.stdout);
    assert_single_failglob_diagnostic(&run);
    assert!(
        !dir.join("zzz*").exists(),
        "the literal target must not be created"
    );
}

#[test]
fn issue4315_case_redirect_without_failglob_still_creates_literal_file() {
    let dir = scratch("case-nofg");
    let run = run_script(
        &dir,
        "case x in (x) echo BODY-RAN;; esac 2>zzz*\necho rc=$?\n",
    );
    assert_eq!(run.stdout, "BODY-RAN\nrc=0\n", "stdout: {:?}", run.stdout);
    assert_eq!(run.stderr, "", "stderr: {:?}", run.stderr);
    assert!(
        dir.join("zzz*").exists(),
        "without failglob the literal target is created"
    );
}

#[test]
fn issue4315_if_input_redirect_failglob_reports_once() {
    // The fd-0 input face is shared by every compound: the same
    // double report fired for `if` (and brace/while) input redirects,
    // and the same decline/raise pair covers them.
    let dir = scratch("if-input");
    let run = run_script(
        &dir,
        "shopt -s failglob\nif true; then echo BODY-RAN; fi <zzz*\necho rc=$?\n",
    );
    assert_eq!(run.stdout, "rc=1\n", "stdout: {:?}", run.stdout);
    assert_single_failglob_diagnostic(&run);
    assert!(
        !dir.join("zzz*").exists(),
        "the literal target must not be created"
    );
}
