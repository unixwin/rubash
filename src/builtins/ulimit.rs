//! ulimit module.
//!
//! GNU Bash source ownership:
//! - `builtins/ulimit.def:239` `limits[]` — the option table (option char,
//!   resource, block factor, description, units), one `-a` line per entry.
//! - `builtins/ulimit.def:346-356` — optstring is built as `"aSH"` plus
//!   each table letter followed by `';'` (optional argument).
//! - `builtins/bashgetopt.c` `internal_getopt` — the option scan: `NOTOPT`
//!   (a word not starting with `-`, or exactly `-`) ends the scan;
//!   `--help` in option position is `CASE_HELPOPT` (common.h:31) which
//!   prints the builtin help and returns `EX_USAGE` (2); a `';'` option
//!   takes an attached argument (`-n2048`) or the following non-option
//!   word, otherwise none.
//! - `builtins/ulimit.def:382-384` — invalid option letter:
//!   `sh_invalidopt` + `builtin_usage` + `EX_USAGE` (2).
//! - `builtins/ulimit.def:414-421` — no table option given defaults to
//!   `-f` with the first operand as its argument.
//! - `builtins/ulimit.def:437-441` — POSIX compatibility: a leftover
//!   operand becomes the argument of the last option that has none.
//! - `builtins/ulimit.def:451-517` `ulimit_internal` — `hard`/`soft`/
//!   `unlimited` operand words; the `DIGIT` gate plus
//!   `string_to_rlimtype` full-consumption check routing to
//!   `sh_invalidnum` (rc 1); the block-factor multiply with the
//!   `real_limit / block_factor != limit` overflow check routing to
//!   `sh_erange` (rc 1); get/set failures report
//!   `"<desc>: cannot get/modify limit: <strerror>"` (rc 1).
//! - `builtins/ulimit.def:754-777` `printone` — `printf("%-20s %20s")`
//!   description/unit header when printing with a description, then
//!   `unlimited` or `curlim / factor`.
//! - `builtins/ulimit.def:208-212` — POSIXBLK: `-c`/`-f` count 512-byte
//!   blocks in posix mode, 1024-byte blocks otherwise.
//! - `builtins/common.c:214-226` `sh_invalidnum` — `0`+digit reports
//!   "invalid octal number", `0x` prefix reports "invalid hex number".
//!
//! Platform contract:
//! - **unix**: real `getrlimit`/`setrlimit` (plus the `pipesize()` special
//!   for `-p` and the non-root `unlimited` softening of ulimit.def:623-626).
//!   The table is cfg-gated per target exactly like the C `#ifdef`s.
//! - **windows**: there is no OS rlimit API, so limits are an *honest
//!   emulation*: a per-shell soft/hard table persisted in the shell
//!   environment under `__RUBASH_ULIMIT_<opt>` (`"<soft>:<hard>"` decimal,
//!   `u64::MAX` meaning unlimited). Queries read the emulated table and
//!   sets update it in place, mirroring fork inheritance through the
//!   env-var copy (a subshell/comsub sees the parent's values and its own
//!   sets do not propagate back). `-n` is the one resource the emulation
//!   enforces — the fd allocator consults the cell's soft side
//!   (trap_exec open_files_limit) — so it is the only settable one: a
//!   set on any other resource is refused with the Git Bash oracle's
//!   own "cannot modify limit: Invalid argument" (rubash#4475: an
//!   accepted-but-unenforced set is exactly the bookkeeping lie that
//!   makes guard-style `ulimit -f 1 || exit` scripts pass; the issue
//!   blesses this platform carve-out — refuse what cannot be enforced).
//!   `-n` keeps the two errnos the oracle keeps: the kernel's own
//!   setrlimit pair check (a resulting soft above the resulting hard
//!   fails with EINVAL) and the non-root hard-raise check (a hard
//!   raise above the current hard fails with EPERM "Operation not
//!   permitted", ulimit.def:632), so the cell can never record — and
//!   the read-back can never report — a value above the reported
//!   hard. `-p` is refused like everywhere (the pipe buffer is a
//!   kernel constant, not a limit).
//!   The table shape mirrors the Linux glibc build of GNU bash 5.3.0 (the
//!   WSL oracle) so scripts ported from Linux see the same 17 `-a` rows.

use crate::shell::var_table::VarTable;
use std::collections::HashMap;
use std::hash::BuildHasher;
use std::io::{self, Write};

use super::diagnostic::diagnostic_prefix;
use super::help;

const EXECUTION_SUCCESS: i32 = 0;
const EXECUTION_FAILURE: i32 = 1;
const EX_USAGE: i32 = 2;

const USAGE: &str = "ulimit: usage: ulimit [-SHabcdefiklmnpqrstuvxPRT] [limit]";

/// RLIM_INFINITY (ulimit.def:193-195; Linux uses ~0).
const UNLIMITED: u64 = u64::MAX;

const LIMIT_HARD: u8 = 0x01;
const LIMIT_SOFT: u8 = 0x02;

/// Env-cell store for the emulated limit table: `__RUBASH_ULIMIT_<OPT>`
/// maps to `"<soft>:<hard>"` decimal (u64::MAX = unlimited). The Windows
/// platform layer always emulates (no OS rlimit API); on unix the cells
/// only appear inside an in-process GNU-fork region — a `( )`/`$( )`
/// layer, a pipeline element, or an in-process `${THIS_SH}`/script child
/// (Executor::ulimit_virtualized) — where a real setrlimit hard drop
/// could never be undone (setrlimit EPERM) and would leak into the
/// parent the way GNU's forked child cannot. rubash#3605.
const KEY_PREFIX: &str = "__RUBASH_ULIMIT_";

/// Cell key for one resource. The option letter is UPPERCASED: the
/// consumers of these cells (`__RUBASH_ULIMIT_N` in
/// executor/trap_exec.rs `open_files_limit`, the `_N`/`_C`/`_F` rows of
/// the spawn-inheritance whitelist in executor/compound_exec.rs) all
/// spell the letter uppercase. rubash#773: the key used to carry the
/// typed lowercase letter, so every reader missed it — the emulated
/// limit existed but never reached the fd allocator, leaving that
/// capped at its homemade 1024 ceiling.
fn key(option: char) -> String {
    format!("{KEY_PREFIX}{}", option.to_ascii_uppercase())
}

/// Parse a `"<soft>:<hard>"` cell (u64::MAX = unlimited), tolerating a
/// bare single number as both sides.
fn parse_limit_cell(cell: &str) -> (u64, u64) {
    let (soft, hard) = cell.split_once(':').unwrap_or((cell, cell));
    (
        soft.parse::<u64>().unwrap_or(UNLIMITED),
        hard.parse::<u64>().unwrap_or(UNLIMITED),
    )
}

