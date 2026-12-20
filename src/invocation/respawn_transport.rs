//! Out-of-band command-file and state-entry transport for respawned shells.

/// niubash#362: out-of-band transport for an over-long `-c`
/// command string.
///
/// A respawned async `&` child is re-exec'd with the WHOLE serialized script
/// (every function definition carried by the parent + the command) as its
/// `-c` argument. On Windows that string becomes part of `CreateProcessW`'s
/// lpCommandLine, which is capped at 32767 UTF-16 units, so a function-heavy
/// shell (`echo hello &` after oh-my-niu sourced a few hundred functions)
/// aborts the spawn with ERROR_FILENAME_EXCED_RANGE, surfaced as
/// "File name too long". Unix has the analogous per-argument execve cap
/// MAX_ARG_STRLEN (128 KiB). `compound_exec` (the spawn side) therefore
/// writes such a script to a temp file and names it in the child
/// environment as `__RUBASH_CMD_FILE`.
///
/// This runs at process entry, BEFORE argument parsing and before the
/// executor imports the process environment, so it splices the file's
/// contents back in as the operand following the first `-c` token — exactly
/// as if the parent had passed `-c <script>` on the command line — and
/// removes both the environment key and the temp file. Every downstream
/// semantic (`BASH_EXECUTION_STRING`, command-string mode, diagnostics,
/// `__RUBASH_IS_C`) therefore stays byte-identical to the argv path. A
/// no-op when the key is absent.
pub fn materialize_command_file(args: &mut Vec<String>) {
    let Some(path) = std::env::var_os("__RUBASH_CMD_FILE") else {
        return;
    };
    // Consume the key unconditionally so it can never leak to a grandchild
    // or into the shell's variable table, even if the read below fails.
    // rubash#4205: a startup consumer (main.rs, before any Session) —
    // the one sanctioned process-environment scrub.
    crate::executor::session_env::scrub_process_env_at_startup("__RUBASH_CMD_FILE");
    let Ok(contents) = std::fs::read_to_string(&path) else {
        return;
    };
    // rubash#2588: a failed delete used to be silently ignored,
    // leaking the temp file (which carries the full command string).
    // Retry once, then report — the file content is already consumed,
    // so a loud leftover beats a silent one.
    if std::fs::remove_file(&path).is_err() && std::fs::remove_file(&path).is_err() {
        eprintln!(
            "rubash: warning: could not remove command temp file {}",
            path.to_string_lossy()
        );
    }
    if let Some(index) = args.iter().position(|arg| arg == "-c") {
        if index + 1 < args.len() {
            args[index + 1] = contents;
        } else {
            args.push(contents);
        }
    }
}

/// rubash#2356: environment key naming the out-of-band respawn STATE
/// file — the sibling transport of `__RUBASH_CMD_FILE` above, for
/// environment entries instead of the `-c` script.
///
/// A realized (respawned) child receives the parent's shell state
/// through its process environment: the fork-context stamp
/// (`__RUBASH_FORK_*`, rubash#2058), the positional-parameter window
/// (rubash#2032), the attribute name lists, exported values. Those
/// payloads scale with the parent's state — the per-function
/// source-span stamp grows ~34 bytes per function definition — but
/// execve caps EVERY single argv/env string at MAX_ARG_STRLEN
/// (128 KiB on Linux; CreateProcessW caps the whole command line and
/// environment block at 32767 units on Windows). A shell carrying
/// ~6000 function definitions stamped a 205 KB
/// `__RUBASH_FORK_FN_SPANS` entry and the background spawn died with
/// E2BIG ("Argument list too long") before the child ran anything,
/// even though the `-c` script itself already rode the temp-file
/// transport. GNU has no such cap because its forked child inherits
/// the variable table in memory (execute_cmd.c execute_in_subshell).
///
/// The spawn side therefore moves oversized entries (and, past an
/// aggregate budget, the largest remaining ones) into a temp file in
/// the same length-prefixed framing [`encode_respawn_state_entries`]
/// produces, and the child environment carries only this pointer.
/// `Executor::new` splices the entries back into the child's variable
/// table at import — before provenance validation and before any
/// transport consumer reads the table — and removes both the key and
/// the file, exactly the `__RUBASH_CMD_FILE` contract. The key is
/// never in the spawn-inherited whitelist, so it cannot ride onward
/// to a grandchild.
pub const RESPAWN_STATE_FILE_ENV_KEY: &str = "__RUBASH_STATE_FILE";

