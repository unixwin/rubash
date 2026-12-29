//! The special-path registry: the single home for "is this path
//! spelling special, and how" knowledge (vfs audit §4.3, slice S1).
//!
//! Before this module, the judgments that a path spelling is a network
//! redirect target, the null device, an fd alias, or a synthetic /proc
//! file lived as independent copies across the executor (audit §3.2
//! counted nine copies of special-path knowledge in the wider tree),
//! and each open point hand-wrote its own subset of the check sequence
//! (audit §3.3: six ladders, each missing different steps — the
//! #1887-class "the sibling path has it, this one doesn't" hazard).
//! The registry is the one definition every consumer asks:
//!
//! - the open ladders classify through [`classify_special_path`] and
//!   route by class (net / null / fd alias / synthetic content / plain
//!   filesystem), keeping only their own semantic pre-steps (noclobber,
//!   session-cwd anchoring, consume/probe discipline);
//! - the per-class query functions ([`is_net_redirect_target`],
//!   [`is_shell_null_device`], [`is_zero_device`], [`is_full_device`],
//!   [`is_random_device`], [`fd_alias_target`],
//!   [`synthetic_proc_content`], [`is_synthetic_link_path`]) are the
//!   same judgments in the shapes existing consumers already ask; they
//!   are defined here once, from the same bodies, so a query answer
//!   and a classification can never drift apart.
//!
//! The judgments are also the registry's public consumer face: glob
//! asks [`synthetic_proc_dir_entries`] in-crate, and the host's
//! interactive faces (niubash completion and syntax highlighting,
//! vfs audit slice S5) ask the classification and the enumeration
//! faces ([`special_dev_entries`], [`synthetic_proc_dir_entries`])
//! from outside the crate, so the names a user can complete or gets
//! styled as paths are exactly the names the open points serve —
//! never a second, host-side copy of the special-path knowledge.
//!
//! Boundary (audit §4.2): the classification *semantics* here are the
//! shell's own on every platform (GNU invents /dev/tcp, /dev/fd and
//! friends in the shell, not the OS). The *simulation* behind the
//! synthetic-/proc class is Windows-only: it delegates to
//! [`crate::proc_vfs`], whose generator is `#[cfg(windows)]` with a
//! stub that answers `None` elsewhere, so off Windows the class is
//! simply empty and real procfs serves the path. Endpoint
//! construction (connecting the socket, dup'ing the fd, building the
//! content pipe) stays with the consumers for now; the mapping table
//! inside `shell_path_to_windows` joins this registry in a later
//! slice (audit §4.5 S3), and the namespace-bridge exclusion is
//! deliberately not part of this registry (audit §3.4: its current
//! form is the convergence ceiling).

