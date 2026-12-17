//! path module.
//!
//! GNU Bash source ownership:
// - findcmd.c
// - findcmd.h

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::hash::BuildHasher;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use super::support_names::split_shell_path;
use crate::executor::markers::DATA_DOLLAR;

pub(crate) const COMPATIBLE_SHELL_PATH_ENV: &str = "__RUBASH_COMPATIBLE_SHELL_PATH";

mod command_spawn;
mod shell_root_map;
mod windows_argv;

pub use command_spawn::{
    external_command_for_named_program, external_command_for_named_program_with_exec_name,
    external_command_for_program, script_zero_word, shell_wrapped_command,
};
pub use windows_argv::{
    apply_required_windows_child_environment, required_windows_child_environment_pairs,
};
#[cfg(windows)]
pub(crate) use command_spawn::file_identity;
#[cfg(windows)]
pub(crate) use command_spawn::orphan_console_creation_flags;
pub(crate) use command_spawn::{
    adopt_orphan_console, foreign_shebang_interpreter, shebang_interpreter_command,
    suppress_orphan_console,
};
pub(crate) use crate::special_paths::is_shell_null_device;
#[cfg(windows)]
pub(crate) use shell_root_map::pin_startup_tools_dir_source;
#[cfg(windows)]
pub(crate) use shell_root_map::windows_posix_tools_dir;
pub(crate) use shell_root_map::{
    collapse_posix_leading_slashes, path_buf_from_folded_name, resolve_shell_path_from_env,
    shell_path_display_from_windows, shell_path_to_windows, shell_path_to_windows_for_lookup,
    shell_path_to_windows_for_write, shell_path_to_windows_with_intent, shell_root_configured,
    winuxcmd_installation_root_from_path, ShellPathIntent,
};
pub(crate) use windows_argv::{
    completion_executable_qualifies, has_path_separator, is_executable_file,
    literal_executable_file, process_path_to_shell, shell_path_process_entries,
    shell_path_to_process, slash_name_is_describable, windows_operand_file_path,
};
#[cfg(windows)]
pub(in crate::executor) use command_spawn::winuxcmd_fifo_marker_aware;
pub(in crate::executor) use command_spawn::{
    child_resolves_synthetic_proc, program_dir_hosts_posix_runtime, synthetic_proc_skip_positions,
};
pub(in crate::executor) use shell_root_map::{windows_shm_dir, windows_var_tmp_dir};
pub(in crate::executor) use windows_argv::{external_child_uses_native_env, external_env_value};
use shell_root_map::configured_shell_root;
use windows_argv::{executable_candidate, file_is_executable, find_standard_unix_shell};
#[cfg(test)]
use command_spawn::{argv_dialect_legacy, posix_aware_child, push_external_args};
#[cfg(all(test, windows))]
use command_spawn::{find_winuxcmd_dispatcher, path_starts_with_ignore_case, under_winuxcmd_tree};
#[cfg(test)]
use shell_root_map::{
    configured_machine_shell_root, configured_shell_root as _test_configured_shell_root,
    map_ntfs_colon_components,
};
#[cfg(test)]
use windows_argv::{
    cmd_compatible_windows_path, dispatcher_command_name,
    external_argument_path,
    native_null_device_argument, windows_external_absolute_argument_needs_translation,
    windows_mnt_drive_argument, windows_virtual_system_root_argument,
};
#[cfg(all(test, windows))]
use windows_argv::windows_shell_namespace_argument;

pub(crate) const COMPATIBLE_SHELL_PATH_ENV: &str = "__RUBASH_COMPATIBLE_SHELL_PATH";

mod command_spawn;
mod shell_root_map;
mod windows_argv;

pub use command_spawn::{
    external_command_for_named_program, external_command_for_named_program_with_exec_name,
    external_command_for_program, script_zero_word, shell_wrapped_command,
};
pub use windows_argv::{
    apply_required_windows_child_environment, required_windows_child_environment_pairs,
};
#[cfg(windows)]
pub(crate) use command_spawn::adopt_orphan_console;
#[cfg(windows)]
pub(crate) use command_spawn::orphan_console_creation_flags;
#[cfg(windows)]
pub(crate) use command_spawn::suppress_orphan_console;
pub(crate) use command_spawn::{
    file_identity, foreign_shebang_interpreter, shebang_interpreter_command,
};
#[cfg(windows)]
pub(in crate::executor) use command_spawn::winuxcmd_fifo_marker_aware;
pub(in crate::executor) use command_spawn::{
    child_resolves_synthetic_proc, program_dir_hosts_posix_runtime, synthetic_proc_skip_positions,
};
pub(crate) use shell_root_map::{
    collapse_posix_leading_slashes, path_buf_from_folded_name, pin_startup_tools_dir_source,
    resolve_shell_path_from_env, shell_path_display_from_windows, shell_path_to_windows,
    shell_path_to_windows_for_lookup, shell_path_to_windows_for_write,
    shell_path_to_windows_with_intent, shell_root_configured, windows_posix_tools_dir,
    winuxcmd_installation_root_from_path, ShellPathIntent,
};
pub(in crate::executor) use shell_root_map::{windows_shm_dir, windows_var_tmp_dir};
pub(crate) use windows_argv::{
    completion_executable_qualifies, has_path_separator, is_executable_file,
    literal_executable_file, process_path_to_shell, shell_path_process_entries,
    shell_path_to_process, slash_name_is_describable, windows_operand_file_path,
};
pub(in crate::executor) use windows_argv::{external_child_uses_native_env, external_env_value};
#[cfg(test)]
use command_spawn::{
    argv_dialect_legacy, find_winuxcmd_dispatcher, path_starts_with_ignore_case,
    posix_aware_child, push_external_args, under_winuxcmd_tree,
};
#[cfg(test)]
use shell_root_map::{
    configured_machine_shell_root, configured_shell_root, map_ntfs_colon_components,
};
#[cfg(test)]
use windows_argv::{
    cmd_compatible_windows_path, dispatcher_command_name, executable_candidate,
    external_argument_path, native_null_device_argument,
    windows_external_absolute_argument_needs_translation, windows_mnt_drive_argument,
    windows_shell_namespace_argument, windows_virtual_system_root_argument,
};


/// Process-wide command-resolution cache, sliced per session (rubash#2078).
///
/// GNU bash remembers executed commands in its hash table (findcmd.c +
/// builtins/hash.def) so a repeated name never pays a full PATH scan twice.
/// Rubash's user-visible `hash` table is serialized into env_vars, which is
/// too slow to consult per lookup, so external resolution keeps a separate
/// in-memory map here. On Windows a single miss costs tens of milliseconds
/// (PATH entries x PATHEXT stat probes, plus a possible `winuxcmd help
/// <name>` child process), so hits, misses, per-directory listings backing
/// a merged PATH scan, and dispatcher probe outcomes are all cached
/// (rubash#159).
///
/// The store holds one slice per session scope (SESSION_SCOPE_KEY, stamped
/// by Executor::new) instead of a single fingerprint slot: an embedding host
/// legitimately holds several Sessions in one process (API design §5.1,
/// contract Q5), and a single slot made them serve each other's results —
/// the `hashed` mirror deliberately survives fingerprint resets
/// (rubash#1137), so one session's `hash -p` entry resolved another
/// session's command, and one session's `hash -r`/PATH bind dropped
/// another's remembered locations. Slices keyed by the session scope give
/// every Session the isolated single-fingerprint cache rubash#159 designed;
/// maps without the scope token (hand-built test maps, composed child env
/// lookups) share the "" fallback slice with exactly the old behavior.
///
/// A slice holds ONLY the pure resolution cache below (fingerprint-guarded
/// PATH-scan evidence). The hash-table mirror is NOT part of the slice:
/// it is user-visible state, not a cache, so it lives in its own map on
/// CommandLookupStores where the slice cap can never evict it
/// (rubash#2078 review).
struct CommandLookupCache {
    fingerprint: String,
    results: HashMap<String, Option<PathBuf>>,
    /// File-name listing per physical PATH directory. Replaces the PATH x
    /// PATHEXT per-candidate stat grid with one read_dir per directory
    /// (rubash#159); exact-case set + ASCII-lowercase fold map since #799.
    /// A miss is never concluded from a listing alone: every candidate is
    /// stat'ed directly first, and a probe hit re-reads that directory
    /// (rubash#392). No filesystem timestamp on Windows (mtime
    /// granularity, lazy directory timestamp flushes) can prove a
    /// directory's entry set did not move — `wpm` replaces command links
    /// by unlink+create inside the same timestamp tick.
    listings: HashMap<PathBuf, Arc<DirListing>>,
    /// `winuxcmd help NAME` dispatcher probe outcomes keyed by dispatch
    /// name (rubash#159). Each uncached probe is a child process; GNU has
    /// no analogue because findcmd.c:623 find_user_command_in_path is a
    /// pure stat walk.
    probes: HashMap<String, bool>,
    /// Per-fingerprint PATH scan scaffold (rubash#159): the split and
    /// translated PATH directories and the parsed PATHEXT order, built on
    /// the first uncached lookup after a fingerprint change. They are pure
    /// functions of the fingerprint's inputs, so recomputing them per
    /// lookup (split_shell_path + shell_path_to_windows per directory,
    /// which itself stats the pinned POSIX tools dir) is pure overhead.
    path_dirs: Option<Arc<Vec<PathBuf>>>,
    path_extensions: Option<Arc<Vec<String>>>,
    /// Per-scaffold flag: did PATH element N carry a `.`-leading spelling?
    /// GNU findcmd.c:550-551 examines that spelling (not the anchored
    /// directory) before each element's hit test and sets
    /// dot_found_in_search when it resolves to the session cwd
    /// (rubash#3551); the Windows listing walk needs the raw verdict for
    /// the same CHKDOT record.
    path_dot_elements: Option<Arc<Vec<bool>>>,
}

impl CommandLookupCache {
    fn empty() -> Self {
        CommandLookupCache {
            fingerprint: String::new(),
            results: HashMap::new(),
            listings: HashMap::new(),
            probes: HashMap::new(),
            path_dirs: None,
            path_extensions: None,
            path_dot_elements: None,
        }
    }

    /// Drop everything keyed on the previous fingerprint. GNU's
    /// equivalent single flush point is phash_flush()
    /// (builtins/hash.def:150, `hash -r`); the fingerprint mismatch path
    /// mirrors GNU invalidating the hash table when PATH is assigned
    /// (findcmd.c:356-380 search_for_command consults the live $PATH each
    /// time, so a PATH change is observed immediately).
    fn reset(&mut self, fingerprint: String) {
        self.fingerprint = fingerprint;
        self.results.clear();
        self.listings.clear();
        self.probes.clear();
        self.path_dirs = None;
        self.path_extensions = None;
        self.path_dot_elements = None;
    }
}

/// Session-scope transport key (rubash#2078): Executor::new stamps a fresh
/// unique token under this name into the session's env_vars, and the
/// command-lookup cache slices on it. In-memory only — `__RUBASH_*` names
/// are excluded from the initial export set (env_helpers
/// is_initial_export_candidate) and from the spawn env (the
/// compound_exec/external_setup `rubash_spawn_inherited_state` filter), so
/// the token never crosses a process boundary; each process slices its own
/// static map. An env that already carries the token keeps it (a lineage
/// re-entering Executor::new on a cloned env stays on the parent's slice —
/// the same fork-sharing shape the hashed_cache_fork_guard brackets
/// assume).
pub(crate) const SESSION_SCOPE_KEY: &str = "__RUBASH_SESSION_SCOPE";

/// The cache slice name for one env map: the session scope token when the
/// map belongs to a session, else the shared fallback slice (hand-built
/// maps keep the pre-#2078 single-store behavior).
fn session_scope<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> String {
    env_vars.get(SESSION_SCOPE_KEY).cloned().unwrap_or_default()
}

/// Live RESOLUTION-slice cap. Sessions are heavyweight objects and
/// embedding hosts hold a handful; a host churning through more distinct
/// scopes than this (per-request sessions) pays a cache-cold cycle for
/// the evicted slice only, never a correctness change — a slice is a
/// pure cache (fingerprint-guarded PATH-scan evidence), so losing one
/// costs a re-walk. The hash-table mirrors below are NOT slices and are
/// never evicted (rubash#2078 review): they are user-visible state.
const CACHE_SLICE_CAP: usize = 16;

