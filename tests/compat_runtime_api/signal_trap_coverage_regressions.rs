//! Signal trap coverage regressions (rubash#1511; GNU bash 5.3.20
//! oracle-verified 2026-10-25).
//!
//! Until the fix, the kernel-signal backend managed only seven signals
//! (HUP/INT/QUIT/TERM/USR1/USR2/PIPE) plus the SIGSEGV/SIGBUS fatal
//! pair. A `trap` on any other signal changed nothing at the kernel:
//! trapped terminating signals still killed the shell by their default
//! action (the handler never ran), `trap '' SIG` never installed
//! SIG_IGN, and a trapped SIGURG/SIGWINCH was never delivered. These
//! tests pin the GNU behavior for the newly managed set: the handler
//! runs and the shell survives; the ignore form survives silently; an
//! untrapped delivery dies at 128+n; an armed EXIT trap reroutes the
//! named terminating signals (but not URG/WINCH or the realtime block,
//! which GNU's compile-time terminating set cannot name).

use std::process::Command;

fn rubash(script: &str) -> (String, String, Option<i32>, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .expect("run rubash");
    #[cfg(unix)]
    let signal = {
        use std::os::unix::process::ExitStatusExt;
        output.status.signal()
    };
    #[cfg(not(unix))]
    let signal = None;
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
        signal,
    )
}

/// The parent-observed death status of an untrapped terminating
/// delivery: GNU's parent sees 128+n whether the shell died by the
/// signal or exited with that code.
fn assert_dies_at(script: &str, n: i32) {
    let (stdout, _stderr, code, signal) = rubash(script);
    assert!(
        code == Some(128 + n) || signal == Some(n),
        "expected death at {} for {script:?}, got code={code:?} signal={signal:?} stdout={stdout:?}",
        128 + n
    );
    assert!(
        !stdout.contains("alive"),
        "shell must not survive {script:?}: {stdout:?}"
    );
}

#[cfg(target_os = "linux")]
const NEWLY_MANAGED: &[&str] = &[
    "ILL", "TRAP", "ABRT", "FPE", "ALRM", "STKFLT", "XCPU", "XFSZ", "VTALRM", "PROF", "IO", "PWR",
    "SYS", "URG", "WINCH", "RTMIN", "RTMIN+1", "RTMAX-1", "RTMAX",
];

#[cfg(not(target_os = "linux"))]
const NEWLY_MANAGED: &[&str] = &[
    "ILL", "TRAP", "ABRT", "FPE", "ALRM", "XCPU", "XFSZ", "VTALRM", "PROF", "IO", "SYS", "URG",
    "WINCH",
];

/// Trapped form: the handler runs and the shell survives (GNU installs
/// one handler per trapped signal, sig.c:830).
#[test]
fn issue_1511_trapped_signals_run_handler_and_survive() {
    for sig in NEWLY_MANAGED {
        let script = format!("trap 'echo got' {sig}; kill -{sig} $$; echo alive");
        let (stdout, _stderr, code, _signal) = rubash(&script);
        assert_eq!(
            stdout, "got\nalive\n",
            "trapped {sig} must run its handler and survive"
        );
        assert_eq!(code, Some(0), "trapped {sig} exit code");
    }
}

/// Ignore form: `trap '' SIG` installs SIG_IGN; the shell survives and
/// prints nothing for the delivery.
#[test]
fn issue_1511_ignored_signals_survive_silently() {
    for sig in NEWLY_MANAGED {
        let script = format!("trap '' {sig}; kill -{sig} $$; echo alive");
        let (stdout, _stderr, code, _signal) = rubash(&script);
        assert_eq!(stdout, "alive\n", "ignored {sig} must be survivable");
        assert_eq!(code, Some(0), "ignored {sig} exit code");
    }
}

/// Untrapped form: the kernel default action kills the shell at
/// 128+n (the pre-existing contract, extended to the new set).
#[test]
fn issue_1511_untrapped_signals_still_kill() {
    assert_dies_at("kill -ALRM $$; echo alive", 14);
    assert_dies_at("kill -ILL $$; echo alive", 4);
    assert_dies_at("kill -PROF $$; echo alive", 27);
    #[cfg(target_os = "linux")]
    assert_dies_at("kill -RTMIN $$; echo alive", 34);
}

