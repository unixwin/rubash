//! A pipeline's stdin and stderr redirects must not disable the concurrent OS-pipe
//! driver. When the concurrent admission rejected every `2>...`/`2>&1`
//! member, the pipeline fell to the sequential stage loop, which drains an
//! unbounded producer to completion before starting the consumer — so
//! `yes | head -3 2>/dev/null` never returned. GNU forks every member
//! (execute_cmd.c:2620 execute_pipeline) and applies the element's own
//! redirections inside it (redir.c do_redirections), so the producer dies
//! of SIGPIPE once `head` exits and the stderr destination is the element's
//! alone.
//!
//! Expectations measured against GNU bash 5.3.20. The 10 s watchdog only
//! bounds the regression case; a correct run finishes in milliseconds.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "rubash-pipe-stderr-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        Scratch { dir }
    }

    fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Run `-c script` in `dir`, failing instead of waiting forever when the
/// pipeline regresses to the sequential drain.
fn run(s: &Scratch, script: &str) -> (String, String, i32) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .current_dir(s.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn shell");

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        // Fail early if a regression collects the unbounded producer.
        // Allow room for a debug shell and its shared libraries.
        #[cfg(target_os = "linux")]
        if let Ok(status) = fs::read_to_string(format!("/proc/{}/status", child.id())) {
            let rss_kib = status
                .lines()
                .find_map(|line| line.strip_prefix("VmRSS:"))
                .and_then(|rss| rss.split_whitespace().next()?.parse::<usize>().ok());
            if rss_kib.is_some_and(|rss| rss > 96 * 1024) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("pipeline exceeded 96 MiB RSS: {script}");
            }
        }
        match child.try_wait().expect("poll shell") {
            Some(_) => break,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("pipeline did not terminate: {script}");
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    }

    let output = child.wait_with_output().expect("collect output");
    (
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
        output.status.code().unwrap_or(-1),
    )
}

#[test]
fn infinite_producer_terminates_with_final_stderr_null() {
    let s = Scratch::new("null");
    let (out, err, rc) = run(&s, "yes | head -3 2>/dev/null");
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out, "y\ny\ny\n");
    assert_eq!(err, "");
}

#[test]
fn infinite_producer_terminates_with_final_stderr_merge() {
    let s = Scratch::new("merge");
    let (out, err, rc) = run(&s, "yes | head -3 2>&1");
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out, "y\ny\ny\n");
}

#[test]
fn infinite_producer_terminates_with_final_stderr_file() {
    let s = Scratch::new("file");
    let (out, err, rc) = run(&s, "yes | head -3 2>err.txt");
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out, "y\ny\ny\n");
    assert_eq!(fs::read_to_string(s.path().join("err.txt")).unwrap(), "");
}

#[test]
fn infinite_producer_terminates_with_intermediate_stderr_null() {
    let s = Scratch::new("mid");
    let (out, err, rc) = run(&s, "yes | head -3 2>/dev/null | cat");
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out, "y\ny\ny\n");
}

#[test]
fn interim_stderr_file_receives_the_members_own_diagnostics() {
    let s = Scratch::new("diag");
    // `ls` writes its diagnostic to fd 2; the redirect belongs to that
    // member, so the file gets it and stdout carries only the count.
    let (out, err, rc) = run(&s, "ls /nonexistent-rubash-test 2>err.txt | wc -l");
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out.trim(), "0");
    let err_file = fs::read_to_string(s.path().join("err.txt")).unwrap();
    assert!(
        err_file.contains("nonexistent-rubash-test"),
        "redirected diagnostic missing: {err_file:?}"
    );
    assert_eq!(err, "", "the member's stderr escaped its redirect");
}

#[test]
fn infinite_producer_terminates_with_shell_side_tail_redirect() {
    let s = Scratch::new("tail");
    let (out, err, rc) = run(&s, "yes | true 2>/dev/null");
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out, "");
}

#[test]
fn infinite_producer_terminates_with_brace_group_tail_redirect() {
    let s = Scratch::new("group");
    let (out, err, rc) = run(&s, "yes | { head -3; } 2>/dev/null | cat");
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out, "y\ny\ny\n");
}

#[test]
fn redirected_group_or_list_feeds_compgen() {
    let s = Scratch::new("compgen");
    // bash-completion's IP helper, without depending on host interfaces.
    let (out, err, rc) = run(
        &s,
        r#"input=$({ printf '%s\n' 127.0.0.1 || echo fallback; } 2>/dev/null | cat)
_result=()
compgen -V _result -X '' -W '$input'
printf '%d <%s>\n' "$?" "${_result[*]}""#,
    );
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out, "0 <127.0.0.1>\n");
    assert_eq!(err, "");
}

