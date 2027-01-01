//! sig.c termsig_handler: a subshell killed by a caught terminating signal
//! runs its EXIT trap first and still reports the signal. Expected output is
//! GNU bash 5.3.20's.
#![cfg(unix)]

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
fn the_exit_trap_runs_before_a_signal_death() {
    for (signal, status) in [("HUP", 129), ("INT", 130), ("TERM", 143), ("USR1", 138)] {
        check(
            &format!(
                "(trap 'echo X $?' EXIT; false; kill -{signal} $BASHPID; echo no); echo rc=$?"
            ),
            &format!("X 0\nrc={status}\n"),
        );
    }
}

#[test]
fn the_exit_trap_cannot_change_the_signal_status() {
    check(
        "(trap 'echo X; exit 3' EXIT; kill -TERM $BASHPID); echo $?",
        "X\n143\n",
    );
    check(
        "g() { (trap 'return 7' EXIT; kill -TERM $BASHPID); echo $?; }; g",
        "143\n",
    );
}

#[test]
fn signals_that_run_no_exit_trap() {
    for (signal, status) in [("KILL", 137), ("QUIT", 131)] {
        check(
            &format!("(trap 'echo X' EXIT; kill -{signal} $BASHPID); echo $?"),
            &format!("{status}\n"),
        );
    }
}