/// Reset form: `trap - SIG` restores the default disposition, so a
/// later delivery kills again (the reconcile Default path).
#[test]
fn issue_1511_reset_restores_default_death() {
    assert_dies_at(
        "trap 'echo got' ALRM; trap - ALRM; kill -ALRM $$; echo alive",
        14,
    );
}

/// EXIT-trap reroute (sig.c:226-229): with only an EXIT trap armed, a
/// named terminating signal runs the EXIT trap and dies at 128+n.
#[test]
fn issue_1511_exit_trap_reroutes_named_terminating_signals() {
    let (stdout, _e, _c, _s) = rubash("trap 'echo exited' EXIT; kill -ALRM $$; echo alive");
    assert_eq!(stdout, "exited\n", "EXIT trap must run for untrapped ALRM");
    assert_dies_at("trap 'echo exited' EXIT; kill -ALRM $$; echo alive", 14);
}

/// EXIT-trap reroute exclusions: GNU's terminating set is a
/// compile-time table — it cannot name the realtime signals, and it
/// excludes the default-ignore pair (URG/WINCH are simply ignored).
#[test]
fn issue_1511_exit_trap_does_not_reroute_rt_or_default_ignore() {
    #[cfg(target_os = "linux")]
    {
        let (stdout, _e, _c, _s) = rubash("trap 'echo exited' EXIT; kill -RTMIN $$; echo alive");
        assert_eq!(
            stdout, "",
            "EXIT trap must NOT run for untrapped RTMIN: {stdout:?}"
        );
        assert_dies_at("trap 'echo exited' EXIT; kill -RTMIN $$; echo alive", 34);
    }
    let (stdout, _e, code, _s) = rubash("trap 'echo exited' EXIT; kill -URG $$; echo alive");
    assert_eq!(
        stdout, "alive\nexited\n",
        "URG is default-ignored; the EXIT trap runs only at normal exit: {stdout:?}"
    );
    assert_eq!(code, Some(0));
}

/// The 30-signal storm from the #1511 report, reduced to the
/// killable-in-process set: every trapped signal's handler must run
/// and the shell must survive the whole storm (pre-fix it died at
/// SIGILL, the first unmanaged delivery).
#[test]
fn issue_1511_signal_storm_completes() {
    let sigs = [
        "HUP", "INT", "QUIT", "ILL", "TRAP", "ABRT", "FPE", "USR1", "ALRM", "TERM", "STKFLT",
        "USR2", "PIPE", "XCPU", "XFSZ", "VTALRM", "PROF", "WINCH", "IO", "PWR", "SYS", "URG",
        "RTMIN", "RTMAX",
    ];
    let mut script = String::new();
    for sig in sigs {
        script.push_str(&format!("trap 'echo {sig}' {sig}; "));
    }
    for sig in sigs {
        script.push_str(&format!("kill -{sig} $$; "));
    }
    script.push_str("echo survived");
    let (stdout, _stderr, code, _signal) = rubash(&script);
    assert_eq!(code, Some(0), "storm must complete: {stdout:?}");
    for sig in sigs {
        assert!(
            stdout.lines().any(|line| line == sig),
            "storm output missing handler line for {sig}: {stdout:?}"
        );
    }
    assert!(
        stdout.contains("survived"),
        "storm survivor line: {stdout:?}"
    );
}

