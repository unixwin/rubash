use super::*;

/// Bash posix-mode notes item 68: the reset spec must be all digits, so
/// `trap USR1` is a usage violation. The POSIX path returns GNU's RAW
/// internal EX_USAGE (258) — the execute_trap wrapper keys
/// special_builtin_failed on > EX_SHERRBASE and converts it to the
/// user-visible 2; the default mode keeps the historical reset-by-name
/// (it removes the USR1 trap and succeeds).
#[test]
fn posix_reset_by_name_returns_internal_usage() {
    let mut env_vars = VarTable::default();
    env_vars.insert("__RUBASH_SETOPT_posix".to_string(), "1".to_string());
    let mut out = Vec::new();
    let mut err = Vec::new();
    let status = execute_with_io(&["USR1".to_string()], &mut env_vars, &mut out, &mut err).unwrap();
    assert_eq!(status, EX_USAGE_INTERNAL);
    assert!(String::from_utf8(err).unwrap().contains("usage: trap"));

    let mut env_vars = VarTable::default();
    let mut out = Vec::new();
    let mut err = Vec::new();
    let status = execute_with_io(&["USR1".to_string()], &mut env_vars, &mut out, &mut err).unwrap();
    assert_eq!(status, 0);

    // The all-digit reset form keeps working in POSIX mode.
    let mut env_vars = VarTable::default();
    env_vars.insert("__RUBASH_SETOPT_posix".to_string(), "1".to_string());
    let mut out = Vec::new();
    let mut err = Vec::new();
    let status = execute_with_io(&["15".to_string()], &mut env_vars, &mut out, &mut err).unwrap();
    assert_eq!(status, 0);
}

/// Bash posix-mode notes item 67: `trap` displays signal names without
/// the leading SIG; the default mode keeps the stored SIGx spelling and
/// pseudo-signals (EXIT/ERR) pass through either way.
#[test]
fn posix_trap_display_strips_the_sig_prefix() {
    assert_eq!(display_signal_name("SIGUSR1", true), "USR1");
    assert_eq!(display_signal_name("SIGUSR1", false), "SIGUSR1");
    assert_eq!(display_signal_name("EXIT", true), "EXIT");
    assert_eq!(display_signal_name("ERR", false), "ERR");
}

/// rubash#2193: startup consumption keys the transported entry-ignore
/// set by signal number. A short-name payload and its full-name
/// spelling collapse onto the one canonical key; entries naming no
/// signal in this table and the pseudo-signals are dropped.
#[test]
fn orig_ignored_transport_canonicalizes_by_number() {
    let mut env_vars = VarTable::default();
    env_vars.insert(
        TRAP_ORIG_IGNORES.to_string(),
        "USR1:SIGUSR1:BOGUS:EXIT:0".to_string(),
    );
    super::canonicalize_orig_ignored_signals(&mut env_vars);
    assert_eq!(
        super::orig_ignored_signals(&env_vars),
        vec!["SIGUSR1".to_string()]
    );
}

/// rubash#2193 on the Linux-numbering tables (glibc and the Windows
/// wire format): signal 38's slot is named, so a bare-number payload
/// and the full-name spelling are the same entry.
#[cfg(any(target_os = "linux", not(unix)))]
#[test]
fn orig_ignored_transport_number_keys_to_named_slot() {
    let mut env_vars = VarTable::default();
    env_vars.insert(TRAP_ORIG_IGNORES.to_string(), "38".to_string());
    super::canonicalize_orig_ignored_signals(&mut env_vars);
    assert_eq!(
        super::orig_ignored_signals(&env_vars),
        vec!["SIGRTMIN+4".to_string()]
    );

    let mut env_vars = VarTable::default();
    env_vars.insert(TRAP_ORIG_IGNORES.to_string(), "38:SIGRTMIN+4".to_string());
    super::canonicalize_orig_ignored_signals(&mut env_vars);
    assert_eq!(
        super::orig_ignored_signals(&env_vars),
        vec!["SIGRTMIN+4".to_string()]
    );
}

/// rubash#2193 on bionic: signal 38 is a hole (32..40 nameless), so
/// the bare number IS the canonical key and survives unchanged.
#[cfg(target_os = "android")]
#[test]
fn orig_ignored_transport_number_keys_to_hole_slot() {
    let mut env_vars = VarTable::default();
    env_vars.insert(TRAP_ORIG_IGNORES.to_string(), "38".to_string());
    super::canonicalize_orig_ignored_signals(&mut env_vars);
    assert_eq!(
        super::orig_ignored_signals(&env_vars),
        vec!["38".to_string()]
    );
}

