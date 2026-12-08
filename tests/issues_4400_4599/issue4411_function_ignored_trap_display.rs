//! rubash#4411: `trap '' DEBUG` (and ERR/RETURN) is an ignored trap whose
//! `TRAP_STRING` is NULL in GNU bash, so function entry must not clear it and
//! `trap -p DEBUG` inside the function must still print `trap -- '' DEBUG`.

use std::process::Command;

fn run_rubash(script: &str) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn issue4411_trap_p_debug_shows_ignored_trap_inside_function() {
    let script = concat!("f() { trap -p DEBUG; }\n", "trap '' DEBUG\n", "f\n");
    let (code, stdout, stderr) = run_rubash(script);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "trap -- '' DEBUG\n");
}

#[test]
fn issue4411_non_empty_debug_trap_still_hidden_in_untraced_function() {
    let script = concat!("f() { trap -p DEBUG; }\n", "trap 'echo dbg' DEBUG\n", "f\n");
    let (code, stdout, stderr) = run_rubash(script);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert!(
        !stdout.contains("trap -- 'echo dbg' DEBUG"),
        "stdout: {stdout}"
    );
}
