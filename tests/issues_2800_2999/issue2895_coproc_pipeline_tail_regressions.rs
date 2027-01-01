//! rubash#2895 — a coproc in the last pipeline position was never
//! set up: COPROC stayed unset and reading it reported "ambiguous
//! redirect". GNU's execute_pipeline (execute_cmd.c:2620) sends
//! every element through execute_command_internal, whose cm_coproc
//! case (execute_cmd.c:667-669) runs execute_coproc in the parent
//! shell. The coproc's registration and bindings belong to that
//! shell at every position. A non-final coproc ends the async job
//! (execute_cmd.c:2579), leaving the following stages to determine
//! the foreground status. The streaming paths expect a stream
//! transformer and must decline a coproc.
//!
//! Expectations cross-checked against GNU bash 5.3.20 (the issue's
//! regression seed verbatim, plus external-head variants).

use std::path::PathBuf;
use std::process::Command;

struct Run {
    status: i32,
    stdout: String,
    stderr: String,
    dir: PathBuf,
}

fn run_script(body: &str) -> Run {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("issue2895_{}_{}", std::process::id(), seq));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create case dir");
    std::fs::write(dir.join("case.sh"), body).expect("write script");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("case.sh")
        .current_dir(&dir)
        .output()
        .expect("run rubash");
    Run {
        status: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        dir,
    }
}

fn assert_seed_shape(run: &Run) {
    assert_eq!(run.status, 0, "stderr: {}", run.stderr);
    assert_eq!(
        run.stdout, "set:yes\nr:alive rc:0\nw:0\n",
        "stdout: {}",
        run.stdout
    );
    assert_eq!(run.stderr, "", "stderr: {}", run.stderr);
}

#[test]
fn coproc_pipeline_tail_is_set_up_builtin_head() {
    // The issue's regression seed, verbatim.
    let run = run_script(
        "printf 'piped\\n' | coproc { sleep 0.1; echo alive; }; echo \"set:$([ -n \"${COPROC[0]}\" ] && echo yes || echo no)\"; read -t 0.5 -r r <&${COPROC[0]}; echo \"r:$r rc:$?\"; wait $COPROC_PID; echo \"w:$?\"\n",
    );
    assert_seed_shape(&run);
    let _ = &run.dir;
}

#[test]
fn coproc_pipeline_tail_is_set_up_external_head() {
    let run = run_script(
        "/bin/printf 'piped\\n' | coproc { sleep 0.1; echo alive; }; echo \"set:$([ -n \"${COPROC[0]}\" ] && echo yes || echo no)\"; read -t 0.5 -r r <&${COPROC[0]}; echo \"r:$r rc:$?\"; wait $COPROC_PID; echo \"w:$?\"\n",
    );
    assert_seed_shape(&run);
}

#[test]
fn coproc_pipeline_tail_is_set_up_external_chain() {
    let run = run_script(
        "/bin/printf 'piped\\n' | /bin/cat | coproc { sleep 0.1; echo alive; }; echo \"set:$([ -n \"${COPROC[0]}\" ] && echo yes || echo no)\"; read -t 0.5 -r r <&${COPROC[0]}; echo \"r:$r rc:$?\"; wait $COPROC_PID; echo \"w:$?\"\n",
    );
    assert_seed_shape(&run);
}

#[test]
fn c35_nonfinal_coproc_wait_uses_worker_pid() {
    let run = run_script("set -o pipefail\ncoproc false | cat\nwait \"$!\"\n");
    // A rejected empty operand also exits 1, but emits a diagnostic.
    assert_eq!(run.status, 1);
    assert_eq!(run.stdout, "");
    assert_eq!(run.stderr, "");
}

fn assert_nonfinal_coproc(options: &str) {
    let run = run_script(&format!(
        r#"{options}
coproc false | cat
echo "${{!:+set}} $? (${{PIPESTATUS[*]}}) ${{COPROC_PID-unset}} $!"
jobs -l
wait "$!"
"#
    ));
    assert_eq!(run.stderr, "");
    assert_eq!(run.status, 1);
    let pid = run
        .stdout
        .lines()
        .next()
        .unwrap()
        .strip_prefix("set 0 (0) unset ")
        .expect(&run.stdout)
        .parse::<u32>()
        .expect(&run.stdout);
    assert!(pid > 0);
    assert_eq!(
        run.stdout,
        format!(
            "set 0 (0) unset {pid}\n[1]+ {pid:5} {:<27}coproc false\n",
            "Exit 1"
        )
    );
}

#[test]
fn c43_nonfinal_coproc_registers_job() {
    assert_nonfinal_coproc("");
}

#[test]
fn c44_nonfinal_coproc_registers_job_with_pipefail() {
    assert_nonfinal_coproc("set -o pipefail");
}

#[test]
fn nonfinal_coproc_replaces_previous_pid_and_preserves_foreground_suffix() {
    let run = run_script(
        r#"set -o pipefail
true &
old=$!
wait "$old"
coproc { exit 7; } | false | cat
echo "$? (${PIPESTATUS[*]})"
test "$old" != "$!" || exit 99
wait "$!"
"#,
    );
    assert_eq!(run.stderr, "");
    assert_eq!(run.stdout, "1 (1 0)\n");
    assert_eq!(run.status, 7);
}

#[test]
fn nonfinal_coproc_keeps_private_pipes_while_running() {
    let run = run_script(
        r#"coproc C { read -r -t 2 x && echo "got:$x"; } | true
echo test >&"${C[1]}"
read -r -t 2 answer <&"${C[0]}"
echo "$answer"
wait "$!"
"#,
    );
    assert_eq!(run.stderr, "");
    assert_eq!(run.stdout, "got:test\n");
    assert_eq!(run.status, 0);
}

#[cfg(unix)]
#[test]
fn nonfinal_coproc_streams_external_suffix() {
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args([
            "-c",
            r#"coproc false | yes x | head -1
echo "${#PIPESTATUS[@]}"
wait "$!""#,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let run = crate::common::wait_bounded(&mut child, std::time::Duration::from_secs(2));
    assert!(!run.timed_out, "downstream stages did not run concurrently");
    assert_eq!(run.stdout, b"x\n2\n");
    assert_eq!(run.code, Some(1));
}
