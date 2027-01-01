//! trap.def trap_builtin: the first set/reset in a subshell frees the inherited trap strings.
//! Expected output is GNU bash 5.3.20's.

use std::process::Command;

fn check(script: &str, expected: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        expected,
        "script: {script}\nstderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn first_change_in_a_subshell_drops_inherited_traps() {
    check(
        r#"trap 'echo P' EXIT USR1; trap '' USR2; (trap 'x' TERM; trap -p)"#,
        "trap -- '' SIGUSR2\ntrap -- 'x' SIGTERM\nP\n",
    );
    check(
        r#"trap 'echo P' EXIT; (trap - INT; trap -p); echo ---"#,
        "---\nP\n",
    );
    check(
        r#"trap 'echo P' EXIT; (trap INT; trap -p); echo ---"#,
        "---\nP\n",
    );
    check(
        r#"trap 'echo P' EXIT; x=$(trap 'y' INT; trap -p); echo "$x"; trap -p"#,
        "trap -- 'y' SIGINT\ntrap -- 'echo P' EXIT\nP\n",
    );
}

#[test]
fn invalid_signal_still_frees_but_usage_error_does_not() {
    check(
        r#"trap 'echo P' EXIT; (trap x BOGUS; trap -p); echo ---"#,
        "---\nP\n",
    );
    check(
        r#"trap 'echo P' EXIT; (trap zzz; trap -p)"#,
        "trap -- 'echo P' EXIT\nP\n",
    );
    check(
        r#"trap 'echo P' EXIT; (trap -p)"#,
        "trap -- 'echo P' EXIT\nP\n",
    );
}

#[test]
fn inherited_err_and_return_traps_are_kept() {
    check(
        r#"trap 'e' ERR; set -E; (trap 'y' INT; trap -p)"#,
        "trap -- 'y' SIGINT\ntrap -- 'e' ERR\n",
    );
    check(
        r#"trap 'e' ERR; (trap 'y' INT; trap -p)"#,
        "trap -- 'y' SIGINT\n",
    );
}

#[test]
fn background_wrapper_rearm_preserves_inherited_trap_listing() {
    check(
        r#"set -E; trap ':' ERR; trap 'echo P' EXIT; (trap -p EXIT) & wait"#,
        "trap -- 'echo P' EXIT\nP\n",
    );
    check(
        r#"set -T; trap ':' DEBUG; trap 'echo P' EXIT; (trap -p EXIT) & wait"#,
        "trap -- 'echo P' EXIT\nP\n",
    );
    check(
        r#"set -E; trap ':' ERR; trap 'echo P' EXIT; (trap 'y' INT; trap -p) & wait"#,
        "trap -- 'y' SIGINT\ntrap -- ':' ERR\nP\n",
    );
}
