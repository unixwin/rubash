//! rubash#4925: a streaming pipeline tail (`producer | while read …; done > o`
//! or brace group / subshell / builtin tail with output-side redirections such
//! as `> o`, `>> o`, `&> o`, `> o 2>&1`, `2> err`) must stream from the live
//! OS pipe instead of falling back to the sequential buffering loop, and a
//! compound tail must not have its redirections applied a second time after
//! `execute_compound_pipeline_stage` already applied them.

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
                    "rubash timed out after {:?} (likely buffered unbounded producer)",
                    timeout
                );
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

#[test]
fn issue4925_unbounded_producer_with_redirected_compound_tail_streams_and_stops() {
    let dir = std::env::temp_dir().join(format!("rubash-issue4925-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let dir_str = dir.to_string_lossy().replace('\\', "/");

    let script = format!(
        r#"
set -e
d='{dir_str}'

"$RUBASH_BIN" -c 'while :; do echo y; done' | while read -r l; do echo "t1:$l"; break; done > "$d/o1"
cat "$d/o1"

echo pre > "$d/o2"
"$RUBASH_BIN" -c 'while :; do echo y; done' | while read -r l; do echo "t2:$l"; break; done >> "$d/o2"
cat "$d/o2"

"$RUBASH_BIN" -c 'while :; do echo y; done' | while read -r l; do echo "out:$l"; echo "err:$l" >&2; break; done &> "$d/o3"
cat "$d/o3"

"$RUBASH_BIN" -c 'while :; do echo y; done' | while read -r l; do echo "out4:$l"; echo "err4:$l" >&2; break; done > "$d/o4" 2>&1
cat "$d/o4"

"$RUBASH_BIN" -c 'while :; do echo y; done' | while read -r l; do echo "out5:$l"; echo "err5:$l" >&2; break; done 2> "$d/e5"
printf 'E5:'
cat "$d/e5"

"$RUBASH_BIN" -c 'while :; do echo y; done' | {{ read -r l; echo "grp:$l"; }} > "$d/o6"
cat "$d/o6"

"$RUBASH_BIN" -c 'while :; do echo y; done' | echo "builtin_hi" > "$d/o7"
cat "$d/o7"
"#
    );

    let (stdout, stderr, code) = run_rubash_with_timeout(&script, Duration::from_secs(15));
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        concat!(
            "t1:y\n",
            "pre\n",
            "t2:y\n",
            "out:y\n",
            "err:y\n",
            "out4:y\n",
            "err4:y\n",
            "out5:y\n",
            "E5:err5:y\n",
            "grp:y\n",
            "builtin_hi\n",
        )
    );
}

#[test]
fn issue4925_redirected_while_tail_runs_as_lines_arrive() {
    let dir = std::env::temp_dir().join(format!("rubash-issue4925-timing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let dir_str = dir.to_string_lossy().replace('\\', "/");

    // Producer emits `a`, sleeps 2s, emits `b`. With a streaming tail, the
    // loop body records `a` at arrival time (< 2s) and `b` after the sleep,
    // so t_b - t_a >= 1. If the pipeline buffered the whole producer first,
    // both lines would receive the same post-exit timestamp (t_b - t_a == 0).
    let script = format!(
        r#"
s=$EPOCHSECONDS
"$RUBASH_BIN" -c 'echo a; sleep 2; echo b' | while read -r l; do echo "$l $((EPOCHSECONDS - s))"; done > '{dir_str}/o'
cat '{dir_str}/o'
"#
    );

    let (stdout, stderr, code) = run_rubash_with_timeout(&script, Duration::from_secs(15));
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 2, "unexpected stdout: {stdout:?}");
    let t_a: i64 = lines[0]
        .strip_prefix("a ")
        .expect("line 0 starts with 'a '")
        .parse()
        .expect("timestamp a");
    let t_b: i64 = lines[1]
        .strip_prefix("b ")
        .expect("line 1 starts with 'b '")
        .parse()
        .expect("timestamp b");
    assert!(
        t_b - t_a >= 1,
        "expected 'a' to be processed before producer finished sleeping; got stdout={stdout:?}"
    );
}

#[test]
fn issue4925_rejected_simple_tail_preserves_redirect_target() {
    let dir = std::env::temp_dir().join(format!("rubash_4925_bad_sub_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create tempdir");
    let out_path = dir.join("out");
    std::fs::write(&out_path, "keep\n").expect("seed out");
    let script = format!(
        "unset missing\n/bin/echo seed | echo \"${{missing?fail}}\" > '{}'\n",
        out_path.display()
    );
    let (stdout, stderr, code) = run_rubash_with_timeout(&script, Duration::from_secs(5));
    let content = std::fs::read_to_string(&out_path).expect("read out");
    let _ = std::fs::remove_dir_all(&dir);
    assert_ne!(code, Some(0), "expected non-zero exit on ?fail");
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("fail"),
        "expected expansion error on stderr, got: {stderr:?}"
    );
    assert_eq!(
        content, "keep\n",
        "rejected simple tail must not truncate existing redirect target"
    );
}
