//! Issue rubash#5573 regression: delayed finite producer into an exited
//! reader must report SIGPIPE (141) when writes occur after the reader exits,
//! even when total output stays below the 64 KiB `#4445` capacity threshold.

use std::process::{Command, Stdio};

fn run_rubash(script: &str) -> (String, String, i32) {
    let bin = env!("CARGO_BIN_EXE_rubash");
    let output = Command::new(bin)
        .arg("-c")
        .arg(script)
        .env("RUBASH_BIN", bin)
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("spawn rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code().unwrap_or(-1),
    )
}

#[test]
fn delayed_finite_loop_into_true_reports_141() {
    let (stdout, _stderr, status) = run_rubash(
        "for i in 1 2 3; do sleep 0.1; echo y; done | true\nprintf '%s\\n' \"${PIPESTATUS[*]}\"\n",
    );
    assert_eq!(status, 0);
    assert_eq!(stdout.trim(), "141 0");
}

#[test]
fn sleep_before_single_write_into_true_reports_141() {
    let (stdout, _stderr, status) =
        run_rubash("{ sleep 0.1; echo y; } | true\nprintf '%s\\n' \"${PIPESTATUS[*]}\"\n");
    assert_eq!(status, 0);
    assert_eq!(stdout.trim(), "141 0");
}

#[test]
fn write_before_sleep_into_true_stays_zero() {
    let (stdout, _stderr, status) =
        run_rubash("{ echo y; sleep 0.1; } | true\nprintf '%s\\n' \"${PIPESTATUS[*]}\"\n");
    assert_eq!(status, 0);
    assert_eq!(stdout.trim(), "0 0");
}

#[test]
fn delayed_silent_producer_into_true_stays_zero() {
    let (stdout, _stderr, status) =
        run_rubash("{ sleep 0.1; } | true\nprintf '%s\\n' \"${PIPESTATUS[*]}\"\n");
    assert_eq!(status, 0);
    assert_eq!(stdout.trim(), "0 0");
}

#[test]
fn reader_outliving_delayed_producer_stays_zero() {
    let (stdout, _stderr, status) = run_rubash(
        "for i in 1 2 3; do sleep 0.05; echo y; done | { sleep 0.3; true; }\nprintf '%s\\n' \"${PIPESTATUS[*]}\"\n",
    );
    assert_eq!(status, 0);
    assert_eq!(stdout.trim(), "0 0");
}

#[test]
fn reader_exiting_mid_loop_reports_141() {
    let (stdout, _stderr, status) = run_rubash(
        "for i in 1 2 3; do sleep 0.1; echo y; done | { sleep 0.15; true; }\nprintf '%s\\n' \"${PIPESTATUS[*]}\"\n",
    );
    assert_eq!(status, 0);
    assert_eq!(stdout.trim(), "141 0");
}

#[test]
fn delayed_producer_fully_consumed_by_cat_stays_zero() {
    let (stdout, _stderr, status) = run_rubash(
        "for i in 1 2 3; do sleep 0.05; echo y; done | cat >/dev/null\nprintf '%s\\n' \"${PIPESTATUS[*]}\"\n",
    );
    assert_eq!(status, 0);
    assert_eq!(stdout.trim(), "0 0");
}

#[test]
fn ignored_sigpipe_does_not_rewrite_to_141() {
    let (stdout, _stderr, status) = run_rubash(
        "trap '' PIPE\nfor i in 1 2 3; do sleep 0.1; echo y; done | true\nprintf '%s\\n' \"${PIPESTATUS[0]}\"\n",
    );
    assert_eq!(status, 0);
    assert_ne!(stdout.trim(), "141");
}
