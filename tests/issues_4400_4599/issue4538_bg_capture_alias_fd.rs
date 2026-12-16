//! rubash#4538: a background job's `>&3` or `>&2` inside `$(...)` must write
//! into the active capture when fd 3 / fd 2 was dup'd from the capture (`3>&1`
//! / `2>&1`) instead of leaking to the shell's real stdout.

use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_rubash");

#[test]
fn issue4538_background_job_capture_alias_fd_is_captured() {
    let script = r#"
echo "1:[$( { echo a >&3 & wait; } 3>&1 )]"
echo "2:[$( { echo b >&2 & wait; } 2>&1 )]"
echo "3:[$( { (echo c) >&3 & wait; } 3>&1 )]"
"#;
    let out = Command::new(BIN)
        .arg("-c")
        .arg(script)
        .stdin(Stdio::null())
        .output()
        .expect("run rubash");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "stderr={stderr}");
    assert_eq!(stdout, "1:[a]\n2:[b]\n3:[c]\n", "stderr={stderr}");
}
