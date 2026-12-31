//! trap.c run_debug_trap: under extdebug, status 2 inside a function or
//! sourced script forces a `return`. Expected output is GNU bash 5.3.20's.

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

const TRAP: &str = r#"shopt -s extdebug
trap 'case $BASH_COMMAND in "echo stop") (exit 2);; esac' DEBUG
"#;

#[test]
fn status_two_returns_from_the_function() {
    check(
        &format!("{TRAP}f() {{ echo 1; echo stop; echo 2; }}; f; echo after $?"),
        "1\nafter 2\n",
    );
    check(
        &format!(
            "{TRAP}h() {{ for i in 1 2; do echo h$i; echo stop; done; echo no; }}; h; echo h=$?"
        ),
        "h1\nh=2\n",
    );
    check(
        &format!("{TRAP}g() {{ if echo stop; then echo no; fi; echo no2; }}; g; echo g=$?"),
        "g=2\n",
    );
}

#[test]
fn status_two_at_top_level_only_skips_the_command() {
    check(&format!("{TRAP}echo stop; echo top=$?"), "top=0\n");
}