#[test]
fn redirected_group_and_list_preserves_streams_and_status() {
    let s = Scratch::new("and-list");
    let (out, err, rc) = run(
        &s,
        r#"{ echo diagnostic >&2 && echo visible && false; } 2>err.txt | cat
echo "ps=${PIPESTATUS[*]}""#,
    );
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out, "visible\nps=1 0\n");
    assert_eq!(err, "");
    assert_eq!(
        fs::read_to_string(s.path().join("err.txt")).unwrap(),
        "diagnostic\n"
    );
}

#[test]
fn pipestatus_reports_the_sigpipe_shaped_producer() {
    let s = Scratch::new("ps");
    let (out, err, rc) = run(
        &s,
        "yes | head -3 2>/dev/null\necho \"st=$? ps=${PIPESTATUS[*]}\"",
    );
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out, "y\ny\ny\nst=0 ps=141 0\n");
}

// niubash#1497: a redirected first stage must stream into the consumer.
// The watchdog in run() bounds the old unbounded producer capture.
#[test]
fn redirected_device_producer_stops_when_head_exits() {
    let s = Scratch::new("urandom");
    let (out, err, rc) = run(&s, "tr -dc a-z0-9 < /dev/urandom | head -c 6");
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out.len(), 6, "stdout: {out:?}, stderr: {err}");
    assert!(out
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()));
}

#[test]
fn explicit_device_stdin_streams_through_multiple_pipes() {
    let s = Scratch::new("zero");
    let (out, err, rc) = run(&s, "tr a b 0</dev/zero | head -c 8 | wc -c");
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out.trim(), "8", "stderr: {err}");
}

#[test]
fn plain_yes_stops_when_head_exits() {
    let s = Scratch::new("plain");
    let (out, err, rc) = run(&s, "yes | head");
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out, "y\n".repeat(10));
}

#[test]
fn middle_input_redirect_replaces_pipe_and_releases_upstream_writer() {
    let s = Scratch::new("middle");
    fs::write(s.path().join("input.txt"), b"aaa").unwrap();
    let (out, err, rc) = run(&s, "yes | tr a b < input.txt | head -c 3");
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out, "bbb");
}

// niubash#1497 follow-up pins: PIPESTATUS shape of the streamed shapes
// (measured against GNU bash; the middle-stage value 141 0 0 is the one
// pinned in the PR verification notes).
#[test]
fn pipestatus_for_redirected_device_producer() {
    let s = Scratch::new("psdev");
    let (out, err, rc) = run(
        &s,
        "tr -dc a-z0-9 < /dev/urandom | head -c 6\necho \"ps=${PIPESTATUS[*]}\"",
    );
    assert_eq!(rc, 0, "stderr: {err}");
    assert!(out.ends_with("ps=141 0\n"), "stdout: {out:?}");
    assert!(out[..6]
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()));
}

#[test]
fn pipestatus_for_explicit_zero_stream() {
    let s = Scratch::new("pszero");
    let (out, err, rc) = run(
        &s,
        "tr a b 0</dev/zero | head -c 8 | wc -c\necho \"ps=${PIPESTATUS[*]}\"",
    );
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out, "8\nps=141 0 0\n");
}

#[test]
fn pipestatus_for_middle_input_redirect() {
    let s = Scratch::new("psmid");
    fs::write(s.path().join("input.txt"), b"aaa").unwrap();
    let (out, err, rc) = run(
        &s,
        "yes | tr a b < input.txt | head -c 3\necho \"ps=${PIPESTATUS[*]}\"",
    );
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out, "bbbps=141 0 0\n");
}

#[test]
fn producer_with_null_input_redirect_stops_when_head_exits() {
    let s = Scratch::new("nullin");
    let (out, err, rc) = run(&s, "yes < /dev/null | head -c 6");
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(out, "y\ny\ny\n");
}

/// A single parsed node in a brace group can itself be a whole list.
/// bash-completion pipes this shape through a filter to parse help on fd 2.
#[test]
fn redirected_group_runs_structured_body_before_filtering() {
    let s = Scratch::new("group-list");
    let (out, err, rc) = run(
        &s,
        r#"
{ echo first >&2 || echo skipped; } 2>&1 | command cat
{ false || echo fallback >&2; } 2>&1 | command cat
{ true && echo second; } 2>&1 | command cat
{ echo nested | cat; } 2>&1 | command cat
"#,
    );
    assert_eq!(rc, 0, "stderr: {err}");
    assert_eq!(err, "");
    assert_eq!(out, "first\nfallback\nsecond\nnested\n");
}
