//! Regression pins for rubash#4305, rubash#4311, rubash#4312, and rubash#4313:
//! pipeline stages expand their command words once (memoized per stage)
//! before evaluating and pre-opening stage redirections.

use std::path::{Path, PathBuf};
use std::process::Command;

fn rubash_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rubash"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-issue4305-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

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

#[test]
fn issue4305_pipeline_stage_word_arith_error_does_not_create_redirect_target() {
    let dir = scratch("arith");
    let run = run_script(&dir, "rm -f e\necho $((8#8)) 2>e | cat\necho rc=$?\n");
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "rc=0\n");
    assert!(
        run.stderr.contains("value too great for base"),
        "expected arithmetic diagnostic on stderr, got: {:?}",
        run.stderr
    );
    assert!(
        !dir.join("e").exists(),
        "redirect target e must not be created when stage word expansion fails"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4312_pipeline_stage_nounset_does_not_create_redirect_target() {
    let dir = scratch("nounset");
    let run1 = run_script(
        &dir,
        "rm -f e1\nset -u\necho $((b)) 2>e1 | cat\necho after1\n",
    );
    assert_eq!(run1.code, Some(0));
    assert_eq!(run1.stdout, "after1\n");
    assert!(
        run1.stderr.contains("unbound variable"),
        "expected nounset diagnostic for $((b)), got: {:?}",
        run1.stderr
    );
    assert!(
        !dir.join("e1").exists(),
        "e1 must not be created when $((b)) fails under set -u"
    );

    let run2 = run_script(
        &dir,
        "rm -f e2\nset -u\necho $undef 2>e2 | cat\necho after2\n",
    );
    assert_eq!(run2.code, Some(0));
    assert_eq!(run2.stdout, "after2\n");
    assert!(
        run2.stderr.contains("unbound variable"),
        "expected nounset diagnostic for $undef, got: {:?}",
        run2.stderr
    );
    assert!(
        !dir.join("e2").exists(),
        "e2 must not be created when $undef fails under set -u"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4313_pipeline_stage_word_bind_is_visible_to_redirect_target() {
    let dir = scratch("bind");
    let run = run_script(&dir, "rm -f 5\necho $((x=5)) 2>$x | cat\n");
    assert_eq!(run.code, Some(0), "stderr: {:?}", run.stderr);
    assert_eq!(run.stdout, "5\n");
    assert!(
        !run.stderr.contains("ambiguous redirect"),
        "redirect target 2>$x must see x=5 bound by word expansion: {:?}",
        run.stderr
    );
    assert!(
        dir.join("5").exists(),
        "redirect target file '5' must be created"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4311_comsub_as_command_name_after_empty_word_runs_once() {
    let dir = scratch("comsub-cmd");
    let run = run_script(
        &dir,
        "rm -f CNT\n$undef $(echo y >> CNT; echo echo) hi | cat\nwc -l < CNT\n",
    );
    assert_eq!(run.code, Some(0), "stderr: {:?}", run.stderr);
    assert!(
        !run.stderr.contains("command not found"),
        "comsub command name must not be lost after empty word: {:?}",
        run.stderr
    );
    let lines: Vec<&str> = run.stdout.lines().collect();
    assert_eq!(lines.first().copied(), Some("hi"));
    assert_eq!(
        lines.get(1).map(|s| s.trim()),
        Some("1"),
        "comsub must run once, stdout: {:?}",
        run.stdout
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4305_dynamic_function_name_in_pipeline_stage_preserves_errexit() {
    let dir = scratch("dyn-func-errexit");
    let run = run_script(
        &dir,
        "set -e
f() { false; echo AFTER_VAR; }
n=f
$n | cat
x=
f$x | cat
echo SURVIVED
",
    );
    assert_eq!(
        run.stdout, "SURVIVED\n",
        "dynamic function name ($n or f$x) in a pipeline stage must preserve set -e inside the function body; got stdout={:?}, stderr={:?}",
        run.stdout, run.stderr
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4311_multifield_comsub_in_inline_stage_runs_once() {
    let dir = scratch("multifield-inline-comsub");
    let run = run_script(
        &dir,
        "rm -f CNT
echo seed | cat $(echo y >> CNT; echo f1 f2) 2>/dev/null
wc -l < CNT
",
    );
    assert_eq!(run.code, Some(0), "stderr: {:?}", run.stderr);
    let lines: Vec<&str> = run.stdout.lines().collect();
    assert_eq!(
        lines.first().map(|s| s.trim()),
        Some("1"),
        "multi-field command substitution in an inline pipeline stage must expand once, stdout: {:?}",
        run.stdout
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4305_comsub_function_name_in_pipeline_stage_preserves_errexit_and_runs_once() {
    let dir = scratch("comsub-func-errexit");
    let run = run_script(
        &dir,
        "set -e
f() { false; echo AFTER_COMSUB; }
rm -f CNT1 CNT2
$(echo y >> CNT1; echo f) | cat
`echo y >> CNT2; echo f` | cat
echo SURVIVED
wc -l < CNT1
wc -l < CNT2
",
    );
    assert_eq!(run.code, Some(0), "stderr: {:?}", run.stderr);
    let lines: Vec<&str> = run.stdout.lines().map(str::trim).collect();
    assert_eq!(
        lines,
        vec!["SURVIVED", "1", "1"],
        "comsub/backtick function name in pipeline stage must preserve set -e and expand once; stdout={:?}, stderr={:?}",
        run.stdout,
        run.stderr
    );
    let _ = std::fs::remove_dir_all(&dir);
}
