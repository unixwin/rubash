//! rubash#4519: a single- or double-quoted word containing many `{...,...}`
//! groups must not trigger exponential brace-expansion time/memory in
//! pre-scan or command-substitution shortcuts.
//!
//! Previously `parameter_errors.rs` ran `expand_braces(&masked).len() > 1` on
//! the quote-stripped cooked word, building all 5^k combinations (1.35 GB at
//! k=10, >40 GB at k=12) only to check `.len() > 1` and discard the Vec.

use std::process::{Command, Stdio};

fn run_rubash(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn issue4519_single_quoted_json_array_does_not_blow_up() {
    let obj = r#"{"a":1,"b":2,"c":3,"d":4,"e":5}"#;
    let payload = vec![obj; 14].join(",");
    let script = format!("echo '{payload}'\n");
    let (stdout, stderr, code) = run_rubash(&script);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, format!("{payload}\n"));
}

#[test]
fn issue4519_double_quoted_and_comsub_json_array_do_not_blow_up() {
    let obj = r#"{a:1,b:2,c:3,d:4,e:5}"#;
    let payload = vec![obj; 14].join(",");
    let script = format!("echo \"{payload}\"\nx=$(echo '{payload}')\nprintf '%s\\n' \"${{#x}}\"\n");
    let (stdout, stderr, code) = run_rubash(&script);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, format!("{payload}\n{}\n", payload.len()));
}
