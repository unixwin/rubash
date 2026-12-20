//! Regression pins for rubash#4862:
//! `exec` SHLVL decrement must saturate instead of overflowing at `i64::MIN`
//! (covering both `builtins/exec/spawn_and_options.rs` and the `-c` tail-exec
//! path in `executor/external_inner.rs`).

#[cfg(unix)]
use std::process::Command;

#[cfg(unix)]
fn run_rubash(script: &str) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("failed to execute rubash");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[cfg(unix)]
#[test]
fn exec_shlvl_i64_min_clamps_to_zero_without_overflow() {
    // 1. Non-tail `exec printenv SHLVL` (exec_decremented_shlvl printenv arm)
    let (code, stdout, stderr) =
        run_rubash("export SHLVL=-9223372036854775808; exec printenv SHLVL; echo unreachable");
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout.trim(), "0", "stdout={stdout:?} stderr={stderr:?}");

    // 2. Non-tail `exec /usr/bin/env` (exec_decremented_shlvl spawn arm)
    let (code2, stdout2, stderr2) =
        run_rubash("export SHLVL=-9223372036854775808; exec /usr/bin/env; echo unreachable");
    assert_eq!(code2, 0, "stderr: {stderr2}");
    assert!(
        stdout2.lines().any(|l| l == "SHLVL=0"),
        "expected SHLVL=0 in exec /usr/bin/env output, got stdout={stdout2:?} stderr={stderr2:?}"
    );

    // 3. `-c` tail-exec replacement path (`executor/external_inner.rs`)
    let (code3, stdout3, stderr3) = run_rubash("export SHLVL=-9223372036854775808; exec env");
    assert_eq!(code3, 0, "stderr: {stderr3}");
    assert!(
        stdout3.lines().any(|l| l == "SHLVL=0"),
        "expected SHLVL=0 in tail-exec env output, got stdout={stdout3:?} stderr={stderr3:?}"
    );

    // 4. Sanity check normal decrement still yields current - 1
    let (code4, stdout4, stderr4) =
        run_rubash("export SHLVL=3; exec printenv SHLVL; echo unreachable");
    assert_eq!(code4, 0, "stderr: {stderr4}");
    assert_eq!(stdout4.trim(), "2", "stdout={stdout4:?} stderr={stderr4:?}");
}