/// rubash#2193: after seeding, a short-name transport payload has
/// rebuilt the canonical trap-table entry and is hard-ignored under
/// its canonical key (set/reset become silent no-ops).
#[test]
fn seed_startup_traps_rebuilds_short_name_transport() {
    let mut env_vars = VarTable::default();
    env_vars.insert(TRAP_ORIG_IGNORES.to_string(), "USR1".to_string());
    super::seed_startup_traps(&mut env_vars);
    assert_eq!(
        env_vars.get(&super::trap_key("SIGUSR1")),
        Some(&String::new())
    );
    assert!(super::trap_list(&env_vars).contains("SIGUSR1"));
    assert!(super::is_hard_ignored(&env_vars, "SIGUSR1"));
}

/// The trap table and the kill builtin's table must name the same signal
/// for the same number on every platform (GNU has ONE signal_names[]
/// serving trap.c:236 decode_signal and builtins/kill.def). Any cfg
/// drift between trap.rs and kill.rs breaks here first.
#[test]
fn trap_table_agrees_with_kill_table() {
    let table = super::Platform::host().signal_table();
    for (index, entry) in table.iter().enumerate() {
        let number = (index + 1).to_string();
        let kill_name = crate::signals::translate_signal(&number);
        match (entry.sig_name.is_empty(), kill_name) {
            (true, None) => {}
            (false, Some(name)) => {
                assert_eq!(entry.sig_name, format!("SIG{name}"), "signal {}", index + 1);
            }
            (true, Some(name)) => panic!(
                "kill names signal {} ({name}) but trap slot {} is empty",
                index + 1,
                index + 1
            ),
            (false, None) => panic!(
                "trap names signal {} ({}) but kill has no name for it",
                index + 1,
                entry.sig_name
            ),
        }
    }
    // Reverse direction: every kill-table row lands on the same trap slot.
    for number in 1..=table.len() {
        if let Some(name) = crate::signals::translate_signal(&number.to_string()) {
            let expected = format!("SIG{name}");
            assert_eq!(
                super::normalize_signal(&number.to_string()),
                Some(expected),
                "trap slot for signal {number}"
            );
        }
    }
}

/// Positional slots must carry the libc name of THIS platform's signal
/// number (the mksignames.c contract; CI runs this on ubuntu and macos,
/// where it is the Darwin-drift trip wire: CHLD=20, CONT=19, USR1=30).
#[cfg(unix)]
#[test]
fn positional_slots_match_libc() {
    for (constant, name) in [
        (libc::SIGHUP, "SIGHUP"),
        (libc::SIGINT, "SIGINT"),
        (libc::SIGQUIT, "SIGQUIT"),
        (libc::SIGILL, "SIGILL"),
        (libc::SIGTRAP, "SIGTRAP"),
        (libc::SIGABRT, "SIGABRT"),
        (libc::SIGFPE, "SIGFPE"),
        (libc::SIGKILL, "SIGKILL"),
        (libc::SIGSEGV, "SIGSEGV"),
        (libc::SIGPIPE, "SIGPIPE"),
        (libc::SIGALRM, "SIGALRM"),
        (libc::SIGTERM, "SIGTERM"),
        (libc::SIGCHLD, "SIGCHLD"),
        (libc::SIGCONT, "SIGCONT"),
        (libc::SIGSTOP, "SIGSTOP"),
        (libc::SIGTSTP, "SIGTSTP"),
        (libc::SIGTTIN, "SIGTTIN"),
        (libc::SIGTTOU, "SIGTTOU"),
        (libc::SIGXCPU, "SIGXCPU"),
        (libc::SIGXFSZ, "SIGXFSZ"),
        (libc::SIGVTALRM, "SIGVTALRM"),
        (libc::SIGPROF, "SIGPROF"),
        (libc::SIGWINCH, "SIGWINCH"),
        (libc::SIGUSR1, "SIGUSR1"),
        (libc::SIGUSR2, "SIGUSR2"),
    ] {
        let slot = super::Platform::host()
            .signal_table()
            .get(constant as usize - 1)
            .map(|entry| entry.sig_name)
            .unwrap_or("<past end>");
        assert_eq!(slot, name, "slot for libc signal {name}");
        assert_eq!(
            super::normalize_signal(name),
            Some(name.to_string()),
            "{name}"
        );
        let bare = name.trim_start_matches("SIG");
        assert_eq!(
            super::normalize_signal(bare),
            Some(name.to_string()),
            "{bare}"
        );
        assert_eq!(
            super::normalize_signal(&constant.to_string()),
            Some(name.to_string()),
            "numeric {name}"
        );
    }
}

