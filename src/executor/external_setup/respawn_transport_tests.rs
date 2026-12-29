use super::Executor;

fn entry(key: &str, value_len: usize) -> (String, String) {
    (key.to_string(), "v".repeat(value_len))
}

#[test]
fn small_entries_stay_inline() {
    let executor = Executor::new();
    let entries = vec![entry("A", 10), entry("B", 100)];
    let (kept, file) = executor.spill_respawn_env_entries(entries.clone(), 100);
    assert_eq!(kept, entries);
    assert!(file.is_none());
}

#[test]
fn oversized_entry_rides_the_state_file() {
    let executor = Executor::new();
    let entries = vec![entry("SMALL", 10), entry("HUGE", 200_000)];
    let (kept, file) = executor.spill_respawn_env_entries(entries, 100);
    let path = file.expect("a state file must be written");
    assert_eq!(kept.len(), 2, "small entry + pointer: {kept:?}");
    assert_eq!(kept[0].0, "SMALL");
    assert_eq!(
        kept[1].0,
        crate::invocation::RESPAWN_STATE_FILE_ENV_KEY,
        "the pointer is appended last"
    );
    let bytes = std::fs::read(&path).expect("state file readable");
    let _ = std::fs::remove_file(&path);
    let decoded =
        crate::invocation::decode_respawn_state_entries(&bytes).expect("state file decodes");
    assert_eq!(decoded, vec![entry("HUGE", 200_000)]);
}

#[test]
fn transport_files_are_owner_only() {
    // rubash#4442: respawn transport files must be readable by
    // the respawned child even under a session umask that strips
    // the read bits (the modernish harness runs `umask 777`, and
    // background jobs silently ran an empty `-c`). The writer
    // pins owner-only permissions explicitly instead of relying
    // on the umask-masked creation mode.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let executor = Executor::new();
        let entries = vec![entry("HUGE", 200_000)];
        let (_kept, file) = executor.spill_respawn_env_entries(entries, 100);
        let path = file.expect("a state file must be written");
        let mode = std::fs::metadata(&path)
            .expect("state file metadata")
            .permissions()
            .mode()
            & 0o777;
        let _ = std::fs::remove_file(&path);
        assert_eq!(mode, 0o600, "state transport file is owner-only");
    }
}

#[test]
fn aggregate_budget_spills_largest_first() {
    let executor = Executor::new();
    // 300 entries of ~7 KiB each: none crosses the per-entry
    // limit, but together they cross the aggregate budget.
    let entries: Vec<(String, String)> = (0..300)
        .map(|i| (format!("K{i:03}"), "v".repeat(7000)))
        .collect();
    let (kept, file) = executor.spill_respawn_env_entries(entries, 0);
    let path = file.expect("a state file must be written");
    let inline: usize = kept.iter().map(|(k, v)| k.len() + v.len() + 2).sum();
    assert!(
        inline <= (1 << 20),
        "inline env stays within the aggregate budget: {inline}"
    );
    let bytes = std::fs::read(&path).expect("state file readable");
    let _ = std::fs::remove_file(&path);
    let decoded =
        crate::invocation::decode_respawn_state_entries(&bytes).expect("state file decodes");
    assert_eq!(kept.len() - 1 + decoded.len(), 300, "no entry is lost");
}

// rubash#4127: on Windows the std Command environment block keys
// entries case-insensitively, so a later case-variant of an
// earlier key must ride the state file instead of collapsing
// into the earlier spelling's block entry.
#[cfg(windows)]
#[test]
fn case_colliding_entries_ride_the_state_file_on_windows() {
    let executor = Executor::new();
    let entries = vec![
        ("V".to_string(), "upper".to_string()),
        ("v".to_string(), "lower".to_string()),
        ("FOO".to_string(), "1".to_string()),
    ];
    let (kept, file) = executor.spill_respawn_env_entries(entries, 0);
    let path = file.expect("a state file must be written");
    assert_eq!(kept.len(), 3, "first spelling + FOO + pointer: {kept:?}");
    assert_eq!(kept[0], ("V".to_string(), "upper".to_string()));
    assert_eq!(kept[1].0, "FOO");
    assert_eq!(
        kept[2].0,
        crate::invocation::RESPAWN_STATE_FILE_ENV_KEY,
        "the pointer is appended last"
    );
    let bytes = std::fs::read(&path).expect("state file readable");
    let _ = std::fs::remove_file(&path);
    let decoded =
        crate::invocation::decode_respawn_state_entries(&bytes).expect("state file decodes");
    assert_eq!(decoded, vec![("v".to_string(), "lower".to_string())]);
}

// rubash#4127: exact duplicates are NOT collisions — the block's
// last-writer collapse already matches shell semantics for them,
// so they stay inline and no state file is minted.
#[cfg(windows)]
#[test]
fn exact_duplicates_stay_inline_on_windows() {
    let executor = Executor::new();
    let entries = vec![entry("A", 10), entry("A", 20)];
    let (kept, file) = executor.spill_respawn_env_entries(entries.clone(), 0);
    assert_eq!(kept, entries);
    assert!(file.is_none());
}

#[test]
fn stale_pointer_is_dropped_not_carried() {
    let executor = Executor::new();
    let entries = vec![
        (
            crate::invocation::RESPAWN_STATE_FILE_ENV_KEY.to_string(),
            "/planted/path".to_string(),
        ),
        entry("A", 10),
    ];
    let (kept, file) = executor.spill_respawn_env_entries(entries, 0);
    assert!(file.is_none());
    assert_eq!(kept, vec![entry("A", 10)]);
}
