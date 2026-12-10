//! path module.
//!
//! GNU Bash source ownership:
// - findcmd.c
// - findcmd.h

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::hash::BuildHasher;
use std::io;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

use super::support_names::split_shell_path;
use crate::executor::markers::DATA_DOLLAR;

pub(crate) const COMPATIBLE_SHELL_PATH_ENV: &str = "__RUBASH_COMPATIBLE_SHELL_PATH";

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
            if let Some(result) = cache.results.get(name) {
                // GNU findcmd.c:367-380: if check_hashed_filenames (the `checkhash`
                // shopt) is active, stat the cached path on every hit; a file
                // that no longer exists or is not executable is removed from the
                // hash table and PATH search resumes.
                if let Some(path) = result {
                    if crate::builtins::shopt::checkhash_enabled() && !cached_path_still_valid(path)
                    {
                        cache.results.remove(name);
                        // fall through to re-search PATH below
                    } else {
                        return Some(path.clone());
                    }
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

#[allow(dead_code)]
pub fn external_command_for_program<S: BuildHasher>(
    program: &Path,
    args: &[String],
    env_vars: &HashMap<String, String, S>,
) -> (Command, bool) {
    external_command_for_named_program(program, None, args, env_vars, false)
}

/// Append already-expanded arguments to a child command line.
///
/// GNU shell_execve (execute_cmd.c:6139+) hands execve the word list that
/// expand_word_internal produced, so a quoted wildcard reaches the child
/// literally and nothing ever expands it again. Two Windows child families
/// instead re-expand *unquoted* command-line arguments at their runtime
/// boundary:
///
/// - CRT wildcard expansion (any child compiled with setargv): `ls "*.txt"`
///   reached the child as a bare `*.txt` token and was globbed a second time
///   (niubash#119, rubash-side of #83) — wildcard-bearing args are quoted for
///   every child.
/// - MSYS2/cygwin-hosted children (Git-for-Windows `usr/bin` tools et al.)
///   rebuild argv from the command line and run shell-like expansion on
///   unquoted tokens: probe 2026-10-02 against Git GNU sed 4.9 spawned
///   natively — `s/n/${S}/` reached sed as `s/n/$S/`, `s/n/{S}/` as
///   `s/n/S/`, `s/n/\n/` as `s/n/<newline>/`, `s/n/\t/` as `s/n/<tab>/`.
///   A single-quoted sed program inside `$( )` therefore lost its
///   backslashes and `${...}` braces before exec (rubash#417 — hawaii50's
///   `sed -e :a -e '$!N;s/\n/${SEP}/;ta'` joined lines with `$SEP`), so for
///   those children any argument carrying a byte of the MSYS expansion
///   grammar (`\` escape, `$`, braces, `~`, backtick, quote) is quoted too.
///
/// A double-quoted argument decodes to the same string under
/// CommandLineToArgvW, and the quoting is gated on the child actually being
/// MSYS-hosted (its program directory ships the POSIX runtime DLL), so
/// native children keep the exact unquoted command line the argv-dialect
/// contracts pin (niubash#124(b): path parameters never arrive quoted).
fn push_external_args(command: &mut Command, args: &[String]) {
    #[cfg(windows)]
    let posix_runtime_hosted = windows_program_is_posix_runtime_hosted(command);
    for arg in args {
        #[cfg(windows)]
        {
            if arg.contains(['*', '?', '[']) {
                command.raw_arg(windows_quoted_wildcard_arg(arg));
                continue;
            }
            if posix_runtime_hosted && arg.contains(['\\', '$', '{', '}', '~', '`', '\'']) {
                command.raw_arg(windows_quoted_wildcard_arg(arg));
                continue;
            }
        }
        command.arg(arg);
    }
}

/// Whether the child program is hosted by an MSYS2/cygwin POSIX runtime —
/// i.e. it will rebuild its argv from the Windows command line and re-expand
/// unquoted tokens. Detected by the runtime DLL shipping beside the program
/// (msys-2.0.dll for MSYS2/Git-for-Windows `usr/bin`, cygwin1.dll for
/// Cygwin); a failed lookup classifies the child as native, which keeps the
/// historical unquoted command line.
#[cfg(windows)]
fn windows_program_is_posix_runtime_hosted(command: &Command) -> bool {
    let program = command.get_program();
    program_dir_hosts_posix_runtime(std::path::Path::new(program))
}

/// Whether a program at `program` is hosted by an MSYS2/Cygwin POSIX
/// runtime, detected by the runtime DLL shipping beside it — the
/// path-shaped form of [`windows_program_is_posix_runtime_hosted`] for
/// consumers that classify a child before a `Command` exists (the
/// rubash#1905 operand policy in `proc_operands`). A failed lookup
/// classifies the program as native.
#[cfg(windows)]
pub(in crate::executor) fn program_dir_hosts_posix_runtime(program: &Path) -> bool {
    let Some(directory) = program.parent() else {
        return false;
    };
    ["msys-2.0.dll", "cygwin1.dll"].iter().any(|dll| {
        directory
            .join(dll)
            .metadata()
            .map(|meta| meta.is_file())
            .unwrap_or(false)
    })
}

#[cfg(not(windows))]
#[cfg_attr(not(windows), allow(dead_code))]
pub(in crate::executor) fn program_dir_hosts_posix_runtime(_program: &Path) -> bool {
    false
}

/// rubash#1905: whether a child spawned for `program` resolves
/// synthetic /proc spellings through a layer of its own, so the spawn
/// boundary must hand such operands over VERBATIM instead of
/// materializing them (see `executor::proc_operands`). Three classes
/// own a namespace the shell must not rewrite into:
///
/// - namespace bridges (wsl/ssh/scp/sftp): the argv is interpreted in
///   another filesystem namespace entirely (final ruling 2026-10-27
///   item (a), the same axis the translation funnel honors);
/// - MSYS2/Cygwin-runtime-hosted tools: their runtime serves a live
///   /proc of its own (and answers `self` as the reader) — a shell
///   snapshot would replace its format face and strip its self
///   semantics;
/// - scripts a POSIX-layer shell will interpret (`should_run_with_shell`
///   minus the cmd/PowerShell-hosted forms): the interpreter owns the
///   namespace (a rubash respawn carries the simulation itself; a
///   shebang to an MSYS bash carries that runtime's /proc). Batch and
///   PowerShell scripts are excluded from this arm: their hosts are
///   native programs with no /proc layer, so their operands take the
///   materialization like any native child's.
///
/// Everything else — native programs and the WinuxCmd family
/// (`posix_aware_child` means it speaks shell-namespace PATH SPELLINGS;
/// its native_path layer has /dev faces but no /proc) — has no /proc
/// layer and receives materialized operands. Off Windows the question
/// is empty (real procfs serves every child), so the stub answers
/// false and the materialization pass stays inert there.
#[cfg(windows)]
pub(in crate::executor) fn child_resolves_synthetic_proc(program: &Path) -> bool {
    is_namespace_bridge_program(program)
        || program_dir_hosts_posix_runtime(program)
        || (should_run_with_shell(program)
            && !is_windows_batch_file(program)
            && !is_windows_powershell_script(program))
}

#[cfg(not(windows))]
pub(in crate::executor) fn child_resolves_synthetic_proc(_program: &Path) -> bool {
    false
}

/// rubash#1905: the argument positions the operand materialization
/// must leave alone for a given child — the data-primary positions
/// (grep/sed/awk pattern words and kin) when the child is of the
/// WinuxCmd class, exactly the protection the translation funnel
/// applies to that class in `external_command_for_named_program`.
/// Data is not an operand even when it is shaped like a path. For
/// every other child class the dialect already translates
/// path-shaped words wholesale (Option B), so the set is empty.
pub(in crate::executor) fn synthetic_proc_skip_positions<S: BuildHasher>(
    program: &Path,
    env_vars: &HashMap<String, String, S>,
    command_name: Option<&str>,
    args: &[String],
) -> std::collections::HashSet<usize> {
    #[cfg(windows)]
    {
        if posix_aware_child(program, env_vars) {
            return argv_data_primary_positions(command_name, args);
        }
    }
    #[cfg(not(windows))]
    let _ = (program, env_vars, command_name, args);
    std::collections::HashSet::new()
}

/// Quote one argument for a Windows command line so the child's argv sees
/// the text literally (no CRT wildcard expansion). Follows the
/// CommandLineToArgvW rules: wrap in double quotes, emit `2n + 1` backslashes
/// before an embedded `"`, and double trailing backslashes before the closing
/// quote. Backslash runs not followed by a quote stay literal.
#[cfg(windows)]
fn windows_quoted_wildcard_arg(arg: &str) -> String {
    let mut quoted = String::with_capacity(arg.len() + 2);
    quoted.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
            continue;
        }
        let backslashes_to_emit = if ch == '"' {
            backslashes * 2 + 1
        } else {
            backslashes
        };
        for _ in 0..backslashes_to_emit {
            quoted.push('\\');
        }
        backslashes = 0;
        quoted.push(ch);
    }
    for _ in 0..backslashes {
        quoted.push_str("\\\\");
    }
    quoted.push('"');
    quoted
}

pub fn external_command_for_named_program<S: BuildHasher>(
    program: &Path,
    command_name: Option<&str>,
    args: &[String],
    env_vars: &HashMap<String, String, S>,
    bash_argv0_supplied: bool,
) -> (Command, bool) {
    external_command_for_named_program_with_exec_name(
        program,
        command_name,
        args,
        env_vars,
        bash_argv0_supplied,
        None,
    )
}

/// `exec_name` variant: on unix, when `exec_name` is `Some`, it — not
/// the anchored `program` — is handed to execve as the filename. GNU's
/// find walk builds ONE string (findcmd.c find_in_path_element's
/// sh_makepath join, verbatim PATH element + name) and that string is
/// both what gets executed and what a script child sees as its name
/// (the kernel hands it to the interpreter as the script pathname);
/// rubash anchors a copy for its own probes and parent-side reads,
/// which stay on `program`. Callers derive the name from the single
/// funnel, [`spawn_exec_name`] (rubash#2442): every spawn route that
/// resolves its program from a typed word passes one — plain
/// foreground, pipeline stages, command substitution, the `env`
/// wrapper. The exec builtin passes the funnel's name rebound by
/// full_pathname (see [`spawn_exec_name`]).
pub fn external_command_for_named_program_with_exec_name<S: BuildHasher>(
    program: &Path,
    command_name: Option<&str>,
    args: &[String],
    env_vars: &HashMap<String, String, S>,
    bash_argv0_supplied: bool,
    exec_name: Option<&str>,
) -> (Command, bool) {
    // Native command processors own slash-prefixed switches such as `/C`.
    // Do not reinterpret those switches as paths under Winuxsh's logical
    // shell root; doing so starts cmd.exe without its command string.
    let preserve_native_args = is_windows_command_processor(program);
    // Child-argv byte contract (rubash#141): GNU hands execve the raw word
    // bytes (execute_cmd.c:6139 shell_execve); Windows argv is UTF-16, so an
    // invalid-UTF-8 byte travels as its own code point (WTF-8 style, byte
    // value == code point) instead of the internal PUA marker pair, which
    // ANSI children re-encoded as GBK mojibake.
    let decode_bytes = |arg: String| {
        crate::executor::substitution_metadata::decode_raw_byte_markers_to_byte_chars(&arg)
    };
    // A shell-wrapped child (a `#!/...` script run through another bash)
    // lives in the SAME shell path domain as the caller: GNU's ENOEXEC
    // re-entry (execute_cmd.c:6252) hands the child shell the argv words
    // verbatim, and the child understands `/d/...` shell paths natively.
    // Converting slash-paths to `D:\...` there mixes domains and breaks
    // path arithmetic in the child (`${BATS_TEST_FILENAME##*/}` keeps the
    // whole backslash path, rubash#259 bats-gather-tests). Native .exe
    // children keep the existing Windows-form conversion — they need real
    // Windows operands (sed.exe et al).
    let shell_wrapped = cfg!(windows)
        && !is_windows_powershell_script(program)
        && !is_windows_batch_file(program)
        && should_run_with_shell(program);
    // Option B (niubash#124(b)): a POSIX-aware child (WinuxCmd dispatcher
    // route or a program under a WinuxCmd installation root) resolves the
    // shell's POSIX namespace itself, so it joins the verbatim-argv set:
    // GNU hands execve the raw word bytes (execute_cmd.c:6119-6127
    // shell_execve) and never rewrites arguments, and the child's own
    // POSIX layer owns `/d/...` resolution — exactly the MSYS model, where
    // the runtime inside the child converts paths at its Win32 boundary.
    // Translating for such a child both loses dialect purity and splits
    // one argv into mixed forms when some operands exist and others do not
    // (the pre-Option-B existence-gated half-translation). The
    // `__RUBASH_ARGV_DIALECT=legacy` escape hatch restores the old
    // behavior for field rollback.
    #[cfg(windows)]
    let posix_aware = !argv_dialect_legacy(env_vars) && posix_aware_child(program, env_vars);
    #[cfg(not(windows))]
    let posix_aware = false;
    // Namespace bridges (pathmatrix section 7 item 1; final ruling
    // 2026-10-27 item (a)): a bridge program's argv is by design
    // interpreted inside ANOTHER filesystem namespace — a WSL guest's
    // Linux tree, an SSH remote's tree — so every word crosses verbatim:
    // no virtual-root funnel, no drive-form translation, no /dev/null
    // rewrite. Membership is a semantic class of platform fixtures (see
    // is_namespace_bridge_program), closed by the platform rather than by
    // symptom reports, so this is a child-class axis of the funnel like
    // posix_aware, not a per-tool exception list. The legacy dialect hatch
    // gates the class with the rest of the Option B dialect, so the field
    // rollback restores the pre-exclusion funnel wholesale.
    #[cfg(windows)]
    let namespace_bridge = !argv_dialect_legacy(env_vars) && is_namespace_bridge_program(program);
    // unixwin/rubash#592: drive-form operands (`/d/x`, `/c/...`) translate
    // for the POSIX-aware class too, so the pre-translation is complete
    // across execution context, argument position and target existence. The
    // shape alone cannot tell a path from pattern/script DATA (niubash#62:
    // `ls /d/` and `grep -F "/h/"` are textually identical), and the data
    // primaries are a property of the tool's grammar — the grammar twins of
    // the niubash host mask (winuxcmd_path_translation_mask): grep/sed/awk
    // first positional pattern/script/program text and find's
    // pattern-primary values, plus the filesystem-blind string transforms
    // basename/dirname (GNU dirname.c/basename.c never stat their operand;
    // issue71 pins `dirname /a/b/c.txt` -> `/a/b`). Those indices stay
    // verbatim; every other argv word of a POSIX-aware child takes the
    // native funnel (external_argument_path), exactly like a native
    // child's argv.
    #[cfg(windows)]
    let data_primary_positions = if argv_dialect_legacy(env_vars) {
        std::collections::HashSet::new()
    } else {
        // rubash#2063 (dsh-bash-native patch 0001, SpookyWaste): the set
        // is a property of the tool's grammar, not of the child's path
        // layer, so EVERY child class gets it — until now only the
        // POSIX-aware class computed it, and a native child's
        // pattern/script/program text was rewritten by both funnels
        // below while the bundled toolchain's copies stayed protected.
        // The legacy hatch keeps gating the mask with the rest of the
        // Option B bundle, exactly as the posix_aware gate did. The
        // grammar key is the caller's typed word (every production
        // spawn route hands one in); the one route that hands in no
        // word (external_command_for_program) keys the table on the
        // program's own file stem instead — the grammar belongs to
        // the program that runs.
        let grammar_key =
            command_name.or_else(|| program.file_stem().and_then(|stem| stem.to_str()));
        argv_data_primary_positions(grammar_key, args)
    };
    let native_args = args
        .iter()
        .enumerate()
        .map(|(position, arg)| {
            #[cfg(not(windows))]
            let _ = position;
            // unixwin/niubash#164: a virtual-system-root operand (/usr/bin,
            // /etc/..., /tmp, /home/...) exists only in the shell's root
            // map and NO non-shell child resolves it, so it translates
            // through the same map for every non-coreutils child class
            // BEFORE the per-child dialect branches below. Real drive forms
            // (/d/x, /cygdrive/d/x) join the same every-class translation
            // with rubash#592; /mnt/d/x was already there (#444).
            //
            // unixwin/niubash#346 ("coreutils own the shell tree"): the
            // bundled coreutils (WinuxCmd hardlink applets, `posix_aware`)
            // resolve the shell namespace themselves — WinuxCmd's
            // native_path shell-tree layer mirrors shell_path_to_windows —
            // so they receive these spellings verbatim and skip this funnel.
            // Third-party tree members (rg/bat/fd/shim) are NOT posix_aware
            // and take this funnel (D6). Every other child class (native
            // exes, cmd, MSYS/Cygwin tools) is untouched and still gets the
            // native form. A data-primary word (rubash#2063) is not a path
            // in any child class, so it skips this funnel too.
            #[cfg(windows)]
            if namespace_bridge {
                return arg.clone();
            }
            #[cfg(windows)]
            if !posix_aware && !data_primary_positions.contains(&position) {
                if let Some(translated) =
                    translated_virtual_system_root_argument(arg, shell_wrapped, env_vars)
                {
                    return translated;
                }
            }
            if preserve_native_args || shell_wrapped {
                arg.clone()
            } else if posix_aware {
                #[cfg(windows)]
                {
                    if data_primary_positions.contains(&position) {
                        return arg.clone();
                    }
                    // A shell-tree spelling (virtual root, /mnt/X, bare "/")
                    // is resolved by the coreutils' own shell-tree layer, so
                    // hand it over verbatim.
                    if windows_shell_namespace_argument(arg, env_vars) {
                        return arg.clone();
                    }
                }
                external_argument_path(arg, env_vars)
            } else {
                #[cfg(windows)]
                {
                    // rubash#2063: a data-primary word is not a path,
                    // whatever the child class — it reaches a native
                    // child verbatim, exactly like a POSIX-aware one.
                    if data_primary_positions.contains(&position) {
                        return arg.clone();
                    }
                }
                external_argument_path(arg, env_vars)
            }
        })
        .map(decode_bytes)
        .collect::<Vec<_>>();

    if is_windows_powershell_script(program) {
        let program = cmd_compatible_windows_path(program);
        let mut command = Command::new(windows_powershell_processor(env_vars));
        command
            .arg("-NoProfile")
            .arg("-ExecutionPolicy")
            .arg("Bypass")
            .arg("-File")
            .arg(program);
        command.args(&native_args);
        return (command, false);
    }

    if is_windows_batch_file(program) {
        let program = cmd_compatible_windows_path(program);
        let mut command = Command::new(windows_command_processor());
        command.arg("/D").arg("/C").arg(program);
        command.args(&native_args);
        return (command, false);
    }

    if should_run_with_shell(program) {
        // GNU findcmd.c:395-397 (search_for_command) + execute_cmd.c:
        // 5927-5931 (execute_disk_command): the word handed to
        // shell_execve keeps "the same format that the user used to type
        // it in" when it carries a slash, and a PATH-resolved word is the
        // joined path entry. execute_cmd.c:6252 then passes that word to
        // the ENOEXEC re-entry as the new script's name, so it becomes
        // the child shell's $0 (shell.c:1613 dollar_vars[0]). Recover it
        // from the typed word; the resolved Windows PathBuf would leak a
        // backslash path as $0 instead.
        let zero_word = script_zero_word(program, command_name);
        // rubash#3415: a resolvable non-shell `#!` interpreter is
        // spawned directly (the MSYS model) before the shell wrap
        // below can swallow the script as bash.
        if let Some((mut command, used_shell)) =
            shebang_interpreter_command(program, &zero_word, &native_args, env_vars)
        {
            arm_child_signal_reset(&mut command);
            return (command, used_shell);
        }
        if let Some((mut command, used_shell)) =
            shell_wrapped_command(program, &zero_word, &native_args, env_vars)
        {
            arm_child_signal_reset(&mut command);
            return (command, used_shell);
        }
    }

    // The execve filename: the as-written search join when the caller
    // supplied one (unix only — the name is relative to the session
    // cwd the callers set as the child's working directory), else the
    // anchored program path. Binary children are unaffected in their
    // argv[0] (the arg0 below carries the typed word, as GNU's
    // shell_execve does); the filename is what the kernel hands a
    // script's interpreter as the script name.
    let mut command = match exec_name {
        Some(name) if cfg!(unix) && name.contains('/') => Command::new(name),
        _ => Command::new(program),
    };
    if is_winuxcmd_dispatcher(program) {
        if let Some(command_name) = command_name {
            let dispatch_name = dispatcher_command_name(command_name);
            if !matches!(
                dispatch_name.to_ascii_lowercase().as_str(),
                "winuxcmd" | "winuxcmd.exe"
            ) {
                command.arg(dispatch_name);
            }
        }
    }
    // GNU shell_execve (execute_cmd.c) hands execve the command word
    // exactly as typed for argv[0]; std::process::Command would otherwise
    // substitute the resolved program path. That leaks the full path into
    // the child's $0 for `bash -c`/`sh -c` (overriding even an explicit
    // `exec -a name`, rubash#1227) and into hashed commands invoked by a
    // short name (`hash -p /bin/dash mydash; mydash` -> $0=/bin/dash,
    // rubash#1231). Set argv[0] to the typed word on unix.
    #[cfg(unix)]
    if let Some(name) = command_name {
        use std::os::unix::process::CommandExt;
        command.arg0(name);
    }
    push_external_args(&mut command, &native_args);
    // For `sh -c '...'` without an explicit $0, Bash sets $0 to the shell
    // name (e.g. "/bin/sh" for `/bin/sh -c 'echo $0'`). WinuxCmd's sh.exe
    // defaults to "niu" in that case, so inject the logical name as $0
    // (histexp.tests: `!2` expands to `/bin/sh -c 'echo this is $0'` and
    // expects "this is /bin/sh"). On unix the argv[0] set above already
    // carries the name and the child derives $0 from it; appending the
    // name as an extra operand there would shadow an explicit
    // `exec -a` argv[0] (rubash#1227), so the append is Windows-only.
    //
    // The injected word is an explicit $0 operand to the child
    // (shell.c:523-528), and an explicit operand outranks the child's
    // set_argv0 import (variables.c:1547-1555): when a BASH_ARGV0 value
    // actually crosses the boundary — exported, or a prefix assignment
    // (the tempenv apply marks those exported for the command) — GNU
    // children adopt it as $0, so the injection must also stand down
    // where it does happen (Windows) or it clobbers the import with the
    // command word (rubash#1338: `BASH_ARGV0=hi bash -c 'echo $0
    // $BASH_ARGV0'` printed the resolved bash path twice). The caller
    // computes supplied-ness (bash_argv0_env_supplied): the exported
    // marks live in the VarTable flag sets, not in this map.
    if let Some(name) = command_name {
        let lower = name.replace('\\', "/").to_ascii_lowercase();
        let is_sh =
            lower == "sh" || lower == "bash" || lower.ends_with("/sh") || lower.ends_with("/bash");
        if !cfg!(unix)
            && is_sh
            && native_args.len() == 2
            && native_args[0] == "-c"
            && !bash_argv0_supplied
        {
            command.arg(name);
        }
    }
    arm_child_signal_reset(&mut command);
    (command, false)
}

/// rubash#1580: every external child is born with GNU's signal
/// environment — execute_cmd.c:4224 runs trap.c:1489
/// restore_original_signals between fork and exec, which returns each
/// signal's disposition to its shell-entry value AND leaves the signal
/// mask unblocked. The spawn sites that remembered to install
/// `child_pre_exec_reset` themselves (external_inner's spawn, the exec
/// builtin) got both halves; the pipeline spawners, which build their
/// members through this funnel, never installed it, so their children
/// inherited the SIGPIPE block the executor holds around pipeline
/// execution (rubash#1333's guard) — members then survived writes to a
/// closed pipe, exited 1 on EPIPE with their diagnostics leaked, and
/// PIPESTATUS recorded 1 where GNU's kernel-killed member reports 141.
/// Installing the reset here, at the single birth funnel, gives every
/// funnel-born child the same environment; sites that also install it
/// run the same idempotent reset twice (unblock + disposition store
/// from the same entry statics), which is a no-op the second time.
fn arm_child_signal_reset(command: &mut Command) {
    #[cfg(unix)]
    unsafe {
        use std::os::unix::process::CommandExt;
        command.pre_exec(crate::signals::child_pre_exec_reset);
    }
    #[cfg(not(unix))]
    let _ = command;
}

/// niubash#379, grandchild level: a console-less rubash (agent/CI/git-hook
/// spawn — e.g. the `bash.exe` forwarder's DETACHED_PROCESS child) has no
/// console for a console-subsystem child to inherit, so a plain
/// CreateProcess makes Windows allocate a *visible* console window for that
/// child — one flash per external command. CREATE_NO_WINDOW gives the child
/// a hidden console instead: functionally identical to the inherited hidden
/// console the pre-DETACHED layout delivered, and harmless for GUI children
/// (the flag is ignored outside the console subsystem).
///
/// The gate is GetConsoleCP()==0 — "this process is attached to no console".
/// GetConsoleWindow() is NOT a usable gate: it returns NULL under ConPTY,
/// which would tax every Windows Terminal spawn with a needless hidden
/// console and detach the child from the pseudoconsole. stdio is_terminal()
/// is no gate either: `cmd > out` in a real terminal must still let the
/// child inherit the real console.
pub(crate) fn suppress_orphan_console(command: &mut Command) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::GetConsoleCP;

        // CREATE_NO_WINDOW = 0x08000000 (WinBase.h)
        if unsafe { GetConsoleCP() } == 0 && !try_alloc_hidden_console() {
            command.creation_flags(0x0800_0000);
        }
    }
    #[cfg(not(windows))]
    let _ = command;
}

#[cfg(windows)]
pub(crate) fn orphan_console_creation_flags() -> u32 {
    use windows_sys::Win32::System::Console::GetConsoleCP;

    if unsafe { GetConsoleCP() } == 0 && !try_alloc_hidden_console() {
        0x0800_0000
    } else {
        0
    }
}

#[cfg(windows)]
unsafe fn preserve_std_handles<F: FnOnce() -> bool>(f: F) -> bool {
    type Handle = *mut core::ffi::c_void;
    const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
    const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
    const STD_ERROR_HANDLE: u32 = (-12i32) as u32;
    const INVALID_HANDLE_VALUE: Handle = (-1isize) as Handle;

    use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
    use windows_sys::Win32::Storage::FileSystem::GetFileType;
    use windows_sys::Win32::System::Console::{GetStdHandle, SetStdHandle};

    unsafe fn live_std_handle(id: u32) -> Option<Handle> {
        let h = GetStdHandle(id);
        if h.is_null() || h == INVALID_HANDLE_VALUE {
            return None;
        }
        SetLastError(0);
        if GetFileType(h) == 0 && GetLastError() != 0 {
            return None;
        }
        Some(h)
    }

    let stdin = live_std_handle(STD_INPUT_HANDLE);
    let stdout = live_std_handle(STD_OUTPUT_HANDLE);
    let stderr = live_std_handle(STD_ERROR_HANDLE);
    let ok = f();
    if ok {
        if let Some(h) = stdin {
            let _ = SetStdHandle(STD_INPUT_HANDLE, h);
        }
        if let Some(h) = stdout {
            let _ = SetStdHandle(STD_OUTPUT_HANDLE, h);
        }
        if let Some(h) = stderr {
            let _ = SetStdHandle(STD_ERROR_HANDLE, h);
        }
    }
    ok
}

/// Fast path on Windows 11 24H2+ / Server 2025: allocate a windowless console
/// in-process via `AllocConsoleWithOptions(ALLOC_CONSOLE_MODE_NO_WINDOW)` so
/// the shell owns the hidden console before the first child even spawns.
#[cfg(windows)]
fn try_alloc_hidden_console() -> bool {
    #[repr(C)]
    struct AllocConsoleOptions {
        mode: i32,
        use_show_window: i32,
        show_window: u16,
    }
    type AllocConsoleWithOptionsFn =
        unsafe extern "system" fn(*const AllocConsoleOptions, *mut i32) -> i32;

    use windows_sys::Win32::System::Console::GetConsoleCP;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};

    const ALLOC_CONSOLE_MODE_NO_WINDOW: i32 = 2;

    unsafe {
        let module = GetModuleHandleA(b"kernelbase.dll\0".as_ptr());
        if module.is_null() {
            return false;
        }
        let Some(proc) = GetProcAddress(module, b"AllocConsoleWithOptions\0".as_ptr()) else {
            return false;
        };
        let func: AllocConsoleWithOptionsFn = core::mem::transmute(proc);
        preserve_std_handles(|| {
            let options = AllocConsoleOptions {
                mode: ALLOC_CONSOLE_MODE_NO_WINDOW,
                use_show_window: 0,
                show_window: 0,
            };
            let mut result = 0i32;
            func(&options, &mut result) >= 0 && GetConsoleCP() != 0
        })
    }
}

/// niubash#462: claim the first child's hidden CREATE_NO_WINDOW console for
/// the shell session on Windows builds without `AllocConsoleWithOptions`, so
/// subsequent external spawns inherit it for free instead of paying ~22 ms
/// per child spawn.
pub(crate) fn adopt_orphan_console(child_pid: u32) {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::GetLastError;
        use windows_sys::Win32::System::Console::{AttachConsole, GetConsoleCP};
        use windows_sys::Win32::System::Threading::SwitchToThread;

        if GetConsoleCP() != 0 {
            return;
        }
        // On Windows 8+ (ConDrv), a CREATE_NO_WINDOW child connects its
        // hidden conhost.exe inside kernelbase.dll!DllMain during loader
        // startup (~15-25 ms after CreateProcessW returns). Before that point
        // AttachConsole fails with ERROR_INVALID_HANDLE (6) or
        // ERROR_GEN_FAILURE (31); if the child already exited it fails with
        // ERROR_INVALID_PARAMETER (87). Yield without hitting the 15.6 ms OS
        // timer tick so even a fast-exiting child (`hostname.exe`) is caught
        // the instant its console commits.
        const ERROR_INVALID_HANDLE: u32 = 6;
        const ERROR_GEN_FAILURE: u32 = 31;
        preserve_std_handles(|| {
            let start = std::time::Instant::now();
            let spin_limit = std::time::Duration::from_millis(30);
            let gen_failure_limit = std::time::Duration::from_millis(250);
            let invalid_handle_limit = std::time::Duration::from_millis(500);
            loop {
                if AttachConsole(child_pid) != 0 {
                    return true;
                }
                let err = GetLastError();
                let elapsed = start.elapsed();
                let keep_waiting = (err == ERROR_INVALID_HANDLE && elapsed < invalid_handle_limit)
                    || (err == ERROR_GEN_FAILURE && elapsed < gen_failure_limit);
                if !keep_waiting {
                    return false;
                }
                if elapsed < spin_limit {
                    if SwitchToThread() == 0 {
                        std::thread::yield_now();
                    }
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
        });
    }
    #[cfg(not(windows))]
    let _ = child_pid;
}

/// The script argument a shell-wrapped child reports as `$0`.
///
/// GNU search_for_command (findcmd.c:395-397) returns a slash-bearing word
/// verbatim (`savestring (pathname)`), and execute_disk_command
/// (execute_cmd.c:5927-5931) leaves args[0] "in the same format that the
/// user used to type it in"; a PATH-resolved word is the joined path entry
/// (findcmd.c find_user_file_in_path). The ENOEXEC re-entry passes that
/// word as the new script name (execute_cmd.c:6252 `args[1] = command`).
pub fn script_zero_word(program: &Path, command_name: Option<&str>) -> String {
    match command_name {
        Some(word) if word.contains('/') || word.contains('\\') => word.to_string(),
        // PATH join: GNU concatenates path entry + "/" + word; the resolved
        // PathBuf carries the same join in Windows form, so display it with
        // forward slashes to keep the $0 shape GNU-identical.
        _ => program.to_string_lossy().replace('\\', "/"),
    }
}

/// Build the shell-wrapper invocation for a file the OS cannot exec
/// natively (`should_run_with_shell`). ZERO_WORD is the argument the child
/// shell takes as its script name ($0). Returns `None` when no shell
/// processor is available and the caller must fall through to a direct
/// spawn.
pub fn shell_wrapped_command<S: BuildHasher>(
    program: &Path,
    zero_word: &str,
    args: &[String],
    env_vars: &HashMap<String, String, S>,
) -> Option<(Command, bool)> {
    if !should_run_with_shell(program) {
        return None;
    }
    if let Some(shell) = find_shell(env_vars) {
        let mut command = Command::new(shell);
        command.arg(zero_word);
        push_external_args(&mut command, args);
        return Some((command, true));
    }
    if let Some(shell) = current_shell_processor() {
        let mut command = Command::new(shell);
        command.arg(zero_word);
        push_external_args(&mut command, args);
        return Some((command, true));
    }
    None
}

/// Whether a shebang interpreter word names a shell: the same name set
/// `exec_format_refusal` treats as the shell-script fallback
/// (sh/bash/dash/rubash, by basename or a `/sh` or `/bash` suffix).
fn is_shell_interpreter_name(name: &str) -> bool {
    let base = Path::new(name)
        .file_name()
        .and_then(|base| base.to_str())
        .unwrap_or(name);
    matches!(base, "sh" | "bash" | "dash" | "rubash")
        || name.ends_with("/sh")
        || name.ends_with("/bash")
}

/// The first line of `program` (up to the first LF, capped at 512 bytes —
/// a `#!` line is 128 bytes at most on the hosts GNU supports) as text.
/// None when the file cannot be read or has no `#!` line.
fn read_shebang_line(program: &Path) -> Option<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(program).ok()?;
    let mut head = [0u8; 512];
    let read = file.read(&mut head).unwrap_or(0);
    let line_end = head[..read]
        .iter()
        .position(|&byte| byte == b'\n')
        .unwrap_or(read);
    let line = &head[..line_end];
    if !line.starts_with(b"#!") {
        return None;
    }
    Some(String::from_utf8_lossy(&line[2..]).into_owned())
}

/// Mirror of the funnel's dispatcher insertion
/// (`external_command_for_named_program_with_exec_name`): a
/// WinuxCmd-dispatcher program takes the applet name as its first
/// argument, so a dispatcher-resolved interpreter is spawned with
/// `word`'s applet name ahead of `leading`.
fn dispatch_prefixed(program: &Path, word: &str, mut leading: Vec<String>) -> Vec<String> {
    if is_winuxcmd_dispatcher(program) {
        let name = dispatcher_command_name(word);
        if !matches!(
            name.to_ascii_lowercase().as_str(),
            "winuxcmd" | "winuxcmd.exe"
        ) {
            leading.insert(0, name);
        }
    }
    leading
}