/// How a path spelling is special to the shell, if it is. The classes
/// mirror the audit §4.3 registry categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecialPathClass {
    /// `/dev/tcp/host/port`, `/dev/udp/host/port` — not a filesystem
    /// path: opening connects a socket (GNU redir.c netopen,
    /// rubash#1026).
    NetRedirect,
    /// `/dev/null` (plus the DOS spelling `NUL` on Windows) — the
    /// sink/source-of-EOF device; opens route to the mapped device.
    NullDevice,
    /// `/dev/zero` — the zero device (rubash#1898): reads yield an
    /// unbounded stream of NUL bytes, writes are discarded. A real
    /// device on Unix; in the Windows simulation the service faces
    /// build it (a pump-fed pipe for reads, the null sink for
    /// writes), so the class is judged on every platform and only
    /// its construction is platform work.
    ZeroDevice,
    /// `/dev/full` — the full device (rubash#1898): reads yield
    /// zeros like /dev/zero, and every write fails ENOSPC
    /// (`write error: No space left on device`, sh_chkwrite).
    FullDevice,
    /// `/dev/random`, `/dev/urandom` — the entropy devices
    /// (niubash#758): reads yield an unbounded stream of CSPRNG
    /// bytes, writes are accepted and discarded (into the pool, on
    /// Linux — observably a sink). A real device on Unix; in the
    /// Windows simulation the service faces build it (a pump-fed
    /// pipe fed by BCryptGenRandom for reads, the null sink for
    /// writes — the /dev/zero construction with a different byte
    /// source), so, like the zero/full classes, the class is judged
    /// on every platform and only its construction is platform work.
    /// The two spellings are one class: the blocking distinction
    /// GNU-era consumers drew between them has no Windows source
    /// and no modern Linux semantics either (getrandom-era random
    /// and urandom behave identically once the pool is seeded).
    RandomDevice,
    /// `/dev/tty` — the controlling terminal (rubash#4470). GNU's
    /// open("/dev/tty") resolves the process's controlling-terminal
    /// association and fails ENXIO when there is none; it must never
    /// fall through to a console binding that silently succeeds (a
    /// write lands wherever the console points — reported as stdout
    /// pollution) and never leave a reader blocked forever. The
    /// class is judged on every platform; on Unix the kernel answers
    /// the native open with exactly this semantics, and on Windows
    /// the open faces consult
    /// `crate::fd::controlling_terminal_missing` (the same console
    /// std-handle judgment `test -t` makes) and fail ENXIO before
    /// the `\\.\CON` mapping can bind.
    ControllingTerminal,
    /// `/dev/stdin`, `/dev/stdout`, `/dev/stderr`, `/dev/fd/N`,
    /// `/proc/self/fd/N`, `/proc/<own-pid>/fd/N` — an alias for a dup
    /// of the named fd in the shell's fd table, never a filesystem
    /// open.
    FdAlias(u32),
    /// A synthetic /proc file whose bytes the engine generates
    /// (Windows-only simulation; the class is empty off Windows).
    SyntheticProc,
    /// A synthetic /proc LINK entry (`/proc/self/exe`, `/proc/<pid>/cwd`,
    /// `/proc/<pid>/root`):
    /// the entry has no bytes of its own; it resolves to a target path
    /// elsewhere in the filesystem (rubash#1900). Resolution is
    /// `proc_vfs::proc_link_target`; this class is the classification of
    /// the spelling plus the named process being alive, so a dead
    /// pid's entries classify as plain filesystem paths and fail
    /// loudly there, exactly like a vanished procfs directory.
    /// Windows-only simulation, like SyntheticProc. Admission
    /// self-check (the two-criteria rule): the /proc entry-name set is
    /// defined by the kernel's procfs — a CLOSED universe — and a miss
    /// falls back to the real filesystem, i.e. a loud ENOENT, never a
    /// silent wrong answer.
    SyntheticLink,
    /// Not special: an ordinary filesystem path (the path mapper and
    /// the filesystem own it from here).
    Filesystem,
}

/// Classify a path spelling against the registry. The check order is
/// the canonical ladder order shared by the open points: net, null,
/// fd alias, synthetic content, filesystem. The classes are disjoint
/// by spelling, so the order only matters for the one overlap family
/// — `/proc/self/fd/N` is an fd alias, not synthetic content (the
/// proc generator itself answers `None` for it) — and the alias wins,
/// exactly as the reference ladder (open_input_redirect_impl) has
/// always sequenced it.
pub fn classify_special_path(target: &str) -> SpecialPathClass {
    if is_net_redirect_target(target) {
        SpecialPathClass::NetRedirect
    } else if is_shell_null_device(target) {
        SpecialPathClass::NullDevice
    } else if is_zero_device(target) {
        SpecialPathClass::ZeroDevice
    } else if is_full_device(target) {
        SpecialPathClass::FullDevice
    } else if is_random_device(target) {
        SpecialPathClass::RandomDevice
    } else if is_controlling_terminal_device(target) {
        SpecialPathClass::ControllingTerminal
    } else if let Some(fd) = fd_alias_target(target) {
        SpecialPathClass::FdAlias(fd)
    } else if is_synthetic_link_path(target) {
        // Link spellings and content spellings are disjoint (exe/cwd
        // generate no bytes), so this arm's position ahead of the
        // content check is for definition completeness, per the #1917
        // design's canonical order: fd alias, link, content.
        SpecialPathClass::SyntheticLink
    } else if synthetic_proc_content(target).is_some() {
        SpecialPathClass::SyntheticProc
    } else {
        SpecialPathClass::Filesystem
    }
}