/// Length-prefixed framing for the respawn state file: a u32le entry
/// count, then per entry a u32le key length, a u32le value length,
/// the key bytes and the value bytes. Env values are arbitrary text
/// (newlines, `=`, leading digits), so no separator-based format can
/// round-trip them; explicit lengths can.
pub fn encode_respawn_state_entries(entries: &[(String, String)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for (key, value) in entries {
        out.extend_from_slice(&(key.len() as u32).to_le_bytes());
        out.extend_from_slice(&(value.len() as u32).to_le_bytes());
        out.extend_from_slice(key.as_bytes());
        out.extend_from_slice(value.as_bytes());
    }
    out
}

/// Decode a respawn state file. All-or-nothing: any truncation,
/// inconsistent length or non-UTF-8 payload yields `None` and the
/// caller applies nothing — a half-restored state table is worse
/// than the (spawn-side impossible) absence of the entries.
pub fn decode_respawn_state_entries(bytes: &[u8]) -> Option<Vec<(String, String)>> {
    fn take_u32(bytes: &[u8], pos: &mut usize) -> Option<usize> {
        let end = pos.checked_add(4)?;
        let value = u32::from_le_bytes(bytes.get(*pos..end)?.try_into().ok()?) as usize;
        *pos = end;
        Some(value)
    }
    let mut pos = 0usize;
    let count = take_u32(bytes, &mut pos)?;
    let mut entries = Vec::with_capacity(count.min(1 << 20));
    for _ in 0..count {
        let key_len = take_u32(bytes, &mut pos)?;
        let value_len = take_u32(bytes, &mut pos)?;
        let key_end = pos.checked_add(key_len)?;
        let key = std::str::from_utf8(bytes.get(pos..key_end)?)
            .ok()?
            .to_string();
        let value_end = key_end.checked_add(value_len)?;
        let value = std::str::from_utf8(bytes.get(key_end..value_end)?)
            .ok()?
            .to_string();
        pos = value_end;
        entries.push((key, value));
    }
    if pos != bytes.len() {
        return None;
    }
    Some(entries)
}

#[cfg(test)]
mod command_file_tests {
    use super::*;
    use std::sync::Mutex;

    // These tests mutate the process environment, so they serialize among
    // themselves (the key is only ever read by materialize_command_file, so
    // no other test can observe it).
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn scratch(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("rubash-cmdfile-{}-{tag}.sh", std::process::id()))
    }

    #[test]
    fn materialize_command_file_splices_operand_and_consumes_keys() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let path = scratch("splice");
        std::fs::write(&path, "echo from-file\n").unwrap();
        std::env::set_var("__RUBASH_CMD_FILE", path.to_string_lossy().as_ref());

        let mut args = vec!["niu".to_string(), "-c".to_string(), String::new()];
        materialize_command_file(&mut args);

        assert_eq!(args, vec!["niu", "-c", "echo from-file\n"]);
        assert!(std::env::var_os("__RUBASH_CMD_FILE").is_none());
        assert!(
            !path.exists(),
            "the temp file must be removed after the read"
        );
    }

    #[test]
    fn materialize_command_file_is_noop_without_the_key() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        std::env::remove_var("__RUBASH_CMD_FILE");
        let mut args = vec!["niu".to_string(), "-c".to_string(), "echo hi".to_string()];
        materialize_command_file(&mut args);
        assert_eq!(args, vec!["niu", "-c", "echo hi"]);
    }

    #[test]
    fn materialize_command_file_consumes_key_when_file_is_missing() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        // A stale key must never survive, and the argv operand stays as-is.
        std::env::set_var("__RUBASH_CMD_FILE", "/nonexistent/rubash-cmd-file");
        let mut args = vec!["niu".to_string(), "-c".to_string(), "echo hi".to_string()];
        materialize_command_file(&mut args);
        assert_eq!(args, vec!["niu", "-c", "echo hi"]);
        assert!(std::env::var_os("__RUBASH_CMD_FILE").is_none());
    }

    #[test]
    fn respawn_state_entries_round_trip_arbitrary_values() {
        // Values carry every separator a naive format would split on:
        // newlines, '=', NUL-adjacent control bytes short of NUL,
        // leading digits, and a payload far past MAX_ARG_STRLEN.
        let entries = vec![
            ("PLAIN".to_string(), "value".to_string()),
            ("WITH_EQUALS".to_string(), "a=b=c".to_string()),
            ("WITH_NEWLINES".to_string(), "one\ntwo\n".to_string()),
            ("EMPTY".to_string(), String::new()),
            ("9LEADING".to_string(), "12345".to_string()),
            ("HUGE".to_string(), "x".repeat(300_000)),
        ];
        let bytes = encode_respawn_state_entries(&entries);
        assert_eq!(decode_respawn_state_entries(&bytes), Some(entries));
    }

    #[test]
    fn respawn_state_entries_decode_is_all_or_nothing() {
        let entries = vec![("K".to_string(), "V".to_string())];
        let bytes = encode_respawn_state_entries(&entries);
        // Truncations at every structural boundary are rejected.
        for cut in [0, 3, 5, 9, bytes.len() - 1] {
            assert_eq!(
                decode_respawn_state_entries(&bytes[..cut]),
                None,
                "cut {cut}"
            );
        }
        // Trailing garbage is rejected.
        let mut padded = bytes.clone();
        padded.push(0);
        assert_eq!(decode_respawn_state_entries(&padded), None);
        // A corrupt length prefix is rejected.
        let mut corrupt = bytes.clone();
        corrupt[4] = 0xFF;
        assert_eq!(decode_respawn_state_entries(&corrupt), None);
        // The empty entry list is a valid file.
        assert_eq!(
            decode_respawn_state_entries(&encode_respawn_state_entries(&[])),
            Some(Vec::new())
        );
    }
}
