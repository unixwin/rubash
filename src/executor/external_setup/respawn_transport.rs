use crate::executor::*;

impl Executor {
    pub(in crate::executor) fn empty_process_substitution_temp(
        &self,
    ) -> Result<PathBuf, ExecuteError> {
        let path = self.process_substitution_temp_path()?;
        File::create(&path)?;
        // rubash#3875: the carrier is the shell's own scratch (the
        // stand-in for GNU's /dev/fd pipe, which has no mode bits):
        // a restrictive umask must not strip the permissions the
        // shell's own later opens of the carrier need, or every
        // process substitution dies under e.g. `umask 777` even
        // though no user redirect target is involved.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(path)
    }

    pub(in crate::executor) fn process_substitution_temp_path(
        &self,
    ) -> Result<PathBuf, ExecuteError> {
        self.shell_temp_path("rubash-process-subst", ".tmp")
    }

    /// Unique path in the shell's temp dir for the niubash#362 out-of-band
    /// `-c` transport: a serialized async-child script too large for the OS
    /// command line / a single argv entry. The child removes the file after
    /// reading it (rubash::invocation::materialize_command_file).
    pub(in crate::executor) fn respawn_command_temp_path(&self) -> Result<PathBuf, ExecuteError> {
        self.shell_temp_path("rubash-respawn-cmd", ".sh")
    }

    pub(in crate::executor) fn respawn_state_temp_path(&self) -> Result<PathBuf, ExecuteError> {
        self.shell_temp_path("rubash-respawn-state", ".bin")
    }

