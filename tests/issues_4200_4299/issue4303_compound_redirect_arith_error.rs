//! Issue rubash#4303: an arithmetic error inside a compound command's
//! redirect target was reported twice (the arithmetic diagnostic, then
//! `: Is a directory` / `: No such file or directory` from the compound
//! binder opening the empty target) and the leaked error latch discarded
//! the NEXT command. GNU bash reports the arithmetic diagnostic once,
//! fails only the current command (rc=1) and keeps going. The compound
//! prepare arms (if/while/for/loop, brace group, case) and the compound
//! binder (output, numbered-input, fd-0 input) now consult the #4300
//! shared helper `redirect_target_arithmetic_error` right after
//! expansion and raise its verdict — a DISCARD for the plain evalerror
//! class, a FORCE_EOF for the fatal class (POSIX-mode non-interactive).

use std::path::{Path, PathBuf};
use std::process::Command;

fn rubash_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rubash"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-issue4303-{tag}-{}", std::process::id()));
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

/// The arithmetic diagnostic appears exactly once and the binder never
/// opens the empty target (no second `: Is a directory` /
/// `: No such file or directory` line for the same word).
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
        !run.stderr.contains("Is a directory"),
        "the binder must not open the empty target, got stderr: {:?}",
        run.stderr
    );
    assert!(
        !run.stderr.contains("No such file or directory"),
        "the binder must not open the empty target, got stderr: {:?}",
        run.stderr
    );
}

#[test]
fn issue4303_if_redirect_arith_error_discards_rest_of_line() {
    let dir = scratch("if-same");
    let run = run_script(
        &dir,
        "if true; then echo in-if; fi 2>$((8#8)); echo after\necho line2\n",
    );
    assert_eq!(run.code, Some(0));
    // GNU abandons the rest of the failing command's logical line.
    assert_eq!(run.stdout, "line2\n");
    assert_single_arith_diagnostic(&run);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4303_if_redirect_arith_error_continues_with_rc_1() {
    let dir = scratch("if-multi");
    let run = run_script(
        &dir,
        "if true; then echo in-if; fi 2>$((8#8))\necho \"rc=$?\"\necho line2\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1\nline2\n");
    assert_single_arith_diagnostic(&run);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4303_while_redirect_arith_error_continues_with_rc_1() {
    let dir = scratch("while-multi");
    let run = run_script(
        &dir,
        "while false; do echo x; done 2>$((8#8))\necho \"rc=$?\"\necho line2\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1\nline2\n");
    assert_single_arith_diagnostic(&run);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4303_group_redirect_arith_error_continues_with_rc_1() {
    let dir = scratch("group-multi");
    let run = run_script(
        &dir,
        "{ echo in-group; } 2>$((8#8))\necho \"rc=$?\"\necho line2\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1\nline2\n");
    assert_single_arith_diagnostic(&run);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4303_until_redirect_arith_error_discards_rest_of_line() {
    let dir = scratch("until-same");
    let run = run_script(
        &dir,
        "until true; do echo x; done 2>$((8#8)); echo after\necho line2\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "line2\n");
    assert_single_arith_diagnostic(&run);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4303_for_redirect_arith_error_discards_rest_of_line() {
    let dir = scratch("for-same");
    let run = run_script(
        &dir,
        "for i in 1 2; do echo $i; done 2>$((8#8)); echo after\necho line2\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "line2\n");
    assert_single_arith_diagnostic(&run);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4303_if_stdout_redirect_arith_error_continues_with_rc_1() {
    let dir = scratch("if-out");
    let run = run_script(
        &dir,
        "if true; then echo in-if; fi >$((8#8))\necho \"rc=$?\"\necho line2\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1\nline2\n");
    assert_single_arith_diagnostic(&run);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4303_if_stdin_redirect_arith_error_continues_with_rc_1() {
    let dir = scratch("if-stdin");
    let run = run_script(
        &dir,
        "if true; then echo in-if; fi <$((8#8))\necho \"rc=$?\"\necho line2\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1\nline2\n");
    assert_single_arith_diagnostic(&run);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4303_if_append_redirect_arith_error_continues_with_rc_1() {
    let dir = scratch("if-append");
    let run = run_script(
        &dir,
        "if true; then echo in-if; fi 2>>$((8#8))\necho \"rc=$?\"\necho line2\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1\nline2\n");
    assert_single_arith_diagnostic(&run);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4303_if_dup_redirect_arith_error_continues_with_rc_1() {
    let dir = scratch("if-dup");
    let run = run_script(
        &dir,
        "if true; then echo in-if; fi 2>&$((8#8))\necho \"rc=$?\"\necho line2\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1\nline2\n");
    assert_single_arith_diagnostic(&run);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4303_if_numbered_input_redirect_arith_error_continues_with_rc_1() {
    let dir = scratch("if-numinput");
    let run = run_script(
        &dir,
        "if true; then echo in-if; fi 3<$((8#8))\necho \"rc=$?\"\necho line2\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1\nline2\n");
    assert_single_arith_diagnostic(&run);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4303_case_redirect_arith_error_continues_with_rc_1() {
    let dir = scratch("case");
    let run = run_script(
        &dir,
        "case x in x) echo in-case;; esac 2>$((8#8))\necho \"rc=$?\"\necho line2\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1\nline2\n");
    assert_single_arith_diagnostic(&run);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4303_if_redirect_arith_error_posix_exits() {
    let dir = scratch("posix");
    let run = run_script(
        &dir,
        "set -o posix\nif true; then echo in-if; fi 2>$((8#8))\necho after\n",
    );
    assert_eq!(run.code, Some(1));
    assert_eq!(run.stdout, "");
    assert_single_arith_diagnostic(&run);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4303_if_legal_redirect_unchanged() {
    let dir = scratch("legal");
    let run = run_script(
        &dir,
        "if true; then echo in-if; fi 2>err.txt; echo after\necho line2\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "in-if\nafter\nline2\n");
    assert_eq!(run.stderr, "");
    assert_eq!(
        std::fs::read_to_string(dir.join("err.txt")).expect("read err.txt"),
        ""
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4303_if_nounset_redirect_still_aborts() {
    let dir = scratch("nounset");
    let run = run_script(
        &dir,
        "if true; then echo in-if; fi 2>${x:?boom}\necho \"rc=$?\"\necho line2\n",
    );
    assert_eq!(run.code, Some(1));
    assert_eq!(run.stdout, "");
    assert!(
        run.stderr.contains("boom"),
        "expected the parameter-error diagnostic, got stderr: {:?}",
        run.stderr
    );
    let _ = std::fs::remove_dir_all(&dir);
}
