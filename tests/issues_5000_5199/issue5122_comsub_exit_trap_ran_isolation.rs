//! Regression pins for rubash#5122: in-place command substitution fast paths
//! (both AST and function) run on the caller's `Executor` and must bracket
//! `self.exit_trap_ran` across the child boundary just like `fork()`.
//!
//! Without saving/resetting/restoring `exit_trap_ran`:
//! 1. The first `$(f1)` sets `exit_trap_ran = true` on the parent executor,
//!    suppressing the EXIT trap of a subsequent `$(f2)`.
//! 2. The caller's own `trap ... EXIT` is also suppressed after `$(f1)`.
//! 3. Consecutive in-place AST command substitutions hit the same leak.
//! 4. A `$(f2)` executed inside the caller's EXIT trap preserves GNU bash
//!    behavior (suppressing its nested EXIT trap while running inside an outer EXIT trap).

use std::process::Command;

fn run_script(script: &str) -> (String, String, i32) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .output()
        .expect("spawn rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code().unwrap_or(-1),
    )
}

#[test]
fn issue5122_consecutive_function_comsub_exit_traps_both_fire() {
    let script = r#"
f1() { trap "echo trap1" EXIT; echo body1; }
f2() { trap "echo trap2" EXIT; echo body2; }
a=$(f1)
b=$(f2)
printf "a=[%s] b=[%s]\n" "$a" "$b"
"#;
    let (stdout, stderr, code) = run_script(script);
    assert_eq!(code, 0, "stderr={stderr:?}");
    assert_eq!(
        stdout, "a=[body1\ntrap1] b=[body2\ntrap2]\n",
        "stderr={stderr:?}"
    );
}

#[test]
fn issue5122_caller_exit_trap_survives_consecutive_comsubs() {
    let script = r#"
trap "echo outer" EXIT
f1() { trap "echo trap1" EXIT; echo body1; }
f2() { trap "echo trap2" EXIT; echo body2; }
a=$(f1)
b=$(f2)
printf "a=[%s] b=[%s]\n" "$a" "$b"
"#;
    let (stdout, stderr, code) = run_script(script);
    assert_eq!(code, 0, "stderr={stderr:?}");
    assert_eq!(
        stdout, "a=[body1\ntrap1] b=[body2\ntrap2]\nouter\n",
        "stderr={stderr:?}"
    );
}

#[test]
fn issue5122_consecutive_ast_comsub_exit_traps_both_fire() {
    let script = r#"
a=$(trap "echo t1" EXIT; echo b1)
b=$(trap "echo t2" EXIT; echo b2)
printf "a=[%s] b=[%s]\n" "$a" "$b"
"#;
    let (stdout, stderr, code) = run_script(script);
    assert_eq!(code, 0, "stderr={stderr:?}");
    assert_eq!(stdout, "a=[b1\nt1] b=[b2\nt2]\n", "stderr={stderr:?}");
}

#[test]
fn issue5122_comsub_inside_outer_exit_trap_matches_gnu_suppression() {
    let script = r#"
f2() { trap "echo trap2" EXIT; echo body2; }
trap 'x=$(f2); printf "x=[%s]\n" "$x"' EXIT
"#;
    let (stdout, stderr, code) = run_script(script);
    assert_eq!(code, 0, "stderr={stderr:?}");
    assert_eq!(stdout, "x=[body2]\n", "stderr={stderr:?}");
}
