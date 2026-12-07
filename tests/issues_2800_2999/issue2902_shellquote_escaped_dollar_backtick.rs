//! Regression pins for rubash#4405 (Refs #2902, modernish shellquote.t D0):
//! An escaped backtick (`\``) later in an unquoted assignment or command word
//! must not drop an earlier `\$` escape (or `\"` / `\\`) during quote removal.

use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

fn run_script(body: &str) -> (String, String, Option<i32>) {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join("rubash-issue4405");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("probe-{}-{seq}.sh", std::process::id()));
    fs::write(&path, format!("{body}\n")).unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(&path)
        .env_remove("BASH_ENV")
        .env_remove("WINUXSH_ROOT")
        .output()
        .expect("run rubash");
    let _ = fs::remove_file(&path);
    (
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n"),
        out.status.code(),
    )
}

#[test]
fn set_u_unquoted_assignment_escaped_dollar_before_escaped_backtick() {
    let (stdout, stderr, code) = run_script(
        "set -u\n\
         v2=\\$d\\`\n\
         echo \"v2=[$v2]\"",
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "v2=[$d`]\n");
}

#[test]
fn set_u_unquoted_command_word_and_mixed_escapes_with_backtick() {
    let (stdout, stderr, code) = run_script(
        "set -u\n\
         v1=\\$a\\\"b\\\\c\\`\n\
         printf '%s\\n' \"$v1\" \\$d\\`",
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "$a\"b\\c`\n$d`\n");
}
