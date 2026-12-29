//! rubash#5080: an external command inside a shell function, brace group, or
//! subshell pipeline stage must inherit the live stage pipe write end directly
//! (and a closed pipe write end on a dead-pipe stage like `f | true`) rather
//! than buffering stdout through a per-command capture pipe until exit.
//!
//! Without direct inheritance:
//! 1. Early consumer exit (`f | head -1`) prints `rubash: pipeline consumer
//!    closed the pipe` to stderr and yields `PIPESTATUS=(1 0)` instead of
//!    silent `141 0`.
//! 2. Inside a function, `$?` after the external command sees `1` instead of
//!    `141`.
//! 3. Dead-pipe stages (`f | true`) print `Broken pipe` and yield `1 0`.
//! 4. Unbounded producers (`f() { yes; }; f | head -1` or `f | true`) buffer
//!    indefinitely until OOM instead of terminating promptly on `SIGPIPE`.
//! 5. Output from a slow external command is held until it exits instead of
//!    streaming to the downstream stage in real time.

#![cfg(unix)]

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn run_rubash_with_timeout(script: &str, timeout: Duration) -> (String, String, Option<i32>) {
    let bin = env!("CARGO_BIN_EXE_rubash");
    let mut child = Command::new(bin)
        .arg("-c")
        .arg(script)
        .env("RUBASH_BIN", bin)
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rubash");

    let start = Instant::now();
    loop {
        match child.try_wait().expect("try_wait") {
            Some(_) => {
                let output = child.wait_with_output().expect("wait_with_output");
                return (
                    String::from_utf8_lossy(&output.stdout).into_owned(),
                    String::from_utf8_lossy(&output.stderr).into_owned(),
                    output.status.code(),
                );
            }
            None if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "rubash timed out after {:?} (likely buffered external stage stdout instead of streaming)",
                    timeout
                );
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

#[test]
fn issue5080_function_brace_subshell_early_close_silent_141() {
    let script = r#"
f() { seq 1 200000; }

f | head -n 1
echo "fn:${PIPESTATUS[*]}"

{ seq 1 200000; } | head -n 1
echo "brace:${PIPESTATUS[*]}"

(seq 1 200000) | head -n 1
echo "sub:${PIPESTATUS[*]}"

f | true
echo "dead:${PIPESTATUS[*]}"
"#;
    let (stdout, stderr, code) = run_rubash_with_timeout(script, Duration::from_secs(10));
    assert_eq!(code, Some(0), "stderr={stderr:?}");
    assert_eq!(
        stderr, "",
        "must not emit 'pipeline consumer closed the pipe' or 'Broken pipe', got: {stderr:?}"
    );
    assert_eq!(
        stdout,
        "1\nfn:141 0\n1\nbrace:141 0\n1\nsub:141 0\ndead:141 0\n"
    );
}

#[test]
fn issue5080_function_sees_141_after_external_sigpipe() {
    let script = r#"
g() {
    seq 1 200000
    echo "status:$?" >&2
}
g | head -n 1
echo "ps:${PIPESTATUS[*]}"
"#;
    let (stdout, stderr, code) = run_rubash_with_timeout(script, Duration::from_secs(10));
    assert_eq!(code, Some(0), "stderr={stderr:?}");
    assert_eq!(stdout, "1\nps:0 0\n");
    assert_eq!(stderr, "status:141\n");
}

#[test]
fn issue5444_null_and_exit_stages_close_the_read_end() {
    // Bound the producer so a regression cannot exhaust the test host.
    let script = r#"
{ seq 1 200000; echo "inner=$?" >&2; } | x=1
echo "${PIPESTATUS[*]}"
f() { seq 1 200000; echo "inner=$?" >&2; }
f | exit 0
echo "${PIPESTATUS[*]}"
"#;
    let (stdout, stderr, code) = run_rubash_with_timeout(script, Duration::from_secs(5));
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(stderr, "inner=141\ninner=141\n");
    assert_eq!(stdout, "0 0\n0 0\n");
}

#[test]
fn issue5080_unbounded_external_producer_terminates_without_buffering() {
    let script = r#"
fy() { yes; }

fy | head -n 1
echo "head:${PIPESTATUS[*]}"

fy | true
echo "true:${PIPESTATUS[*]}"
"#;
    let (stdout, stderr, code) = run_rubash_with_timeout(script, Duration::from_secs(10));
    assert_eq!(code, Some(0), "stderr={stderr:?}");
    assert_eq!(stderr, "", "unexpected stderr: {stderr:?}");
    assert_eq!(stdout, "y\nhead:141 0\ntrue:141 0\n");
}

#[test]
fn issue5080_external_stage_streams_before_exit() {
    // Handshake proof: external child prints "a" and waits for the downstream
    // consumer to acknowledge receipt via a flag file before printing "b" and
    // exiting. Buffering stdout until exit would deadlock until timeout.
    let dir = std::env::temp_dir().join(format!("rubash-issue5080-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let flag = dir.join("got_a");
    let flag_str = flag.to_string_lossy().replace('\\', "/");

    let script = format!(
        r#"
flag='{flag_str}'
f() {{
    "$RUBASH_BIN" -c 'echo a; i=0; while [ ! -e "$1" ] && [ "$i" -lt 100 ]; do sleep 0.05; i=$((i+1)); done; echo b' _ "$flag"
}}
f | while IFS= read -r line; do
    echo "got:$line"
    if [ "$line" = "a" ]; then
        : > "$flag"
    fi
done
"#
    );
    let (stdout, stderr, code) = run_rubash_with_timeout(&script, Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, Some(0), "stderr={stderr:?}");
    assert_eq!(stderr, "", "unexpected stderr: {stderr:?}");
    assert_eq!(stdout, "got:a\ngot:b\n");
}

#[test]
fn issue5080_builtin_external_interleave_and_nested_comsub_preserved() {
    let script = r#"
f() {
    echo "pre"
    "$RUBASH_BIN" -c 'echo ext1'
    local x
    x=$("$RUBASH_BIN" -c 'echo nested')
    echo "got:$x"
    "$RUBASH_BIN" -c 'echo ext2'
}
f | cat
echo "ps:${PIPESTATUS[*]}"
"#;
    let (stdout, stderr, code) = run_rubash_with_timeout(script, Duration::from_secs(10));
    assert_eq!(code, Some(0), "stderr={stderr:?}");
    assert_eq!(stderr, "", "unexpected stderr: {stderr:?}");
    assert_eq!(stdout, "pre\next1\ngot:nested\next2\nps:0 0\n");
}

#[test]
fn issue5446_compound_reader_gets_output_before_writer_exits() {
    // A buffered writer cannot finish until the reader consumes a line.
    let script = r#"
{ while :; do echo y; done; } | { read -r x; echo "got $x"; }
echo "${PIPESTATUS[*]}"
{ while :; do echo y; done; } | while read -r x; do echo "got $x"; break; done
echo "${PIPESTATUS[*]}"
"#;
    let (stdout, stderr, code) = run_rubash_with_timeout(script, Duration::from_secs(5));
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "got y\n141 0\ngot y\n141 0\n");
}

#[test]
fn issue5446_streaming_writer_inherits_source_line() {
    // GNU execute_cmd.c:936 execute_command_internal uses the parsed
    // simple command's line even in a forked pipeline member.
    let script = r#"
:
{
  echo "$LINENO"
  echo "$LINENO"
} | while read -r n; do echo "$n"; done
"#;
    let (stdout, stderr, code) = run_rubash_with_timeout(script, Duration::from_secs(5));
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "4\n5\n");
}
