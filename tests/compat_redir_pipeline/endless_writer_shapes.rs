//! A pipeline whose writer never ends must end with its reader. A function,
//! `if` or `case` in front of `{ read x; }`, and any shell writer with an
//! external between it and such a reader, were run to completion first, so
//! the pipeline never returned.
//!
//! GNU execute_cmd.c:2620 execute_pipeline forks every element onto real
//! pipes before the last one runs.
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
        "rubash-endless-writer-{tag}-{}-{nanos}",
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

const PRELUDE: &str = "g() { while :; do echo y; done; }\n";

fn check(cases: &[(&str, &str)]) {
    for (body, want) in cases {
        let (stdout, stderr) = run("writer", &format!("{PRELUDE}{body}\n"));
        assert_eq!(&stdout, want, "{body}: {stderr}");
    }
}

fn ends_with_its_reader(writer: &str) {
    check(&[(
        &format!(
            "{writer} | {{ read x; echo \"x=$x\"; }}; echo ${{#PIPESTATUS[@]}} ${{PIPESTATUS[0]}}"
        ),
        &format!("x=y\n{} 141\n", writer.matches(" | ").count() + 2),
    )]);
}

#[test]
fn an_endless_function_ends_with_its_reader() {
    ends_with_its_reader("g");
    ends_with_its_reader("g -n a.b");
    ends_with_its_reader("g 2>/dev/null");
}

#[test]
fn an_endless_if_or_case_ends_with_its_reader() {
    ends_with_its_reader("if :; then g; fi");
    ends_with_its_reader("if :; then g; fi 2>/dev/null");
    ends_with_its_reader("case a in a) g;; esac");
}

#[test]
fn an_endless_writer_ends_through_an_external() {
    ends_with_its_reader("while :; do echo y; done 2>/dev/null | cat");
    ends_with_its_reader("for ((;;)); do echo y; done | cat | cat");
    ends_with_its_reader("{ g; } | cat");
    ends_with_its_reader("( g ) | cat");
    ends_with_its_reader("g | cat");
}

/// The writer now runs in a child; it must see what a fork would have.
#[test]
fn a_forked_writer_keeps_the_state_of_the_shell() {
    check(&[
        (
            "f() { local a=(1 'b c'); h | { cat; }; }\n\
             h() { echo \"${a[1]}\" \"$FUNCNAME\" \"${FUNCNAME[1]}\" $BASH_SUBSHELL; }\nf",
            "b c h f 1\n",
        ),
        (
            "h() { echo \"$1|$2|$#\"; x=5; return 3; }\nv='a  b'\n\
             h \"$v\" $v | cat | { cat; }\necho \"${PIPESTATUS[*]} [$x]\"",
            "a  b|a|3\n3 0 0 []\n",
        ),
        (
            "h() { echo out; echo err >&2; }\nh 2>&1 | { read a; read b; echo \"$a $b\"; }",
            "out err\n",
        ),
        (
            "h() { echo out; }\nh >o | { cat; }\necho -; cat o",
            "-\nout\n",
        ),
        (
            "h() { read q; echo \"q=$q\"; }\n{ h | cat | { cat; }; read y; echo \"y=$y\"; } <in",
            "q=line 1\ny=line 2\n",
        ),
        (
            "if read q; then echo \"q=$q\"; fi <in | { cat; }",
            "q=line 1\n",
        ),
        (
            "trap 'echo EXIT' EXIT\nh() { echo in; }\nh | { cat; }",
            "in\nEXIT\n",
        ),
    ]);
}