/// rubash#3415: the interpreter a directly-executed script's `#!` line
/// names when that interpreter is NOT a shell, as
/// `(resolved interpreter program, leading argv words)`.
///
/// GNU anchor: on a host with hash-bang exec the kernel execs the named
/// interpreter (execute_cmd.c:6126 shell_execve execs first and only
/// falls back to shell execution for a shebangless text file, :6225-6260);
/// where the OS has no hash-bang exec, GNU re-execs through the NAMED
/// interpreter (execute_shell_script, execute_cmd.c:6001-6043: the word
/// after `#!` is the interpreter, one optional argument word follows,
/// and the script name becomes its operand). Windows has no kernel `#!`,
/// so this is the stand-in for both: resolve the named interpreter and
/// spawn it with the script as its operand, exactly as the MSYS/Git Bash
/// runtime does. A shell interpreter (sh/bash/dash/rubash, incl. the
/// `/usr/bin/env sh` launcher shape) answers None — those keep the
/// shell-script path — as does an unresolvable interpreter, whose
/// refusal (`exec_format_refusal`: bad interpreter 126, env 127) runs
/// upstream of every caller. The `should_run_with_shell` gate makes the
/// helper Windows-only in effect: unix never enters it, so the kernel
/// keeps owning `#!` there.
pub(crate) fn foreign_shebang_interpreter<S: BuildHasher>(
    program: &Path,
    env_vars: &HashMap<String, String, S>,
) -> Option<(PathBuf, Vec<String>)> {
    if !should_run_with_shell(program) {
        return None;
    }
    let line = read_shebang_line(program)?;
    // getinterp (execute_cmd.c:5969): skip blanks after `#!`, take one
    // whitespace-delimited word; execute_shell_script takes exactly one
    // optional argument word the same way. split_whitespace matches both
    // and the refusal classifier's parse (which also folds a trailing CR,
    // the MSDOS-branch STRINGCHAR behavior, execute_cmd.c:5957-5964).
    let mut words = line.split_whitespace();
    let interp = words.next()?;
    let arg = words.next();
    // An `env` launcher resolves through the FOLLOWING word — the program
    // env would exec — and that target decides the shell/foreign split,
    // the same mailbox exec_format_refusal uses.
    if Path::new(interp)
        .file_name()
        .is_some_and(|base| base == "env")
    {
        return match arg {
            Some(target) if is_shell_interpreter_name(target) => None,
            Some(target) => {
                if let Some(env_program) = find_user_command(interp, env_vars) {
                    let leading = dispatch_prefixed(&env_program, interp, vec![target.to_string()]);
                    Some((env_program, leading))
                } else {
                    // No env binary on this host (native Windows without
                    // an MSYS layer): env's only job here is the PATH
                    // lookup of the target, so spawn the resolved target
                    // directly instead of failing the script.
                    let target_program = find_user_command(target, env_vars)?;
                    let leading = dispatch_prefixed(&target_program, target, vec![]);
                    Some((target_program, leading))
                }
            }
            // A bare `#!/usr/bin/env` hands env the script as its operand.
            None => {
                let env_program = find_user_command(interp, env_vars)?;
                let leading = dispatch_prefixed(&env_program, interp, vec![]);
                Some((env_program, leading))
            }
        };
    }
    if is_shell_interpreter_name(interp) {
        return None;
    }
    let resolved = find_user_command(interp, env_vars)?;
    let leading: Vec<String> = arg.into_iter().map(|word| word.to_string()).collect();
    let leading = dispatch_prefixed(&resolved, interp, leading);
    Some((resolved, leading))
}

/// rubash#3415: build the spawn of a foreign `#!` interpreter for
/// `program`: `[interpreter] [leading args] [script-as-invoked] [args...]`,
/// the argv execute_shell_script (execute_cmd.c:6001-6043) composes —
/// interpreter, one optional argument, then the script name. The second
/// tuple member is false: this is a native child spawn, not a shell
/// wrap, so the caller's spawn machinery must not treat the script as a
/// shell child. None when no foreign interpreter applies; the caller
/// then keeps today's shell path. The signal reset is the caller's, as
/// with shell_wrapped_command.
pub(crate) fn shebang_interpreter_command<S: BuildHasher>(
    program: &Path,
    zero_word: &str,
    args: &[String],
    env_vars: &HashMap<String, String, S>,
) -> Option<(Command, bool)> {
    let (interpreter, leading) = foreign_shebang_interpreter(program, env_vars)?;
    let mut command = Command::new(interpreter);
    command.args(&leading);
    command.arg(zero_word);
    push_external_args(&mut command, args);
    Some((command, false))
}

fn is_winuxcmd_dispatcher(path: &Path) -> bool {
    cfg!(windows)
        && path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .is_some_and(|stem| stem.eq_ignore_ascii_case("winuxcmd"))
}

/// Option B argv-dialect escape hatch (niubash#124(b), MSYS per-child
/// dialect model). Unset or any value other than `legacy` runs the Option B
/// contract; `legacy` restores the pre-Option-B behavior (POSIX-aware
/// children translated like natives + existence-gated half-translation) so
/// a field regression can be reverted from the environment without a
/// rebuild. Read from the shell env so `export` toggles it mid-session.
fn argv_dialect_legacy<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> bool {
    env_vars
        .get("__RUBASH_ARGV_DIALECT")
        .is_some_and(|value| value.eq_ignore_ascii_case("legacy"))
}

/// unixwin/rubash#592: the argv indices of a child's arguments
/// that are DATA by the tool's own grammar — pattern/script/program text
/// whose bytes must cross the boundary verbatim (invariant C, niubash#62:
/// the shell cannot separate `ls /d/` from `grep -F "/h/"` by shape). Two
/// data classes:
///
/// - grammar data primaries (the engine-side twin of the niubash host's
///   `winuxcmd_path_translation_mask`, same tool set): grep/sed/awk put
///   their pattern/script/program in the first positional operand and find
///   consumes pattern-primary values (`-name`, `-path`, `-regex`, ...);
/// - filesystem-blind string transforms: basename/dirname never touch the
///   path they take (GNU dirname.c/basename.c are pure string surgery, no
///   stat), so their operands are display text — translating them would
///   corrupt the GNU string contract (`dirname /a/b/c.txt` must print
///   `/a/b`, issue71) while buying nothing: there is no FS boundary for
///   the translation to serve.
///
/// Everything else in the argv is a candidate operand and translates
/// through the native funnel like any native child's argv.
///
/// Only these: the mask is a grammar exemption, not a path heuristic —
/// widening it by command name would reintroduce the per-name-list argv
/// split niubash#164 retired (niubash#164: "要么都翻、要么都不翻").
#[cfg(windows)]
fn argv_data_primary_positions(
    command_name: Option<&str>,
    args: &[String],
) -> std::collections::HashSet<usize> {
    let Some(command_name) = command_name else {
        return std::collections::HashSet::new();
    };
    let normalized = command_name.replace('\\', "/");
    let base = normalized.rsplit('/').next().unwrap_or(&normalized);
    let base = base
        .strip_suffix(".exe")
        .unwrap_or(base)
        .to_ascii_lowercase();
    let mut masked = std::collections::HashSet::new();
    match base.as_str() {
        "grep" => mask_first_positional_data(
            args,
            &mut masked,
            &["-e", "--regexp"],
            &["-f", "--file"],
            &[
                "-m",
                "--max-count",
                "-A",
                "--after-context",
                "-B",
                "--before-context",
                "-C",
                "--context",
                "-d",
                "--devices",
                "-D",
                "--directories",
            ],
        ),
        "sed" => mask_first_positional_data(
            args,
            &mut masked,
            &["-e", "--expression"],
            &["-f", "--file"],
            &[],
        ),
        "awk" => mask_first_positional_data(args, &mut masked, &[], &["-f", "--file"], &[]),
        "find" => mask_find_pattern_primaries(args, &mut masked),
        // basename NAME [SUFFIX]: both positionals are display text.
        "basename" | "dirname" => mask_all_positionals(args, &mut masked),
        _ => {}
    }
    masked
}

/// Masks every non-switch word: for filesystem-blind string tools
/// (basename/dirname) each positional — name and SUFFIX alike — is data.
#[cfg(windows)]
fn mask_all_positionals(args: &[String], masked: &mut std::collections::HashSet<usize>) {
    for (index, arg) in args.iter().enumerate() {
        if !(arg.len() > 1 && arg.starts_with('-')) {
            masked.insert(index);
        }
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn short_option_char(opts: &[&str]) -> Option<char> {
    opts.iter().find_map(|opt| {
        let bytes = opt.as_bytes();
        if bytes.len() == 2 && bytes[0] == b'-' && bytes[1].is_ascii_alphabetic() {
            Some(bytes[1] as char)
        } else {
            None
        }
    })
}

/// Marks the first positional operand of a pattern/script command as
/// non-translatable. `pattern_opts` consume a separate pattern value (and
/// that value is masked too — `grep -e PAT`), `file_opts` consume a
/// separate file operand (a real path — its value translates, and the
/// first positional becomes a file), and `value_opts` consume a numeric or
/// action value; attached `--opt=value` and `-oVALUE` clusters carry the
/// value in the same token and only gate the positional operand. Word
/// indices are argv positions (the shell words after the command name —
/// the funnel's `args` slice).
#[cfg(windows)]
fn mask_first_positional_data(
    args: &[String],
    masked: &mut std::collections::HashSet<usize>,
    pattern_opts: &[&str],
    file_opts: &[&str],
    value_opts: &[&str],
) {
    let pattern_short = short_option_char(pattern_opts);
    let file_short = short_option_char(file_opts);

    let mut pattern_via_option = false;
    let mut after_dashdash = false;
    let mut first_positional: Option<usize> = None;
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        if !after_dashdash && arg == "--" {
            after_dashdash = true;
            i += 1;
            continue;
        }
        let is_option = !after_dashdash && arg.starts_with('-') && arg.len() > 1;

        if is_option {
            if pattern_opts.contains(&arg) {
                pattern_via_option = true;
                // The pattern value itself is data (grep -e PAT, sed -e EX).
                if i + 1 < args.len() {
                    masked.insert(i + 1);
                }
                i += 2;
                continue;
            }
            if file_opts.contains(&arg) {
                // -f script means the pattern/script came via an option, so
                // the first positional is a real file operand (translates).
                pattern_via_option = true;
                i += 2;
                continue;
            }
            if value_opts.contains(&arg) {
                i += 2;
                continue;
            }
            if let Some(name) = arg
                .strip_prefix("--")
                .and_then(|rest| rest.split('=').next())
            {
                let long = format!("--{name}");
                if pattern_opts.contains(&long.as_str()) || file_opts.contains(&long.as_str()) {
                    pattern_via_option = true;
                }
            } else if let Some(cluster) = arg.strip_prefix('-') {
                if let Some(first) = cluster.chars().next() {
                    if Some(first) == pattern_short || Some(first) == file_short {
                        pattern_via_option = true;
                    }
                }
            }
        } else if first_positional.is_none() {
            first_positional = Some(i);
        }
        i += 1;
    }

    if !pattern_via_option {
        if let Some(index) = first_positional {
            masked.insert(index);
        }
    }
}

/// Marks find pattern-primary values (`-name`, `-path`, `-regex`, ...) as
/// non-translatable. Leading non-option operands are starting paths and
/// stay translatable (unixwin/WinuxCmd#1170: the start operand is the path
/// position `find` itself cannot resolve in POSIX form).
#[cfg(windows)]
fn mask_find_pattern_primaries(args: &[String], masked: &mut std::collections::HashSet<usize>) {
    const PATTERN_PRIMARIES: &[&str] = &[
        "-name",
        "-path",
        "-regex",
        "-iregex",
        "-ipath",
        "-lname",
        "-wholename",
        "-ilname",
        "-iwholename",
    ];
    let mut in_expression = false;
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        if !in_expression && (arg.starts_with('-') || matches!(arg, "!" | "(" | ")")) {
            in_expression = true;
        }
        if in_expression && PATTERN_PRIMARIES.contains(&arg) {
            if i + 1 < args.len() {
                masked.insert(i + 1);
            }
            i += 2;
            continue;
        }
        i += 1;
    }
}

/// Case-insensitive component prefix test for Windows paths. `starts_with`
/// on PathBuf is byte-sensitive, and WINUXCMD_HOME / dispatcher roots are
/// host-provided strings whose case need not match the resolved program
/// path (e.g. `c:\tools\...` vs `C:\Tools\...`).
#[cfg(windows)]
fn path_starts_with_ignore_case(path: &Path, prefix: &Path) -> bool {
    let path_parts: Vec<String> = path
        .components()
        .map(|part| part.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    let prefix_parts: Vec<String> = prefix
        .components()
        .map(|part| part.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    if prefix_parts.is_empty() {
        return false;
    }
    path_parts.len() >= prefix_parts.len() && path_parts[..prefix_parts.len()] == prefix_parts[..]
}

/// Memoized WinuxCmd-tree marker probe. For an already-resolved program
/// path, derive the candidate installation root
/// (`winuxcmd_installation_root_from_path`: `usr/bin` and flat layouts) and
/// confirm it with the `winuxcmd.exe` marker. This classifies a program's
/// dialect from its OWN tree, so a WinuxCmd installation reached through
/// PATH without env configuration (multi-install hosts) is still detected.
/// It does not select a dispatcher — that stays env-configured only (see
/// `find_winuxcmd_dispatcher`).
#[cfg(windows)]
fn under_winuxcmd_tree(program: &Path) -> bool {
    use std::sync::Mutex;
    static CACHE: std::sync::OnceLock<Mutex<std::collections::HashMap<String, bool>>> =
        std::sync::OnceLock::new();
    // Normalize separators and case into a flat cache key; the probe result
    // depends only on the path (the marker files are installation layout,
    // not configuration).
    let key = program.to_string_lossy().replace('/', "\\").to_lowercase();
    let cache = CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(cached) = guard.get(&key) {
            return *cached;
        }
    }
    let root = winuxcmd_installation_root_from_path(program);
    let hit = root.join("usr").join("bin").join("winuxcmd.exe").is_file()
        || root.join("winuxcmd.exe").is_file();
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, hit);
    }
    hit
}

/// Namespace bridges: programs whose argv is by design interpreted inside
/// another filesystem namespace — `wsl` hands its words to a Linux guest,
/// the OpenSSH client family (`ssh`/`scp`/`sftp`) hands its words to a
/// remote host. A path spelling in such an argv names a file in THAT
/// namespace, so the spawn-boundary translation funnel must not touch any
/// word of it (pathmatrix section 7 item 1; final ruling 2026-10-27 item
/// (a)). The pre-exclusion funnel classified bridges as native and rewrote
/// them: `ssh host cat /var/log/x` left with an enclave-prefixed local
/// path and `wsl ... /home/user/...` went through the home map (section 3
/// bridge cells, in-loop evidence). Membership is the platform's fixed
/// bridge set, judged on the resolved program's stem — the same kind of
/// child-class axis as `posix_aware_child` below, not a word-level guard
/// and not an open-ended per-tool list: a program joins this class by the
/// platform property of being a namespace bridge, never by a bug report
/// about an individual tool.
#[cfg(windows)]
fn is_namespace_bridge_program(program: &Path) -> bool {
    let stem = program
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(stem.as_str(), "wsl" | "ssh" | "scp" | "sftp")
}

/// Option B (niubash#124(b), the MSYS per-child dialect model): whether a
/// resolved program is POSIX-aware — its own runtime resolves verbatim
/// POSIX argv (`/d/...`, `/tmp/...`, `/dev/...`). GNU never rewrites argv
/// (execute_cmd.c:6119-6127 shell_execve: `execve (command, args, env)`),
/// so such children must receive the shell word bytes verbatim and own
/// path resolution themselves.
///
/// Two routes:
/// 1. the winuxcmd dispatcher itself (`winuxcmd.exe`);
/// 2. an applet hardlink of that same file under a known WinuxCmd root
///    (WINUXCMD_HOME / the dispatcher's tree / the per-tree marker probe).
///
/// The second route used to be "any executable under the tree". That was
/// true while the tree only held coreutils hardlinks of winuxcmd.exe
/// (niubash#346: they own the shell-tree layer). Since 1.4.0 the same
/// directory also ships third-party flat packages (rg / bat / fd / git /
/// ...) and winuxcmd-shim forwarders: they have no POSIX path layer, so
/// handing them a verbatim `/tmp/f` or `/mnt/c/...` is a silent ENOENT
/// (or fd's silent empty result). Those members now classify as native
/// and take the engine translation funnel.
#[cfg(windows)]
fn posix_aware_child<S: BuildHasher>(
    program: &Path,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    if is_winuxcmd_dispatcher(program) {
        return true;
    }
    is_winuxcmd_applet(program, env_vars)
}

/// rubash#2225: whether a resolved external program bridges #1903
/// fifo-marker files when it opens an argv operand path — i.e. its file
/// layer calls `open_fifo_read_handle` on a `!<fifo>` marker and reads
/// the live named pipe behind it instead of the 7 marker bytes. That
/// code lives in the WinuxCmd multicall runtime (file_io.cppm), so the
/// aware class is exactly the programs whose binary IS that runtime:
/// the dispatcher itself, or an applet hardlink of it under a WinuxCmd
/// root — the same identity class `posix_aware_child` routes by, kept
/// as a separate predicate because the two contracts can drift apart
/// (argv dialect vs file-open bridging) and each must be tunable on its
/// own evidence.
///
/// Membership under a WinuxCmd tree is NOT sufficient: since 1.4.0 the
/// tree also ships third-party flat packages (rg / bat / fd / git ...)
/// and shim forwarders, which contain no WinuxCmd runtime and read a
/// marker path as plain bytes (the niubash#346 D6 refinement, recorded
/// on `is_winuxcmd_applet`). Anything outside this class — an unknown
/// program, a plain copy of an applet, a System32 tool — must be
/// treated as not aware: the caller falls back to byte-correct
/// delivery, so every miss costs streaming, never bytes.
#[cfg(windows)]
pub(in crate::executor) fn winuxcmd_fifo_marker_aware<S: BuildHasher>(
    program: &Path,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    if is_winuxcmd_dispatcher(program) {
        return true;
    }
    is_winuxcmd_applet(program, env_vars)
}

/// niubash#346 refined (D6): whether `program` is a hardlink of the tree's
/// `winuxcmd.exe` — the only class that owns the shell-tree layer. Path
/// membership under a WinuxCmd root is necessary but not sufficient: a
/// separate file in the same directory (rg, bat, fd, shim) is native.
#[cfg(windows)]
fn is_winuxcmd_applet<S: BuildHasher>(
    program: &Path,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    let under_tree = if let Some(home) = env_vars
        .get("WINUXCMD_HOME")
        .filter(|value| !value.is_empty())
    {
        path_starts_with_ignore_case(program, Path::new(home))
    } else if let Some(dispatcher) = find_winuxcmd_dispatcher(env_vars) {
        let root = winuxcmd_installation_root_from_path(&dispatcher);
        path_starts_with_ignore_case(program, &root)
    } else {
        under_winuxcmd_tree(program)
    };
    if !under_tree {
        return false;
    }
    let root = winuxcmd_installation_root_from_path(program);
    let dispatcher = {
        let nested = root.join("usr").join("bin").join("winuxcmd.exe");
        if nested.is_file() {
            nested
        } else {
            root.join("winuxcmd.exe")
        }
    };
    if !dispatcher.is_file() || !program.is_file() {
        return false;
    }
    same_windows_file(program, &dispatcher)
}

/// Windows file identity for hardlink detection: (volume serial, file
/// index). Same pair as `builtins/test.rs` `file_identity` for `[ f -ef g ]`.
#[cfg(windows)]
pub(crate) fn file_identity(path: &Path) -> Option<(u32, u64)> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING,
    };

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // DesiredAccess 0 queries metadata without requiring data access;
    // FILE_FLAG_BACKUP_SEMANTICS lets directories resolve an identity too.
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(handle, &mut info) };
    unsafe {
        CloseHandle(handle);
    }
    (ok != 0).then(|| {
        (
            info.dwVolumeSerialNumber,
            ((info.nFileIndexHigh as u64) << 32) | u64::from(info.nFileIndexLow),
        )
    })
}

#[cfg(windows)]
fn same_windows_file(left: &Path, right: &Path) -> bool {
    match (file_identity(left), file_identity(right)) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

#[cfg(windows)]
fn find_winuxcmd_dispatcher<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    // Neutral names first; WINUXCMD/WINUXCMD_PATH are pre-rename
    // compatibility fallbacks (remove once hosts stop exporting them).
    for name in [
        "COREUTILS_PATH",
        "SHELL_COREUTILS_DIR",
        "WINUXCMD",
        "WINUXCMD_PATH",
    ] {
        if let Some(value) = env_vars.get(name) {
            let candidate = shell_path_to_windows(value, env_vars);
            if let Some(found) = executable_candidate(&candidate, env_vars) {
                return Some(found);
            }
        }
    }

    // Winuxsh owns WinuxCmd selection. Rubash must not guess a dispatcher from
    // PATH because a process can contain command links from a different
    // WinuxCmd installation. Embedders may still provide an explicit path via
    // WINUXCMD_PATH/WINUXCMD or `Executor::set_winuxcmd_path`.
    None
}

#[cfg(windows)]
fn winuxcmd_has_command<S: BuildHasher>(
    dispatcher: &Path,
    name: &str,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    let mut command = Command::new(dispatcher);
    command.arg("help").arg(name);
    for key in ["SystemRoot", "WINDIR", "ComSpec"] {
        if let Some(value) = env_vars.get(key) {
            command.env(key, value);
        }
    }
    suppress_orphan_console(&mut command);
    crate::fault_injection::spawn_command(
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped()),
    )
    .inspect(|child| adopt_orphan_console(child.id()))
    .and_then(|child| child.wait_with_output())
    .is_ok_and(|output| output.status.success())
}

/// rubash#159: `winuxcmd help NAME` probe memo. Each uncached probe is a
/// child process (tens of milliseconds) and every PATH miss reaches it
/// once per unique name. GNU has no analogue (findcmd.c:623
/// find_user_command_in_path is a pure stat walk), so this is purely a
/// Windows dispatcher concern: outcomes are remembered per dispatch name
/// for the life of the env fingerprint, which covers the WINUXCMD*/
/// COREUTILS_PATH variables that select the dispatcher itself.
#[cfg(windows)]
fn winuxcmd_has_command_cached<S: BuildHasher>(
    dispatcher: &Path,
    name: &str,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    let scope = session_scope(env_vars);
    let fingerprint = command_lookup_fingerprint(env_vars);
    {
        let mut stores = command_lookup_stores();
        let cache = session_lookup_slice(&mut stores, &scope);
        if cache.fingerprint != fingerprint {
            cache.reset(fingerprint.clone());
        } else if let Some(cached) = cache.probes.get(name) {
            return *cached;
        }
    }
    let probed = winuxcmd_has_command(dispatcher, name, env_vars);
    let mut stores = command_lookup_stores();
    let cache = session_lookup_slice(&mut stores, &scope);
    if cache.fingerprint != fingerprint {
        cache.reset(fingerprint);
    }
    if cache.probes.len() >= 4096 {
        cache.probes.clear();
    }
    cache.probes.insert(name.to_string(), probed);
    probed
}

#[cfg(windows)]
fn find_winuxcmd_absolute_command<S: BuildHasher>(
    name: &str,
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    let command_name = logical_bin_command_name(name)?;
    let dispatcher = find_winuxcmd_dispatcher(env_vars)?;
    winuxcmd_has_command_cached(&dispatcher, &command_name, env_vars).then_some(dispatcher)
}

/// Return the native directory a Windows child should receive for one shell
/// PATH entry. Logical command directories are real directories below the
/// configured shell root, so no provider directory needs to be appended.
pub(crate) fn shell_path_process_entries<S: BuildHasher>(
    path: &str,
    env_vars: &HashMap<String, String, S>,
) -> Vec<PathBuf> {
    let physical = shell_path_to_windows(path, env_vars);
    vec![physical]
}

/// Normalize an inherited process PATH into the shell's `:`-separated
/// semantic form (rubash#175).
///
/// GNU shell.c/variables.c have no Windows concept: every environ entry is
/// imported verbatim, so a script's `$PATH` is always one `:`-separated
/// string and `${PATH%%:*}`, `PATH=/usr/bin:$PATH`, and ltmain's
/// func_path_progs slicing all work. Rubash's Windows process environment
/// instead carries a `;`-separated drive-letter PATH; importing that
/// verbatim breaks every POSIX colon operation on the first `C:` colon.
/// This is the import-boundary normalization only: entries are split with
/// the same dual semantics the PATH lookup uses (`split_shell_path`, which
/// accepts both `;`-separated drive entries and `:`-separated shell
/// entries), each drive entry is rewritten to its `/c/...` shell spelling
/// (`C:\x` and `C:/x` both become `/c/x`), and the list is joined with
/// `:`. The reverse direction for native children is the pre-existing
/// `shell_path_to_process` below, which turns `/c/x` entries back into
/// `C:\x` drive directories. The function is idempotent: a PATH already in
/// shell form splits and rejoins unchanged, so the in-process
/// `${THIS_SH} ./x.sub` child path that re-imports a normalized PATH keeps
/// it stable.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn process_path_to_shell(path: &str) -> String {
    if !cfg!(windows) {
        return path.to_string();
    }
    super::support_names::split_windows_shell_path(path)
        .into_iter()
        .map(|entry| windows_drive_entry_to_shell(&entry))
        .collect::<Vec<_>>()
        .join(":")
}

/// Rewrite one PATH entry from Windows drive spelling to shell spelling:
/// `C:\Windows` / `C:/Windows` -> `/c/Windows`. Non-drive entries (shell
/// paths, UNC paths, relative entries) pass through unchanged.
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_drive_entry_to_shell(entry: &str) -> String {
    let bytes = entry.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
    {
        // entry[2..] is "/..." or "\...": normalize separators and keep the
        // lowercase-drive /c/ spelling that shell_path_to_windows maps back
        // to `C:\` (path.rs drive branch).
        let rest = entry[2..].replace('\\', "/");
        return format!("/{}{}", (bytes[0] as char).to_ascii_lowercase(), rest);
    }
    entry.to_string()
}

