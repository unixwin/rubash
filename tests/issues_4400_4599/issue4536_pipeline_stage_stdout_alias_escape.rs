//! rubash#4536: `{ a | b >&4; } | c` and `$(a | b >&4)` where fd 4 is a
//! pre-capture copy of stdout (`exec 4>&1`) must send `b`'s output to the
//! real stdout instead of re-capturing it into the enclosing pipeline or
//! command substitution.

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
fn issue4536_pipeline_external_last_stage_stdout_alias_escapes_capture() {
    let (stdout, stderr, code) = run_rubash(
        r#"exec 4>&1
{ echo out | cat >&4; } | sed 's/^/next:/'
v=$(echo cap | cat >&4)
echo "v=[$v]"
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "out\ncap\nv=[]\n");
}
