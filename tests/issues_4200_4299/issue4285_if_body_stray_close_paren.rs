// Issue #4285: `echo )` inside an `if` body (or condition / elif / else body)
// must be rejected as a syntax error (exit code 2), matching GNU bash.

use std::process::Command;

fn rubash_bin() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_rubash"))
}

#[test]
fn stray_close_paren_in_if_then_body_is_syntax_error() {
    for script in [
        "if true; then echo ); fi",
        "if true; then :; elif true; then echo ); fi",
        "if true; then :; else echo ); fi",
        "if echo ); then :; fi",
    ] {
        let output = Command::new(rubash_bin())
            .args(["-c", script])
            .output()
            .expect("spawn rubash");
        assert_eq!(
            output.status.code(),
            Some(2),
            "expected exit code 2 for {script:?}, got status {:?}, stderr: {:?}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr)
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("syntax error near unexpected token `)'"),
            "expected syntax error near `)' for {script:?}, got stderr: {stderr:?}"
        );
    }
}
