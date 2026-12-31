//! Regression pins for rubash#5124: `read -e` on a tty must not over-read and
//! discard characters queued after the first accepted record.
//!
//! When multiple lines arrive in one PTY write (paste / scripted input),
//! GNU bash's readline reads byte-by-byte so the second line remains in the
//! tty input buffer for a subsequent `read -e`, plain `read`, or child process.
//!
//! Unix-only: uses `libc::openpty`.

#![cfg(unix)]

use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::io::{AsRawFd, FromRawFd};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const RUBASH: &str = env!("CARGO_BIN_EXE_rubash");

fn capture_pty_case(script: &str, input: &[u8]) -> (i32, String, Vec<u8>) {
    unsafe {
        let mut master = -1;
        let mut slave = -1;
        let rc = libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        assert_eq!(rc, 0, "openpty failed");
        let stdin_f = File::from_raw_fd(slave);
        let mut child = Command::new(RUBASH)
            .args(["-c", script])
            .env_remove("BASH_ENV")
            .env("LC_ALL", "C.UTF-8")
            .env("TERM", "dumb")
            .stdin(Stdio::from(stdin_f))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn rubash on pty");
        let mut master_f = File::from_raw_fd(master);
        std::thread::sleep(Duration::from_millis(120));
        master_f.write_all(input).expect("write pty input");
        let mut stdout_pipe = child.stdout.take().expect("stdout pipe");
        let flags = libc::fcntl(stdout_pipe.as_raw_fd(), libc::F_GETFL);
        libc::fcntl(
            stdout_pipe.as_raw_fd(),
            libc::F_SETFL,
            flags | libc::O_NONBLOCK,
        );
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        let deadline = Instant::now() + Duration::from_secs(4);
        let exit_code = loop {
            match stdout_pipe.read(&mut buf) {
                Ok(n) if n > 0 => out.extend_from_slice(&buf[..n]),
                _ => {}
            }
            if let Ok(Some(status)) = child.try_wait() {
                // Drain any remaining bytes from stdout pipe.
                while let Ok(n) = stdout_pipe.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    out.extend_from_slice(&buf[..n]);
                }
                break status.code().unwrap_or(-1);
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "rubash timed out waiting for second line (over-read/dropped); partial stdout={:?}",
                    String::from_utf8_lossy(&out)
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let mut err = Vec::new();
        child.stderr.take().unwrap().read_to_end(&mut err).unwrap();
        (exit_code, String::from_utf8_lossy(&out).into_owned(), err)
    }
}

fn run_pty_case(script: &str, input: &[u8]) -> (i32, String) {
    let (rc, out, _) = capture_pty_case(script, input);
    (rc, out)
}

#[test]
fn issue5124_consecutive_read_e_preserves_second_line() {
    let (rc, out) = run_pty_case(
        r#"read -e a; read -e b; printf "a=[%s] b=[%s]\n" "$a" "$b""#,
        b"first\nsecond\n",
    );
    assert_eq!(rc, 0);
    assert_eq!(out, "a=[first] b=[second]\n");
}

#[test]
fn issue5124_read_e_followed_by_plain_read_preserves_second_line() {
    let (rc, out) = run_pty_case(
        r#"read -e a; read b; printf "a=[%s] b=[%s]\n" "$a" "$b""#,
        b"first\nsecond\n",
    );
    assert_eq!(rc, 0);
    assert_eq!(out, "a=[first] b=[second]\n");
}

#[test]
fn issue5124_consecutive_read_e_preserves_multibyte_utf8_lines() {
    let (rc, out) = run_pty_case(
        r#"read -e a; read -e b; printf "a=[%s] b=[%s]\n" "$a" "$b""#,
        "héllo\nwörld\n".as_bytes(),
    );
    assert_eq!(rc, 0);
    assert_eq!(out, "a=[héllo] b=[wörld]\n");
}

#[test]
fn poll_respects_file_redirect_over_idle_tty() {
    let (rc, out) = run_pty_case(
        "read -t 0 < /etc/passwd; echo file=$?; read -t 0; echo tty=$?",
        b"",
    );
    assert_eq!(rc, 0);
    assert_eq!(out, "file=0\ntty=1\n");
}

#[test]
fn read_t0_character_poll_preserves_pending_input() {
    let (rc, out) = run_pty_case(
        r#"sleep .35; read -t 0; echo line=$?; read -t 0 -n 1; echo char=$?; read -n 1 v; echo "got=$v""#,
        b"x",
    );
    assert_eq!(rc, 0);
    assert_eq!(out, "line=1\nchar=0\ngot=x\n");
}

#[test]
fn read_d_tty_keeps_canonical_erase() {
    let (rc, out) = run_pty_case(r#"read -d : x && echo "$x""#, b"ab\x7fc:");
    assert_eq!(rc, 0);
    assert_eq!(out, "ac\n");
}

#[test]
fn empty_editor_timeout_does_not_repaint() {
    let (rc, out, err) = capture_pty_case(
        "bind 'set enable-bracketed-paste off' 2>/dev/null; read -e -t 0.05 v; echo timeout=$?",
        b"",
    );
    assert_eq!(rc, 0);
    assert!(err.is_empty(), "{err:?}");
    assert_eq!(out, "timeout=142\n");
}

#[test]
fn heredoc_shadows_pty_for_read_prompt() {
    let (rc, out, err) = capture_pty_case(
        "read -p prompt -a a <<END\nfirst second\nEND\necho \"${a[1]}\"",
        b"",
    );
    assert_eq!(rc, 0);
    assert_eq!(out, "second\n");
    assert!(err.is_empty(), "{err:?}");
}
