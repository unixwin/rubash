use crate::executor::markers::{DATA_DOLLAR, DATA_DOLLAR_STR};
use crate::shell::var_table::VarTable;
use std::collections::HashMap;
use std::hash::BuildHasher;

const HASH_TABLE: &str = "__RUBASH_HASH_TABLE";

pub(crate) fn set_hashed_path(env_vars: &mut VarTable, name: &str, path: &str) {
    // Keys and stored pathnames are folded (raw-char) forms: the
    // table is a name-consumption boundary (rubash#3076).
    let name = crate::executor::substitution_metadata::fold_literal_char_escapes(name);
    let path = crate::executor::substitution_metadata::fold_literal_char_escapes(path);
    let mut table = hash_table(env_vars);
    table.insert(
        name.to_string(),
        (
            path.to_string(),
            0,
            next_hash_seq(&table),
            // `hash -p`-equivalent insert: BASH_CMDS[key]=value goes
            // through phash_insert(..., 0, 0) at variables.c:1739 —
            // check_dot is always 0 (rubash#3551).
            false,
        ),
    );
    store_hash_table(env_vars, &table);
    // BASH_CMDS[name]=value mirrors `hash -p value name`; keep the internal
    // lookup cache in sync so find_user_command(name) returns value.
    let cached_path = crate::executor::path::shell_path_to_windows(&path, env_vars);
    crate::executor::path::set_command_lookup_cache(&name, Some(cached_path), env_vars);
}

pub(crate) fn remove_hashed_path(env_vars: &mut VarTable, name: &str) {
    let name = crate::executor::substitution_metadata::fold_literal_char_escapes(name);
    let mut table = hash_table(env_vars);
    table.remove(name.as_str());
    store_hash_table(env_vars, &table);
    // unset 'BASH_CMDS[name]' mirrors `hash -d name`; drop the internal cache
    // entry so the next lookup re-scans PATH.
    crate::executor::path::remove_command_lookup_cache(&name, env_vars);
}

/// GNU hashcmd.c:123-191 phash_search: the lookup every consumer of the
/// table performs — `type`, `command -v`, `hash -t`, and command
/// resolution alike. The stored path is served through the CHKDOT/RELPATH
/// arm: `./NAME` (or `./<stored path>`) wins whenever that dotted form is
/// executable (rubash#3551), and a stored `.`-leading path that resolves
/// to `.` itself unexecutably counts as not found (rubash#1361).
fn find_raw_hash_entry<'a>(raw: &'a str, name: &str) -> Option<(&'a str, bool)> {
    raw.rsplit(DATA_DOLLAR).find_map(|entry| {
        let (key, rest) = entry.split_once('=')?;
        if key != name {
            return None;
        }
        let (path, tail) = rest
            .split_once(crate::executor::markers::HASH_ENV_FIELD_SEP)
            .unwrap_or((rest, "0"));
        let (_, tail) = tail
            .split_once(crate::executor::markers::HASH_ENV_FIELD_SEP)
            .unwrap_or((tail, "0"));
        let (_, chkdot) = tail
            .split_once(crate::executor::markers::HASH_ENV_FIELD_SEP)
            .unwrap_or((tail, "0"));
        Some((path, chkdot == "1"))
    })
}

pub(crate) fn hashed_path<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    name: &str,
) -> Option<String> {
    let raw = env_vars.get(HASH_TABLE)?;
    if raw.is_empty() {
        return None;
    }
    let folded: std::borrow::Cow<'_, str> =
        if crate::executor::markers::contains_decodable_transport(name) {
            std::borrow::Cow::Owned(
                crate::executor::substitution_metadata::fold_literal_char_escapes(name),
            )
        } else {
            std::borrow::Cow::Borrowed(name)
        };
    let (path, chkdot) = find_raw_hash_entry(raw, folded.as_ref())?;
    phash_search_serve(folded.as_ref(), path, chkdot, env_vars)
}

pub(crate) fn hashed_entries<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Vec<(String, String)> {
    let mut entries: Vec<_> = hash_table(env_vars)
        .into_iter()
        .map(|(name, (path, _, _, _))| (name, path))
        .collect();
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    entries
}

