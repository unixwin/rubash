//! GNU Bash 5.3.20, execute_cmd.c:2525-2579 and jobs.c:643-648.
//! Observe the foreground result before any other command can change it.
use std::process::{Command, Stdio};
use std::time::Duration;

fn probe(body: &str) -> crate::common::BoundedOutcome {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", body])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    crate::common::wait_bounded(&mut child, Duration::from_secs(3))
}

fn completed(pipeline: &str, statuses: &str, job: &str, worker_status: i32) {
    let run = probe(&format!(
        r#"{pipeline}
echo "$? (${{PIPESTATUS[*]}}) ${{COPROC_PID-unset}} $!"
jobs
kill -0 "$!" 2>/dev/null && exit 99
wait "$!""#
    ));
    let stdout = String::from_utf8(run.stdout).unwrap();
    assert!(!run.timed_out, "{pipeline} stalled");
    assert!(run.stderr.is_empty(), "{:?}", run.stderr);
    let pid = stdout
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .last()
        .unwrap();
    assert!(pid.parse::<u32>().is_ok_and(|n| n > 0), "{stdout}");
    let state = if worker_status == 0 { "Done" } else { "Exit 1" };
    assert_eq!(
        stdout,
        format!("0 ({statuses}) unset {pid}\n[1]+  {state:<27}{job}\n")
    );
    assert_eq!(run.code, Some(worker_status));
}

#[test]
fn coproc_groups_prefix_in_async_job() {
    completed("false | coproc false | cat", "0", "false | coproc false", 1);
}

#[test]
fn coproc_status_builtin_before_nonreader() {
    completed("coproc false | true", "0", "coproc false", 1);
}

#[test]
fn coproc_foreground_suffix_keeps_both_statuses() {
    completed("coproc false | false | cat", "1 0", "coproc false", 1);
}

#[test]
fn coproc_reader_blocks_pipeline_until_private_input_closes() {
    let run = probe("coproc cat | cat\necho returned");
    assert!(run.stdout.is_empty() && run.stderr.is_empty());
    assert!(run.timed_out, "consumer saw early EOF");
}

#[test]
fn coproc_delays_consumer_eof_until_exit() {
    completed(
        "coproc { sleep .2; } | cat",
        "0",
        "coproc COPROC { sleep .2; }",
        0,
    );
}

#[test]
fn coproc_nonreader_leaves_private_pipes_live() {
    let run = probe(
        r#"coproc cat | true
test "$!" = "$COPROC_PID" || exit 98
echo hello >&"${COPROC[1]}"
read -r -t 1 reply <&"${COPROC[0]}" || exit 99
echo "$reply"
w=${COPROC[1]}
exec {w}>&-
wait "$!""#,
    );
    assert!(!run.timed_out);
    assert_eq!(run.stdout, b"hello\n");
    assert!(run.stderr.is_empty(), "{:?}", run.stderr);
    assert_eq!(run.code, Some(0));
}