/// rubash#1026: GNU redir.c netopen — `/dev/tcp/host/port` and
/// `/dev/udp/host/port` are not filesystem paths: opening one
/// connects a socket (TCP connect(2); UDP bind+connect, which
/// succeeds even with no listener). Host may be a name (resolved by
/// the OS) or an address; the port may be numeric or a service name
/// resolved through /etc/services (getservbyname).
///
/// rubash#2359: the claim is the FULL two-segment shape, not the
/// bare prefix. GNU's table (redir.c:611-612
/// `_redir_special_filenames`) holds the patterns
/// `/dev/tcp/*/*` and `/dev/udp/*/*`; `redir_open` (redir.c:725)
/// consults the table first and a spelling that does not match the
/// pattern takes the plain open() below it. A host-only spelling
/// (`/dev/tcp/127.0.0.1`, `/dev/udp/127.0.0.1`, the bare
/// `/dev/tcp/`) therefore fails ENOENT as a literal path on the
/// oracle (bash 5.3.20 probes), while either segment may be EMPTY
/// (`/dev/tcp//18741` engages netopen and fails on the host;
/// `/dev/tcp/127.0.0.1/` engages it and fails on the service) —
/// the glob's `*` matches an empty segment but the separating
/// slash must be present. The pre-#2359 prefix-only judgment
/// claimed the host-only family and reported EINVAL from the net
/// parser instead of GNU's ENOENT.
pub fn is_net_redirect_target(target: &str) -> bool {
    let rest = target
        .strip_prefix("/dev/tcp/")
        .or_else(|| target.strip_prefix("/dev/udp/"));
    match rest {
        Some(rest) => rest.contains('/'),
        None => false,
    }
}

/// Whether `path` spells the null device: the POSIX spelling (with
/// backslashes normalized, as Windows spellings arrive in both
/// forms) plus, on Windows, the DOS device name in any case.
pub fn is_shell_null_device(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    normalized == "/dev/null" || (cfg!(windows) && normalized.eq_ignore_ascii_case("NUL"))
}

/// Whether `path` spells the zero device (rubash#1898): the POSIX
/// spelling with backslashes normalized, exactly the judgment shape
/// the null device uses. GNU serves /dev/zero from the kernel device;
/// the registry judges the spelling on every platform so no face
/// re-derives it.
pub(crate) fn is_zero_device(path: &str) -> bool {
    path.replace('\\', "/") == "/dev/zero"
}

/// Whether `path` spells the full device (rubash#1898): reads yield
/// zeros, writes fail ENOSPC. Same judgment shape as the zero device.
pub(crate) fn is_full_device(path: &str) -> bool {
    path.replace('\\', "/") == "/dev/full"
}

/// Whether `path` spells an entropy device (niubash#758):
/// `/dev/random` or `/dev/urandom`, backslashes normalized — the
/// same judgment shape as the zero/full devices.
pub(crate) fn is_random_device(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    normalized == "/dev/random" || normalized == "/dev/urandom"
}

/// Whether `path` spells the controlling terminal (rubash#4470):
/// `/dev/tty`, backslashes normalized — the same judgment shape as
/// the zero/full/random devices. GNU redir.c treats the spelling as
/// a plain open() the kernel answers through the process's
/// controlling-terminal association (ENXIO when there is none); the
/// registry judges the spelling on every platform so every open
/// face asks one question and the Windows faces add the
/// [`crate::fd::controlling_terminal_missing`] gate on top.
pub fn is_controlling_terminal_device(path: &str) -> bool {
    path.replace('\\', "/") == "/dev/tty"
}