/// Snapshot the `__RUBASH_ULIMIT_*` cell subset of an env — paired with
/// emulated_cells_restore at an in-process region's bracket
/// (pipeline_exec.rs, command_substitution.rs) where the region shares
/// the parent's VarTable: cells the region wrote die with it, cells
/// that existed at entry (an enclosing virtualized region's sets)
/// survive, so nested regions keep their own. rubash#3605.
pub(crate) fn emulated_cells_snapshot(env_vars: &VarTable) -> Vec<(String, String)> {
    env_vars
        .iter()
        .filter(|(name, _)| name.starts_with(KEY_PREFIX))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

/// Restore what emulated_cells_snapshot captured: drop every current
/// cell, then reinsert the saved ones.
pub(crate) fn emulated_cells_restore(env_vars: &mut VarTable, saved: &[(String, String)]) {
    let keys: Vec<String> = env_vars
        .iter()
        .filter(|(name, _)| name.starts_with(KEY_PREFIX))
        .map(|(name, _)| name.clone())
        .collect();
    for name in keys {
        env_vars.remove(&name);
    }
    for (name, value) in saved {
        env_vars.insert(name.clone(), value.clone());
    }
}

/// rubash#3219: the emulated-limit cells as spawn-ready
/// (option, soft, hard) triples. Inside an in-process fork region the
/// virtualized set (plat::set) records the pair in the cells and moves
/// only the SOFT side of this process — the hard side never touches
/// the shared kernel pair, so the parent's read-back is safe, but a
/// real child born inside the region would inherit the parent's hard
/// limit where GNU's forked child (and everything it spawns) carries
/// the region's pair. Spawn sites close that last face by applying
/// these pairs to the child between fork and exec
/// (arm_emulated_limits / apply_emulated_limits_in_child).
#[cfg(unix)]
pub(crate) fn emulated_limit_pairs(env_vars: &VarTable) -> Vec<(char, u64, u64)> {
    LIMITS
        .iter()
        // 'p' (pipe size) is a fixed fiction with no backing rlimit —
        // the same exclusion snapshot_process_rlimits makes.
        .filter(|spec| spec.option != 'p')
        .filter_map(|spec| {
            env_vars.get(&key(spec.option)).map(|cell| {
                let (soft, hard) = parse_limit_cell(cell);
                (spec.option, soft, hard)
            })
        })
        .collect()
}

/// The same pairs, extracted from a composed spawn environment (the
/// raw-fork and whitelisted spawn routes carry the child's env as
/// pairs, not as a VarTable).
#[cfg(unix)]
pub(crate) fn emulated_limit_pairs_from_env(env: &[(String, String)]) -> Vec<(char, u64, u64)> {
    LIMITS
        .iter()
        .filter(|spec| spec.option != 'p')
        .filter_map(|spec| {
            let cell_key = key(spec.option);
            env.iter()
                .find(|(name, _)| *name == cell_key)
                .map(|(_, cell)| {
                    let (soft, hard) = parse_limit_cell(cell);
                    (spec.option, soft, hard)
                })
        })
        .collect()
}

/// rubash#3219: arm a `Command` to apply the emulated-limit pairs
/// between fork and exec (see emulated_limit_pairs). No cells — the
/// common case outside any region, and every top-level spawn — arms
/// nothing, so ordinary spawns pay no extra pre_exec. Idempotent:
/// sites whose Command already passed an arming funnel may arm again;
/// the pairs applied are the same values.
#[cfg(unix)]
pub(crate) fn arm_emulated_limits(command: &mut std::process::Command, env_vars: &VarTable) {
    let pairs = emulated_limit_pairs(env_vars);
    if pairs.is_empty() {
        return;
    }
    unsafe {
        use std::os::unix::process::CommandExt;
        command.pre_exec(move || {
            apply_emulated_limits_in_child(&pairs);
            Ok(())
        });
    }
}

#[cfg(not(unix))]
pub(crate) fn arm_emulated_limits(_command: &mut std::process::Command, _env_vars: &VarTable) {}

/// rubash#3219: the post-fork half of the spawn application — put
/// each recorded pair into THIS (child) process. Runs between fork
/// and exec: libc calls only, no allocation. Best effort per
/// resource and never a raise (see plat::apply_emulated_limits_in_child).
#[cfg(unix)]
pub(crate) fn apply_emulated_limits_in_child(pairs: &[(char, u64, u64)]) {
    plat::apply_emulated_limits_in_child(pairs);
}

// ---- limits[] (ulimit.def:239-298) ----------------------------------------

/// Block scaling (ulimit.def:208-212): POSIXBLK is 512 in posix mode and
/// 1024 otherwise; every other entry carries an explicit factor.
#[derive(Clone, Copy)]
enum Block {
    Posix,
    Units(u64),
}

struct LimitSpec {
    option: char,
    block: Block,
    description: &'static str,
    units: Option<&'static str>,
}

const fn spec(
    option: char,
    block: Block,
    description: &'static str,
    units: Option<&'static str>,
) -> LimitSpec {
    LimitSpec {
        option,
        block,
        description,
        units,
    }
}

/// Linux table: what the vendored C compiles to with glibc's
/// sys/resource.h (RLIMIT_NPTS/PTHREAD/SBSIZE/KQUEUES/SWAP undefined).
/// Verified row-for-row against the WSL GNU Bash 5.3.0 `ulimit -a` oracle.
#[cfg(target_os = "linux")]
const LIMITS: &[LimitSpec] = &[
    spec(
        'R',
        Block::Units(1),
        "real-time non-blocking time",
        Some("microseconds"),
    ),
    spec('c', Block::Posix, "core file size", Some("blocks")),
    spec('d', Block::Units(1024), "data seg size", Some("kbytes")),
    spec('e', Block::Units(1), "scheduling priority", None),
    spec('f', Block::Posix, "file size", Some("blocks")),
    spec('i', Block::Units(1), "pending signals", None),
    spec('l', Block::Units(1024), "max locked memory", Some("kbytes")),
    spec('m', Block::Units(1024), "max memory size", Some("kbytes")),
    spec('n', Block::Units(1), "open files", None),
    spec('p', Block::Units(512), "pipe size", Some("512 bytes")),
    spec('q', Block::Units(1), "POSIX message queues", Some("bytes")),
    spec('r', Block::Units(1), "real-time priority", None),
    spec('s', Block::Units(1024), "stack size", Some("kbytes")),
    spec('t', Block::Units(1), "cpu time", Some("seconds")),
    spec('u', Block::Units(1), "max user processes", None),
    spec('v', Block::Units(1024), "virtual memory", Some("kbytes")),
    spec('x', Block::Units(1), "file locks", None),
];

/// macOS table: Darwin's sys/resource.h carries RLIMIT_MEMLOCK/-l,
/// RLIMIT_RSS/-m and RLIMIT_AS (the RLIMIT_VIRTMEM of ulimit.def:287-289
/// under HAVE_RESOURCE)/-v on top of the POSIX core set, so `ulimit -a`
/// prints all eleven rows — verified against the GNU Bash 5.3.20
/// `ulimit -a` oracle on macOS arm64.
#[cfg(target_os = "macos")]
const LIMITS: &[LimitSpec] = &[
    spec('c', Block::Posix, "core file size", Some("blocks")),
    spec('d', Block::Units(1024), "data seg size", Some("kbytes")),
    spec('f', Block::Posix, "file size", Some("blocks")),
    spec('l', Block::Units(1024), "max locked memory", Some("kbytes")),
    spec('m', Block::Units(1024), "max memory size", Some("kbytes")),
    spec('n', Block::Units(1), "open files", None),
    spec('p', Block::Units(512), "pipe size", Some("512 bytes")),
    spec('s', Block::Units(1024), "stack size", Some("kbytes")),
    spec('t', Block::Units(1), "cpu time", Some("seconds")),
    spec('u', Block::Units(1), "max user processes", None),
    spec('v', Block::Units(1024), "virtual memory", Some("kbytes")),
];

/// Conservative table for other non-Linux unix targets: the resources
/// POSIX-ish libc implementations agree on. Exotic letters are invalid
/// options there, exactly like a C build without the corresponding
/// RLIMIT_* defines.
#[cfg(all(unix, not(target_os = "linux"), not(target_os = "macos")))]
const LIMITS: &[LimitSpec] = &[
    spec('c', Block::Posix, "core file size", Some("blocks")),
    spec('d', Block::Units(1024), "data seg size", Some("kbytes")),
    spec('f', Block::Posix, "file size", Some("blocks")),
    spec('n', Block::Units(1), "open files", None),
    spec('p', Block::Units(512), "pipe size", Some("512 bytes")),
    spec('s', Block::Units(1024), "stack size", Some("kbytes")),
    spec('t', Block::Units(1), "cpu time", Some("seconds")),
    spec('u', Block::Units(1), "max user processes", None),
];

/// Windows emulation: the same shape as the Linux oracle table (see the
/// module platform-contract note). Values are the emulated defaults; the
/// soft/hard pair lives in the shell env as `__RUBASH_ULIMIT_<opt>`.
#[cfg(windows)]
const LIMITS: &[LimitSpec] = &[
    spec(
        'R',
        Block::Units(1),
        "real-time non-blocking time",
        Some("microseconds"),
    ),
    spec('c', Block::Posix, "core file size", Some("blocks")),
    spec('d', Block::Units(1024), "data seg size", Some("kbytes")),
    spec('e', Block::Units(1), "scheduling priority", None),
    spec('f', Block::Posix, "file size", Some("blocks")),
    spec('i', Block::Units(1), "pending signals", None),
    spec('l', Block::Units(1024), "max locked memory", Some("kbytes")),
    spec('m', Block::Units(1024), "max memory size", Some("kbytes")),
    spec('n', Block::Units(1), "open files", None),
    spec('p', Block::Units(512), "pipe size", Some("512 bytes")),
    spec('q', Block::Units(1), "POSIX message queues", Some("bytes")),
    spec('r', Block::Units(1), "real-time priority", None),
    spec('s', Block::Units(1024), "stack size", Some("kbytes")),
    spec('t', Block::Units(1), "cpu time", Some("seconds")),
    spec('u', Block::Units(1), "max user processes", None),
    spec('v', Block::Units(1024), "virtual memory", Some("kbytes")),
    spec('x', Block::Units(1), "file locks", None),
];

fn findlim(option: char) -> Option<&'static LimitSpec> {
    LIMITS.iter().find(|spec| spec.option == option)
}