/// Materialize a shell PATH for a native child process.
///
/// Logical shell PATH entries are converted to their real Windows directories
/// before a native child process is started.
pub(crate) fn shell_path_to_process<S: BuildHasher>(
    path: &str,
    env_vars: &HashMap<String, String, S>,
) -> String {
    if path.is_empty() {
        return String::new();
    }
    let separator = if cfg!(windows) { ';' } else { ':' };
    shell_path_entries(path)
        .into_iter()
        .flat_map(|entry| shell_path_process_entries(&entry, env_vars))
        // The `/`-to-`\` rewrite is the Windows native-child spelling; a
        // unix child must receive PATH entries verbatim.
        .map(|entry| {
            if cfg!(windows) {
                entry.to_string_lossy().replace('/', "\\")
            } else {
                entry.to_string_lossy().into_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(&separator.to_string())
}

#[cfg(windows)]
fn logical_bin_command_name(name: &str) -> Option<String> {
    let normalized = name.replace('\\', "/");
    let rest = normalized
        .strip_prefix("/bin/")
        .or_else(|| normalized.strip_prefix("/usr/bin/"))
        .or_else(|| normalized.strip_prefix("/usr/local/bin/"))?;
    if rest.is_empty() || rest.contains('/') || rest.contains('\\') {
        return None;
    }
    Some(rest.to_string())
}

fn repair_windows_drive_slash_argument(arg: &str) -> Option<String> {
    let bytes = arg.as_bytes();
    if bytes.len() < 4
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || bytes[2] != b'/'
        || bytes[3] != b'/'
    {
        return None;
    }

    // Winuxsh's host boundary can turn an unquoted `C:\\...` into
    // `C://...`. Repair only that unambiguous drive-shaped artifact; ordinary
    // slash paths and native arguments remain untouched.
    let mut repaired = String::with_capacity(arg.len());
    repaired.push(bytes[0] as char);
    repaired.push(':');
    let mut previous_was_slash = false;
    for ch in arg[2..].chars() {
        if ch == '/' {
            if !previous_was_slash {
                repaired.push('\\');
            }
            previous_was_slash = true;
        } else {
            repaired.push(ch);
            previous_was_slash = false;
        }
    }
    Some(repaired)
}

/// unixwin/rubash#1506: the native-child spelling of the POSIX null
/// device. Returns the rewritten argument when `arg` carries the exact
/// token `/dev/null` in a value position, or None when the word is not a
/// null-device operand.
///
/// GNU hands argv verbatim to execve (execute_cmd.c:6119-6127
/// shell_execve); the rewrite exists only because a NATIVE Windows child
/// has no POSIX layer: it opens the literal name it is given, and no file
/// named `/dev/null` exists on a Windows volume, so the open fails
/// (`curl -o /dev/null` exits 23, "Failed writing received data").
/// MSYS2/Cygwin runtimes perform the same single-token conversion at
/// their Win32 boundary for native children, and Git Bash's observed
/// output is the reporter's reference: `python -c ... /tmp/x /dev/null`
/// arrives as `['C:/Users/<user>/AppData/Local/Temp/x', 'nul']` — the
/// spelling emitted here is that lowercase `nul` (the Win32 device name
/// is case-insensitive; the shell-internal path funnel
/// `shell_path_to_windows` keeps its own `NUL` PathBuf spelling for the
/// opens the SHELL performs, which is a different boundary).
///
/// This is deliberately the ONLY /dev/* member rewritten, and only at
/// this funnel (native children; the legacy dialect included). The
/// fd-bound devices stay verbatim per rubash#120: /dev/stdin, /dev/stdout,
/// /dev/stderr, /dev/fd/N and /dev/tty name the CHILD's descriptors, and
/// a device-name rewrite would pin the child to the console instead of
/// its actual fd (`echo x | tee /dev/stdout | wc -l`). /dev/null names
/// no descriptor — it is a sink, and `nul` is exactly that sink — so the
/// #120 rationale does not apply to it. A POSIX-aware child never
/// reaches this funnel with the STANDALONE token:
/// `windows_shell_namespace_argument` classifies /dev/* as shell-tree
/// spellings the bundled coreutils resolve in-child (their native_path
/// layer maps /dev/null -> NUL), and shell-wrapped / command-processor
/// children keep verbatim argv by their own branches in
/// external_command_for_named_program. The attached forms below do not
/// start with `/`, so they are not shell-namespace spellings and DO
/// reach this funnel for every non-verbatim class; rewriting them is
/// still safe for a POSIX-aware child, because `nul` is the very Win32
/// device name its own layer would resolve the token to.
///
/// Value positions covered, mirroring the MSYS attached-value forms:
/// the whole word (`/dev/null`), an assignment / long-option value
/// (`FOO=/dev/null`, `--output=/dev/null`), and a short-option attached
/// value (`-o/dev/null`). The general contract exemption for attached
/// `--opt=/x` PATH values (docs/windows-path-contract.md L2: switch
/// tokens are not rewritten) is untouched — it governs path values,
/// whose translation is a root-map heuristic; `/dev/null` is one fixed
/// device token with exactly one native spelling, not a heuristic.
/// Matching is exact, like the existing device table
/// (`shell_path_to_windows`, `is_shell_null_device`): case variants
/// (`/DEV/NULL`), a trailing slash (`/dev/null/`), and longer paths that
/// merely contain the component (`/foo/dev/null`, `/dev/null/x`,
/// `/dev/nullfoo`, relative `dev/null`) are NOT rewritten.
fn native_null_device_argument(arg: &str) -> Option<String> {
    if arg == "/dev/null" {
        return Some("nul".to_string());
    }
    // Assignment / long-option attached value: the token after the last
    // '='. The prefix must be a plausible name/switch — non-empty, with
    // no path separator, whitespace or quote — so path-, sentence- or
    // quoted-literal-shaped data that happens to end in `=/dev/null` is
    // not rewritten.
    if let Some(eq) = arg.rfind('=') {
        let prefix = &arg[..eq];
        if &arg[eq + 1..] == "/dev/null"
            && !prefix.is_empty()
            && !prefix.contains('/')
            && !prefix.contains('\\')
            && !prefix.contains('"')
            && !prefix.contains('\'')
            && !prefix.contains(char::is_whitespace)
        {
            return Some(format!("{prefix}=nul"));
        }
        return None;
    }
    // Short-option attached value: `-` + option letters + `/dev/null`
    // (`-o/dev/null`, bundled `-so/dev/null`). Long options (`--...`)
    // only reach the token through the '=' form above.
    if let Some(rest) = arg.strip_prefix('-') {
        if !rest.starts_with('-') {
            if let Some(opts) = rest.strip_suffix("/dev/null") {
                if !opts.is_empty() && opts.bytes().all(|b| b.is_ascii_alphanumeric()) {
                    return Some(format!("-{opts}nul"));
                }
            }
        }
    }
    None
}

fn external_argument_path<S: BuildHasher>(
    arg: &str,
    env_vars: &HashMap<String, String, S>,
) -> String {
    if cfg!(windows) {
        if let Some(repaired) = repair_windows_drive_slash_argument(arg) {
            return repaired;
        }

        // A leading backslash is a valid native argument spelling (and is
        // commonly used by utilities for escape sequences such as `\\n`).
        // Only slash-prefixed shell paths belong to the logical root; treating
        // `\\n` as `/n` changes data arguments into paths under the shell root.
        if arg.starts_with('\\') {
            return arg.to_string();
        }
        // rubash#1506: the null device has no Windows file under its
        // POSIX spelling, so a native child (the only class that reaches
        // this funnel without an in-child POSIX layer for the token)
        // receives `nul`. See native_null_device_argument for the class
        // boundary — /dev/std* and /dev/fd/N still pass through below.
        if let Some(translated) = native_null_device_argument(arg) {
            return translated;
        }
        let normalized = arg.replace('\\', "/");
        if !normalized.starts_with('/') {
            return arg.to_string();
        }

        let drive_path = normalized.len() >= 3
            && normalized.as_bytes()[0] == b'/'
            && normalized.as_bytes()[2] == b'/'
            && normalized.as_bytes()[1].is_ascii_alphabetic();
        if drive_path {
            let drive = normalized.as_bytes()[1].to_ascii_lowercase();
            let translated = shell_path_to_windows(arg, env_vars);
            // `/c/...` WITH path components is Rubash's explicit POSIX
            // display-path spelling and must be translated even before
            // the target is created. The root forms stay verbatim for
            // EVERY drive (niubash#779, owner ruling 2026-11-01): `/X/`
            // returns below, and bare `/X` never reaches this branch (it
            // falls through untranslated). A root-form token is
            // indistinguishable from a switch in the receiving program's
            // grammar — `/c` is both the C-drive root spelling and
            // cmd.exe's run-and-exit flag — and the #779 experiment round
            // killed every discriminating rule (unconditional translation
            // and the existence gate score identically on the killing
            // rows). Drive c's root forms used to fall through and
            // translate, which also corrupted data-shaped operands (a
            // native `tr '/c/' X` received `C:\` as its SET1). The
            // spellings that reach a drive root for a native child are
            // `/X/.`, `/mnt/X/` and the native `X:/` form.
            // Option B (niubash#124(b)): other `/X/...` operands translate
            // UNCONDITIONALLY for native children — existence-gating here
            // was the source of one argv arriving as `D:\a` + `/d/b`
            // mixed dialect (target exists -> translated, target missing
            // -> verbatim). GNU hands argv verbatim to execve
            // (execute_cmd.c:6119-6127 shell_execve); the only reason a
            // native child gets a translated operand at all is that it
            // has no POSIX layer of its own, and such a child needs the
            // Windows spelling for MISSING targets too (an output file
            // being created). The POSIX-aware children that made the
            // exists() gate look safe (regexes, git pathspecs, sed/awk
            // fragments) now receive verbatim argv (posix_aware_child in
            // external_command_for_named_program), so the ambiguity class
            // no longer flows through here. The legacy escape hatch
            // (__RUBASH_ARGV_DIALECT=legacy) restores the gated behavior.
            if normalized.len() <= 3 {
                return arg.to_string();
            }
            if drive != b'c' && argv_dialect_legacy(env_vars) && !translated.exists() {
                return arg.to_string();
            }
            return translated.to_string_lossy().into_owned();
        }
        if windows_external_absolute_argument_needs_translation(&normalized, env_vars) {
            return shell_path_to_windows(arg, env_vars)
                .to_string_lossy()
                .into_owned();
        }

        arg.to_string()
    } else {
        arg.to_string()
    }
}

/// Whether an external child at `program` receives Windows-native environment
/// variable values (unixwin/niubash#1001). Mirrors the child-class split in
/// `external_command_for_named_program`: shell-wrapped scripts, namespace
/// bridges (`wsl`/`ssh`/etc.), and POSIX-aware WinuxCmd applets stay in the
/// POSIX namespace, while native Windows executables receive converted paths.
#[cfg_attr(not(windows), allow(dead_code))]
pub(in crate::executor) fn external_child_uses_native_env<S: BuildHasher>(
    program: &Path,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    #[cfg(windows)]
    {
        let shell_wrapped = !is_windows_powershell_script(program)
            && !is_windows_batch_file(program)
            && should_run_with_shell(program);
        if shell_wrapped {
            return false;
        }
        if !argv_dialect_legacy(env_vars) && is_namespace_bridge_program(program) {
            return false;
        }
        if !argv_dialect_legacy(env_vars) && posix_aware_child(program, env_vars) {
            return false;
        }
        true
    }
    #[cfg(not(windows))]
    {
        let _ = (program, env_vars);
        false
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn env_var_excluded_by_rubash_conv_excl<S: BuildHasher>(
    name: &str,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    let Some(excl) = env_vars
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("__RUBASH_ENV_CONV_EXCL"))
        .map(|(_, v)| v.as_str())
    else {
        return false;
    };
    for pattern in excl.split(';').filter(|p| !p.is_empty()) {
        if pattern == "*" {
            return true;
        }
        if let Some(exact) = pattern.strip_suffix('=') {
            if name.eq_ignore_ascii_case(exact) {
                return true;
            }
        } else if name.len() >= pattern.len() && name[..pattern.len()].eq_ignore_ascii_case(pattern)
        {
            return true;
        }
    }
    false
}

/// Convert POSIX-style paths inside an environment variable value to Windows
/// form for a native child process (unixwin/niubash#1001), honoring
/// `__RUBASH_ENV_CONV_EXCL` and keeping contract-verbatim variables (`PWD`,
/// `OLDPWD`, `PATH`, `TMPDIR`, `__RUBASH_*`), URLs, and non-path values
/// untouched.
#[cfg_attr(not(windows), allow(dead_code))]
pub(in crate::executor) fn external_env_value<S: BuildHasher>(
    name: &str,
    value: &str,
    env_vars: &HashMap<String, String, S>,
) -> String {
    #[cfg(windows)]
    {
        if value.is_empty()
            || name.eq_ignore_ascii_case("PATH")
            || name.eq_ignore_ascii_case("TMPDIR")
            || name.eq_ignore_ascii_case("PWD")
            || name.eq_ignore_ascii_case("OLDPWD")
            || name.eq_ignore_ascii_case("__RUBASH_ENV_CONV_EXCL")
            || name.eq_ignore_ascii_case("MSYS2_ARG_CONV_EXCL")
            || name.eq_ignore_ascii_case("MSYS_NO_PATHCONV")
            || name == "_"
            || name.starts_with("__RUBASH_")
            || env_var_excluded_by_rubash_conv_excl(name, env_vars)
        {
            return value.to_string();
        }
        if value.starts_with('/') && value.contains(':') {
            let segments: Vec<&str> = value.split(':').collect();
            if segments.len() >= 2 && segments.iter().all(|seg| seg.starts_with('/')) {
                return segments
                    .into_iter()
                    .map(|seg| external_argument_path(seg, env_vars))
                    .collect::<Vec<_>>()
                    .join(";");
            }
        }
        external_argument_path(value, env_vars)
    }
    #[cfg(not(windows))]
    {
        let _ = (name, env_vars);
        value.to_string()
    }
}

fn windows_external_absolute_argument_needs_translation<S: BuildHasher>(
    normalized: &str,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    // A bare "/" is an operand character under POSIX, not a path only the
    // shell can decide: `expr 10 / 3` uses it as the division operator and
    // `tr / X` as a SET1 member (unixwin/niubash#153). GNU hands argv
    // verbatim to execve (execute_cmd.c:6126 shell_execve) and never
    // rewrites arguments, so the Windows adaptation may only translate
    // unambiguously path-shaped operands. Path-consuming children (`ls /`)
    // resolve "/" through their own POSIX layer, which lands on their
    // installation root — the same tree the shell-root translation targeted.
    if normalized == "/" {
        return false;
    }

    // /dev/* pseudo-device operands pass through literally: POSIX-aware
    // children resolve them against their own descriptor table (winuxcmd's
    // native_path layer maps /dev/std* and /dev/fd/N to the real fds,
    // MSYS2/Cygwin tools via their emulation, and /dev/null -> NUL). Shell-
    // side translation to CONOUT$/CONIN$/NUL either dangles (a shell-root
    // `dev/stdout` path) or pins the child to the console device instead
    // of its actual fd — `echo x | tee /dev/stdout | wc -l` must write the
    // pipe, not CONOUT$ (unixwin/rubash#120). Redirect targets still go
    // through shell_path_to_windows, which owns the fd/console mapping.
    // Sole exception, handled before this predicate is consulted: the
    // exact /dev/null token is rewritten to `nul` for native children in
    // external_argument_path (native_null_device_argument, rubash#1506)
    // — it names no descriptor, so the #120 fd rationale does not apply,
    // and a native child has no layer that could resolve the POSIX
    // spelling. The fd-bound members below stay literal for every class.
    if normalized == "/dev" || normalized.starts_with("/dev/") {
        return false;
    }

    // Virtual system roots (unixwin/niubash#164) resolve through the root
    // map for native children exactly as they already did before the
    // extraction; see windows_virtual_system_root_argument for the class.
    if windows_virtual_system_root_argument(normalized, env_vars) {
        return true;
    }

    // /mnt/X drive paths need translation for all drive letters.
    // Must be exactly /mnt/X or /mnt/X/... to avoid false matches like /mnt/cfoo.
    if windows_mnt_drive_argument(normalized) {
        return true;
    }

    false
}

/// unixwin/niubash#164: whether a POSIX-shaped argument names a VIRTUAL
/// SYSTEM ROOT — /usr, /etc, /tmp, /home, /bin, ... — a location that
/// exists only in the shell's root map (`shell_path_to_windows`, the same
/// funnel the `cd` builtin resolves through: `cd /usr/bin` reaches the
/// install tree, `pwd` echoes /usr/bin), not on the host filesystem. This
/// is a third POSIX argument shape beside the single-character `/` operand
/// (niubash#153) and the `/X/` drive forms (niubash#62): a drive form
/// names a real host location the child's own POSIX layer resolves
/// (WinuxCmd native_path.cppm normalize_api_operand converts /d/repo/file
/// in-child; MSYS2 runtimes do the same), but no non-shell child maps
/// virtual roots — WinuxCmd falls back to the CURRENT DRIVE root (probed
/// 2026-10-02 against build-dev WinuxCmd 1.0.3: `winuxcmd ls /usr/bin` ->
/// "cannot access '/usr/bin'" while `winuxcmd ls /c/Windows` succeeds),
/// and native exes / cmd.exe have no POSIX layer at all. MSYS confirms
/// the split at its own Win32 boundary: for native children the runtime
/// converts /usr/bin -> <install>/usr/bin and /tmp -> the user temp dir
/// (Git Bash 2026-10-02 probe: `cmd //c echo /usr/bin` prints
/// D:/Git/usr/bin, `/tmp` prints the %TEMP% spelling).
///
/// The targets are exactly the existing root map's entries — this
/// function invents nothing: /tmp and /var/tmp resolve to the per-user
/// temp base (niubash#94), /home to the real home's parent
/// (HOME/USERPROFILE), and the install-tree components {bin,etc,lib,
/// lib64,opt,sbin,usr,var} join below the configured shell root
/// (__RUBASH_SHELL_ROOT / RUBASH_ROOT) with the same Option B gating
/// native children already use (niubash#124(b)). `normalized` must
/// already be
/// backslash-folded; only `/`-prefixed spellings name the namespace.
fn windows_virtual_system_root_argument<S: BuildHasher>(
    normalized: &str,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    if !normalized.starts_with('/') {
        return false;
    }

    // /tmp is a per-user temporary namespace, not part of the install
    // tree (niubash#94): it maps through the temp base even when no shell
    // root is configured, so it is root-map-shaped for every child class.
    if normalized == "/tmp" || normalized.starts_with("/tmp/") {
        return true;
    }

    if normalized == "/var/tmp" || normalized.starts_with("/var/tmp/") {
        return true;
    }

    if normalized == "/home" || normalized.starts_with("/home/") {
        return windows_real_home_path(env_vars).is_some()
            || configured_shell_root(env_vars).is_some();
    }

    if configured_shell_root(env_vars).is_some()
        && matches!(
            normalized.split('/').nth(1),
            Some("bin" | "etc" | "lib" | "lib64" | "opt" | "sbin" | "usr" | "var")
        )
    {
        // Option B (niubash#124(b)): translate shell-root-prefixed operands
        // unconditionally — the previous exists() gate split one argv into
        // mixed dialects (an existing /etc/config became root\etc\config
        // while a missing sibling stayed /etc/...). Only the legacy escape
        // hatch keeps the existence probe.
        return !argv_dialect_legacy(env_vars)
            || shell_path_to_windows(normalized, env_vars).exists();
    }

    false
}

/// WSL drive form `/mnt/X` (and `/mnt/X/...`), for the argv funnel.
///
/// This is the shape `shell_path_to_windows` already maps to `X:\` (see its
/// `/mnt/` branch), so the engine-side translation exists and is tested —
/// what was missing was routing the *external argument* path through it.
/// WinuxCmd cannot resolve the form itself: `normalize_api_operand_w` folds
/// `/cygdrive/d/...` into `/d/...` and then maps a bare `/X/...` drive
/// letter, but its drive-letter test requires the letter to be followed by
/// a separator or end-of-string, which `/mnt/c` (letter `m` followed by
/// `n`) never satisfies. Keeping the operand verbatim for POSIX-aware
/// children therefore handed every applet an unresolvable path
/// (unixwin/WinuxCmd#1145, the `/d/...` sibling).
///
/// Must be exactly `/mnt/X` or `/mnt/X/...`: `/mnt/cfoo` and `/mnt/123` are
/// ordinary POSIX-shaped words, not drive forms.
fn windows_mnt_drive_argument(normalized: &str) -> bool {
    if !normalized.starts_with("/mnt/") || normalized.len() < 6 {
        return false;
    }
    let bytes = normalized.as_bytes();
    bytes[5].is_ascii_alphabetic() && (normalized.len() == 6 || bytes[6] == b'/')
}

/// unixwin/niubash#164: the root-map translation itself for one argv word,
/// applied at the single argv funnel (external_command_for_named_program)
/// so that EVERY non-shell child class receives the same resolved form:
/// the winuxcmd dispatcher and applets under the tree (posix_aware), the
/// cmd.exe command processor (whose slash switches must stay verbatim —
/// only the multi-component root names translate), and plain native exes.
/// GNU hands argv verbatim to execve (execute_cmd.c:6119-6127
/// shell_execve); the only Windows-side rewrites are the ones the child
/// cannot perform itself, and resolving the shell's own virtual namespace
/// is one of them (the applet's native layer covers drive forms and
/// /dev/*, not the roots — see windows_virtual_system_root_argument).
///
/// Returns None when the word keeps its per-child dialect: MSYS/Cygwin
/// drive forms the child's own native layer resolves (`/d/x`,
/// `/cygdrive/d/x` — WinuxCmd `native_path.cppm normalize_api_operand_w`
/// owns both), the bare `/` operand (niubash#153), /dev/* (rubash#120),
/// switches and data words, a leading-backslash spelling (escape data,
/// external_argument_path's rule), a legacy-dialect session
/// (__RUBASH_ARGV_DIALECT=legacy reverts to the pre-fix behavior), or a
/// shell-wrapped child — a child SHELL (ENOEXEC re-entry model,
/// execute_cmd.c:6252) resolves /usr/... through its own identical root
/// map and must see the words verbatim.
///
/// `/mnt/X` WSL drive forms do NOT belong to that verbatim set.
///
/// Why the verbatim set exists at all (niubash#62, the design that produced
/// it): `ls /d/` and `grep -F "/h/"` are textually identical, so the shell
/// cannot separate "drive path" from "pattern" by shape alone. niubash#164
/// resolved that by making the split PER-CHILD rather than per-name-list —
/// one argv arrives in exactly one form, and the child that owns a POSIX
/// layer decodes it. Two constraints bound this fix:
///
/// - niubash#62: "WinuxCmd (coreutils) must NOT change — the rule stays in
///   the shell layer." So this is fixed here, not by teaching WinuxCmd
///   `/mnt`.
/// - niubash#164: "要么都翻、要么都不翻，不应按命令名单切分" — the same path
///   must reach every child class in the same form.
///
/// `/mnt/X` satisfies neither half of the verbatim premise. WinuxCmd's
/// `native_path.cppm normalize_api_operand_w` folds `/cygdrive/d/...` into
/// `/d/...` and then maps a bare `/X/...` drive letter, but its letter test
/// requires a separator or end-of-string after the letter — `mnt` does not
/// satisfy it, and a repo-wide code search for `mnt` under unixwin/WinuxCmd
/// returns only docs and scripts, no parsing arm. No native exe has a POSIX
/// layer at all. So unlike `/d/x` and `/cygdrive/d/x`, `/mnt/X` is resolved
/// by NOBODY on the child side and must be translated engine-side for every
/// child class, exactly like the virtual system roots.
///
/// `cd` never exposed the gap: the builtin resolves through
/// `shell_path_to_windows`, which does own a `/mnt` branch, so the split
/// only surfaces once the same path is handed to an external child
/// (`cd /mnt/c` worked while `ls /mnt/c` and every other applet failed).
/// unixwin/WinuxCmd#1145 is the `/d/...` sibling of this gap.
#[cfg(windows)]
fn translated_virtual_system_root_argument<S: BuildHasher>(
    arg: &str,
    shell_wrapped: bool,
    env_vars: &HashMap<String, String, S>,
) -> Option<String> {
    if shell_wrapped || argv_dialect_legacy(env_vars) || !arg.starts_with('/') {
        return None;
    }
    let normalized = arg.replace('\\', "/");
    (windows_virtual_system_root_argument(&normalized, env_vars)
        || windows_mnt_drive_argument(&normalized))
    .then(|| {
        // niubash#177: the translated spelling goes through the operand
        // resolution so a WinuxCmd-tree file operand (`/usr/bin/seq`, only
        // `seq.exe` on disk) reaches the child in the spelling it can
        // open. Existence-checked: existing files, directories and
        // neither-spelling misses keep the plain translated form.
        windows_operand_file_path(shell_path_to_windows(arg, env_vars), env_vars)
            .to_string_lossy()
            .into_owned()
    })
}

/// unixwin/niubash#346: whether an argument is a shell-tree spelling — the
/// bare `/`, a virtual system root (`/usr`, `/etc`, `/tmp`, `/var/tmp`,
/// `/home`, `/bin`, ...), the `/mnt/X` WSL drive form, or `/dev/*`. The
/// bundled coreutils (WinuxCmd) resolve these through their own shell-tree
/// layer (`native_path.cppm shell_tree_to_native_w`), so they must reach such
/// a child verbatim. Every other child class still gets the native form via
/// `translated_virtual_system_root_argument` plus `external_argument_path`.
///
/// Drive forms (`/d/x`, `/cygdrive/d/x`) are deliberately NOT included: they
/// keep the engine translation from rubash#592, so the coreutils still receive
/// the Windows spelling today's shipped toolchain is guaranteed to open.
#[cfg(windows)]
fn windows_shell_namespace_argument<S: BuildHasher>(
    arg: &str,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    if !arg.starts_with('/') {
        return false;
    }
    let normalized = arg.replace('\\', "/");
    if normalized == "/" {
        return true;
    }
    if normalized == "/dev" || normalized.starts_with("/dev/") {
        return true;
    }
    windows_virtual_system_root_argument(&normalized, env_vars)
        || windows_mnt_drive_argument(&normalized)
}

fn dispatcher_command_name(command_name: &str) -> String {
    if let Some(name) = logical_bin_command_name_any_platform(command_name) {
        return name;
    }
    command_name
        .replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or(command_name)
        .to_string()
}

fn logical_bin_command_name_any_platform(name: &str) -> Option<String> {
    let normalized = name.replace('\\', "/");
    let rest = normalized
        .strip_prefix("/bin/")
        .or_else(|| normalized.strip_prefix("/usr/bin/"))
        .or_else(|| normalized.strip_prefix("/usr/local/bin/"))?;
    if rest.is_empty() || rest.contains('/') || rest.contains('\\') {
        return None;
    }
    Some(rest.to_string())
}

fn current_shell_processor() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

fn is_windows_powershell_script(path: &Path) -> bool {
    cfg!(windows)
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ps1"))
}

fn is_windows_batch_file(path: &Path) -> bool {
    cfg!(windows)
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "bat" | "cmd"))
}

fn windows_powershell_processor<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> PathBuf {
    find_user_command("pwsh", env_vars)
        .or_else(|| find_user_command("powershell", env_vars))
        .or_else(|| {
            let system_root = env_vars
                .get("SystemRoot")
                .or_else(|| env_vars.get("WINDIR"))
                .cloned()
                .or_else(|| crate::executor::session_env::active_session_env_var("SystemRoot"))
                .or_else(|| crate::executor::session_env::active_session_env_var("WINDIR"))?;
            let path = PathBuf::from(system_root)
                .join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe");
            path.is_file().then_some(path)
        })
        .unwrap_or_else(|| PathBuf::from("pwsh"))
}

fn windows_command_processor() -> PathBuf {
    crate::executor::session_env::active_session_env_var("ComSpec")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32\cmd.exe"))
}

fn is_windows_command_processor(path: &Path) -> bool {
    cfg!(windows)
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("cmd.exe"))
}

fn cmd_compatible_windows_path(path: &Path) -> PathBuf {
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if !cfg!(windows) {
        return path;
    }

    let value = path.to_string_lossy();
    if let Some(rest) = value.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = value.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path
}

#[cfg(windows)]
pub fn apply_required_windows_child_environment<S: BuildHasher>(
    process: &mut Command,
    env_vars: &HashMap<String, String, S>,
) {
    for (name, value) in required_windows_child_environment_pairs(env_vars) {
        process.env(name, value);
    }
}

/// The data form of [`apply_required_windows_child_environment`]:
/// the (name, value) pairs it would set on a child, in its order.
/// The two forms share this one body.
#[cfg(windows)]
pub fn required_windows_child_environment_pairs<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for name in ["SystemRoot", "WINDIR", "ComSpec"] {
        let value = env_vars
            .get(name)
            .cloned()
            .or_else(|| crate::executor::session_env::active_session_env_var(name));
        if let Some(value) = value {
            if !value.contains('\0') {
                pairs.push((name.to_string(), value));
            }
        }
    }

    let home = env_vars
        .get("USERPROFILE")
        .cloned()
        .or_else(|| crate::executor::session_env::active_session_env_var("USERPROFILE"))
        .or_else(|| {
            env_vars.get("HOME").map(|value| {
                shell_path_to_windows(value, env_vars)
                    .to_string_lossy()
                    .into_owned()
            })
        });

    if let Some(home) = home.filter(|value| !value.trim().is_empty() && !value.contains('\0')) {
        let native_home = home.replace('/', "\\");
        // GNU variables.c make_env_array_from_var_list copies the value cell
        // byte-for-byte: an explicitly exported HOME (any form) wins over
        // any derived default. Fill-if-missing mirrors the env-builtin
        // path's materialize_required_windows_env or_insert semantics — the
        // previous unconditional clobber replaced a user's POSIX-form HOME
        // with the USERPROFILE-derived native form on every spawn (the
        // rubash#329 source-(a) family, niubash#149), and the drive colon
        // then broke child scripts splicing $HOME into s:...: patterns.
        if !env_vars.contains_key("USERPROFILE") {
            pairs.push(("USERPROFILE".to_string(), native_home.clone()));
        }
        if !env_vars.contains_key("HOME") {
            pairs.push(("HOME".to_string(), native_home.clone()));
        }
        if let Some((drive, path)) = windows_drive_and_home_path(&native_home) {
            if !env_vars.contains_key("HOMEDRIVE") {
                pairs.push(("HOMEDRIVE".to_string(), drive));
            }
            if !env_vars.contains_key("HOMEPATH") {
                pairs.push(("HOMEPATH".to_string(), path));
            }
        }
        let base = native_home.trim_end_matches('\\');
        if !env_vars.contains_key("APPDATA") {
            pairs.push(("APPDATA".to_string(), format!("{base}\\AppData\\Roaming")));
        }
        if !env_vars.contains_key("LOCALAPPDATA") {
            pairs.push((
                "LOCALAPPDATA".to_string(),
                format!("{base}\\AppData\\Local"),
            ));
        }
    }
    pairs
}

#[cfg(not(windows))]
pub fn apply_required_windows_child_environment<S: BuildHasher>(
    _process: &mut Command,
    _env_vars: &HashMap<String, String, S>,
) {
}

#[cfg(not(windows))]
pub fn required_windows_child_environment_pairs<S: BuildHasher>(
    _env_vars: &HashMap<String, String, S>,
) -> Vec<(String, String)> {
    Vec::new()
}

#[cfg(windows)]
fn windows_drive_and_home_path(path: &str) -> Option<(String, String)> {
    let bytes = path.as_bytes();
    if bytes.len() < 3 || bytes[1] != b':' || !bytes[0].is_ascii_alphabetic() {
        return None;
    }
    let drive = path[..2].to_string();
    let rest = path[2..].trim_start_matches(['\\', '/']);
    Some((drive, format!("\\{}", rest.replace('/', "\\"))))
}

/// GNU findcmd.c:113 file_status: FS_EXECABLE requires eaccess(name, X_OK)
/// == 0 (the access() fallback branch at findcmd.c:156-157). Real-uid
/// access matches that fallback; the effective-uid variant only differs for
/// setuid shells.
#[cfg(unix)]
fn file_is_executable(path: &Path) -> bool {
    let Ok(cpath) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
        return false;
    };
    unsafe { libc::access(cpath.as_ptr(), libc::X_OK) == 0 }
}

/// GNU hashcmd.c phash_search: `hash -t` resolves a stored relative path
/// through its `./`-prefixed form when that form is executable.
/// GNU findcmd.c:214-223 `executable_file` requires FS_EXECABLE **and**
/// not a directory: a bare access(X_OK) admits every directory (search
/// permission), which made `phash_search_spelling` return `"./"` for a
/// stored empty path (rubash#3824) and let `hash`/`type -a` accept
/// non-executable files (rubash#3825). `is_dir` stats through symlinks,
/// matching file_status's stat: a symlink to a directory is out, a
/// symlink to an executable file is in, a dangling symlink fails access.
#[cfg(unix)]
pub(crate) fn is_executable_file(path: &Path) -> bool {
    !path.is_dir() && file_is_executable(path)
}

#[cfg(not(unix))]
pub(crate) fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

/// The completion-listing face of command executability — GNU
/// bashline.c:2005 command_word_completion_function lists PATH files
/// through findcmd.c file_status, which requires the execute bit
/// (findcmd.c:104-135). This is NOT [`is_executable_file`]:
///
/// - Unix: access X_OK (symlink-following per rubash#1265) MINUS
///   directories: findcmd.c file_status stats first and returns
///   FS_EXISTS|FS_DIRECTORY for a directory — "not 'executable' in the
///   sense of the shell" — while a bare access(X_OK) admits every
///   directory (search permission), which listed PATH directories as
///   command candidates (rubash#2600; the Windows arm below has
///   always excluded them). `is_dir` stats through symlinks, matching
///   file_status's stat: a symlink to a directory is out, a symlink
///   to an executable file is in, a dangling symlink fails access.
/// - Windows: there is no execute bit, and a bare `is_file()` admits
///   every data file in every PATH directory (C:\Windows\System32 alone
///   contributes ~4700 DLL/PNG/MOF "commands" to `compgen -c`, niubash
///   #803). The Windows executability rule is the spawn rule
///   `executable_candidate` applies: an extension in PATHEXT
///   (exe/com/bat/cmd/ps1, `executable_extensions`), or no extension at
///   all (CreateProcess starts extensionless PE images, and the engine's
///   own resolution accepts the bare file after its PATHEXT probes).
///   Data files (.dll/.png/.mof/.json/...) are not commands.
#[cfg(unix)]
pub(crate) fn completion_executable_qualifies<S: BuildHasher>(
    path: &Path,
    _env_vars: &HashMap<String, String, S>,
) -> bool {
    !path.is_dir() && is_executable_file(path)
}

#[cfg(not(unix))]
pub(crate) fn completion_executable_qualifies<S: BuildHasher>(
    path: &Path,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    if path.is_dir() || !path.is_file() {
        return false;
    }
    match path.extension().and_then(|ext| ext.to_str()) {
        None => true,
        Some(ext) => {
            let lower = ext.to_ascii_lowercase();
            executable_extensions(env_vars)
                .iter()
                .any(|candidate| candidate.eq_ignore_ascii_case(&lower))
        }
    }
}

/// Issue #2093: the literal-file existence gate for the registry's
/// `SlashKind::RedirectToBuiltin` spellings (/bin and /usr/bin of
/// echo, printf, pwd). GNU findcmd.c:383-385 treats a slash-bearing
/// word as an absolute program — search_for_command hands it to execve
/// verbatim, so when the path names a real file, that FILE answers
/// (--help/--version banners, no shell-option sensitivity, physical
/// pwd) and the builtin claim must stand down. The probe is exactly
/// the literal resolution `find_user_command_uncached`'s slash branch
/// performs FIRST (anchor_at_session_cwd over shell_path_to_windows,
/// then executable_candidate) — deliberately without that branch's
/// Windows basename-PATH fallbacks, so a PATH-resolvable `echo` with
/// no literal file at the translated spelling keeps the emulated
/// answer (the Windows no-/bin default stays a redirect). An existing
/// but non-executable literal file also keeps the redirect, per the
/// issue's two-clause gate (存在且可执行 -> 真实 exec，缺席 -> 维持改道).
pub(crate) fn literal_executable_file<S: BuildHasher>(
    spelling: &str,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    let candidate = anchor_at_session_cwd(shell_path_to_windows(spelling, env_vars), env_vars);
    executable_candidate(&candidate, env_vars).is_some()
}

/// rubash#2717: GNU findcmd.c file_status qualification for a
/// slash-bearing name at the DESCRIBE faces (builtins/type.def
/// describe_command): an absolute_program name is reported only
/// when file_status grants FS_EXECABLE — an existing, executable,
/// non-directory file. file_status never sets FS_EXECABLE for a
/// directory, and a missing or non-executable file earns no report
/// at all — unlike the slash-free PATH walk, whose file_to_lose_on
/// hit IS reported (findcmd.c:591/695); execution keeps that
/// lose-on semantics, only the describe faces qualify here. The
/// probe folds the stored E400 pair (rubash#3076) and anchors at
/// the session cwd, exactly like find_user_command's slash branch.
pub(crate) fn slash_name_is_describable<S: BuildHasher>(
    spelling: &str,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    let folded = crate::executor::substitution_metadata::fold_literal_char_escapes(spelling);
    let candidate = anchor_at_session_cwd(shell_path_to_windows(&folded, env_vars), env_vars);
    #[cfg(unix)]
    {
        std::fs::metadata(&candidate)
            .is_ok_and(|meta| meta.is_file() && file_is_executable(&candidate))
    }
    #[cfg(not(unix))]
    {
        executable_candidate(&candidate, env_vars).is_some()
    }
}

fn executable_candidate<S: BuildHasher>(
    path: &Path,
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    // Extensionless names probe every PATHEXT candidate before the bare file
    // (native wrappers like `code.cmd` win over an extensionless `code`).
    // The post-is_file pass below must not repeat that same scan on a miss.
    let probed_extensions = cfg!(windows) && path.extension().is_none();
    if probed_extensions {
        if let Some(candidate) = executable_extension_candidate(path, env_vars) {
            return Some(candidate);
        }
    }

    if path.is_file() {
        return Some(path.to_path_buf());
    }

    if cfg!(windows) && !probed_extensions {
        return executable_extension_candidate(path, env_vars);
    }

    None
}

fn executable_extension_candidate<S: BuildHasher>(
    path: &Path,
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    for ext in executable_extensions(env_vars) {
        let candidate = path.with_extension(ext);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn executable_extensions<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> Vec<String> {
    let mut exts = env_vars
        .get("PATHEXT")
        .cloned()
        .or_else(|| crate::executor::session_env::active_session_env_var("PATHEXT"))
        .map(|value| {
            value
                .split(';')
                .filter_map(|ext| ext.trim().trim_start_matches('.').split_whitespace().next())
                .filter(|ext| !ext.is_empty())
                .map(str::to_ascii_lowercase)
                .collect()
        })
        .unwrap_or_else(|| vec!["exe".into(), "com".into(), "bat".into(), "cmd".into()]);

    for ext in ["exe", "com", "bat", "cmd", "ps1"] {
        if !exts
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(ext))
        {
            exts.push(ext.into());
        }
    }
    exts
}

/// unixwin/niubash#177: the DATA-OPERAND form of the Win32 executable
/// extension resolution — the read-side counterpart of
/// `executable_candidate` above, which already covers command NAMES (PATH
/// lookup, `test -x`) and `shell_path_to_windows_for_lookup`.
///
/// GNU opens what it is handed verbatim: execve gets the word bytes
/// (execute_cmd.c:6128 `execve (command, args, env)` inside shell_execve)
/// and redir_open opens the expanded filename without rewriting
/// (redir.c:675, redir.c:702). On POSIX a `/usr/bin/seq` operand IS the
/// file; on Windows the Win32/NTFS namespace stores it as `seq.exe`, and
/// the POSIX layer must bridge that at its Win32 boundary — which is what
/// MSYS does: its runtime resolves an absent as-spelled name to the
/// existing `<name>.exe` (live probe on this machine, 2026-10-02: Git
/// Bash's MSYS head.exe, handed `D:\...\usr\bin\seq` with only
/// `seq.exe` on disk, opens it and reads the exe bytes — the fallback is
/// in the MSYS runtime, not in coreutils). WinuxCmd applets have no such
/// runtime layer, so the translation layer must hand them the resolved
/// spelling itself: `head -1 /usr/bin/seq` under the root map used to
/// open `...\usr\bin\seq` and fail with "cannot open" (niubash#177) while
/// `test -f /usr/bin/seq` answered YES through the lookup form above —
/// one namespace, two contradictory views.
///
/// Order is the MSYS open/exec order, existence-checked both ways:
/// 1. as-spelled exists (file, directory, symlink): hand exactly that
///    spelling. A directory `seq` is the operand — it is never swapped
///    for a coincidental `seq.exe` (directory operands `ls /usr/bin`,
///    `cp x /etc` keep working with NO suffix appended);
/// 2. else the shell's own candidate set (`executable_candidate` — the
///    same resolution `test`/hash/PATH lookup apply, so children see the
///    namespace the shell's internal lookups see) picks the first
///    existing PATHEXT spelling;
/// 3. else the AS-SPELLED form stands — never a blind append: a name
///    missing under both spellings errors in the child exactly as it did
///    before this resolution existed.
pub(crate) fn windows_operand_file_path<S: BuildHasher>(
    path: PathBuf,
    env_vars: &HashMap<String, String, S>,
) -> PathBuf {
    if !cfg!(windows) {
        return path;
    }
    if path.exists() {
        return path;
    }
    executable_candidate(&path, env_vars).unwrap_or(path)
}

fn find_standard_unix_shell() -> Option<PathBuf> {
    if cfg!(windows) {
        return None;
    }

    ["/bin/sh", "/usr/bin/sh", "/bin/bash", "/usr/bin/bash"]
        .into_iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
}

pub(crate) fn has_path_separator(name: &str) -> bool {
    // GNU general.c:843 absolute_program(): only `/` makes a name absolute,
    // except under __MSYS__ where `\\` counts too — exactly the Windows /
    // unix split below. On unix `foo\bar` is an ordinary filename looked up
    // in PATH, not a path-bearing name.
    if cfg!(windows) {
        name.contains('/') || name.contains('\\')
    } else {
        name.contains('/')
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn is_standard_unix_bash_path(name: &str) -> bool {
    matches!(
        name.replace('\\', "/").as_str(),
        "/bin/bash" | "/usr/bin/bash"
    )
}

/// Basename of a single-component `/bin/X` or `/usr/bin/X` absolute path.
/// Deeper paths (`/bin/foo/bar`) return None: they are real filesystem
/// locations, not entries in the system tool namespace.
#[cfg(windows)]
fn unix_bin_basename(name: &str) -> Option<&str> {
    let normalized = name.replace('\\', "/");
    let base = normalized
        .strip_prefix("/bin/")
        .or_else(|| normalized.strip_prefix("/usr/bin/"))?;
    if base.is_empty() || base.contains('/') {
        return None;
    }
    // `normalized` is a local String; return the basename taken from
    // `name` itself so the borrowed tail outlives the function.
    name.rsplit(['/', '\\'])
        .next()
        .filter(|base| !base.is_empty())
}

/// Whether a funnel resolution names an existing file to open
/// (Read) or the place a file is created/updated (Write). The
/// dual-layer /etc machine fallback is a Read affordance only:
/// a Write resolution always lands on the user layer, so a
/// redirect can never create or truncate a file in the read-only
/// machine layer (niubash#1144).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShellPathIntent {
    Read,
    Write,
}

pub(crate) fn shell_path_to_windows<S: BuildHasher>(
    path: &str,
    env_vars: &HashMap<String, String, S>,
) -> PathBuf {
    shell_path_to_windows_with_intent(path, env_vars, ShellPathIntent::Read)
}

/// The write-intent form of [`shell_path_to_windows`]: identical
/// mapping, except the /etc machine-layer fallback never applies.
pub(crate) fn shell_path_to_windows_for_write<S: BuildHasher>(
    path: &str,
    env_vars: &HashMap<String, String, S>,
) -> PathBuf {
    shell_path_to_windows_with_intent(path, env_vars, ShellPathIntent::Write)
}

pub(crate) fn shell_path_to_windows_with_intent<S: BuildHasher>(
    path: &str,
    env_vars: &HashMap<String, String, S>,
    intent: ShellPathIntent,
) -> PathBuf {
    let mapped = shell_path_to_windows_inner(path, env_vars, intent);
    if cfg!(windows) {
        map_ntfs_colon_components(mapped)
    } else {
        mapped
    }
}

/// Build a filesystem path from a name finalized by
/// [`crate::executor::substitution_metadata::fold_literal_char_escapes`].
/// On unix the bytes come from `folded_name_to_path_bytes`, so byte
/// chars emit their raw byte (GNU redir.c:298 / findcmd.c:623 pass the
/// name bytes verbatim); on Windows the folded string is already the
/// WTF-8 path spelling, so the string form is used unchanged.
/// Callers must gate on transport presence (see
/// `folded_name_to_path_bytes`): only a name that went through folding
/// may take this route. (rubash#3104 p23)
pub(crate) fn path_buf_from_folded_name(text: &str) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(
            &crate::executor::substitution_metadata::folded_name_to_path_bytes(text),
        ))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(text)
    }
}