/// The process-global lookup stores: one capped set of pure resolution
/// slices plus the uncapped per-scope hash-table mirrors, behind one
/// mutex so a lookup that needs both stays a single lock scope (the
/// shape find_user_command's pre/post-walk blocks already use — the walk
/// itself runs with the lock dropped, as before).
struct CommandLookupStores {
    /// Pure per-scope resolution caches, capped at CACHE_SLICE_CAP with
    /// single-slice LRU eviction.
    slices: HashMap<String, CommandLookupCache>,
    /// Recency order over `slices`, least-recently-used first.
    recency: VecDeque<String>,
    /// Entries mirrored from each session's user-visible hash table
    /// (`hash -p`, BASH_CMDS assignment — set_command_lookup_cache),
    /// keyed by session scope. GNU keeps these in hashed_filenames
    /// (findcmd.c phash_search). The fingerprint reset that invalidates
    /// PATH-scan results must not discard them (rubash#1137: a `hash -p`
    /// entry inserted before the first PATH scan vanished when the scan
    /// initialized the fingerprint, and the registered command never
    /// executed) — but a PATH *bind* must: variables.c:5819 registers
    /// sv_path for PATH and sv_path (variables.c:5919) is exactly
    /// hashcmd.c:57 phash_flush, so every PATH assignment empties the
    /// whole table (rubash#1551). That flush is an explicit bind-time
    /// action in the owning shell state
    /// (builtins::hash::flush_command_hash_table clears the state's
    /// table and calls flush_command_lookup_cache_hashed below); it
    /// cannot ride the fingerprint reset because interleaved executor
    /// states share this process-global store.
    ///
    /// The mirrors are exempt from the slice cap and from eviction:
    /// GNU keeps a shell's hash table for the shell's whole lifetime —
    /// entries die only by that shell's own PATH assignment / `hash -r`
    /// (both slice-scoped here) — so a store-level eviction must never
    /// drop a live session's remembered locations. The map is bounded by
    /// the scopes the host has created and each scope's own hash usage
    /// (the per-scope self-cap in set_command_lookup_cache); only the
    /// resolution slices' memory is bounded by CACHE_SLICE_CAP.
    hashed: HashMap<String, HashMap<String, Option<PathBuf>>>,
    /// The session's `dot_found_in_search` (findcmd.c:78): GNU keeps it
    /// as a global the PATH walk resets at entry (findcmd.c:632) and
    /// sets whenever an element beginning with `.` resolves to the
    /// current directory (findcmd.c:550-551); every phash_insert then
    /// carries the verdict into the entry's HASH_CHKDOT flag
    /// (findcmd.c:416-426, hashcmd.c:113-114). A lookup answered from
    /// the hash table runs no walk and leaves the stale value — the
    /// same quirk GNU's global exhibits for `hash -p` inserts.
    dot_found: HashMap<String, bool>,
}

impl CommandLookupStores {
    fn new() -> Self {
        CommandLookupStores {
            slices: HashMap::new(),
            recency: VecDeque::new(),
            hashed: HashMap::new(),
            dot_found: HashMap::new(),
        }
    }

    /// Mark `scope` most-recently-used, creating its resolution slice
    /// first if needed. Creation at the cap evicts the single
    /// least-recently-used OTHER slice — never a global clear, and the
    /// hash-table mirrors are not touched: eviction cold-cycles one
    /// sibling's PATH-scan evidence, nothing user-visible.
    fn touch_slice(&mut self, scope: &str) {
        if self.slices.contains_key(scope) {
            if let Some(pos) = self.recency.iter().position(|s| s == scope) {
                self.recency.remove(pos);
            }
            self.recency.push_back(scope.to_string());
            return;
        }
        if self.slices.len() >= CACHE_SLICE_CAP {
            if let Some(victim) = self.recency.pop_front() {
                self.slices.remove(&victim);
            }
        }
        self.slices
            .insert(scope.to_string(), CommandLookupCache::empty());
        self.recency.push_back(scope.to_string());
    }
}

static COMMAND_LOOKUP_STORES: OnceLock<Mutex<CommandLookupStores>> = OnceLock::new();

fn command_lookup_stores() -> std::sync::MutexGuard<'static, CommandLookupStores> {
    COMMAND_LOOKUP_STORES
        .get_or_init(|| Mutex::new(CommandLookupStores::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Lock one session's resolution slice, creating it (with LRU eviction
/// at the cap) as needed.
fn session_lookup_slice<'a>(
    stores: &'a mut CommandLookupStores,
    scope: &str,
) -> &'a mut CommandLookupCache {
    stores.touch_slice(scope);
    stores
        .slices
        .entry(scope.to_string())
        .or_insert_with(CommandLookupCache::empty)
}

/// Lock one session's hash-table mirror. Mirrors are state, not cache:
/// this never creates a resolution slice and never evicts anything.
fn session_hashed_mirror<'a>(
    stores: &'a mut CommandLookupStores,
    scope: &str,
) -> &'a mut HashMap<String, Option<PathBuf>> {
    stores.hashed.entry(scope.to_string()).or_default()
}

/// Lock one session's resolution slice AND its hash-table mirror in the
/// same lock scope (find_user_command consults the mirror first, then
/// the slice's scan evidence).
fn session_slice_and_mirror<'a>(
    stores: &'a mut CommandLookupStores,
    scope: &str,
) -> (
    &'a mut CommandLookupCache,
    &'a mut HashMap<String, Option<PathBuf>>,
) {
    stores.touch_slice(scope);
    let slice = stores
        .slices
        .entry(scope.to_string())
        .or_insert_with(CommandLookupCache::empty);
    let mirror = stores.hashed.entry(scope.to_string()).or_default();
    (slice, mirror)
}

/// Forget only the hash-table mirror entries (the `hashed` map) of the
/// session that owns `env_vars`.
///
/// GNU sv_path (variables.c:5919, fired by every PATH bind/unbind) is
/// hashcmd.c:57 phash_flush: the remembered locations die, while PATH
/// scanning itself is untouched. The scan stores here stay in place —
/// they are fingerprint-guarded, so results computed under the old PATH
/// are dropped by the next lookup's reset anyway (rubash#1551). The flush
/// is slice-scoped (rubash#2078): a sibling session's PATH bind must not
/// drop this session's remembered locations.
pub(crate) fn flush_command_lookup_cache_hashed<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) {
    let scope = session_scope(env_vars);
    let mut stores = command_lookup_stores();
    session_hashed_mirror(&mut stores, &scope).clear();
}

/// RAII bracket for an in-process fork boundary (pipeline element,
/// command substitution, `( )` subshell): snapshot the hash-table
/// mirror on creation, restore it on drop.
///
/// GNU forks those children (execute_cmd.c:2620 execute_pipeline,
/// subst.c:7143 command_substitute, execute_cmd.c:1576
/// execute_in_subshell), so the child's hash-table writes — `hash -p`
/// inserts and sv_path flushes alike — never reach the parent's table.
/// Rubash runs the children in place on a shared executor and the
/// mirror is process-global, so without this bracket a child's
/// `PATH=` bind would flush the parent's remembered locations and a
/// child's `hash -p` would leak into them (rubash#1551). The owning
/// state's `__RUBASH_HASH_TABLE` env entry is already cloned/restored
/// by the boundary's own state snapshot; this guard covers the mirror.
/// Same guard shape as builtins::kill::sigpipe_block_guard. The bracket
/// snapshots and restores only its own session's slice (rubash#2078) —
/// a sibling session running on another thread during the boundary
/// must not be rolled back by this drop.
pub(crate) struct HashedCacheForkGuard {
    scope: String,
    saved: HashMap<String, Option<PathBuf>>,
}

pub(crate) fn hashed_cache_fork_guard<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> HashedCacheForkGuard {
    let scope = session_scope(env_vars);
    let saved = {
        let mut stores = command_lookup_stores();
        session_hashed_mirror(&mut stores, &scope).clone()
    };
    HashedCacheForkGuard { scope, saved }
}

impl Drop for HashedCacheForkGuard {
    fn drop(&mut self) {
        let mut stores = command_lookup_stores();
        *session_hashed_mirror(&mut stores, &self.scope) = std::mem::take(&mut self.saved);
    }
}

/// Forget all remembered command locations (`hash -r`, tests) in the
/// session that owns `env_vars`.
pub(crate) fn clear_command_lookup_cache<S: BuildHasher>(env_vars: &HashMap<String, String, S>) {
    let scope = session_scope(env_vars);
    let mut stores = command_lookup_stores();
    let (cache, mirror) = session_slice_and_mirror(&mut stores, &scope);
    // `hash -r` (phash_flush) forgets hashed_filenames too — unlike a
    // fingerprint reset, this clear drops the hash-table mirror as well.
    mirror.clear();
    cache.reset(String::new());
}

/// The session's `dot_found_in_search` verdict, as left by the most
/// recent PATH walk (findcmd.c:78). phash_insert consumers read it
/// through builtins::hash; mirrors GNU's stale-after-a-hash-hit quirk.
pub(crate) fn dot_found_in_search<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> bool {
    let scope = session_scope(env_vars);
    let stores = command_lookup_stores();
    stores.dot_found.get(&scope).copied().unwrap_or(false)
}

fn set_dot_found_in_search<S: BuildHasher>(env_vars: &HashMap<String, String, S>, found: bool) {
    let scope = session_scope(env_vars);
    let mut stores = command_lookup_stores();
    stores.dot_found.insert(scope, found);
}

/// Forget one remembered command location in the session that owns
/// `env_vars`.
///
/// GNU `hash -d NAME` (builtins/hash.def) calls `phash_remove(w)` to drop a
/// single entry from the hash table. Rubash keeps the user-visible hash table
/// in `__RUBASH_HASH_TABLE` and the in-memory lookup cache here; both must be
/// invalidated together or the next `find_user_command(name)` returns the
/// stale cached path.
pub(crate) fn remove_command_lookup_cache<S: BuildHasher>(
    name: &str,
    env_vars: &HashMap<String, String, S>,
) {
    // Cache keys are folded names (see find_user_command, rubash#3076).
    let folded_name = crate::executor::substitution_metadata::fold_literal_char_escapes(name);
    let name = folded_name.as_str();
    let scope = session_scope(env_vars);
    let mut stores = command_lookup_stores();
    let (cache, mirror) = session_slice_and_mirror(&mut stores, &scope);
    cache.results.remove(name);
    mirror.remove(name);
}

/// Insert or override one remembered command location in the session that
/// owns `env_vars`.
///
/// GNU `hash -p PATH NAME` (builtins/hash.def) calls `phash_insert(w,
/// pathname)` so the next lookup of `name` returns `pathname` without a PATH
/// scan. `hash NAME` rehash also lands here after a fresh PATH search. The
/// internal cache must mirror the user-visible table or `find_user_command`
/// keeps returning the old result.
pub(crate) fn set_command_lookup_cache<S: BuildHasher>(
    name: &str,
    path: Option<PathBuf>,
    env_vars: &HashMap<String, String, S>,
) {
    // Cache keys are folded names (see find_user_command, rubash#3076).
    let folded_name = crate::executor::substitution_metadata::fold_literal_char_escapes(name);
    let name = folded_name.as_str();
    let scope = session_scope(env_vars);
    let mut stores = command_lookup_stores();
    let mirror = session_hashed_mirror(&mut stores, &scope);
    if mirror.len() >= 4096 {
        mirror.clear();
    }
    // This setter is the hash table's write path (`hash -p`, BASH_CMDS),
    // so the entry belongs ONLY in the hash-table mirror, whose entries
    // outlive PATH-scan fingerprint resets (rubash#1137). It must not
    // also land in `results`: that map is fingerprint-keyed PATH-scan
    // evidence, and a hash-table entry is not a scan result — the copy
    // outlived phash_flush (a PATH bind clears the mirror) whenever the
    // fingerprint later coincided, resurrecting a flushed entry
    // (rubash#1551).
    mirror.insert(name.to_string(), path);
}

/// Environment values that can change a lookup result. The cache resets
/// whenever any of them differ, which covers `PATH=`/`PATH` unset without
/// needing a hook in the assignment path.
/// G-02: anchor a relative lookup candidate at the session cwd (the $PWD
/// variable is the session cwd's logical display form; the cd family
/// keeps it in sync with the ShellState.cwd field). Before G-02 these
/// candidates resolved against the process cwd, which the session owned;
/// with per-session cwd fields they must anchor explicitly. Absolute
/// candidates pass through unchanged.
pub(crate) fn anchor_at_session_cwd<S: BuildHasher>(
    candidate: PathBuf,
    env_vars: &HashMap<String, String, S>,
) -> PathBuf {
    if candidate.is_absolute() {
        return candidate;
    }
    if let Some(pwd) = env_vars.get("PWD") {
        let base = shell_path_to_windows(pwd, env_vars);
        if base.is_absolute() {
            return base.join(candidate);
        }
    }
    candidate
}

/// G-02 file-operand resolution for the builtins that open a user-named
/// file in-process — `bind -f` and its `$include` reads (builtins/
/// bind.def:274 rl_read_init_file; lib/readline/bind.c:1502
/// parser_include) and the history file faces `-a/-n/-r/-w`
/// (builtins/history.def:273,295-316): translate the spelling, then
/// anchor a relative result at the session cwd — GNU's single cwd IS
/// the session cwd here, so a relative operand names a file in the
/// directory `cd` moved to, not the process cwd (rubash#3090). The
/// empty operand passes through untranslated and unanchored so its
/// open keeps GNU's ENOENT shape instead of resolving to the cwd
/// directory itself. Diagnostics keep the as-typed spelling; only
/// opens use this form.
pub(crate) fn anchored_file_operand<S: BuildHasher>(
    name: &str,
    env_vars: &HashMap<String, String, S>,
) -> PathBuf {
    if name.is_empty() {
        return PathBuf::from(name);
    }
    anchor_at_session_cwd(shell_path_to_windows(name, env_vars), env_vars)
}

