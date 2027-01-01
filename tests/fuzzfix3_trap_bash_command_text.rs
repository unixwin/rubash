//! BASH_COMMAND for `(( ))`, arithmetic `for` expressions and `[[ ]]`, as
//! print_cmd.c renders them. Expected output is GNU bash 5.3.20's.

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

const TRAP: &str = "trap 'echo \"<$BASH_COMMAND>\"' DEBUG\n";

#[test]
fn arithmetic_commands_keep_their_spacing() {
    check(
        &format!("{TRAP}((1+1)); (( 2 + 2 ))"),
        "<((1+1))>\n<(( 2 + 2 ))>\n",
    );
}

#[test]
fn arithmetic_for_expressions_are_wrapped() {
    check(
        &format!("{TRAP}for ((i = 0; i<1; i++)); do :; done"),
        "<((i = 0))>\n<((i<1))>\n<:>\n<((i++))>\n<((i<1))>\n",
    );
}

#[test]
fn empty_arithmetic_for_expressions_fire_as_one() {
    check(
        &format!("{TRAP}for ((;;)); do break; done"),
        "<((1))>\n<((1))>\n<break>\n",
    );
}

#[test]
fn a_bare_conditional_term_prints_with_n() {
    check(
        &format!("{TRAP}x=a; [[ $x && ! y ]]"),
        "<x=a>\n<[[ -n $x && ! -n y ]]>\n",
    );
}
