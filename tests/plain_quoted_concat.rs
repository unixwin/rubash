//! Double-quoted words of literal text and plain `$name` parameters take a
//! short expansion; every other shape and shell state takes the general one.
//! Both must give the output of GNU bash 5.3.20, recorded in the fixtures.

use std::path::Path;
use std::process::Command;

fn check(name: &str) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/plain_quoted_concat");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&dir)
        .arg(format!("{name}.sh"))
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash");
    let expected = std::fs::read_to_string(dir.join(format!("{name}.stdout")))
        .expect("read expected output")
        .replace("\r\n", "\n");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        expected,
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn values_and_variable_kinds() {
    check("names");
}

#[cfg(unix)]
#[test]
fn assignments_and_eval() {
    check("assign");
}

#[test]
fn shell_states_that_decline() {
    check("states");
}
