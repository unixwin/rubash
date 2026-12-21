/// Every row's digit string must parse back to its own number: the
/// second field feeds `kill -l USR1`-style name→number output.
#[test]
fn digit_field_matches_signal_number() {
    for entry in crate::platform::Platform::host().signal_table() {
        assert_eq!(
            entry.number_str.parse::<i32>().unwrap(),
            entry.number,
            "digit field {:?} does not match number {}",
            entry.number_str,
            entry.number
        );
    }
}

/// `kill -l` output order is a GNU-compatible surface; the table must
/// stay in strictly ascending signal-number order on every platform.
#[test]
fn table_is_in_ascending_signal_number_order() {
    for pair in crate::platform::Platform::host().signal_table().windows(2) {
        assert!(
            pair[0].number < pair[1].number,
            "signal table out of numeric order at {} then {}",
            pair[0].number,
            pair[1].number
        );
    }
}

/// Number→name for the libc constants of THIS platform.
#[test]
fn libc_numbers_translate_to_names() {
    assert_eq!(super::signal_name(libc::SIGHUP), Some("HUP"));
    assert_eq!(super::signal_name(libc::SIGINT), Some("INT"));
    assert_eq!(super::signal_name(libc::SIGUSR1), Some("USR1"));
    assert_eq!(super::signal_name(libc::SIGUSR2), Some("USR2"));
    assert_eq!(super::signal_name(libc::SIGCHLD), Some("CHLD"));
    assert_eq!(super::signal_name(libc::SIGCONT), Some("CONT"));
    assert_eq!(super::signal_name(libc::SIGSTOP), Some("STOP"));
    assert_eq!(super::signal_name(libc::SIGTSTP), Some("TSTP"));
    assert_eq!(super::signal_name(libc::SIGTERM), Some("TERM"));
}

/// Name→number round trip through the public spec parser.
#[test]
fn names_translate_to_libc_numbers() {
    for (name, constant) in [
        ("HUP", libc::SIGHUP),
        ("USR1", libc::SIGUSR1),
        ("USR2", libc::SIGUSR2),
        ("CHLD", libc::SIGCHLD),
        ("CONT", libc::SIGCONT),
        ("STOP", libc::SIGSTOP),
        ("TSTP", libc::SIGTSTP),
    ] {
        assert_eq!(
            super::signal_number_for_spec(name),
            Some(constant),
            "{name}"
        );
        assert_eq!(
            super::translate_signal(name),
            Some(constant.to_string().as_str()),
            "{name}"
        );
    }
    // `kill -l <number>` prints the name; `kill -l SIG<name>` prints the
    // number (kill.def list_signals translation).
    assert_eq!(
        super::translate_signal(&libc::SIGUSR1.to_string()),
        Some("USR1")
    );
}

#[test]
fn sigchld_and_sigcont_constants_match_table() {
    assert_eq!(super::signal_name(super::SIGCHLD_NUMBER), Some("CHLD"));
    assert_eq!(super::signal_name(super::SIGCONT_NUMBER), Some("CONT"));
    assert_eq!(super::SIGCHLD_NUMBER, libc::SIGCHLD);
    assert_eq!(super::SIGCONT_NUMBER, libc::SIGCONT);
}

/// Linux keeps the POSIX realtime block with GNU's arithmetic names
/// (signames.c:92-139). libc::SIGRTMIN is a function on glibc, so the
/// table pins the 34..64 contract as literals — assert the equality
/// here so a libc/ABI drift fails CI instead of shipping silently.
#[cfg(target_os = "linux")]
#[test]
fn linux_realtime_block_matches_libc() {
    assert_eq!(libc::SIGRTMIN(), 34);
    assert_eq!(libc::SIGRTMAX(), 64);
    assert_eq!(super::signal_name(34), Some("RTMIN"));
    assert_eq!(super::signal_name(64), Some("RTMAX"));
    assert_eq!(super::signal_name(35), Some("RTMIN+1"));
    assert_eq!(super::signal_name(49), Some("RTMIN+15"));
    assert_eq!(super::signal_name(50), Some("RTMAX-14"));
    assert_eq!(super::signal_number_for_spec("RTMIN"), Some(34));
    assert_eq!(super::signal_number_for_spec("RTMIN+1"), Some(35));
    assert_eq!(super::signal_number_for_spec("RTMAX"), Some(64));
    assert_eq!(super::signal_number_for_spec("SIGRTMIN+3"), Some(37));
    assert_eq!(super::signal_name(libc::SIGSTKFLT), Some("STKFLT"));
    assert_eq!(super::signal_name(libc::SIGPWR), Some("PWR"));
    assert_eq!(super::signal_name(libc::SIGIO), Some("IO"));
}

