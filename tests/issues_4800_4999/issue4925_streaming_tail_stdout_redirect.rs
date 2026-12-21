//! Issue rubash#4925 regression: a pipeline whose prefix is an external
//! producer and whose tail is an in-shell command with an output-side redirect
//! (such as `producer | while read -r l; do echo "$l"; break; done > out`)
//! previously fell off the streaming-tail path and buffered the entire producer
//! stdout in memory before starting the tail — hanging and OOMing on unbounded
//! producers like `yes`.
//!
//! Also guards against double-applying compound tail redirects (e.g. `> out`,
//! `>> out`, `2> err`, `&> out`, `> out 2>&1`) when the streaming tail runs
//! through `execute_pipeline_stage`, which already handles compound-stage
//! redirects once.

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const RUN_LIMIT: Duration = Duration::from_secs(15);

struct RunOutcome {
    timed_out: bool,
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn run_rubash_with_deadline(test_name: &str, script: &str) -> RunOutcome {
    let dir = std::env::temp_dir().join(format!(
        "rubash-issue4925-{}-{}",
        std::process::id(),
        test_name
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create issue4925 scratch dir");

    let script_path = dir.join("probe.sh");
    let mut file = std::fs::File::create(&script_path).expect("create probe script");
    file.write_all(script.as_bytes())
        .expect("write probe script");
    drop(file);

    let rubash_bin = env!("CARGO_BIN_EXE_rubash");
    let mut child = Command::new(rubash_bin)
        .arg(&script_path)
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("RUBASH_TEST_BIN", rubash_bin)
        .env_remove("BASH_ENV")
        .env_remove("WINUXSH_ROOT")
        .spawn()
        .expect("spawn rubash");

    let stdout_pipe = child.stdout.take().expect("piped stdout");
    let stderr_pipe = child.stderr.take().expect("piped stderr");
    let stdout_reader = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        let mut pipe = stdout_pipe;
        let _ = std::io::Read::read_to_end(&mut pipe, &mut buffer);
        buffer
    });
    let stderr_reader = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        let mut pipe = stderr_pipe;
        let _ = std::io::Read::read_to_end(&mut pipe, &mut buffer);
        buffer
    });

    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait().expect("poll rubash") {
            Some(status) => break Some(status),
            None => {
                if started.elapsed() >= RUN_LIMIT {
                    timed_out = true;
                    let _ = child.kill();
                    break child.wait().ok();
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    };

    let stdout_bytes = stdout_reader.join().unwrap_or_default();
    let stderr_bytes = stderr_reader.join().unwrap_or_default();
    let _ = std::fs::remove_dir_all(&dir);

    RunOutcome {
        timed_out,
        code: status.and_then(|s| s.code()),
        stdout: String::from_utf8_lossy(&stdout_bytes).replace("\r\n", "\n"),
        stderr: String::from_utf8_lossy(&stderr_bytes).replace("\r\n", "\n"),
    }
}

#[test]
fn issue4925_unbounded_producer_while_read_stdout_redirect_streams() {
    let outcome = run_rubash_with_deadline(
        "stdout_redirect",
        r#""$RUBASH_TEST_BIN" -c 'while :; do echo y; done' | while read -r l; do echo "got:$l"; break; done > out.txt
while IFS= read -r line; do echo "$line"; done < out.txt
"#,
    );
    assert!(
        !outcome.timed_out,
        "pipeline hung/buffered unbounded producer; stderr={:?}",
        outcome.stderr
    );
    assert_eq!(outcome.code, Some(0), "stderr={:?}", outcome.stderr);
    assert_eq!(outcome.stdout, "got:y\n");
}

#[test]
fn issue4925_unbounded_producer_while_read_append_and_stderr_redirects() {
    let outcome = run_rubash_with_deadline(
        "append_and_stderr",
        r#"dump() {
    local out="" line=""
    while IFS= read -r line; do
        out="${out}${line},"
    done < "$1"
    printf '%s:%s\n' "$2" "$out"
}
echo pre > app.txt
"$RUBASH_TEST_BIN" -c 'while :; do echo y; done' | while read -r l; do echo "$l"; break; done >> app.txt
"$RUBASH_TEST_BIN" -c 'while :; do echo y; done' | while read -r l; do echo "out:$l"; echo "err:$l" >&2; break; done 2> err.txt > out.txt
"$RUBASH_TEST_BIN" -c 'while :; do echo y; done' | while read -r l; do echo "both_o:$l"; echo "both_e:$l" >&2; break; done &> both.txt
dump app.txt APP
dump out.txt OUT
dump err.txt ERR
dump both.txt BOTH
"#,
    );
    assert!(
        !outcome.timed_out,
        "pipeline hung/buffered unbounded producer; stderr={:?}",
        outcome.stderr
    );
    assert_eq!(outcome.code, Some(0), "stderr={:?}", outcome.stderr);
    assert_eq!(
        outcome.stdout,
        "APP:pre,y,\nOUT:out:y,\nERR:err:y,\nBOTH:both_o:y,both_e:y,\n"
    );
}

#[test]
fn issue4925_unbounded_producer_brace_and_subshell_redirect_tails() {
    let outcome = run_rubash_with_deadline(
        "brace_and_subshell",
        r#"dump() {
    local out="" line=""
    while IFS= read -r line; do
        out="${out}${line},"
    done < "$1"
    printf '%s:%s\n' "$2" "$out"
}
"$RUBASH_TEST_BIN" -c 'while :; do echo y; done' | { read -r l; echo "brace:$l"; } > brace.txt
"$RUBASH_TEST_BIN" -c 'while :; do echo y; done' | ( read -r l; echo "sub:$l"; ) > sub.txt
"$RUBASH_TEST_BIN" -c 'while :; do echo y; done' | while read -r l; do echo "o:$l"; echo "e:$l" >&2; break; done > comb.txt 2>&1
dump brace.txt BRACE
dump sub.txt SUB
dump comb.txt COMB
"#,
    );
    assert!(
        !outcome.timed_out,
        "pipeline hung/buffered unbounded producer; stderr={:?}",
        outcome.stderr
    );
    assert_eq!(outcome.code, Some(0), "stderr={:?}", outcome.stderr);
    assert_eq!(
        outcome.stdout,
        "BRACE:brace:y,\nSUB:sub:y,\nCOMB:o:y,e:y,\n"
    );
}
