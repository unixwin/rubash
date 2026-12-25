//! rubash#5199 / niubash#1391: `read -rsn1` must receive raw ESC (`0x1b`) and
//! CSI arrow-key sequences (`\x1b[B`, etc.) without swallowing the leading
//! escape byte.

use std::io::Write;
use std::process::{Command, Stdio};

fn run_rubash_with_stdin(script: &str, input: &[u8]) -> (String, String, Option<i32>) {
    let bin = env!("CARGO_BIN_EXE_rubash");
    let mut child = Command::new(bin)
        .arg("-c")
        .arg(script)
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rubash");

    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input).expect("write stdin");
    }
    let output = child.wait_with_output().expect("wait_with_output");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn issue5199_pipe_read_rsn1_preserves_arrow_and_bare_esc() {
    let script = r#"
IFS= read -rsn1 -t 2 k1; rc1=$?
IFS= read -rsn2 -t 2 rest; rc2=$?
IFS= read -rsn1 -t 2 k2; rc3=$?
printf 'rc1=%d k1=%02x rc2=%d rest=%s rc3=%d k2=%02x\n' \
    "$rc1" "'$k1" "$rc2" "$rest" "$rc3" "'$k2"
"#;
    let (stdout, stderr, code) = run_rubash_with_stdin(script, b"\x1b[Bj");
    assert_eq!(code, Some(0), "stderr={stderr}");
    assert_eq!(stdout.trim(), "rc1=0 k1=1b rc2=0 rest=[B rc3=0 k2=6a");
}

#[test]
fn issue5199_pipe_read_rsn1_bare_esc_followed_by_letter() {
    let script = r#"
IFS= read -rsn1 -t 2 k1; rc1=$?
IFS= read -rsn1 -t 2 k2; rc2=$?
printf 'rc1=%d k1=%02x rc2=%d k2=%02x\n' "$rc1" "'$k1" "$rc2" "'$k2"
"#;
    let (stdout, stderr, code) = run_rubash_with_stdin(script, b"\x1bj");
    assert_eq!(code, Some(0), "stderr={stderr}");
    assert_eq!(stdout.trim(), "rc1=0 k1=1b rc2=0 k2=6a");
}

#[cfg(unix)]
#[test]
fn issue5199_unix_pty_read_rsn1_preserves_arrow_and_bare_esc() {
    use std::os::unix::io::FromRawFd;
    use std::time::{Duration, Instant};

    let mut master: libc::c_int = -1;
    let mut slave: libc::c_int = -1;
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(rc, 0, "openpty failed");

    let script = r#"
IFS= read -rsn1 -t 2 k1; rc1=$?
IFS= read -rsn2 -t 2 rest; rc2=$?
IFS= read -rsn1 -t 2 k2; rc3=$?
IFS= read -rsn1 -t 2 k3; rc4=$?
printf 'rc1=%d k1=%02x rc2=%d rest=%s rc3=%d k2=%02x rc4=%d k3=%02x\n' \
    "$rc1" "'$k1" "$rc2" "$rest" "$rc3" "'$k2" "$rc4" "'$k3"
"#;

    let slave_stdin = unsafe { Stdio::from_raw_fd(slave) };
    let bin = env!("CARGO_BIN_EXE_rubash");
    let mut child = Command::new(bin)
        .arg("-c")
        .arg(script)
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .stdin(slave_stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rubash on pty");

    let mut master_file = unsafe { std::fs::File::from_raw_fd(master) };
    // Send Down Arrow (\x1b[B) followed by bare ESC (\x1b) and 'j'.
    master_file
        .write_all(b"\x1b[B\x1bj")
        .expect("write escape sequences to pty");
    master_file.flush().expect("flush pty master");

    let start = Instant::now();
    let timeout = Duration::from_secs(5);
    loop {
        match child.try_wait().expect("try_wait") {
            Some(_) => break,
            None if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("rubash timed out waiting for ESC sequence on PTY");
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    }

    let output = child.wait_with_output().expect("wait_with_output");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
    assert_eq!(
        stdout.trim(),
        "rc1=0 k1=1b rc2=0 rest=[B rc3=0 k2=1b rc4=0 k3=6a",
        "stderr={stderr}"
    );
}