pub(crate) fn command_lookup_fingerprint<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> String {
    const ENV_KEYS: &[&str] = &[
        "PATH",
        // G-02: cached lookup results are anchored at the session cwd
        // (relative PATH elements), so a cd must invalidate the memo.
        "PWD",
        "PATHEXT",
        "TMPDIR",
        "HOME",
        "USERPROFILE",
        "__RUBASH_SHELL_ROOT",
        "RUBASH_ROOT",
        "__RUBASH_MACHINE_SHELL_ROOT",
        "COREUTILS_PATH",
        "SHELL_COREUTILS_DIR",
        "WINUXCMD",
        "WINUXCMD_PATH",
        "WINUXCMD_HOME",
        COMPATIBLE_SHELL_PATH_ENV,
        "RUBASH_COMPATIBLE_SHELL_PATH",
    ];
    // Fallbacks consulted via std::env::var when the env_vars key is absent
    // (executable_extensions, windows_real_home_path).
    const PROCESS_FALLBACK_KEYS: &[&str] = &["PATHEXT", "HOME", "USERPROFILE"];

    let mut fingerprint = String::new();
    for key in ENV_KEYS {
        fingerprint.push_str(key);
        fingerprint.push('=');
        if let Some(value) = env_vars.get(*key) {
            fingerprint.push_str(value);
        }
        fingerprint.push(DATA_DOLLAR);
    }
    for key in PROCESS_FALLBACK_KEYS {
        if let Some(value) = crate::executor::session_env::active_session_env_var(key) {
            fingerprint.push_str(key);
            fingerprint.push('~');
            fingerprint.push_str(&value);
            fingerprint.push(crate::executor::markers::SUBSCRIPT_CARRIER);
        }
    }
    fingerprint
}

pub(crate) fn shell_path_entries(path: &str) -> Vec<String> {
    split_shell_path(path)
}

/// A directory entry in the shell namespace. The three flags are
/// the dirent's own `file_type()` — read once at enumeration, so
/// consumers (niubash#863 GAP-11: the filename completion
/// generator's kind marks) use them without a fresh stat per
/// entry. `is_symlink` is the link itself, never the target:
/// a symlink-to-directory reads `is_dir: false` here and is
/// followed only by generators whose action semantics follow
/// links (the directory action's `is_dir()` probe).
#[derive(Debug, Clone)]
pub(crate) struct ShellDirectoryEntry {
    pub(crate) name: String,
    pub(crate) path: PathBuf,
    pub(crate) is_dir: bool,
    pub(crate) is_file: bool,
    pub(crate) is_symlink: bool,
}

/// Enumerate a shell-visible directory from its real Windows backing path.
pub(crate) fn shell_directory_entries<S: BuildHasher>(
    path: &str,
    env_vars: &HashMap<String, String, S>,
) -> io::Result<Vec<ShellDirectoryEntry>> {
    let physical_dir = shell_path_to_windows(path, env_vars);
    shell_directory_entries_in(&physical_dir)
}

/// Enumerate a directory from an already-resolved physical path (G-02:
/// glob walks carry the session-anchored physical directory explicitly,
/// so relative logical forms never fall back to the process cwd).
pub(crate) fn shell_directory_entries_in(
    physical_dir: &std::path::Path,
) -> io::Result<Vec<ShellDirectoryEntry>> {
    let mut entries = Vec::new();
    let mut physical_error = None;

    match fs::read_dir(physical_dir) {
        Ok(directory) => {
            for entry in directory {
                let entry = entry?;
                let name = shell_path_display_from_windows(&entry.file_name().to_string_lossy());
                let file_type = entry.file_type()?;
                entries.push(ShellDirectoryEntry {
                    name,
                    path: entry.path(),
                    is_dir: file_type.is_dir(),
                    is_file: file_type.is_file(),
                    is_symlink: file_type.is_symlink(),
                });
            }
        }
        Err(error) => physical_error = Some(error),
    }

    if entries.is_empty() {
        if let Some(error) = physical_error {
            return Err(error);
        }
    }

    Ok(entries)
}

/// The env key holding the PATH value imported at the startup boundary
/// (init.rs). `PATH` comparing unequal to it — including PATH removed by
/// `unset PATH` — means a script owns command resolution and the
/// out-of-band Windows fixture namespaces stand down (rubash#588).
pub(crate) const INITIAL_PATH_KEY: &str = "__RUBASH_INITIAL_PATH";

/// rubash#588: whether PATH has left its startup (fixture) state.
///
/// GNU search_for_command walks the PATH variable verbatim
/// (findcmd.c:383-386 path_list = value_cell(path)) and
/// find_user_command_in_path (findcmd.c:623-697) consults nothing beyond
/// those elements: a PATH whose directories all miss yields no command and
/// the caller reports 127. Rubash's Windows hosts add out-of-band lookup
/// namespaces — the winuxcmd dispatcher (niubash's single-executable
/// coreutils) and the /bin display paths — that stand in for GNU's
/// variables.c:550 set_if_not("PATH", DEFAULT_PATH_VALUE) startup default;
/// they are legitimate exactly while PATH still equals the value this
/// process imported. A shell-level PATH assignment (`PATH=/nonexistent`,
/// `export PATH=...`, `PATH=$dir:$PATH`, a tempenv `PATH=dir cmd`, even
/// `unset PATH`) moves resolution under the script's control — the walk
/// answers alone, so a starving assignment gets GNU's 127 (WSL GNU 5.3.0,
/// probe 2026-10-13: `PATH=/nonexistent; hash -r; ls` rc=127,
/// `command -v ls` rc=1) instead of the fixture namespaces quietly
/// resuming service. The snapshot key is written only at the startup
/// boundary (contains_key guard), so subshell/command-substitution
/// executors inherit the process's original reference value; if the
/// startup boundary never ran (embedded library use), the fixture stays.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn path_is_user_owned<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> bool {
    let initial = env_vars.get(INITIAL_PATH_KEY);
    match (env_vars.get("PATH"), initial) {
        (Some(current), Some(initial)) => current != initial,
        // PATH removed after startup: GNU path_value returns NULL and
        // find_user_command_in_path never runs (findcmd.c:279-293
        // _find_user_command_internal -> savestring(name)); the fixture
        // namespaces stand down with the walk.
        (None, Some(_)) => true,
        // Startup boundary never recorded a reference value.
        _ => false,
    }
}

/// GNU findcmd.c:279-293 (_find_user_command_internal): when PATH is
/// unset, search_for_command never walks a path list at all — NO
/// external command resolves, and shell_execve's ENOENT reports "No
/// such file or directory". Every internal emulation of an external
/// command (pipeline inline stages, file builtins, identity tools,
/// the sleep fast path) must stand down under the same condition or
/// the command's existence depends on the invocation shape
/// (rubash#1126, #1145).
pub(crate) fn path_is_unset<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> bool {
    !env_vars.contains_key("PATH")
}

pub fn find_user_command<S: BuildHasher>(
    name: &str,
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    // The name is finalized here: GNU findcmd.c:348 search_for_command
    // walks $PATH with the word's raw bytes, so a stored E400
    // literal-char escape pair folds to the raw char before ANY cache
    // consult, hash-mirror key, or filesystem probe below (rubash#3076).
    // Whether the word carried transport is recorded before the fold:
    // the folded string cannot tell a byte char (e.g. U+009C for byte
    // 0x9C) from a genuine char of the same code point, so the walk
    // needs the pre-fold fact to decide byte-vs-UTF-8 probing
    // (rubash#3104 p23).
    let name_had_transport = crate::executor::markers::contains_decodable_transport(name);
    let folded_name = crate::executor::substitution_metadata::fold_literal_char_escapes(name);
    let name = folded_name.as_str();

    // GNU findcmd.c:348-427 search_for_command(): when hashing is disabled
    // (`set +h`, findcmd.c:356 hashing_enabled) or PATH is in the command's
    // temporary environment (findcmd.c:359 temp_path), phash_search AND
    // phash_insert are both skipped and every lookup re-walks $PATH. GNU's
    // walk costs microseconds so it needs no cache; the Windows walk costs
    // milliseconds, so on these bypass paths a miss is memoized in the same
    // process-internal, fingerprint-keyed store the hashed path uses
    // (rubash#159). Only misses are memoized here: a file that appears
    // mid-session without a PATH change must stay findable, which keeps
    // GNU's re-scan semantics for positives (`hash -r` /
    // builtins/hash.def:150 phash_flush and any fingerprint change still
    // drop the memo). GNU also never remembers a failed search
    // (findcmd.c:623-697 find_user_command_in_path re-walks $PATH for
    // every unhashed lookup), so a memoized miss is served only after the
    // rubash#392 probe grid re-stats every candidate spelling under every
    // PATH dir — a self-healing memo: a probe hit drops the entry and the
    // real walk below resolves the file that appeared mid-session
    // (rubash#1723).
    if !crate::builtins::set::shell_option_enabled(env_vars, "hashall")
        || env_vars.get("__RUBASH_TEMP_PATH").map(String::as_str) == Some("1")
    {
        let scope = session_scope(env_vars);
        let fingerprint = command_lookup_fingerprint(env_vars);
        {
            let mut stores = command_lookup_stores();
            let cache = session_lookup_slice(&mut stores, &scope);
            if cache.fingerprint != fingerprint {
                cache.reset(fingerprint.clone());
            } else if cache.results.get(name) == Some(&None) {
                // rubash#1723: a memoized miss is a staleness suspect, not
                // an answer — GNU never remembers a failed search
                // (findcmd.c:348-380 re-stats even hashed entries;
                // findcmd.c:623-697 re-walks $PATH per unhashed lookup).
                // The probe grid re-stats every candidate spelling under
                // every PATH dir; a hit means the file appeared
                // mid-session, so drop the memo and take the real walk.
                if memoized_miss_still_absent(cache, name, env_vars, &fingerprint) {
                    return None;
                }
                cache.results.remove(name);
            }
        }
        let result = find_user_command_uncached(name, env_vars, &fingerprint, name_had_transport);
        if result.is_none() && !has_path_separator(name) {
            let mut stores = command_lookup_stores();
            let cache = session_lookup_slice(&mut stores, &scope);
            if cache.fingerprint == fingerprint {
                if cache.results.len() >= 4096 {
                    cache.results.clear();
                }
                cache.results.insert(name.to_string(), None);
            }
        }
        return result;
    }

    let scope = session_scope(env_vars);
    let fingerprint = command_lookup_fingerprint(env_vars);
    {
        let mut stores = command_lookup_stores();
        let (cache, mirror) = session_slice_and_mirror(&mut stores, &scope);
        if cache.fingerprint != fingerprint {
            cache.reset(fingerprint.clone());
        }
        // GNU findcmd.c:367-380 search_for_command consults
        // hashed_filenames (phash_search) before any PATH walk, and the
        // hash table survives PATH changes — consult the mirrored
        // hash-table entries first, even right after a fingerprint reset
        // (rubash#1137).
        //
        // The consult is phash_search itself (hashcmd.c:126): a stored
        // relative spelling is re-validated against the cwd on every read
        // and may answer NULL (a deleted `./name`), which sends the lookup
        // on to the PATH walk with the entry kept (rubash#3359). The
        // PATH-scan memo for the name is stale evidence then too.
        if let Some(result) = mirror.get(name).cloned() {
            if let Some(_path) = &result {
                // GNU hashcmd.c:146-191 phash_search's CHKDOT/RELPATH
                // arm (rubash#3551): `./NAME` (or `./<stored>`) wins
                // while executable, and a `.`-leading stored path
                // resolving to `.` unexecutably is a miss — the PATH
                // walk below then re-records (hash -p ./gone NAME falls
                // through the same way). builtins::hash owns the arm; the
                // mirror stores only the fs path. The served spelling is
                // what GNU shell_execve runs verbatim (execute_cmd.c:6133
                // hands the recorded string to execve unchanged), so this
                // lookup returns its FILESYSTEM form: on unix the hash
                // spelling already is that path; on Windows the table
                // stores the shell-domain display form (/d/...,
                // ./elem/name) and shell_path_to_windows — the same
                // funnel record_command_resolution used to build the
                // mirror — yields the spawnable path. Relative spellings
                // stay relative, so a post-`cd` ENOENT keeps the
                // `./elem/name` re-resolution of rubash#2696.
                match crate::builtins::hash::phash_search(env_vars, name) {
                    None => {
                        mirror.remove(name);
                        cache.results.remove(name);
                    }
                    Some(served) => {
                        let served = shell_path_to_windows(&served, env_vars);
                        // checkhash probes the served spelling anchored
                        // at the session cwd (G-02).
                        if crate::builtins::shopt::checkhash_enabled()
                            && !cached_path_still_valid(&anchor_at_session_cwd(
                                served.clone(),
                                env_vars,
                            ))
                        {
                            mirror.remove(name);
                            cache.results.remove(name);
                        } else {
                            return Some(served);
                        }
                    }
                }
            } else {
                return None;
            }
        }
        if cache.fingerprint == fingerprint {
            if let Some(path) = cache.results.get(name).and_then(|result| result.as_ref()) {
                // GNU findcmd.c:367-380: if check_hashed_filenames (the `checkhash`
                // shopt) is active, stat the cached path on every hit; a file
                // that no longer exists or is not executable is removed from the
                // hash table and PATH search resumes.
                if crate::builtins::shopt::checkhash_enabled() && !cached_path_still_valid(path) {
                    cache.results.remove(name);
                    // fall through to re-search PATH below
                } else {
                    return Some(path.clone());
                }
                // rubash#392: a memoized miss is no longer served — fall through
                // to the PATH walk (GNU findcmd.c:623 re-walks for every unhashed
                // lookup, so a command that appears mid-session stays findable).
            }
        }
    }

    let result = find_user_command_uncached(name, env_vars, &fingerprint, name_had_transport);

    let mut stores = command_lookup_stores();
    let cache = session_lookup_slice(&mut stores, &scope);
    if cache.fingerprint != fingerprint {
        cache.reset(fingerprint);
    }
    if cache.results.len() >= 4096 {
        cache.results.clear();
    }
    // Only positive resolutions are memoized (rubash#392): a miss must stay
    // re-checkable — before the walk concludes one, every candidate name is
    // stat'ed directly, so a command that appears mid-session (the wpm
    // unlink+create window) is found on the next lookup.
    if result.is_some() {
        cache.results.insert(name.to_string(), result.clone());
    }
    result
}

