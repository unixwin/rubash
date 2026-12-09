//! Issue rubash#4472: opening `/proc/self/environ` for input redirection hung
//! on Windows because `install_bytes_read_pipe` / `install_read_bytes` wrote
//! the full environment block synchronously into a 4 KiB default anonymous
//! pipe before returning the read handle.

#![cfg(any(windows, target_os = "linux"))]

use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_rubash");

fn run_with_large_env(script: &str) -> (Option<i32>, String, String) {
    let big_val = "x".repeat(8192);
    let out = Command::new(BIN)
        .args(["-c", script])
        .env("RUBASH_4472_BIG", &big_val)
        .stdin(Stdio::null())
        .output()
        .expect("run rubash");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn issue4472_exec_redirect_proc_self_environ_does_not_hang() {
    let script = r#"
exec 9< /proc/self/environ
found=0
while IFS= read -r -d '' e <&9; do
  case "$e" in RUBASH_4472_BIG=*) found=1; break;; esac
done
exec 9<&-
echo "EXEC_FOUND=$found"
"#;
    let (code, stdout, stderr) = run_with_large_env(script);
    assert_eq!(code, Some(0), "stderr={stderr}");
    assert_eq!(stdout, "EXEC_FOUND=1\n");
}

#[test]
fn issue4472_loop_redirect_proc_self_environ_does_not_hang() {
    let script = r#"
found=0
while IFS= read -r -d '' e; do
  case "$e" in RUBASH_4472_BIG=*) found=1; break;; esac
done < /proc/self/environ
echo "REDIR_FOUND=$found"
"#;
    let (code, stdout, stderr) = run_with_large_env(script);
    assert_eq!(code, Some(0), "stderr={stderr}");
    assert_eq!(stdout, "REDIR_FOUND=1\n");
}
