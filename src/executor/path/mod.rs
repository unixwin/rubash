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

#[cfg(any(windows, test))]
pub(crate) mod clean_windows_env;
mod command_spawn;
mod cwd_display;
mod exec_sniff;
mod shell_root_map;
#[cfg(test)]
pub(crate) use cwd_display::strip_verbatim_prefix;
pub use cwd_display::{bash_invocation_name, shell_pwd_display_path};
pub(crate) use cwd_display::{
    canonicalize_native, directory_has_search_permission, probe_directory_for_chdir,
};
mod default_path;
#[cfg(test)]
use shell_root_map::configured_shell_root;
mod dir_listing;
mod windows_argv;
#[cfg(windows)]
use self::default_path::configured_compatible_shell;
pub use self::default_path::{find_shell, standard_path};
#[cfg(not(unix))]
use self::dir_listing::find_in_path_via_listings;
use self::dir_listing::{memoized_miss_still_absent, DirListing};

#[cfg(any(unix, test))]
pub(crate) use self::exec_sniff::{
    is_elf_binary_magic, is_macho_binary_magic, read_exec_sniff_head, MACHO_SNIFF_BYTES,
};
pub use self::exec_sniff::{program_execs_directly, should_run_with_shell};

pub(crate) use crate::special_paths::is_shell_null_device;
#[cfg(test)]
use command_spawn::argv_dialect_legacy;
#[cfg(windows)]
pub(crate) use command_spawn::file_identity;
#[cfg(windows)]
pub(crate) use command_spawn::orphan_console_creation_flags;
#[cfg(windows)]
pub(in crate::executor) use command_spawn::posix_aware_child;
#[cfg(all(test, windows))]
use command_spawn::push_external_args;
#[cfg(windows)]
pub(in crate::executor) use command_spawn::winuxcmd_fifo_marker_aware;
pub(crate) use command_spawn::{
    adopt_orphan_console, foreign_shebang_interpreter, shebang_interpreter_command,
    suppress_orphan_console,
};
#[allow(unused_imports)]
pub(in crate::executor) use command_spawn::{
    child_resolves_synthetic_proc, program_dir_hosts_posix_runtime, synthetic_proc_skip_positions,
};
#[allow(unused_imports)]
pub use command_spawn::{
    external_command_for_named_program, external_command_for_named_program_with_exec_name,
    external_command_for_program, script_zero_word, shell_wrapped_command,
};
#[cfg(windows)]
use command_spawn::{
    find_winuxcmd_absolute_command, find_winuxcmd_dispatcher, winuxcmd_has_command_cached,
};
#[cfg(all(test, windows))]
use command_spawn::{path_starts_with_ignore_case, under_winuxcmd_tree};
#[cfg(windows)]
pub(crate) use shell_root_map::pin_startup_tools_dir_source;
#[cfg(windows)]
pub(crate) use shell_root_map::windows_posix_tools_dir;
#[allow(unused_imports)]
pub(crate) use shell_root_map::{
    collapse_posix_leading_slashes, path_buf_from_folded_name, resolve_shell_path_from_env,
    shell_path_display_from_windows, shell_path_to_windows, shell_path_to_windows_for_lookup,
    shell_path_to_windows_for_write, shell_path_to_windows_with_intent, shell_root_configured,
    winuxcmd_installation_root_from_path, ShellPathIntent,
};
#[cfg(test)]
use shell_root_map::{
    configured_machine_shell_root, map_ntfs_colon_components, normalize_external_posix_path,
};
#[allow(unused_imports)]
pub(in crate::executor) use shell_root_map::{windows_shm_dir, windows_var_tmp_dir};
#[cfg(all(test, windows))]
use std::process::Command;
use windows_argv::executable_candidate;
#[cfg(not(windows))]
use windows_argv::file_is_executable;
#[cfg(all(test, windows))]
use windows_argv::windows_shell_namespace_argument;
pub use windows_argv::{
    apply_required_windows_child_environment, required_windows_child_environment_pairs,
};
#[cfg(all(test, windows))]
use windows_argv::{
    cmd_compatible_windows_path, external_argument_path,
    windows_external_absolute_argument_needs_translation, windows_mnt_drive_argument,
    windows_virtual_system_root_argument,
};
#[allow(unused_imports)]
pub(crate) use windows_argv::{
    completion_executable_qualifies, has_path_separator, is_executable_file,
    literal_executable_file, process_path_to_shell, shell_path_process_entries,
    shell_path_to_process, slash_name_is_describable, windows_operand_file_path,
};
#[cfg(test)]
use windows_argv::{dispatcher_command_name, native_null_device_argument};
#[cfg(windows)]
use windows_argv::{executable_extensions, is_standard_unix_bash_path, unix_bin_basename};
#[allow(unused_imports)]
pub(crate) use windows_argv::{external_child_uses_native_env, external_env_value};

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

#[cfg(test)]
#[path = "../path_tests/mod.rs"]
mod tests;