/// GNU findcmd.c:364 + execute_cmd.c:5804-5808: under `command -p`
/// (CMDSRCH_STDPATH) search_for_command skips the hashed_filenames
/// consult entirely and walks the standard path instead (bash 5.2
/// CHANGES: "`command -p' no longer looks in the hash table for the
/// specified command"). The hash *insert* still happens (execute_cmd.c
/// passes CMDSRCH_HASH alongside STDPATH) — that write lives in
/// execute_external_inner and is untouched here; only the consult is
/// skipped. This is the same PATH walk find_user_command performs,
/// minus the hashed-mirror consult.
pub(crate) fn find_user_command_without_hash<S: BuildHasher>(
    name: &str,
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    let fingerprint = command_lookup_fingerprint(env_vars);
    let name_had_transport = crate::executor::markers::contains_decodable_transport(name);
    let folded_name = crate::executor::substitution_metadata::fold_literal_char_escapes(name);
    find_user_command_uncached(&folded_name, env_vars, &fingerprint, name_had_transport)
}

/// GNU findcmd.c:373 `file_status(hashed_file)` checks FS_EXISTS|FS_EXECABLE.
/// On Windows executability is extension-driven, so a plain existence+file
/// check is the closest equivalent; the full PATHEXT probe would be too
/// expensive per cache hit.
fn cached_path_still_valid(path: &Path) -> bool {
    path.exists() && path.is_file()
}

/// One directory's file-name listing, exact case plus an ASCII-lowercase
/// fold map (the type exists on all targets: the cache struct carries it
/// unconditionally; only the Windows walk populates and consults it).
#[cfg_attr(unix, allow(dead_code))]
struct DirListing {
    /// On-disk file names, byte-exact.
    #[cfg_attr(unix, allow(dead_code))]
    exact: HashSet<String>,
    /// ASCII-lowercased name -> on-disk spelling. NTFS keeps at most one
    /// name per lowercase key in a case-insensitive directory; the map only
    /// serves the extension-case fallback, never the command stem.
    #[cfg_attr(unix, allow(dead_code))]
    fold: HashMap<String, String>,
}

/// Cached name listing of one directory (rubash#159, case policy rubash#799).
///
/// GNU bash stats each PATH-element/name candidate directly
/// (findcmd.c:623 find_user_command_in_path -> find_in_path_element ->
/// file_status, findcmd.c:113); on Linux that is a microsecond syscall, but
/// on Windows the equivalent walk is one CreateFile per candidate per
/// directory, which costs milliseconds across a realistic PATH x PATHEXT
/// grid. One read_dir per directory replaces the grid and is remembered
/// for the life of the fingerprint.
///
/// Case contract (rubash#799, stem relaxed by rubash#1283 — owner ruling
/// 2026-10-22). GNU findcmd.c joins the command NAME onto each PATH element
/// and stats the result — findcmd.c:580-586 accepts the first regular
/// executable file whose NAME matches byte-for-byte (on a case-sensitive fs
/// `r` and `R` are different commands). The Windows namespace folds case
/// (System32 itself ships `PING.EXE` / `NETSTAT.EXE` / `TRACERT.EXE` /
/// `HOSTNAME.EXE`), so byte-exactness cannot be transplanted whole: the
/// walk keeps GNU's shape but compares the way the volume answers.
///
/// * `exact` answers the probe for the candidate's literal spelling and
///   keeps byte-equal names winning within a directory.
/// * `fold` admits the two Windows-native deviations that have no GNU
///   analogue — the STEM compares ASCII-case-insensitively (lowercase
///   `ping` reaches an on-disk `PING.EXE`, mirroring every Windows shell:
///   CMD, PowerShell, msys bash all fold; the #799 harvest hang — a
///   gitconfig alias `r = …` launching GNU R's interpreter — is accepted
///   again as the price of that parity, same as Git Bash) and the appended
///   EXTENSION compares ASCII-case-insensitively (`R` still runs an on-disk
///   `R.EXE`; extension case is a PATHEXT-form artifact, not part of the
///   command name). The RESOLVED spelling is always the on-disk one.
///   Extensionless on-disk names have no extension arm and still answer
///   only their literal spelling.
///
/// The listing is a cache, not an oracle: before a miss is concluded every
/// candidate name is stat'ed directly, and a probe hit re-reads the
/// directory it hit in (rubash#392, `confirm_listing_miss` below) -- `wpm`
/// replaces command links by unlink+create (WinuxCmd#1188, #1206), so a
/// listing read while a link was absent must not keep answering "absent".
/// Inside a fingerprint, hits
/// (`results`) stay memoized; misses do not. An unreadable directory
/// (missing PATH entry, permission denial) yields an empty listing --
/// exactly the set of names the per-candidate stat walk would have found
/// there: none. `cache` must already be verified against the current
/// fingerprint by the caller.
#[cfg(not(unix))]
fn cached_dir_listing(cache: &mut CommandLookupCache, directory: &Path) -> Arc<DirListing> {
    if let Some(listing) = cache.listings.get(directory) {
        return Arc::clone(listing);
    }
    let listing = Arc::new(read_dir_listing(directory));
    if cache.listings.len() >= 512 {
        cache.listings.clear();
    }
    cache
        .listings
        .insert(directory.to_path_buf(), Arc::clone(&listing));
    listing
}

/// Enumerate one directory into a `DirListing`. An unreadable directory
/// yields an empty listing (see `cached_dir_listing`).
#[cfg(not(unix))]
fn read_dir_listing(directory: &Path) -> DirListing {
    let mut listing = DirListing {
        exact: HashSet::new(),
        fold: HashMap::new(),
    };
    fs::read_dir(directory)
        .map(|entries| {
            for entry in entries.filter_map(Result::ok) {
                let name = entry.file_name().to_string_lossy().into_owned();
                let lower = name.to_ascii_lowercase();
                listing.fold.entry(lower).or_insert_with(|| name.clone());
                listing.exact.insert(name);
            }
        })
        .ok();
    listing
}

/// One probe candidate for the listing-assisted PATH walk: the file name the
/// directory listing is asked about (exact spelling for the byte-equal
/// arm, rubash#799 as relaxed by #1283), its ASCII-lowercase form for the
/// stem/extension-case
/// fallback, and the spelled file name to join onto a directory when the
/// listing claims it. Built ONCE per lookup, not per directory: GNU
/// findcmd.c:623 find_user_command_in_path passes the same NAME to
/// find_in_path_element for every directory, and the candidate set is a pure
/// function of NAME and PATHEXT order. The candidate order (bare first for
/// extension-carrying names, extensions first otherwise, bare last) and the
/// `with_extension` spellings are byte-identical to the per-directory
/// `executable_candidate_listed` this replaces — only the per-directory
/// `dir.join(name)` / `with_extension` / case-key churn moved out of the
/// loop (envfix3: a warm unique-name miss over a 69-entry PATH spent ~310 us
/// re-deriving the same ~8 strings 69 times).
#[cfg(not(unix))]
struct ListedCandidate {
    listing_key: String,
    fold_key: String,
    file: PathBuf,
}

#[cfg(not(unix))]
fn listed_candidates(name: &str, extensions: &[String]) -> Vec<ListedCandidate> {
    let base = Path::new(name);
    let dotted = base.extension().is_some();
    let mut probes = Vec::with_capacity(extensions.len() + 1);
    let mut push = |candidate: &Path| {
        // file_name() is None for `.`/`..`-shaped candidates; the stat walk
        // could never match those against a listing either.
        if let Some(file_name) = candidate.file_name() {
            let listing_key = file_name.to_string_lossy().into_owned();
            let fold_key = listing_key.to_ascii_lowercase();
            probes.push(ListedCandidate {
                listing_key,
                fold_key,
                file: candidate.to_path_buf(),
            });
        }
    };
    if dotted {
        push(base);
    }
    for ext in extensions {
        push(&base.with_extension(ext));
    }
    if !dotted {
        push(base);
    }
    probes
}

/// The per-fingerprint PATH-scan scaffold (rubash#159): the split and
/// translated PATH directories plus the parsed PATHEXT order, built on the
/// first use after a fingerprint change and remembered for its life.
/// `cache` must be the locked lookup cache; a fingerprint mismatch resets
/// it first, same as the walk's own entry check.
#[cfg(not(unix))]
// nested aggregate named by its use sites; an alias would only restate it
#[allow(clippy::type_complexity)]
fn path_scan_scaffold<S: BuildHasher>(
    cache: &mut CommandLookupCache,
    env_vars: &HashMap<String, String, S>,
    fingerprint: &str,
) -> (Arc<Vec<PathBuf>>, Arc<Vec<String>>, Arc<Vec<bool>>) {
    if cache.fingerprint != fingerprint {
        cache.reset(fingerprint.to_string());
    }
    let (dirs, dot_elements) = match (cache.path_dirs.as_ref(), cache.path_dot_elements.as_ref()) {
        (Some(dirs), Some(dot_elements)) => (Arc::clone(dirs), Arc::clone(dot_elements)),
        _ => {
            let mut dot_elements = Vec::new();
            let dirs =
                split_shell_path(env_vars.get("PATH").map(String::as_str).unwrap_or_default())
                    .into_iter()
                    .map(|dir| {
                        // rubash#3826: GNU findcmd.c:544 — expand a `~`-leading
                        // PATH element at lookup time (unless POSIX mode).
                        let dir = expand_path_element_tilde(&dir, env_vars);
                        // findcmd.c:550-551 is keyed on the element SPELLING
                        // beginning with `.`, read before the element is joined
                        // and anchored (rubash#3551).
                        dot_elements.push(dir.starts_with('.'));
                        // rubash#3104: fold a raw-byte pair in the element
                        // before the listing scan, like the unix walk; on
                        // Windows the folded string is already the WTF-8
                        // path spelling, so no byte conversion applies.
                        let folded =
                            crate::executor::substitution_metadata::fold_literal_char_escapes(&dir);
                        anchor_at_session_cwd(shell_path_to_windows(&folded, env_vars), env_vars)
                    })
                    .collect::<Vec<_>>();
            let dirs = Arc::new(dirs);
            let dot_elements = Arc::new(dot_elements);
            cache.path_dirs = Some(Arc::clone(&dirs));
            cache.path_dot_elements = Some(Arc::clone(&dot_elements));
            (dirs, dot_elements)
        }
    };
    let extensions = match cache.path_extensions.as_ref() {
        Some(extensions) => Arc::clone(extensions),
        None => {
            let extensions = Arc::new(executable_extensions(env_vars));
            cache.path_extensions = Some(Arc::clone(&extensions));
            extensions
        }
    };
    (dirs, extensions, dot_elements)
}

/// Merged Windows PATH scan (rubash#159). Mirrors the walk shape of GNU
/// findcmd.c:623 find_user_command_in_path (first match wins, PATH order
/// preserved, per-directory extension order from executable_candidate),
/// but consults the per-fingerprint scan scaffold and the cached
/// directory listings under one lock. A hit is answered from the listing
/// alone (plus the is_file confirm); a miss is never concluded from the
/// listing — it is confirmed by direct candidate probes (rubash#392), so
/// the only cost a warm lookup pays is the listing check itself.
#[cfg(not(unix))]
fn find_in_path_via_listings<S: BuildHasher>(
    name: &str,
    env_vars: &HashMap<String, String, S>,
    fingerprint: &str,
) -> Option<PathBuf> {
    // findcmd.c:632 resets dot_found_in_search at walk entry;
    // findcmd.c:550-551 then sets it whenever an element beginning with
    // `.` resolves to the session cwd — including the element the hit
    // lands in. The verdict rides the session's dot_found side channel
    // for the next phash_insert (rubash#3551, Windows listing face).
    let mut dot_found = false;
    let result = find_in_path_via_listings_inner(name, env_vars, fingerprint, &mut dot_found);
    set_dot_found_in_search(env_vars, dot_found);
    result
}