/// Android keeps its own POSIX realtime block at 41..64 with GNU's
/// arithmetic names (signames.c:92-139). bionic's RT base comes from
/// `__libc_current_sigrtmin/max()` (functions, like glibc), so the
/// table pins the literals and asserts the equality here so a
/// bionic ABI drift fails CI instead of shipping silently
/// (rubash#1036).
#[cfg(target_os = "android")]
#[test]
fn android_realtime_block_matches_bionic() {
    assert_eq!(unsafe { libc::__libc_current_sigrtmin() }, 41);
    assert_eq!(unsafe { libc::__libc_current_sigrtmax() }, 64);
    assert_eq!(super::signal_name(41), Some("RTMIN"));
    assert_eq!(super::signal_name(64), Some("RTMAX"));
    assert_eq!(super::signal_name(42), Some("RTMIN+1"));
    assert_eq!(super::signal_name(52), Some("RTMIN+11"));
    assert_eq!(super::signal_name(53), Some("RTMAX-11"));
    assert_eq!(super::signal_name(48), Some("RTMIN+7"));
    assert_eq!(super::signal_name(32), None);
    assert_eq!(super::signal_name(40), None);
    assert_eq!(super::signal_number_for_spec("RTMIN"), Some(41));
    assert_eq!(super::signal_number_for_spec("RTMIN+7"), Some(48));
    assert_eq!(super::signal_number_for_spec("RTMAX"), Some(64));
    assert_eq!(super::signal_number_for_spec("SIGRTMIN+3"), Some(44));
    assert_eq!(super::translate_signal("41"), Some("RTMIN"));
    assert_eq!(super::translate_signal("RTMIN"), Some("41"));
    assert_eq!(super::signal_name(libc::SIGSTKFLT as i32), Some("STKFLT"));
    assert_eq!(super::signal_name(libc::SIGPWR as i32), Some("PWR"));
    assert_eq!(super::signal_name(libc::SIGIO as i32), Some("IO"));
}

/// Darwin/BSD numbering: the slots that Linux fills differently
/// (signames.c guards SIGEMT/SIGINFO at :353/:442) must carry the BSD
/// names, and Linux-only signals must be absent.
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
#[test]
fn darwin_family_slots_follow_libc() {
    assert_eq!(super::signal_name(libc::SIGEMT as i32), Some("EMT"));
    assert_eq!(super::signal_name(libc::SIGINFO as i32), Some("INFO"));
    assert_eq!(super::signal_name(libc::SIGBUS as i32), Some("BUS"));
    assert_eq!(super::signal_name(libc::SIGSYS as i32), Some("SYS"));
    // Stop-family reorder: STOP=17, TSTP=18, CONT=19, CHLD=20.
    assert_eq!(libc::SIGSTOP, 17);
    assert_eq!(libc::SIGTSTP, 18);
    assert_eq!(libc::SIGCONT, 19);
    assert_eq!(libc::SIGCHLD, 20);
    // USR1/USR2 move to 30/31; slot 16 is URG, not STKFLT.
    assert_eq!(libc::SIGUSR1, 30);
    assert_eq!(libc::SIGUSR2, 31);
    assert_eq!(super::signal_name(16), Some("URG"));
    assert_eq!(super::signal_name(29), Some("INFO"));
    // No realtime signals on this platform.
    assert!(super::signal_number("RTMIN").is_none());
    assert!(super::signal_number("RTMAX").is_none());
    assert!(super::signal_name(32).is_none());
}
