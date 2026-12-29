//! How shell variables reach a respawned fork-shaped child.
//!
//! One environment entry per variable costs a `Command` map insert, an
//! execve string and a whole-environment import for each. A variable that
//! the program environment does not already hold travels in one block
//! instead; the child puts the block straight into its variable table, so
//! it ends up with the same variables and attributes.

use super::*;
use crate::executor::compound_exec::rubash_spawn_inherited_state;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

/// Transport keys of the block chunks: this prefix plus the chunk number. A
/// `__RUBASH_FORK_*` key, so a shell that is not a validated respawn strips
/// it, and the child consumes it at birth.
const FORK_VARS_TRANSPORT_PREFIX: &str = "__RUBASH_FORK_VARS_";

/// A chunk stays below the per-string limit of execve (128 KiB), so the
/// block still crosses inline if the state file cannot be written.
const CHUNK_BYTES: usize = 96 * 1024;

pub(in crate::executor) fn is_fork_variable_key(key: &str) -> bool {
    key.starts_with(FORK_VARS_TRANSPORT_PREFIX)
}

/// Names the child process itself (libc, the Rust runtime, rubash startup)
/// reads from its real environment.
fn read_from_process_environment(name: &str) -> bool {
    const NAMES: &[&str] = &[
        "BASH_ARGV0",
        "BASH_ENV",
        "COLUMNS",
        "COMPUTERNAME",
        "ComSpec",
        "ENV",
        "EUID",
        "GLIBC_TUNABLES",
        "HOME",
        "HOSTNAME",
        "LANG",
        "LINES",
        "LOCALAPPDATA",
        "MSYSTEM",
        "OLDPWD",
        "PATH",
        "PATHEXT",
        "PWD",
        "SHELL",
        "SystemRoot",
        "TEMP",
        "TERM",
        "TMP",
        "TMPDIR",
        "TZ",
        "UID",
        "USERPROFILE",
        "windir",
    ];
    const PREFIXES: &[&str] = &[
        "CARGO_", "LC_", "LD_", "MALLOC_", "NIU_", "RUBASH_", "RUST_",
    ];
    NAMES.iter().any(|known| name.eq_ignore_ascii_case(known))
        || PREFIXES.iter().any(|prefix| name.starts_with(prefix))
}

fn may_travel_in_block(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|first| first == b'_' || first.is_ascii_alphabetic())
        && bytes.all(|byte| byte == b'_' || byte.is_ascii_alphanumeric())
        && !name.starts_with("__RUBASH_")
        && !read_from_process_environment(name)
}

fn push_record(chunks: &mut Vec<String>, name: &str, value: &str) {
    let size = name.len() + value.len() + 16;
    if chunks
        .last()
        .is_none_or(|chunk| !chunk.is_empty() && chunk.len() + size > CHUNK_BYTES)
    {
        chunks.push(String::new());
    }
    if let Some(chunk) = chunks.last_mut() {
        let _ = write!(chunk, "{},{}:", name.len(), value.len());
        chunk.push_str(name);
        chunk.push_str(value);
    }
}

fn record(block: &str) -> Option<(&str, &str, &str)> {
    let (header, rest) = block.split_once(':')?;
    let (name_len, value_len) = header.split_once(',')?;
    let name_len = name_len.parse::<usize>().ok()?;
    let value_len = value_len.parse::<usize>().ok()?;
    let name = rest.get(..name_len)?;
    let rest = rest.get(name_len..)?;
    Some((name, rest.get(..value_len)?, rest.get(value_len..)?))
}

fn decode_records(mut block: &str, mut put: impl FnMut(&str, &str)) {
    while let Some((name, value, rest)) = record(block) {
        put(name, value);
        block = rest;
    }
}