#[cfg(not(unix))]
fn find_in_path_via_listings_inner<S: BuildHasher>(
    name: &str,
    env_vars: &HashMap<String, String, S>,
    fingerprint: &str,
    dot_found: &mut bool,
) -> Option<PathBuf> {
    let scope = session_scope(env_vars);
    let mut stores = command_lookup_stores();
    let cache = session_lookup_slice(&mut stores, &scope);
    let (dirs, extensions, dot_elements) = path_scan_scaffold(cache, env_vars, fingerprint);
    // Candidate spellings are per-NAME, not per-directory (GNU passes the
    // same NAME through the whole walk); derive them once so a miss costs
    // one contains() per PATH entry per PATHEXT candidate and no
    // allocation at all.
    let candidates = listed_candidates(name, &extensions);
    for attempt in 0..2 {
        for (index, dir) in dirs.iter().enumerate() {
            // findcmd.c:550-551: a `.`-spelled element that resolves to
            // the session cwd sets dot_found_in_search, examined in PATH
            // order before the hit test below (rubash#3551).
            if !*dot_found && dot_elements[index] && path_element_is_session_cwd(dir, env_vars) {
                *dot_found = true;
            }
            let listing = cached_dir_listing(cache, dir);
            for candidate in &candidates {
                // rubash#799 relaxed by rubash#1283: within one directory a
                // byte-equal listing hit (arm above) wins; this fold arm
                // admits the volume's ASCII case-folding on BOTH the stem
                // (System32 ships PING.EXE/NETSTAT.EXE/TRACERT.EXE — a
                // lowercase `ping` must reach them) and the appended
                // extension. The exact set answers with the candidate's own
                // spelling, so a same-directory `ping.exe` still beats a
                // `PING.EXE` fold. Extensionless candidates carry no
                // extension for the OS to fold, so they never enter the
                // fold arm — that arm must not become a whole-name fold
                // past the stem (`dir/foo bar` never matches `foo`).
                if listing.exact.contains(candidate.listing_key.as_str()) {
                    // The listing only proves the NAME exists; confirm the stat
                    // walk's exact semantics for directories and dangling symlinks.
                    let path = dir.join(&candidate.file);
                    if path.is_file() {
                        return Some(path);
                    }
                    continue;
                }
                if candidate.file.extension().is_some() {
                    if let Some(disk) = listing.fold.get(candidate.fold_key.as_str()) {
                        if listing_stem_ci_extension_ci(disk, &candidate.file) {
                            let path = dir.join(disk);
                            if path.is_file() {
                                return Some(path);
                            }
                        }
                    }
                }
            }
        }
        // rubash#392: before concluding a miss, stat every candidate name
        // directly — a probe hit means that directory's listing is stale,
        // so re-read it and re-walk once against fresh listings. The wpm
        // unlink+create window (WinuxCmd#1188/#1206) is exactly "the file
        // appeared inside an already-listed directory", and no Windows
        // timestamp oracle can prove a directory's entry set did not move
        // (directory mtime has coarse granularity and lazy flushes — the
        // mtime-stamp version of this check kept answering "absent" for a
        // file created inside the same timestamp tick). The probes are
        // GNU's own miss semantics: findcmd.c:623-697
        // find_user_command_in_path -> find_in_path_element -> file_status
        // (findcmd.c:113) stats NAME under each PATH element on every
        // unhashed lookup, so the negative answer always comes from the
        // filesystem, never from a cache. Hits return from the listing
        // scan above and never pay the probe grid.
        if attempt == 0 && confirm_listing_miss(cache, &dirs, &candidates).moved {
            continue;
        }
        break;
    }
    None
}

/// The fold arm's match predicate (rubash#799, stem relaxed by rubash#1283):
/// the on-disk name `disk` matches the candidate when the STEM compares
/// ASCII-case-insensitively (the Windows namespace folds case: System32
/// ships `PING.EXE` / `NETSTAT.EXE` / `TRACERT.EXE` / `HOSTNAME.EXE`, and a
/// lowercase invocation must reach them) and the appended EXTENSION differs
/// by ASCII case at most (`R` still runs an on-disk `R.EXE`). Byte-equal
/// candidates never reach this arm — the exact arm above already answered.
/// `candidate` must carry an extension — the caller gates that.
#[cfg(not(unix))]
fn listing_stem_ci_extension_ci(disk: &str, candidate: &Path) -> bool {
    let Some(stem) = candidate.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let Some(ext) = candidate.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let Some(rest) = strip_prefix_ascii_ci(disk, stem) else {
        return false;
    };
    match rest.strip_prefix('.') {
        Some(disk_ext) => disk_ext.eq_ignore_ascii_case(ext),
        None => false,
    }
}

/// ASCII-case-insensitive prefix strip. `get` keeps multi-byte boundaries
/// safe: a prefix length that would slice mid-char yields `None` and the
/// fold simply misses (non-ASCII names never fold — #799's domain is the
/// ASCII command namespace).
#[cfg(not(unix))]
fn strip_prefix_ascii_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    if head.eq_ignore_ascii_case(prefix) {
        Some(&text[prefix.len()..])
    } else {
        None
    }
}

/// What the rubash#392 probe grid learned about a would-be miss.
#[cfg(not(unix))]
struct MissProbe {
    /// At least one candidate spelling stat'ed present under a consulted
    /// PATH dir — the filesystem holds a file the listings claim absent.
    /// Unlike `moved`, this stays true on every later probe of the same
    /// name while the file exists, so it is the staleness oracle for a
    /// memoized miss (rubash#1723).
    hit: bool,
    /// At least one probed dir's re-read listing differed from the cached
    /// listing (and the fresh one was swapped in) — the listing scan's
    /// signal to re-walk exactly once.
    moved: bool,
}

/// Ground-truth confirmation for a would-be miss (rubash#392): stat each
/// candidate spelling under every consulted directory — the same probes
/// GNU's find_in_path_element -> file_status walk performs — and re-read
/// the listing of any directory where a probe hits. The probe is only a
/// staleness signal, never a match: the filesystem folds case behind the
/// command name's back (`dir/r.exe` stats true for on-disk `R.exe`), so the
/// rescan re-applies the listing contract (rubash#799 case policy as
/// relaxed by #1283) on the fresh
/// listing. A probe hit on a listing that turns out identical costs the
/// re-read but no rescan (the stale-miss name stays stale until the
/// listing moves). When a
/// listing actually moved, the dispatcher-probe outcomes ride the same
/// directories — a `wpm` install that adds a link can also flip a
/// `winuxcmd help NAME` answer — so they are cleared with it. Cost: PATH
/// entries x PATHEXT candidates stats, miss path only; hits never reach
/// this.
#[cfg(not(unix))]
fn confirm_listing_miss(
    cache: &mut CommandLookupCache,
    dirs: &[PathBuf],
    candidates: &[ListedCandidate],
) -> MissProbe {
    let mut probe = MissProbe {
        hit: false,
        moved: false,
    };
    for dir in dirs {
        if candidates
            .iter()
            .any(|candidate| dir.join(&candidate.file).is_file())
        {
            probe.hit = true;
            let fresh = read_dir_listing(dir);
            // `fold` is derived from `exact` but its per-key winner follows
            // enumeration order, so compare both — a case-distinct rename
            // on a case-sensitive directory can move `fold` while `exact`
            // stands.
            let moved = match cache.listings.get(dir) {
                Some(cached) => cached.exact != fresh.exact || cached.fold != fresh.fold,
                None => true,
            };
            if moved {
                probe.moved = true;
                cache.listings.insert(dir.clone(), Arc::new(fresh));
            }
        }
    }
    if probe.moved {
        cache.probes.clear();
    }
    probe
}

/// The memoized-miss gate (rubash#1723): GNU keeps no negative command
/// cache — findcmd.c:348-380 search_for_command re-stats even positively
/// hashed entries on every lookup, and findcmd.c:623-697
/// find_user_command_in_path re-walks $PATH for every unhashed name — so
/// a remembered miss may be served only after the filesystem re-confirms
/// the absence. Runs the rubash#392 probe grid (every candidate spelling
/// stat'ed under every PATH dir); a hit means the command appeared
/// mid-session (the `wpm` unlink+create window) and the memo is stale.
/// Bounded cost per repeated miss: one stat grid, no directory re-reads
/// unless a probe lands.
#[cfg(not(unix))]
fn memoized_miss_still_absent<S: BuildHasher>(
    cache: &mut CommandLookupCache,
    name: &str,
    env_vars: &HashMap<String, String, S>,
    fingerprint: &str,
) -> bool {
    let (dirs, extensions, _dot_elements) = path_scan_scaffold(cache, env_vars, fingerprint);
    let candidates = listed_candidates(name, &extensions);
    !confirm_listing_miss(cache, &dirs, &candidates).hit
}

/// Unix arm of the memoized-miss gate: there is no listing cache to
/// revalidate, so the probe is GNU's own per-element existence check —
/// `dir.join(name)` stat'ed under every PATH element, the same walk
/// findcmd.c:623-697 performs (the real lookup then applies the
/// executable/directory tiers on a hit).
#[cfg(unix)]
fn memoized_miss_still_absent<S: BuildHasher>(
    _cache: &mut CommandLookupCache,
    name: &str,
    env_vars: &HashMap<String, String, S>,
    _fingerprint: &str,
) -> bool {
    // rubash#3826: the probe must expand a `~`-leading element exactly
    // like the walk does, or a memoized miss would be served for a
    // command that is findable via the expanded element.
    !split_shell_path(env_vars.get("PATH").map(String::as_str).unwrap_or_default())
        .iter()
        .any(|dir| {
            let dir = expand_path_element_tilde(dir, env_vars);
            shell_path_to_windows(&dir, env_vars).join(name).is_file()
        })
}

fn find_user_command_uncached<S: BuildHasher>(
    name: &str,
    env_vars: &HashMap<String, String, S>,
    #[cfg_attr(unix, allow(unused_variables))] fingerprint: &str,
    #[cfg_attr(not(unix), allow(unused_variables))] name_had_transport: bool,
) -> Option<PathBuf> {
    if has_path_separator(name) {
        // `/bin/bash` / `/usr/bin/bash` normally resolve to the literal
        // file (execve semantics). The substitute chain below (explicit
        // compatible-shell env, then a PATH search for `bash`)
        // is the Windows fixture: hosts without /bin need SOME bash to
        // satisfy suite shebangs. On unix the chain would invert lookup
        // priority — e.g. on macOS a homebrew bash at the front of PATH
        // would shadow the real /bin/bash that the word names — so unix
        // takes the literal probe directly (GNU findcmd.c:383-385:
        // absolute_program => savestring(pathname), no PATH walk; WSL
        // probe: PATH=<fakebash>:$PATH /bin/bash runs the real shell).
        #[cfg(windows)]
        if is_standard_unix_bash_path(name) {
            if let Some(found) = configured_compatible_shell(env_vars) {
                return Some(found);
            }
            if let Some(found) = find_user_command("bash", env_vars) {
                return Some(found);
            }
        }
        let candidate = anchor_at_session_cwd(shell_path_to_windows(name, env_vars), env_vars);
        if let Some(found) = executable_candidate(&candidate, env_vars) {
            return Some(found);
        }
        #[cfg(windows)]
        if let Some(found) = find_winuxcmd_absolute_command(name, env_vars) {
            return Some(found);
        }
        // `/bin/X` and `/usr/bin/X` name commands from the system tool
        // namespace, which has no Windows filesystem location when no
        // shell root is configured. Resolve the basename through PATH —
        // the Windows equivalent of that namespace (Git usr/bin, WinuxCmd
        // links, the suite's own fixture dir). Suites spawning `/bin/sh`,
        // `/bin/cat`, `/bin/echo` etc. then exercise real subprocess
        // semantics instead of "command not found". Names that must stay
        // unresolvable (zsh/ksh/csh, /bin/qux, /etc/...) simply miss on
        // PATH as well, preserving the 127 result.
        //
        // Unix gate (E6): GNU findcmd.c:383-385 makes a slash-bearing name
        // an absolute_program — `command = savestring (pathname)` with no
        // PATH walk — so a missing /bin/X must stay not-found (127), never
        // re-resolved by basename.
        #[cfg(windows)]
        if let Some(base) = unix_bin_basename(name) {
            if let Some(found) = find_user_command(base, env_vars) {
                return Some(found);
            }
        }
        return None;
    }

    // GNU findcmd.c:623 find_user_command_in_path walks with
    // FS_EXEC_PREFERRED|FS_NODIRS: an executable regular file returns
    // immediately (findcmd.c:580-586); an existing-but-not-executable one is
    // remembered as file_to_lose_on (findcmd.c:591) and returned after the
    // walk only if no executable ever matched (findcmd.c:695) -- the caller
    // then attempts the exec and fails with EACCES ("Permission denied",
    // 126), not not-found (127). Windows has no execute bit, so the
    // preference tier collapses to the first-existing-file behavior.
    #[cfg(unix)]
    if let Some((found, _as_written)) = find_in_path_walk_unix(name, env_vars, name_had_transport) {
        return Some(found);
    }
    // rubash#159: the Windows branch replaces GNU's per-element
    // find_in_path_element -> file_status (findcmd.c:113) stat walk with a
    // merged per-directory listing scan: one read_dir per PATH directory,
    // cached per fingerprint, instead of one stat per PATH directory x
    // PATHEXT extension.
    #[cfg(not(unix))]
    if let Some(found) = find_in_path_via_listings(name, env_vars, fingerprint) {
        return Some(found);
    }

    // A workspace may expose WinuxCmd as one dispatcher executable instead of
    // one wrapper per command.  Ask the dispatcher whether it owns the name
    // before returning it; unknown names must retain Bash's 127 behavior.
    // rubash#588: this out-of-band namespace stands in for GNU's startup
    // default PATH (variables.c:550 set_if_not) and answers only while PATH
    // is still the value this process imported — a shell-level PATH
    // assignment hands resolution to the script, and find_user_command_in_path
    // (findcmd.c:623-697) answers from the walk alone: directories that
    // resolve nothing yield 127, never a fixture lookup.
    #[cfg(windows)]
    if !path_is_user_owned(env_vars) {
        if let Some(dispatcher) = find_winuxcmd_dispatcher(env_vars) {
            if winuxcmd_has_command_cached(&dispatcher, name, env_vars) {
                return Some(dispatcher);
            }
        }
    }

    None
}

