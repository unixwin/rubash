//! `shopt -s lastpipe` after an external producer. The streaming tail ran
//! its reader in a stage subshell without asking whether lastpipe applied,
//! so `cat f | read x` lost `x`, and `exit`, `return`, `break` and `cd` in
//! the last element had no effect on the shell. The compound and function
//! writers avoided that tail under lastpipe and drained the writer first,
//! so an endless one hung.
//!
//! GNU execute_cmd.c:2735-2754 execute_pipeline: with lastpipe set and job
//! control off, the last element runs in the current shell with the pipe on
//! fd 0.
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

/// Run `body` under lastpipe in a fresh directory holding a three-line
/// `in`. Returns stdout and the exit status; panics after 10 s.
fn run(tag: &str, body: &str) -> (String, i32) {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = Scratch(std::env::temp_dir().join(format!(
        "rubash-lastpipe-{tag}-{}-{nanos}",
        std::process::id()
    )));
    fs::create_dir_all(&dir.0).unwrap();
    fs::write(dir.0.join("in"), "line 1\nline 2\nline 3\n").unwrap();
    fs::write(dir.0.join("case.sh"), format!("shopt -s lastpipe\n{body}")).unwrap();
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
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "",
        "stderr of {body}"
    );
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        output.status.code().unwrap_or(-1),
    )
}

fn check(tag: &str, cases: &[(&str, &str, i32)]) {
    for (body, stdout, status) in cases {
        assert_eq!(run(tag, body), (stdout.to_string(), *status), "{body}");
    }
}

#[test]
fn variables_set_by_the_last_element_survive() {
    check(
        "vars",
        &[
            ("cat in | read -r x; echo \"[$x]\"\n", "[line 1]\n", 0),
            (
                "cat in | tr a-z A-Z | read -r x; echo \"[$x] ${PIPESTATUS[*]}\"\n",
                "[LINE 1] 0 0 0\n",
                0,
            ),
            (
                "cat in | while read -r x; do n=$x; done; echo \"[$n]\"\n",
                "[line 3]\n",
                0,
            ),
            (
                "cat in | { read -r a; read -r b; }; echo \"[$a][$b]\"\n",
                "[line 1][line 2]\n",
                0,
            ),
            (
                "h() { read -r x; }; cat in | h; echo \"[$x]\"\n",
                "[line 1]\n",
                0,
            ),
        ],
    );
}

#[test]
fn control_flow_in_the_last_element_reaches_the_shell() {
    check(
        "flow",
        &[
            ("cat in | { read -r x; exit 7; }; echo no\n", "", 7),
            (
                "f() { cat in | { read -r x; return 5; }; echo no; }; f; echo \"$? [$x]\"\n",
                "5 [line 1]\n",
                0,
            ),
            (
                "for i in 1 2; do cat in | while read -r x; do break 2; done; echo no; done; echo \"$i [$x]\"\n",
                "1 [line 1]\n",
                0,
            ),
            ("cat in | { read -r x; cd /; }; pwd\n", "/\n", 0),
            (
                "trap 'echo bye $x' EXIT; cat in | { read -r x; exit 4; }\n",
                "bye line 1\n",
                4,
            ),
        ],
    );
}

#[test]
fn output_before_leaving_the_last_element_is_kept() {
    for producer in ["cat in", "echo hi"] {
        check(
            "kept",
            &[
                (
                    &format!("{producer} | {{ read -r x; echo out; exit 4; }}\n"),
                    "out\n",
                    4,
                ),
                (
                    &format!("{producer} | {{ read -r x; echo out >&2; exit 4; }} 2>&1\n"),
                    "out\n",
                    4,
                ),
                (
                    &format!("f() {{ {producer} | {{ echo out; return 5; }}; }}; f; echo $?\n"),
                    "out\n5\n",
                    0,
                ),
                (
                    &format!(
                        "while :; do {producer} | while :; do echo out; break 2; done; done\n"
                    ),
                    "out\n",
                    0,
                ),
            ],
        );
    }
}

#[test]
fn an_endless_producer_still_stops_when_the_reader_does() {
    check(
        "endless",
        &[
            (
                "yes | read -r x; echo \"[$x] ${PIPESTATUS[*]}\"\n",
                "[y] 141 0\n",
                0,
            ),
            (
                "while :; do echo y; done | read -r x; echo \"[$x]\"\n",
                "[y]\n",
                0,
            ),
            (
                "g() { while :; do echo y; done; }; h() { read -r x; }; g | h; echo \"[$x]\"\n",
                "[y]\n",
                0,
            ),
        ],
    );
}

#[test]
fn the_last_elements_redirections_and_stdin_are_undone() {
    check(
        "undo",
        &[
            (
                "cat in | { read -r x; echo \"$x\"; } >o; cat o; echo \"[$x]\"\n",
                "line 1\n[line 1]\n",
                0,
            ),
            (
                "{ cat <in | read -r x; read -r y; echo \"[$x][$y]\"; } <in\n",
                "[line 1][line 1]\n",
                0,
            ),
            ("cat in | echo hi >>o; cat o\n", "hi\n", 0),
        ],
    );
}

#[test]
fn a_subshell_element_and_job_control_keep_the_variable_out() {
    check(
        "isolated",
        &[
            ("cat in | ( read -r x ); echo \"[$x]\"\n", "[]\n", 0),
            ("set -m; cat in | read -r x; echo \"[$x]\"\n", "[]\n", 0),
            (
                "shopt -u lastpipe; cat in | read -r x; echo \"[$x]\"\n",
                "[]\n",
                0,
            ),
        ],
    );
}
