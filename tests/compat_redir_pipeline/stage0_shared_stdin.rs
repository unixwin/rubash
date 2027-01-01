//! The first element of a pipeline shares the shell's fd 0
//! (`{ cat f | cat >/dev/null; read y; } <in`). The drivers read the file on
//! fd 0 to the end before they started the pipeline, so `read` found nothing.
//!
//! GNU execute_cmd.c:2620 execute_pipeline forks the element with the
//! shell's descriptors: one open file, one offset, and only what the element
//! reads is gone.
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
        "rubash-stage0-stdin-{tag}-{}-{nanos}",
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

fn check(cases: &[(&str, &str)]) {
    for (body, want) in cases {
        let (stdout, stderr) = run("stdin", &format!("{body}\n"));
        assert_eq!(&stdout, want, "{body}: {stderr}");
    }
}

#[test]
fn an_element_that_does_not_read_leaves_the_input_alone() {
    for pipeline in [
        "cat in | cat >/dev/null",
        "cat in | cat | cat >/dev/null",
        "cat in | cat >o",
        "sleep 0 | cat",
        "cat in | { cat; } >/dev/null",
        "cat in | { cat; } | cat >/dev/null",
        "x=$(cat in | cat)",
        "{ echo a; echo b; } | { cat; } >/dev/null",
        "f | g >/dev/null",
    ] {
        let functions = "f() { echo a; }; g() { cat; }";
        check(&[
            (
                &format!("{functions}; {{ {pipeline}; read -r y; echo \"$y\"; }} <in"),
                "line 1\n",
            ),
            (
                &format!("{functions}; h() {{ {pipeline}; read -r y; echo \"$y\"; }}; h <in"),
                "line 1\n",
            ),
            (
                &format!("{functions}; while read -r l; do {pipeline}; echo \"$l\"; done <in"),
                "line 1\nline 2\nline 3\n",
            ),
        ]);
    }
}

#[test]
fn an_element_takes_only_what_it_reads() {
    check(&[
        (
            "{ sh -c 'read x; echo \"x=$x\"' | cat; read -r y; echo \"$y\"; } <in",
            "x=line 1\nline 2\n",
        ),
        (
            "{ read -r a; sed 1q | cat; } <in",
            "line 2\n",
        ),
        (
            "{ { read a; echo \"$a\"; } | { read x; echo \"x=$x\"; }; read -r y; echo \"$y\"; } <in",
            "x=line 1\nline 2\n",
        ),
        (
            "{ cat | cat; read -r y; echo \"$? [$y]\"; } <in",
            "line 1\nline 2\nline 3\n1 []\n",
        ),
        (
            "exec <in; cat in | wc -l; read -r y; echo \"$y\"",
            "3\nline 1\n",
        ),
    ]);
}

#[test]
fn a_shared_file_reaches_every_kind_of_first_element() {
    for (first, want) in [
        ("head -1", "line 1\n"),
        ("grep 2", "line 2\n"),
        ("grep -c line", "3\n"),
        ("wc -l", "3\n"),
        ("tr l L", "Line 1\nLine 2\nLine 3\n"),
        ("sed -n 2p", "line 2\n"),
        ("cat", "line 1\nline 2\nline 3\n"),
    ] {
        check(&[
            (&format!("{{ {first} | {{ cat; }}; }} <in"), want),
            (&format!("{{ {first} | cat; }} <in"), want),
        ]);
    }
}

/// The writer used to be refused its live pipe when fd 0 was a file.
#[test]
fn an_endless_writer_streams_with_a_file_on_fd_0() {
    check(&[(
        "{ while :; do echo y; done | { read x; echo \"$x\"; }; read -r y; echo \"$y\"; } <in",
        "y\nline 1\n",
    )]);
}