/// Child side: take the block chunks out of the imported environment.
pub(in crate::executor) fn take_fork_variable_block(
    env: &mut HashMap<String, String>,
) -> Vec<(String, String)> {
    let keys: Vec<String> = env
        .keys()
        .filter(|key| is_fork_variable_key(key))
        .cloned()
        .collect();
    keys.into_iter()
        .filter_map(|key| env.remove_entry(&key))
        .collect()
}

/// Child side: bind the block's variables. The attribute lists were imported
/// with the rest of the environment.
pub(in crate::executor) fn install_fork_variable_block(
    chunks: &[(String, String)],
    env_vars: &mut crate::shell::var_table::VarTable,
) {
    for (_, chunk) in chunks {
        decode_records(chunk, |name, value| {
            env_vars.insert(name.to_string(), value.to_string());
        });
    }
}

impl Executor {
    /// The part of the variable table the trap reset for a child reads and
    /// rewrites: the trap table and the `set -o` options it consults.
    pub(in crate::executor) fn fork_trap_table(&self) -> crate::shell::var_table::VarTable {
        crate::shell::var_table::VarTable::from_values(
            self.shell_state
                .env_vars
                .iter()
                .filter(|(key, _)| {
                    key.starts_with("__RUBASH_TRAP") || key.starts_with("__RUBASH_SETOPT_")
                })
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        )
    }

    /// The variable table as the entries a fork-shaped respawn hands over:
    /// the attribute lists and the spawn-inherited state as before, then one
    /// entry each for the names the program environment holds, then the block.
    pub(in crate::executor) fn fork_variable_entries(&self) -> Vec<(String, String)> {
        let in_program_environment: HashSet<String> = self
            .session_env_pairs()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        let table = &self.shell_state.env_vars;
        let mut entries = Vec::new();
        let mut chunks = Vec::new();
        for (name, value) in table.values_map() {
            if crate::shell::var_table::ATTR_KEYS.contains(&name.as_str()) {
                continue;
            }
            if name.starts_with("__RUBASH_") {
                if rubash_spawn_inherited_state(name) {
                    entries.push((name.clone(), value.clone()));
                }
            } else if may_travel_in_block(name) && !in_program_environment.contains(name) {
                push_record(&mut chunks, name, value);
            } else {
                entries.push((name.clone(), value.clone()));
            }
        }
        for key in crate::shell::var_table::ATTR_KEYS {
            if rubash_spawn_inherited_state(key) {
                if let Some(rendered) = table.rendered_attr_list(key) {
                    entries.push((key.to_string(), rendered));
                }
            }
        }
        entries.extend(
            chunks
                .into_iter()
                .enumerate()
                .map(|(index, chunk)| (format!("{FORK_VARS_TRANSPORT_PREFIX}{index}"), chunk)),
        );
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::executor::markers::{DATA_DOLLAR, SUBSCRIPT_CARRIER};

    #[test]
    fn records_round_trip_across_chunks() {
        let long = "y".repeat(CHUNK_BYTES);
        let marked = format!("1,2:3\n{SUBSCRIPT_CARRIER}{DATA_DOLLAR}é");
        let input = [
            ("a", ""),
            ("b", marked.as_str()),
            ("c", long.as_str()),
            ("d", "z"),
        ];
        let mut chunks = Vec::new();
        for (name, value) in input {
            push_record(&mut chunks, name, value);
        }
        assert_eq!(chunks.len(), 3);
        let mut decoded = Vec::new();
        for chunk in &chunks {
            decode_records(chunk, |name, value| {
                decoded.push((name.to_string(), value.to_string()));
            });
        }
        let expected: Vec<(String, String)> = input
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        assert_eq!(decoded, expected);
    }

    #[test]
    fn only_plain_shell_names_travel_in_the_block() {
        assert!(may_travel_in_block("zz_1"));
        for name in ["v[0]", "1a", "", "TZ", "LC_ALL", "LD_PRELOAD", "__RUBASH_X"] {
            assert!(!may_travel_in_block(name), "{name}");
        }
    }
}
