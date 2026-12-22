use super::*;

fn block(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

#[test]
fn writes_shadow_the_inherited_block() {
    let mut overlay = SessionEnvOverlay::over_block(block(&[("A", "1"), ("B", "2")]));
    overlay.record("A", Some("one"));
    overlay.record("B", None);
    overlay.record("C", Some("3"));
    assert_eq!(overlay.var("A").as_deref(), Some("one"));
    assert_eq!(
        overlay.var("B"),
        None,
        "a removal masks the inherited entry"
    );
    assert_eq!(overlay.var("C").as_deref(), Some("3"));
    assert_eq!(overlay.var_exact("A").as_deref(), Some("one"));
    assert_eq!(overlay.var_exact("B"), None);
    assert!(overlay.wrote("A") && overlay.wrote("C"));
    assert!(!overlay.wrote("B"), "a removal is not a binding write");
    assert_eq!(
        overlay.pairs(),
        vec![
            ("A".to_string(), "one".to_string()),
            ("C".to_string(), "3".to_string()),
        ]
    );
}

#[test]
fn re_recording_the_same_name_keeps_one_write() {
    let mut overlay = SessionEnvOverlay::over_block(HashMap::new());
    overlay.record("X", Some("1"));
    overlay.record("X", Some("2"));
    overlay.record("X", Some("2"));
    assert_eq!(overlay.pairs(), vec![("X".to_string(), "2".to_string())]);
    overlay.record("X", None);
    assert!(overlay.pairs().is_empty());
}

#[test]
fn grafted_entries_are_inherited_not_written() {
    const SPILLED: &str = "__RUBASH_ISSUE4205_SPILLED";
    let mut overlay = SessionEnvOverlay::over_block(HashMap::new());
    overlay.record(SPILLED, None);
    overlay.graft_inherited(SPILLED, "payload");
    assert_eq!(overlay.var(SPILLED).as_deref(), Some("payload"));
    assert!(
        !overlay.wrote(SPILLED),
        "spilled transport is birth residue, never a session write"
    );
}

#[cfg(not(windows))]
#[test]
fn case_variants_are_distinct_names_off_windows() {
    let mut overlay = SessionEnvOverlay::over_block(block(&[("Path", "birth")]));
    overlay.record("PATH", Some("session"));
    assert_eq!(overlay.var("Path").as_deref(), Some("birth"));
    assert_eq!(overlay.var("PATH").as_deref(), Some("session"));
}

/// Windows names are case-insensitive, and SetEnvironmentVariableW
/// keeps an existing entry's spelling: a `PATH` write over an
/// inherited `Path` updates `Path`.
#[cfg(windows)]
#[test]
fn windows_writes_keep_the_inherited_spelling() {
    let mut overlay = SessionEnvOverlay::over_block(block(&[("Path", "birth")]));
    overlay.record("PATH", Some("session"));
    assert_eq!(overlay.var("Path").as_deref(), Some("session"));
    assert_eq!(overlay.var("PATH").as_deref(), Some("session"));
    assert_eq!(overlay.var_exact("Path").as_deref(), Some("session"));
    assert_eq!(
        overlay.var_exact("PATH"),
        None,
        "the effective entry is still spelled Path"
    );
    assert_eq!(
        overlay.pairs(),
        vec![("Path".to_string(), "session".to_string())]
    );
    overlay.record("path", None);
    assert_eq!(overlay.var("PATH"), None);
    assert!(overlay.pairs().is_empty());
}

#[test]
fn writes_never_reach_the_process_environment() {
    const PROBE: &str = "__RUBASH_ISSUE4205_OVERLAY_PROBE";
    let env: SessionEnv = Rc::new(RefCell::new(SessionEnvOverlay::over_process()));
    {
        let _guard = push_session_env(&env);
        record_active_session_env_write(PROBE, Some("session"));
        assert_eq!(active_session_env_var(PROBE).as_deref(), Some("session"));
        assert!(active_session_env_pairs()
            .iter()
            .any(|(name, value)| name == PROBE && value == "session"));
    }
    assert!(
        std::env::var_os(PROBE).is_none(),
        "the overlay write must never touch the process block"
    );
    assert_eq!(env.borrow().var(PROBE).as_deref(), Some("session"));
}

#[test]
fn innermost_push_wins_and_the_last_outer_span_stays_ambient() {
    const NAME: &str = "__RUBASH_ISSUE4205_STACK_PROBE";
    let outer: SessionEnv = Rc::new(RefCell::new(SessionEnvOverlay::over_block(block(&[(
        NAME, "outer",
    )]))));
    let inner: SessionEnv = Rc::new(RefCell::new(SessionEnvOverlay::over_block(block(&[(
        NAME, "inner",
    )]))));
    {
        let _outer = push_session_env(&outer);
        assert_eq!(active_session_env_var(NAME).as_deref(), Some("outer"));
        {
            let _inner = push_session_env(&inner);
            assert_eq!(active_session_env_var(NAME).as_deref(), Some("inner"));
            // Re-pushing the top handle is a no-op span.
            let _again = push_session_env(&inner);
            record_active_session_env_write(NAME, Some("written"));
        }
        assert_eq!(active_session_env_var(NAME).as_deref(), Some("outer"));
        assert_eq!(inner.borrow().var(NAME).as_deref(), Some("written"));
    }
    // Between runs the last outermost lineage stays the thread's view.
    assert_eq!(active_session_env_var(NAME).as_deref(), Some("outer"));
    drop(outer);
    // A dropped lineage leaves the live block (which never has it).
    assert_eq!(active_session_env_var(NAME), None);
}

/// Two sessions on two threads write the same carrier: each observes
/// only its own value, and the process block observes neither (the
/// #4205 race shape).
#[test]
fn sessions_on_two_threads_never_observe_each_other() {
    const NAME: &str = "__RUBASH_ISSUE4205_THREAD_PROBE";
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let handles: Vec<_> = ["first", "second"]
        .into_iter()
        .map(|value| {
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let env: SessionEnv = Rc::new(RefCell::new(SessionEnvOverlay::over_process()));
                let _guard = push_session_env(&env);
                record_active_session_env_write(NAME, Some(value));
                barrier.wait();
                let seen = active_session_env_var(NAME);
                barrier.wait();
                seen
            })
        })
        .collect();
    let seen: Vec<Option<String>> = handles
        .into_iter()
        .map(|handle| handle.join().expect("thread"))
        .collect();
    assert_eq!(
        seen,
        vec![Some("first".to_string()), Some("second".to_string())]
    );
    assert!(std::env::var_os(NAME).is_none());
}

