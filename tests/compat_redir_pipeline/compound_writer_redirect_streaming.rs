//! A compound writer with an output redirection of its own, piped to a
//! shell-side reader (`while :; do echo y; done 2>/dev/null | { read x; }`).
//! Only a writer without any redirection was connected to a live pipe; this
//! one was run to completion before the reader started, so an endless loop
//! hung the shell.
//!
//! GNU execute_cmd.c:2620 execute_pipeline connects the elements before
//! either finishes, and execute_cmd.c:1576 execute_in_subshell applies the
//! element's redirections inside its child.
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

/// Run `body` in a fresh directory. Returns stdout and stderr; panics after
/// 10 s, which only a pipeline that waits for its endless writer reaches.
fn run(tag: &str, body: &str) -> (String, String) {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = Scratch(std::env::temp_dir().join(format!(
        "rubash-writer-redirect-{tag}-{}-{nanos}",
        std::process::id()
    )));
    fs::create_dir_all(&dir.0).unwrap();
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
fn an_endless_writer_with_redirections_stops_with_its_reader() {
    for writer in [
        "while :; do echo y; done 2>/dev/null",
        "until false; do echo y; done 2>/dev/null",
        "for ((;;)); do echo y; done 2>/dev/null",
        "{ while :; do echo y; done; } 2>/dev/null",
        "( while :; do echo y; done ) 2>/dev/null",
        "while :; do echo y; done 2>e",
        "while :; do echo y; done 2>>e",
        "while :; do echo y; done 2>$d",
        "while :; do echo y; done 3>/dev/null",
    ] {
        let body = format!(
            "d=/dev/null\n{writer} | {{ read -r x; echo \"$x\"; }}\necho \"${{PIPESTATUS[*]}}\"\n"
        );
        assert_eq!(
            run("endless", &body),
            ("y\n141 0\n".to_string(), String::new()),
            "{writer}"
        );
    }
}

#[test]
fn merged_stderr_reaches_the_reader_while_the_writer_runs() {
    let body =
        "while :; do echo y; echo e >&2; done 2>&1 | { read -r x; read -r z; echo \"$x$z\"; }\n";
    assert_eq!(run("merged", body), ("ye\n".to_string(), String::new()));
}

#[test]
fn the_writers_redirections_keep_their_targets() {
    for (body, stdout) in [
        (
            "for i in 1 2; do echo $i; echo e$i >&2; done 2>e | while read -r x; do echo \"<$x>\"; done; cat e\n",
            "<1>\n<2>\ne1\ne2\n",
        ),
        (
            "for i in 1 2; do echo $i; done >o | while read -r x; do echo \"<$x>\"; done; cat o\n",
            "1\n2\n",
        ),
        (
            "for i in 1 2; do echo $i >&2; done 2>&1 >o | while read -r x; do echo \"<$x>\"; done; wc -c <o\n",
            "<1>\n<2>\n0\n",
        ),
        (
            "{ echo a; echo b >&2; } 2>\"e f\" | while read -r x; do echo \"<$x>\"; done; cat \"e f\"\n",
            "<a>\nb\n",
        ),
        (
            "{ echo a; echo b >&2; } 2>e$((++i)) | while read -r x; do echo \"<$x>\"; done; echo \"[$i]\" e*\n",
            "<a>\n[] e1\n",
        ),
    ] {
        assert_eq!(run("targets", body), (stdout.to_string(), String::new()), "{body}");
    }
}

#[test]
fn a_failed_redirection_fails_only_the_writer() {
    let body = "\n{ echo a; } 2>/nope/e | while read -r x; do echo \"<$x>\"; done; echo \"${PIPESTATUS[*]}\"\n";
    assert_eq!(
        run("failed", body),
        (
            "1 0\n".to_string(),
            "case.sh: line 2: /nope/e: No such file or directory\n".to_string()
        )
    );
}
