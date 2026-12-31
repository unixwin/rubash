//! rubash#5582: `while :; do echo y; done | test x` never returned. The
//! writer ran to its end before the reader started unless the reader was one
//! of a few names known not to read stdin. GNU connects and starts every
//! element before it waits for one (execute_cmd.c:2620 execute_pipeline), so
//! the writer dies of SIGPIPE as soon as the reader is gone.

#![cfg(unix)]

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const LOOP: &str = "while :; do echo y; done";

/// Runs the script with 2 GB of address space, because a writer that is
/// collected in memory would otherwise take all of the machine's.
fn run(script: &str) -> (String, String) {
    let bin = env!("CARGO_BIN_EXE_rubash");
    let mut child = Command::new("/bin/sh")
        .args([
            "-c",
            "ulimit -v 2000000; exec \"$0\" -c \"$1\"",
            bin,
            script,
        ])
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rubash");
    let start = Instant::now();
    while child.try_wait().expect("try_wait").is_none() {
        if start.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("still running after 20s: {script}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let (mut out, mut err) = (String::new(), String::new());
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    (out, err)
}

#[track_caller]
fn assert_statuses(pipeline: &str, expected: &str) -> String {
    let (out, err) = run(&format!("{pipeline}; echo \"${{PIPESTATUS[*]}}\""));
    assert_eq!(out, format!("{expected}\n"), "{pipeline}: stderr={err:?}");
    err
}

#[test]
fn endless_loop_ends_when_the_reader_is_a_builtin() {
    for reader in ["test x", "[ x ]", "cd .", "export v=1"] {
        assert_eq!(assert_statuses(&format!("{LOOP} | {reader}"), "141 0"), "");
    }
}

#[test]
fn endless_printf_loop_ends_when_the_reader_is_a_builtin() {
    assert_statuses("while :; do printf 'y\\n'; done | test x", "141 0");
}

#[test]
fn endless_loop_ends_when_the_reader_does_not_exist() {
    let err = assert_statuses(&format!("{LOOP} | nosuchcmd"), "141 127");
    assert!(err.contains("nosuchcmd: command not found"), "{err:?}");
}

#[test]
fn endless_loop_ends_when_the_reader_is_a_function() {
    assert_statuses(&format!("f() {{ :; }}; {LOOP} | f"), "141 0");
}

#[test]
fn endless_external_writer_is_not_collected_in_memory() {
    for writer in ["yes", "{ yes; }"] {
        assert_eq!(assert_statuses(&format!("{writer} | test x"), "141 0"), "");
    }
    assert_statuses("yes | nosuchcmd", "141 127");
}

/// The same readers do read when an expansion or the function body asks.
#[test]
fn builtin_and_function_readers_still_get_all_input() {
    let writer = "{ echo a; sleep 0.2; echo b; }";
    assert_statuses(&format!("{writer} | test \"$(cat)\" = $'a\\nb'"), "0 0");
    assert_statuses(
        &format!("f() {{ read -r x; read -r y; test $x$y = ab; }}; {writer} | f"),
        "0 0",
    );
}