/// Non-UTF-8 process environment values are invisible to `var()` (which
/// follows `std::env::var`), so `contains()` and
/// `active_session_env_contains()` must also treat them as absent rather
/// than triggering a deletion tombstone in `unset_session_env`.
#[cfg(unix)]
#[test]
fn non_utf8_process_env_is_treated_as_absent_by_contains() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    const NAME: &str = "__RUBASH_PR5006_NON_UTF8_CONTAINS_PROBE";
    struct EnvGuard(&'static str);
    impl Drop for EnvGuard {
        fn drop(&mut self) {
            std::env::remove_var(self.0);
        }
    }
    let _cleanup = EnvGuard(NAME);
    std::env::set_var(NAME, OsStr::from_bytes(&[0xff, 0xfe]));

    // Outside an active session overlay.
    assert!(!active_session_env_contains(NAME));
    assert_eq!(active_session_env_var(NAME), None);

    // Inside an active SessionEnvOverlay::over_process().
    let env: SessionEnv = Rc::new(RefCell::new(SessionEnvOverlay::over_process()));
    let _guard = push_session_env(&env);
    assert!(!env.borrow().contains(NAME));
    assert!(!active_session_env_contains(NAME));
    assert_eq!(active_session_env_var(NAME), None);

    // Valid UTF-8 process value is still detected.
    std::env::set_var(NAME, "ok");
    assert!(env.borrow().contains(NAME));
    assert!(active_session_env_contains(NAME));
    assert_eq!(active_session_env_var(NAME), Some("ok".to_string()));
}
