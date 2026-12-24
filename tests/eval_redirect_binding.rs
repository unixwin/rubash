//! `eval` runs its string against ONE binding of its own redirections, as
//! GNU bash does (execute_cmd.c execute_builtin_or_function applies them
//! once around eval_builtin). Expected output is GNU bash 5.3.20's.

use std::path::PathBuf;
use std::process::{Command, Output};

fn scratch_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rubash-eval-redir-binding-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn run(tag: &str, script: &str) -> Output {
    let dir = scratch_dir(tag);
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&dir)
        .args(["-c", script])
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    output
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn noclobber_accepts_the_file_eval_itself_created() {
    let output = run(
        "noclobber",
        "set -C; eval 'echo a; echo b' >n; echo rc=$?; while read -r l; do echo $l; done <n",
    );
    assert_eq!(stdout(&output), "rc=0\na\nb\n");
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
}

#[test]
fn every_command_of_the_string_writes_to_the_one_binding() {
    let output = run(
        "one-binding",
        "eval 'echo a; echo b >&2; echo c' >o 2>&1; while read -r l; do echo $l; done <o",
    );
    assert_eq!(stdout(&output), "a\nb\nc\n");
}

#[test]
fn noclobber_still_refuses_an_existing_file() {
    let output = run(
        "noclobber-existing",
        "echo old >o; set -C; eval 'echo new' >o; echo rc=$?; read -r l <o; echo $l",
    );
    assert_eq!(stdout(&output), "rc=1\nold\n");
}