/// GNU redir.c opens `/dev/stdin`/`/dev/stdout`/`/dev/stderr`,
/// `/dev/fd/N`, and `/proc/self/fd/N` through the OS's fd-alias device
/// files, which the kernel resolves to a dup of fd N — behaviorally
/// the same as `>&N`/`<&N`. Windows has no such filesystem, so the
/// names are recognized here and flow through the fd-dup machinery
/// (niubash#118: `>> /dev/stdout` used to land on the CONOUT$ device
/// path and fail with Permission denied).
pub fn fd_alias_target(target: &str) -> Option<u32> {
    match target {
        "/dev/stdin" => return Some(0),
        "/dev/stdout" => return Some(1),
        "/dev/stderr" => return Some(2),
        _ => {}
    }
    let fd = target
        .strip_prefix("/dev/fd/")
        .or_else(|| target.strip_prefix("/proc/self/fd/"))
        .or_else(|| own_pid_fd_tail(target))?;
    canonical_fd_number(fd)
}

/// The numeric-pid spelling of the shell's OWN fd directory
/// (rubash#1974): `/proc/<pid>/fd/N` with pid == this process. GNU
/// resolves it through procfs exactly like `/proc/self/fd/N` — the
/// kernel serves the directory under both names — so the registry
/// judges it here, once, instead of leaving each consumer to grow a
/// private pid rewrite (the operand face in dev_fd_operands carried
/// the only copy, and the redirect/test faces classified the spelling
/// as a plain filesystem path). Foreign pids stay Filesystem: dup'ing
/// another process's descriptors is a different mechanism than an
/// alias of the shell's own table. The pid field is canonical decimal
/// for the same reason the fd field is (procfs serves only canonical
/// pid directory names).
fn own_pid_fd_tail(target: &str) -> Option<&str> {
    let rest = target.strip_prefix("/proc/")?;
    let (pid, tail) = rest.split_once("/fd/")?;
    if canonical_fd_number(pid)? != std::process::id() {
        return None;
    }
    Some(tail)
}

/// The registry's numeric field is canonical decimal — exactly the
/// spelling set the kernel's fd-alias names use: ASCII digits only, no
/// sign, no whitespace, and no leading zero ("0" itself excepted).
///
/// GNU anchor: on the oracle platform (Linux) bash is built with
/// HAVE_DEV_FD, so `_redir_special_filenames` (redir.c:601) does not
/// intercept `/dev/fd/N` and the literal open decides — procfs serves
/// only canonical names, so `/dev/fd/00`, `/dev/fd/03`, `/dev/fd/007`,
/// `/proc/self/fd/00` fail ENOENT on every face (cat, redirect,
/// `test -r`, `source`; issue rubash#1973 oracle probes, bash
/// 5.3.20). The no-dev-fd fallback (`redir.c:630 redir_special_open`,
/// `all_digits` general.c:233) likewise never parses a sign.
fn canonical_fd_number(fd: &str) -> Option<u32> {
    if !fd.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    if fd.len() > 1 && fd.starts_with('0') {
        return None;
    }
    fd.parse::<u32>().ok()
}

/// The registry's entry for the synthetic-/proc class: the file's
/// generated bytes, or `None` when `target` is not a synthetic /proc
/// file. The generator lives in [`crate::proc_vfs`] (the Windows-only
/// simulation; off Windows it answers `None` and the path falls
/// through to the real filesystem). Each call generates a fresh
/// snapshot, matching procfs semantics.
pub fn synthetic_proc_content(target: &str) -> Option<Vec<u8>> {
    crate::proc_vfs::proc_file_content(target)
}

/// The registry's exact-spelling face for the spawn-boundary operand
/// materialization (rubash#1905, widened by rubash#4473): the temp-name
/// label when `target` is a /proc spelling a child without its own
/// /proc layer can be handed as a snapshot — top-level files, per-pid
/// content files (including `self`, anchored by the simulation to the
/// shell's own process), `/proc/net/dev`, and the enumerable
/// directories (`/proc`, `/proc/net`, `/proc/self`, a live
/// `/proc/<pid>`) — else None. Link entries, fd tails, dead pids and
/// non-canonical shapes answer None: the child keeps the literal word
/// and fails loudly there. Crate-internal: the host faces have no
/// consumer for this judgment, so the public API (and its ledger) does
/// not grow.
pub(crate) fn synthetic_proc_operand_label(target: &str) -> Option<String> {
    crate::proc_vfs::proc_operand_plan_label(target)
}