/// Linux keeps the RT arithmetic names (signames.c:92-139) and the
/// 32/33 holes GNU's trap -l skips.
#[cfg(target_os = "linux")]
#[test]
fn linux_realtime_and_holes() {
    assert_eq!(super::normalize_signal("RTMIN"), Some("SIGRTMIN".into()));
    assert_eq!(
        super::normalize_signal("RTMIN+1"),
        Some("SIGRTMIN+1".into())
    );
    assert_eq!(super::normalize_signal("34"), Some("SIGRTMIN".into()));
    assert_eq!(super::normalize_signal("64"), Some("SIGRTMAX".into()));
    assert_eq!(super::normalize_signal("STKFLT"), Some("SIGSTKFLT".into()));
    assert_eq!(super::normalize_signal("17"), Some("SIGCHLD".into()));
    // Holes key by bare number (GNU: `trap '' 32` lists as
    // `trap -- '' 32`; rubash#1124).
    assert_eq!(super::normalize_signal("32"), Some("32".into()));
    assert_eq!(super::normalize_signal("33"), Some("33".into()));
    assert_eq!(super::normalize_signal("65"), None);
    assert_eq!(super::entry_ignored_key(32), Some("32".into()));
    assert_eq!(super::entry_ignored_key(38), Some("SIGRTMIN+4".into()));
    assert_eq!(super::entry_ignored_key(65), None);
}

/// Android (bionic): the realtime block sits at 41..64
/// (`__libc_current_sigrtmin/max`), with 32..40 holes GNU's trap -l
/// skips (rubash#1036).
#[cfg(target_os = "android")]
#[test]
fn android_realtime_and_holes() {
    assert_eq!(super::normalize_signal("RTMIN"), Some("SIGRTMIN".into()));
    assert_eq!(
        super::normalize_signal("RTMIN+7"),
        Some("SIGRTMIN+7".into())
    );
    assert_eq!(super::normalize_signal("RTMAX"), Some("SIGRTMAX".into()));
    assert_eq!(
        super::normalize_signal("RTMAX-1"),
        Some("SIGRTMAX-1".into())
    );
    assert_eq!(super::normalize_signal("41"), Some("SIGRTMIN".into()));
    assert_eq!(super::normalize_signal("52"), Some("SIGRTMIN+11".into()));
    assert_eq!(super::normalize_signal("53"), Some("SIGRTMAX-11".into()));
    assert_eq!(super::normalize_signal("64"), Some("SIGRTMAX".into()));
    assert_eq!(super::normalize_signal("STKFLT"), Some("SIGSTKFLT".into()));
    assert_eq!(super::normalize_signal("17"), Some("SIGCHLD".into()));
    // Bionic holes 32..40 key by bare number; signal 38 is the
    // entry-ignored hole of rubash#1124 (GNU: `trap -- '' 38`).
    assert_eq!(super::normalize_signal("32"), Some("32".into()));
    assert_eq!(super::normalize_signal("40"), Some("40".into()));
    assert_eq!(super::normalize_signal("65"), None);
    assert_eq!(super::entry_ignored_key(38), Some("38".into()));
    assert_eq!(super::entry_ignored_key(41), Some("SIGRTMIN".into()));
}

/// Darwin/BSD: reordered slots follow libc, Linux-only names are gone.
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
#[test]
fn darwin_family_slots() {
    assert_eq!(super::normalize_signal("EMT"), Some("SIGEMT".into()));
    assert_eq!(super::normalize_signal("INFO"), Some("SIGINFO".into()));
    assert_eq!(super::normalize_signal("17"), Some("SIGSTOP".into()));
    assert_eq!(super::normalize_signal("18"), Some("SIGTSTP".into()));
    assert_eq!(super::normalize_signal("19"), Some("SIGCONT".into()));
    assert_eq!(super::normalize_signal("20"), Some("SIGCHLD".into()));
    assert_eq!(super::normalize_signal("30"), Some("SIGUSR1".into()));
    assert_eq!(super::normalize_signal("31"), Some("SIGUSR2".into()));
    assert_eq!(super::normalize_signal("STKFLT"), None);
    assert_eq!(super::normalize_signal("PWR"), None);
    assert_eq!(super::normalize_signal("RTMIN"), None);
    assert_eq!(super::normalize_signal("RTMAX"), None);
    assert_eq!(super::normalize_signal("32"), None);
    assert_eq!(super::normalize_signal("64"), None);
}