/// GNU hashcmd.c:126 phash_search: the one read of a remembered
/// location, shared by every consumer GNU routes through it — command
/// execution (findcmd.c:365 search_for_command), `type`/`command -v`
/// (type.def:353 describe_command) and `hash -t` (hash.def:284
/// list_hashed_filename_targets). None means "not hashed" to every one
/// of them: no entry, or an entry phash_search refuses (see
/// [`phash_search_serve`]); the table entry itself is kept, as GNU
/// keeps it (rubash#3359).
pub(crate) fn phash_search<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    name: &str,
) -> Option<String> {
    hashed_path(env_vars, name)
}

/// GNU hashcmd.c:146-191 — the CHKDOT/RELPATH arm of phash_search, shared
/// by [`hashed_path`] (exec/type resolution) and `hash -t`. When the
/// entry carries HASH_CHKDOT (a `.` PATH element preceded the recorded
/// hit, findcmd.c:416-426) or HASH_RELPATH (a relative stored spelling,
/// general.h:267), `tail` is the stored path for RELPATH else the command
/// name, and `./tail` is served whenever it is executable. Otherwise a
/// `.`-leading stored path resolving to `.` unexecutably is not found
/// (hashcmd.c:176-187 same_file); anything else keeps the stored path
/// verbatim.
pub(super) fn phash_search_serve<S: BuildHasher>(
    name: &str,
    path: &str,
    chkdot: bool,
    env_vars: &HashMap<String, String, S>,
) -> Option<String> {
    use crate::executor::path::anchor_at_session_cwd;
    use std::path::PathBuf;
    let relpath = !(path.starts_with('/') || std::path::Path::new(path).is_absolute());
    if chkdot || relpath {
        let tail = if relpath { path } else { name };
        let dotted = if tail.starts_with("./") {
            tail.to_string()
        } else {
            format!("./{tail}")
        };
        // executable_file probes at the session cwd — the same anchoring
        // the PATH walk's own probes use (G-02).
        if crate::executor::path::is_executable_file(&anchor_at_session_cwd(
            PathBuf::from(&dotted),
            env_vars,
        )) {
            return Some(dotted);
        }
        // hashcmd.c:176-187: only when the dotted form is not executable
        // and the stored path starts with '.'.
        if path.starts_with('.') {
            if let Some((dir, _)) = path.rsplit_once('/') {
                let dir = if dir.is_empty() { "." } else { dir };
                let here = anchor_at_session_cwd(PathBuf::from("."), env_vars);
                let there = anchor_at_session_cwd(PathBuf::from(dir), env_vars);
                if same_file(&here, &there) {
                    return None;
                }
            }
        }
    }
    Some(path.to_string())
}