fn blocksize(block: Block, posix_mode: bool) -> u64 {
    match block {
        Block::Posix => {
            if posix_mode {
                512
            } else {
                1024
            }
        }
        Block::Units(n) => n,
    }
}

// ---- platform get/set ------------------------------------------------------

#[cfg(unix)]
mod plat {
    use super::*;

    /// get_limit (ulimit.def:519-576): getrlimit for table resources, the
    /// pipesize() special for `-p` (ulimit.def:681-713: pathconf, falling
    /// back to PIPE_BUF).
    ///
    /// rubash#3605: inside an in-process fork region (`virtualized`) the
    /// effective limit is the env-cell overlay — a cell carries the
    /// region's own `ulimit` sets; absent cells inherit the real rlimit
    /// (the parent process's value, exactly like GNU's child).
    pub(super) fn get<S: BuildHasher>(
        option: char,
        env_vars: &HashMap<String, String, S>,
        virtualized: bool,
    ) -> io::Result<(u64, u64)> {
        if option == 'p' {
            let configured = unsafe { libc::pathconf(c".".as_ptr(), libc::_PC_PIPE_BUF) };
            let pipe_buf: u64 = if configured >= 0 {
                configured as u64
            } else {
                4096
            };
            return Ok((pipe_buf, pipe_buf));
        }
        if virtualized {
            if let Some(cell) = env_vars.get(&key(option)) {
                return Ok(parse_limit_cell(cell));
            }
        }
        rlimit_get(resource(option))
    }