/// GNU findcmd.c:544 `find_in_path_element`: a PATH element starting
/// with `~` is tilde-expanded at lookup time — `xpath =
/// (posixly_correct == 0 && *path == '~') ? bash_tilde_expand (path, 0)
/// : path`. The expansion happens per element, inside the walk, so
/// `command -v` / `hash -t` print the expanded path (rubash#3826).
/// The `~` is NOT expanded when PATH is assigned (that is the
/// assignment layer's business) and NOT in POSIX mode
/// (`posixly_correct == 0` gate). Reuses the assignment-layer tilde
/// helper: `~`/`~/...` via $HOME, `~+`/`~-`/`~N` via the dirstack,
/// `~user[/rest]` via getpwnam; an unresolvable user stays verbatim.
pub(crate) fn expand_path_element_tilde<S: BuildHasher>(
    dir: &str,
    env_vars: &HashMap<String, String, S>,
) -> String {
    if !dir.starts_with('~') {
        return dir.to_string();
    }
    if crate::builtins::set::shell_option_enabled(env_vars, "posix") {
        return dir.to_string();
    }
    crate::expand::tilde::tilde::expand_tilde_segment(dir, env_vars)
}

/// The unix PATH-element walk behind `find_user_command_uncached`,
/// returning the winning candidate in two forms: the session-cwd-anchored
/// path the executor opens/spawns, and the as-written join of the PATH
/// element and the name. GNU's walk builds ONE string — `full_path =
/// sh_makepath (xpath, name, 0)` in find_in_path_element (findcmd.c,
/// called from find_user_command_in_path, findcmd.c:623) — with the
/// element verbatim as written, and that single string is what gets
/// executed AND recorded (push_source / $0 / diagnostics). rubash anchors
/// a copy for its filesystem probes and child spawns (the session cwd is
/// not always the process cwd), but the recorded name must be the join
/// itself: for a relative element GNU records `./name`, `sub/name`, never
/// the anchored absolute form (rubash#2317; absolute elements anchor to
/// themselves, so the two forms coincide there — the #2302 behavior).
#[cfg(unix)]
fn find_in_path_walk_unix<S: BuildHasher>(
    name: &str,
    env_vars: &HashMap<String, String, S>,
    name_had_transport: bool,
) -> Option<(PathBuf, String)> {
    // findcmd.c:632 resets dot_found_in_search at walk entry;
    // findcmd.c:550-551 then sets it whenever an element beginning
    // with `.` resolves to the current directory — including the
    // element the hit lands in. The verdict rides the session's
    // dot_found side channel for the next phash_insert (rubash#3551).
    let mut dot_found = false;
    let result = find_in_path_walk_unix_inner(name, env_vars, name_had_transport, &mut dot_found);
    set_dot_found_in_search(env_vars, dot_found);
    result
}

#[cfg(unix)]
fn find_in_path_walk_unix_inner<S: BuildHasher>(
    name: &str,
    env_vars: &HashMap<String, String, S>,
    name_had_transport: bool,
    dot_found: &mut bool,
) -> Option<(PathBuf, String)> {
    let mut file_to_lose_on: Option<(PathBuf, String)> = None;
    for dir in split_shell_path(env_vars.get("PATH").map(String::as_str).unwrap_or_default()) {
        // rubash#3826: GNU findcmd.c:544 — expand a `~`-leading PATH
        // element at lookup time (unless POSIX mode), before the
        // fold/probe, so the element the walk joins is the expanded
        // home path.
        let dir = expand_path_element_tilde(&dir, env_vars);
        // rubash#3104: a PATH element carrying a raw-byte pair must be
        // folded before the probe — GNU findcmd.c:623 walks with the
        // element bytes verbatim, and the unfolded pair spelling never
        // matches the on-disk byte name. Each side converts to
        // filesystem bytes only when it carried transport, so a folded
        // byte char (e.g. 0x9C) probes as its raw byte while a genuine
        // UTF-8 char in the other component keeps its UTF-8 bytes.
        let dir_had_transport = crate::executor::markers::contains_decodable_transport(&dir);
        let folded_dir = crate::executor::substitution_metadata::fold_literal_char_escapes(&dir);
        let dir_normalized = shell_path_to_windows(&folded_dir, env_vars);
        let dir_display = dir_normalized.to_string_lossy().into_owned();
        let dir_fs = if dir_had_transport {
            path_buf_from_folded_name(&dir_display)
        } else {
            dir_normalized
        };
        let name_fs = if name_had_transport {
            path_buf_from_folded_name(name)
        } else {
            PathBuf::from(name)
        };
        let joined = dir_fs.join(name_fs);
        // The as-written join stays the folded string spelling (what
        // `type` prints and $0 records); only the probe path is bytes.
        let as_written = if dir_had_transport || name_had_transport {
            if dir_display.is_empty() {
                name.to_string()
            } else {
                format!(
                    "{}/{name}",
                    dir_display
                        .strip_suffix('/')
                        .unwrap_or(dir_display.as_str())
                )
            }
        } else {
            joined.to_string_lossy().into_owned()
        };
        let candidate = anchor_at_session_cwd(joined, env_vars);
        // findcmd.c:550-551: an element beginning with `.` that resolves
        // to the session cwd sets dot_found_in_search, examined in PATH
        // order before the hit test below.
        if !*dot_found && dir.starts_with('.') {
            let anchored_dir = anchor_at_session_cwd(dir_fs.clone(), env_vars);
            if path_element_is_session_cwd(&anchored_dir, env_vars) {
                *dot_found = true;
            }
        }
        if !candidate.is_file() {
            continue;
        }
        if file_is_executable(&candidate) {
            return Some((candidate, as_written));
        }
        if file_to_lose_on.is_none() {
            file_to_lose_on = Some((candidate, as_written));
        }
    }
    file_to_lose_on
}