    /// rubash#2356: move oversized respawn-environment entries out of
    /// the execve-bound environment into the state-file transport
    /// (`crate::invocation::RESPAWN_STATE_FILE_ENV_KEY`). Applied by
    /// every fork-shaped respawn builder (background `&`, coproc,
    /// both process-substitution forms) to its fully composed entry
    /// list, so NO state payload — function spans, positional
    /// windows, attribute lists, exported values — rides a single
    /// argv/env string past the OS per-string cap, and the aggregate
    /// stays inside a conservative share of ARG_MAX. Two spill rules
    /// by size class, plus — on Windows only — a third rule by
    /// case-collision class (rubash#4127, see the body); never a rule
    /// by key identity:
    ///
    /// * an entry whose `key=value` rendering exceeds
    ///   [`RESPAWN_ENV_ENTRY_LIMIT`] bytes spills (MAX_ARG_STRLEN is
    ///   128 KiB on Linux and CreateProcessW caps the whole
    ///   environment block at 32767 units on Windows, so 8 KiB keeps
    ///   every inline entry far from either cap);
    /// * while the remaining inline total (plus `argv_bytes`)
    ///   exceeds [`RESPAWN_ENV_TOTAL_LIMIT`], the largest remaining
    ///   entry spills — many medium entries must not reassemble the
    ///   same wall in aggregate.
    ///
    /// Returns the entries to spawn with (the state-file pointer
    /// appended last, so it wins over any ambient copy) and the temp
    /// file path when a file was written. The child removes the file
    /// after reading it (Executor::new import); on spawn failure the
    /// CALLER removes it, exactly the `__RUBASH_CMD_FILE` contract.
    /// If the temp file cannot be written the entries go inline
    /// unchanged — the pre-transport behavior — rather than failing a
    /// spawn that might still fit.
    ///
    /// Ordering: spilled entries are spliced into the child's table
    /// after the inline ones at import, in their original relative
    /// order. Duplicate-key adjudication therefore still resolves to
    /// the last writer for every pattern the builders produce: a
    /// key's instances are either all inline (stamps and overrides
    /// are small) or the oversized tail instance rides the file. The
    /// Windows case-collision rule splits a fold group instead (first
    /// spelling inline, later variants in the file); because the
    /// variants keep their relative order in the splice and each
    /// spelling's own last instance still lands after its earlier
    /// ones, last-writer-per-spelling is preserved there too.
    pub(in crate::executor) fn spill_respawn_env_entries(
        &self,
        entries: Vec<(String, String)>,
        argv_bytes: usize,
    ) -> (Vec<(String, String)>, Option<PathBuf>) {
        const RESPAWN_ENV_ENTRY_LIMIT: usize = 8192;
        const RESPAWN_ENV_TOTAL_LIMIT: usize = 1 << 20;
        fn entry_size(entry: &(String, String)) -> usize {
            // key + '=' + value + NUL, as execve accounts it.
            entry.0.len() + entry.1.len() + 2
        }
        // A stale pointer never rides: the only legitimate value is
        // the one this call is about to mint.
        let entries: Vec<(String, String)> = entries
            .into_iter()
            .filter(|entry| entry.0 != crate::invocation::RESPAWN_STATE_FILE_ENV_KEY)
            .collect();
        let mut spilled_indexes: Vec<usize> = entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry_size(entry) > RESPAWN_ENV_ENTRY_LIMIT)
            .map(|(index, _)| index)
            .collect();
        // rubash#4127 (Windows only): a third spill rule, by key class
        // rather than size. The std Command environment block is keyed
        // case-insensitively, so two entries whose keys differ only by
        // case (`V` / `v`) collapse into one block entry — the first
        // spelling survives carrying the LAST value, and both
        // variables are silently corrupted in the child. Shell
        // variable names are case-sensitive, so such pairs are
        // legitimate. Route every entry whose key case-folds to an
        // earlier entry's key — without being that key — through the
        // state file: the import splice restores it verbatim after
        // the inline entries, in original relative order, so each
        // spelling reaches the child with its own last value. The
        // first occurrence of each fold group stays inline (alone in
        // the block it carries exactly its own entry until a later
        // exact duplicate overrides it, as today), and exact
        // duplicates never spill under this rule: the block's
        // last-writer collapse and the import's agree on those. With
        // no collision nothing spills and the common path is unchanged.
        #[cfg(windows)]
        {
            let mut seen: Vec<(&str, String)> = Vec::new();
            for (index, entry) in entries.iter().enumerate() {
                let folded = entry.0.to_uppercase();
                let collides = seen
                    .iter()
                    .any(|(raw, seen_folded)| *seen_folded == folded && *raw != entry.0);
                if collides && !spilled_indexes.contains(&index) {
                    spilled_indexes.push(index);
                }
                seen.push((entry.0.as_str(), folded));
            }
        }
        let spilled_bytes: usize = spilled_indexes
            .iter()
            .map(|&index| entry_size(&entries[index]))
            .sum();
        let mut inline_total =
            argv_bytes + entries.iter().map(entry_size).sum::<usize>() - spilled_bytes;
        while inline_total > RESPAWN_ENV_TOTAL_LIMIT {
            let Some((index, _)) = entries
                .iter()
                .enumerate()
                .filter(|(index, _)| !spilled_indexes.contains(index))
                .max_by_key(|(_, entry)| entry_size(entry))
            else {
                break;
            };
            inline_total -= entry_size(&entries[index]);
            spilled_indexes.push(index);
        }
        if spilled_indexes.is_empty() {
            return (entries, None);
        }
        spilled_indexes.sort_unstable();
        let spilled: Vec<(String, String)> = spilled_indexes
            .iter()
            .map(|&index| entries[index].clone())
            .collect();
        let file = self.respawn_state_temp_path().ok().and_then(|path| {
            Self::write_respawn_transport_file(
                &path,
                &crate::invocation::encode_respawn_state_entries(&spilled),
            )
            .ok()
            .map(|()| path)
        });
        let Some(path) = file else {
            return (entries, None);
        };
        let mut kept: Vec<(String, String)> = entries
            .into_iter()
            .enumerate()
            .filter(|(index, _)| !spilled_indexes.contains(index))
            .map(|(_, entry)| entry)
            .collect();
        kept.push((
            crate::invocation::RESPAWN_STATE_FILE_ENV_KEY.to_string(),
            path.to_string_lossy().into_owned(),
        ));
        (kept, Some(path))
    }

    /// rubash#4442: write a respawn transport file (the `-c` command
    /// script, the spilled state entries) with owner-only permissions
    /// pinned at creation. A plain `fs::write` inherits 0666 & ~umask,
    /// and a session running under a restrictive umask (the modernish
    /// test harness runs `umask 777`) produced mode-000 files: the
    /// respawned child could not read its own command file,
    /// materialized an empty `-c` operand and exited 0 without ever
    /// running the payload — background jobs silently did nothing.
    /// These files carry the full command string and shell state, so
    /// 0600 is the right mode on privacy grounds as well.
    pub(in crate::executor) fn write_respawn_transport_file(
        path: &std::path::Path,
        bytes: &[u8],
    ) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                // CWE-377: request owner-only at creation so the
                // file never exists, even briefly, with the ambient
                // 0666 & ~umask mode a bare create would give it.
                .mode(0o600)
                .open(path)?;
            // The creation mode is still masked by the session
            // umask (umask 777 yields 000), and `.mode` does not
            // apply to a pre-existing file, so pin the bits to
            // exactly 0600 with an explicit chmod on the open file
            // as well: creation mode keeps the window closed, the
            // chmod guarantees the final bits.
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
            file.write_all(bytes)
        }
        #[cfg(not(unix))]
        {
            fs::write(path, bytes)
        }
    }

    /// Resolve `$TMPDIR` (or the platform default) into a unique,
    /// Windows-form path in an existing directory. Shared by the process
    /// substitution materialization and the niubash#362 respawn transport so
    /// the TMPDIR resolution and existence handling live in one place.
    ///
    /// Writability probe (not just existence): a present-but-unwritable
    /// directory (Android's /tmp) must fall through to the next candidate.
    /// Probe files carry pid + counter so parallel spawns never share one.
    fn dir_usable_for_scratch(dir: &std::path::Path) -> bool {
        use std::sync::atomic::{AtomicU64, Ordering};
        static PROBE_SEQ: AtomicU64 = AtomicU64::new(0);
        if std::fs::create_dir_all(dir).is_err() {
            return false;
        }
        let probe = dir.join(format!(
            ".rubash-write-probe-{}-{}",
            std::process::id(),
            PROBE_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let usable = std::fs::write(&probe, b"").is_ok();
        let _ = std::fs::remove_file(&probe);
        usable
    }
    pub(super) fn shell_temp_path(
        &self,
        prefix: &str,
        suffix: &str,
    ) -> Result<PathBuf, ExecuteError> {
        let dir_value = self
            .shell_state
            .env_vars
            .get("TMPDIR")
            .cloned()
            .unwrap_or_else(safe_temp_dir_string);
        let mut dir = shell_path_to_windows(&dir_value, &self.shell_state.env_vars);
        if !Self::dir_usable_for_scratch(&dir) {
            // The configured/platform directory may exist but be
            // unwritable (Android ships an unwritable /tmp) or
            // uncreatable: fall back to the process temp dir instead of
            // failing the transport (whose only fallback is an inline
            // -c string that dies E2BIG past MAX_ARG_STRLEN —
            // background_command_with_large_function_table_runs).
            // std::env::temp_dir honors TMPDIR/TEMP/TMP first, so an
            // explicitly configured value still wins. As a last resort
            // use the shell cwd (uniquely named file, removed after the
            // child reads it) — an airtight test env may leave no temp
            // variable set at all.
            let fallback = std::env::temp_dir();
            if Self::dir_usable_for_scratch(&fallback) {
                dir = fallback;
            } else {
                // G-02: "the shell cwd" (the pre-G-02 code's last-resort
                // process cwd) is the session cwd field.
                dir = self.shell_state.cwd.clone();
            }
        }
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default();
        dir.push(format!("{prefix}-{}-{nanos}{suffix}", std::process::id()));
        Ok(dir)
    }

}

#[cfg(test)]
mod respawn_state_spill_tests {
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
}
