//! Issue rubash#4300: an arithmetic error inside a redirect target word
//! was reported twice (the arithmetic diagnostic, then
//! `$((...)): ambiguous redirect`) and the leaked error latch discarded
//! the NEXT command, aborting the script. GNU bash reports the arithmetic
//! diagnostic once, fails only the current command (rc=1) and keeps
//! going. The redirect gate now raises the same verdict the argument
//! position raises — a DISCARD for the plain evalerror class (the rest
//! of the command's logical line is abandoned; a `-c` string ends), a
//! FORCE_EOF for the fatal class (nounset, or POSIX-mode
//! non-interactive). A command substitution's own arithmetic failure
//! still reports `ambiguous redirect` for its genuinely empty result.

use std::path::{Path, PathBuf};
use std::process::Command;

fn rubash_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rubash"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-issue4300-{tag}-{}", std::process::id()));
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

fn run_c(script: &str) -> Run {
    let output = Command::new(rubash_bin())
        .args(["-c", script])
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
fn issue4300_redirect_target_arith_error_is_single_diagnostic_and_continues() {
    let dir = scratch("min");
    let run = run_script(&dir, "echo hi 2>$((8#8))\necho \"rc=$?\"\necho after\n");
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1\nafter\n");
    assert_single_arith_diagnostic(&run);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4300_redirect_target_arith_error_discards_rest_of_line() {
    let dir = scratch("sameline");
    let run = run_script(&dir, "echo hi 2>$((8#8)); echo after\necho line2\n");
    assert_eq!(run.code, Some(0));
    // GNU abandons the rest of the failing command's logical line.
    assert_eq!(run.stdout, "line2\n");
    assert_single_arith_diagnostic(&run);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4300_redirect_target_arith_error_posix_exits() {
    let dir = scratch("posix");
    let run = run_script(&dir, "set -o posix\necho hi 2>$((8#8))\necho after\n");
    assert_eq!(run.code, Some(1));
    assert_eq!(run.stdout, "");
    assert_single_arith_diagnostic(&run);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4300_redirect_target_arith_error_c_string_ends() {
    let run = run_c("echo hi 2>$((8#8)); echo after");
    assert_eq!(run.code, Some(1));
    assert_eq!(run.stdout, "");
    assert_single_arith_diagnostic(&run);
}

#[test]
fn issue4300_redirect_target_comsub_empty_still_ambiguous() {
    let dir = scratch("comsub");
    let run = run_script(
        &dir,
        "echo hi 2>$(echo $((8#8)))\necho \"rc=$?\"\necho after\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1\nafter\n");
    // The command substitution's empty output genuinely IS ambiguous:
    // GNU prints both lines here, and so must rubash.
    assert!(
        run.stderr.contains("value too great for base"),
        "expected the arithmetic diagnostic, got stderr: {:?}",
        run.stderr
    );
    assert!(
        run.stderr.contains("ambiguous redirect"),
        "expected the ambiguous-redirect line for the empty comsub result, got stderr: {:?}",
        run.stderr
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4300_redirect_target_parameter_error_still_aborts() {
    let dir = scratch("control");
    let run = run_script(&dir, "echo hi 2>${x:?boom}\necho after\n");
    assert_eq!(run.code, Some(1));
    assert_eq!(run.stdout, "");
    assert!(
        run.stderr.contains("boom"),
        "expected the parameter-error diagnostic, got stderr: {:?}",
        run.stderr
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4300_redirect_target_arith_error_null_command_discards_line() {
    let dir = scratch("null");
    let run = run_script(&dir, "2>$((8#8)); echo after\necho line2\n");
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "line2\n");
    assert_single_arith_diagnostic(&run);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4300_redirect_target_arith_error_function_call_discards_line() {
    let dir = scratch("func");
    let run = run_script(
        &dir,
        "f() { echo in-f; }; f 2>$((8#8)); echo after\necho line2\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "line2\n");
    assert_single_arith_diagnostic(&run);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4300_redirect_target_arith_error_mixed_fdvar_good_first() {
    let dir = scratch("fdvarmix");
    let run = run_script(
        &dir,
        "echo hi {v}>ok.txt {w}>$((8#8))\necho \"rc=$? v=${v:-unset} w=${w:-unset}\"\necho after\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=1 v=10 w=unset\nafter\n");
    assert_single_arith_diagnostic(&run);
    // The good fd-var entry still binds (v=10) and creates its file;
    // `echo hi` itself goes to stdout, so the file is empty.
    assert_eq!(
        std::fs::read_to_string(dir.join("ok.txt")).expect("read ok.txt"),
        ""
    );
    let _ = std::fs::remove_dir_all(&dir);
}