    /// set_limit (ulimit.def:578-638): `-p` has no settable limit
    /// (EINVAL); everything else goes through setrlimit with the
    /// non-root `unlimited` softening of ulimit.def:623-626.
    ///
    /// rubash#3605: inside an in-process fork region (`virtualized`) the
    /// requested pair is recorded in the env-cell overlay and only the
    /// SOFT side reaches the kernel — a soft set is always restorable by
    /// the region's apply_process_rlimits, while a hard drop below the
    /// parent's value would be irreversible without CAP_SYS_RESOURCE and
    /// would leak into the parent the way GNU's real child cannot leak
    /// (builtins/ulimit.def set_limit -> setrlimit, ulimit.def:632). The
    /// kernel still enforces the soft side for real opens, so an EMFILE
    /// consumer sees the same errno as under GNU.
    pub(super) fn set(
        option: char,
        newlim: u64,
        mode: u8,
        env_vars: &mut VarTable,
        virtualized: bool,
    ) -> io::Result<()> {
        if option == 'p' {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        if virtualized {
            let (cur_soft, cur_hard) = env_vars
                .get(&key(option))
                .map(|cell| parse_limit_cell(cell))
                .unwrap_or_else(|| rlimit_get(resource(option)).unwrap_or((0, 0)));
            let soft = if mode & LIMIT_SOFT != 0 {
                newlim
            } else {
                cur_soft
            };
            let hard = if mode & LIMIT_HARD != 0 {
                newlim
            } else {
                cur_hard
            };
            // The kernel's own pair check (setrlimit EINVAL): a
            // submitted soft above the effective hard fails, exactly
            // like the oracle.
            if soft > hard {
                return Err(io::Error::from_raw_os_error(libc::EINVAL));
            }
            // A hard raise an unprivileged GNU child could not perform
            // fails with its errno; the root case models as a pure cell
            // update (the kernel keeps the parent's higher value).
            if mode & LIMIT_HARD != 0 && newlim > cur_hard && unsafe { libc::geteuid() } != 0 {
                return Err(io::Error::from_raw_os_error(libc::EPERM));
            }
            env_vars.insert(key(option), format!("{soft}:{hard}"));
            if mode & LIMIT_SOFT != 0 {
                let res = resource(option);
                let mut limit: libc::rlimit = unsafe { std::mem::zeroed() };
                if unsafe { libc::getrlimit(res, &mut limit) } < 0 {
                    return Err(io::Error::last_os_error());
                }
                limit.rlim_cur = newlim as libc::rlim_t;
                if unsafe { libc::setrlimit(res, &limit) } < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            return Ok(());
        }
        let res = resource(option);
        let mut limit: libc::rlimit = unsafe { std::mem::zeroed() };
        if unsafe { libc::getrlimit(res, &mut limit) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let val = if unsafe { libc::geteuid() } != 0
            && newlim == UNLIMITED
            && (mode & LIMIT_HARD) == 0
            && (limit.rlim_cur as u64) <= (limit.rlim_max as u64)
        {
            limit.rlim_max as u64
        } else {
            newlim
        };
        if mode & LIMIT_SOFT != 0 {
            limit.rlim_cur = to_rlim_t(val);
        }
        if mode & LIMIT_HARD != 0 {
            limit.rlim_max = to_rlim_t(val);
        }
        if unsafe { libc::setrlimit(res, &limit) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// glibc spells the resource selector `__rlimit_resource_t` (= c_uint);
    /// musl and the OpenHarmony libc (target_os = "linux", target_env =
    /// "musl"/"ohos") do not define that typedef at all and take a plain
    /// c_int. Alias it once so all three libcs compile from one body.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    type RlimitResource = libc::__rlimit_resource_t;

    #[cfg(all(target_os = "linux", not(target_env = "gnu")))]
    type RlimitResource = libc::c_int;

    #[cfg(target_os = "linux")]
    fn resource(option: char) -> RlimitResource {
        match option {
            'R' => libc::RLIMIT_RTTIME,
            'c' => libc::RLIMIT_CORE,
            'd' => libc::RLIMIT_DATA,
            'e' => libc::RLIMIT_NICE,
            'f' => libc::RLIMIT_FSIZE,
            'i' => libc::RLIMIT_SIGPENDING,
            'l' => libc::RLIMIT_MEMLOCK,
            'm' => libc::RLIMIT_RSS,
            'n' => libc::RLIMIT_NOFILE,
            'q' => libc::RLIMIT_MSGQUEUE,
            'r' => libc::RLIMIT_RTPRIO,
            's' => libc::RLIMIT_STACK,
            't' => libc::RLIMIT_CPU,
            'u' => libc::RLIMIT_NPROC,
            'v' => libc::RLIMIT_AS,
            'x' => libc::RLIMIT_LOCKS,
            _ => libc::RLIMIT_FSIZE, // unreachable: parser only admits table letters
        }
    }

    #[cfg(target_os = "macos")]
    fn resource(option: char) -> libc::c_int {
        match option {
            'c' => libc::RLIMIT_CORE,
            'd' => libc::RLIMIT_DATA,
            'f' => libc::RLIMIT_FSIZE,
            'l' => libc::RLIMIT_MEMLOCK,
            'm' => libc::RLIMIT_RSS,
            'n' => libc::RLIMIT_NOFILE,
            's' => libc::RLIMIT_STACK,
            't' => libc::RLIMIT_CPU,
            'u' => libc::RLIMIT_NPROC,
            'v' => libc::RLIMIT_AS,
            _ => libc::RLIMIT_FSIZE, // unreachable: parser only admits table letters
        }
    }

    #[cfg(all(unix, not(target_os = "linux"), not(target_os = "macos")))]
    fn resource(option: char) -> libc::c_int {
        match option {
            'c' => libc::RLIMIT_CORE,
            'd' => libc::RLIMIT_DATA,
            'f' => libc::RLIMIT_FSIZE,
            'n' => libc::RLIMIT_NOFILE,
            's' => libc::RLIMIT_STACK,
            't' => libc::RLIMIT_CPU,
            'u' => libc::RLIMIT_NPROC,
            _ => libc::RLIMIT_FSIZE, // unreachable: parser only admits table letters
        }
    }

    #[cfg(target_os = "linux")]
    fn rlimit_get(res: RlimitResource) -> io::Result<(u64, u64)> {
        let mut limit: libc::rlimit = unsafe { std::mem::zeroed() };
        if unsafe { libc::getrlimit(res, &mut limit) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((norm_in(limit.rlim_cur), norm_in(limit.rlim_max)))
    }

    /// The kernel's own infinity sentinel does not always equal the
    /// internal UNLIMITED (u64::MAX): Darwin's RLIM_INFINITY is
    /// (1<<63)-1, so a raw `rlim_cur == u64::MAX` comparison misses it
    /// and printone (ulimit.def:754-777) renders `unlimited / factor`
    /// as a giant number. Read: anything at or above the platform
    /// infinity normalizes to UNLIMITED. Write (to_rlim_t): UNLIMITED
    /// maps back to the platform infinity — passing u64::MAX to
    /// Darwin's setrlimit counts as a hard-limit RAISE above the real
    /// maximum and fails EPERM for a non-root `ulimit -f unlimited`
    /// that GNU treats as a no-op.
    // clippy::absurd_extreme_comparisons: on platforms where rlim_t is
    // unsigned and RLIM_INFINITY is the type max the bound is vacuous,
    // but the guard mirrors the signed-rlim_t contract shared with the
    // Darwin port and must stay one shape.
    // clippy::unnecessary_cast: the widening is load-bearing where
    // rlim_t is 32-bit (bionic); linux clippy alone sees it as redundant.
    #[allow(clippy::absurd_extreme_comparisons, clippy::unnecessary_cast)]
    fn norm_in(value: libc::rlim_t) -> u64 {
        if value >= libc::RLIM_INFINITY {
            UNLIMITED
        } else {
            value as u64
        }
    }

    fn to_rlim_t(value: u64) -> libc::rlim_t {
        if value == UNLIMITED {
            libc::RLIM_INFINITY
        } else {
            value as libc::rlim_t
        }
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    fn rlimit_get(res: libc::c_int) -> io::Result<(u64, u64)> {
        let mut limit: libc::rlimit = unsafe { std::mem::zeroed() };
        if unsafe { libc::getrlimit(res, &mut limit) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((norm_in(limit.rlim_cur), norm_in(limit.rlim_max)))
    }

    /// rubash#2636: snapshot the whole PROCESS rlimit set (every
    /// table resource except `-p`, which has no rlimit behind it).
    /// One entry per resource: (option letter, soft, hard).
    pub(super) fn snapshot_rlimits() -> Vec<(char, u64, u64)> {
        LIMITS
            .iter()
            .map(|spec| spec.option)
            .filter(|option| *option != 'p')
            .filter_map(|option| {
                rlimit_get(resource(option))
                    .ok()
                    .map(|(soft, hard)| (option, soft, hard))
            })
            .collect()
    }

    /// rubash#2636: put a `snapshot_rlimits` set back. Best effort per
    /// resource: a pair whose HARD side the region lowered cannot be
    /// raised back without CAP_SYS_RESOURCE (setrlimit EPERM), so on
    /// a failed pair restore fall back to the soft side alone,
    /// clamped to the hard limit currently in force — the parent
    /// must never be left with a soft limit above its hard limit,
    /// and a soft restore that IS permitted must not be skipped
    /// just because the hard side is pinned.
    pub(super) fn apply_rlimits(snapshot: &[(char, u64, u64)]) {
        for &(option, soft, hard) in snapshot {
            let res = resource(option);
            let mut limit: libc::rlimit = unsafe { std::mem::zeroed() };
            limit.rlim_cur = to_rlim_t(soft);
            limit.rlim_max = to_rlim_t(hard);
            if unsafe { libc::setrlimit(res, &limit) } == 0 {
                continue;
            }
            if let Ok((_, current_hard)) = rlimit_get(res) {
                let mut fallback: libc::rlimit = unsafe { std::mem::zeroed() };
                fallback.rlim_cur = to_rlim_t(soft.min(current_hard));
                fallback.rlim_max = to_rlim_t(current_hard);
                unsafe {
                    libc::setrlimit(res, &fallback);
                }
            }
        }
    }

    /// rubash#3219: the post-fork half of the emulated-limit spawn
    /// application — put each recorded pair into THIS (child)
    /// process. GNU needs no such step: a subshell there is a real
    /// fork (execute_cmd.c make_child), so the region's setrlimit
    /// pair is simply inherited by the child. The flat model's
    /// region lives in this shared process, whose hard side never
    /// moved, so the recorded pair is applied here, between fork
    /// and exec. Best effort per resource and never a raise: a cell
    /// hard above the real hard (the root pure-cell raise model in
    /// set) clamps to the real hard, and the soft clamps to the
    /// resulting hard, so the submitted pair is always kernel-valid.
    /// Post-fork context: libc calls only, no allocation.
    pub(super) fn apply_emulated_limits_in_child(pairs: &[(char, u64, u64)]) {
        for &(option, soft, hard) in pairs {
            if option == 'p' {
                continue;
            }
            let res = resource(option);
            let mut current: libc::rlimit = unsafe { std::mem::zeroed() };
            if unsafe { libc::getrlimit(res, &mut current) } < 0 {
                continue;
            }
            let current_hard = norm_in(current.rlim_max);
            let new_hard = hard.min(current_hard);
            let new_soft = soft.min(new_hard);
            let mut limit: libc::rlimit = unsafe { std::mem::zeroed() };
            limit.rlim_cur = to_rlim_t(new_soft);
            limit.rlim_max = to_rlim_t(new_hard);
            unsafe {
                libc::setrlimit(res, &limit);
            }
        }
    }
}

/// rubash#2636: the PROCESS rlimit set recorded at a flat fork-save
/// point. GNU's fork boundaries (execute_cmd.c:1576
/// execute_in_subshell, subst.c:7143 command_substitute,
/// execute_cmd.c:2620 execute_pipeline) give the child its own
/// process, so a `ulimit` set inside dies with the child
/// (builtins/ulimit.def set_limit -> setrlimit, ulimit.def:632).
/// rubash's regions are flat — they run against this same process —
/// so the boundary snapshots the process rlimits into the saved
/// state and re-applies them when the region ends, exactly like the
/// process umask (rubash#1907). Returns None where there are no
/// process rlimits (Windows: the emulated table lives in the env
/// map, which already rides the state save/restore), which makes
/// the restore a no-op there.
pub(crate) fn snapshot_process_rlimits() -> Option<Vec<(char, u64, u64)>> {
    #[cfg(unix)]
    {
        Some(plat::snapshot_rlimits())
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// The restore half of `snapshot_process_rlimits`.
pub(crate) fn apply_process_rlimits(snapshot: &[(char, u64, u64)]) {
    #[cfg(unix)]
    {
        plat::apply_rlimits(snapshot);
    }
    #[cfg(not(unix))]
    {
        let _ = snapshot;
    }
}

#[cfg(windows)]
mod plat {
    use super::*;

    /// Emulated defaults (documented in the module platform-contract note).
    /// `n` mirrors the WSL GNU bash 5.3.0 oracle's own RLIMIT_NOFILE
    /// (2026-10-19 probe) — the old stub's soft-1024 opinion is what capped
    /// the fd table at 1014 `{fd}` allocations with a bogus EINVAL
    /// (rubash#773). The pair is sourced from executor/fd_table.rs so the
    /// reporting side and the allocator ceiling can never drift apart
    /// (rubash#872): DEFAULT_OPEN_FILES_SOFT_LIMIT is what the fd
    /// allocator clamps to, UNLIMITED_OPEN_FILES_CEILING is the hard cap.
    fn default_for(option: char) -> (u64, u64) {
        match option {
            'c' => (0, UNLIMITED), // Linux-typical: core dumps off by default
            'e' | 'r' => (0, 0),
            'n' => (
                crate::executor::fd_table::FdTable::DEFAULT_OPEN_FILES_SOFT_LIMIT as u64,
                crate::executor::fd_table::FdTable::UNLIMITED_OPEN_FILES_CEILING as u64,
            ),
            'p' => (4096, 4096),
            'q' => (819_200, 819_200),
            's' => (8_388_608, UNLIMITED),
            _ => (UNLIMITED, UNLIMITED),
        }
    }

    pub(super) fn get<S: BuildHasher>(
        option: char,
        env_vars: &HashMap<String, String, S>,
        _virtualized: bool,
    ) -> io::Result<(u64, u64)> {
        if let Some(cell) = env_vars.get(&key(option)) {
            return Ok(parse_limit_cell(cell));
        }
        Ok(default_for(option))
    }

    pub(super) fn set(
        option: char,
        newlim: u64,
        mode: u8,
        env_vars: &mut VarTable,
        _virtualized: bool,
    ) -> io::Result<()> {
        // The pipe buffer is a kernel constant, not a limit: GNU fails the
        // set with EINVAL on every platform, and so does the emulation.
        // The error is synthesized (a raw os error code would be read as a
        // Win32 code on Windows), carrying the strerror text itself —
        // posix_errors::message passes synthesized payloads through.
        if option == 'p' {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid argument",
            ));
        }
        // rubash#4475: `-n` is the one resource the emulation enforces —
        // open_files_limit feeds the cell's soft side to the fd allocator,
        // so a set is real. Every other resource has no Windows
        // enforcement point: a set would be accepted-and-ignored
        // bookkeeping, and a guard-style `ulimit -f 1 || exit` would
        // sail through where GNU (real setrlimit) and the Git Bash
        // oracle (refuses the set outright) both stop the script.
        // The Git Bash oracle's rejection text is "cannot modify
        // limit: Invalid argument" rc 1, so the emulation refuses with
        // the same errno text. (MSYS itself accepts `-s`/`-c` sets
        // without enforcing or even persisting them — the same lie the
        // issue condemns — so the oracle's SET list is not followed
        // there; the issue's AC governs: refuse what cannot be
        // enforced.)
        if option != 'n' {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid argument",
            ));
        }
        let (cur_soft, cur_hard) = get(option, env_vars, _virtualized)?;
        let soft = if mode & LIMIT_SOFT != 0 {
            newlim
        } else {
            cur_soft
        };
        let hard = if mode & LIMIT_HARD != 0 {
            newlim
        } else {
            cur_hard
        };
        // Linux kernel setrlimit invariant (verified against the WSL GNU
        // 5.3.0 root oracle, kernel sys/resource check): a submitted pair
        // with rlim_cur > rlim_max fails with EINVAL no matter who calls —
        // `ulimit -Sn 4096` over hard 2048, `ulimit -Hn 1024` under soft
        // 2048, and `-Sn unlimited` over a finite hard all fail. UNLIMITED
        // is RLIM_INFINITY (~0), numerically greater than any finite hard.
        if soft > hard {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid argument",
            ));
        }
        // rubash#4475: a hard-limit raise needs privilege the emulation
        // does not model — GNU non-root fails setrlimit with EPERM
        // (ulimit.def:632), and the Git Bash oracle reports "Operation
        // not permitted" rc 1 for `ulimit -n 99999999` (a plain set is
        // soft|hard, so the hard side rides along). Without this the
        // cell recorded a hard above the ceiling the shell itself
        // reports, and the read-back exceeded it.
        if mode & LIMIT_HARD != 0 && newlim > cur_hard {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Operation not permitted",
            ));
        }
        env_vars.insert(key(option), format!("{soft}:{hard}"));
        Ok(())
    }
}

// ---- option scan (bashgetopt.c internal_getopt for this optstring) --------

struct Scan {
    all_limits: bool,
    mode: u8,
    cmdlist: Vec<(char, Option<String>)>,
    operands: Vec<String>,
}

enum ScanOutcome {
    Parsed(Scan),
    /// sh_invalidopt + builtin_usage + EX_USAGE (ulimit.def:382-384).
    InvalidOption(char),
    /// CASE_HELPOPT (common.h:31): builtin_help then EX_USAGE.
    Help,
}

/// A word is a non-option (bashgetopt.c:37 NOTOPT, plus==false here) when
/// it does not start with `-` or is exactly `-`.
fn notopt(word: &str) -> bool {
    !word.starts_with('-') || word == "-"
}

fn scan(args: &[String]) -> ScanOutcome {
    let mut all_limits = false;
    let mut mode: u8 = 0;
    let mut cmdlist: Vec<(char, Option<String>)> = Vec::new();
    let mut index = 0usize;
    // sp: byte offset within the current word, starting after the leading
    // '-' (bashgetopt.c keeps sp = 1 for exactly this).
    let mut sp = 1usize;

    while index < args.len() {
        let word = args[index].as_str();
        if sp == 1 {
            if notopt(word) {
                break;
            }
            if word == "--help" {
                return ScanOutcome::Help;
            }
            if word == "--" {
                index += 1;
                break;
            }
        }
        let Some(ch) = word.get(sp..).and_then(|s| s.chars().next()) else {
            index += 1;
            sp = 1;
            continue;
        };
        let step = ch.len_utf8();
        match ch {
            'a' => {
                all_limits = true;
                sp += step;
                if sp >= word.len() {
                    index += 1;
                    sp = 1;
                }
            }
            'S' => {
                mode |= LIMIT_SOFT;
                sp += step;
                if sp >= word.len() {
                    index += 1;
                    sp = 1;
                }
            }
            'H' => {
                mode |= LIMIT_HARD;
                sp += step;
                if sp >= word.len() {
                    index += 1;
                    sp = 1;
                }
            }
            _ if findlim(ch).is_some() => {
                // `';'` option (bashgetopt.c:104-136): an attached rest
                // (`-n2048`) or the following non-option word is the
                // argument; otherwise none.
                let attached = &word[sp + step..];
                if !attached.is_empty() {
                    cmdlist.push((ch, Some(attached.to_string())));
                    index += 1;
                    sp = 1;
                } else if index + 1 < args.len() && notopt(&args[index + 1]) {
                    cmdlist.push((ch, Some(args[index + 1].clone())));
                    index += 2;
                    sp = 1;
                } else {
                    cmdlist.push((ch, None));
                    index += 1;
                    sp = 1;
                }
            }
            _ => return ScanOutcome::InvalidOption(ch),
        }
    }

    ScanOutcome::Parsed(Scan {
        all_limits,
        mode,
        cmdlist,
        operands: args[index.min(args.len())..].to_vec(),
    })
}

// ---- builtin body (ulimit_builtin, ulimit.def:336-448) ---------------------

pub fn execute(args: &[String], env_vars: &mut VarTable) -> io::Result<i32> {
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    execute_with_io(args, env_vars, false, &mut stdout, &mut stderr)
}

/// `virtualized` marks a dispatch inside an in-process GNU-fork region
/// (Executor::ulimit_virtualized): the builtin then drives the env-cell
/// emulation instead of process-global setrlimit where a hard drop
/// could never be restored (rubash#3605).
pub(crate) fn execute_with_io<W, E>(
    args: &[String],
    env_vars: &mut VarTable,
    virtualized: bool,
    stdout: &mut W,
    stderr: &mut E,
) -> io::Result<i32>
where
    W: Write,
    E: Write,
{
    let prefix = diagnostic_prefix(env_vars);
    let posix_mode = env_vars.get("__RUBASH_POSIX_MODE").map(String::as_str) == Some("1");

    let scan = match scan(args) {
        ScanOutcome::Parsed(scan) => scan,
        ScanOutcome::InvalidOption(c) => {
            writeln!(stderr, "{prefix}ulimit: -{c}: invalid option")?;
            writeln!(stderr, "{USAGE}")?;
            return Ok(EX_USAGE);
        }
        ScanOutcome::Help => {
            help::print_builtin_help("ulimit", stdout)?;
            return Ok(EX_USAGE);
        }
    };

    let Scan {
        all_limits,
        mut mode,
        mut cmdlist,
        operands,
    } = scan;

    if all_limits {
        // ulimit.def:396-411: -a ignores operands (set_all_limits is
        // compiled out) and prints soft limits unless -H/-S say otherwise.
        if mode == 0 {
            mode = LIMIT_SOFT;
        }
        for spec in LIMITS {
            match plat::get(spec.option, env_vars, virtualized) {
                Ok((soft, hard)) => {
                    let value = if mode & LIMIT_SOFT != 0 { soft } else { hard };
                    printone(spec, value, true, posix_mode, stdout)?;
                }
                Err(err) if err.raw_os_error() != Some(22) => {
                    // print_all_limits (ulimit.def:746-749) skips EINVAL rows.
                    writeln!(
                        stderr,
                        "{prefix}ulimit: {}: cannot get limit: {}",
                        spec.description,
                        crate::posix_errors::message(&err)
                    )?;
                }
                Err(_) => {}
            }
        }
        return Ok(EXECUTION_SUCCESS);
    }

    // ulimit.def:414-421: no table option -> `-f` with the first operand.
    if cmdlist.is_empty() {
        let arg = operands.first().cloned();
        cmdlist.push(('f', arg));
    }

    // ulimit.def:437-441: a leftover operand becomes the argument of the
    // last option that has none.
    if !operands.is_empty() && cmdlist.last().is_some_and(|(_, arg)| arg.is_none()) {
        if let Some((_, slot)) = cmdlist.last_mut() {
            *slot = Some(operands[0].clone());
        }
    }

    for (cmd, arg) in &cmdlist {
        if ulimit_internal(
            *cmd,
            arg.as_deref(),
            mode,
            cmdlist.len() > 1,
            env_vars,
            virtualized,
            stdout,
            stderr,
            &prefix,
            posix_mode,
        )? == EXECUTION_FAILURE
        {
            return Ok(EXECUTION_FAILURE);
        }
    }

    Ok(EXECUTION_SUCCESS)
}

/// ulimit_internal (ulimit.def:451-517).
#[allow(clippy::too_many_arguments)]
fn ulimit_internal<W, E>(
    cmd: char,
    cmdarg: Option<&str>,
    mode_in: u8,
    multiple: bool,
    env_vars: &mut VarTable,
    virtualized: bool,
    stdout: &mut W,
    stderr: &mut E,
    prefix: &str,
    posix_mode: bool,
) -> io::Result<i32>
where
    W: Write,
    E: Write,
{
    let Some(spec) = findlim(cmd) else {
        // ulimit.def:426-431 bad-command arm; unreachable through scan()
        // because the option parser only admits table letters.
        writeln!(stderr, "{prefix}ulimit: `{cmd}': bad command")?;
        return Ok(EX_USAGE);
    };

    let setting = cmdarg.is_some();
    let mut mode = mode_in;
    if mode == 0 {
        mode = if setting {
            LIMIT_HARD | LIMIT_SOFT
        } else {
            LIMIT_SOFT
        };
    }

    let (soft_limit, hard_limit) = match plat::get(cmd, env_vars, virtualized) {
        Ok(pair) => pair,
        Err(err) => {
            writeln!(
                stderr,
                "{prefix}ulimit: {}: cannot get limit: {}",
                spec.description,
                crate::posix_errors::message(&err)
            )?;
            return Ok(EXECUTION_FAILURE);
        }
    };

    if !setting {
        let value = if mode & LIMIT_SOFT != 0 {
            soft_limit
        } else {
            hard_limit
        };
        printone(spec, value, multiple, posix_mode, stdout)?;
        return Ok(EXECUTION_SUCCESS);
    }

    let cmdarg = cmdarg.unwrap_or("");
    let real_limit: u64 = if cmdarg == "hard" {
        hard_limit
    } else if cmdarg == "soft" {
        soft_limit
    } else if cmdarg == "unlimited" {
        UNLIMITED
    } else if digit_gate(cmdarg) {
        let Some(limit) = parse_rlimtype(cmdarg) else {
            sh_invalidnum(cmdarg, prefix, stderr)?;
            return Ok(EXECUTION_FAILURE);
        };
        let factor = blocksize(spec.block, posix_mode);
        // Unsigned multiply wraps, then the round-trip check of
        // ulimit.def:496-500 catches the overflow as "out of range".
        let real = limit.wrapping_mul(factor);
        if real / factor != limit {
            writeln!(stderr, "{prefix}ulimit: {cmdarg}: limit out of range")?;
            return Ok(EXECUTION_FAILURE);
        }
        real
    } else {
        sh_invalidnum(cmdarg, prefix, stderr)?;
        return Ok(EXECUTION_FAILURE);
    };

    if let Err(err) = plat::set(cmd, real_limit, mode, env_vars, virtualized) {
        writeln!(
            stderr,
            "{prefix}ulimit: {}: cannot modify limit: {}",
            spec.description,
            crate::posix_errors::message(&err)
        )?;
        return Ok(EXECUTION_FAILURE);
    }

    Ok(EXECUTION_SUCCESS)
}

/// The ulimit.def:483 gate: first byte a digit, and the second byte a digit
/// or end-of-string (deeper validation happens in the full parse).
fn digit_gate(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.first().is_some_and(|b| b.is_ascii_digit())
        && (bytes.len() == 1 || bytes.get(1).is_some_and(|b| b.is_ascii_digit()))
}

/// string_to_rlimtype (ulimit.def:138): full-string decimal conversion.
/// Returns None when any trailing character is left (the caller reports
/// sh_invalidnum); saturates at u64::MAX like strtoull.
fn parse_rlimtype(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(s.parse::<u64>().unwrap_or(u64::MAX))
}

/// sh_invalidnum (builtins/common.c:214-226): "0"+digit reports an octal
/// number, a "0x" prefix a hex number, everything else a plain number.
fn sh_invalidnum<E>(s: &str, prefix: &str, stderr: &mut E) -> io::Result<()>
where
    E: Write,
{
    let bytes = s.as_bytes();
    let msg = if bytes.first() == Some(&b'0') && bytes.get(1).is_some_and(|b| b.is_ascii_digit()) {
        "invalid octal number"
    } else if s.starts_with("0x") {
        "invalid hex number"
    } else {
        "invalid number"
    };
    writeln!(stderr, "{prefix}ulimit: {s}: {msg}")
}

/// printone (ulimit.def:754-777).
fn printone<W>(
    spec: &LimitSpec,
    curlim: u64,
    pdesc: bool,
    posix_mode: bool,
    stdout: &mut W,
) -> io::Result<()>
where
    W: Write,
{
    if pdesc {
        let unitstr = match spec.units {
            Some(units) => format!("({units}, -{}) ", spec.option),
            None => format!("(-{}) ", spec.option),
        };
        write!(stdout, "{:<20} {:>20}", spec.description, unitstr)?;
    }
    if curlim == UNLIMITED {
        writeln!(stdout, "unlimited")
    } else {
        let factor = blocksize(spec.block, posix_mode);
        writeln!(stdout, "{}", curlim / factor)
    }
}

// The diagnostic prefix is the shared builtin_error prolog
// (`super::diagnostic::diagnostic_prefix`): GNU prefixes
// `./script: line N:` when running a script file (baseline:
// `./builtins11.sub: line 37: ulimit: -g: invalid option`), and the
// shared builder names the frame's definition file (rubash#3035).

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_invalid_option_is_not_widened_as_latin1() {
        assert!(matches!(
            scan(&["-é".to_string()]),
            ScanOutcome::InvalidOption('é')
        ));
        assert!(matches!(
            scan(&["-a中".to_string()]),
            ScanOutcome::InvalidOption('中')
        ));
    }

    /// rubash#4475 — the Windows emulation's enforcement model. These run
    /// only where `plat` is the emulated table; on unix the same builtins
    /// go through real getrlimit/setrlimit and the issue's guard-script
    /// AC is carried by the kernel itself (the `ulimit -f` + dd SIGXFSZ
    /// pins: rubash#1493, rubash#2697, rubash#2769).
    #[cfg(all(test, windows))]
    mod windows_emulation {
        use super::*;

        /// Drive the builtin against one VarTable; returns (rc, stdout,
        /// stderr). `virtualized` is false — the top-level dispatch.
        fn run_in(vars: &mut VarTable, args: &[&str]) -> (i32, String, String) {
            let args: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let rc =
                execute_with_io(&args, vars, false, &mut stdout, &mut stderr).expect("no io error");
            (
                rc,
                String::from_utf8(stdout).expect("utf8 stdout"),
                String::from_utf8(stderr).expect("utf8 stderr"),
            )
        }

        fn cell(vars: &VarTable, option: char) -> Option<(u64, u64)> {
            vars.get(&key(option)).map(|c| parse_limit_cell(c))
        }

        /// The issue's seed: `ulimit -n 99999999` was accepted rc=0 and
        /// read back 99999999 — above the hard limit the shell itself
        /// reports (1048576). Now the set fails "Operation not
        /// permitted" rc 1 (the Git Bash oracle's text) and the
        /// read-back stays at the defaults.
        #[test]
        fn set_above_hard_is_rejected_and_readback_unchanged() {
            let mut vars = VarTable::default();
            let (rc, stdout, stderr) = run_in(&mut vars, &["-n", "99999999"]);
            assert_eq!(rc, EXECUTION_FAILURE);
            assert_eq!(stdout, "");
            assert!(
                stderr.contains("open files: cannot modify limit: Operation not permitted"),
                "stderr: {stderr}"
            );
            assert_eq!(cell(&vars, 'n'), None);
            let (rc_soft, stdout_soft, _) = run_in(&mut vars, &["-Sn"]);
            assert_eq!(rc_soft, EXECUTION_SUCCESS);
            assert_eq!(stdout_soft, "10240\n");
            let (rc_hard, stdout_hard, _) = run_in(&mut vars, &["-Hn"]);
            assert_eq!(rc_hard, EXECUTION_SUCCESS);
            assert_eq!(stdout_hard, "1048576\n");
        }

        /// A hard-raise-only set (`ulimit -Hn`) hits the same EPERM;
        /// setting the hard side to its current value (no raise) still
        /// succeeds.
        #[test]
        fn hard_raise_alone_is_rejected_no_raise_succeeds() {
            let mut vars = VarTable::default();
            let (rc, _, stderr) = run_in(&mut vars, &["-Hn", "2097152"]);
            assert_eq!(rc, EXECUTION_FAILURE);
            assert!(
                stderr.contains("cannot modify limit: Operation not permitted"),
                "stderr: {stderr}"
            );
            assert_eq!(cell(&vars, 'n'), None);
            let (rc_ok, _, _) = run_in(&mut vars, &["-Hn", "1048576"]);
            assert_eq!(rc_ok, EXECUTION_SUCCESS);
            assert_eq!(cell(&vars, 'n'), Some((10240, 1048576)));
        }

        /// The plain no-flag set is soft|hard, so `ulimit -n unlimited`
        /// is a hard raise and fails EPERM like GNU non-root.
        #[test]
        fn plain_unlimited_set_is_a_hard_raise_and_fails() {
            let mut vars = VarTable::default();
            let (rc, _, stderr) = run_in(&mut vars, &["-n", "unlimited"]);
            assert_eq!(rc, EXECUTION_FAILURE);
            assert!(
                stderr.contains("cannot modify limit: Operation not permitted"),
                "stderr: {stderr}"
            );
            assert_eq!(cell(&vars, 'n'), None);
        }

        /// Every resource without a Windows enforcement point refuses
        /// the set with the Git Bash oracle's errno text (rc 1), and no
        /// cell is recorded — a read-back can no longer echo a value
        /// nothing enforces. (MSYS accepts `-s`/`-c` sets without
        /// enforcing or even persisting them; the issue's AC — refuse
        /// what cannot be enforced — governs instead.)
        #[test]
        fn unenforceable_sets_are_refused_like_the_oracle() {
            for (args, description) in [
                (vec!["-f", "1"], "file size"),
                (vec!["-f", "0"], "file size"),
                (vec!["-f", "unlimited"], "file size"),
                (vec!["-t", "1"], "cpu time"),
                (vec!["-v", "1"], "virtual memory"),
                (vec!["-s", "1"], "stack size"),
                (vec!["-c", "100"], "core file size"),
                (vec!["-u", "4096"], "max user processes"),
                (vec!["-d", "1"], "data seg size"),
            ] {
                let mut vars = VarTable::default();
                let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
                let arg_refs: Vec<&str> = owned.iter().map(String::as_str).collect();
                let (rc, stdout, stderr) = run_in(&mut vars, &arg_refs);
                assert_eq!(rc, EXECUTION_FAILURE, "ulimit {args:?} must fail");
                assert_eq!(stdout, "", "ulimit {args:?} must not print");
                assert!(
                    stderr.contains(&format!(
                        "{description}: cannot modify limit: Invalid argument"
                    )),
                    "ulimit {args:?}: stderr {stderr:?}"
                );
                let letter = args[0].chars().nth(1).expect("option letter");
                assert_eq!(cell(&vars, letter), None, "ulimit {args:?} recorded a cell");
            }
        }

        /// The guard-script property (the issue's title): a
        /// `ulimit -f 1 || exit` guard must actually trip — the builtin
        /// reports failure so `||` fires.
        #[test]
        fn guard_style_conditional_trips_on_refused_set() {
            let mut vars = VarTable::default();
            let (rc, _, _) = run_in(&mut vars, &["-f", "1"]);
            assert_eq!(rc, EXECUTION_FAILURE);
        }

        /// `-p` keeps its pre-existing fiction (a kernel constant is not
        /// a limit — EINVAL on both oracle platforms).
        #[test]
        fn pipe_size_set_stays_refused() {
            let mut vars = VarTable::default();
            let (rc, _, stderr) = run_in(&mut vars, &["-p", "1"]);
            assert_eq!(rc, EXECUTION_FAILURE);
            assert!(
                stderr.contains("pipe size: cannot modify limit: Invalid argument"),
                "stderr: {stderr}"
            );
        }

        /// The one settable resource keeps GNU's kernel invariants: a
        /// soft set within the hard succeeds (lower and raise) and the
        /// read-back reflects it; a soft raise past the hard fails
        /// EINVAL; a hard lower below the current soft fails EINVAL
        /// (the submitted pair would be kernel-invalid).
        #[test]
        fn open_files_sets_follow_gnu_pair_semantics() {
            let mut vars = VarTable::default();
            let (rc, _, _) = run_in(&mut vars, &["-Sn", "4096"]);
            assert_eq!(rc, EXECUTION_SUCCESS);
            assert_eq!(cell(&vars, 'n'), Some((4096, 1048576)));
            let (rc, stdout, _) = run_in(&mut vars, &["-Sn"]);
            assert_eq!(rc, EXECUTION_SUCCESS);
            assert_eq!(stdout, "4096\n");
            let (rc, _, _) = run_in(&mut vars, &["-Sn", "500000"]);
            assert_eq!(rc, EXECUTION_SUCCESS);
            let (rc, stdout, _) = run_in(&mut vars, &["-Sn"]);
            assert_eq!(rc, EXECUTION_SUCCESS);
            assert_eq!(stdout, "500000\n");
            let (rc, _, stderr) = run_in(&mut vars, &["-Sn", "unlimited"]);
            assert_eq!(rc, EXECUTION_FAILURE);
            assert!(
                stderr.contains("open files: cannot modify limit: Invalid argument"),
                "stderr: {stderr}"
            );
            let (rc, _, stderr) = run_in(&mut vars, &["-Hn", "16"]);
            assert_eq!(rc, EXECUTION_FAILURE);
            assert!(
                stderr.contains("open files: cannot modify limit: Invalid argument"),
                "stderr: {stderr}"
            );
            // The plain no-flag set moves both sides when no raise is
            // involved (ulimit.def: mode==0 + setting = soft|hard).
            let mut fresh = VarTable::default();
            let (rc, _, _) = run_in(&mut fresh, &["-n", "2048"]);
            assert_eq!(rc, EXECUTION_SUCCESS);
            assert_eq!(cell(&fresh, 'n'), Some((2048, 2048)));
        }
    }
}