// GNU sig.c:127 terminating_signals and :590 termsig_handler. A kill
// addressed to a simulated subshell completes successfully before EXIT,
// but the parent still observes death by signal, even after an explicit exit.
#[cfg(unix)]
#[test]
fn subshell_signal_exit_caught_terminators() {
    for sig in [
        libc::SIGHUP,
        libc::SIGINT,
        libc::SIGTERM,
        libc::SIGUSR1,
        libc::SIGUSR2,
        libc::SIGPIPE,
        libc::SIGALRM,
        libc::SIGXCPU,
        libc::SIGXFSZ,
        libc::SIGVTALRM,
        libc::SIGSYS,
    ] {
        let script = format!(
            "(trap 'echo X $?; exit 3' EXIT; false; kill -{sig} $BASHPID; echo no); echo rc=$?"
        );
        let (out, err, code, _) = rubash(&script);
        assert_eq!(code, Some(0), "{script}: {err}");
        assert_eq!(out, format!("X 0\nrc={}\n", 128 + sig), "{script}: {err}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn subshell_signal_exit_uncaught_signals_skip_cleanup() {
    for (sig, n) in [
        ("PROF", libc::SIGPROF),
        ("STKFLT", libc::SIGSTKFLT),
        ("KILL", libc::SIGKILL),
        ("QUIT", libc::SIGQUIT),
    ] {
        let script = format!(
            "trap 'echo parent' EXIT; (trap 'echo cleanup; exit 3' EXIT; kill -{sig} $BASHPID; echo no); echo rc=$?"
        );
        let (out, err, code, _) = rubash(&script);
        assert_eq!(code, Some(0), "{script}: {err}");
        assert_eq!(out, format!("rc={}\nparent\n", 128 + n), "{script}: {err}");
    }
}

#[cfg(unix)]
#[test]
fn subshell_signal_exit_preserves_return_diagnostic_and_normal_exit() {
    let (out, err, code, _) = rubash(
        "g() { (trap 'return 7; echo after' EXIT; kill -TERM $BASHPID); echo $?; }; g
         (trap 'echo normal $?; exit 3' EXIT; exit 143); echo $?",
    );
    assert_eq!(code, Some(0));
    assert_eq!(out, "after\n143\nnormal 143\n3\n");
    assert!(
        err.contains("can only `return' from a function or sourced script"),
        "{err}"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn uncaught_signals_skip_cleanup_for_direct_and_routed_delivery() {
    for sig in [libc::SIGPROF, libc::SIGSTKFLT, libc::SIGIO, libc::SIGPWR] {
        for kill in [format!("kill -{sig} $$"), format!("(kill -{sig} $$)")] {
            let script = format!("trap 'echo cleanup' EXIT; {kill}; echo no");
            let (out, err, _, death) = rubash(&script);
            assert_eq!(death, Some(sig), "{script}: {err}");
            assert_eq!(out, "", "{script}: {err}");
        }
    }
}

// sig.c:231 initialize_terminating_signals runs once. A later trap -
// restores the saved disposition (trap.c:938 restore_default_signal).
#[cfg(unix)]
#[test]
fn subshell_signal_exit_tracks_the_handler_saved_before_revert() {
    for (setup, expected) in [
        ("trap 'echo X' TERM EXIT; trap - TERM", "143\n"),
        ("trap 'echo X' EXIT TERM; trap - TERM", "X\n143\n"),
        ("trap '' TERM; trap 'echo X' EXIT; trap - TERM", "143\n"),
        ("trap -p; trap 'echo X' TERM EXIT; trap - TERM", "X\n143\n"),
    ] {
        let script = format!("({setup}; kill -TERM $BASHPID); echo $?");
        let (out, err, code, _) = rubash(&script);
        assert_eq!(code, Some(0), "{script}: {err}");
        assert_eq!(out, expected, "{script}: {err}");
    }
}

#[cfg(unix)]
#[test]
fn subshell_signal_exit_retains_the_outer_death_across_nested_cleanup() {
    let (out, err, code, _) = rubash(
        "(trap 'echo X; (kill -PROF $BASHPID); echo inner=$?' EXIT; kill -TERM $BASHPID); echo outer=$?",
    );
    assert_eq!(code, Some(0));
    assert_eq!(
        out,
        format!("X\ninner={}\nouter=143\n", 128 + libc::SIGPROF)
    );
    assert!(err.contains("Terminated"), "{err}");
}

#[cfg(unix)]
#[test]
fn subshell_signal_exit_contains_a_failing_action() {
    let (out, err, code, _) =
        rubash("(trap 'echo $((1/0)); echo no' EXIT; kill -TERM $BASHPID); echo outer=$?");
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(out, "outer=143\n");
    assert!(err.contains("division by 0"), "{err}");
}
