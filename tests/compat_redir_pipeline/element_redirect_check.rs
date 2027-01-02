//! A compound pipeline element whose redirection cannot be applied
//! (`{ ...; } 2>$v | cat` with `v='x y'`). The element ran anyway, and `$v`
//! was taken as one file name.
//!
//! GNU execute_cmd.c:1759-1762 execute_in_subshell: when do_redirections
//! fails, the element's child exits with status 1 before its body.
//!
//! Expectations measured against GNU bash 5.3.20.

#![cfg(unix)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Run `body` in a fresh directory. Returns stdout, then stderr. Panics after
/// 10 s, which only a pipeline that never ends reaches.
fn run(tag: &str, body: &str) -> (String, String) {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = Scratch(std::env::temp_dir().join(format!(
        "rubash-element-redirect-{tag}-{}-{nanos}",
        std::process::id()
    )));
    fs::create_dir_all(&dir.0).unwrap();
    fs::write(dir.0.join("in"), "line 1\nline 2\nline 3\n").unwrap();
    fs::write(dir.0.join("case.sh"), body).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("case.sh")
        .current_dir(&dir.0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run shell");
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().expect("poll shell").is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("did not terminate: {body}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().expect("collect output");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn an_ambiguous_target_stops_the_element_before_its_body() {
    for writer in [
        "{ echo ran; echo ran >&2; } 2>$v",
        "{ echo ran; } >$v",
        "{ echo ran; echo ran; } >>$v",
        "{ echo ran; echo ran; } <$v",
        "( echo ran; echo ran ) 2>$v",
        "while :; do echo ran; break; done 2>$v",
        "for i in 1; do echo ran; done 2>$v",
        "if :; then echo ran; fi 2>$v",
        "case a in a) echo ran;; esac 2>$v",
        "{ trap 'echo ran' EXIT; echo ran; } 2>$v",
    ] {
        let script = format!("v='x y'; {writer} | cat; echo \"$? ${{PIPESTATUS[*]}}\"; echo *\n");
        let (stdout, stderr) = run("ambiguous", &script);
        assert_eq!(stdout, "0 1 0\ncase.sh in\n", "{writer}: {stderr}");
        assert_eq!(
            stderr, "case.sh: line 1: $v: ambiguous redirect\n",
            "{writer}"
        );
    }
}

#[test]
fn redirections_before_the_bad_one_have_taken_effect() {
    let (stdout, stderr) = run(
        "order",
        "v='x y'; { echo ran; echo ran; } 2>e >$v | cat; echo \"${PIPESTATUS[*]}\"; cat e\n",
    );
    assert_eq!(stdout, "1 0\ncase.sh: line 1: $v: ambiguous redirect\n");
    assert_eq!(stderr, "");
}

#[test]
fn the_failed_element_counts_for_pipefail_and_errexit() {
    let (stdout, stderr) = run(
        "errexit",
        "v='x y'; set -e; { echo ran; echo ran; } 2>$v | cat; echo on\n\
         set -o pipefail; { echo ran; echo ran; } 2>$v | cat; echo ran\n",
    );
    assert_eq!(stdout, "on\n");
    assert_eq!(
        stderr,
        "case.sh: line 1: $v: ambiguous redirect\ncase.sh: line 2: $v: ambiguous redirect\n"
    );
}

#[test]
fn a_valid_list_is_applied_once() {
    let (stdout, stderr) = run(
        "valid",
        "{ echo a; echo b >&2; } 2>e$((++i)) | cat; cat e1; echo \"[$i]\"\n\
         { echo c; echo d; } 2>f$(echo x >&2) | cat; { cat; } <in >o | cat; cat o; echo *\n",
    );
    assert_eq!(
        stdout,
        "a\nb\n[]\nc\nd\nline 1\nline 2\nline 3\ncase.sh e1 f in o\n"
    );
    assert_eq!(stderr, "x\n");
}