/// rubash#359: on Windows the Win32/NTFS layer reads `:` in a path
/// component as the `name:stream` alternate-data-stream separator. A legal
/// POSIX filename like `2026-09-30 14:48:26 UTC.log` therefore fails open()
/// with EINVAL ("Invalid argument") — a single-colon name "succeeds" but
/// silently targets an ADS on a different host file. GNU bash has no such
/// rule (redir.c:298 redirection_expand expands the target as one word and
/// redir.c:706 redir_open passes it to open(2) verbatim; `:` is an ordinary
/// filename byte), and MSYS2/cygwin — the reference Windows POSIX layer —
/// stores such names by encoding `:` as U+F03A from the Unicode
/// private-use area in EVERY component (verified on this volume: Git
/// Bash's `a:b.log` occupies the on-disk name `61 F03A 62 2E 6C 6F 67`,
/// and its `x:y/z` tree is `x<F03A>y/z`, reachable by lookup under the
/// same spelling). Do the same in this, the single shell-name -> NT-name
/// funnel, so every consumer (redirect open, test/cd/stat, glob directory
/// walks) agrees on one backing file. `shell_path_display_from_windows`
/// reverses the encoding for shell-visible names (a plain replace, so it
/// already decodes at this same per-component granularity).
///
/// rubash#4188: the mapping used to stop at the final component, which
/// left every non-final colon literal — a directory the shell itself had
/// just created per-component (the named-mkdir chain, #4150) was
/// unreachable by lookup (`[ -d x:y/z ]`, `cd`, `ls` all missed). The
/// mapping is now per-component. The one exemption is the path's own
/// drive designator in its absolute form (`D:\`, `D:/`, also behind a
/// verbatim/device prefix `\\?\D:\`): that colon is the drive syntax,
/// not a filename byte. A bare `C:` reaching this funnel is a RELATIVE
/// colon name — the #4150 control shape, where Git Bash creates the
/// encoded name in the cwd — and a drive-relative `C:foo` or a
/// designator-shaped component mid-path is an ordinary colon component;
/// both encode like any other component.
fn map_ntfs_colon_components(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if !text.contains(':') {
        return path;
    }
    // Byte offset where the filename components begin: skip a verbatim
    // or device-namespace prefix (`\\?\`, `\\.\`, either slash flavor),
    // then a drive designator — but only in its absolute form, i.e.
    // followed by a separator. All prefix bytes are ASCII, so the
    // offsets are char boundaries.
    let bytes = text.as_bytes();
    let mut start = 0;
    if bytes.len() >= 4
        && matches!(bytes[0], b'\\' | b'/')
        && matches!(bytes[1], b'\\' | b'/')
        && matches!(bytes[2], b'?' | b'.')
        && matches!(bytes[3], b'\\' | b'/')
    {
        start = 4;
    }
    if bytes.len() >= start + 3
        && bytes[start].is_ascii_alphabetic()
        && bytes[start + 1] == b':'
        && matches!(bytes[start + 2], b'\\' | b'/')
    {
        start += 2;
    }
    if !text[start..].contains(':') {
        return path;
    }
    PathBuf::from(format!(
        "{}{}",
        &text[..start],
        text[start..].replace(':', "\u{F03A}")
    ))
}

fn shell_path_to_windows_inner<S: BuildHasher>(
    path: &str,
    env_vars: &HashMap<String, String, S>,
    intent: ShellPathIntent,
) -> PathBuf {
    // On Windows, a single leading backslash indicates a UNC path whose
    // prefix was consumed by shell backslash escaping.  For example, the
    // user types `cd \\DFDB-A1`, bash escaping reduces `\\` to `\`, and
    // the cd builtin receives `\DFDB-A1`.  Restore the UNC prefix so the
    // path is not misinterpreted as a logical-shell-relative path under
    // the shell root.  Paths like `\C:\...` (root-relative with drive
    // letter) are left to the normal normalization path.
    if cfg!(windows) && path.starts_with('\\') && !path.starts_with("\\\\") {
        let rest = &path[1..];
        if !(rest.len() >= 2
            && rest.as_bytes()[0].is_ascii_alphabetic()
            && rest.as_bytes()[1] == b':')
        {
            return PathBuf::from(format!("\\\\{}", rest));
        }
    }

    let normalized = path.replace('\\', "/");
    let shell_root = configured_shell_root(env_vars);

    if cfg!(windows) && (normalized == "/dev/null" || normalized.eq_ignore_ascii_case("NUL")) {
        return PathBuf::from("NUL");
    }

    // Map the standard I/O pseudo-devices to Windows console devices,
    // minted in device-namespace form (`\\.\...`). The namespace form
    // is absolute, so no consumer can anchor it at a cwd: the bare
    // relative products this arm used to return (CON / CONIN$ /
    // CONOUT$) were cwd-joined by session_path and by
    // process-cwd-relative opens, and a directory-qualified
    // `C:\dir\CON` is an ordinary file on Windows, not the console —
    // `echo x > /dev/tty` created a real ./CON file (rubash#4151).
    // The device namespace names the console object itself from any
    // directory (crate::fd::is_dos_device_path already recognizes
    // the `\\.\` form). CON resolves to the input buffer under
    // GENERIC_READ and the screen buffer under GENERIC_WRITE, so a
    // single name covers `< /dev/tty` and `> /dev/tty` alike (GNU
    // open("/dev/tty") binds the controlling terminal). The /dev/std*
    // members name fds, not the console: every redirect face
    // classifies them through special_paths::fd_alias_target before
    // any filesystem open (redir.c:601 `_redir_special_filenames`),
    // so this mapping is the operand faces' landing (the emulated
    // file builtins and friends), never a redirect's.
    if cfg!(windows) {
        match normalized.as_str() {
            "/dev/stdin" => return PathBuf::from(r"\\.\CONIN$"),
            "/dev/stdout" | "/dev/stderr" => return PathBuf::from(r"\\.\CONOUT$"),
            "/dev/tty" => return PathBuf::from(r"\\.\CON"),
            _ => {}
        }
    }

    // /dev/shm is the POSIX shared-memory tmpfs (rubash#1899). It is a
    // real, writable directory namespace — not a capability device —
    // so it must not fall into the /dev sentinel arm below (which made
    // every /dev/shm file an unsupported-device error and sent data
    // to a literal enclave path instead). Like /var/tmp it plays the
    // temporary-files role in the simulation: a lazily materialized
    // directory below the per-user temp base (<temp>/dev/shm), kept
    // distinct from both /tmp and /var/tmp. This arm sits ahead of the
    // /dev arm for that reason.
    if cfg!(windows) && (normalized == "/dev/shm" || normalized.starts_with("/dev/shm/")) {
        if let Some(shm) = windows_shm_dir() {
            // Lazy materialization, same discipline as /var/tmp
            // (rubash#328): create only when a /dev/shm path is
            // actually resolved.
            let _ = std::fs::create_dir_all(&shm);
            return if normalized == "/dev/shm" {
                shm
            } else {
                shm.join(normalized.strip_prefix("/dev/shm/").unwrap_or_default())
            };
        }
    }

    // `/dev` is a capability namespace. Only specific /dev paths are mapped
    // on Windows; do not let unsupported fd/tty spellings become ordinary
    // files below the logical root.
    if cfg!(windows) && (normalized == "/dev" || normalized.starts_with("/dev/")) {
        return PathBuf::from(r"\\.\RUBASH_UNSUPPORTED_DEVICE");
    }

    if cfg!(windows) {
        if let Some(index) = windows_drive_absolute_tail_index(&normalized) {
            return PathBuf::from(normalized[index..].replace('/', "\\"));
        }
    }

    // rubash#566: the BARE drive root `/c` (no trailing slash, no further
    // component) is the same drive-form operand as `/c/` — boundary
    // contract B① accepts both spellings (`/c/...`, `/c/`, `/c/.`, `/D`
    // case-insensitive). The old `len() >= 3 && bytes[2] == b'/'` gate let
    // the two-letter spelling slip past this arm into the shell-root
    // mapping, where `map_logical_path` resolved it to <root>/c → ENOENT
    // (`cd /c` failed while `cd /c/` worked; a root that happens to carry
    // a `d/` directory made `cd /d` "work" by accident). Map the bare form
    // to the drive root exactly like its slashed sibling.
    if cfg!(windows)
        && normalized.len() >= 2
        && normalized.as_bytes()[0] == b'/'
        && normalized.as_bytes()[1].is_ascii_alphabetic()
        && (normalized.len() == 2 || normalized.as_bytes()[2] == b'/')
    {
        let drive = normalized.as_bytes()[1] as char;
        if normalized.len() == 2 {
            return PathBuf::from(format!("{}:\\", drive.to_ascii_uppercase()));
        }
        return PathBuf::from(
            format!("{}:\\{}", drive.to_ascii_uppercase(), &normalized[3..]).replace('/', "\\"),
        );
    }

    // Map /mnt/X drive paths to Windows drive letters (WSL-style convention).
    // This is a logical mapping, not a real directory - similar to /c/ -> C:\
    // Supports both /mnt/c and /mnt/c/some/path forms for all drive letters.
    // Must be exactly /mnt/X or /mnt/X/... to avoid false matches like /mnt/cfoo.
    if cfg!(windows) && normalized.starts_with("/mnt/") && normalized.len() >= 6 {
        let bytes = normalized.as_bytes();
        if bytes[5].is_ascii_alphabetic() && (normalized.len() == 6 || bytes[6] == b'/') {
            let drive = bytes[5] as char;
            let rest = if normalized.len() > 6 {
                normalized[7..].trim_start_matches('/')
            } else {
                ""
            };
            if rest.is_empty() {
                return PathBuf::from(format!("{}:\\", drive.to_ascii_uppercase()));
            } else {
                return PathBuf::from(
                    format!("{}:\\{}", drive.to_ascii_uppercase(), rest).replace('/', "\\"),
                );
            }
        }
    }

    // Map /cygdrive/X drive paths to Windows drive letters (Cygwin-style
    // convention), exactly parallel to the /mnt/ branch above.
    // rubash#850: rubash's in-shell normalization had a /mnt arm but no
    // /cygdrive arm, so `cd`/`test`/`[[ ]]`/`source`/redirects reported
    // ENOENT for a path the bundled winuxcmd applets (ls/cat/cp, whose
    // normalize_api_operand_w already folds /cygdrive/d/... into /d/...)
    // resolved fine — the same path answered two ways depending on which
    // layer handled it. `/cygdrive/d/repo` folds to `D:\repo`.
    // Must be exactly /cygdrive/X or /cygdrive/X/... to avoid false
    // matches like /cygdrive/cfoo.
    if cfg!(windows) && normalized.starts_with("/cygdrive/") && normalized.len() >= 11 {
        let bytes = normalized.as_bytes();
        if bytes[10].is_ascii_alphabetic() && (normalized.len() == 11 || bytes[11] == b'/') {
            let drive = bytes[10] as char;
            let rest = if normalized.len() > 11 {
                normalized[12..].trim_start_matches('/')
            } else {
                ""
            };
            if rest.is_empty() {
                return PathBuf::from(format!("{}:\\", drive.to_ascii_uppercase()));
            } else {
                return PathBuf::from(
                    format!("{}:\\{}", drive.to_ascii_uppercase(), rest).replace('/', "\\"),
                );
            }
        }
    }

    // /tmp is a per-user temporary namespace, not part of the simulated
    // install tree. Resolve it through TMPDIR (or the process temp dir)
    // even when a shell root is configured: a root below a non-user-writable
    // install dir (e.g. C:\Program Files\Niubash) would otherwise leave
    // /tmp read-only (unixwin/niubash#94).
    if cfg!(windows) && normalized == "/tmp" {
        return windows_tmp_base(env_vars);
    }

    if cfg!(windows) {
        if let Some(rest) = normalized.strip_prefix("/tmp/") {
            return windows_tmp_base(env_vars).join(rest);
        }
    }

    // /var/tmp plays the same temporary-files role as /tmp in GNU tests
    // (vredir.tests and friends default TMPDIR:=/var/tmp). It lives beside
    // the per-user temp base rather than under the shell root for the same
    // writability reason: /var/tmp/<x> resolves under
    // <safe-temp>/var/tmp/<x>, which keeps it distinct from /tmp
    // (=<safe-temp> itself) and away from the generic file names other
    // Windows processes create directly in %TEMP%.
    if cfg!(windows) && (normalized == "/var/tmp" || normalized.starts_with("/var/tmp/")) {
        if let Some(var_tmp) = windows_var_tmp_dir() {
            // Lazy materialization (rubash#328): the backing directory is
            // created only when a /var/tmp path is actually resolved — GNU
            // creates nothing at startup and an eager create_dir_all below
            // every TMPDIR (including a caller-owned cwd) leaked a visible
            // `var' entry into `ls'/glob output of untouched directories.
            // create_dir_all on the existing directory is a no-op, so
            // repeated /var/tmp resolution costs one metadata check.
            let _ = std::fs::create_dir_all(&var_tmp);
            return if normalized == "/var/tmp" {
                var_tmp
            } else {
                var_tmp.join(normalized.strip_prefix("/var/tmp/").unwrap_or_default())
            };
        }
    }

    if cfg!(windows) {
        if let Some(mapped) = map_windows_home_path(&normalized, env_vars) {
            return mapped;
        }
    }

    // Logical POSIX bin dirs name the system toolset namespace. With no
    // configured shell root, `PATH=/bin:/usr/bin` (invocation.tests) or
    // `/bin/ls` must still reach the host's POSIX utilities — map them to
    // the toolset directory discovered from the real PATH, the same
    // provider standard_path uses for `command -p`.
    if cfg!(windows) && shell_root.is_none() {
        #[cfg(windows)]
        if let Some(dir) = windows_posix_tools_dir(env_vars) {
            const POSIX_BIN_DIRS: &[&str] = &[
                "/bin",
                "/usr/bin",
                "/usr/local/bin",
                "/sbin",
                "/usr/sbin",
                "/usr/local/sbin",
            ];
            for base in POSIX_BIN_DIRS {
                if normalized == *base {
                    return dir;
                }
                if let Some(rest) = normalized
                    .strip_prefix(base)
                    .filter(|rest| rest.starts_with('/'))
                {
                    let candidate = dir.join(rest.trim_start_matches('/').replace('/', "\\"));
                    // The toolset holds `X.exe`; the logical name is bare.
                    // Probe extensions so `/bin/sh` resolves to the real
                    // file — GNU open(2) then reports ENOTDIR for `cd`,
                    // not ENOENT (errors.tests:225).
                    if let Some(found) = executable_candidate(&candidate, env_vars) {
                        return found;
                    }
                    return candidate;
                }
            }
        }
    }

    if let Some(root) = shell_root {
        if let Some(mapped) = map_logical_path(&normalized, &root) {
            // Dual-layer /etc fallback (niubash#1144): when a machine
            // layer is configured, an /etc path that the user layer
            // lacks resolves to the machine layer's file instead.
            // The gate is existence on both sides, so a path missing
            // in both layers keeps the user-layer mapping, and
            // nothing outside /etc is ever redirected. The fallback
            // is READ-ONLY: a write-intent resolution (redirect and
            // creation targets) skips it entirely, so creating or
            // truncating a machine-only /etc path lands on the user
            // layer instead of touching the shared install tree.
            if intent == ShellPathIntent::Read
                && (normalized == "/etc" || normalized.starts_with("/etc/"))
            {
                if let Some(machine_root) = configured_machine_shell_root(env_vars) {
                    if !mapped.exists() {
                        if let Some(machine_mapped) = map_logical_path(&normalized, &machine_root) {
                            if machine_mapped.exists() {
                                return machine_mapped;
                            }
                        }
                    }
                }
            }
            return mapped;
        }
    }

    PathBuf::from(shell_path_from_shell_name(path))
}

const WINDOWS_LITERAL_STAR: &str = "%RUBASH_STAR%";
const WINDOWS_LITERAL_QUESTION: &str = "%RUBASH_QMARK%";

fn shell_path_from_shell_name(path: &str) -> String {
    if cfg!(windows) {
        // Path conversion must not rewrite wildcard characters in ordinary data.
        // Globbing is handled before this boundary, while native programs need
        // literal * and ? values to survive unchanged.
        path.replace('/', "\\")
    } else {
        path.to_string()
    }
}

pub(crate) fn shell_path_display_from_windows(name: &str) -> String {
    if cfg!(windows) {
        name.replace(WINDOWS_LITERAL_STAR, "*")
            .replace(WINDOWS_LITERAL_QUESTION, "?")
            // rubash#359: reverse map_ntfs_colon_components' U+F03A
            // encoding so shell-visible names (glob results, directory
            // listings) show the POSIX filename byte. The replace is
            // unscoped, so decoding is per-component just like the
            // encoding (rubash#4188).
            .replace('\u{F03A}', ":")
    } else {
        name.to_string()
    }
}

fn windows_drive_absolute_tail_index(path: &str) -> Option<usize> {
    let bytes = path.as_bytes();
    if bytes.len() < 3 {
        return None;
    }

    let mut leading_drive = None;
    for index in 0..=bytes.len() - 3 {
        if bytes[index].is_ascii_alphabetic()
            && bytes[index + 1] == b':'
            && bytes[index + 2] == b'/'
            && (index == 0 || bytes[index - 1] == b'/')
        {
            if index > 0 {
                // A drive designator is only valid as a path PREFIX: `X:/…`
                // or `/X:/…` (optional leading slashes). An `X:/` pattern
                // that follows real path components — bashdb's `_Dbg_dir`
                // join produces `D:/repo/wt/D:/repo/wt/target/x.sh` — is an
                // invalid mid-path component, not a drive: Win32 only
                // accepts a colon at position 1. Mapping the tail as a
                // drive silently resolves the joined text to a REAL file,
                // so `[[ -f <cdir>/<absolute-drive-path> ]]` returned true
                // where GNU's stat() fails on the doubled path.
                if bytes[..index].iter().all(|byte| *byte == b'/') {
                    return Some(index);
                }
                continue;
            }
            leading_drive = Some(index);
        }
    }

    leading_drive
}

pub(crate) fn shell_path_to_windows_for_lookup<S: BuildHasher>(
    path: &str,
    env_vars: &HashMap<String, String, S>,
) -> PathBuf {
    let mapped = shell_path_to_windows(path, env_vars);
    if let Some(found) = executable_candidate(&mapped, env_vars) {
        return found;
    }

    mapped
}

pub(crate) fn resolve_shell_path_from_env<S: BuildHasher>(
    path: &str,
    env_vars: &HashMap<String, String, S>,
) -> PathBuf {
    shell_path_to_windows(path, env_vars)
}

/// The null-device judgment now lives in the special-path registry
/// (vfs audit §4.5 slice S1); this re-export keeps existing call
/// sites pointed at the one definition.
pub(crate) use crate::special_paths::is_shell_null_device;

/// Base directory backing the shell-visible `/tmp` on Windows. Prefers the
/// executor's TMPDIR value; a TMPDIR that is empty or points back into the
/// virtual `/tmp` tree falls back to the process temp dir so resolution can
/// never recurse into itself. Only called under `cfg!(windows)`.
fn windows_tmp_base<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> PathBuf {
    if let Some(tmpdir) = env_vars.get("TMPDIR") {
        let normalized = tmpdir.replace('\\', "/");
        let normalized = normalized.trim_end_matches('/');
        if !normalized.is_empty() && normalized != "/tmp" && !normalized.starts_with("/tmp/") {
            return shell_path_to_windows(tmpdir, env_vars);
        }
    }
    std::env::temp_dir()
}

/// Windows has no real /var tree. Derive the var-tmp base from the same
/// source rubash uses for its TMPDIR default so /var/tmp stays
/// deterministic, and keep it in a var/tmp subdirectory so it cannot
/// collide with /tmp or with unrelated %TEMP% contents.
pub(in crate::executor) fn windows_var_tmp_dir() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let base = crate::executor::local_helpers::safe_temp_dir_string();
    Some(PathBuf::from(base).join("var").join("tmp"))
}

/// The /dev/shm backing directory (rubash#1899): derived from the same
/// temp base as /var/tmp, in a dev/shm subdirectory so the tmpfs
/// namespace cannot collide with /tmp, /var/tmp, or unrelated %TEMP%
/// contents.
pub(in crate::executor) fn windows_shm_dir() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let base = crate::executor::local_helpers::safe_temp_dir_string();
    Some(PathBuf::from(base).join("dev").join("shm"))
}

fn configured_root_from_names<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    names: &[&str],
) -> Option<PathBuf> {
    // Walk the chain and take the first NON-EMPTY value: an empty entry must
    // not shadow later names (a host exporting an empty __RUBASH_SHELL_ROOT
    // alongside RUBASH_ROOT used to disable root resolution).
    let value = names
        .iter()
        .find_map(|name| env_vars.get(*name).filter(|value| !value.is_empty()))?;

    let normalized = value.replace('\\', "/");
    if cfg!(windows)
        && normalized.len() >= 3
        && normalized.as_bytes()[0] == b'/'
        && normalized.as_bytes()[2] == b'/'
        && normalized.as_bytes()[1].is_ascii_alphabetic()
    {
        let drive = normalized.as_bytes()[1] as char;
        return Some(PathBuf::from(
            format!("{}:\\{}", drive.to_ascii_uppercase(), &normalized[3..]).replace('/', "\\"),
        ));
    }

    Some(PathBuf::from(value))
}

fn configured_shell_root<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> Option<PathBuf> {
    configured_root_from_names(env_vars, &["__RUBASH_SHELL_ROOT", "RUBASH_ROOT"])
}

/// The read-only machine layer of a dual-layer install (niubash#1144):
/// backs the per-file /etc fallback in shell_path_to_windows. It is
/// never a write target: the fallback fires only for read-intent
/// resolutions (see ShellPathIntent).
fn configured_machine_shell_root<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    configured_root_from_names(env_vars, &["__RUBASH_MACHINE_SHELL_ROOT"])
}

pub(crate) fn shell_root_configured<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> bool {
    configured_shell_root(env_vars).is_some()
}

/// The host directory holding the POSIX standard utilities — the first
/// real-PATH entry containing a full toolset (sh/cat/rm). Used for
/// `command -p`'s guaranteed-utility PATH (command.def) and for mapping
/// the logical `/bin`/`/usr/bin` namespace when no shell root is
/// configured.
///
/// startup21 lazy probe: the filesystem probe (up to 3 is_file stats per
/// PATH entry) cost ~0.28ms of every spawn although most shells never run
/// `command -p` or touch `/bin`. Executor::new now records the startup
/// PATH (pin_startup_tools_dir_source) and inserts the pin variable with
/// that PATH string as its value instead of eagerly probing; the first
/// consumer resolves it here, memoized per PATH string. The probe stays a
/// pure function of the startup PATH string, so the result is byte-equal
/// to the eager version's.
#[cfg(windows)]
static STARTUP_TOOLS_DIR_SOURCE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();

#[cfg(windows)]
static TOOLS_DIR_PROBE_CACHE: std::sync::OnceLock<
    std::sync::Mutex<HashMap<String, Option<PathBuf>>>,
> = std::sync::OnceLock::new();

#[cfg(windows)]
fn tools_dir_cache() -> &'static std::sync::Mutex<HashMap<String, Option<PathBuf>>> {
    TOOLS_DIR_PROBE_CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

/// startup21: record this process's startup shell-form PATH as the source
/// for the lazy POSIX-tools-dir probe. Called once from Executor::new
/// (the in-process child executors constructed later probe their own env
/// PATH exactly as they did before, because their env_vars map does not
/// carry the pin variable).
#[cfg(windows)]
pub(crate) fn pin_startup_tools_dir_source(startup_path: String) {
    let _ = STARTUP_TOOLS_DIR_SOURCE.set(Some(startup_path));
}

#[cfg(windows)]
fn memoized_tools_dir(path_value: &str) -> Option<PathBuf> {
    let mut cache = tools_dir_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(hit) = cache.get(path_value) {
        return hit.clone();
    }
    // The startup PATH arrives in Windows `;` form while an assigned PATH
    // (and the imported shell-form PATH, rubash#175) is `:`-separated
    // `/c/...` entries. Split with the dual-semantics splitter and map each
    // entry to its Windows directory so both spellings find the toolset.
    let found = split_shell_path(path_value)
        .into_iter()
        .map(|entry| shell_drive_entry_to_windows(&entry))
        .find(|dir| {
            ["sh.exe", "cat.exe", "rm.exe"]
                .iter()
                .all(|name| dir.join(name).is_file())
        });
    cache.insert(path_value.to_string(), found.clone());
    found
}

#[cfg(windows)]
pub(crate) fn windows_posix_tools_dir<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    // The toolset location is a host property: a script that overwrites
    // PATH (`PATH=/bin:/usr/bin`, invocation.tests) must not lose it, so
    // Executor::new pins the startup PATH into __RUBASH_POSIX_TOOLS_DIR
    // (startup21: as the lazy source string; the value equals the recorded
    // startup PATH, which no real directory value can collide with — and
    // the equality check below runs before the is_dir fallback anyway).
    // Probing the live process PATH is useless — env_var writes sync into
    // it before the lookup runs.
    if let Some(pinned) = env_vars.get("__RUBASH_POSIX_TOOLS_DIR") {
        if let Some(Some(startup_path)) = STARTUP_TOOLS_DIR_SOURCE.get() {
            if pinned == startup_path {
                return memoized_tools_dir(startup_path);
            }
        }
        let candidate = PathBuf::from(pinned);
        if candidate.is_dir() {
            return Some(candidate);
        }
    }
    env_vars
        .get("PATH")
        .and_then(|path| memoized_tools_dir(path))
}

/// `/c/x` -> `C:\x` for one PATH entry; every other spelling (native
/// `C:\x`, `C:/x`, relative) passes through, since PathBuf accepts those
/// natively. Deliberately NOT routed through `shell_path_to_windows`,
/// whose logical `/bin` mapping consults `windows_posix_tools_dir` and
/// would recurse into this probe.
#[cfg_attr(not(windows), allow(dead_code))]
fn shell_drive_entry_to_windows(entry: &str) -> PathBuf {
    let bytes = entry.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b'/' {
        let rest = entry[3..].replace('/', "\\");
        return PathBuf::from(format!(
            "{}:\\{}",
            (bytes[1] as char).to_ascii_uppercase(),
            rest
        ));
    }
    PathBuf::from(entry)
}

fn map_windows_home_path<S: BuildHasher>(
    normalized: &str,
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    if normalized != "/home" && !normalized.starts_with("/home/") {
        return None;
    }

    let user_home = windows_real_home_path(env_vars)?;
    let mut mapped = user_home.parent()?.to_path_buf();
    let rest = normalized.strip_prefix("/home")?.trim_start_matches('/');
    for component in rest.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                mapped.pop();
            }
            component => mapped.push(component),
        }
    }
    Some(mapped)
}

fn windows_real_home_path<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    ["HOME", "USERPROFILE"]
        .into_iter()
        .filter_map(|name| {
            env_vars
                .get(name)
                .cloned()
                .or_else(|| crate::executor::session_env::active_session_env_var(name))
        })
        .filter(|value| !value.is_empty())
        .find_map(|value| windows_real_home_candidate(&value))
}

fn windows_real_home_candidate(value: &str) -> Option<PathBuf> {
    let normalized = value.replace('\\', "/");
    if normalized == "/home" || normalized.starts_with("/home/") {
        return None;
    }

    if normalized.starts_with("//") {
        return Some(PathBuf::from(value));
    }

    if normalized.len() >= 3
        && normalized.as_bytes()[0] == b'/'
        && normalized.as_bytes()[2] == b'/'
        && normalized.as_bytes()[1].is_ascii_alphabetic()
    {
        let drive = normalized.as_bytes()[1] as char;
        return Some(PathBuf::from(
            format!("{}:\\{}", drive.to_ascii_uppercase(), &normalized[3..]).replace('/', "\\"),
        ));
    }

    if normalized.starts_with('/') {
        return None;
    }

    Some(PathBuf::from(value))
}

/// Return the real installation root for a WinuxCmd executable or bin
/// directory. New installations place the executable in `usr/bin`; legacy
/// flat installations continue to use the executable's parent directory.
pub(crate) fn winuxcmd_installation_root_from_path(path: &Path) -> PathBuf {
    let is_executable = path.file_name().is_some_and(|name| {
        let name = name.to_string_lossy();
        name.eq_ignore_ascii_case("winuxcmd.exe") || name.eq_ignore_ascii_case("winuxcmd")
    });
    let mut directory = if is_executable || path.is_file() {
        path.parent().unwrap_or(path).to_path_buf()
    } else {
        path.to_path_buf()
    };

    let is_usr_bin = directory
        .file_name()
        .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("bin"))
        && directory
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("usr"));
    if is_usr_bin {
        if let Some(root) = directory.parent().and_then(Path::parent) {
            directory = root.to_path_buf();
        }
    }

    directory
}

