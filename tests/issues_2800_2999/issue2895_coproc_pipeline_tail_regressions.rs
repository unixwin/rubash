//! rubash#2895 — a coproc in the last pipeline position was never
//! set up: COPROC stayed unset and reading it reported "ambiguous
//! redirect". GNU's execute_pipeline (execute_cmd.c:2620) sends
//! every element through execute_command_internal, whose cm_coproc
//! case (execute_cmd.c:667-669) runs execute_coproc in the parent
//! shell — the rightmost element's registration and COPROC binds
//! land in the current shell (elements in other positions fork,
//! and their registrations die with them, exactly as in GNU).
//! The sequential stage loop now runs a coproc tail on the current
//! executor, and the streaming-sandwich fast path declines a
//! coproc shell stage (its in-process stage runner models a stream
//! transformer, not a parent-state setup).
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
fn coproc_pipeline_tail_pipefail_launch_succeeds() {
    let run = run_script("set -o pipefail\nfalse | coproc T { :; }\n");
    assert_eq!(run.status, 0, "stderr: {}", run.stderr);
    assert_eq!(run.stdout, "");
    assert_eq!(run.stderr, "");
}

#[test]
fn coproc_pipeline_tail_prefix_belongs_to_job() {
    let run = run_script(
        r#"set -o pipefail
false | coproc T { read x; }
printf 'pipeline=%s PIPESTATUS=(%s) T_PID=%s COPROC_PID=%s\n' "$?" "${PIPESTATUS[*]}" "${T_PID:+present}" "${COPROC_PID-unset}"
jobs
p=$T_PID
set +o pipefail
echo go >&"${T[1]}"
wait "$p"
printf 'wait=%s\n' "$?"
"#,
    );
    assert_eq!(run.status, 0, "stderr: {}", run.stderr);
    assert_eq!(
        run.stdout,
        "pipeline=0 PIPESTATUS=(0) T_PID=present COPROC_PID=unset\n\
         [1]+  Running                    false | coproc T { read x; } &\n\
         wait=1\n"
    );
    assert_eq!(run.stderr, "");
}

#[test]
fn coproc_pipeline_tail_wait_uses_rightmost_failure() {
    let run = run_script(
        r#"set -o pipefail
(exit 6) | coproc T { read x; exit 4; }
s=$? p=$T_PID
echo go >&"${T[1]}"
wait "$p"
printf 'pipeline=%s wait=%s\n' "$s" "$?"
"#,
    );
    assert_eq!(run.status, 0, "stderr: {}", run.stderr);
    assert_eq!(run.stdout, "pipeline=0 wait=4\n");
    assert_eq!(run.stderr, "");
}

#[test]
fn coproc_pipeline_tail_registers_distinct_members() {
    let run = run_script(
        r#"set -o pipefail
false | coproc T { read x; }
echo "$T_PID $!"
jobs -l
jobs -p
echo go >&"${T[1]}"
wait %false
"#,
    );
    assert_eq!(run.status, 1, "stderr: {}", run.stderr);
    assert_eq!(run.stderr, "");
    let lines: Vec<_> = run.stdout.lines().collect();
    assert_eq!(lines.len(), 4, "{}", run.stdout);
    let leader = lines[3];
    let worker = lines[2].split_whitespace().next().unwrap();
    assert_ne!(leader, worker);
    assert_eq!(lines[0], format!("{worker} {worker}"));
    assert_eq!(lines[1].split_whitespace().nth(1), Some(leader));
    assert!(lines[1].ends_with(" false"));
    assert!(lines[2].ends_with("| coproc T { read x; } &"));
}

#[test]
fn coproc_pipeline_tail_wait_n_uses_launch_options() {
    let run = run_script(
        r#"set -o pipefail
(exit 6) | (exit 3) | true | coproc { read x; }
p=$COPROC_PID
set +o pipefail
echo go >&"${COPROC[1]}"
wait -n -p seen "$p"
echo "wait=$?"
[[ $seen == "$p" ]]
"#,
    );
    assert_eq!(run.status, 0, "stderr: {}", run.stderr);
    assert_eq!(run.stdout, "wait=3\n");
    assert_eq!(run.stderr, "");
}
