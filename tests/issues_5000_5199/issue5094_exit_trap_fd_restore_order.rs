//! rubash#5094: inside `$(f)` (the in-place function command substitution
//! fast path), `self.fd_table = saved_fd_table` must run AFTER the function's
//! EXIT trap completes (matching the AST substitution tail), not before:
//! 1. An `exec` redirection inside the EXIT trap must NOT leak into the caller
//!    after `$(f)` returns.
//! 2. A descriptor opened via `exec` inside `f`'s body must remain open while
//!    its EXIT trap runs, and must NOT leak into the caller afterwards.
//! 3. If the caller already had fd 3 open, an `exec 3>...` inside `$(f)`'s
//!    EXIT trap must restore the caller's original fd 3 target after `$(f)`
//!    returns.

use std::process::Command;

fn run_rubash(script: &str, dir: &str) -> (String, String, Option<i32>) {
    let bin = env!("CARGO_BIN_EXE_rubash");
    let out = Command::new(bin)
        .arg("-c")
        .arg(script)
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .env("RUBASH_PIN_DIR", dir)
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code(),
    )
}

#[test]
fn issue5094_exit_trap_exec_redir_does_not_leak_to_caller() {
    let dir = std::env::temp_dir().join(format!("rubash-issue5094-c1-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let dir_str = dir.to_string_lossy().replace('\\', "/");

    let script = r#"
set +e
d="$RUBASH_PIN_DIR"
f1() {
    trap 'exec 3>"$d/leak"; echo trap-wrote >&3' EXIT
    echo body1
}
out1=$(f1)
echo "out1=$out1"
if echo caller-wrote >&3 2>/dev/null; then
    echo "case1_caller_fd3=OPEN"
else
    echo "case1_caller_fd3=CLOSED"
fi
echo "leak:$(cat "$d/leak")"
"#;

    let (stdout, stderr, code) = run_rubash(script, &dir_str);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, Some(0), "stderr={stderr:?}");
    assert_eq!(
        stdout,
        "out1=body1\ncase1_caller_fd3=CLOSED\nleak:trap-wrote\n"
    );
}

#[test]
fn issue5094_body_fd_stays_live_during_exit_trap_and_closes_on_return() {
    let dir = std::env::temp_dir().join(format!("rubash-issue5094-c2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let dir_str = dir.to_string_lossy().replace('\\', "/");

    let script = r#"
set +e
d="$RUBASH_PIN_DIR"
f2() {
    exec 3>"$d/body_fd"
    trap 'echo trap-saw-body-fd >&3' EXIT
    echo body2 >&3
    echo stdout2
}
out2=$(f2)
echo "out2=$out2"
echo "body_fd:$(tr '\n' ',' < "$d/body_fd")"
if echo caller2 >&3 2>/dev/null; then
    echo "case2_caller_fd3=OPEN"
else
    echo "case2_caller_fd3=CLOSED"
fi
"#;

    let (stdout, stderr, code) = run_rubash(script, &dir_str);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, Some(0), "stderr={stderr:?}");
    assert_eq!(
        stdout,
        "out2=stdout2\nbody_fd:body2,trap-saw-body-fd,\ncase2_caller_fd3=CLOSED\n"
    );
}

#[test]
fn issue5094_caller_existing_fd_restored_after_exit_trap_override() {
    let dir = std::env::temp_dir().join(format!("rubash-issue5094-c3-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let dir_str = dir.to_string_lossy().replace('\\', "/");

    let script = r#"
set +e
d="$RUBASH_PIN_DIR"
exec 3>"$d/caller_orig"
f3() {
    trap 'exec 3>"$d/trap_override"; echo in-trap >&3' EXIT
    echo body3
}
out3=$(f3)
echo "out3=$out3"
echo after-f3 >&3
exec 3>&-
echo "orig:$(cat "$d/caller_orig")"
echo "override:$(cat "$d/trap_override")"
"#;

    let (stdout, stderr, code) = run_rubash(script, &dir_str);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, Some(0), "stderr={stderr:?}");
    assert_eq!(stdout, "out3=body3\norig:after-f3\noverride:in-trap\n");
}
