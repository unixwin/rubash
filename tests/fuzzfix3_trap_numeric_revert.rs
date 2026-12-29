//! trap.def trap_builtin: an all-digit first operand that names a signal resets every operand.
//! Expected output is GNU bash 5.3.20's.

use std::process::Command;

fn check(script: &str, expected: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        expected,
        "script: {script}\nstderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn all_listed_signals_are_reset() {
    check(r#"trap 'x' INT; trap 2 3; trap -p; echo $?"#, "0\n");
    check(
        r#"trap 'x' INT QUIT TERM; trap 2 3 15; trap -p; echo $?"#,
        "0\n",
    );
    check(r#"trap 'x' EXIT INT; trap 0 2; trap -p; echo $?"#, "0\n");
    check(
        r#"trap 'x' INT; trap 2 BOGUS 2>/dev/null; echo $?; trap -p"#,
        "1\n",
    );
}

#[test]
fn a_number_that_is_not_a_signal_is_an_action() {
    check(r#"trap 99 INT; trap -p"#, "trap -- '99' SIGINT\n");
}
