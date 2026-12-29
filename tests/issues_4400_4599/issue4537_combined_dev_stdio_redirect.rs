//! rubash#4537: `$(cmd &>/dev/stdout)`, `$(cmd &>>/dev/stdout)`,
//! `$( { cmd &>/dev/fd/3; } 3>&1 )`, and `$(cmd >&/dev/stdout)` with external
//! commands must capture stdout/stderr instead of leaking to the terminal or
//! trying to open a literal `&/dev/stdout` file.

use std::fs;
use std::process::{Command, Stdio};

fn run_rubash_in_dir(script: &str, dir: &std::path::Path) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .current_dir(dir)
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
fn issue4537_external_combined_dev_stdio_redirects_stay_in_capture() {
    let dir = std::env::temp_dir().join(format!("rubash_issue4537_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");

    let (stdout, stderr, code) = run_rubash_in_dir(
        r#"printf 'X\n' > in
echo "1:[$(sort in &>/dev/stdout)]"
echo "2:[$( { sort in &>/dev/fd/3; } 3>&1 )]"
echo "3:[$(sort in >&/dev/stdout)]"
echo "4:[$(sort in &>>/dev/stdout)]"
{ sort in &>>/dev/stdout; } | sed 's/^/5:/'
"#,
        &dir,
    );

    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "1:[X]\n2:[X]\n3:[X]\n4:[X]\n5:X\n");
}
