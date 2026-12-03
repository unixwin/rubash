// Issue #4279: wait death notice for SIGKILLed background job has an extra
// space after `line N:` when the PID is fewer than 5 digits.
// GNU bash uses `%ld` (unpadded) for the PID in `j_strsignal` death notices
// emitted by `wait_for`, producing `line N: <pid> Killed` with a single space.

use std::process::Command;

fn rubash_bin() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_rubash"))
}

#[test]
fn wait_sigkill_background_job_notice_uses_single_space_before_pid() {
    let script = "set +m\n(sleep 5) &\npid=$!\nkill -9 $pid\nwait $pid\n";
    let output = Command::new(rubash_bin())
        .args(["-c", script])
        .output()
        .expect("spawn rubash");

    assert_eq!(output.status.code(), Some(137));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Killed"),
        "expected Killed death notice on stderr, got: {stderr:?}"
    );
    assert!(
        !stderr.contains("line 5:  "),
        "expected a single space after 'line 5:', got double space in: {stderr:?}"
    );
}