/// findcmd.c:550-551 `same_file(".", xpath)` — whether a `.`-leading PATH
/// element resolves to the session's current directory (device+inode
/// equality, canonicalized here). Both faces need it: the unix stat walk
/// and the Windows listing walk record the same CHKDOT verdict
/// (rubash#3551).
fn path_element_is_session_cwd<S: BuildHasher>(
    anchored_dir: &Path,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    let cwd = anchor_at_session_cwd(PathBuf::from("."), env_vars);
    match (
        std::fs::canonicalize(&cwd),
        std::fs::canonicalize(anchored_dir),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// rubash#2317: the name a PATH search RECORDS for `name` — the as-written
/// `<elem>/<name>` join of the winning element (see find_in_path_walk_unix).
/// This is the reader name GNU seeds from a search: BASH_SOURCE via
/// push_source (shell.c:1640, with the program face's filename replaced by
/// the find at shell.c:1595-1597) and, on the command face, $0 itself
/// (execute_cmd.c:6237-6260). A name carrying a path separator is never
/// PATH-searched (findcmd.c:385), so it has no recorded join: None.
/// On non-unix the walk's recorded form is the resolved path's existing
/// rendering (the #2302 status quo; Windows display forms are the
/// Windows-runner surface).
pub fn find_user_command_as_written<S: BuildHasher>(
    name: &str,
    env_vars: &HashMap<String, String, S>,
) -> Option<String> {
    // Folded like find_user_command (rubash#3076): the recorded join
    // names the raw file, never the stored pair.
    #[cfg_attr(not(unix), allow(unused_variables))]
    let name_had_transport = crate::executor::markers::contains_decodable_transport(name);
    let folded_name = crate::executor::substitution_metadata::fold_literal_char_escapes(name);
    let name = folded_name.as_str();
    if name.is_empty() || has_path_separator(name) {
        return None;
    }
    #[cfg(unix)]
    {
        find_in_path_walk_unix(name, env_vars, name_had_transport).map(|(_, as_written)| as_written)
    }
    #[cfg(not(unix))]
    {
        find_user_command(name, env_vars).map(|found| found.to_string_lossy().into_owned())
    }
}

/// rubash#2378: the execve filename for a resolved `program` — the
/// as-written PATH-element join (`find_user_command_as_written`) when
/// anchoring that join at the session cwd lands on exactly `program`,
/// i.e. the search itself produced this file. A hash-table hit or any
/// other resolution whose recorded name differs anchors differently
/// and keeps the anchored path (None). A join without a `/` (an empty
/// PATH element's bare name) also keeps the anchored path: std would
/// re-run its own PATH search on a slash-less program name, in the
/// wrong environment.
#[cfg(unix)]
pub(crate) fn exec_name_for_program<S: BuildHasher>(
    name: &str,
    program: &Path,
    env_vars: &HashMap<String, String, S>,
) -> Option<String> {
    let as_written = find_user_command_as_written(name, env_vars)?;
    if !as_written.contains('/') {
        return None;
    }
    let anchored = anchor_at_session_cwd(PathBuf::from(&as_written), env_vars);
    (anchored == program).then_some(as_written)
}

/// rubash#2696: the spelling a PATH resolution of `name` to `program`
/// RECORDS in the hash table. GNU's walk builds ONE string — the
/// as-written `<elem>/<name>` join (findcmd.c sh_makepath) — and that
/// single string is what phash_insert records, what `hash` and `type`
/// print, and what shell_execve later executes verbatim. When the
/// as-written join anchors (at the session cwd) onto exactly
/// `program`, the search itself produced this file, so the join is
/// the recorded spelling; the anchored absolute display would lose a
/// relative element (`./rel1` recorded as `/cwd/./rel1/foo`) and with
/// it the post-cd verbatim-exec behavior. Any resolution the walk did
/// not itself produce (a hash-table re-record, an emulated stand-in
/// whose program came from elsewhere) keeps the anchored display
/// form. Non-unix keeps the existing rendering (the #2302/#2317
/// status quo for Windows display forms).
pub(crate) fn recorded_resolution_spelling<S: BuildHasher>(
    #[cfg_attr(not(unix), allow(unused_variables))] name: &str,
    program: &Path,
    #[cfg_attr(not(unix), allow(unused_variables))] env_vars: &HashMap<String, String, S>,
) -> String {
    #[cfg(unix)]
    {
        if let Some(as_written) = find_user_command_as_written(name, env_vars) {
            if as_written.contains('/') {
                let anchored = anchor_at_session_cwd(PathBuf::from(&as_written), env_vars);
                if anchored == program {
                    return as_written;
                }
            }
        }
    }
    super::execution_misc::shell_display_path(&program.to_string_lossy().replace('\\', "/"))
}

/// niubash#993 S7: Git Bash/MSYS describe display drops the `.exe`
/// probe suffix — `command -v cat` prints `/usr/bin/cat` for the
/// `cat.exe` body (the POSIX layer resolves `name` -> `name.exe`
/// transparently, so the as-written `<elem>/<name>` join
/// findcmd.c:553 sh_makepath builds never carries the suffix).
/// Applies only when the resolved display literally names
/// `<elem>/<name>.exe`: a name the user typed with the suffix keeps
/// it (`command -v cat.exe` -> `.../cat.exe`), and non-.exe bodies
/// (`foo.bat`) keep their real filename — Git Bash does not probe
/// them for a bare name at all. Display-only: the stored/executed
/// resolution keeps the real filename. Unconditional: the unix walk
/// never produces a `name.exe` hit for a bare `name`, so the helper
/// is inert off Windows by construction.
pub(crate) fn drop_exe_probe_suffix(name: &str, display: String) -> String {
    let name_bytes = name.as_bytes();
    if name_bytes.len() >= 4 && name_bytes[name_bytes.len() - 4..].eq_ignore_ascii_case(b".exe") {
        return display;
    }
    let tail = format!("{name}.exe");
    let disp = display.as_bytes();
    if disp.len() > tail.len()
        && disp[disp.len() - tail.len()..].eq_ignore_ascii_case(tail.as_bytes())
        && matches!(disp[disp.len() - tail.len() - 1], b'/' | b'\\')
    {
        let mut display = display;
        display.truncate(display.len() - 4);
        display
    } else {
        display
    }
}

/// rubash#2442: the one filename-resolution funnel every external
/// spawn route passes through. GNU has exactly one resolution point
/// per disk command — execute_disk_command's `search_for_command`
/// call (execute_cmd.c:5810) — and its result is the execve filename
/// for EVERY spawn shape: pipeline members reach the same function
/// (execute_cmd.c:2620 routes each element through
/// execute_simple_command), as do command-substitution, background
/// and coproc children, and shell_execve (execute_cmd.c:6133) hands
/// that string to execve unchanged. A name carrying a slash is never
/// searched (findcmd.c:385-387 `absolute_program => savestring
/// (pathname)`), so the typed word itself is the filename; a
/// slash-less name takes the PATH-search join when that join anchors
/// to the resolved program ([`exec_name_for_program`]). Every route
/// below resolves `program` from `name` under `env_vars` and births
/// the child in the session cwd, which is what a relative join
/// resolves against. The exec builtin takes this funnel's name one
/// step further: exec.def:151 resolves through search_for_command, and
/// exec.def:172 then rebinds that word with `full_pathname` before
/// shell_execve (exec.def:231), so its filename is the funnel's word
/// made absolute against the cwd with one leading `./` removed
/// (builtins/exec.rs full_pathname, rubash#3316).
#[cfg(unix)]
pub(crate) fn spawn_exec_name<S: BuildHasher>(
    name: &str,
    program: &Path,
    env_vars: &HashMap<String, String, S>,
) -> Option<String> {
    if name.contains('/') {
        // The typed word IS the execve filename (findcmd.c:385-387):
        // fold a stored E400 pair to the raw char, or the child spawn
        // aims at a file that does not exist (rubash#3076).
        Some(crate::executor::substitution_metadata::fold_literal_char_escapes(name))
    } else {
        exec_name_for_program(name, program, env_vars)
    }
}

#[cfg(not(unix))]
pub(crate) fn spawn_exec_name<S: BuildHasher>(
    _name: &str,
    _program: &Path,
    _env_vars: &HashMap<String, String, S>,
) -> Option<String> {
    None
}

pub fn standard_path<S: BuildHasher>(_env_vars: &HashMap<String, String, S>) -> String {
    if cfg!(windows) {
        if configured_shell_root(_env_vars).is_some() {
            return "/usr/local/bin:/usr/bin:/bin".to_string();
        }
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut dirs = vec![
            PathBuf::from(r"C:\Windows\System32"),
            PathBuf::from(r"C:\Windows"),
        ];
        // command.def: `command -p` must guarantee a PATH that finds the
        // standard utilities (confstr _CS_PATH). Windows has no system
        // POSIX bin directory — the standard utilities live wherever the
        // host keeps its toolset (Git usr/bin, WinuxCmd links), discovered
        // from the real PATH as the first directory holding a full set.
        #[cfg(windows)]
        if let Some(dir) = windows_posix_tools_dir(_env_vars) {
            dirs.push(dir);
        }
        return dirs
            .into_iter()
            .map(|path| path.to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join(";");
    }

    // GNU general.c:1414 conf_standard_path(): try confstr(_CS_PATH) — the
    // POSIX.2 value "guaranteed to find all of the standard utilities"
    // (WSL glibc: /bin:/usr/bin, so `command -p -v ls` finds /bin/ls) —
    // and fall back to STANDARD_UTILS_PATH from config-top.h:70-73 when
    // confstr reports nothing. findcmd.c:391 feeds exactly this string to
    // find_user_command_in_path for CMDSRCH_STDPATH lookups.
    // bionic (android) has no confstr(), so it skips straight to the
    // STANDARD_UTILS_PATH fallback.
    #[cfg(all(unix, not(target_os = "android")))]
    {
        if let Some(path) = confstr_cs_path() {
            return path;
        }
        "/bin:/usr/bin:/sbin:/usr/sbin".to_string()
    }

    #[cfg(all(unix, target_os = "android"))]
    {
        // GNU-on-Android has no confstr(); Termux bash resolves `command -p`
        // against the Termux prefix, not /bin (probed GNU 5.3.20:
        // `command -p` finds $PREFIX/bin tools like ls/sh/python3, but NOT
        // /bin/getconf or /system/bin/toybox — rubash#1172; and a clean
        // `env -i` shell reports PATH=$PREFIX/bin:.). Mirror that exactly:
        // $PREFIX/bin plus trailing dot when the environment provides
        // PREFIX, else the generic fallback (better than nothing on
        // non-Termux bionic).
        if let Some(prefix) = _env_vars.get("PREFIX").filter(|prefix| !prefix.is_empty()) {
            return format!("{prefix}/bin:.");
        }
        "/bin:/usr/bin:/sbin:/usr/sbin".to_string()
    }

    // Non-windows, non-unix target of last resort (none today).
    #[cfg(not(unix))]
    "/usr/local/bin:/usr/bin:/bin".to_string()
}

/// confstr(_CS_PATH) ported from general.c:1419-1430 conf_standard_path():
/// first call sizes the buffer, second fills it (NUL included in the
/// returned length). len == 0 means "no value" and selects the
/// STANDARD_UTILS_PATH fallback, matching GNU's `len > 0` guard.
// bionic (android) has no confstr(); the caller's STANDARD_UTILS_PATH
// fallback covers it.
#[cfg(all(unix, not(target_os = "android")))]
fn confstr_cs_path() -> Option<String> {
    unsafe {
        let len = libc::confstr(libc::_CS_PATH, std::ptr::null_mut(), 0);
        if len == 0 {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        let written = libc::confstr(libc::_CS_PATH, buf.as_mut_ptr().cast(), buf.len());
        if written == 0 {
            return None;
        }
        // confstr NUL-terminates the buffer; take bytes up to the NUL.
        let value = buf.split(|&byte| byte == 0).next().unwrap_or_default();
        let value = String::from_utf8_lossy(value);
        (!value.is_empty()).then(|| value.into_owned())
    }
}

pub fn find_shell<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> Option<PathBuf> {
    if let Some(shell) = configured_compatible_shell(env_vars) {
        return Some(shell);
    }

    if cfg!(windows) {
        return None;
    }

    ["sh", "bash"]
        .into_iter()
        .find_map(|name| find_user_command(name, env_vars))
        .or_else(find_standard_unix_shell)
}

fn configured_compatible_shell<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    let value = env_vars
        .get(COMPATIBLE_SHELL_PATH_ENV)
        .filter(|value| !value.is_empty())?;
    let candidate = shell_path_to_windows(value, env_vars);
    executable_candidate(&candidate, env_vars)
}

pub fn should_run_with_shell(path: &Path) -> bool {
    if cfg!(windows) {
        if matches!(
            path.extension().and_then(|ext| ext.to_str()).map(str::to_ascii_lowercase),
            Some(ext) if matches!(ext.as_str(), "exe" | "com" | "bat" | "cmd")
        ) {
            return false;
        }
        // CreateProcess runs a PE image regardless of its file extension, so
        // an extension-less binary copy (posixexp.tests `cp ${THIS_SH}
        // $TMPDIR/sh`, then `$TMPDIR/sh -c ...`) must still exec directly —
        // mirroring GNU shell_execve, which only reaches the shell fallback
        // when execve itself refuses.
        if path.extension().is_none()
            && std::fs::read(path).is_ok_and(|sample| sample.starts_with(b"MZ"))
        {
            return false;
        }
        return true;
    }
    false
}

/// Mach-O native-image magics (darwin), for the two pre-emptive
/// native-binary classifiers below. This is pure format recognition —
/// whether the image is NATIVE is decided at the call sites by target:
/// only the Darwin kernel execs Mach-O, so on Linux a Mach-O file
/// stays an ENOEXEC candidate and GNU refuses it post-execve as
/// "cannot execute binary file" / 126 (verified against the GNU 5.3
/// oracle on Linux), while on macOS the same file spawns directly
/// (rubash#3510 rework: macOS /bin/sleep is MH_MAGIC_64, and the
/// pre-emptive refusal turned every native macOS spawn into
/// "cannot execute binary file" / 126).
///
/// Thin images, both byte orders: MH_MAGIC_64 (CF FA ED FE /
/// FE ED FA CF, `sizeof(struct mach_header_64)` = 32 bytes) and
/// MH_MAGIC (CE FA ED FE / FE ED FA CE, `sizeof(struct mach_header)` =
/// 28 bytes).
///
/// Fat/universal wrappers: FAT_MAGIC / FAT_CIGAM (CAFEBABE / BEBAFECA,
/// `fat_header` 8 bytes + `nfat_arch * 20` bytes) and FAT_MAGIC_64 /
/// FAT_CIGAM_64 (CAFEBABF / BFBAFECA, `fat_header` 8 bytes +
/// `nfat_arch * 32` bytes). The arch count in bytes 4..8 also
/// disambiguates CAFEBABE from Java class files (major version >= 45).
/// Truncated headers fail validation so XNU's ENOEXEC refusal is
/// preserved (rubash#3625).
///
/// The sniff window is sized for the largest supported fat Mach-O
/// header; at 520 bytes it also covers the 52/64-byte ELF headers
/// validated below. Keep the Mach-O name for the existing internal
/// constant rather than widening the engine's API surface.
pub(crate) const MACHO_SNIFF_BYTES: usize = 8 + 16 * 32;

pub(crate) fn read_exec_sniff_head(file: &mut std::fs::File, buf: &mut [u8]) -> usize {
    use std::io::Read;
    let mut total = 0;
    while total < buf.len() {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    total
}

pub(crate) fn is_macho_binary_magic(head: &[u8]) -> bool {
    if head.len() < 4 {
        return false;
    }
    let magic = [head[0], head[1], head[2], head[3]];
    match magic {
        // Thin 32-bit: MH_MAGIC / MH_CIGAM (`sizeof(struct mach_header)` = 28).
        [0xFE, 0xED, 0xFA, 0xCE] | [0xCE, 0xFA, 0xED, 0xFE] => head.len() >= 28,
        // Thin 64-bit: MH_MAGIC_64 / MH_CIGAM_64 (`sizeof(struct mach_header_64)` = 32).
        [0xFE, 0xED, 0xFA, 0xCF] | [0xCF, 0xFA, 0xED, 0xFE] => head.len() >= 32,
        // Fat 32-bit (20-byte fat_arch) and Fat 64-bit (32-byte fat_arch_64).
        [0xCA, 0xFE, 0xBA, 0xBE]
        | [0xBE, 0xBA, 0xFE, 0xCA]
        | [0xCA, 0xFE, 0xBA, 0xBF]
        | [0xBF, 0xBA, 0xFE, 0xCA] => {
            if head.len() < 8 {
                return false;
            }
            let is_be = magic[0] == 0xCA;
            let arch_size: usize = if magic[3] == 0xBF || magic[0] == 0xBF {
                32
            } else {
                20
            };
            let count_bytes = [head[4], head[5], head[6], head[7]];
            let nfat_arch = if is_be {
                u32::from_be_bytes(count_bytes)
            } else {
                u32::from_le_bytes(count_bytes)
            };
            if !(1..=16).contains(&nfat_arch) {
                return false;
            }
            let Some(required) = (nfat_arch as usize)
                .checked_mul(arch_size)
                .and_then(|n| n.checked_add(8))
            else {
                return false;
            };
            head.len() >= required
        }
        _ => false,
    }
}

/// Structural ELF validator for the pre-exec native-binary classifiers.
///
/// GNU shell_execve (execute_cmd.c:6126-6233) tries execve(2) first and
/// inspects the file only after the kernel answers ENOEXEC; the first-bytes
/// test there is check_binary_file (general.c:738-761), which treats every
/// `\x7fELF` prefix as binary. The pre-spawn question is therefore not that
/// four-byte post-refusal test — it is whether the local kernel would have
/// accepted the ELF image in the first place. Linux fs/binfmt_elf.c
/// load_elf_binary rejects truncated ELF headers, unknown EI_CLASS/EI_DATA,
/// a non-current EI_VERSION, and non-executable e_type values such as ET_REL.
/// Validate exactly that header structure here; e_machine is deliberately
/// not filtered because binfmt_misc/qemu-user can execute valid foreign-arch
/// images.
pub(crate) fn is_elf_binary_magic(head: &[u8]) -> bool {
    if head.len() < 18 || &head[0..4] != b"\x7fELF" {
        return false;
    }
    let min_len = match head[4] {
        1 => 52, // ELFCLASS32: sizeof(Elf32_Ehdr)
        2 => 64, // ELFCLASS64: sizeof(Elf64_Ehdr)
        _ => return false,
    };
    if head.len() < min_len {
        return false;
    }
    let little_endian = match head[5] {
        1 => true,  // ELFDATA2LSB
        2 => false, // ELFDATA2MSB
        _ => return false,
    };
    if head[6] != 1 {
        return false; // EI_VERSION must be EV_CURRENT
    }
    let e_type_bytes = [head[16], head[17]];
    let e_type = if little_endian {
        u16::from_le_bytes(e_type_bytes)
    } else {
        u16::from_be_bytes(e_type_bytes)
    };
    matches!(e_type, 2 | 3) // ET_EXEC or ET_DYN
}

/// Whether `path` is directly exec-able by the kernel (rubash#1035): a file
/// carrying a `#!` interpreter line, an ELF image, or — on macOS only,
/// where the Darwin kernel execs it — a Mach-O image. GNU shell_execve
/// (execute_cmd.c:6126-6233) only reaches the in-process shell-script
/// fallback when execve refuses (ENOEXEC) — a script WITHOUT a hashbang.
/// A direct spawn of such a file does not fail cleanly everywhere: libc's
/// script fallback (glibc/bionic posix_spawn running `/bin/sh`) executes
/// it under the WRONG shell (a no-shebang `./script &` ran under
/// /system/bin/sh, which lacks even `trap -p`). The background direct gate
/// consults this after PATH resolution; anything else keeps the wrapper,
/// whose child provides the ENOEXEC shell-script fallback exactly like the
/// foreground path (execute_enoexec_shell_script, including the "cannot
/// execute binary file" refusal). Unreadable files answer true — the spawn
/// error path below reports those, as today.
pub fn program_execs_directly(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return true;
    };
    let mut prefix = [0u8; MACHO_SNIFF_BYTES];
    // Read until EOF or MACHO_SNIFF_BYTES (not read_exact): a short file
    // must still be judged on its real prefix (e.g. a 7-byte `echo hi`
    // script or a truncated Mach-O header). A file shorter than 4 bytes
    // matches no magic and falls through to the script path, as GNU does
    // (rubash#3510 rework, rubash#3625).
    let n = read_exec_sniff_head(&mut file, &mut prefix);
    let prefix = &prefix[..n];
    prefix.starts_with(b"#!")
        // ELF is native only where execve(2) accepts it. Darwin refuses
        // ELF with ENOEXEC; elsewhere a truncated/invalid header must stay
        // on the ENOEXEC classification path rather than reaching glibc's
        // silent /bin/sh fallback (rubash#3605).
        || (cfg!(not(target_vendor = "apple")) && is_elf_binary_magic(prefix))
        // PE (`MZ`) is native only on Windows; on Unix the kernel refuses
        // it with ENOEXEC (and a shebangless script starting with `MZ` must
        // route through the in-process ENOEXEC fallback rather than glibc's
        // silent `/bin/sh` fallback, symmetric with `is_enoexec_candidate`,
        // rubash#4271).
        || (cfg!(windows) && prefix.starts_with(b"MZ"))
        // Mach-O is native only where the Darwin kernel execs it; on
        // Linux the kernel refuses it with ENOEXEC, so it is not
        // directly exec-able there (rubash#3510 rework).
        || (cfg!(target_os = "macos") && is_macho_binary_magic(prefix))
}

#[cfg(test)]
#[path = "../path_tests.rs"]
mod tests;

/// Windows extended-length ("verbatim") prefixes are an artifact of
/// `std::fs::canonicalize` (`\\?\C:\…`, `\\?\UNC\server\share\…`).
/// GNU's physical path always comes from getcwd after a real chdir
/// (builtins/common.c:592 `get_working_directory`; builtins/cd.def:146
/// bindpwd, cd.def:486 pwd) and getcwd never reports the verbatim
/// form. The G-02 session-cwd probes (cd/pushd/popd) replaced
/// chdir+getcwd with canonicalize, so a probe result must be returned
/// to the getcwd form here, or every consumer of the physical path —
/// the session cwd field, `pwd -P`, cd -P's $PWD — leaks `//?/…`
/// (unixwin/niubash#659).
pub(crate) fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    if !cfg!(windows) {
        return path.to_path_buf();
    }
    let value = path.to_string_lossy();
    if let Some(rest) = value.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = value.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

/// `canonicalize` for the session-cwd probes: the same resolution and
/// the same OS error codes chdir reported, with the result in the
/// plain native form getcwd would have reported (see
/// `strip_verbatim_prefix`).
pub(crate) fn canonicalize_native(path: &Path) -> io::Result<PathBuf> {
    path.canonicalize()
        .map(|resolved| strip_verbatim_prefix(&resolved))
}

/// Whether the kernel would let this process search (chdir into)
/// `path`: access(2) X_OK on a directory. The sibling of
/// `file_is_executable` below, for directories instead of files —
/// the same real-uid access(2) GNU's findcmd.c file_status uses
/// (rubash#3788).
///
/// Unix-only semantics: Windows has no unix permission-bit
/// semantics, so every directory qualifies there.
#[cfg(unix)]
pub(crate) fn directory_has_search_permission(path: &Path) -> bool {
    let Ok(cpath) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
        return false;
    };
    // SAFETY: access(2) with a NUL-terminated path.
    unsafe { libc::access(cpath.as_ptr(), libc::X_OK) == 0 }
}

#[cfg(not(unix))]
pub(crate) fn directory_has_search_permission(_path: &Path) -> bool {
    true
}

/// The error chdir would have reported for a target that exists but
/// is not a directory (ENOTDIR / ERROR_DIRECTORY), in a form
/// `posix_errors::message` renders as "Not a directory".
fn not_a_directory_error() -> io::Error {
    #[cfg(windows)]
    {
        io::Error::from_raw_os_error(267)
    }
    #[cfg(not(windows))]
    {
        io::Error::from_raw_os_error(20)
    }
}

/// The error chdir would have reported for a target the process may
/// not search (EACCES / ERROR_ACCESS_DENIED), in a form
/// `posix_errors::message` renders as "Permission denied".
fn search_denied_error() -> io::Error {
    #[cfg(windows)]
    {
        io::Error::from_raw_os_error(5)
    }
    #[cfg(not(windows))]
    {
        io::Error::from_raw_os_error(libc::EACCES)
    }
}

/// Probe a directory the way `chdir(2)` would, for the session-cwd
/// moves (G-02): canonicalize (which carries chdir's ENOENT/ENOTDIR/
/// EACCES for every component the walk traverses) + the directory
/// check, PLUS the search-permission check on the target itself.
///
/// GNU builtins/cd.def change_to_directory performs a real chdir,
/// and the kernel refuses a target without the search (execute) bit
/// with EACCES — while realpath(3) and stat(2) both succeed on such
/// a directory, because path resolution only needs search permission
/// on the PARENT components, not on the final component itself. A
/// probe built from canonicalize + is_dir therefore reports success
/// for a directory the shell can never enter (rubash#3788):
/// `cd`/`pushd` bound PWD/DIRSTACK to a directory the process never
/// moved to. The session-cwd model never chdirs the process, so the
/// permission half of chdir's verdict is reproduced here with
/// access(2) X_OK on the resolved directory — root still passes, as
/// with a real chdir, and ACLs are honored because the kernel itself
/// adjudicates. The check is a no-op on Windows (no unix
/// permission-bit semantics there).
pub(crate) fn probe_directory_for_chdir(path: &Path) -> io::Result<PathBuf> {
    let resolved = canonicalize_native(path)?;
    if !resolved.is_dir() {
        return Err(not_a_directory_error());
    }
    if !directory_has_search_permission(&resolved) {
        return Err(search_denied_error());
    }
    Ok(resolved)
}

/// The canonical PWD display form: always the POSIX `/<drive>/…` spelling
/// (`/d/…`) on Windows, exactly what GNU Bash on MSYS reports for `$PWD` /
/// `pwd` / cd's bindpwd value (builtins/cd.def:136-175 bindpwd stores one
/// value; pwd.def echoes it) — there is no host switch that makes msys
/// bash report `D:/…` (rubash#537). The drive form is not a display
/// variant: it is shell semantics scripts consume (`nvm.sh` nvm_find_up's
/// `${path_%/*}` walk never shortens `X:` and death-loops; bashdb's
/// _Dbg_is_file classifies by a leading `/`), so the pre-#537
/// WINUXSH_SHELL_PATH_STYLE native-spelling escape hatch is retired.
pub fn shell_pwd_display_path(path: &str) -> String {
    let value = path.replace('\\', "/");
    // unixwin/niubash#659: a canonicalize-derived physical path can
    // still arrive at this exit in extended-length form (`//?/C:/…`,
    // `//?/UNC/…`). The display form is a getcwd form, so the prefix
    // goes here too — this is the one display exit every PWD producer
    // (cd bindpwd, pwd, the startup PWD) shares.
    let value = if cfg!(windows) {
        if let Some(rest) = value.strip_prefix("//?/UNC/") {
            format!("//{rest}")
        } else if let Some(rest) = value.strip_prefix("//?/") {
            rest.to_string()
        } else {
            value
        }
    } else {
        value
    };
    if cfg!(windows)
        && value.len() >= 3
        && value.as_bytes()[1] == b':'
        && value.as_bytes()[2] == b'/'
    {
        let drive = (value.as_bytes()[0] as char).to_ascii_lowercase();
        // niubash#993 S2: the drive ROOT renders `/c`, not `/c/` —
        // GNU's canonpath strips the trailing separator of every
        // non-`/` root and Git Bash prints `cd /c; pwd` -> `/c`.
        let tail = &value[3..];
        if tail.is_empty() {
            return format!("/{drive}");
        }
        return format!("/{drive}/{tail}");
    }
    // unixwin/niubash#481: the bare drive-root display `D:` — produced by
    // the display normalization of a `D:/` operand, which drops the
    // trailing separator — is the same drive root the `D:/` arm above
    // renders `/d`; folding it here keeps the canonical persona form
    // instead of leaking the designator into $PWD.
    if cfg!(windows)
        && value.len() == 2
        && value.as_bytes()[0].is_ascii_alphabetic()
        && value.as_bytes()[1] == b':'
    {
        let drive = (value.as_bytes()[0] as char).to_ascii_lowercase();
        return format!("/{drive}");
    }
    if value.is_empty() {
        "/".to_string()
    } else {
        value
    }
}

/// GNU variables.c:776 get_bash_name: the `$BASH` seed is the INVOCATION
/// path, never the resolved binary — an absolute argv[0] survives
/// verbatim (symlinks kept), a `./name` spelling joins $PWD textually, a
/// bare name resolves through the PATH walk (the join as written), and
/// any other slash-bearing relative spelling absolutizes onto $PWD —
/// versus rubash's former `std::env::current_exe`, which canonicalizes
/// `/tmp/linkbash` to the real binary (rubash#3318). None when nothing
/// resolves: GNU falls back to the login shell there, and the caller
/// keeps its existing fallback.
pub fn bash_invocation_name<S: BuildHasher>(
    argv0: &str,
    env_vars: &HashMap<String, String, S>,
) -> Option<String> {
    // set_shell_name (shell.c:1795) keeps argv[0] verbatim including a
    // `-` login mark; for get_bash_name's purposes the mark only ever
    // precedes the bare name (`-bash`), so strip it for resolution.
    let name = argv0.strip_prefix('-').unwrap_or(argv0);
    if name.is_empty() {
        return None;
    }
    if invocation_path_is_absolute(name) {
        return Some(name.to_string());
    }
    // GNU set_pwd() (shell.c) validates an inherited $PWD against getcwd
    // and resets it when they are not the same file, so a stale PWD must
    // not feed the textual joins below.
    let pwd = || -> Option<String> {
        let cwd = std::env::current_dir()
            .ok()
            .map(|dir| dir.to_string_lossy().into_owned())?;
        let env_pwd = env_vars.get("PWD").filter(|value| !value.is_empty());
        match env_pwd {
            Some(env_pwd)
                if std::fs::canonicalize(env_pwd)
                    .map(|resolved| resolved == std::path::Path::new(&cwd))
                    .unwrap_or(false) =>
            {
                Some(env_pwd.clone())
            }
            _ => Some(cwd),
        }
    };
    if let Some(rest) = name.strip_prefix("./") {
        // variables.c:790-799: the `./` fast path joins PWD literally.
        return pwd().map(|pwd| format!("{pwd}/{rest}"));
    }
    if name.contains('/') {
        // `dir/name` and `../dir/name`: find_user_command does not
        // PATH-search slash spellings, so GNU lands on file_status +
        // make_absolute — a textual $PWD join with `.`/`..` components
        // normalized (full_pathname's contract; symlinks untouched).
        let joined = format!("{}/{}", pwd()?, name);
        return Some(
            std::path::Path::new(&joined)
                .components()
                .collect::<std::path::PathBuf>()
                .to_string_lossy()
                .into_owned(),
        );
    }
    find_user_command(name, env_vars).map(|path| {
        let joined = path.to_string_lossy().into_owned();
        if invocation_path_is_absolute(&joined) {
            joined
        } else {
            // full_pathname (general.c) absolutizes a relative join
            // against $PWD.
            pwd().map(|pwd| format!("{pwd}/{joined}")).unwrap_or(joined)
        }
    })
}

/// The absolute-path test for an invocation spelling — the ABSPATH macro
/// behind variables.c:785 get_bash_name. POSIX (general.h:266) is
/// `x[0] == '/'` only; the __CYGWIN__ port (general.h:269) — the Windows
/// spellings get_bash_name must recognize — counts a drive-letter
/// designator (`C:` anything, including the drive-relative `C:name`) or
/// a leading directory separator of EITHER spelling (general.h:279
/// ISDIRSEP), so `C:\…`, `C:/…`, `\dir\…`, `\\?\…` and `\\server\…` are
/// all already absolute and keep verbatim instead of falling into the
/// PATH walk or the textual $PWD join (rubash#3318 rework).
fn invocation_path_is_absolute(name: &str) -> bool {
    let bytes = name.as_bytes();
    if cfg!(windows) {
        matches!(bytes.first(), Some(b'/') | Some(b'\\'))
            || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
    } else {
        bytes.first() == Some(&b'/')
    }
}
