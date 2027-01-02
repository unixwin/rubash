//! A pipeline element that kills itself (`{ kill -9 $BASHPID; } 2>e | cat`)
//! ended the whole shell. Elements run inside the shell's own process with a
//! made-up BASHPID: a simple element saw the shell's real pid, and a compound
//! one sent the signal to whatever process or thread had the made-up number.
//!
//! GNU execute_cmd.c:2620 execute_pipeline forks every element, so the signal
//! ends that element only; variables.c:1511 get_bashpid is the element's
//! getpid(); sig.c:590 termsig_handler runs its EXIT trap and dies by the
//! signal.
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
        "rubash-element-self-kill-{tag}-{}-{nanos}",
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
        let (stdout, stderr) = run("kill", &format!("{body}\n"));
        assert_eq!(&stdout, want, "{body}: {stderr}");
    }
}

#[test]
fn the_signal_ends_only_the_element() {
    for (element, status) in [
        ("{ kill -9 $BASHPID; } 2>e", 137),
        ("{ kill -9 $BASHPID; echo no; }", 137),
        ("( kill -9 $BASHPID; echo no )", 137),
        ("if :; then kill -9 $BASHPID; echo no; fi 2>e", 137),
        ("while :; do kill -9 $BASHPID; echo no; done", 137),
        ("f", 137),
        ("kill -9 $BASHPID", 137),
        ("{ kill -TERM $BASHPID; echo no; } 2>e", 143),
        ("{ p=$BASHPID; g() { kill -s KILL $p; echo no; }; g; }", 137),
    ] {
        let body = format!(
            "f() {{ kill -9 $BASHPID; echo no; }}\n\
             {element} | cat; echo \"alive ${{PIPESTATUS[*]}}\"\n\
             : | {element}; echo \"alive ${{PIPESTATUS[1]}}\""
        );
        let want = format!("alive {status} 0\nalive {status}\n");
        check(&[(&body, &want)]);
    }
}

#[test]
fn a_command_substitution_dies_alone_too() {
    check(&[
        (
            "x=$(kill -9 $BASHPID; echo no); echo \"$? [$x]\"",
            "137 []\n",
        ),
        (
            "{ x=$(kill -9 $BASHPID); echo \"in $?\"; } | cat; echo \"${PIPESTATUS[*]}\"",
            "in 137\n0 0\n",
        ),
    ]);
}

#[test]
fn the_exit_trap_runs_unless_the_signal_cannot_be_caught() {
    check(&[
        (
            "{ trap 'echo X $?' EXIT; false; kill -TERM $BASHPID; echo no; } | cat; \
             echo \"${PIPESTATUS[*]}\"",
            "X 0\n143 0\n",
        ),
        (
            "{ trap 'echo X; exit 3' EXIT; kill -TERM $BASHPID; } | cat; \
             echo \"${PIPESTATUS[*]}\"",
            "X\n143 0\n",
        ),
        (
            "{ trap 'echo X' EXIT; kill -9 $BASHPID; } | cat; echo \"${PIPESTATUS[*]}\"",
            "137 0\n",
        ),
        (
            "trap 'echo bye' EXIT; { kill -9 $BASHPID; } | cat; echo \"${PIPESTATUS[*]}\"",
            "137 0\nbye\n",
        ),
    ]);
}

#[test]
fn a_trapped_or_ignored_signal_does_not_end_the_element() {
    check(&[
        (
            "{ trap 'echo T' TERM; kill -TERM $BASHPID; echo on; } | cat; \
             echo \"${PIPESTATUS[*]}\"",
            "T\non\n0 0\n",
        ),
        (
            "{ trap '' TERM; kill -TERM $BASHPID; echo on; } | cat; echo \"${PIPESTATUS[*]}\"",
            "on\n0 0\n",
        ),
        ("{ kill -0 $BASHPID; echo $?; } | cat", "0\n"),
    ]);
}

#[test]
fn a_simple_element_has_its_own_bashpid() {
    let differ = "{ read p; [ $p = $$ ] && echo same || echo differ; }";
    for (writer, want) in [
        ("echo $BASHPID", "differ\n"),
        ("/bin/echo $BASHPID", "differ\n"),
        ("echo $((BASHPID))", "differ\n"),
        ("{ echo $BASHPID; } 2>e", "differ\n"),
        // The element's process becomes `sh`, so its parent is the shell.
        ("sh -c 'echo $PPID'", "same\n"),
    ] {
        check(&[(&format!("{writer} | {differ}"), want)]);
    }
}