fn map_logical_path(normalized: &str, root: &Path) -> Option<PathBuf> {
    if !normalized.starts_with('/') || normalized.starts_with("//") {
        return None;
    }
    // Drive forms (`/c/...`, and the bare `/c` root — rubash#566) name real
    // Windows volumes, never children of the shell root; keep them out of
    // the root-relative mapping.
    if normalized.len() >= 2
        && normalized.as_bytes()[0] == b'/'
        && normalized.as_bytes()[1].is_ascii_alphabetic()
        && (normalized.len() == 2 || normalized.as_bytes()[2] == b'/')
    {
        return None;
    }

    let mut components = Vec::new();
    for component in normalized[1..].split('/') {
        match component {
            "" | "." => {}
            ".." => {
                components.pop();
            }
            component => components.push(component),
        }
    }

    let mut mapped = root.to_path_buf();
    for component in components {
        mapped.push(component);
    }
    Some(mapped)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    use std::collections::HashSet;
    #[cfg(windows)]
    use std::fs;

    #[cfg(windows)]
    #[test]
    fn dev_console_devices_map_to_device_namespace() {
        // rubash#4151: the /dev/std* and /dev/tty funnel products
        // must be device-namespace paths — absolute, so no consumer
        // can cwd-join them into regular CON / CONIN$ / CONOUT$
        // files in the session's current directory.
        let env = HashMap::new();
        for (spelling, expected) in [
            ("/dev/stdin", r"\\.\CONIN$"),
            ("/dev/stdout", r"\\.\CONOUT$"),
            ("/dev/stderr", r"\\.\CONOUT$"),
            ("/dev/tty", r"\\.\CON"),
        ] {
            let mapped = shell_path_to_windows(spelling, &env);
            assert_eq!(mapped, PathBuf::from(expected), "{spelling}");
            assert!(mapped.is_absolute(), "{spelling} -> {mapped:?}");
        }
        // Control: /dev/null keeps its bare-name product — NUL is a
        // device in every directory, so the join cannot hurt it.
        assert_eq!(
            shell_path_to_windows("/dev/null", &env),
            PathBuf::from("NUL")
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_native_argv_probe() {
        if std::env::var_os("RUBASH_WINDOWS_ARGV_PROBE").is_none() {
            return;
        }
        println!();
        for arg in std::env::args().skip(1) {
            let hex: String = arg.bytes().map(|byte| format!("{byte:02x}")).collect();
            println!("ARGV_HEX:{hex}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_forced_quoted_args_round_trip_through_native_child() {
        // Run this test executable as a native argv observer. Libtest accepts
        // arbitrary nonempty --skip values, so no external tools or fixtures
        // are needed. The child's actual argv parser is the round-trip oracle.
        let mut args = vec![
            "--exact".to_string(),
            "executor::path::tests::windows_native_argv_probe".to_string(),
            "--nocapture".to_string(),
        ];
        let mut cases = vec![
            r#"console.log(["a b", "", "c\"d", "e\\f", "---"])"#.to_string(),
            r#"plain*"#.to_string(),
            "trailing?\\".to_string(),
            "trailing[\\\\".to_string(),
        ];
        for wildcard in ['*', '?', '['] {
            for count in 0..=4 {
                cases.push(format!(
                    "before{wildcard}{}\"after with spaces",
                    "\\".repeat(count)
                ));
            }
        }
        cases.push("Unicode[中文]\\\" with spaces\\".to_string());
        for case in cases {
            args.push("--skip".to_string());
            args.push(case);
        }
        // A final argument detects a broken closing quote spilling into argv.
        args.extend(["--skip".to_string(), "__argv_tail__".to_string()]);

        let mut command = Command::new(std::env::current_exe().expect("test executable"));
        command.env("RUBASH_WINDOWS_ARGV_PROBE", "1");
        push_external_args(&mut command, &args);
        let output = command.output().expect("run native argv observer");
        assert!(output.status.success(), "{:?}", output);
        let stdout = String::from_utf8(output.stdout).expect("UTF-8 observer output");
        let observed: Vec<_> = stdout
            .lines()
            .filter_map(|line| line.strip_prefix("ARGV_HEX:"))
            .collect();
        let expected: Vec<String> = args
            .iter()
            .map(|arg| arg.bytes().map(|byte| format!("{byte:02x}")).collect())
            .collect();
        assert_eq!(observed, expected);
        assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    }

    #[cfg(windows)]
    #[test]
    fn process_path_to_shell_rewrites_windows_process_form() {
        assert_eq!(
            process_path_to_shell("C:\\Windows;C:\\WINDOWS\\System32;D:\\Git\\bin"),
            "/c/Windows:/c/WINDOWS/System32:/d/Git/bin"
        );
        // Forward-slash drive entries normalize the same way.
        assert_eq!(
            process_path_to_shell("C:/Program Files/Git/usr/bin"),
            "/c/Program Files/Git/usr/bin"
        );
    }

    #[cfg(windows)]
    #[test]
    fn process_path_to_shell_is_idempotent_on_shell_form() {
        let shell_form = "/c/Windows:/d/Git/bin:/usr/bin";
        assert_eq!(process_path_to_shell(shell_form), shell_form);
        // Hybrid lists keep both spellings working.
        assert_eq!(
            process_path_to_shell("/c/tools/cloc:/c/tools/winuxcmd;C:/Windows"),
            "/c/tools/cloc:/c/tools/winuxcmd:/c/Windows"
        );
    }

    #[cfg(windows)]
    #[test]
    fn process_path_to_shell_round_trips_through_shell_path_to_process() {
        let env_vars = HashMap::new();
        let windows_form = "C:\\Windows;C:\\WINDOWS\\System32;D:\\Git\\bin";
        let shell_form = process_path_to_shell(windows_form);
        assert_eq!(shell_path_to_process(&shell_form, &env_vars), windows_form);
    }

    #[cfg(not(windows))]
    #[test]
    fn process_path_to_shell_passes_unix_form_through() {
        assert_eq!(process_path_to_shell("/usr/bin:/bin"), "/usr/bin:/bin");
    }

    /// rubash#3510 rework + rubash#3625: Mach-O native-image magics —
    /// thin 32/64-bit in both byte orders (28/32-byte mach_header),
    /// plus fat/fat64 wrappers (8-byte fat_header + nfat_arch * 20/32)
    /// disambiguated from Java class files (same CAFEBABE magic) by the
    /// arch count. Truncated headers must be rejected.
    #[test]
    fn macho_binary_magic_recognizes_thin_and_fat_images() {
        let with_len = |magic: [u8; 4], len: usize| {
            let mut buf = vec![0u8; len];
            buf[..4].copy_from_slice(&magic);
            buf
        };
        let fat_with_len = |magic: [u8; 4], count_bytes: [u8; 4], len: usize| {
            let mut buf = vec![0u8; len];
            buf[..4].copy_from_slice(&magic);
            buf[4..8].copy_from_slice(&count_bytes);
            buf
        };

        // Thin 64-bit, little- and big-endian: requires 32 bytes.
        for magic in [[0xCF, 0xFA, 0xED, 0xFE], [0xFE, 0xED, 0xFA, 0xCF]] {
            assert!(!is_macho_binary_magic(&magic));
            assert!(!is_macho_binary_magic(&with_len(magic, 31)));
            assert!(is_macho_binary_magic(&with_len(magic, 32)));
        }
        // Thin 32-bit, little- and big-endian: requires 28 bytes.
        for magic in [[0xCE, 0xFA, 0xED, 0xFE], [0xFE, 0xED, 0xFA, 0xCE]] {
            assert!(!is_macho_binary_magic(&magic));
            assert!(!is_macho_binary_magic(&with_len(magic, 27)));
            assert!(is_macho_binary_magic(&with_len(magic, 28)));
        }
        // Fat 32-bit, 2 slices: requires 8 + 2 * 20 = 48 bytes.
        for (magic, count) in [
            ([0xCA, 0xFE, 0xBA, 0xBE], 2u32.to_be_bytes()),
            ([0xBE, 0xBA, 0xFE, 0xCA], 2u32.to_le_bytes()),
        ] {
            assert!(!is_macho_binary_magic(&magic));
            assert!(!is_macho_binary_magic(&fat_with_len(magic, count, 8)));
            assert!(!is_macho_binary_magic(&fat_with_len(magic, count, 47)));
            assert!(is_macho_binary_magic(&fat_with_len(magic, count, 48)));
        }
        // Fat 64-bit, 2 slices: requires 8 + 2 * 32 = 72 bytes.
        for (magic, count) in [
            ([0xCA, 0xFE, 0xBA, 0xBF], 2u32.to_be_bytes()),
            ([0xBF, 0xBA, 0xFE, 0xCA], 2u32.to_le_bytes()),
        ] {
            assert!(!is_macho_binary_magic(&magic));
            assert!(!is_macho_binary_magic(&fat_with_len(magic, count, 8)));
            assert!(!is_macho_binary_magic(&fat_with_len(magic, count, 71)));
            assert!(is_macho_binary_magic(&fat_with_len(magic, count, 72)));
        }
        // Max supported fat64 slice count (16): requires 8 + 16 * 32 = 520 bytes.
        assert!(!is_macho_binary_magic(&fat_with_len(
            [0xCA, 0xFE, 0xBA, 0xBF],
            16u32.to_be_bytes(),
            519,
        )));
        assert!(is_macho_binary_magic(&fat_with_len(
            [0xCA, 0xFE, 0xBA, 0xBF],
            16u32.to_be_bytes(),
            520,
        )));
        // A Java class file shares FAT_MAGIC but carries a major version
        // (>= 45) where the arch count sits — not a Mach-O image.
        assert!(!is_macho_binary_magic(&fat_with_len(
            [0xCA, 0xFE, 0xBA, 0xBE],
            0x34u32.to_be_bytes(),
            128,
        )));
        // Invalid / out-of-range arch counts (0, 17, u32::MAX) are rejected.
        for count in [0u32, 17, u32::MAX] {
            assert!(!is_macho_binary_magic(&fat_with_len(
                [0xCA, 0xFE, 0xBA, 0xBE],
                count.to_be_bytes(),
                64,
            )));
            assert!(!is_macho_binary_magic(&fat_with_len(
                [0xCA, 0xFE, 0xBA, 0xBF],
                count.to_be_bytes(),
                64,
            )));
        }
        // Everything else is not Mach-O.
        assert!(!is_macho_binary_magic(&[0x7F, b'E', b'L', b'F']));
        assert!(!is_macho_binary_magic(b"#!/bin/sh"));
        assert!(!is_macho_binary_magic(b"MZ\x90\x00"));
        assert!(!is_macho_binary_magic(b"hello"));
        assert!(!is_macho_binary_magic(&[]));
        assert!(!is_macho_binary_magic(&[0xCF, 0xFA, 0xED]));
    }

    /// rubash#3605: ELF native-image validation is structural, not a
    /// four-byte magic prefix. Linux fs/binfmt_elf.c load_elf_binary refuses
    /// truncated headers, invalid EI_CLASS/EI_DATA/EI_VERSION, and
    /// non-executable e_type values; valid ET_EXEC/ET_DYN headers in either
    /// endianness remain native-image candidates.
    #[test]
    fn elf_binary_magic_validates_header_structure() {
        let elf = |class: u8, data: u8, version: u8, e_type: u16, len: usize| {
            let mut buf = vec![0u8; len];
            if len >= 4 {
                buf[..4].copy_from_slice(b"\x7fELF");
            }
            if len > 4 {
                buf[4] = class;
            }
            if len > 5 {
                buf[5] = data;
            }
            if len > 6 {
                buf[6] = version;
            }
            if len >= 18 {
                let bytes = if data == 1 {
                    e_type.to_le_bytes()
                } else {
                    e_type.to_be_bytes()
                };
                buf[16..18].copy_from_slice(&bytes);
            }
            buf
        };

        // Minimal valid ELF64 headers: ET_EXEC and ET_DYN, little- and
        // big-endian. e_machine is intentionally unconstrained.
        for e_type in [2u16, 3] {
            for data in [1u8, 2] {
                assert!(
                    is_elf_binary_magic(&elf(2, data, 1, e_type, 64)),
                    "class=2 data={data} type={e_type}"
                );
            }
        }
        // Minimal valid ELF32 ET_EXEC header.
        assert!(is_elf_binary_magic(&elf(1, 1, 1, 2, 52)));
        assert!(is_elf_binary_magic(&elf(1, 2, 1, 2, 52)));

        // The issue reproducer and a header truncated at the ELF32 size
        // while declaring ELFCLASS64 are both invalid.
        assert!(!is_elf_binary_magic(b"\x7fELFgarbage"));
        assert!(!is_elf_binary_magic(&elf(2, 1, 1, 2, 52)));
        assert!(!is_elf_binary_magic(&elf(1, 1, 1, 2, 51)));
        assert!(!is_elf_binary_magic(&elf(2, 1, 1, 2, 17)));

        // Invalid identification bytes are rejected.
        for class in [0u8, 3, u8::MAX] {
            assert!(!is_elf_binary_magic(&elf(class, 1, 1, 2, 64)));
        }
        for data in [0u8, 3, u8::MAX] {
            assert!(!is_elf_binary_magic(&elf(2, data, 1, 2, 64)));
        }
        for version in [0u8, 2, u8::MAX] {
            assert!(!is_elf_binary_magic(&elf(2, 1, version, 2, 64)));
        }

        // ET_REL (.o) and other non-executable types are kernel ENOEXEC
        // cases, not directly executable images.
        for e_type in [0u16, 1, 4, 0xfe00, u16::MAX] {
            assert!(!is_elf_binary_magic(&elf(2, 1, 1, e_type, 64)));
            assert!(!is_elf_binary_magic(&elf(2, 2, 1, e_type, 64)));
        }

        // Non-ELF input remains false, including a short buffer shorter
        // than the fixed magic prefix.
        assert!(!is_elf_binary_magic(b"#!/bin/sh"));
        assert!(!is_elf_binary_magic(b"MZ\x90\x00"));
        assert!(!is_elf_binary_magic(b"\x7fEL"));
        assert!(!is_elf_binary_magic(&[]));
    }

    /// rubash#3605: on Linux a structurally valid ELF image bypasses the
    /// ENOEXEC fallback, while corrupt or non-executable ELF headers stay
    /// on the refusal path. On Apple kernels every ELF remains an ENOEXEC
    /// candidate because Mach-O is the native format there.
    #[cfg(unix)]
    #[test]
    fn native_binary_classifiers_admit_elf_images() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join("rubash-elf-classifiers");
        std::fs::create_dir_all(&base).unwrap();
        let write_exec = |name: &str, bytes: &[u8]| {
            let path = base.join(name);
            std::fs::write(&path, bytes).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let elf = |class: u8, data: u8, version: u8, e_type: u16, len: usize| {
            let mut buf = vec![0u8; len];
            buf[..4].copy_from_slice(b"\x7fELF");
            buf[4] = class;
            buf[5] = data;
            buf[6] = version;
            let bytes = if data == 1 {
                e_type.to_le_bytes()
            } else {
                e_type.to_be_bytes()
            };
            buf[16..18].copy_from_slice(&bytes);
            buf
        };

        let valid64_exec = write_exec("elf64-exec", &elf(2, 1, 1, 2, 64));
        let valid64_dyn_be = write_exec("elf64-dyn-be", &elf(2, 2, 1, 3, 64));
        let valid32_exec = write_exec("elf32-exec", &elf(1, 1, 1, 2, 52));
        let truncated_magic = write_exec("elf-truncated-magic", b"\x7fELFgarbage");
        let truncated64 = write_exec("elf64-truncated", &elf(2, 1, 1, 2, 52));
        let invalid_class = write_exec("elf-invalid-class", &elf(3, 1, 1, 2, 64));
        let invalid_data = write_exec("elf-invalid-data", &elf(2, 3, 1, 2, 64));
        let invalid_version = write_exec("elf-invalid-version", &elf(2, 1, 2, 2, 64));
        let relocatable = write_exec("elf-rel-object", &elf(2, 1, 1, 1, 64));

        let elf_is_native = cfg!(not(target_vendor = "apple"));
        for path in [&valid64_exec, &valid64_dyn_be, &valid32_exec] {
            assert_eq!(
                program_execs_directly(path),
                elf_is_native,
                "{}",
                path.display()
            );
            assert_eq!(
                crate::executor::external_inner::is_enoexec_candidate(path),
                !elf_is_native,
                "{}",
                path.display()
            );
        }
        for path in [
            &truncated_magic,
            &truncated64,
            &invalid_class,
            &invalid_data,
            &invalid_version,
            &relocatable,
        ] {
            assert!(!program_execs_directly(path), "{}", path.display());
            assert!(
                crate::executor::external_inner::is_enoexec_candidate(path),
                "{}",
                path.display()
            );
        }
        for path in [
            &valid64_exec,
            &valid64_dyn_be,
            &valid32_exec,
            &truncated_magic,
            &truncated64,
            &invalid_class,
            &invalid_data,
            &invalid_version,
            &relocatable,
        ] {
            let _ = std::fs::remove_file(path);
        }
    }

    /// rubash#3510 rework + rubash#3625: the two pre-emptive native-binary
    /// classifiers treat valid Mach-O images by platform — admitted on
    /// macOS, where the Darwin kernel execs them, and still refused
    /// elsewhere, where the kernel answers ENOEXEC. Truncated Mach-O
    /// headers (< mach_header / < fat_header + nfat_arch * arch) are
    /// rejected on every platform, matching XNU's ENOEXEC refusal.
    #[cfg(unix)]
    #[test]
    fn native_binary_classifiers_admit_macho_images() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join("rubash-macho-classifiers");
        std::fs::create_dir_all(&base).unwrap();
        let write_exec = |name: &str, bytes: &[u8]| {
            let path = base.join(name);
            std::fs::write(&path, bytes).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        // Thin Mach-O 64-bit (32-byte mach_header_64).
        let mut thin_bytes = vec![0u8; 32];
        thin_bytes[..8].copy_from_slice(&[0xCF, 0xFA, 0xED, 0xFE, 0x0C, 0x00, 0x00, 0x01]);
        let thin = write_exec("thin-macho", &thin_bytes);
        // Fat universal binary, 2 slices (8 + 2 * 20 = 48 bytes).
        let mut fat_bytes = vec![0u8; 48];
        fat_bytes[..8].copy_from_slice(&[0xCA, 0xFE, 0xBA, 0xBE, 0x00, 0x00, 0x00, 0x02]);
        let fat = write_exec("fat-macho", &fat_bytes);
        // Fat64 universal binary, 2 slices (8 + 2 * 32 = 72 bytes).
        let mut fat64_bytes = vec![0u8; 72];
        fat64_bytes[..8].copy_from_slice(&[0xCA, 0xFE, 0xBA, 0xBF, 0x00, 0x00, 0x00, 0x02]);
        let fat64 = write_exec("fat64-macho", &fat64_bytes);
        // Truncated Mach-O files: magic matches, header is incomplete.
        let truncated_thin = write_exec("truncated-thin", &thin_bytes[..12]);
        let truncated_fat = write_exec("truncated-fat", &fat_bytes[..12]);
        let truncated_fat64 = write_exec("truncated-fat64", &fat64_bytes[..40]);
        // Java class file: same FAT_MAGIC, major version 52 in the count slot.
        let mut class_bytes = vec![0u8; 64];
        class_bytes[..8].copy_from_slice(&[0xCA, 0xFE, 0xBA, 0xBE, 0x00, 0x00, 0x00, 0x34]);
        let class = write_exec("java-class", &class_bytes);
        // Shebangless text: the genuine ENOEXEC-candidate shape.
        let text = write_exec("plain-text", b"echo hi\n");
        // Sub-8-byte shebangless scripts: judged on their real prefix, not
        // on a short-read failure.
        let short_text = write_exec("short-text", b"echo hi");
        let tiny_text = write_exec("tiny-text", b"abc");
        if cfg!(target_os = "macos") {
            for path in [&thin, &fat, &fat64] {
                assert!(program_execs_directly(path), "{}", path.display());
                assert!(
                    !crate::executor::external_inner::is_enoexec_candidate(path),
                    "{}",
                    path.display()
                );
            }
        } else {
            // Off macOS the kernel refuses Mach-O with ENOEXEC, so both
            // classifiers keep it on the refusal path (GNU: 126).
            for path in [&thin, &fat, &fat64] {
                assert!(!program_execs_directly(path), "{}", path.display());
                assert!(
                    crate::executor::external_inner::is_enoexec_candidate(path),
                    "{}",
                    path.display()
                );
            }
        }
        for path in [&truncated_thin, &truncated_fat, &truncated_fat64] {
            assert!(!program_execs_directly(path), "{}", path.display());
            assert!(
                crate::executor::external_inner::is_enoexec_candidate(path),
                "{}",
                path.display()
            );
        }
        assert!(!program_execs_directly(&class));
        assert!(crate::executor::external_inner::is_enoexec_candidate(
            &class
        ));
        assert!(!program_execs_directly(&text));
        assert!(crate::executor::external_inner::is_enoexec_candidate(&text));
        for path in [&short_text, &tiny_text] {
            assert!(!program_execs_directly(path), "{}", path.display());
            assert!(
                crate::executor::external_inner::is_enoexec_candidate(path),
                "{}",
                path.display()
            );
        }
        for path in [
            &thin,
            &fat,
            &fat64,
            &truncated_thin,
            &truncated_fat,
            &truncated_fat64,
            &class,
            &text,
            &short_text,
            &tiny_text,
        ] {
            let _ = std::fs::remove_file(path);
        }
    }

    /// rubash#4271: on Unix, PE (`MZ`) binaries and `MZ`-prefixed shebangless
    /// scripts are not directly exec-able by the kernel and must stay on the
    /// ENOEXEC classification path in both `program_execs_directly` and
    /// `is_enoexec_candidate`.
    #[cfg(unix)]
    #[test]
    fn native_binary_classifiers_gate_mz_by_platform() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join("rubash-mz-classifiers");
        std::fs::create_dir_all(&base).unwrap();
        let write_exec = |name: &str, bytes: &[u8]| {
            let path = base.join(name);
            std::fs::write(&path, bytes).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let pe_stub = write_exec("pe-stub", b"MZ\x90\x00\x03\x00\x00\x00");
        let mz_script = write_exec("mz-script", b"MZ=1\necho \"$MZ\"\n");
        for path in [&pe_stub, &mz_script] {
            assert!(!program_execs_directly(path), "{}", path.display());
            assert!(
                crate::executor::external_inner::is_enoexec_candidate(path),
                "{}",
                path.display()
            );
            let _ = std::fs::remove_file(path);
        }
    }

    #[cfg(unix)]
    #[test]
    fn path_walk_prefers_executable_and_falls_back_to_existing() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join("rubash-execbit-walk");
        let dir_a = base.join("a");
        let dir_b = base.join("b");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let non_exec = dir_a.join("rubash-execwalk");
        std::fs::write(&non_exec, b"#!/bin/sh\n").unwrap();
        let mut env = HashMap::new();
        env.insert(
            "PATH".to_string(),
            format!("{}:{}", dir_a.display(), dir_b.display()),
        );
        // file_to_lose_on (findcmd.c:591/695): no executable anywhere -> the
        // first existing non-executable regular file is the command; the
        // exec then fails with EACCES (126), not 127.
        assert_eq!(
            find_user_command_uncached("rubash-execwalk", &env, "", false),
            Some(non_exec)
        );
        // FS_EXEC_PREFERRED (findcmd.c:580): an executable in a LATER PATH
        // dir beats the earlier non-executable candidate.
        let exec = dir_b.join("rubash-execwalk");
        std::fs::write(&exec, b"#!/bin/sh\n").unwrap();
        let mut perms = std::fs::metadata(&exec).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&exec, perms).unwrap();
        assert_eq!(
            find_user_command_uncached("rubash-execwalk", &env, "", false),
            Some(exec)
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(not(windows))]
    #[test]
    fn unix_shell_lookup_falls_back_to_standard_paths() {
        let mut env_vars = HashMap::new();
        env_vars.insert("PATH".to_string(), "target/rubash-isolated-bin".to_string());

        assert!(find_shell(&env_vars).is_some());
    }

    #[cfg(windows)]
    #[test]
    fn windows_display_path_decodes_literal_glob_markers() {
        assert_eq!(
            shell_path_display_from_windows("C:/tmp/%RUBASH_QMARK%/%RUBASH_STAR%"),
            "C:/tmp/?/*"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_shell_lookup_ignores_compatible_shell_env() {
        let native_exe = std::env::current_exe().unwrap();
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "RUBASH_COMPATIBLE_SHELL_PATH".to_string(),
            native_exe.to_string_lossy().to_string(),
        );
        env_vars.insert("PATH".to_string(), String::new());

        assert_eq!(find_shell(&env_vars), None);
        assert_eq!(find_user_command("sh", &env_vars), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_shell_lookup_does_not_probe_path() {
        let bin_dir = std::env::temp_dir().join("rubash-path-only-shell-bin");
        let _ = fs::remove_dir_all(&bin_dir);
        fs::create_dir_all(&bin_dir).unwrap();
        let shell = bin_dir.join("sh.exe");
        fs::write(&shell, "").unwrap();

        let mut env_vars = HashMap::new();
        env_vars.insert("PATH".to_string(), bin_dir.to_string_lossy().to_string());

        assert_eq!(find_shell(&env_vars), None);
        assert_eq!(find_user_command("sh", &env_vars), Some(shell));
        let _ = fs::remove_dir_all(bin_dir);
    }

    #[cfg(windows)]
    #[test]
    fn windows_shell_lookup_uses_explicit_internal_shell() {
        let shell = std::env::current_exe().unwrap();
        let mut env_vars = HashMap::new();
        env_vars.insert(
            COMPATIBLE_SHELL_PATH_ENV.to_string(),
            shell.to_string_lossy().to_string(),
        );
        env_vars.insert("PATH".to_string(), String::new());

        assert_eq!(find_shell(&env_vars), Some(shell));
    }

    #[cfg(windows)]
    #[test]
    fn windows_find_user_command_works_with_mixed_case_path() {
        // On Windows, std::env::vars() returns PATH as "Path" (capital P).
        // find_user_command reads env_vars.get("PATH") (all caps), so we should
        // fail to find the command when only "Path" is set. This test documents
        // the upstream behavior and motivates the init.rs fix that mirrors
        // the value into the all-caps key.
        let target_dir = std::env::temp_dir().join("rubash-mixed-case-path");
        let _ = fs::remove_dir_all(&target_dir);
        fs::create_dir_all(&target_dir).unwrap();
        let marker = target_dir.join("cmd.exe");
        fs::write(&marker, "").unwrap();

        // This lookup attempts to find "cmd" using only the all-caps PATH key,
        // which is what Executor::new() will hold after the init.rs fix runs.
        let mut env_vars = HashMap::new();
        env_vars.insert("PATH".to_string(), target_dir.to_string_lossy().to_string());
        assert_eq!(
            find_user_command("cmd", &env_vars).map(|p| p.to_string_lossy().to_string()),
            Some(marker.to_string_lossy().to_string()),
        );

        let _ = fs::remove_dir_all(&target_dir);
    }

    #[cfg(windows)]
    #[test]
    fn windows_find_user_command_cache_invalidates_on_path_change() {
        // The resolution cache keys results on a fingerprint of the env vars
        // that affect lookup. Assigning PATH must reset it so a command that
        // missed under the old PATH resolves under the new one.
        let bin_dir = std::env::temp_dir().join("rubash-lookup-cache-path-change");
        let _ = fs::remove_dir_all(&bin_dir);
        fs::create_dir_all(&bin_dir).unwrap();
        let marker = bin_dir.join("newtool.exe");
        fs::write(&marker, "").unwrap();

        let mut env_vars = HashMap::new();
        env_vars.insert("PATH".to_string(), String::new());
        assert_eq!(find_user_command("newtool", &env_vars), None);

        env_vars.insert("PATH".to_string(), bin_dir.to_string_lossy().to_string());
        assert_eq!(find_user_command("newtool", &env_vars), Some(marker));

        let _ = fs::remove_dir_all(bin_dir);
    }

    #[cfg(windows)]
    #[test]
    fn windows_find_user_command_fails_when_only_path_lower_is_set() {
        // Direct counter-test for the casing bug: setting the OS-side
        // "Path" (capital P) without the all-caps "PATH" key causes
        // find_user_command to miss the command. Bug surfaces in shells
        // embedding rubash on Windows until Executor::new() normalizes.
        let target_dir = std::env::temp_dir().join("rubash-only-path-lower");
        let _ = fs::remove_dir_all(&target_dir);
        std::fs::create_dir_all(&target_dir).unwrap();
        let marker = target_dir.join("cmd.exe");
        std::fs::write(&marker, "").unwrap();

        let mut env_vars = HashMap::new();
        env_vars.insert("Path".to_string(), target_dir.to_string_lossy().to_string());

        // find_user_command has no normalization itself; the init.rs workaround
        // upstream performs the casing mirror. Without that workaround, this
        // lookup returns None.
        assert_eq!(
            find_user_command("cmd", &env_vars),
            None,
            "find_user_command should not see the lowercase Path key until init.rs normalizes"
        );

        let _ = std::fs::remove_dir_all(&target_dir);
    }

    #[cfg(windows)]
    #[test]
    fn windows_find_user_command_splits_bash_style_prefix_before_native_path() {
        let empty_dir = std::env::temp_dir().join("rubash-bash-style-path-prefix-empty");
        let bin_dir = std::env::temp_dir().join("rubash-bash-style-path-prefix-bin");
        let _ = fs::remove_dir_all(&empty_dir);
        let _ = fs::remove_dir_all(&bin_dir);
        fs::create_dir_all(&empty_dir).unwrap();
        fs::create_dir_all(&bin_dir).unwrap();

        let marker = bin_dir.join("clear.exe");
        fs::write(&marker, "").unwrap();

        let mut env_vars = HashMap::new();
        env_vars.insert(
            "PATH".to_string(),
            format!(
                "{}:{};C:/definitely/missing",
                windows_shell_path(&empty_dir),
                windows_shell_path(&bin_dir)
            ),
        );

        assert_eq!(find_user_command("clear", &env_vars), Some(marker));

        let _ = fs::remove_dir_all(empty_dir);
        let _ = fs::remove_dir_all(bin_dir);
    }

    #[cfg(windows)]
    #[test]
    fn windows_find_user_command_maps_logical_usr_bin_from_shell_root() {
        let root = std::env::temp_dir().join("rubash-logical-root-absolute-command");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("usr").join("bin")).unwrap();
        let command = root.join("usr").join("bin").join("tool.exe");
        fs::write(&command, "").unwrap();

        let mut env_vars = HashMap::new();
        env_vars.insert(
            "RUBASH_ROOT".to_string(),
            root.to_string_lossy().to_string(),
        );

        assert_eq!(find_user_command("/usr/bin/tool", &env_vars), Some(command));
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(windows)]
    #[test]
    fn windows_bin_commands_fall_back_to_path_lookup() {
        // `/bin/X` and `/usr/bin/X` name the system tool namespace, which
        // has no Windows location without a shell root; resolve the
        // basename through PATH so suites spawn real subprocesses instead
        // of hitting "command not found".
        let dir = std::env::temp_dir().join("rubash-bin-path-fallback");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let sh = dir.join("sh.exe");
        let cat = dir.join("cat.exe");
        fs::write(&sh, "").unwrap();
        fs::write(&cat, "").unwrap();

        let mut env_vars = HashMap::new();
        env_vars.insert("PATH".to_string(), dir.to_string_lossy().to_string());

        assert_eq!(find_user_command("/bin/sh", &env_vars), Some(sh.clone()));
        assert_eq!(find_user_command("/usr/bin/sh", &env_vars), Some(sh));
        assert_eq!(find_user_command("/bin/cat", &env_vars), Some(cat.clone()));
        assert_eq!(find_user_command("/usr/bin/cat", &env_vars), Some(cat));
        // Basenames absent from PATH keep the 127 result; non-/bin
        // absolute paths and nested paths never fall back.
        assert_eq!(find_user_command("/bin/nonexistent-tool", &env_vars), None);
        assert_eq!(find_user_command("/sbin/cat", &env_vars), None);
        assert_eq!(find_user_command("/bin/sub/cat", &env_vars), None);
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(windows)]
    #[test]
    fn windows_neutral_shell_root_env_drives_root_resolution() {
        // The neutral __RUBASH_SHELL_ROOT name must be sufficient on its own;
        // RUBASH_ROOT is a compatibility fallback only.
        let root = std::env::temp_dir().join("rubash-neutral-shell-root");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("etc")).unwrap();
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            root.to_string_lossy().to_string(),
        );
        assert_eq!(
            shell_path_to_windows("/etc/config", &env_vars),
            root.join("etc").join("config")
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn winux_purge_s3_configured_shell_root_ignores_winuxsh_root() {
        // Winux purge S3 (bridge demolition, not a rename): WINUXSH_ROOT
        // is no longer a root-resolution input. A legacy-only environment
        // resolves no root at all; the surviving names keep their order
        // (__RUBASH_SHELL_ROOT leads, RUBASH_ROOT is the fallback).
        let mut env_vars = HashMap::new();
        env_vars.insert("WINUXSH_ROOT".to_string(), "/legacy/root".to_string());
        assert_eq!(configured_shell_root(&env_vars), None);

        env_vars.insert("RUBASH_ROOT".to_string(), "/fallback/root".to_string());
        assert_eq!(
            configured_shell_root(&env_vars),
            Some(PathBuf::from("/fallback/root"))
        );

        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            "/neutral/root".to_string(),
        );
        assert_eq!(
            configured_shell_root(&env_vars),
            Some(PathBuf::from("/neutral/root"))
        );
    }

    /// Dual-layer /etc fallback fixtures (niubash#1144): a scratch
    /// base holding a user root and a machine root, plus an env
    /// naming both. Callers remove the returned base when done.
    fn etc_fallback_roots(tag: &str) -> (PathBuf, PathBuf, PathBuf, HashMap<String, String>) {
        let base = std::env::temp_dir().join(format!("rubash-etc-fallback-{tag}"));
        let _ = std::fs::remove_dir_all(&base);
        let user_root = base.join("user");
        let machine_root = base.join("machine");
        std::fs::create_dir_all(user_root.join("etc")).unwrap();
        std::fs::create_dir_all(machine_root.join("etc")).unwrap();
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            user_root.to_string_lossy().to_string(),
        );
        env_vars.insert(
            "__RUBASH_MACHINE_SHELL_ROOT".to_string(),
            machine_root.to_string_lossy().to_string(),
        );
        (base, user_root, machine_root, env_vars)
    }

    #[test]
    fn etc_fallback_machine_only_file_resolves_to_machine_layer() {
        let (base, user_root, machine_root, env_vars) = etc_fallback_roots("machine-only");
        std::fs::write(machine_root.join("etc").join("profile"), b"# machine\n").unwrap();
        assert_eq!(
            shell_path_to_windows("/etc/profile", &env_vars),
            machine_root.join("etc").join("profile")
        );
        // The /etc directory itself falls back the same way when the
        // user layer has no etc directory at all.
        let _ = std::fs::remove_dir_all(user_root.join("etc"));
        assert_eq!(
            shell_path_to_windows("/etc", &env_vars),
            machine_root.join("etc")
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn etc_fallback_user_layer_wins_when_present_in_both() {
        let (base, user_root, machine_root, env_vars) = etc_fallback_roots("user-wins");
        std::fs::write(user_root.join("etc").join("profile"), b"# user\n").unwrap();
        std::fs::write(machine_root.join("etc").join("profile"), b"# machine\n").unwrap();
        assert_eq!(
            shell_path_to_windows("/etc/profile", &env_vars),
            user_root.join("etc").join("profile")
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn etc_fallback_missing_in_both_layers_stays_on_user_layer() {
        // Creation semantics: a path that exists in neither layer must
        // keep resolving to the user layer so writes land there.
        let (base, user_root, _machine_root, env_vars) = etc_fallback_roots("neither");
        assert_eq!(
            shell_path_to_windows("/etc/newfile", &env_vars),
            user_root.join("etc").join("newfile")
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn etc_fallback_write_intent_never_leaves_user_layer() {
        // The fallback is a read affordance. A write-intent
        // resolution of a machine-only /etc path must name the
        // user-layer location, so a redirect creates its override
        // there instead of truncating the shared machine file.
        let (base, user_root, machine_root, env_vars) = etc_fallback_roots("write-intent");
        std::fs::write(machine_root.join("etc").join("profile"), b"# machine\n").unwrap();
        assert_eq!(
            shell_path_to_windows_for_write("/etc/profile", &env_vars),
            user_root.join("etc").join("profile")
        );
        // ...while the read-intent resolution of the same path
        // still falls back (the intents disagree exactly here).
        assert_eq!(
            shell_path_to_windows("/etc/profile", &env_vars),
            machine_root.join("etc").join("profile")
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn etc_fallback_does_not_reach_outside_etc() {
        let (base, user_root, machine_root, env_vars) = etc_fallback_roots("outside");
        std::fs::create_dir_all(machine_root.join("bin")).unwrap();
        std::fs::write(machine_root.join("bin").join("tool"), b"").unwrap();
        std::fs::create_dir_all(machine_root.join("etcfoo")).unwrap();
        std::fs::write(machine_root.join("etcfoo").join("x"), b"").unwrap();
        assert_eq!(
            shell_path_to_windows("/bin/tool", &env_vars),
            user_root.join("bin").join("tool")
        );
        assert_eq!(
            shell_path_to_windows("/etcfoo/x", &env_vars),
            user_root.join("etcfoo").join("x")
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn configured_machine_shell_root_takes_first_non_empty() {
        let mut env_vars = HashMap::new();
        assert_eq!(configured_machine_shell_root(&env_vars), None);
        env_vars.insert("__RUBASH_MACHINE_SHELL_ROOT".to_string(), String::new());
        assert_eq!(configured_machine_shell_root(&env_vars), None);
        env_vars.insert(
            "__RUBASH_MACHINE_SHELL_ROOT".to_string(),
            "/machine/root".to_string(),
        );
        assert_eq!(
            configured_machine_shell_root(&env_vars),
            Some(PathBuf::from("/machine/root"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn winux_purge_s5_shell_root_with_only_winuxsh_exe_is_not_adopted() {
        // Winux purge S5 (probe demolition): the engine no longer probes
        // <shell-root>/winuxsh.exe when resolving a standard /bin/bash
        // path. A configured root whose only shell-looking payload is
        // the legacy exe name must not be adopted; resolution falls
        // through to the PATH search (empty here, so no result).
        let root = std::env::temp_dir().join("rubash-winux-purge-s5-winuxsh-only-root");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("winuxsh.exe"), b"").unwrap();
        let empty_path_dir = std::env::temp_dir().join("rubash-winux-purge-s5-empty-path");
        let _ = fs::remove_dir_all(&empty_path_dir);
        fs::create_dir_all(&empty_path_dir).unwrap();
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            root.to_string_lossy().to_string(),
        );
        env_vars.insert(
            "PATH".to_string(),
            empty_path_dir.to_string_lossy().to_string(),
        );
        assert_eq!(find_user_command("/bin/bash", &env_vars), None);
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&empty_path_dir);
    }

    #[cfg(windows)]
    #[test]
    fn windows_shell_root_maps_root_and_clamps_parent_components() {
        let root = std::env::temp_dir().join("rubash-logical-root-paths");
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "RUBASH_ROOT".to_string(),
            root.to_string_lossy().to_string(),
        );
        env_vars.insert("TMPDIR".to_string(), r"C:\Windows\Temp".to_string());

        assert_eq!(shell_path_to_windows("/", &env_vars), root);
        assert_eq!(
            shell_path_to_windows("/bin/../etc/config", &env_vars),
            root.join("etc").join("config")
        );
        // /tmp resolves through TMPDIR even when a shell root is configured
        // (unixwin/niubash#94), never below a possibly read-only root.
        assert_eq!(
            shell_path_to_windows("/tmp/cache", &env_vars),
            PathBuf::from(r"C:\Windows\Temp").join("cache")
        );
        assert_eq!(
            shell_path_to_windows("/c/Users/example", &env_vars),
            PathBuf::from(r"C:\Users\example")
        );
        assert_eq!(
            shell_path_to_windows("C:/Users/example", &env_vars),
            PathBuf::from(r"C:/Users/example")
        );
        // A drive pattern after real path components is an invalid mid-path
        // component (Win32: a colon is only valid at position 1; GNU stat
        // fails on the analogous doubled /mnt path), not a drive designator
        // — the joined text stays relative to the Z: root so `[[ -f ]]`
        // fails like bashdb's `_Dbg_dir` join does on GNU. Since
        // rubash#4188 the funnel encodes that component like any other
        // colon component (`D<F03A>`): the path is still anchored under
        // Z:\nope (no tail truncation — the invariant this pin guards)
        // and still names nothing that exists, so the stat still fails.
        assert_eq!(
            shell_path_to_windows(
                "Z:/nope/D:/repo/rubash/target/bashdb-probe-target.sh",
                &env_vars
            ),
            PathBuf::from("Z:\\nope\\D\u{F03A}\\repo\\rubash\\target\\bashdb-probe-target.sh")
        );
        // A drive pattern directly after the leading slash IS a prefix
        // drive designator (the `/D:/…` spelling).
        assert_eq!(
            shell_path_to_windows("/D:/repo/rubash/target/bashdb-probe-target.sh", &env_vars),
            PathBuf::from(r"D:\repo\rubash\target\bashdb-probe-target.sh")
        );
        assert_eq!(
            shell_path_to_windows("/dev/null", &env_vars),
            PathBuf::from("NUL")
        );
        assert_eq!(
            shell_path_to_windows("/dev/fd/1", &env_vars),
            PathBuf::from(r"\\.\RUBASH_UNSUPPORTED_DEVICE")
        );
    }

    #[test]
    fn ntfs_colon_mapping_encodes_every_component() {
        // rubash#4188: the funnel encodes ':' in EVERY component, not
        // only the final one — the build side (the named-mkdir chain)
        // and the MSYS contract both encode per component, so a
        // lookup that stops at the final component cannot reach a
        // directory the shell itself created (`mkdir -p x:y/z` then
        // `[ -d x:y/z ]` missed). The mapping fn is platform-free
        // text handling, so these pins run on every host; the
        // windows-only call site gates their effect.
        let enc = |s: &str| map_ntfs_colon_components(PathBuf::from(s));
        // Non-final components (the #4188 shapes).
        assert_eq!(enc(r"x:y\z"), PathBuf::from("x\u{F03A}y\\z"));
        assert_eq!(enc("x:y/z"), PathBuf::from("x\u{F03A}y/z"));
        assert_eq!(
            enc(r"a:b\c:d\e:f"),
            PathBuf::from("a\u{F03A}b\\c\u{F03A}d\\e\u{F03A}f")
        );
        // Final-component shapes keep the #359 behavior.
        assert_eq!(enc("a:b.log"), PathBuf::from("a\u{F03A}b.log"));
        assert_eq!(
            enc("2026-09-30 14:48:26 UTC.log"),
            PathBuf::from("2026-09-30 14\u{F03A}48\u{F03A}26 UTC.log")
        );
        // The leading drive designator is exempt in its absolute
        // form only; the rest of the path still encodes.
        assert_eq!(enc(r"C:\x:y"), PathBuf::from("C:\\x\u{F03A}y"));
        assert_eq!(enc("C:/x:y/z:w"), PathBuf::from("C:/x\u{F03A}y/z\u{F03A}w"));
        assert_eq!(enc("C:\\"), PathBuf::from("C:\\"));
        assert_eq!(enc(r"D:\plain\path"), PathBuf::from(r"D:\plain\path"));
        // A bare `C:` is a RELATIVE colon name (the #4150 control:
        // Git Bash creates the encoded name in the cwd), and a
        // drive-relative `C:foo` is an ordinary colon component —
        // neither is the absolute designator.
        assert_eq!(enc("C:"), PathBuf::from("C\u{F03A}"));
        assert_eq!(enc("C:foo"), PathBuf::from("C\u{F03A}foo"));
        // A designator-shaped component mid-path is not the path's
        // drive: it encodes like any other component (the doubled
        // drive text stays anchored under its first drive — only
        // the invalid component takes the encoded spelling).
        assert_eq!(
            enc(r"Z:\nope\D:\repo\x"),
            PathBuf::from("Z:\\nope\\D\u{F03A}\\repo\\x")
        );
        // UNC: server/share carry no colon; components encode.
        assert_eq!(
            enc(r"\\srv\share\a:b\c"),
            PathBuf::from("\\\\srv\\share\\a\u{F03A}b\\c")
        );
        assert_eq!(enc(r"\\srv\share"), PathBuf::from(r"\\srv\share"));
        // Verbatim / device prefixes keep their designator.
        assert_eq!(enc(r"\\?\D:\a:b"), PathBuf::from("\\\\?\\D:\\a\u{F03A}b"));
        assert_eq!(
            enc(r"\\?\UNC\srv\share\a:b\c:d"),
            PathBuf::from("\\\\?\\UNC\\srv\\share\\a\u{F03A}b\\c\u{F03A}d")
        );
        // No colon beyond the designator: returned untouched.
        assert_eq!(enc(r"C:\plain"), PathBuf::from(r"C:\plain"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_tmp_prefers_tmpdir_even_with_shell_root() {
        // unixwin/niubash#94: a shell root under a non-user-writable install
        // dir must not leave /tmp read-only; TMPDIR wins over <root>/tmp.
        let root = std::env::temp_dir().join("rubash-tmp-shell-root");
        let tmp = std::env::temp_dir().join("rubash-tmpdir-base");
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            root.to_string_lossy().to_string(),
        );
        env_vars.insert("TMPDIR".to_string(), tmp.to_string_lossy().to_string());

        assert_eq!(shell_path_to_windows("/tmp", &env_vars), tmp);
        assert_eq!(
            shell_path_to_windows("/tmp/cache", &env_vars),
            tmp.join("cache")
        );

        // A TMPDIR that spells the virtual /tmp itself must not recurse;
        // it falls back to the real process temp dir.
        env_vars.insert("TMPDIR".to_string(), "/tmp".to_string());
        assert_eq!(
            shell_path_to_windows("/tmp/x", &env_vars),
            std::env::temp_dir().join("x")
        );
        env_vars.insert("TMPDIR".to_string(), "/tmp/".to_string());
        assert_eq!(
            shell_path_to_windows("/tmp/y", &env_vars),
            std::env::temp_dir().join("y")
        );

        // With no TMPDIR at all /tmp lands in the process temp dir too.
        env_vars.remove("TMPDIR");
        assert_eq!(
            shell_path_to_windows("/tmp", &env_vars),
            std::env::temp_dir()
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_var_tmp_stays_in_user_temp_even_with_shell_root() {
        // unixwin/niubash#94: /var/tmp follows /tmp into the per-user temp
        // namespace so a read-only install root cannot break it either.
        let root = std::env::temp_dir().join("rubash-var-tmp-shell-root");
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            root.to_string_lossy().to_string(),
        );

        let var_tmp = windows_var_tmp_dir().unwrap();
        assert_eq!(shell_path_to_windows("/var/tmp", &env_vars), var_tmp);
        assert_eq!(
            shell_path_to_windows("/var/tmp/f", &env_vars),
            var_tmp.join("f")
        );
        // Other /var children still live below the shell root.
        assert_eq!(
            shell_path_to_windows("/var/log/x", &env_vars),
            root.join("var").join("log").join("x")
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_home_path_maps_to_real_user_profiles_parent() {
        let real_home = std::env::temp_dir()
            .join("rubash-real-home-paths")
            .join("alice");
        let mut env_vars = HashMap::new();
        env_vars.insert("HOME".to_string(), real_home.to_string_lossy().to_string());

        assert_eq!(
            shell_path_to_windows("/home", &env_vars),
            real_home.parent().unwrap()
        );
        assert_eq!(
            shell_path_to_windows("/home/alice/docs", &env_vars),
            real_home.join("docs")
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_home_path_uses_real_profile_before_shell_root() {
        let shell_root = std::env::temp_dir().join("rubash-home-shell-root");
        let user_profile = std::env::temp_dir()
            .join("rubash-real-userprofile")
            .join("bob");
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            shell_root.to_string_lossy().to_string(),
        );
        env_vars.insert("HOME".to_string(), "/home/bob".to_string());
        env_vars.insert(
            "USERPROFILE".to_string(),
            user_profile.to_string_lossy().to_string(),
        );

        assert_eq!(
            shell_path_to_windows("/home", &env_vars),
            user_profile.parent().unwrap()
        );
        assert_eq!(
            shell_path_to_windows("/home/bob/project", &env_vars),
            user_profile.join("project")
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_shell_root_selects_logical_standard_path() {
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            std::env::temp_dir().to_string_lossy().to_string(),
        );

        assert_eq!(
            standard_path(&env_vars),
            "/usr/local/bin:/usr/bin:/bin".to_string()
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_dispatcher_requires_explicit_session_path() {
        let dir = std::env::temp_dir().join("rubash-explicit-winuxcmd-dispatcher");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let dispatcher = dir.join("winuxcmd.exe");
        fs::write(&dispatcher, b"").unwrap();

        let mut env_vars = HashMap::new();
        env_vars.insert("PATH".to_string(), dir.to_string_lossy().to_string());
        assert_eq!(find_winuxcmd_dispatcher(&env_vars), None);

        env_vars.insert(
            "WINUXCMD_PATH".to_string(),
            dispatcher.to_string_lossy().to_string(),
        );
        assert_eq!(find_winuxcmd_dispatcher(&env_vars), Some(dispatcher));
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(windows)]
    #[test]
    fn windows_real_installation_tree_resolves_commands_without_provider_overlay() {
        let root = std::env::temp_dir().join("rubash-real-winuxcmd-tree");
        let _ = fs::remove_dir_all(&root);
        let shell_root = root.join("winuxcmd");
        fs::create_dir_all(shell_root.join("bin")).unwrap();
        fs::create_dir_all(shell_root.join("usr").join("bin")).unwrap();

        let dispatcher = shell_root.join("usr").join("bin").join("winuxcmd.exe");
        let bin_command = shell_root.join("bin").join("ls.exe");
        let usr_command = shell_root.join("usr").join("bin").join("awk.exe");
        fs::write(&dispatcher, b"").unwrap();
        fs::write(&bin_command, b"").unwrap();
        fs::write(&usr_command, b"").unwrap();

        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            shell_root.to_string_lossy().to_string(),
        );
        env_vars.insert(
            "WINUXCMD_PATH".to_string(),
            dispatcher.to_string_lossy().to_string(),
        );
        env_vars.insert(
            "WINUXCMD_HOME".to_string(),
            shell_root.to_string_lossy().to_string(),
        );

        assert_eq!(find_user_command("/usr/bin/ls", &env_vars), None);
        assert_eq!(
            find_user_command("/bin/ls", &env_vars),
            Some(bin_command.clone())
        );
        assert_eq!(
            shell_path_to_windows_for_lookup("/usr/bin/awk", &env_vars),
            usr_command
        );
        assert_eq!(
            find_user_command("/usr/bin/awk", &env_vars),
            Some(shell_root.join("usr").join("bin").join("awk.exe"))
        );

        let _ = fs::remove_dir_all(root);
    }

    #[cfg(windows)]
    #[test]
    fn windows_real_bin_directory_view_excludes_wpm_state() {
        let root = std::env::temp_dir().join("rubash-real-bin-directory-view");
        let _ = fs::remove_dir_all(&root);
        let shell_root = root.join("winuxcmd");
        fs::create_dir_all(shell_root.join("usr").join("bin")).unwrap();
        fs::create_dir_all(shell_root.join(".wpm").join("cache")).unwrap();
        fs::write(shell_root.join("usr").join("bin").join("local.exe"), b"").unwrap();
        fs::write(shell_root.join("usr").join("bin").join("ls.exe"), b"").unwrap();
        fs::write(shell_root.join("usr").join("bin").join("wpm.exe"), b"").unwrap();
        fs::write(shell_root.join(".wpm").join("cache").join("jq.exe"), b"").unwrap();

        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            shell_root.to_string_lossy().to_string(),
        );
        env_vars.insert(
            "WINUXCMD_HOME".to_string(),
            shell_root.to_string_lossy().to_string(),
        );

        let entries = shell_directory_entries("/usr/bin", &env_vars).unwrap();
        let names = entries
            .into_iter()
            .map(|entry| entry.name)
            .collect::<HashSet<_>>();
        assert!(names.contains("local.exe"));
        assert!(names.contains("ls.exe"));
        assert!(names.contains("wpm.exe"));
        assert!(!names.contains(".wpm"));
        assert!(!names.contains("jq.exe"));

        let _ = fs::remove_dir_all(root);
    }

    #[cfg(windows)]
    #[test]
    fn windows_real_path_process_entries_use_only_backing_directory() {
        let root = std::env::temp_dir().join("rubash-real-path-process-entries");
        let _ = fs::remove_dir_all(&root);
        let shell_root = root.join("winuxcmd");
        fs::create_dir_all(shell_root.join("usr").join("bin")).unwrap();

        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            shell_root.to_string_lossy().to_string(),
        );
        let entries = shell_path_process_entries("/usr/bin", &env_vars);
        assert_eq!(entries, vec![shell_root.join("usr").join("bin")]);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn winuxcmd_installation_root_is_derived_from_canonical_and_legacy_paths() {
        let root = std::env::temp_dir().join("rubash-winuxcmd-installation-root");
        assert_eq!(
            winuxcmd_installation_root_from_path(&root.join("usr/bin/winuxcmd.exe")),
            root
        );
        assert_eq!(
            winuxcmd_installation_root_from_path(&root.join("usr/bin")),
            root
        );
        assert_eq!(
            winuxcmd_installation_root_from_path(&root.join("winuxcmd.exe")),
            root
        );
    }

    #[test]
    fn dispatcher_command_name_strips_logical_bin_prefixes() {
        assert_eq!(dispatcher_command_name("head"), "head");
        assert_eq!(dispatcher_command_name("/bin/cat"), "cat");
        assert_eq!(dispatcher_command_name("/usr/bin/cat"), "cat");
        assert_eq!(dispatcher_command_name("/usr/local/bin/cat"), "cat");
    }

    #[cfg(windows)]
    #[test]
    fn windows_cmd_switches_are_not_mapped_into_shell_root() {
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            std::env::temp_dir().to_string_lossy().to_string(),
        );
        let program = PathBuf::from(r"C:\Windows\System32\cmd.exe");
        let args = vec!["/C".to_string(), "echo child".to_string()];
        let (command, _) =
            external_command_for_named_program(&program, Some("cmd.exe"), &args, &env_vars, false);
        let actual = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(actual, args);
    }

    #[cfg(windows)]
    #[test]
    fn windows_find_user_command_prefers_native_wrapper_before_extensionless_script() {
        let bin_dir = std::env::temp_dir().join("rubash-native-wrapper-before-script");
        let _ = fs::remove_dir_all(&bin_dir);
        fs::create_dir_all(&bin_dir).unwrap();
        let script = bin_dir.join("code");
        let wrapper = bin_dir.join("code.cmd");
        fs::write(&script, "#!/usr/bin/env sh\n").unwrap();
        fs::write(&wrapper, "@echo off\r\n").unwrap();

        let mut env_vars = HashMap::new();
        env_vars.insert("PATH".to_string(), bin_dir.to_string_lossy().to_string());
        env_vars.insert("PATHEXT".to_string(), ".EXE;.PS1".to_string());

        assert_eq!(find_user_command("code", &env_vars), Some(wrapper));

        let _ = fs::remove_dir_all(bin_dir);
    }

    #[cfg(windows)]
    #[test]
    fn windows_find_user_command_prefers_ps1_before_extensionless_script() {
        let bin_dir = std::env::temp_dir().join("rubash-ps1-before-script");
        let _ = fs::remove_dir_all(&bin_dir);
        fs::create_dir_all(&bin_dir).unwrap();
        let script = bin_dir.join("tool");
        let wrapper = bin_dir.join("tool.ps1");
        fs::write(&script, "#!/usr/bin/env sh\n").unwrap();
        fs::write(&wrapper, "Write-Output tool\r\n").unwrap();

        let mut env_vars = HashMap::new();
        env_vars.insert("PATH".to_string(), bin_dir.to_string_lossy().to_string());
        env_vars.insert("PATHEXT".to_string(), ".EXE".to_string());

        assert_eq!(find_user_command("tool", &env_vars), Some(wrapper));

        let _ = fs::remove_dir_all(bin_dir);
    }

    #[cfg(windows)]
    #[test]
    fn windows_extensionless_script_without_sh_falls_back_to_current_shell() {
        let bin_dir = std::env::temp_dir().join("rubash-extensionless-self-shell");
        let _ = fs::remove_dir_all(&bin_dir);
        fs::create_dir_all(&bin_dir).unwrap();
        let script = bin_dir.join("code");
        fs::write(&script, "#!/usr/bin/env sh\n").unwrap();

        let mut env_vars = HashMap::new();
        env_vars.insert("PATH".to_string(), String::new());

        let (command, used_shell) = external_command_for_program(&script, &[".".into()], &env_vars);
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect::<Vec<_>>();

        assert!(used_shell);
        assert_eq!(
            PathBuf::from(command.get_program()),
            std::env::current_exe().unwrap()
        );
        // The wrapper's script argument is the child shell's $0
        // (findcmd.c:395 + execute_cmd.c:6252), carried in forward-slash
        // form — not the resolved Windows backslash path.
        assert_eq!(
            args,
            vec![script.to_string_lossy().replace('\\', "/"), ".".into()]
        );

        let _ = fs::remove_dir_all(bin_dir);
    }

    #[cfg(windows)]
    #[test]
    fn windows_ps1_commands_run_through_powershell_file() {
        let bin_dir = std::env::temp_dir().join("rubash-powershell-bin");
        let _ = fs::remove_dir_all(&bin_dir);
        fs::create_dir_all(&bin_dir).unwrap();
        let pwsh = bin_dir.join("pwsh");
        fs::write(&pwsh, "").unwrap();
        let script = bin_dir.join("probe.ps1");
        fs::write(&script, "").unwrap();

        let mut env_vars = HashMap::new();
        env_vars.insert("PATH".to_string(), bin_dir.to_string_lossy().to_string());

        let (command, used_shell) =
            external_command_for_program(&script, &["one".into(), "two".into()], &env_vars);
        let expected_script = cmd_compatible_windows_path(&script)
            .to_string_lossy()
            .to_string();
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect::<Vec<_>>();

        assert!(!used_shell);
        assert_eq!(PathBuf::from(command.get_program()), pwsh);
        assert_eq!(
            args,
            vec![
                "-NoProfile".to_string(),
                "-ExecutionPolicy".to_string(),
                "Bypass".to_string(),
                "-File".to_string(),
                expected_script,
                "one".to_string(),
                "two".to_string(),
            ]
        );

        let _ = fs::remove_dir_all(bin_dir);
    }

    #[cfg(windows)]
    #[test]
    fn windows_external_arguments_translate_shell_display_paths() {
        let env_vars = HashMap::new();
        let (command, used_shell) = external_command_for_program(
            &PathBuf::from("head.exe"),
            &["/c/Users/example/file.txt".to_string()],
            &env_vars,
        );
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect::<Vec<_>>();

        assert!(!used_shell);
        assert_eq!(args, vec![r"C:\Users\example\file.txt"]);
    }

    #[cfg(windows)]
    #[test]
    fn windows_external_arguments_preserve_native_literals_and_options() {
        let root = std::env::temp_dir().join("rubash-native-argv-literals");
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            root.to_string_lossy().to_string(),
        );

        let (command, used_shell) = external_command_for_program(
            &PathBuf::from("pwsh.exe"),
            &[
                "-Command".to_string(),
                r"Copy-Item full\bin\* smoke -Force".to_string(),
                "repos/nmap/nmap/contents/configure.ac?ref=v7.991".to_string(),
                "--send-only".to_string(),
                "/CN=test".to_string(),
            ],
            &env_vars,
        );
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect::<Vec<_>>();

        assert!(!used_shell);
        // push_external_args wraps wildcard-bearing argv in double quotes so
        // MSYS2/WinuxCmd-hosted children do not re-glob them (niubash#119):
        // `*` and `?` reach the child literally through CommandLineToArgvW.
        assert_eq!(
            args,
            vec![
                "-Command".to_string(),
                r#""Copy-Item full\bin\* smoke -Force""#.to_string(),
                r#""repos/nmap/nmap/contents/configure.ac?ref=v7.991""#.to_string(),
                "--send-only".to_string(),
                "/CN=test".to_string(),
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_external_arguments_preserve_bare_drive_shaped_patterns() {
        let env_vars = HashMap::new();
        let (command, used_shell) = external_command_for_program(
            &PathBuf::from("git.exe"),
            &["/h/".to_string(), "--literal".to_string()],
            &env_vars,
        );
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect::<Vec<_>>();

        assert!(!used_shell);
        assert_eq!(args, vec!["/h/".to_string(), "--literal".to_string()]);
    }

    #[cfg(windows)]
    #[test]
    fn windows_external_arguments_translate_drive_shaped_uniformly() {
        // Option B (niubash#124(b)): native children translate drive-shaped
        // `/X/...` operands UNCONDITIONALLY — the pre-Option-B existence
        // gate turned one argv into `D:\a` + `/d/b` mixed dialect and left
        // a native child unable to address a not-yet-existing target (an
        // output file being created). Ambiguous operands (git pathspecs,
        // regexes) belong to POSIX-aware children, which now receive
        // verbatim argv (posix_aware_child); a native git.exe under the
        // MSYS model gets the converted spelling, exactly as Git Bash
        // hands native children converted paths (MSYS_NO_PATHCONV is the
        // documented user-side opt-out there; __RUBASH_ARGV_DIALECT=legacy
        // is ours).
        let env_vars = HashMap::new();
        let (command, used_shell) = external_command_for_program(
            &PathBuf::from("git.exe"),
            &["/h/not-a-real-pathspec".to_string()],
            &env_vars,
        );
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect::<Vec<_>>();

        assert!(!used_shell);
        assert_eq!(args, vec!["H:\\not-a-real-pathspec".to_string()]);

        // The legacy escape hatch restores the existence-gated behavior
        // (nonexistent drive-shaped operand stays verbatim).
        let mut legacy_env = HashMap::new();
        legacy_env.insert("__RUBASH_ARGV_DIALECT".to_string(), "legacy".to_string());
        let (command, _) = external_command_for_program(
            &PathBuf::from("git.exe"),
            &["/h/not-a-real-pathspec".to_string()],
            &legacy_env,
        );
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect::<Vec<_>>();
        assert_eq!(args, vec!["/h/not-a-real-pathspec".to_string()]);
    }

    #[cfg(windows)]
    #[test]
    fn issue779_drive_root_forms_stay_verbatim_for_native_children() {
        // niubash#779 (owner ruling 2026-11-01; R0 for the root forms plus
        // the R2 cleanup): root forms (`/X`, `/X/`) reach a native child
        // verbatim on EVERY drive. A root-form token is indistinguishable
        // from a switch in the receiving program's grammar (`/c` is both
        // the C-drive root spelling and cmd.exe's run-and-exit flag), and
        // the #779 experiment round killed every discriminating rule —
        // unconditional translation and the existence gate score
        // identically on the killing rows (`cmd /c`, `xcopy /D`,
        // `robocopy /E`). Drive c's root forms used to be the exception:
        // they fell through the funnel's root-form guard and translated
        // to `C:\`, which also corrupted data-shaped operands (below).
        // With-components forms keep translating (Option B); the
        // spellings that reach a drive root are `/X/.`, `/mnt/X/`, `X:/`.
        let env_vars = HashMap::new();
        let native = PathBuf::from("git.exe");
        for root_form in ["/c", "/c/", "/d", "/d/", "/C/"] {
            assert_eq!(
                child_argv(&native, &[root_form], &env_vars),
                vec![root_form.to_string()],
                "root form {root_form:?} must reach a native child verbatim"
            );
        }
        // Overreach guard: with-components drive forms still translate.
        assert_eq!(
            child_argv(&native, &["/c/Users"], &env_vars),
            vec![r"C:\Users".to_string()]
        );
        assert_eq!(
            child_argv(&native, &["/d/x"], &env_vars),
            vec![r"D:\x".to_string()]
        );
        // The data case the old drive-c exception corrupted: `tr` is not
        // one of the grammar-masked tools (grep/sed/awk/find/basename/
        // dirname), so a native tr's SET1 flows through the funnel — and
        // `/c/` as SET1 is data, not a path. It used to arrive as `C:\`.
        let tr = PathBuf::from("tr.exe");
        assert_eq!(
            child_argv(&tr, &["/c/", "X"], &env_vars),
            vec!["/c/".to_string(), "X".to_string()]
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_native_argv_never_mixed_dialect() {
        // Option B class invariant (niubash#124(b)): one invocation, one
        // dialect. A native child receiving a drive-shaped POSIX operand
        // pair (one existing, one missing) must see BOTH in Windows form —
        // never `D:\existing` + `/d/missing` mixed. This is the exact
        // reproducer class from the reopened report (mktemp -p / mv / cp
        // operands), pinned at the funnel boundary.
        let env_vars = HashMap::new();
        let base = std::env::temp_dir().join("rubash-optb-mixed");
        std::fs::create_dir_all(base.join("m")).unwrap();
        let drive = base.to_string_lossy().to_string();
        let drive = drive.trim_end_matches('\\').to_string();
        let drive_letter = drive.chars().next().unwrap().to_ascii_lowercase();
        let posix_existing = format!("/{}{}/m", drive_letter, &drive[2..]).replace('\\', "/");
        let posix_missing =
            format!("/{}{}/missing/x", drive_letter, &drive[2..]).replace('\\', "/");

        let (command, _) = external_command_for_program(
            &PathBuf::from("git.exe"),
            &[posix_existing.clone(), posix_missing.clone()],
            &env_vars,
        );
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect::<Vec<_>>();
        assert_eq!(args.len(), 2, "both operands reach the child: {args:?}");
        for arg in &args {
            let bytes = arg.as_bytes();
            assert!(
                bytes.len() >= 3
                    && bytes[0].is_ascii_alphabetic()
                    && bytes[1] == b':'
                    && (bytes[2] == b'\\' || bytes[2] == b'/'),
                "native child argv must be uniform Windows form, got {arg:?}"
            );
        }

        // POSIX-aware children now take the SAME uniform Windows form
        // (rubash#592: the per-child verbatim premise died with the
        // toolchain evidence — sed/du had no operand resolution, niugit
        // existence-gates it). One invocation, one dialect, every class:
        // both operands arrive as `D:\...` whether they exist or not.
        let (command, _) = external_command_for_program(
            &PathBuf::from(r"C:\t\winuxcmd\usr\bin\winuxcmd.exe"),
            &[posix_existing.clone(), posix_missing.clone()],
            &env_vars,
        );
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect::<Vec<_>>();
        assert_eq!(args.len(), 2, "both operands reach the child: {args:?}");
        for arg in &args {
            let bytes = arg.as_bytes();
            assert!(
                bytes.len() >= 3
                    && bytes[0].is_ascii_alphabetic()
                    && bytes[1] == b':'
                    && (bytes[2] == b'\\' || bytes[2] == b'/'),
                "POSIX-aware child argv must be uniform Windows form, got {arg:?}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_external_arguments_repair_host_rewritten_drive_backslashes() {
        let env_vars = HashMap::new();
        let (command, used_shell) = external_command_for_program(
            &PathBuf::from("where.exe"),
            &["C://Windows//System32".to_string()],
            &env_vars,
        );
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect::<Vec<_>>();

        assert!(!used_shell);
        assert_eq!(args, vec!["C:\\Windows\\System32".to_string()]);
    }

    #[cfg(windows)]
    #[test]
    fn windows_external_arguments_preserve_leading_backslash_data() {
        let root = std::env::temp_dir().join("rubash-preserve-backslash-argument");
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            root.to_string_lossy().to_string(),
        );

        let (command, used_shell) = external_command_for_program(
            &PathBuf::from("tr.exe"),
            &[" ".to_string(), r"\n".to_string()],
            &env_vars,
        );
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect::<Vec<_>>();

        assert!(!used_shell);
        assert_eq!(args, vec![" ".to_string(), r"\n".to_string()]);
    }

    #[cfg(windows)]
    #[test]
    fn windows_dispatcher_receives_original_command_name_before_arguments() {
        let env_vars = HashMap::new();
        let (command, used_shell) = external_command_for_named_program(
            Path::new(r"C:\tools\winuxcmd.exe"),
            Some("head"),
            &["-3000".to_string(), "input.txt".to_string()],
            &env_vars,
            false,
        );
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect::<Vec<_>>();

        assert!(!used_shell);
        assert_eq!(args, vec!["head", "-3000", "input.txt"]);
    }

    #[cfg(windows)]
    #[test]
    fn windows_dispatcher_does_not_re_dispatch_itself() {
        let env_vars = HashMap::new();
        for command_name in ["winuxcmd", "winuxcmd.exe", r"C:\tools\winuxcmd.exe"] {
            let (command, used_shell) = external_command_for_named_program(
                Path::new(r"C:\tools\winuxcmd.exe"),
                Some(command_name),
                &["--version".to_string()],
                &env_vars,
                false,
            );
            let args = command
                .get_args()
                .map(|arg| arg.to_string_lossy().to_string())
                .collect::<Vec<_>>();

            assert!(!used_shell);
            assert_eq!(args, vec!["--version"], "command name: {command_name}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_unc_path_with_single_leading_backslash_is_restored() {
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            std::env::temp_dir().to_string_lossy().to_string(),
        );

        // After shell backslash escaping, `\\DFDB-A1` becomes `\DFDB-A1`.
        // shell_path_to_windows should restore it to `\\DFDB-A1` (UNC).
        assert_eq!(
            shell_path_to_windows(r"\DFDB-A1", &env_vars),
            PathBuf::from(r"\\DFDB-A1")
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_unc_path_with_share_is_restored() {
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            std::env::temp_dir().to_string_lossy().to_string(),
        );

        // `\DFDB-A1\share` after shell escaping should become UNC.
        assert_eq!(
            shell_path_to_windows(r"\DFDB-A1\share", &env_vars),
            PathBuf::from(r"\\DFDB-A1\share")
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_root_relative_drive_path_not_treated_as_unc() {
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            std::env::temp_dir().to_string_lossy().to_string(),
        );

        // A path like `\C:\Users` with a drive letter after the first
        // backslash should NOT be treated as UNC.
        assert_eq!(
            shell_path_to_windows(r"\C:\Users", &env_vars),
            PathBuf::from(r"C:\Users")
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_bare_leading_backslash_becomes_unc_root() {
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            std::env::temp_dir().to_string_lossy().to_string(),
        );

        // A bare single backslash should become UNC root.
        assert_eq!(shell_path_to_windows(r"\", &env_vars), PathBuf::from(r"\\"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_mnt_drive_paths_map_to_windows_drives() {
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            std::env::temp_dir().to_string_lossy().to_string(),
        );

        // /mnt/c -> C:\
        assert_eq!(
            shell_path_to_windows("/mnt/c", &env_vars),
            PathBuf::from(r"C:\")
        );
        // /mnt/c/some/path -> C:\some\path
        assert_eq!(
            shell_path_to_windows("/mnt/c/some/path", &env_vars),
            PathBuf::from(r"C:\some\path")
        );
        // /mnt/d -> D:\
        assert_eq!(
            shell_path_to_windows("/mnt/d", &env_vars),
            PathBuf::from(r"D:\")
        );
        // /mnt/e/Users -> E:\Users
        assert_eq!(
            shell_path_to_windows("/mnt/e/Users", &env_vars),
            PathBuf::from(r"E:\Users")
        );
        // /mnt/z -> Z:\
        assert_eq!(
            shell_path_to_windows("/mnt/z", &env_vars),
            PathBuf::from(r"Z:\")
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_mnt_drive_paths_are_case_insensitive() {
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            std::env::temp_dir().to_string_lossy().to_string(),
        );

        // /mnt/C -> C:\ (uppercase drive letter)
        assert_eq!(
            shell_path_to_windows("/mnt/C", &env_vars),
            PathBuf::from(r"C:\")
        );
        // /mnt/D/path -> D:\path
        assert_eq!(
            shell_path_to_windows("/mnt/D/path", &env_vars),
            PathBuf::from(r"D:\path")
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_mnt_drive_paths_need_translation() {
        let env_vars = HashMap::new();

        // All /mnt/X paths should need translation
        assert!(windows_external_absolute_argument_needs_translation(
            "/mnt/c", &env_vars
        ));
        assert!(windows_external_absolute_argument_needs_translation(
            "/mnt/d/some/path",
            &env_vars
        ));
        assert!(windows_external_absolute_argument_needs_translation(
            "/mnt/z", &env_vars
        ));

        // Invalid /mnt paths should not need translation
        assert!(!windows_external_absolute_argument_needs_translation(
            "/mnt", &env_vars
        ));
        assert!(!windows_external_absolute_argument_needs_translation(
            "/mnt/", &env_vars
        ));
        assert!(!windows_external_absolute_argument_needs_translation(
            "/mnt/123", &env_vars
        ));
        // /mnt/cfoo should NOT match (letter not followed by / or end-of-string)
        assert!(!windows_external_absolute_argument_needs_translation(
            "/mnt/cfoo",
            &env_vars
        ));
    }

    #[cfg(windows)]
    #[test]
    fn windows_bare_root_slash_argument_never_translates() {
        // unixwin/niubash#153: a single "/" is an operand character (expr's
        // division operator, tr's SET1), not a path operand. GNU passes
        // argv verbatim (execute_cmd.c:6126 shell_execve); translating "/"
        // to the configured shell root corrupted `expr 10 / 3` (rc=2 with
        // the root path as the "unexpected argument") and `tr / X` (SET1
        // silently replaced by the root path string). Must hold both with
        // and without a configured root.
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            std::env::temp_dir().to_string_lossy().to_string(),
        );
        assert!(!windows_external_absolute_argument_needs_translation(
            "/", &env_vars
        ));
        let empty = HashMap::new();
        assert!(!windows_external_absolute_argument_needs_translation(
            "/", &empty
        ));
        // Root-mapped logical dirs keep their (existence-checked)
        // translation so the gnu-compat fixture root still works.
        let root = std::env::temp_dir().join("rubash-logical-root-paths");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        let mut rooted = HashMap::new();
        rooted.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            root.to_string_lossy().into_owned(),
        );
        assert!(windows_external_absolute_argument_needs_translation(
            "/bin", &rooted
        ));
    }

    #[cfg(windows)]
    #[test]
    fn windows_path_parameter_arguments_never_empty_or_quoted() {
        // unixwin/niubash#124 (reopened): the reported symptom was `mktemp -p
        // "$d"` failing with template `""/x.XXXXXX`, which is exactly what a
        // child sees when the -p value arrives as two literal `"` characters
        // (byte-verified against GNU coreutils mktemp 8.32: `mktemp -p '""'
        // x.XXXXXX` prints that very message). GNU hands argv verbatim to
        // execve (execute_cmd.c:6126 shell_execve); the Windows adaptation
        // may translate a path-shaped operand to drive form, but it must
        // never empty it or let quoting leak into the value. Pin the whole
        // path-parameter family (mktemp -p/--tmpdir=, tar -C/-o, cp/mv
        // operands) across existing/missing targets, Windows-form input,
        // relative operands, and comsub-captured round-trips: every output
        // keeps the full value with no `"` byte.
        let env = {
            let mut env_vars = HashMap::new();
            env_vars.insert(
                "__RUBASH_SHELL_ROOT".to_string(),
                std::env::temp_dir().to_string_lossy().to_string(),
            );
            env_vars
        };
        let base = std::env::temp_dir().join("rubash-p124-path-params");
        std::fs::create_dir_all(base.join("m")).unwrap();
        let drive = base.to_string_lossy().to_string();
        let drive = drive.trim_end_matches('\\').to_string();
        let drive_letter = drive.chars().next().unwrap().to_ascii_lowercase();
        let posix = format!("/{}{}", drive_letter, &drive[2..]).replace('\\', "/");
        let posix_existing = format!("{}/m", posix);
        let posix_missing = format!("{}/missing", posix);
        let win_existing = format!("{}/m", drive);
        let win_missing = format!("{}/missing", drive);

        let attached_tmpdir = format!("--tmpdir={posix_existing}");
        let attached_p = format!("-p{posix_existing}");
        let shapes = [
            // (label, argument)
            ("-p existing POSIX", posix_existing.as_str()),
            ("-p existing Windows", win_existing.as_str()),
            ("-p missing POSIX", posix_missing.as_str()),
            ("-p missing Windows", win_missing.as_str()),
            ("--tmpdir= attached", attached_tmpdir.as_str()),
            ("-p attached", attached_p.as_str()),
            ("relative operand", "m"),
            ("comsub-captured Windows form", win_existing.as_str()),
        ];
        for (label, arg) in shapes {
            let translated = external_argument_path(arg, &env);
            assert!(!translated.is_empty(), "{label}: emptied {arg:?}");
            assert!(
                !translated.contains('"'),
                "{label}: literal quote leaked into {translated:?}"
            );
            // The value must survive whole: it either stays verbatim or maps
            // onto the same drive with the same tail components.
            if translated != arg {
                let normalized = translated.replace('\\', "/");
                assert!(
                    normalized.starts_with(&win_existing.replace('\\', "/"))
                        || normalized.starts_with(&win_missing.replace('\\', "/")),
                    "{label}: value changed meaning: {arg:?} -> {translated:?}"
                );
            }
        }
        // Empty-string operand (host-boundary quote collapse can reduce
        // `d="..."` to empty): stays empty, never gains `""` payload bytes.
        assert_eq!(external_argument_path("", &env), "");
    }

    // ---- rubash#1506: /dev/null for native children ------------------------

    #[test]
    fn native_null_device_argument_value_positions() {
        // The reporter's shapes: a standalone operand, and the value of
        // curl's separate `-o` (translated word-by-word at the funnel, so
        // the pair is `-o` verbatim + the token rewritten).
        assert_eq!(
            native_null_device_argument("/dev/null").as_deref(),
            Some("nul")
        );
        let pair: Vec<String> = ["-s", "-o", "/dev/null"]
            .into_iter()
            .map(|arg| native_null_device_argument(arg).unwrap_or_else(|| arg.to_string()))
            .collect();
        assert_eq!(pair, ["-s", "-o", "nul"]);
        // Short-option attached value, plain and bundled.
        assert_eq!(
            native_null_device_argument("-o/dev/null").as_deref(),
            Some("-onul")
        );
        assert_eq!(
            native_null_device_argument("-so/dev/null").as_deref(),
            Some("-sonul")
        );
        assert_eq!(
            native_null_device_argument("-o=/dev/null").as_deref(),
            Some("-o=nul")
        );
        // Assignment-shaped and long-option attached values.
        assert_eq!(
            native_null_device_argument("FOO=/dev/null").as_deref(),
            Some("FOO=nul")
        );
        assert_eq!(
            native_null_device_argument("--output=/dev/null").as_deref(),
            Some("--output=nul")
        );
    }

    #[test]
    fn native_null_device_argument_rejects_lookalikes() {
        for arg in [
            // Case variants: the existing device table matches /dev/null
            // exactly (only the native name NUL folds case).
            "/DEV/NULL",
            "/Dev/Null",
            "/dev/NULL",
            // Trailing slash / doubled separators are not the token.
            "/dev/null/",
            "/dev/null//",
            "/dev//null",
            // Paths that merely contain the component, and relatives.
            "/foo/dev/null",
            "/dev/null/x",
            "/dev/nullfoo",
            "/dev/null.bak",
            "dev/null",
            "./dev/null",
            // Quoted literals: the quote bytes are data, not a path word
            // (quote removal happens in the lexer, before this funnel).
            "\"/dev/null\"",
            "'/dev/null'",
            "\"FOO=/dev/null\"",
            // The token embedded in script/sentence data.
            "open('/dev/null')",
            "send it to /dev/null please",
            "a=/dev/null b",
            // Assignment-shaped data whose prefix is not a name/switch:
            // empty, path-shaped, or whitespace-bearing.
            "=/dev/null",
            "/tmp/x=/dev/null",
            "my file=/dev/null",
            // The fd-bound siblings keep the rubash#120 verbatim rule:
            // they name the child's descriptors, not a sink.
            "/dev/stdin",
            "/dev/stdout",
            "/dev/stderr",
            "/dev/fd/0",
            "/dev/fd/1",
            "/dev/tty",
            "/dev",
            // Already-native spellings and non-operands pass through.
            "nul",
            "NUL",
            "",
            "-",
            "--",
            "-o",
            "/",
        ] {
            assert_eq!(
                native_null_device_argument(arg),
                None,
                "{arg:?} must not be rewritten"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_external_argument_path_translates_null_device() {
        // The funnel itself: on Windows a native child receives `nul`,
        // while the #120 fd-bound devices and lookalike paths stay
        // verbatim. (Off Windows the funnel is the identity, so the
        // cross-platform tests above pin the pure function instead.)
        let env = HashMap::new();
        assert_eq!(external_argument_path("/dev/null", &env), "nul");
        assert_eq!(external_argument_path("-o/dev/null", &env), "-onul");
        assert_eq!(external_argument_path("FOO=/dev/null", &env), "FOO=nul");
        assert_eq!(
            external_argument_path("--output=/dev/null", &env),
            "--output=nul"
        );
        assert_eq!(external_argument_path("/dev/stdout", &env), "/dev/stdout");
        assert_eq!(external_argument_path("/dev/fd/1", &env), "/dev/fd/1");
        assert_eq!(
            external_argument_path("/foo/dev/null", &env),
            "/foo/dev/null"
        );
        assert_eq!(external_argument_path("/dev/null/", &env), "/dev/null/");
    }

    // ---- Option B (niubash#124(b)): per-child argv dialect -------------------

    #[test]
    fn argv_dialect_legacy_escape_hatch() {
        let mut env = HashMap::new();
        assert!(!argv_dialect_legacy(&env), "unset must mean Option B");
        env.insert("__RUBASH_ARGV_DIALECT".to_string(), "legacy".to_string());
        assert!(argv_dialect_legacy(&env));
        env.insert("__RUBASH_ARGV_DIALECT".to_string(), "LEGACY".to_string());
        assert!(argv_dialect_legacy(&env), "match is case-insensitive");
        env.insert("__RUBASH_ARGV_DIALECT".to_string(), "optionb".to_string());
        assert!(!argv_dialect_legacy(&env));
    }

    #[cfg(windows)]
    #[test]
    fn posix_aware_child_detection_routes() {
        // Route 1: the winuxcmd dispatcher itself (name match; no file needed).
        assert!(posix_aware_child(
            Path::new(r"C:\tools\winuxcmd\usr\bin\winuxcmd.exe"),
            &HashMap::new()
        ));
        assert!(posix_aware_child(
            Path::new(r"C:\t\WINUXCMD.exe"),
            &HashMap::new()
        ));

        // Route 2: under the env-configured WinuxCmd root (WINUXCMD_HOME is
        // set by Executor::set_winuxcmd_path). Only hardlinks of winuxcmd.exe
        // count as applets; a separate third-party file in the same tree is
        // native (D6: rg/bat/fd have no shell-tree layer).
        let home_root = std::env::temp_dir().join("rubash-optb-wcmd-home");
        let _ = fs::remove_dir_all(&home_root);
        let home_bin = home_root.join("usr").join("bin");
        fs::create_dir_all(&home_bin).unwrap();
        fs::write(home_bin.join("winuxcmd.exe"), b"MZ").unwrap();
        fs::hard_link(home_bin.join("winuxcmd.exe"), home_bin.join("ls.exe")).unwrap();
        fs::write(home_bin.join("rg.exe"), b"third-party").unwrap();

        let mut env = HashMap::new();
        env.insert(
            "WINUXCMD_HOME".to_string(),
            home_root.to_string_lossy().into_owned(),
        );
        assert!(posix_aware_child(&home_bin.join("ls.exe"), &env));
        assert!(
            !posix_aware_child(&home_bin.join("rg.exe"), &env),
            "third-party tree member must not be POSIX-aware"
        );
        assert!(!posix_aware_child(
            &home_root.join("winuxcmd-other").join("x.exe"),
            &env
        ));
        assert!(!posix_aware_child(
            Path::new(r"D:\elsewhere\node.exe"),
            &env
        ));

        // Route 3: the per-tree winuxcmd.exe marker probe — a WinuxCmd
        // installation reached through PATH without any env configuration.
        let root = std::env::temp_dir().join("rubash-optb-wcmd-tree");
        let _ = fs::remove_dir_all(&root);
        let usr_bin = root.join("usr").join("bin");
        fs::create_dir_all(&usr_bin).unwrap();
        fs::write(usr_bin.join("winuxcmd.exe"), b"MZ").unwrap();
        fs::hard_link(usr_bin.join("winuxcmd.exe"), usr_bin.join("printf.exe")).unwrap();
        fs::write(usr_bin.join("fd.exe"), b"third-party").unwrap();
        assert!(posix_aware_child(
            &usr_bin.join("printf.exe"),
            &HashMap::new()
        ));
        assert!(!posix_aware_child(&usr_bin.join("fd.exe"), &HashMap::new()));

        // Flat (legacy) installation layout: marker directly in the root.
        let flat = std::env::temp_dir().join("rubash-optb-wcmd-flat");
        let _ = fs::remove_dir_all(&flat);
        fs::create_dir_all(&flat).unwrap();
        fs::write(flat.join("winuxcmd.exe"), b"MZ").unwrap();
        fs::hard_link(flat.join("winuxcmd.exe"), flat.join("printf.exe")).unwrap();
        assert!(posix_aware_child(&flat.join("printf.exe"), &HashMap::new()));

        // A plain directory without the marker stays native.
        let plain = std::env::temp_dir().join("rubash-optb-plain-tree");
        let _ = fs::remove_dir_all(&plain);
        let plain_bin = plain.join("usr").join("bin");
        fs::create_dir_all(&plain_bin).unwrap();
        fs::write(plain_bin.join("node.exe"), b"MZ").unwrap();
        assert!(!posix_aware_child(
            &plain_bin.join("node.exe"),
            &HashMap::new()
        ));

        let _ = fs::remove_dir_all(&home_root);
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&flat);
        let _ = fs::remove_dir_all(&plain);
    }

    #[cfg(windows)]
    #[test]
    fn issue2225_fifo_marker_aware_classification() {
        // The dispatcher itself bridges markers (name match; no file
        // needed) — its runtime owns open_fifo_read_handle.
        assert!(winuxcmd_fifo_marker_aware(
            Path::new(r"C:\tools\winuxcmd\usr\bin\winuxcmd.exe"),
            &HashMap::new()
        ));

        // Under the env-configured WinuxCmd root: only hardlinks of the
        // tree's winuxcmd.exe are the runtime binary. A separate file in
        // the same tree (third-party package, or a plain COPY of the
        // dispatcher) contains no bridging runtime and must classify as
        // not aware — tree membership alone is not awareness (D6).
        let home_root = std::env::temp_dir().join("rubash-2225-wcmd-home");
        let _ = fs::remove_dir_all(&home_root);
        let home_bin = home_root.join("usr").join("bin");
        fs::create_dir_all(&home_bin).unwrap();
        fs::write(home_bin.join("winuxcmd.exe"), b"MZ").unwrap();
        fs::hard_link(home_bin.join("winuxcmd.exe"), home_bin.join("cat.exe")).unwrap();
        fs::write(home_bin.join("rg.exe"), b"third-party").unwrap();
        fs::copy(home_bin.join("winuxcmd.exe"), home_bin.join("head.exe")).unwrap();

        let mut env = HashMap::new();
        env.insert(
            "WINUXCMD_HOME".to_string(),
            home_root.to_string_lossy().into_owned(),
        );
        assert!(winuxcmd_fifo_marker_aware(&home_bin.join("cat.exe"), &env));
        assert!(
            !winuxcmd_fifo_marker_aware(&home_bin.join("rg.exe"), &env),
            "third-party tree member must not receive marker operands"
        );
        assert!(
            !winuxcmd_fifo_marker_aware(&home_bin.join("head.exe"), &env),
            "a plain copy of the dispatcher is not the runtime binary"
        );
        assert!(!winuxcmd_fifo_marker_aware(
            Path::new(r"C:\Windows\System32\findstr.exe"),
            &env
        ));
        assert!(!winuxcmd_fifo_marker_aware(
            Path::new(r"D:\elsewhere\node.exe"),
            &env
        ));

        // No env configuration: a hardlink applet in a tree carrying the
        // winuxcmd.exe marker still classifies aware via the per-tree
        // probe (a PATH-reached install).
        let root = std::env::temp_dir().join("rubash-2225-wcmd-tree");
        let _ = fs::remove_dir_all(&root);
        let usr_bin = root.join("usr").join("bin");
        fs::create_dir_all(&usr_bin).unwrap();
        fs::write(usr_bin.join("winuxcmd.exe"), b"MZ").unwrap();
        fs::hard_link(usr_bin.join("winuxcmd.exe"), usr_bin.join("cat.exe")).unwrap();
        assert!(winuxcmd_fifo_marker_aware(
            &usr_bin.join("cat.exe"),
            &HashMap::new()
        ));

        let _ = fs::remove_dir_all(&home_root);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn third_party_tree_member_translates_shell_tree_operands() {
        // D6: rg/bat/fd live under the WinuxCmd tree as standalone binaries.
        // They must take the native funnel: `/tmp/f` and `/mnt/c/...` become
        // Windows spellings before CreateProcess, not verbatim POSIX words.
        let root = std::env::temp_dir().join("rubash-d6-third-party");
        let _ = fs::remove_dir_all(&root);
        let usr_bin = root.join("usr").join("bin");
        fs::create_dir_all(&usr_bin).unwrap();
        fs::write(usr_bin.join("winuxcmd.exe"), b"MZ").unwrap();
        fs::hard_link(usr_bin.join("winuxcmd.exe"), usr_bin.join("ls.exe")).unwrap();
        fs::write(usr_bin.join("rg.exe"), b"third-party").unwrap();

        let env_vars = i164_rooted_env(&root);
        let rg = usr_bin.join("rg.exe");
        let ls = usr_bin.join("ls.exe");

        // Applet keeps the shell-tree spelling verbatim.
        assert_eq!(
            child_argv(&ls, &["/tmp"], &env_vars),
            vec!["/tmp".to_string()]
        );

        // Third-party gets a native path for the same operand.
        let rg_tmp = child_argv(&rg, &["/tmp"], &env_vars);
        assert_eq!(rg_tmp.len(), 1);
        assert!(
            !rg_tmp[0].starts_with('/'),
            "third-party /tmp must translate, got {}",
            rg_tmp[0]
        );

        let rg_mnt = child_argv(&rg, &["/mnt/c/Windows"], &env_vars);
        assert_eq!(rg_mnt, vec![r"C:\Windows".to_string()]);

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn path_prefix_match_ignores_case_and_components() {
        assert!(path_starts_with_ignore_case(
            Path::new(r"C:\Tools\WinuxCmd\usr\bin\ls.exe"),
            Path::new(r"c:\tools\winuxcmd")
        ));
        assert!(path_starts_with_ignore_case(
            Path::new(r"C:/Tools/WinuxCmd/ls.exe"),
            Path::new(r"c:\tools\winuxcmd")
        ));
        assert!(!path_starts_with_ignore_case(
            Path::new(r"C:\Tools\WinuxCmd2\ls.exe"),
            Path::new(r"c:\tools\winuxcmd")
        ));
        assert!(!path_starts_with_ignore_case(
            Path::new(r"C:\tools"),
            Path::new(r"c:\tools\winuxcmd")
        ));
    }

    #[cfg(windows)]
    #[test]
    fn under_winuxcmd_tree_marker_probe() {
        // NOTE: the probe is memoized per process — use distinct trees so
        // this test cannot read another test's cache entry (and vice
        // versa). The program file must exist: the root derivation treats
        // an existing file's parent as the bin directory.
        let root = std::env::temp_dir().join("rubash-optb-marker-probe");
        let usr_bin = root.join("usr").join("bin");
        std::fs::create_dir_all(&usr_bin).unwrap();
        std::fs::write(usr_bin.join("cat.exe"), b"MZ").unwrap();
        // No marker yet: native.
        assert!(!under_winuxcmd_tree(&usr_bin.join("cat.exe")));
        let marked = std::env::temp_dir().join("rubash-optb-marker-probe-marked");
        let marked_bin = marked.join("usr").join("bin");
        std::fs::create_dir_all(&marked_bin).unwrap();
        std::fs::write(marked_bin.join("winuxcmd.exe"), b"MZ").unwrap();
        std::fs::write(marked_bin.join("cat.exe"), b"MZ").unwrap();
        assert!(under_winuxcmd_tree(&marked_bin.join("cat.exe")));
    }

    #[cfg(windows)]
    #[test]
    fn windows_mnt_drive_paths_do_not_false_positive() {
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            std::env::temp_dir().to_string_lossy().to_string(),
        );

        // /mnt/cfoo should NOT map to C:\foo — it should fall through to shell root
        let result = shell_path_to_windows("/mnt/cfoo", &env_vars);
        let root_str = std::env::temp_dir().to_string_lossy().to_string();
        assert!(result.starts_with(&root_str));
        assert!(result.ends_with("mnt\\cfoo"));

        // /mnt/c without trailing slash maps correctly
        assert_eq!(
            shell_path_to_windows("/mnt/c", &env_vars),
            PathBuf::from(r"C:\")
        );
        // /mnt/c/ with trailing slash also maps correctly
        assert_eq!(
            shell_path_to_windows("/mnt/c/", &env_vars),
            PathBuf::from(r"C:\")
        );
    }

    // ---- unixwin/niubash#164: virtual system roots for every child class ----

    /// Fixture install tree: <root>/usr/bin/{winuxcmd.exe marker,ls.exe},
    /// <root>/etc/i164.conf. __RUBASH_SHELL_ROOT points at <root> so the
    /// root map
    /// (/usr -> <root>\usr etc.) is active, mirroring the niu host.
    #[cfg(windows)]
    fn i164_fixture_root() -> PathBuf {
        let root = std::env::temp_dir().join("rubash-i164-root");
        let _ = fs::remove_dir_all(&root);
        let usr_bin = root.join("usr").join("bin");
        fs::create_dir_all(&usr_bin).unwrap();
        fs::create_dir_all(root.join("etc")).unwrap();
        fs::write(usr_bin.join("winuxcmd.exe"), b"MZ").unwrap();
        fs::hard_link(usr_bin.join("winuxcmd.exe"), usr_bin.join("ls.exe")).unwrap();
        fs::write(root.join("etc").join("i164.conf"), b"i164\n").unwrap();
        root
    }

    #[cfg(windows)]
    fn i164_rooted_env(root: &Path) -> HashMap<String, String> {
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            root.to_string_lossy().into_owned(),
        );
        env_vars
    }

    #[cfg(windows)]
    fn child_argv(
        program: &Path,
        args: &[&str],
        env_vars: &HashMap<String, String>,
    ) -> Vec<String> {
        let (command, _) = external_command_for_program(
            program,
            &args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>(),
            env_vars,
        );
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    }

    #[cfg(windows)]
    #[test]
    fn shell_tree_arguments_are_verbatim_for_coreutils_and_translate_for_others() {
        // niubash#346 ("coreutils own the shell tree") x niubash#164 matrix:
        // the bundled coreutils — the winuxcmd dispatcher and every applet
        // under its tree (`posix_aware`) — resolve {/usr, /usr/bin, /etc/...,
        // /tmp, /home, /mnt/X} through their own shell-tree layer
        // (WinuxCmd native_path.cppm shell_tree_to_native_w), so those
        // spellings reach them VERBATIM and render the POSIX face.
        //
        // Every other child class (native exes, cmd, MSYS/Cygwin tools) still
        // resolves the same roots through the engine map (shell_path_to_windows
        // — the map `cd` uses), so `ls /usr/bin | wc -l` lists the bundled tree
        // instead of failing with rc=2 on the verbatim POSIX spelling. MSYS
        // model evidence: Git Bash hands native children `D:/Git/usr/bin` for
        // /usr/bin and the %TEMP% spelling for /tmp.
        let root = i164_fixture_root();
        let env_vars = i164_rooted_env(&root);
        let mut env_with_home = env_vars.clone();
        env_with_home.insert("HOME".to_string(), r"C:\Users\i164home".to_string());

        let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");
        let applet = root.join("usr").join("bin").join("ls.exe");
        let native = PathBuf::from("git.exe");
        let cmd = PathBuf::from(r"C:\Windows\System32\cmd.exe");

        let usr_bin = root.join("usr").join("bin").to_string_lossy().into_owned();
        let usr = root.join("usr").to_string_lossy().into_owned();
        let etc_conf = root
            .join("etc")
            .join("i164.conf")
            .to_string_lossy()
            .into_owned();

        // Coreutils class: the shell-tree spelling stays verbatim, in the
        // dispatcher route and for an under-tree applet exe alike.
        for operand in [
            "/usr",
            "/usr/bin",
            "/etc/i164.conf",
            "/tmp",
            "/tmp/x",
            "/home",
            "/home/u/x",
            "/mnt/c",
            "/mnt/c/Users",
        ] {
            // Applet class 1: the winuxcmd dispatcher route (prepends the
            // dispatch name, then the verbatim operand).
            let (command, _) = external_command_for_named_program(
                &dispatcher,
                Some("ls"),
                &[operand.to_string()],
                &env_vars,
                false,
            );
            let argv = command
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>();
            assert_eq!(argv, vec!["ls".to_string(), operand.to_string()]);

            // Applet class 2: an applet executable under the WinuxCmd tree.
            assert_eq!(
                child_argv(&applet, &[operand], &env_vars),
                vec![operand.to_string()],
                "coreutils operand {operand:?} must stay verbatim"
            );
        }

        // Non-shell classes: the engine map still owns the same roots.
        for (operand, expected) in [
            ("/usr", usr.as_str()),
            ("/usr/bin", usr_bin.as_str()),
            ("/etc/i164.conf", etc_conf.as_str()),
        ] {
            assert_eq!(child_argv(&native, &[operand], &env_vars), vec![expected]);
            assert_eq!(
                child_argv(&cmd, &["/C", "echo", operand], &env_vars),
                vec!["/C".to_string(), "echo".to_string(), expected.to_string()]
            );
        }

        // /tmp maps to the per-user temp base (niubash#94), not the install
        // tree — exactly the target MSYS uses for native children.
        assert_eq!(
            child_argv(&native, &["/tmp"], &env_vars),
            vec![std::env::temp_dir().to_string_lossy().into_owned()]
        );
        assert_eq!(
            child_argv(&native, &["/tmp/x"], &env_vars),
            vec![std::env::temp_dir()
                .join("x")
                .to_string_lossy()
                .into_owned()]
        );

        // /home maps to the real home's parent (HOME/USERPROFILE map).
        assert_eq!(
            child_argv(&native, &["/home"], &env_with_home),
            vec![r"C:\Users".to_string()]
        );
        assert_eq!(
            child_argv(&native, &["/home/u/x"], &env_with_home),
            vec![r"C:\Users\u\x".to_string()]
        );

        let _ = fs::remove_dir_all(&root);
    }

    // ---- pathmatrix section 7 item 1: namespace bridges cross verbatim ----

    #[cfg(windows)]
    #[test]
    fn pathmatrix_bridge_wsl_argv_crosses_verbatim() {
        // Final ruling 2026-10-27 item (a): wsl is a namespace bridge —
        // its argv is interpreted inside the WSL guest's filesystem
        // namespace, so every word crosses the spawn boundary
        // byte-for-byte. The pre-exclusion funnel rewrote the /home word
        // through the home map (section 3 bridge_wsl cell: /home/user/...
        // became C:/users\user\...). The token set gives every funnel rule
        // a representative — home map, /tmp map, a root-mapped virtual
        // root, a drive form, the /dev/null rewrite — so the pin guards
        // the whole exclusion, not just the one rule the matrix caught.
        let root = i164_fixture_root();
        let env_vars = i164_rooted_env(&root);
        let wsl = PathBuf::from(r"C:\Windows\System32\wsl.exe");

        let args = [
            "-d",
            "Ubuntu",
            "cat",
            "/home/user/PM_PAYLOAD_HOME_MARKER.txt",
            "/tmp/x",
            "/usr/bin",
            "/c/Windows/win.ini",
            "/dev/null",
        ];
        assert_eq!(
            child_argv(&wsl, &args, &env_vars),
            args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>()
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn pathmatrix_bridge_ssh_argv_crosses_verbatim() {
        // The remote command words name files on the SSH server, not on
        // this machine: the pre-exclusion funnel prefixed /var/log/x with
        // the enclave root (section 3 bridge_ssh cell:
        // C:\niu-payload\var\log\x). Host word and command word are not
        // path-shaped and stay untouched either way; the three path-shaped
        // words are the discriminating ones.
        let root = i164_fixture_root();
        let env_vars = i164_rooted_env(&root);
        let ssh = PathBuf::from(r"C:\Windows\System32\OpenSSH\ssh.exe");

        let args = [
            "deploy@build-box",
            "cat",
            "/var/log/x",
            "/tmp/x",
            "/c/Windows/win.ini",
        ];
        assert_eq!(
            child_argv(&ssh, &args, &env_vars),
            args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>()
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn pathmatrix_bridge_openssh_family_members_cross_verbatim() {
        // Class membership is the platform property, not the two headline
        // names: scp/sftp operands are remote-namespace paths by the same
        // property and cross verbatim too.
        let root = i164_fixture_root();
        let env_vars = i164_rooted_env(&root);

        for program in [
            PathBuf::from(r"C:\Windows\System32\OpenSSH\scp.exe"),
            PathBuf::from(r"C:\Windows\System32\OpenSSH\sftp.exe"),
        ] {
            for operand in ["/tmp/x", "/home/u/x", "/usr/bin"] {
                assert_eq!(
                    child_argv(&program, &[operand], &env_vars),
                    vec![operand.to_string()],
                    "bridge operand {operand:?} must stay verbatim for {program:?}"
                );
            }
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn pathmatrix_bridge_exclusion_is_class_scoped_native_still_translates() {
        // The exclusion is scoped to the bridge class: a native child
        // takes the same shapes through the funnel exactly as before
        // (expectations mirror the #164/#592 sibling pins).
        let root = i164_fixture_root();
        let env_vars = i164_rooted_env(&root);
        let mut env_with_home = env_vars.clone();
        env_with_home.insert("HOME".to_string(), r"C:\Users\i164home".to_string());
        let native = PathBuf::from("git.exe");

        assert_eq!(
            child_argv(&native, &["/tmp/x"], &env_vars),
            vec![std::env::temp_dir()
                .join("x")
                .to_string_lossy()
                .into_owned()]
        );
        assert_eq!(
            child_argv(&native, &["/home/u/x"], &env_with_home),
            vec![r"C:\Users\u\x".to_string()]
        );
        assert_eq!(
            child_argv(&native, &["/usr/bin"], &env_vars),
            vec![root.join("usr").join("bin").to_string_lossy().into_owned()]
        );
        assert_eq!(
            child_argv(&native, &["/c/Windows"], &env_vars),
            vec![r"C:\Windows".to_string()]
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn pathmatrix_bridge_legacy_dialect_restores_funnel() {
        // __RUBASH_ARGV_DIALECT=legacy is the internal field rollback for
        // the whole Option B dialect; the bridge class rides the same
        // hatch, so the rollback restores the pre-exclusion funnel for
        // bridge children too (an existing root target translates through
        // the native funnel, a missing one stays verbatim — the legacy
        // existence gate of the sibling pins).
        let root = i164_fixture_root();
        let mut env_vars = i164_rooted_env(&root);
        env_vars.insert("__RUBASH_ARGV_DIALECT".to_string(), "legacy".to_string());
        let wsl = PathBuf::from(r"C:\Windows\System32\wsl.exe");

        assert_eq!(
            child_argv(&wsl, &["/usr/bin"], &env_vars),
            vec![root.join("usr").join("bin").to_string_lossy().into_owned()]
        );
        assert_eq!(
            child_argv(&wsl, &["/usr/definitely/missing"], &env_vars),
            vec!["/usr/definitely/missing".to_string()]
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn windows_virtual_system_root_arguments_keep_option_b_shapes_verbatim() {
        // niubash#164 does NOT widen translation past the root class: the
        // regression guards for the sibling shapes must hold for the applet
        // child. "/" is an operand character (niubash#153); /dev/* belongs
        // to the child's descriptor map (rubash#120); /cygdrive/d/x folds
        // in the applet's own native layer (normalize_api_operand_w, the
        // one drive form the #568 four-way probe confirmed resolves
        // in-child); switches, relative words and leading-backslash data
        // never enter the root class. /c/Windows is NOT in this list
        // anymore: drive forms translate for the applet too since
        // rubash#592 — the toolchain's self-resolution is partial (sed/du
        // had none, WinuxCmd#1178; niugit existence-gates it), so the
        // engine funnel owns the form.
        //
        // /mnt/c and the virtual roots (/usr, /etc, /tmp, /home) joined the
        // verbatim class with niubash#346: the bundled coreutils resolve the
        // whole shell tree in-child (WinuxCmd native_path.cppm
        // shell_tree_to_native_w, which owns a /mnt arm), so they are no
        // longer translated engine-side for the applet. The coreutils pins
        // live in
        // shell_tree_arguments_are_verbatim_for_coreutils_and_translate_for_others
        // and windows_mnt_drive_argument_translates_for_non_coreutils_children.
        let root = i164_fixture_root();
        let env_vars = i164_rooted_env(&root);
        let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");

        let verbatim = [
            "/cygdrive/d/x",
            "/",
            "/dev/null",
            "/dev/stdout",
            "/nologo",
            "/CN=test",
            "relative/file",
            r"\n",
            "--flag=/usr/bin",
        ];
        for operand in verbatim {
            assert_eq!(
                child_argv(&dispatcher, &[operand], &env_vars),
                vec![operand.to_string()],
                "operand {operand:?} must stay verbatim for the applet"
            );
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn drive_form_arguments_translate_for_the_posix_aware_child() {
        // rubash#592: the Option-B verbatim premise ("the child's own layer
        // resolves /d/x") is false for the shipped toolchain — sed/du had
        // no operand resolution at all (WinuxCmd#1178) and niugit
        // existence-gates it (`git -C /d/existing` worked while
        // `worktree add /d/new` landed at D:\d\new). The engine funnel now
        // hands the applet the same Windows spelling a native child gets:
        // unconditional in execution context, argument position and target
        // existence.
        let root = i164_fixture_root();
        let env_vars = i164_rooted_env(&root);
        let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");
        let applet = root.join("usr").join("bin").join("ls.exe");

        for program in [&dispatcher, &applet] {
            // Positional operand, existing or to-be-created: same form.
            assert_eq!(
                child_argv(program, &["/d/repo/x"], &env_vars),
                vec![r"D:\repo\x".to_string()],
            );
            assert_eq!(
                child_argv(program, &["/d/repo/wt-new"], &env_vars),
                vec![r"D:\repo\wt-new".to_string()],
                "a to-be-created target must translate like an existing one"
            );
            // /c/... keeps its always-translated display-path spelling.
            assert_eq!(
                child_argv(program, &["/c/Windows"], &env_vars),
                vec![r"C:\Windows".to_string()],
            );
            // A flag-consumed value (-C-style position) is a positional
            // word to the funnel and translates by shape.
            assert_eq!(
                child_argv(program, &["-C", "/d/repo"], &env_vars),
                vec!["-C".to_string(), r"D:\repo".to_string()],
            );
            // Bare drive roots stay verbatim (the native funnel's rule).
            assert_eq!(
                child_argv(program, &["/d"], &env_vars),
                vec!["/d".to_string()]
            );
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn data_primary_operands_stay_verbatim_for_the_applet() {
        // rubash#592 rule table: the shape cannot tell a path from pattern
        // data (niubash#62), so the four tools whose grammar puts DATA in a
        // slash-shaped operand keep those words verbatim while their real
        // path operands translate.
        let root = i164_fixture_root();
        let env_vars = i164_rooted_env(&root);
        let applet = root.join("usr").join("bin").join("ls.exe");

        let named = |command: &str, args: &[&str]| {
            let (command, _) = external_command_for_named_program(
                &applet,
                Some(command),
                &args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>(),
                &env_vars,
                false,
            );
            command
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };

        // grep: the first positional is the PATTERN; with -e it moves into
        // the option value (masked there) and the positional is a file.
        assert_eq!(
            named("grep", &["-F", "/d/pat", "/d/file"]),
            vec![
                "-F".to_string(),
                "/d/pat".to_string(),
                r"D:\file".to_string()
            ],
            "grep pattern stays verbatim, file operand translates"
        );
        assert_eq!(
            named("grep", &["-e", "/d/pat", "/d/file"]),
            vec![
                "-e".to_string(),
                "/d/pat".to_string(),
                r"D:\file".to_string()
            ],
        );
        // sed: the first positional is the SCRIPT (`/n/d` is an address, not
        // a path); with -f the script comes via the option value (masked)
        // and the positional is a file.
        assert_eq!(
            named("sed", &["/n/d", "/d/file"]),
            vec!["/n/d".to_string(), r"D:\file".to_string()],
            "sed script text stays verbatim, file operand translates"
        );
        assert_eq!(
            named("sed", &["-f", "/d/script.sed", "/d/file"]),
            vec![
                "-f".to_string(),
                r"D:\script.sed".to_string(),
                r"D:\file".to_string()
            ],
        );
        // awk: first positional is the program; -f flips it to a file.
        assert_eq!(
            named("awk", &["{print}", "/d/file"]),
            vec!["{print}".to_string(), r"D:\file".to_string()],
        );
        assert_eq!(
            named("awk", &["-f", "/d/prog.awk", "/d/file"]),
            vec![
                "-f".to_string(),
                r"D:\prog.awk".to_string(),
                r"D:\file".to_string()
            ],
        );
        // find: start paths translate (WinuxCmd#1170's engine-side half),
        // pattern-primary values stay verbatim.
        assert_eq!(
            named("find", &["/d/repo", "-name", "/d/pat"]),
            vec![
                r"D:\repo".to_string(),
                "-name".to_string(),
                "/d/pat".to_string()
            ],
        );
        // basename/dirname are filesystem-blind string transforms (GNU
        // dirname.c/basename.c never stat their operand): their operands —
        // name and SUFFIX alike — are display text and stay verbatim so
        // `dirname /a/b/c.txt` keeps printing `/a/b` (issue71).
        assert_eq!(
            named("dirname", &["/a/b/c.txt"]),
            vec!["/a/b/c.txt".to_string()],
            "dirname operand is display text, not an FS operand"
        );
        assert_eq!(
            named("basename", &["/a/b/c.txt", ".txt"]),
            vec!["/a/b/c.txt".to_string(), ".txt".to_string()],
        );
        // Without a command name (external_command_for_program route) the
        // grammar keys on the program's own file stem (rubash#2063); `ls`
        // is not a grammar tool, so nothing is masked, shapes translate.
        assert_eq!(
            child_argv(&applet, &["/d/repo/x"], &env_vars),
            vec![r"D:\repo\x".to_string()],
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn data_primary_positions_hold_for_native_children() {
        // rubash#2063 (dsh-bash-native patch 0001, SpookyWaste): a
        // third-party suite is never `posix_aware`, so its operands
        // still take the native funnel; the pattern/script/program
        // positions are grammar properties of the tool and must stay
        // verbatim for this child class too.
        let root = i164_fixture_root();
        let env_vars = i164_rooted_env(&root);

        // The production spawn routes hand the typed command word to
        // the funnel and the table keys on it; this name-less helper
        // hands in no word, so the executable's own file stem
        // identifies the grammar instead.
        let argv_for = |program: &Path, args: &[&str]| {
            let owned = args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
            let (command, _) = external_command_for_program(program, &owned, &env_vars);
            command
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };

        let grep = PathBuf::from(r"C:\tools\grep.exe");
        let argv = argv_for(&grep, &["-F", "/tmp/pat", "/tmp/file.txt"]);
        assert_eq!(argv[0], "-F");
        assert_eq!(argv[1], "/tmp/pat", "the grep pattern stays verbatim");
        assert_ne!(
            argv[2], "/tmp/file.txt",
            "the file operand still translates"
        );

        let sed = PathBuf::from(r"C:\tools\sed.exe");
        let argv = argv_for(&sed, &["-n", "/tmp/x/p", "/tmp/file.txt"]);
        assert_eq!(argv[1], "/tmp/x/p", "the sed script stays verbatim");

        let awk = PathBuf::from(r"C:\tools\awk.exe");
        let argv = argv_for(&awk, &["/tmp/x/{print}", "/tmp/file.txt"]);
        assert_eq!(argv[0], "/tmp/x/{print}", "the awk program stays verbatim");

        // `-e` carries data; `-f` carries a path, so only the former
        // stays verbatim.
        let argv = argv_for(&grep, &["-e", "/tmp/pat", "/tmp/file.txt"]);
        assert_eq!(
            argv[1], "/tmp/pat",
            "a -e pattern is data and stays verbatim"
        );
        assert_ne!(
            argv[2], "/tmp/file.txt",
            "the file operand still translates"
        );
        let argv = argv_for(&grep, &["-f", "/tmp/pats.txt", "/tmp/file.txt"]);
        assert_ne!(
            argv[1], "/tmp/pats.txt",
            "a pattern file is a path and translates"
        );

        // Drive-shaped data skips the second (native) funnel verbatim
        // too, while a drive-shaped file operand still translates.
        let argv = argv_for(&grep, &["-F", "/c/pat", "/c/file.txt"]);
        assert_eq!(argv[1], "/c/pat", "the drive-shaped pattern stays verbatim");
        assert_eq!(argv[2], r"C:\file.txt", "the file operand still translates");

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn legacy_dialect_reverts_drive_form_translation_for_the_applet() {
        // __RUBASH_ARGV_DIALECT=legacy restores the pre-#592 behavior for
        // the whole widening: the applet class rejoins the native funnel's
        // existence-gated half-translation (an existing drive target still
        // translates, a missing one stays verbatim).
        let root = i164_fixture_root();
        let existing = root.join("etc").join("i164.conf");
        let existing_native = existing.to_string_lossy().into_owned();
        // The drive designator is the path's first CHAR (ASCII on any
        // Windows temp path); rebuild the POSIX spelling from the tail.
        let drive_letter = existing_native.chars().next().unwrap().to_ascii_lowercase();
        let drive_form = format!("/{drive_letter}{}", &existing_native[2..]).replace('\\', "/");
        let mut legacy = i164_rooted_env(&root);
        legacy.insert("__RUBASH_ARGV_DIALECT".to_string(), "legacy".to_string());
        let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");

        // Existing target under legacy: the native funnel translates.
        assert_eq!(
            child_argv(&dispatcher, &[drive_form.as_str()], &legacy),
            vec![existing_native],
        );
        // Missing target under legacy: verbatim (the pre-#592 gate).
        assert_eq!(
            child_argv(&dispatcher, &["/d/repo/missing-592"], &legacy),
            vec!["/d/repo/missing-592".to_string()],
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn windows_mnt_drive_argument_translates_for_non_coreutils_children() {
        // WSL drive forms are resolved engine-side for every NON-coreutils
        // child: before the /mnt pin, `cd /mnt/c` worked (the builtin
        // resolves through shell_path_to_windows, which owns a /mnt branch)
        // while `ls /mnt/c` and every other external command failed — the
        // form only reached a child verbatim. niubash#346 moved the coreutils
        // class to the child side: WinuxCmd's native_path shell-tree layer
        // now owns a /mnt arm, so the bundled applets receive /mnt/X verbatim
        // (see the assertions below).
        let root = i164_fixture_root();
        let env_vars = i164_rooted_env(&root);
        let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");

        // Shape class: only /mnt/X and /mnt/X/... are drive forms.
        for drive_form in [
            "/mnt/c",
            "/mnt/c/Users",
            "/mnt/D",
            "/mnt/d/repo/x",
            "/mnt/z",
        ] {
            assert!(
                windows_mnt_drive_argument(drive_form),
                "{drive_form:?} is a /mnt drive form"
            );
        }
        for ordinary in [
            "/mnt",
            "/mnt/",
            "/mnt/cfoo",
            "/mnt/123",
            "/mntx/c",
            "/usr/bin",
        ] {
            assert!(
                !windows_mnt_drive_argument(ordinary),
                "{ordinary:?} is not a /mnt drive form"
            );
        }
        // Only ONE letter is a drive designator: /mnt/CD is not a drive form,
        // and neither is a bare /mnt/<letter> with a second letter behind it.
        assert!(!windows_mnt_drive_argument("/mnt/CD"));
        // An uppercase letter is a valid drive designator (the resolver
        // upper-cases it; the shape test is case-insensitive by construction).
        assert!(windows_mnt_drive_argument("/mnt/D"));

        // Coreutils class (niubash#346): the applet resolves /mnt/X in its own
        // shell-tree layer, so it receives the spelling verbatim.
        for drive_form in ["/mnt/c", "/mnt/d/repo/x"] {
            assert_eq!(
                child_argv(&dispatcher, &[drive_form], &env_vars),
                vec![drive_form.to_string()],
                "{drive_form:?} must stay verbatim for the applet"
            );
        }
        // Non-shell classes still get the engine translation.
        let native = PathBuf::from("git.exe");
        assert_eq!(
            child_argv(&native, &["/mnt/c"], &env_vars),
            vec![r"C:\".to_string()]
        );
        assert_eq!(
            child_argv(&native, &["/mnt/d/repo/x"], &env_vars),
            vec![r"D:\repo\x".to_string()]
        );

        // The bare MSYS shapes: /cygdrive/d/x folds in the applet's own
        // native layer (normalize_api_operand_w, #568 probe) and stays
        // verbatim; /d/x joined the engine translation with rubash#592 —
        // the applet receives the same Windows spelling a native child
        // gets, target existence regardless.
        let argv = child_argv(&dispatcher, &["/d/repo/x"], &env_vars);
        assert_eq!(argv, vec![r"D:\repo\x".to_string()]);
        let argv = child_argv(&dispatcher, &["/cygdrive/d/x"], &env_vars);
        assert_eq!(argv, vec!["/cygdrive/d/x".to_string()]);

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn windows_virtual_system_root_arguments_shell_wrapped_children_verbatim() {
        // A child SHELL (ENOEXEC re-entry, execute_cmd.c:6252) resolves
        // /usr/... through its own identical root map and must see the
        // words verbatim — GNU hands the child shell argv raw. argv[0] is
        // the child shell's script word ($0), not an operand.
        let root = i164_fixture_root();
        let env_vars = i164_rooted_env(&root);
        let script = root.join("i164script.sh");
        fs::write(&script, b"#!/bin/sh\n").unwrap();

        let argv = child_argv(&script, &["/usr/bin", "/etc/i164.conf"], &env_vars);
        assert_eq!(argv.len(), 3, "shell-wrapped child: $0 + two operands");
        assert_eq!(argv[0], script.to_string_lossy().replace('\\', "/"));
        assert_eq!(argv[1], "/usr/bin");
        assert_eq!(argv[2], "/etc/i164.conf");

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn windows_virtual_system_root_arguments_legacy_dialect_reverts() {
        // __RUBASH_ARGV_DIALECT=legacy is the field rollback hatch for the
        // argv dialect: it must also revert the #164 translation, landing
        // on the pre-fix behavior (existence-gated translation through the
        // native funnel: an EXISTING root target still translates, a
        // missing one stays verbatim).
        let root = i164_fixture_root();
        let mut env_vars = i164_rooted_env(&root);
        env_vars.insert("__RUBASH_ARGV_DIALECT".to_string(), "legacy".to_string());
        let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");

        // Missing root target under legacy: verbatim (pre-Option-B gate).
        assert_eq!(
            child_argv(&dispatcher, &["/usr/definitely/missing"], &env_vars),
            vec!["/usr/definitely/missing".to_string()]
        );
        // Existing root target under legacy: still translated.
        assert_eq!(
            child_argv(&dispatcher, &["/usr/bin"], &env_vars),
            vec![root.join("usr").join("bin").to_string_lossy().into_owned()]
        );

        let _ = fs::remove_dir_all(&root);
    }

    // ---- unixwin/niubash#177: operand spelling resolution ----------------

    /// Fixture install tree for the operand-resolution family:
    /// <root>/usr/bin/{winuxcmd.exe marker,seq.exe} (NO plain `seq`),
    /// <root>/usr/bin/{dirboth/ directory + dirboth.exe file} (collision),
    /// <root>/etc/i177.conf (existing as-spelled text operand).
    #[cfg(windows)]
    fn i177_fixture_root() -> PathBuf {
        let root = std::env::temp_dir().join("rubash-i177-root");
        let _ = fs::remove_dir_all(&root);
        let usr_bin = root.join("usr").join("bin");
        fs::create_dir_all(usr_bin.join("dirboth")).unwrap();
        fs::create_dir_all(root.join("etc")).unwrap();
        fs::write(usr_bin.join("winuxcmd.exe"), b"MZ").unwrap();
        fs::hard_link(usr_bin.join("winuxcmd.exe"), usr_bin.join("seq.exe")).unwrap();
        fs::write(usr_bin.join("dirboth.exe"), b"MZ").unwrap();
        fs::write(root.join("etc").join("i177.conf"), b"one\n").unwrap();
        root
    }

    #[cfg(windows)]
    #[test]
    fn windows_operand_file_path_prefers_existing_spelling_then_exe() {
        // The MSYS open/exec order, pinned directly: (1) an existing
        // as-spelled path (file OR directory) is handed out verbatim — a
        // directory `dirboth` is never swapped for a coincidental
        // `dirboth.exe`; (2) a name absent as-spelled resolves to the
        // existing `seq.exe` spelling (niubash#177: `head -1 /usr/bin/seq`
        // must open what `test -f /usr/bin/seq` says exists); (3) a name
        // missing under BOTH spellings keeps the as-spelled form — never a
        // blind append (the child reports the original operand, as before).
        let root = i177_fixture_root();
        let env_vars = i164_rooted_env(&root);

        let seq = root.join("usr").join("bin").join("seq");
        assert_eq!(
            windows_operand_file_path(seq.clone(), &env_vars),
            root.join("usr").join("bin").join("seq.exe"),
            "missing as-spelled + seq.exe on disk resolves to the exe"
        );

        let conf = root.join("etc").join("i177.conf");
        assert_eq!(
            windows_operand_file_path(conf.clone(), &env_vars),
            conf,
            "existing as-spelled file is handed out verbatim"
        );

        let dir = root.join("usr").join("bin").join("dirboth");
        assert_eq!(
            windows_operand_file_path(dir.clone(), &env_vars),
            dir,
            "existing directory wins over the .exe sibling"
        );

        let missing = root.join("usr").join("bin").join("nope");
        assert_eq!(
            windows_operand_file_path(missing.clone(), &env_vars),
            missing,
            "neither spelling exists: as-spelled stands, no blind append"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn shell_tree_file_operands_verbatim_for_coreutils_resolve_for_others() {
        // niubash#346: the argv funnel used to hand every non-shell child the
        // RESOLVED spelling for a file operand that exists only as
        // `<name>.exe` (`head -1 /usr/bin/seq` used to fail with "cannot open
        // ...\usr\bin\seq", niubash#177). The coreutils class now resolves
        // that spelling in-child (WinuxCmd native_path.cppm
        // shell_tree_to_native_w applies the same open order), so the engine
        // hands them the shell-tree spelling VERBATIM; every other child class
        // still gets the resolved native spelling.
        let root = i177_fixture_root();
        let env_vars = i164_rooted_env(&root);
        let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");
        let applet = root.join("usr").join("bin").join("seq.exe");
        let native = PathBuf::from("git.exe");

        let seq_exe = root.join("usr").join("bin").join("seq.exe");
        let usr_bin = root.join("usr").join("bin");
        let conf = root.join("etc").join("i177.conf");
        let missing = root.join("usr").join("bin").join("nope");

        // Coreutils class: verbatim shell-tree spellings (winuxcmd resolves
        // the `.exe` leaf itself, and `ls -d` keeps the operand spelling).
        for program in [&dispatcher, &applet] {
            for operand in [
                "/usr/bin/seq",
                "/usr/bin",
                "/etc/i177.conf",
                "/usr/bin/nope",
            ] {
                assert_eq!(
                    child_argv(program, &[operand], &env_vars),
                    vec![operand.to_string()],
                    "{program:?}: coreutils operand {operand:?} stays verbatim"
                );
            }
        }

        // Non-shell class: the resolved native spelling.
        assert_eq!(
            child_argv(&native, &["/usr/bin/seq"], &env_vars),
            vec![seq_exe.to_string_lossy().into_owned()],
            "native child must receive the resolved .exe spelling"
        );
        assert_eq!(
            child_argv(&native, &["/usr/bin"], &env_vars),
            vec![usr_bin.to_string_lossy().into_owned()],
            "native child: directory operand keeps the plain form"
        );
        assert_eq!(
            child_argv(&native, &["/etc/i177.conf"], &env_vars),
            vec![conf.to_string_lossy().into_owned()],
            "native child: existing file operand keeps the plain form"
        );
        assert_eq!(
            child_argv(&native, &["/usr/bin/nope"], &env_vars),
            vec![missing.to_string_lossy().into_owned()],
            "native child: missing under both spellings keeps the original"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn virtual_system_root_operand_resolution_keeps_option_b_and_legacy_verbatim() {
        // The resolution rides ONLY on the root-map translation (#164):
        // drive forms, /dev/*, "/" and switches never enter the class, and
        // the legacy dialect hatch reverts the whole translation unchanged.
        let root = i177_fixture_root();
        let mut legacy = i164_rooted_env(&root);
        legacy.insert("__RUBASH_ARGV_DIALECT".to_string(), "legacy".to_string());
        let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");

        // /mnt/c is not listed here; its coreutils-verbatim contract is pinned
        // by
        // shell_tree_arguments_are_verbatim_for_coreutils_and_translate_for_others
        // and windows_mnt_drive_argument_translates_for_non_coreutils_children.
        // /c/Windows moved out with rubash#592 (drive forms translate for the
        // applet class too); /cygdrive/d/x stays — it folds in-child.
        for verbatim in [
            "/cygdrive/d/x",
            "/",
            "/dev/null",
            "/nologo",
            "relative/file",
        ] {
            assert_eq!(
                child_argv(&dispatcher, &[verbatim], &i164_rooted_env(&root)),
                vec![verbatim.to_string()],
                "{verbatim:?} must stay verbatim for the applet"
            );
        }

        // Legacy dialect: the #164 translation never applies, so neither
        // does the operand resolution (pre-fix behavior byte-for-byte).
        assert_eq!(
            child_argv(&dispatcher, &["/usr/bin/seq"], &legacy),
            vec!["/usr/bin/seq".to_string()]
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn windows_virtual_system_root_argument_shape_class() {
        // The admission predicate owns the class boundary: install-tree
        // components under a configured root, the temp namespaces, and
        // /home. Drive forms, /dev, switches, relative words and the empty
        // string are not in the class.
        let root = i164_fixture_root();
        let env_vars = i164_rooted_env(&root);

        for shape in [
            "/usr",
            "/usr/bin",
            "/bin",
            "/etc",
            "/etc/passwd",
            "/lib",
            "/lib64",
            "/opt",
            "/sbin",
            "/var/log",
            "/var/tmp",
            "/tmp",
            "/tmp/x",
            "/home",
            "/home/u",
        ] {
            assert!(
                windows_virtual_system_root_argument(shape, &env_vars),
                "{shape:?} is a virtual system root"
            );
        }
        for shape in [
            "/c/Windows",
            "/d",
            "/mnt/c",
            "/cygdrive/d/x",
            "/dev/null",
            "/",
            "/nologo",
            "/CN=test",
            "usr/bin",
            "",
        ] {
            assert!(
                !windows_virtual_system_root_argument(shape, &env_vars),
                "{shape:?} is not a virtual system root"
            );
        }

        // Without a configured shell root the install-tree components have
        // no root-map entry (the tools-dir fallback belongs to command
        // lookup, not argv), while the temp namespaces still do.
        let unrooted = HashMap::new();
        assert!(!windows_virtual_system_root_argument("/usr/bin", &unrooted));
        assert!(!windows_virtual_system_root_argument("/etc", &unrooted));
        assert!(windows_virtual_system_root_argument("/tmp", &unrooted));
        assert!(windows_virtual_system_root_argument(
            "/var/tmp/x",
            &unrooted
        ));

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn windows_shell_namespace_argument_shape_class() {
        // niubash#346: the predicate that hands the bundled coreutils the
        // spelling verbatim is the shell-tree class — virtual system roots,
        // the temp namespaces, /home, the /mnt/X WSL drive form, the bare "/"
        // and /dev/* — and nothing else. Drive forms (/d/x, /cygdrive/d/x)
        // stay outside: they keep rubash#592's engine translation.
        let root = i164_fixture_root();
        let env_vars = i164_rooted_env(&root);

        for shape in [
            "/usr",
            "/usr/bin",
            "/etc/passwd",
            "/tmp",
            "/tmp/x",
            "/var/tmp",
            "/home",
            "/home/u",
            "/mnt/c",
            "/mnt/d/repo/x",
            "/",
            "/dev",
            "/dev/null",
        ] {
            assert!(
                windows_shell_namespace_argument(shape, &env_vars),
                "{shape:?} is a shell-tree spelling"
            );
        }
        for shape in [
            "/c/Windows",
            "/d",
            "/cygdrive/d/x",
            "/nologo",
            "/CN=test",
            "relative/file",
            r"\n",
            "",
        ] {
            assert!(
                !windows_shell_namespace_argument(shape, &env_vars),
                "{shape:?} is not a shell-tree spelling"
            );
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn windows_merged_listing_scan_preserves_path_and_extension_order() {
        // rubash#159 merged scan must match the per-candidate stat walk it
        // replaced (GNU findcmd.c:623 find_user_command_in_path: first
        // match wins in PATH order; executable_candidate order within a
        // directory: PATHEXT extensions before the bare extensionless
        // file). Case policy since rubash#799: the command stem matches
        // byte-for-byte (GNU's findcmd walk is a literal join+stat — WSL
        // 5.3 oracle), only the appended extension folds ASCII case.
        let dir_a = std::env::temp_dir().join("rubash-merged-scan-a");
        let dir_b = std::env::temp_dir().join("rubash-merged-scan-b");
        let _ = fs::remove_dir_all(&dir_a);
        let _ = fs::remove_dir_all(&dir_b);
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();
        fs::write(dir_a.join("toolA.exe"), b"").unwrap();
        fs::write(dir_b.join("toolA.exe"), b"").unwrap(); // later PATH dir loses
        fs::write(dir_b.join("TOOLB.exe"), b"").unwrap(); // stem-exact hit only
        let wrapper = dir_b.join("code.cmd");
        let script = dir_b.join("code");
        fs::write(&wrapper, b"").unwrap();
        fs::write(&script, b"").unwrap(); // extension probe wins over bare file

        let mut env_vars = HashMap::new();
        env_vars.insert(
            "PATH".to_string(),
            format!(
                "{};{};C:/definitely/missing-dir",
                dir_a.display(),
                dir_b.display()
            ),
        );
        env_vars.insert("PATHEXT".to_string(), ".COM;.EXE;.BAT;.CMD".to_string());

        assert_eq!(
            find_user_command("toolA", &env_vars),
            Some(dir_a.join("toolA.exe"))
        );
        // rubash#799 as relaxed by #1283: lowercase `toolb` reaches
        // on-disk `TOOLB.exe` through the ASCII stem fold and reports the
        // ON-DISK spelling, and so does `TOOLB` (byte-equal and folded
        // spellings converge on the same file on a case-folding volume).
        assert_eq!(
            find_user_command("toolb", &env_vars),
            Some(dir_b.join("TOOLB.exe"))
        );
        assert_eq!(
            find_user_command("TOOLB", &env_vars),
            Some(dir_b.join("TOOLB.exe"))
        );
        assert_eq!(find_user_command("code", &env_vars), Some(wrapper));
        // A miss in every listed directory stays a miss.
        assert_eq!(find_user_command("no_such_tool_xyz", &env_vars), None);

        let _ = fs::remove_dir_all(dir_a);
        let _ = fs::remove_dir_all(dir_b);
    }

    #[cfg(windows)]
    #[test]
    fn windows_listing_cache_finds_files_that_appear_but_not_ghosts() {
        // rubash#392: before a miss is concluded every candidate name is
        // stat'ed directly (GNU find_in_path_element -> file_status
        // semantics — no timestamp oracle, which on Windows cannot prove
        // an entry set did not move), so a file created inside an
        // already-listed PATH directory (the `wpm` unlink+create window,
        // WinuxCmd#1188/#1206) is found on the next lookup instead of
        // staying "command not found" for the life of the process. A name
        // with no file behind it stays a miss, and `hash -r`
        // (phash_flush, builtins/hash.def:150) still drops everything.
        let dir = std::env::temp_dir().join("rubash-listing-negative-boundary");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let mut env_vars = HashMap::new();
        env_vars.insert("PATH".to_string(), dir.to_string_lossy().to_string());

        assert_eq!(find_user_command("late_tool", &env_vars), None);
        assert_eq!(find_user_command("late_tool2", &env_vars), None);

        fs::write(dir.join("late_tool.exe"), b"").unwrap();
        fs::write(dir.join("late_tool2.exe"), b"").unwrap();

        // The files appeared: both names resolve now, including the
        // never-seen-before `late_tool2` -- the listing staleness is gone.
        assert_eq!(
            find_user_command("late_tool", &env_vars),
            Some(dir.join("late_tool.exe"))
        );
        assert_eq!(
            find_user_command("late_tool2", &env_vars),
            Some(dir.join("late_tool2.exe"))
        );
        // ...while a name with no file behind it is still a miss, and
        // stays findable the moment its file appears.
        assert_eq!(find_user_command("late_tool3", &env_vars), None);
        fs::write(dir.join("late_tool3.exe"), b"").unwrap();
        assert_eq!(
            find_user_command("late_tool3", &env_vars),
            Some(dir.join("late_tool3.exe"))
        );

        // A probe hit is a staleness signal, never a match: the
        // filesystem folds case, so `ghost_tool` stats true against
        // on-disk `GHOST_TOOL.exe`; the rescan refreshes the listing and
        // the stem fold then resolves it (rubash#799 as relaxed by
        // #1283), reporting the on-disk spelling.
        fs::write(dir.join("GHOST_TOOL.exe"), b"").unwrap();
        assert_eq!(
            find_user_command("ghost_tool", &env_vars),
            Some(dir.join("GHOST_TOOL.exe"))
        );
        assert_eq!(
            find_user_command("GHOST_TOOL", &env_vars),
            Some(dir.join("GHOST_TOOL.exe"))
        );

        // `hash -r` drops everything; the fresh listing sees the files.
        clear_command_lookup_cache(&HashMap::new());
        assert_eq!(
            find_user_command("late_tool", &env_vars),
            Some(dir.join("late_tool.exe"))
        );

        // A PATH change still resets the scan scaffold (fingerprint
        // mismatch), and the newly created file is visible either way.
        clear_command_lookup_cache(&HashMap::new());
        assert_eq!(find_user_command("late_tool4", &env_vars), None);
        fs::write(dir.join("late_tool4.exe"), b"").unwrap();
        assert_eq!(
            find_user_command("late_tool4", &env_vars),
            Some(dir.join("late_tool4.exe"))
        );
        env_vars.insert(
            "PATH".to_string(),
            format!("{};{}", std::env::temp_dir().display(), dir.display()),
        );
        assert_eq!(
            find_user_command("late_tool4", &env_vars),
            Some(dir.join("late_tool4.exe"))
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(windows)]
    #[test]
    fn windows_nohash_mode_memoizes_misses_with_probe_gate() {
        // GNU findcmd.c:348-427 search_for_command with hashing disabled
        // (`set +h`): no phash_search / phash_insert, every lookup
        // re-walks PATH. rubash#159 memoized that walk per fingerprint;
        // rubash#392 keeps the walk cache and rubash#1723 memoizes misses
        // again but gates every memoized-miss serve on the candidate probe
        // grid, so GNU's re-scan semantics hold for a command that appears
        // mid-session -- in a later directory or in the same one.
        let dir0 = std::env::temp_dir().join("rubash-nohash-memo-0");
        let dir1 = std::env::temp_dir().join("rubash-nohash-memo-1");
        let _ = fs::remove_dir_all(&dir0);
        let _ = fs::remove_dir_all(&dir1);
        fs::create_dir_all(&dir0).unwrap();
        fs::create_dir_all(&dir1).unwrap();
        let later = dir1.join("memo_tool.exe");
        fs::write(&later, b"").unwrap();

        let mut env_vars = HashMap::new();
        env_vars.insert(
            "PATH".to_string(),
            format!("{};{}", dir0.display(), dir1.display()),
        );
        env_vars.insert("__RUBASH_SETOPT_hashall".to_string(), "0".to_string());

        // Positive: NOT memoized in the results map. Deletion is observed
        // on the next lookup because every listing hit is confirmed with
        // a live is_file() -- with hashing on, the stale cached path
        // would be returned instead (GNU phash without checkhash).
        assert_eq!(
            find_user_command("memo_tool", &env_vars),
            Some(later.clone())
        );
        fs::remove_file(&later).unwrap();
        assert_eq!(find_user_command("memo_tool", &env_vars), None);

        // Positives track a PATH reorder (fingerprint change resets the
        // scan scaffold): the now-first directory wins.
        fs::write(dir1.join("memo_hit.exe"), b"").unwrap();
        fs::write(dir0.join("memo_hit.exe"), b"").unwrap();
        env_vars.insert(
            "PATH".to_string(),
            format!("{};{}", dir1.display(), dir0.display()),
        );
        assert_eq!(
            find_user_command("memo_hit", &env_vars),
            Some(dir1.join("memo_hit.exe"))
        );
        env_vars.insert(
            "PATH".to_string(),
            format!("{};{}", dir0.display(), dir1.display()),
        );
        assert_eq!(
            find_user_command("memo_hit", &env_vars),
            Some(dir0.join("memo_hit.exe"))
        );

        // Miss: NOT memoized (rubash#392). GNU finds the file on the next
        // lookup and so must we -- with or without a fingerprint change.
        assert_eq!(find_user_command("memo_missing", &env_vars), None);
        fs::write(dir1.join("memo_missing.exe"), b"").unwrap();
        assert_eq!(
            find_user_command("memo_missing", &env_vars),
            Some(dir1.join("memo_missing.exe"))
        );
        env_vars.insert(
            "PATH".to_string(),
            format!("{};{}", dir1.display(), dir0.display()),
        );
        assert_eq!(
            find_user_command("memo_missing", &env_vars),
            Some(dir1.join("memo_missing.exe"))
        );

        let _ = fs::remove_dir_all(dir0);
        let _ = fs::remove_dir_all(dir1);
    }

    #[cfg(windows)]
    #[test]
    fn windows_memoized_miss_self_heals_via_probe_grid() {
        // rubash#1723: GNU never remembers a failed search — a memoized
        // miss (the `set +h` / tempenv-PATH bypass) is served only after
        // the rubash#392 probe grid re-stats every candidate spelling
        // under every PATH dir, so a command that appears inside an
        // already-listed directory (the `wpm` unlink+create window) is
        // found on the next lookup WITHOUT `hash -r` or a PATH change —
        // findcmd.c:348-380 re-stats hashed entries and findcmd.c:623-697
        // re-walks $PATH for every unhashed lookup.
        let dir = std::env::temp_dir().join("rubash-memoized-miss-gate");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let mut env_vars = HashMap::new();
        env_vars.insert("PATH".to_string(), dir.to_string_lossy().to_string());
        env_vars.insert("__RUBASH_SETOPT_hashall".to_string(), "0".to_string());

        clear_command_lookup_cache(&HashMap::new());
        assert_eq!(find_user_command("gate_tool", &env_vars), None);
        // The miss is memoized (rubash#159)...
        assert_eq!(
            {
                let mut stores = command_lookup_stores();
                session_lookup_slice(&mut stores, "")
                    .results
                    .get("gate_tool")
                    .cloned()
            },
            Some(None)
        );
        // ...and a still-absent repeat stays absent WITHOUT growing the
        // listings: the bounded probe grid (stat walk) ran, not the full
        // directory re-scan (rubash#159 miss-cost contract).
        let listings_before = {
            let mut stores = command_lookup_stores();
            session_lookup_slice(&mut stores, "").listings.len()
        };
        assert_eq!(find_user_command("gate_tool", &env_vars), None);
        assert_eq!(find_user_command("gate_tool", &env_vars), None);
        assert_eq!(
            {
                let mut stores = command_lookup_stores();
                session_lookup_slice(&mut stores, "").listings.len()
            },
            listings_before
        );

        // The wpm window: create inside the already-listed directory; the
        // next lookup drops the stale memo and resolves the file.
        fs::write(dir.join("gate_tool.exe"), b"").unwrap();
        assert_eq!(
            find_user_command("gate_tool", &env_vars),
            Some(dir.join("gate_tool.exe"))
        );
        assert_eq!(
            {
                let mut stores = command_lookup_stores();
                session_lookup_slice(&mut stores, "")
                    .results
                    .get("gate_tool")
                    .cloned()
            },
            None
        );

        let _ = fs::remove_dir_all(dir);
        clear_command_lookup_cache(&HashMap::new());
    }

    // unixwin/niubash#659: std::fs::canonicalize on Windows returns
    // extended-length verbatim paths (\\?\C:\..., \\?\UNC\...). GNU's
    // physical path always comes from getcwd after a real chdir
    // (builtins/common.c:592 get_working_directory), which never
    // carries that prefix, so neither a session-cwd probe result nor
    // the PWD display form may keep it (1.4.4 regression via G-02).
    #[cfg(windows)]
    #[test]
    fn issue659_strip_verbatim_prefix_restores_getcwd_form() {
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\C:\Users\cmx\AppData\Local\Temp")),
            PathBuf::from(r"C:\Users\cmx\AppData\Local\Temp")
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\UNC\server\share\dir")),
            PathBuf::from(r"\\server\share\dir")
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"C:\plain\dir")),
            PathBuf::from(r"C:\plain\dir")
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\server\share")),
            PathBuf::from(r"\\server\share")
        );
    }

    #[cfg(windows)]
    #[test]
    fn issue659_canonicalize_native_reports_getcwd_form() {
        let resolved = canonicalize_native(&std::env::temp_dir()).unwrap();
        let text = resolved.to_string_lossy();
        assert!(!text.starts_with(r"\\?\"), "{text}");
    }

    #[cfg(windows)]
    #[test]
    fn issue659_pwd_display_of_verbatim_physical_path_is_posix() {
        assert_eq!(
            shell_pwd_display_path(r"\\?\C:\Users\cmx\AppData\Local\Temp"),
            "/c/Users/cmx/AppData/Local/Temp"
        );
        assert_eq!(shell_pwd_display_path("//?/C:/Users/cmx"), "/c/Users/cmx");
        assert_eq!(
            shell_pwd_display_path(r"\\?\UNC\server\share\dir"),
            "//server/share/dir"
        );
    }

    #[cfg(windows)]
    #[test]
    fn hash_consult_returns_spawnable_fs_path_for_display_spelling() {
        // rubash#3845 (introduced by #3554's verbatim-served return):
        // the hash-table consult must hand back the FILESYSTEM path of
        // the served spelling. The table stores the shell-domain
        // display form (/x/...) for `hash -t` fidelity; feeding that
        // spelling to Command::new spawn routes ENOENTs — the
        // issue1230 comsub pipeline-stage diagnostic on stderr.
        // GNU execute_cmd.c:6133 shell_execve execve()s the recorded
        // string, which on unix already IS the fs path; on Windows the
        // fs form comes from shell_path_to_windows, the same funnel
        // record_command_resolution used to build the mirror.
        let dir = std::env::temp_dir().join(format!("rubash-3845-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let tool = dir.join("rubash3845tool.exe");
        fs::write(&tool, b"MZ").unwrap();

        let mut env_vars = HashMap::new();
        env_vars.insert("PATH".to_string(), dir.to_string_lossy().into_owned());
        env_vars.insert("PWD".to_string(), dir.to_string_lossy().into_owned());
        // The recorded spelling is the shell-domain display form,
        // exactly what record_command_resolution stores for a
        // PATH-walk hit; the mirror entry is its fs-path twin.
        let display = crate::executor::execution_misc::shell_display_path(
            &tool.to_string_lossy().replace('\\', "/"),
        );
        let sep = crate::executor::markers::HASH_ENV_FIELD_SEP;
        env_vars.insert(
            "__RUBASH_HASH_TABLE".to_string(),
            format!("rubash3845tool={display}{sep}1{sep}0{sep}0"),
        );
        set_command_lookup_cache("rubash3845tool", Some(tool.clone()), &env_vars);

        let found =
            find_user_command("rubash3845tool", &env_vars).expect("hashed command resolves");
        assert!(
            found.is_file(),
            "hash consult must return the spawnable fs path, got {}",
            found.display()
        );
        assert_eq!(found.canonicalize().unwrap(), tool.canonicalize().unwrap());

        let _ = fs::remove_dir_all(&dir);
    }

    #[allow(dead_code)]
    fn windows_shell_path(path: &Path) -> String {
        let value = path.to_string_lossy().replace('\\', "/");
        let bytes = value.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'/'
        {
            format!(
                "/{}/{}",
                (bytes[0] as char).to_ascii_lowercase(),
                &value[3..]
            )
        } else {
            value
        }
    }
}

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
