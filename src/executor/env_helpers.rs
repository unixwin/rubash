use super::*;

#[path = "env_helpers_export.rs"]
mod export;

pub(in crate::executor) use export::*;

/// Ingest the process environment as (name, value) pairs, dropping the
/// entries Unicode cannot represent.
///
/// `std::env::vars()` panics when its iteration reaches an entry whose
/// name or value is not valid Unicode (an unpaired surrogate on Windows,
/// arbitrary non-UTF-8 bytes on Unix). A host process can hand an
/// embedded Session such an entry at any moment, so every
/// full-environment read in the engine goes through this filter rather
/// than `vars()` (rubash#2064; problem definition from dsh-bash-native
/// patch 0002). GNU carries environ as bytes; this engine's variable
/// table is String, so the honest equivalent of an undecodable entry is
/// absence — a lossy U+FFFD conversion would forge data and hand the
/// forgery to children. Decodable entries pass through exactly, in
/// environ order.
pub(crate) fn process_env_pairs() -> Vec<(String, String)> {
    std::env::vars_os()
        // vars_os already owns both buffers. Consume them without copying
        // while still rejecting the whole pair if either half is invalid.
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .collect()
}

/// rubash#2884 (PUA sweep F6): entry-encode imported environment
/// values before they become shell variables. GNU variables.c:368
/// initialize_shell_variables stores environ verbatim because GNU
/// has no transport domain; this engine does, and every OTHER value
/// entry channel (stdin lines, `read` input, comsub output,
/// assignment RHS) entry-encodes at its boundary — environment
/// import was the one gap, so bare registry chars in inherited user
/// values were read as live protocol downstream (a bare U+E314
/// eaten by the display decoder's guard arm; a U+E400+U+E314 pair
/// collapsing to one char on expansion; a raw ESC byte losing its
/// `$'...'` quoting in `declare -p`). The encoding is per channel,
/// matching the channel that consumes the entry:
/// * `__RUBASH_*` names are the shell's own cross-process
///   transport — the interpretation is deliberate, values pass
///   verbatim.
/// * `BASH_FUNC_*%%` entries are consumed by the function-source
///   channel (import_exported_functions_from_env tokenizes the
///   value as source text), so they take the SOURCE encoding
///   (escape_marker_zone_chars, the bytes_to_script_text parity);
///   raw carrier bytes in a body keep the lexer meaning they
///   would have in a script file.
/// * every other (user) value takes the DATA encoding
///   (entry_encode_value_text, the bytes_to_shell_text parity).
///   Per-name entry encoding for a single RAW host/env value (rubash#3207):
///   the channel rule `entry_encode_imported_env` applies to the whole
///   imported environment, factored out so the host API faces
///   (`SessionBuilder` env seeds, `VariablesView::set` / `set_array` /
///   `set_assoc`) encode each value at their own boundary instead of
///   landing it bare in storage (rubash#3105's contract, extended here).
///   `__RUBASH_*` names are the shell's own cross-process transport and
///   pass verbatim; `BASH_FUNC_*%%` names take the SOURCE encoding; every
///   other (user) value takes the DATA encoding.
pub(crate) fn entry_encode_imported_env_value(name: &str, value: &str) -> String {
    if name.starts_with("__RUBASH_") {
        value.to_string()
    } else if super::function_env::imported_function_name(name).is_some() {
        crate::executor::substitution_metadata::escape_marker_zone_chars(value)
    } else {
        crate::executor::substitution_metadata::entry_encode_value_text(value)
    }
}

pub(in crate::executor) fn entry_encode_imported_env(
    values: HashMap<String, String>,
) -> HashMap<String, String> {
    values
        .into_iter()
        .map(|(name, value)| {
            let value = entry_encode_imported_env_value(&name, &value);
            (name, value)
        })
        .collect()
}

