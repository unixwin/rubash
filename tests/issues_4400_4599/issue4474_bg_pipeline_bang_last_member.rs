//! rubash#4474 — a background pipeline's `$!` must name the pipeline's LAST
//! member (GNU jobs.c carries that fork's pid), and `kill $!` must signal
//! only that member: the earlier stages keep running (kill.def's pid arm is
//! a single kill(2), jobs.c:3988). The `rubash -c` wrapper respawn used to
//! make `$!` a pipeline-level supervisor pid no member shared, and killing
//! it tore down segments the pid never named. The stages here are spawned
//! `<rubash> -c` processes, the issue's own repro shape — real OS children
//! whose `$$` is observable from the parent shell.
//!
//! Windows-only like the fix itself: unix keeps the make_child-shaped
//! wrapper until its per-member setpgid twin lands (see
//! spawn_async_external_pipeline_stages).

#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn tempdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash4474-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create tempdir");
    dir
}

fn run_rubash(script: &str, cwd: &Path) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(cwd)
        .args(["-c", script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

/// One three-segment background pipeline, each segment a `<rubash> -c`
/// child recording its `$$`; the parent reports `$!`, the segment pids,
/// and who survived `kill $!`.
fn launch_and_kill_last(dir: &Path) -> (String, String, Option<i32>) {
    let dir_text = dir.to_string_lossy().replace('\\', "/");
    let exe = env!("CARGO_BIN_EXE_rubash").replace('\\', "/");
    let script = format!(
        r#"'{exe}' -c 'echo $$ > "{d}/s1"; sleep 25' | '{exe}' -c 'echo $$ > "{d}/s2"; sleep 25' | '{exe}' -c 'echo $$ > "{d}/s3"; sleep 25' &
bang=$!
sleep 3
s1=$(cat "{d}/s1"); s2=$(cat "{d}/s2"); s3=$(cat "{d}/s3")
echo "BANG=$bang"
echo "SEGS=$s1 $s2 $s3"
kill $bang
sleep 2
alive1=0; alive2=0; alive3=0
kill -0 $s1 2>/dev/null && alive1=1
kill -0 $s2 2>/dev/null && alive2=1
kill -0 $s3 2>/dev/null && alive3=1
echo "ALIVE=$alive1$alive2$alive3"
wait $bang
echo "WAIT_BANG=$?"
# cleanup: the surviving stages must not outlive the test shell
kill $s1 $s2 2>/dev/null
wait
echo DONE
"#,
        exe = exe,
        d = dir_text,
    );
    run_rubash(&script, dir)
}

fn parse_field(stdout: &str, key: &str) -> String {
    stdout
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("missing {key} line in stdout: {stdout}"))
        .to_string()
}

#[test]
fn issue4474_bang_names_the_last_pipeline_member() {
    let dir = tempdir("identity");
    let (stdout, stderr, code) = launch_and_kill_last(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "", "unexpected diagnostics");
    let bang = parse_field(&stdout, "BANG");
    let segments = parse_field(&stdout, "SEGS");
    let mut parts = segments.split_whitespace();
    let s1 = parts.next().expect("s1").to_string();
    let s2 = parts.next().expect("s2").to_string();
    let s3 = parts.next().expect("s3").to_string();
    assert_ne!(s1, "", "segments must be recorded");
    // GNU: $! is the LAST member's pid — not a supervisor identity, and
    // not any earlier member.
    assert_eq!(bang, s3, "$! must equal the last member's pid");
    assert_ne!(bang, s1, "$! must not be the first member's pid");
    assert_ne!(bang, s2, "$! must not be the middle member's pid");
}

#[test]
fn issue4474_kill_bang_ends_only_the_last_member() {
    let dir = tempdir("scope");
    let (stdout, stderr, code) = launch_and_kill_last(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "", "unexpected diagnostics");
    // GNU: `kill $!` signals one process — the last member dies, the
    // earlier members keep running.
    assert_eq!(
        parse_field(&stdout, "ALIVE"),
        "110",
        "kill $! must leave segments 1 and 2 alive, only the last dead"
    );
    // The killed member's wait reports the signal death (128 + SIGTERM),
    // as GNU's wait_for_single_pid does.
    assert_eq!(parse_field(&stdout, "WAIT_BANG"), "143");
}
