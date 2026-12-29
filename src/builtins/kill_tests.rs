use super::*;
use crate::signals::table::{signal_number_from_spec, sigspec_accepted};

/// Bash posix-mode notes item 58: the SIG-prefixed spelling is an invalid
/// signal specification in POSIX mode; the default mode keeps accepting
/// both spellings. Probed on the validator itself - a live `kill` would
/// either usage-out on the missing pid operand or signal the test process.
#[test]
fn posix_rejects_sig_prefixed_specifications() {
    assert!(!sigspec_accepted("SIGKILL", true));
    assert!(!sigspec_accepted("SIGUSR1", true));
    assert!(sigspec_accepted("SIGKILL", false));
    assert!(sigspec_accepted("SIGUSR1", false));
}

/// Numbers and bare names stay valid signal specifications in POSIX mode.
#[test]
fn posix_still_accepts_numbers_and_bare_names() {
    assert!(sigspec_accepted("9", true));
    assert!(sigspec_accepted("KILL", true));
    assert!(sigspec_accepted("15", true));
    assert!(sigspec_accepted("TERM", false));
}

/// rubash#1386: `kill -l` name lookup folds case on the whole spec —
/// the SIG prefix included — so mixed/lowercase prefixed spellings
/// print their number like the uppercase ones.
#[test]
fn mixed_case_prefixed_names_translate() {
    for spec in ["SigTerm", "sigterm", "SIGTERM", "sIgTeRm", "Term", "term"] {
        assert_eq!(translate_signal(spec), Some("15"), "{spec}");
    }
    assert_eq!(translate_signal("sighup"), Some("1"));
    assert_eq!(translate_signal("SigHup"), Some("1"));
    // The SIGNALS table is cfg-gated per platform (USR1 is 10 on
    // Linux/Android/Windows but 30 on macOS/FreeBSD); the test must
    // follow the platform number, not hardcode the Linux one, and
    // must not reach for libc: the crate is a unix-only dependency
    // while this test module also compiles on Windows (the goldens
    // job runs cargo test --lib there).
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    let usr1 = "30";
    #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
    let usr1 = "10";
    assert_eq!(translate_signal("sigusr1"), Some(usr1));
}

/// rubash#1386: the EXIT pseudo-signal takes no SIG prefix in GNU
/// (signal_names[0] is "EXIT", not "SIGEXIT") — bare EXIT folds case
/// and translates to 0; every prefixed spelling is invalid.
#[test]
fn exit_takes_no_sig_prefix_in_translation() {
    for spec in ["EXIT", "Exit", "exit"] {
        assert_eq!(translate_signal(spec), Some("0"), "{spec}");
    }
    for spec in ["SIGEXIT", "SigExit", "sigexit"] {
        assert_eq!(translate_signal(spec), None, "{spec}");
    }
}

/// rubash#1385: the `-s`/`-n`/`-SPEC` decode folds case on the whole
/// spec, so mixed/lowercase prefixed spellings resolve to the same
/// signal number as the uppercase ones.
#[test]
fn mixed_case_prefixed_specs_decode() {
    for spec in ["SigTerm", "sigterm", "SIGTERM", "sIgTeRm", "Term", "term"] {
        assert!(sigspec_accepted(spec, false), "{spec}");
        assert_eq!(signal_number_from_spec(spec), Some(15), "{spec}");
    }
    assert_eq!(signal_number_from_spec("sighup"), Some(1));
    assert_eq!(signal_number_from_spec("SigHup"), Some(1));
    // Same platform-number note as mixed_case_prefixed_names_translate.
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    assert_eq!(signal_number_from_spec("sigusr1"), Some(30));
    #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
    assert_eq!(signal_number_from_spec("sigusr1"), Some(10));
}

/// rubash#1385: bare EXIT (any case) decodes to signal 0 in both
/// modes — the old exact-`EXIT` compare let `kill -s Exit` fall
/// through to the TERM default — and every SIG-prefixed EXIT
/// spelling is NO_SIG.
#[test]
fn exit_decodes_to_zero_without_prefix() {
    for spec in ["EXIT", "Exit", "exit"] {
        assert_eq!(signal_number_from_spec(spec), Some(0), "{spec}");
        assert!(sigspec_accepted(spec, true), "{spec}");
    }
    for spec in ["SIGEXIT", "SigExit", "sigexit"] {
        assert_eq!(signal_number_from_spec(spec), None, "{spec}");
        assert!(!sigspec_accepted(spec, false), "{spec}");
    }
}

/// rubash#4205: the executor's tracked-job deliveries go through
/// `kill_single_operand` instead of re-entering the builtin with
/// synthesized argv; every face of that old call must be kept — the
/// numeric spec's decode check, the signal-0 group probe arm, the
/// pid operand check, and the kill_pid diagnostics. A pid past every
/// live pid (2147483646) is the deterministic dead target on both
/// platforms (ESRCH / OpenProcess ERROR_INVALID_PARAMETER).
#[test]
fn single_operand_matches_the_synthesized_builtin_call() {
    const DEAD: &str = "2147483646";
    let run = |operand: &str, signal: i32| {
        let mut stderr = Vec::new();
        let delivered = kill_single_operand(operand, signal, &mut stderr).expect("write to a Vec");
        let mut via_builtin = Vec::new();
        let status = execute_with_io(
            &[format!("-{signal}"), operand.to_string()],
            &mut std::io::sink(),
            &mut via_builtin,
        )
        .expect("write to a Vec");
        assert_eq!(
            delivered,
            status == 0,
            "{operand}/{signal}: verdict must match the builtin's status"
        );
        assert_eq!(
            stderr, via_builtin,
            "{operand}/{signal}: diagnostics must match the builtin's"
        );
        (delivered, String::from_utf8(stderr).expect("utf-8"))
    };
    // The signal-0 group probes and the current-group pid 0.
    assert_eq!(run("0", 0), (true, String::new()));
    assert_eq!(run("-1", 0), (true, String::new()));
    // A dead pid: kill_error's `(pid) - strerror`.
    let (delivered, text) = run(DEAD, 0);
    assert!(!delivered);
    assert!(
        text.ends_with(&format!("kill: ({DEAD}) - No such process\n")),
        "{text:?}"
    );
    // A trap pseudo-signal number is not a decodable spec here
    // (kill -66 is sh_invalidsig before any delivery).
    let (delivered, text) = run(DEAD, 66);
    assert!(!delivered);
    assert!(
        text.ends_with("kill: 66: invalid signal specification\n"),
        "{text:?}"
    );
    // Outside pid_t: sh_badpid.
    let (delivered, text) = run("99999999999", 15);
    assert!(!delivered);
    assert!(
        text.ends_with("kill: `99999999999': not a pid or valid job spec\n"),
        "{text:?}"
    );
}

/// POSIX mode drops DSIG_SIGPREFIX: prefixed spellings fold case for
/// the rejection too, bare names still decode.
#[test]
fn posix_rejects_prefixed_specs_in_any_case() {
    assert!(!sigspec_accepted("sigterm", true));
    assert!(!sigspec_accepted("SigTerm", true));
    assert!(sigspec_accepted("term", true));
    assert!(sigspec_accepted("Term", true));
}