/// The snapshot plan behind [`synthetic_proc_operand_label`]: the file
/// bytes or directory population the operand pass writes at the spawn
/// boundary. Fresh snapshots per call, matching procfs read-time
/// generation. None when the generator declines a spelling the label
/// face admitted (liveness lost mid-pass) or off Windows — the caller
/// keeps the literal word.
pub(crate) fn synthetic_proc_operand_plan(
    target: &str,
) -> Option<crate::proc_vfs::ProcOperandPlan> {
    crate::proc_vfs::proc_operand_plan(target)
}

/// Whether a write-direction open of a synthetic /proc content entry
/// succeeds on the real procfs entry (rubash#1935): `Some(false)` for
/// the 0444 class (the open itself fails EACCES), `Some(true)` for
/// the 0644 per-pid class (the open succeeds; writes fail later),
/// `None` when `target` is not synthetic content. The simulation
/// behind the class is Windows-only, like [`synthetic_proc_content`].
pub(crate) fn synthetic_proc_write_allowed(target: &str) -> Option<bool> {
    crate::proc_vfs::proc_content_write_allowed(target)
}

/// The registry's classification query for the synthetic-link class:
/// whether `target` names a synthetic /proc link entry whose process
/// is alive. Resolution to the target path is a separate question
/// (`proc_vfs::proc_link_target`) because one entry
/// (`/proc/self/cwd`) resolves through the caller's session state,
/// which classification must not need.
pub fn is_synthetic_link_path(target: &str) -> bool {
    crate::proc_vfs::proc_is_link_path(target)
}

/// Resolve a synthetic-link path to its target (rubash#1900): both
/// spellings — the OS-native one for opens/metadata and the
/// shell-namespace display one for readlink-style answers. The
/// caller supplies the session cwd's forms for the self/cwd entry
/// and the payload root's forms for the root entry (niubash#758).
/// None when the path is not a live synthetic link or its target
/// cannot be resolved (dead pid, protected process).
pub fn synthetic_link_target(
    target: &str,
    self_cwd: Option<&crate::proc_vfs::ProcSelfCwd>,
    self_root: Option<&crate::proc_vfs::ProcSelfRoot>,
) -> Option<crate::proc_vfs::ProcLinkTarget> {
    if !is_synthetic_link_path(target) {
        return None;
    }
    crate::proc_vfs::proc_link_target(target, self_cwd, self_root)
}

/// The registry's enumeration face for synthetic /proc directories:
/// the entry names of `/proc`, `/proc/self`, or a live `/proc/<pid>`,
/// from the one enumeration source in [`crate::proc_vfs`]. Glob and
/// (later) completion ask here so the names a user can complete are
/// exactly the names the content and link faces serve.
pub fn synthetic_proc_dir_entries(target: &str) -> Option<Vec<String>> {
    crate::proc_vfs::proc_dir_entries(target)
}

/// The fd-fed sibling of [`synthetic_proc_dir_entries`]: identical,
/// except that the fd directory of the shell's OWN process
/// (`/proc/self/fd`, `/proc/<own-pid>/fd`) enumerates the caller-fed
/// live fd numbers. The generator holds no fd table — the numbers are
/// session state, fed by the consumer exactly like the caller-fed cwd
/// and root forms of [`crate::proc_vfs::proc_link_target`]
/// (niubash#1147: without this face `compgen -G '/proc/$BASHPID/fd/*'`
/// enumerated nothing, which steered ble.sh into a fatal fallback).
/// Foreign pids' fd directories stay unenumerable here, matching the
/// existence face's stated limit in `proc_unary_facts`.
pub(crate) fn synthetic_proc_dir_entries_with_fds(
    target: &str,
    open_fds: &[u32],
) -> Option<Vec<String>> {
    if let Some(entries) = crate::proc_vfs::proc_dir_entries_with_fds(target, open_fds) {
        return Some(entries);
    }
    #[cfg(windows)]
    {
        let trimmed = target.strip_suffix('/').unwrap_or(target);
        if trimmed == "/dev/fd" {
            return Some(open_fds.iter().map(|fd| fd.to_string()).collect());
        }
        if let Some(entries) = synthetic_dev_dir_entries_for_target(target) {
            return Some(entries);
        }
    }
    None
}