#[test]
fn leading_double_dash_stops_option_scanning() {
    let mut vars = super::VarTable::default();
    let mut out = Vec::new();
    let mut err = Vec::new();
    let rc = super::execute_with_io(
        &["--".to_string(), "-x".to_string(), "INT".to_string()],
        &mut vars,
        &mut out,
        &mut err,
    )
    .unwrap();
    assert_eq!(rc, 0, "stderr={}", String::from_utf8_lossy(&err));

    out.clear();
    err.clear();
    let rc = super::execute_with_io(
        &["-p".to_string(), "INT".to_string()],
        &mut vars,
        &mut out,
        &mut err,
    )
    .unwrap();
    assert_eq!(rc, 0);
    assert_eq!(
        String::from_utf8(out).unwrap().trim(),
        "trap -- '-x' SIGINT"
    );

    let mut out = Vec::new();
    let mut err = Vec::new();
    let rc = super::execute_with_io(
        &["--".to_string(), "-p".to_string(), "INT".to_string()],
        &mut vars,
        &mut out,
        &mut err,
    )
    .unwrap();
    assert_eq!(rc, 0);
    out.clear();
    super::execute_with_io(
        &["-p".to_string(), "INT".to_string()],
        &mut vars,
        &mut out,
        &mut err,
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap().trim(),
        "trap -- '-p' SIGINT"
    );
}

/// Non-unix builds pin the Windows mailbox wire format (Linux
/// numbering) — the GNU 5.3.0 WSL baseline contract.
#[cfg(not(unix))]
#[test]
fn wire_format_slots_are_linux_numbering() {
    let table = super::Platform::host().signal_table();
    assert_eq!(table.len(), 64);
    assert_eq!(table[16].sig_name, "SIGCHLD");
    assert_eq!(table[17].sig_name, "SIGCONT");
    assert_eq!(table[18].sig_name, "SIGSTOP");
    assert_eq!(table[19].sig_name, "SIGTSTP");
    assert_eq!(table[9].sig_name, "SIGUSR1");
    assert_eq!(table[28].sig_name, "SIGIO");
    assert_eq!(table[29].sig_name, "SIGPWR");
    assert_eq!(table[33].sig_name, "SIGRTMIN");
    assert_eq!(table[63].sig_name, "SIGRTMAX");
}

#[test]
fn trap_listing_uses_platform_order_and_refreshes_membership() {
    let mut vars = VarTable::default();
    let list = |vars: &VarTable, commands| {
        let mut out = Vec::new();
        print_traps(vars, None, Platform::Linux, &mut out, false, commands).unwrap();
        String::from_utf8(out).unwrap()
    };
    assert!(list(&vars, true).is_empty());
    set_trap(&mut vars, "ERR", "report");
    set_trap(&mut vars, "SIGTERM", "");
    set_trap(&mut vars, "SIGINT", "stop");
    set_trap(&mut vars, "EXIT", "finish");
    assert_eq!(
        list(&vars, true),
        "trap -- 'finish' EXIT\ntrap -- 'stop' SIGINT\ntrap -- '' SIGTERM\ntrap -- 'report' ERR\n"
    );
    remove_trap(&mut vars, "SIGINT");
    vars.insert("__RUBASH_SETOPT_posix".into(), "1".into());
    assert_eq!(
        list(&vars, false),
        "trap -- 'finish' EXIT\ntrap -- '' TERM\ntrap -- 'report' ERR\n"
    );
    let all = list(&vars, true);
    assert!(all.contains("trap -- - INT\n"));
    assert!(all.contains("trap -- - 32\ntrap -- - 33\n"));
    assert!(all.ends_with("trap -- - DEBUG\ntrap -- 'report' ERR\ntrap -- - RETURN\n"));
}

#[test]
fn numeric_reset_decodes_operands_using_selected_platform() {
    let mut vars = VarTable::default();
    set_trap(&mut vars, "SIGSYS", "keep_sys");
    set_trap(&mut vars, "SIGUSR2", "drop_usr2");
    set_trap(&mut vars, "SIGINT", "drop_int");

    let args = vec!["31".to_string(), "INT".to_string()];
    let mut out = Vec::new();
    let mut err = Vec::new();
    let status =
        execute_with_io_for_platform(&args, &mut vars, &mut out, &mut err, Platform::MacOs)
            .unwrap();
    assert_eq!(status, 0);
    assert!(err.is_empty(), "stderr: {}", String::from_utf8_lossy(&err));
    let mut listed = Vec::new();
    print_traps(&vars, None, Platform::MacOs, &mut listed, false, true).unwrap();
    assert_eq!(
        String::from_utf8(listed).unwrap(),
        "trap -- 'keep_sys' SIGSYS\n"
    );
}