/// rubash#3965 (captain graft of #4010): the validated-respawn variant of
/// [`entry_encode_imported_env`]. A validated internal respawn's environ
/// was minted by a rubash spawner out of its own variable table — the
/// spawn sites compose it from the process env overlaid with the
/// snapshot, so every user value already rides in STORED spelling
/// (raw-byte marker pairs intact), exactly like the spill-file entries
/// init.rs splices back verbatim below this same funnel (rubash#2356).
/// Running the DATA entry-encoding over those values a second time
/// escapes live marker pairs into literal text: the child would store
/// U+E000/U+E100 characters where GNU's fork carries the raw byte.
/// User values therefore pass verbatim here; the transport
/// (`__RUBASH_*`) and function-source channels keep their ordinary
/// treatment. Foreign births keep [`entry_encode_imported_env`] — the
/// rubash#2884 protection for unencoded environ data is unchanged.
pub(in crate::executor) fn entry_encode_imported_env_respawn(
    values: HashMap<String, String>,
) -> HashMap<String, String> {
    values
        .into_iter()
        .map(|(name, value)| {
            let value = if name.starts_with("__RUBASH_")
                || super::function_env::imported_function_name(&name).is_some()
            {
                entry_encode_imported_env_value(&name, &value)
            } else {
                value
            };
            (name, value)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::var_table::VarTable;

    fn table_with(names: &[&str]) -> VarTable {
        let mut table = VarTable::default();
        for name in names {
            table.insert((*name).to_string(), "v".to_string());
        }
        table
    }

    /// rubash#2723 + rubash#3534: GNU initialize_shell_variables marks
    /// EVERY valid imported name att_exported|att_imported
    /// (variables.c:506-517) — on the EMBEDDED path
    /// (process_startup=false) as much as on the standalone one.
    /// Lowercase-first, underscore-first, single-character and
    /// bash-managed names are export candidates exactly like uppercase
    /// ones; only rubash-internal transport names stay unmarked. The
    /// per-name initializers decide afterwards whether the mark
    /// survives (set_ppid removes it; uidset and the dynamic
    /// initializers keep it).
    #[test]
    fn initial_export_candidates_follow_gnu_import() {
        for process_startup in [false, true] {
            let mut table = table_with(&[
                "http_proxy",
                "my_var",
                "_myvar",
                "foo",
                "x",
                "PATH",
                "__RUBASH_SESSION_SCOPE",
                "SECONDS",
                "PWD",
            ]);
            mark_initial_exported_vars(&mut table, process_startup);
            for expected in [
                "http_proxy",
                "my_var",
                "_myvar",
                "foo",
                "x",
                "PATH",
                "SECONDS",
            ] {
                assert!(
                    table.is_marked(EXPORTED_VARS, expected),
                    "{expected} must be marked exported (process_startup={process_startup})"
                );
            }
            assert!(
                !table.is_marked(EXPORTED_VARS, "__RUBASH_SESSION_SCOPE"),
                "__RUBASH_SESSION_SCOPE must stay unmarked (process_startup={process_startup})"
            );
        }
    }

    /// rubash#2884: the import funnel encodes per channel — user
    /// values take the data encoding (bare registry chars E400-escaped,
    /// raw carrier bytes as raw-byte marker pairs), `__RUBASH_*`
    /// transport stays verbatim, and BASH_FUNC bodies take only the
    /// source encoding (marker-zone escape; carrier bytes keep their
    /// script-file lexer meaning).
    #[test]
    fn entry_encode_imported_env_follows_the_consuming_channel() {
        let encoded = entry_encode_imported_env(HashMap::from([
            ("PLAIN".to_string(), "hello world".to_string()),
            ("GUARD".to_string(), "\u{E314}".to_string()),
            ("PAIR".to_string(), "\u{E400}\u{E314}".to_string()),
            ("ESC".to_string(), "A\u{1B}B".to_string()),
            (
                "__RUBASH_TRANSPORT".to_string(),
                "\u{E314}\u{1B}".to_string(),
            ),
            (
                "BASH_FUNC_f%%".to_string(),
                "() { echo '\u{E314}\u{1B}'; }".to_string(),
            ),
        ]));
        assert_eq!(encoded["PLAIN"], "hello world");
        assert_eq!(encoded["GUARD"], "\u{E400}\u{E314}");
        assert_eq!(encoded["PAIR"], "\u{E400}\u{E400}\u{E400}\u{E314}");
        assert_eq!(encoded["ESC"], "A\u{E000}\u{E01C}B");
        assert_eq!(encoded["__RUBASH_TRANSPORT"], "\u{E314}\u{1B}");
        assert_eq!(
            encoded["BASH_FUNC_f%%"],
            "() { echo '\u{E400}\u{E314}\u{1B}'; }"
        );
    }

    /// rubash#3965 (captain graft of #4010): the validated-respawn
    /// variant must NOT re-encode user values — a live raw-byte marker
    /// pair in stored spelling crosses verbatim (the plain funnel
    /// escapes it into literal text; that is the foreign-birth
    /// behavior) — while the transport and function-source channels
    /// match the plain funnel exactly.
    #[test]
    fn entry_encode_imported_env_respawn_keeps_stored_spelling() {
        let pair = "\u{E000}\u{E100}".to_string(); // stored spelling of byte 0xFF
        let respawn = entry_encode_imported_env_respawn(HashMap::from([
            ("X".to_string(), pair.clone()),
            ("GUARD".to_string(), "\u{E314}".to_string()),
            (
                "__RUBASH_TRANSPORT".to_string(),
                "\u{E314}\u{1B}".to_string(),
            ),
            (
                "BASH_FUNC_f%%".to_string(),
                "() { echo '\u{E314}\u{1B}'; }".to_string(),
            ),
        ]));
        assert_eq!(respawn["X"], pair);
        assert_eq!(respawn["GUARD"], "\u{E314}");
        assert_eq!(respawn["__RUBASH_TRANSPORT"], "\u{E314}\u{1B}");
        assert_eq!(
            respawn["BASH_FUNC_f%%"],
            "() { echo '\u{E400}\u{E314}\u{1B}'; }"
        );
        // The plain (foreign-birth) funnel escapes the same pair.
        let foreign = entry_encode_imported_env(HashMap::from([("X".to_string(), pair)]));
        assert_eq!(foreign["X"], "\u{E400}\u{E000}\u{E400}\u{E100}");
    }
}
