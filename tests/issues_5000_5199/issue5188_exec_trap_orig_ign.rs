use std::process::Command;

#[test]
fn issue5188_exec_preserves_ignored_signal_in_child_shell() {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env_remove("__RUBASH_TRAP_ORIG_IGN")
        .arg("-c")
        .arg(r#"s='trap; kill -TERM $$; echo alive'; (trap '' TERM; exec "$BASH" -c "$s")"#)
        .output()
        .expect("run rubash");

    assert!(
        output.status.success(),
        "expected rc=0, got {:?}, stdout={}, stderr={}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("trap -- '' SIGTERM"),
        "expected inherited SIGTERM ignore in child trap listing, got: {stdout:?}"
    );
    assert!(
        stdout.lines().any(|line| line.trim() == "alive"),
        "expected child shell to survive SIGTERM, got: {stdout:?}"
    );
}

#[test]
fn issue5188_exec_does_not_inherit_action_trap() {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env_remove("__RUBASH_TRAP_ORIG_IGN")
        .arg("-c")
        .arg(r#"(trap 'echo x' TERM; exec "$BASH" -c 'trap')"#)
        .output()
        .expect("run rubash");

    assert!(
        output.status.success(),
        "expected rc=0, got {:?}, stderr={}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("echo x"),
        "action trap must not be inherited across exec, got: {stdout:?}"
    );
}

#[cfg(unix)]
#[test]
fn issue5188_exec_transports_trap_orig_ign_marker_to_child_env() {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env_remove("__RUBASH_TRAP_ORIG_IGN")
        .arg("-c")
        .arg(r#"(trap '' TERM HUP; exec /usr/bin/printenv __RUBASH_TRAP_ORIG_IGN)"#)
        .output()
        .expect("run rubash");

    assert!(
        output.status.success(),
        "expected exec to pass __RUBASH_TRAP_ORIG_IGN, got {:?}, stderr={}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "SIGHUP:SIGTERM"
    );
}