/// device+inode identity (hashcmd.c same_file); canonicalized-path
/// comparison is close enough for the directory-identity test here.
fn same_file(first: &std::path::Path, second: &std::path::Path) -> bool {
    match (std::fs::canonicalize(first), std::fs::canonicalize(second)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// GNU hashlib.c:208-222 hash_string — the FNV-1 variant
/// (`i += (i<<1)+(i<<4)+(i<<7)+(i<<8)+(i<<24); i ^= c`) — reduced to the
/// hashed_filenames bucket index by `& (FILENAME_HASH_BUCKETS-1)` =
/// `& 255` (hashcmd.h:24 + hashlib.c:51 HASH_BUCKET).
pub(super) fn gnu_hash_bucket(name: &str) -> u32 {
    let mut hash: u32 = 2166136261;
    for byte in name.bytes() {
        hash = hash.wrapping_add(
            (hash << 1)
                .wrapping_add(hash << 4)
                .wrapping_add(hash << 7)
                .wrapping_add(hash << 8)
                .wrapping_add(hash << 24),
        );
        hash ^= u32::from(byte);
    }
    hash & 255
}

/// The next bucket-chain position: hash_search inserts at the bucket head
/// (hashlib.c:267-269), so a later insert prints before earlier entries in
/// the same bucket — seq tracks insertion order for that LIFO sort.
pub(super) fn next_hash_seq(table: &HashMap<String, (String, u32, u64, bool)>) -> u64 {
    table.values().map(|(_, _, seq, _)| *seq).max().unwrap_or(0) + 1
}

pub(super) fn hash_table<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> HashMap<String, (String, u32, u64, bool)> {
    env_vars
        .get(HASH_TABLE)
        .map(|value| {
            value
                .split(DATA_DOLLAR)
                .filter_map(|entry| {
                    let (name, rest) = entry.split_once('=')?;
                    let (path, tail) = rest
                        .split_once(crate::executor::markers::HASH_ENV_FIELD_SEP)
                        .unwrap_or((rest, "0"));
                    let (hits, tail) = tail
                        .split_once(crate::executor::markers::HASH_ENV_FIELD_SEP)
                        .unwrap_or((tail, "0"));
                    let (seq, chkdot) = tail
                        .split_once(crate::executor::markers::HASH_ENV_FIELD_SEP)
                        .unwrap_or((tail, "0"));
                    Some((
                        name.to_string(),
                        (
                            path.to_string(),
                            hits.parse().unwrap_or(0),
                            seq.parse().unwrap_or(0),
                            chkdot == "1",
                        ),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn store_hash_table(
    env_vars: &mut VarTable,
    table: &HashMap<String, (String, u32, u64, bool)>,
) {
    env_vars.insert(
        HASH_TABLE.to_string(),
        table
            .iter()
            .map(|(name, (path, hits, seq, chkdot))| {
                format!(
                    "{name}={path}{s}{hits}{s}{seq}{s}{chk}",
                    s = crate::executor::markers::HASH_ENV_FIELD_SEP,
                    chk = u8::from(*chkdot)
                )
            })
            .collect::<Vec<_>>()
            .join(DATA_DOLLAR_STR),
    );
}

/// Empty the command hash table in this shell state (rubash#1551).
///
/// GNU variables.c:5819 registers an assignment function for PATH —
/// `{ "PATH", sv_path }` — and sv_path (variables.c:5919) is exactly
/// `phash_flush()` (hashcmd.c:57): ANY operation that binds a value to
/// PATH or unbinds it empties the whole remembered-location table,
/// even a same-value bind. Attribute-only operations (`export PATH`,
/// `readonly PATH`, `declare -p PATH`) never bind and do not flush.
/// Every bind funnel calls this next to its store, mirroring the
/// #1531 sv_locale funnel discipline: the executor assignment funnel
/// (plain, `+=`, temp-prefix, read/for/select/getopts binds), the
/// declare/typeset/local operand path, export/readonly value binds,
/// `unset`, and the temp-assignment / function-local restore paths
/// (a restore is a re-bind of the saved value in GNU's model).
/// Drop the remembered command hash table and clear the lookup cache.
/// Mirrors `hash -r` with no operands once `hashall` has been verified.
pub(crate) fn reset_command_hash_table(env_vars: &mut VarTable) {
    env_vars.remove(HASH_TABLE);
    // The internal lookup cache holds the same remembered locations,
    // so it must be dropped too or misses/hits stay stale.
    crate::executor::path::clear_command_lookup_cache(env_vars);
}

pub(crate) fn flush_command_hash_table(env_vars: &mut VarTable) {
    env_vars.remove(HASH_TABLE);
    // The process-global lookup cache mirrors this table in its
    // `hashed` map; both stores must die together or the next lookup
    // would serve the stale location the flush just forgot.
    crate::executor::path::flush_command_lookup_cache_hashed(env_vars);
}

/// GNU hashlib.c:254: a hash_search hit increments times_found — every
/// phash_search (`type`, `command -v`, exec resolution, `hash -t`) counts.
pub(crate) fn bump_hashed_path_hit(env_vars: &mut VarTable, name: &str) {
    let Some(raw) = env_vars.get(HASH_TABLE) else {
        return;
    };
    if raw.is_empty() {
        return;
    }
    let folded: std::borrow::Cow<'_, str> =
        if crate::executor::markers::contains_decodable_transport(name) {
            std::borrow::Cow::Owned(
                crate::executor::substitution_metadata::fold_literal_char_escapes(name),
            )
        } else {
            std::borrow::Cow::Borrowed(name)
        };
    if find_raw_hash_entry(raw, folded.as_ref()).is_none() {
        return;
    }
    let mut table = hash_table(env_vars);
    if let Some((_, hits, _, _)) = table.get_mut(folded.as_ref()) {
        *hits += 1;
        store_hash_table(env_vars, &table);
    }
}

/// GNU execute_cmd.c:5808 + findcmd.c:416-426: a `command -p` lookup
/// that finds a pathname inserts it into the hash table (CMDSRCH_HASH
/// is passed alongside CMDSRCH_STDPATH), overwriting any poisoned or
/// stale entry with times_found=1 — the -p walk never consulted the
/// table, so the insert is unconditional and the next plain lookup
/// serves the standard-path result (rubash#1648). The internal lookup
/// cache mirror is synced alongside, or the next plain lookup would
/// still serve the stale hashed entry it consults first.
pub(crate) fn record_standard_path_resolution(
    env_vars: &mut VarTable,
    name: &str,
    shell_path: &str,
) {
    let name = crate::executor::substitution_metadata::fold_literal_char_escapes(name);
    let mut table = hash_table(env_vars);
    table.insert(
        name.to_string(),
        (
            shell_path.to_string(),
            1,
            next_hash_seq(&table),
            // The standard PATH (/usr/bin:/bin) never contains a `.`
            // element, so its find_user_command_in_path call leaves
            // dot_found_in_search at 0 for the phash_insert at
            // findcmd.c:416-426 (rubash#3551).
            false,
        ),
    );
    store_hash_table(env_vars, &table);
    let cached_path = crate::executor::path::shell_path_to_windows(shell_path, env_vars);
    crate::executor::path::set_command_lookup_cache(&name, Some(cached_path), env_vars);
}

/// GNU findcmd.c:365-426: a command resolution that hits hashed_filenames
/// bumps times_found (phash_search -> hashlib.c:254); one resolved through
/// PATH enters the table with times_found=1 (phash_insert found=1).
/// Called from the external-command dispatch once `find_user_command`
/// resolved `name` to `shell_path`.
pub(crate) fn record_command_resolution(env_vars: &mut VarTable, name: &str, shell_path: &str) {
    let name = crate::executor::substitution_metadata::fold_literal_char_escapes(name);
    let mut table = hash_table(env_vars);
    let fresh_seq = next_hash_seq(&table);
    let recorded = if let Some((stored, hits, seq, chkdot)) = table.get_mut(name.as_str()) {
        // GNU splits this: a phash_search hit bumps times_found and
        // keeps the entry's spelling (hashlib.c:254 via hashcmd.c:146),
        // while a PATH-walk resolution phash_insert REPLACES the entry
        // (findcmd.c:416-426). The resolution that just ran was a hash
        // hit only when the stored entry's own serve arm still produces
        // the path being recorded — a dead stored entry (e.g.
        // `hash -p ./gone NAME`, whose RELPATH serve reports not-found
        // after `.`-dir identity, rubash#3551) means the resolution fell
        // through to a walk and the walk's spelling replaces it.
        let serve_hit =
            phash_search_serve(name.as_str(), stored, *chkdot, env_vars).is_some_and(|served| {
                crate::executor::path::anchor_at_session_cwd(
                    std::path::PathBuf::from(&served),
                    env_vars,
                ) == crate::executor::path::anchor_at_session_cwd(
                    std::path::PathBuf::from(shell_path),
                    env_vars,
                )
            });
        if serve_hit {
            *hits += 1;
            stored.clone()
        } else {
            *stored = shell_path.to_string();
            *hits = 1;
            *seq = fresh_seq;
            *chkdot = crate::executor::path::dot_found_in_search(env_vars);
            shell_path.to_string()
        }
    } else {
        table.insert(
            name.to_string(),
            (
                shell_path.to_string(),
                1,
                fresh_seq,
                // phash_insert(found=1) carries the walk's
                // dot_found_in_search verdict (findcmd.c:416-426).
                crate::executor::path::dot_found_in_search(env_vars),
            ),
        );
        shell_path.to_string()
    };
    store_hash_table(env_vars, &table);
    // GNU search_for_command consults hashed_filenames FIRST on the
    // next lookup (findcmd.c:367-380) and shell_execve executes the
    // recorded string verbatim — the lookup mirror must serve the
    // same recorded spelling, or execution re-walks PATH under the
    // new cwd and a relative spelling (`./rel1/foo`) is lost after
    // `cd` (rubash#2696). record_standard_path_resolution syncs its
    // mirror entry for the same reason (rubash#1648).
    let cached_path = crate::executor::path::shell_path_to_windows(&recorded, env_vars);
    crate::executor::path::set_command_lookup_cache(&name, Some(cached_path), env_vars);
}