/// Enumerate the virtual `/dev` directory body (rubash#4744) from the
/// registry's single [`special_dev_entries`] table. Folds backslashes,
/// collapses 3+ leading forward slashes (preserving exact `//dev` UNC),
/// and strips trailing slashes so `/dev`, `/dev/`, and `///dev/` resolve
/// identically. Callers gate simulation to Windows.
pub(crate) fn synthetic_dev_dir_entries_for_target(target: &str) -> Option<Vec<String>> {
    if target.starts_with("\\") {
        return None;
    }
    let normalized =
        crate::executor::path::collapse_posix_leading_slashes(&target.replace('\\', "/"), false);
    if normalized.trim_end_matches('/') == "/dev" {
        Some(
            special_dev_entries()
                .iter()
                .map(|(name, _)| (*name).to_string())
                .collect(),
        )
    } else {
        None
    }
}

/// Whether `target` names an fd DIRECTORY itself (not a leaf):
/// `/dev/fd`, `/proc/self/fd`, or the shell's own-pid spelling
/// `/proc/<pid>/fd`, each with an optional trailing slash. The leaf
/// judgment is [`fd_alias_target`]'s; this is its directory twin, for
/// consumers that materialize or enumerate the directory as a whole
/// (niubash#1147).
pub(crate) fn is_fd_directory_spelling(target: &str) -> bool {
    let trimmed = target.strip_suffix('/').unwrap_or(target);
    if trimmed == "/dev/fd" || trimmed == "/proc/self/fd" {
        return true;
    }
    let Some(rest) = trimmed.strip_prefix("/proc/") else {
        return false;
    };
    let Some(pid) = rest.strip_suffix("/fd") else {
        return false;
    };
    canonical_fd_number(pid) == Some(std::process::id())
}

/// The listable children of the shell-namespace `/dev` directory:
/// `(name, is_prefix_dir)`. Interactive completion lists exactly
/// these names under a `/dev/` prefix (niubash#627, vfs audit §6.4),
/// so the static completion tier can never promise a spelling the
/// open points do not serve, nor hide one they do.
///
/// Leaf entries are the spellings that classify as a device or fd
/// alias (`/dev/null`, `/dev/stdin`, `/dev/stdout`, `/dev/stderr`).
/// Prefix-dir entries are families whose children are NOT a fixed
/// name set: `fd` (children are the session's live fd numbers — the
/// dynamic tier, enumerated from the fd table itself, never from
/// this list), and `tcp`/`udp` (children are free-text host/port
/// pairs; the dir itself is listed as the guide form, and nothing
/// completes past it — GNU has no hostname completion there).
///
/// Spellings the registry does not classify are deliberately absent:
/// to the open points they are plain filesystem paths (the enclave's
/// real directory serves them), so listing them here would invent a
/// simulation the engine does not perform. `/dev/zero` and
/// `/dev/full` joined the registry with the audit-D5 simulation
/// (rubash#1898), so they are listed here in the same change, as the
/// consistency pin below requires. `/dev/random` and `/dev/urandom`
/// joined the same way with the niubash#758 completeness wave, and
/// `/dev/tty` with the rubash#4470 controlling-terminal gate — its
/// open faces now answer every spelling (ENXIO without a controlling
/// terminal, the console device with one), so hiding the name would
/// hide a served family.
pub fn special_dev_entries() -> &'static [(&'static str, bool)] {
    &[
        ("null", false),
        ("zero", false),
        ("full", false),
        ("random", false),
        ("urandom", false),
        ("tty", false),
        ("stdin", false),
        ("stdout", false),
        ("stderr", false),
        ("fd", true),
        ("tcp", true),
        ("udp", true),
    ]
}

#[cfg(test)]
mod tests;
