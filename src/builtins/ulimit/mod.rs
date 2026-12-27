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
#[path = "plat_unix.rs"]
mod plat;

/// rubash#2636: the PROCESS rlimit state at a flat fork-save
/// point. GNU's fork boundaries (execute_cmd.c:1576
/// execute_in_subshell, subst.c:7143 command_substitute,
/// execute_cmd.c:2620 execute_pipeline) give the child its own
/// process, so a `ulimit` set inside dies with the child
/// (builtins/ulimit.def set_limit -> setrlimit, ulimit.def:632).
/// rubash's regions are flat — they run against this same process —
/// so the boundary marks the builtin's journal of overwritten
/// limits and rewinds to the mark when the region ends, like the
/// process umask (rubash#1907). Returns None where there are no
/// process rlimits (Windows: the emulated table lives in the env
/// map, which already rides the state save/restore), which makes
/// the restore a no-op there.
#[derive(Debug, Clone)]
pub(crate) struct RlimitMark(#[cfg_attr(not(unix), allow(dead_code))] usize);

pub(crate) fn snapshot_process_rlimits() -> Option<RlimitMark> {
    #[cfg(unix)]
    {
        Some(RlimitMark(plat::mark_rlimits()))
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// The restore half of `snapshot_process_rlimits`.
pub(crate) fn apply_process_rlimits(mark: &RlimitMark) {
    #[cfg(unix)]
    {
        plat::rewind_rlimits(mark.0);
    }
    #[cfg(not(unix))]
    {
        let _ = mark;
    }
}

#[cfg(windows)]
#[path = "plat_windows.rs"]
mod plat;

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
mod tests;
