//! Issue unixwin/rubash#4284: Malformed cross-line compound assignment:
//! error line attribution and recovery must align with GNU bash.

use std::path::PathBuf;
use std::process::{Command, Stdio};

fn temp_script(tag: &str, body: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "rubash_issue4284_{tag}_{}.sh",
        std::process::id()
    ));
    std::fs::write(&path, body).expect("write script");
    path
}

fn run_script(tag: &str, body: &str) -> (i32, String, String) {
    let path = temp_script(tag, body);
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(&path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_file(&path);
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn issue4284_cross_line_unclosed_quote_compound_assign_attributes_line_and_recovers() {
    let script = "f=('a'\"b\"'c)\nprintf '<%s>\\n' \"${f[0]}\"\necho AFTER\n";
    let (code, stdout, stderr) = run_script("repro_after", script);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "AFTER\n", "stderr: {stderr}");
    assert!(
        stderr.contains("line 2: syntax error near unexpected token `<'"),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains("line 2: `printf '<%s>\\n' \"${f[0]}\"'"),
        "stderr: {stderr}"
    );
}

#[test]
fn issue4284_cross_line_unclosed_quote_compound_assign_two_lines_exits_one() {
    let script = "f=('a'\"b\"'c)\nprintf '<%s>\\n' \"${f[0]}\"\n";
    let (code, stdout, stderr) = run_script("repro_two_lines", script);
    assert_eq!(code, 1, "stderr: {stderr}");
    assert_eq!(stdout, "", "stderr: {stderr}");
    assert!(
        stderr.contains("line 2: syntax error near unexpected token `<'"),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains("line 2: `printf '<%s>\\n' \"${f[0]}\"'"),
        "stderr: {stderr}"
    );
}

#[test]
fn issue4284_cross_line_closed_compound_assign_ctrl_op_attributes_line_and_recovers() {
    let script = "f=(a\n< b)\necho AFTER\n";
    let (code, stdout, stderr) = run_script("closed_multiline", script);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "AFTER\n", "stderr: {stderr}");
    assert!(
        stderr.contains("line 2: syntax error near unexpected token `<'"),
        "stderr: {stderr}"
    );
    assert!(stderr.contains("line 2: `< b)'"), "stderr: {stderr}");
}

#[test]
fn issue4284_declare_compound_assign_ctrl_op_attributes_line_and_recovers() {
    let script = "declare -a f=(a\n< b)\necho AFTER\n";
    let (code, stdout, stderr) = run_script("declare_multiline", script);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "AFTER\n", "stderr: {stderr}");
    assert!(
        stderr.contains("line 2: syntax error near unexpected token `<'"),
        "stderr: {stderr}"
    );
    assert!(stderr.contains("line 2: `< b)'"), "stderr: {stderr}");
}

#[test]
fn issue4284_posix_mode_aborts_after_compound_assign_token_error() {
    let script = "set -o posix\nf=('a'\"b\"'c)\nprintf '<%s>\\n' \"${f[0]}\"\necho AFTER\n";
    let (code, stdout, stderr) = run_script("posix_abort", script);
    assert_eq!(code, 1, "stderr: {stderr}");
    assert_eq!(stdout, "", "stderr: {stderr}");
    assert!(
        stderr.contains("line 3: syntax error near unexpected token `<'"),
        "stderr: {stderr}"
    );
}
