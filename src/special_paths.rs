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
mod tests {
    use super::*;

    /// The pre-registry judgments, restated from their original
    /// definitions, so the battery below proves the move changed no
    /// answer. (The net/null/alias bodies were copied verbatim into
    /// this module; this reference copy lives only in the test so a
    /// future edit to one side trips the comparison.)
    fn legacy_is_net(target: &str) -> bool {
        // Issue rubash#2359: the pre-registry body was the bare
        // prefix (`starts_with("/dev/tcp/")`), which claimed
        // host-only spellings GNU's pattern table does not match
        // (redir.c:611-612 vs redir_open's fall-through at
        // redir.c:725); the mirror carries the corrected
        // two-segment judgment so the battery keeps tripping on
        // drift.
        let rest = target
            .strip_prefix("/dev/tcp/")
            .or_else(|| target.strip_prefix("/dev/udp/"));
        match rest {
            Some(rest) => rest.contains('/'),
            None => false,
        }
    }

    fn legacy_is_null(path: &str) -> bool {
        let normalized = path.replace('\\', "/");
        normalized == "/dev/null" || (cfg!(windows) && normalized.eq_ignore_ascii_case("NUL"))
    }

    fn legacy_fd_alias(target: &str) -> Option<u32> {
        match target {
            "/dev/stdin" => return Some(0),
            "/dev/stdout" => return Some(1),
            "/dev/stderr" => return Some(2),
            _ => {}
        }
        let fd = target
            .strip_prefix("/dev/fd/")
            .or_else(|| target.strip_prefix("/proc/self/fd/"))
            // Issue rubash#1974: the registry also judges the shell's
            // own numeric-pid spelling; the mirror carries the same
            // arm so the battery keeps tripping on drift.
            .or_else(|| own_pid_fd_tail(target))?;
        // Issue rubash#1973: the pre-registry body also accepted
        // leading-zero spellings, which GNU rejects everywhere; the
        // mirror carries the corrected canonical judgment so the
        // battery below keeps tripping on any future drift.
        canonical_fd_number(fd)
    }

    fn expected_proc() -> SpecialPathClass {
        if cfg!(windows) {
            SpecialPathClass::SyntheticProc
        } else {
            SpecialPathClass::Filesystem
        }
    }

    fn expected_null_dos() -> SpecialPathClass {
        if cfg!(windows) {
            SpecialPathClass::NullDevice
        } else {
            SpecialPathClass::Filesystem
        }
    }

    fn expected_link() -> SpecialPathClass {
        if cfg!(windows) {
            SpecialPathClass::SyntheticLink
        } else {
            SpecialPathClass::Filesystem
        }
    }

    /// rubash#1917: the P1 /proc spellings classify into the classes
    /// the design (docs/design/proc-vfs-and-mkfifo.md §3.0) assigns
    /// them — content faces SyntheticProc, exe/cwd SyntheticLink, the
    /// fd spellings FdAlias on every platform — and off Windows every
    /// synthetic class is empty, so the spellings fall through to the
    /// real procfs as plain filesystem paths (the platform rule: the
    /// simulation must never shadow a real procfs). A dead pid's
    /// entries classify as filesystem paths on Windows too, so the
    /// failure is a loud ENOENT from the fs face, exactly like a
    /// vanished procfs directory.
    #[test]
    fn issue1917_proc_spelling_classification() {
        use SpecialPathClass::*;
        // Content faces (top-level + per-pid).
        for spelling in [
            "/proc/version",
            "/proc/meminfo",
            "/proc/self/status",
            "/proc/self/cmdline",
        ] {
            assert_eq!(
                classify_special_path(spelling),
                expected_proc(),
                "{spelling}"
            );
        }
        // Link faces.
        for spelling in ["/proc/self/exe", "/proc/self/cwd", "/proc/self/root"] {
            assert_eq!(
                classify_special_path(spelling),
                expected_link(),
                "{spelling}"
            );
        }
        // The fd face is an alias on every platform and wins over the
        // synthetic classes for its spellings.
        assert_eq!(
            classify_special_path("/proc/self/fd/0"),
            FdAlias(0),
            "fd alias wins over synthetic content"
        );
        // A pid that cannot exist: not synthetic anywhere.
        assert_eq!(
            classify_special_path("/proc/3141592653/status"),
            Filesystem,
            "dead-pid entries fall through loudly"
        );
    }

    #[test]
    fn classify_battery_matches_legacy_judgments() {
        use SpecialPathClass::*;
        let battery: &[(&str, SpecialPathClass)] = &[
            // Net (netopen spellings; the full two-segment shape
            // counts, either segment may be empty — rubash#2359,
            // GNU redir.c:611-612 pattern table).
            ("/dev/tcp/127.0.0.1/80", NetRedirect),
            ("/dev/udp/example.com/53", NetRedirect),
            ("/dev/tcp//80", NetRedirect),
            ("/dev/tcp/127.0.0.1/", NetRedirect),
            ("/dev/tcp/", Filesystem),
            ("/dev/tcp/127.0.0.1", Filesystem),
            ("/dev/udp/127.0.0.1", Filesystem),
            ("/dev/tcp", Filesystem),
            ("/dev/udp", Filesystem),
            ("/dev/tcpx/1", Filesystem),
            // Null device.
            ("/dev/null", NullDevice),
            ("\\dev\\null", NullDevice),
            ("NUL", expected_null_dos()),
            ("nul", expected_null_dos()),
            ("/dev/null/", Filesystem),
            ("x/dev/null", Filesystem),
            // Fd aliases.
            ("/dev/stdin", FdAlias(0)),
            ("/dev/stdout", FdAlias(1)),
            ("/dev/stderr", FdAlias(2)),
            ("/dev/fd/0", FdAlias(0)),
            ("/dev/fd/63", FdAlias(63)),
            ("/dev/fd/10", FdAlias(10)),
            ("/proc/self/fd/2", FdAlias(2)),
            // Issue rubash#1973: leading-zero fd spellings are NOT fd
            // aliases — GNU 5.3.20 rejects them on every face (the
            // oracle's procfs serves only canonical names), so they are
            // plain filesystem paths that fail ENOENT there.
            ("/dev/fd/00", Filesystem),
            ("/dev/fd/01", Filesystem),
            ("/dev/fd/03", Filesystem),
            ("/dev/fd/007", Filesystem),
            ("/dev/fd/000", Filesystem),
            ("/proc/self/fd/00", Filesystem),
            ("/proc/self/fd/03", Filesystem),
            // GNU also rejects signs on every face (redir.c:630
            // redir_special_open → all_digits); the registry has never
            // accepted them — kept pinned.
            ("/dev/fd/+3", Filesystem),
            ("/proc/self/fd/+3", Filesystem),
            ("/dev/fd/", Filesystem),
            ("/dev/fd/3x", Filesystem),
            ("/dev/fd/-1", Filesystem),
            ("/dev/fd/4294967296", Filesystem),
            ("/proc/self/fd/", Filesystem),
            ("/dev/fd", Filesystem),
            // Synthetic /proc (Windows-only class; off Windows the
            // same spellings are ordinary filesystem paths).
            ("/proc/meminfo", expected_proc()),
            ("/proc/cpuinfo", expected_proc()),
            ("/proc/self/cmdline", expected_proc()),
            ("/proc/self/status", expected_proc()),
            ("/proc/definitely-not-a-file", Filesystem),
            ("/proc/self/fd/abc", Filesystem),
            // Synthetic links (rubash#1900): the self spellings are
            // live by definition; a pid outside the allocatable range
            // is dead on every machine, so its entries fall through to
            // the filesystem and fail loudly there.
            ("/proc/self/exe", expected_link()),
            ("/proc/self/cwd", expected_link()),
            ("/proc/self/root", expected_link()),
            ("/proc/4294967294/exe", Filesystem),
            ("/proc/4294967294/cwd", Filesystem),
            ("/proc/4294967294/root", Filesystem),
            ("/proc/self/exe/child", Filesystem),
            ("/proc/self/status/child", Filesystem),
            // The one overlap family: the fd-alias reading wins over
            // the /proc reading on every platform.
            ("/proc/self/fd/0", FdAlias(0)),
            // Character devices (rubash#1898): /dev/zero and
            // /dev/full are registry classes on every platform —
            // the service faces build them where the OS has none.
            ("/dev/zero", ZeroDevice),
            ("/dev/full", FullDevice),
            ("\\dev\\zero", ZeroDevice),
            // Entropy devices (niubash#758): the same class of
            // always-present character device, one class for both
            // spellings.
            ("/dev/random", RandomDevice),
            ("/dev/urandom", RandomDevice),
            ("\\dev\\urandom", RandomDevice),
            ("/dev/randomx", Filesystem),
            // The controlling terminal (rubash#4470): the registry
            // class on every platform; the Windows faces gate the
            // mapped CON open on
            // fd::controlling_terminal_missing (ENXIO without a
            // controlling terminal — the shell's own test -t
            // judgment).
            ("/dev/tty", ControllingTerminal),
            ("\\dev\\tty", ControllingTerminal),
            ("/dev/ttyx", Filesystem),
            ("etc/hosts", Filesystem),
            ("/tmp/x", Filesystem),
            ("", Filesystem),
        ];
        for (target, expected) in battery {
            let class = classify_special_path(target);
            assert_eq!(class, *expected, "classify({target:?})");
            // Every per-class query must agree with the classification
            // and with the legacy judgment it replaced.
            assert_eq!(
                is_net_redirect_target(target),
                legacy_is_net(target),
                "net query drift for {target:?}"
            );
            assert_eq!(
                is_net_redirect_target(target),
                class == NetRedirect,
                "net query vs classify for {target:?}"
            );
            assert_eq!(
                is_shell_null_device(target),
                legacy_is_null(target),
                "null query drift for {target:?}"
            );
            assert_eq!(
                is_shell_null_device(target),
                class == NullDevice,
                "null query vs classify for {target:?}"
            );
            assert_eq!(
                is_zero_device(target),
                class == ZeroDevice,
                "zero query vs classify for {target:?}"
            );
            assert_eq!(
                is_full_device(target),
                class == FullDevice,
                "full query vs classify for {target:?}"
            );
            assert_eq!(
                is_random_device(target),
                class == RandomDevice,
                "random query vs classify for {target:?}"
            );
            assert_eq!(
                is_controlling_terminal_device(target),
                class == ControllingTerminal,
                "tty query vs classify for {target:?}"
            );
            assert_eq!(
                fd_alias_target(target),
                legacy_fd_alias(target),
                "alias query drift for {target:?}"
            );
            assert_eq!(
                fd_alias_target(target),
                match class {
                    FdAlias(fd) => Some(fd),
                    _ => None,
                },
                "alias query vs classify for {target:?}"
            );
            assert_eq!(
                synthetic_proc_content(target).is_some(),
                class == SyntheticProc,
                "proc query vs classify for {target:?}"
            );
            assert_eq!(
                is_synthetic_link_path(target),
                class == SyntheticLink,
                "link query vs classify for {target:?}"
            );
        }
    }

    /// Issue rubash#1973 regression pin: the leading-zero family fails
    /// fd-alias recognition spelling by spelling (GNU 5.3.20 oracle:
    /// cat ENOENT, redirect ENOENT, `test -r` false, `source` ENOENT —
    /// procfs serves only canonical names, so even an OPEN fd 3 does
    /// not make `/dev/fd/03` resolve), while "0" and the canonical
    /// multi-digit forms keep their FdAlias answers.
    #[test]
    fn issue1973_leading_zero_fd_spellings_are_not_aliases() {
        for spelling in [
            "/dev/fd/00",
            "/dev/fd/01",
            "/dev/fd/03",
            "/dev/fd/007",
            "/dev/fd/000",
            "/proc/self/fd/00",
            "/proc/self/fd/03",
            "/proc/self/fd/007",
        ] {
            assert_eq!(
                fd_alias_target(spelling),
                None,
                "leading-zero spelling must not be an fd alias: {spelling:?}"
            );
            assert_eq!(
                classify_special_path(spelling),
                SpecialPathClass::Filesystem,
                "leading-zero spelling must classify as filesystem: {spelling:?}"
            );
        }
        for (spelling, fd) in [
            ("/dev/fd/0", 0),
            ("/dev/fd/10", 10),
            ("/dev/fd/63", 63),
            ("/proc/self/fd/0", 0),
            ("/proc/self/fd/2", 2),
        ] {
            assert_eq!(
                fd_alias_target(spelling),
                Some(fd),
                "canonical spelling must stay an fd alias: {spelling:?}"
            );
        }
    }

    /// Issue rubash#1974 regression pin: the shell's own numeric-pid
    /// spelling `/proc/<pid>/fd/N` is an fd alias exactly like
    /// `/proc/self/fd/N` (GNU resolves both through procfs to the same
    /// descriptor), while a foreign pid's fd directory is NOT an alias
    /// of the shell's table and a non-canonical pid spelling names no
    /// procfs directory at all.
    #[test]
    fn issue1974_own_pid_fd_spellings_are_aliases() {
        let pid = std::process::id();
        for (spelling, fd) in [
            (format!("/proc/{pid}/fd/0"), 0),
            (format!("/proc/{pid}/fd/3"), 3),
            (format!("/proc/{pid}/fd/63"), 63),
        ] {
            assert_eq!(
                fd_alias_target(&spelling),
                Some(fd),
                "own-pid spelling must be an fd alias: {spelling:?}"
            );
            assert_eq!(
                classify_special_path(&spelling),
                SpecialPathClass::FdAlias(fd),
                "own-pid spelling must classify as fd alias: {spelling:?}"
            );
        }
        // Foreign pid (pid 1 can never be this test process in the
        // harness, and dup'ing a foreign process's fds is not the
        // alias mechanism).
        assert_eq!(fd_alias_target("/proc/1/fd/0"), None);
        assert_eq!(
            classify_special_path("/proc/1/fd/0"),
            SpecialPathClass::Filesystem
        );
        // Non-canonical pid and fd fields stay filesystem spellings.
        assert_eq!(fd_alias_target(&format!("/proc/{pid}/fd/03")), None);
        assert_eq!(fd_alias_target(&format!("/proc/0{pid}/fd/3")), None);
        assert_eq!(fd_alias_target("/proc/self/fd/3"), Some(3));
    }

    /// niubash#1147: the directory twin of the alias judgment — the
    /// fd directory itself, in its three spellings, with an optional
    /// trailing slash; leaves and foreign directories are not it.
    #[test]
    fn issue1147_fd_directory_spelling_verdicts() {
        let pid = std::process::id();
        for spelling in [
            "/dev/fd",
            "/dev/fd/",
            "/proc/self/fd",
            "/proc/self/fd/",
            &format!("/proc/{pid}/fd"),
            &format!("/proc/{pid}/fd/"),
        ] {
            assert!(
                is_fd_directory_spelling(spelling),
                "fd directory spelling missed: {spelling:?}"
            );
        }
        for spelling in [
            "/dev/fd/0",
            "/proc/self/fd/0",
            "/proc/self",
            "/proc/1/fd",
            "/dev/stdin",
            "/etc",
        ] {
            assert!(
                !is_fd_directory_spelling(spelling),
                "not an fd directory: {spelling:?}"
            );
        }
    }

    /// rubash#1900: resolution answers exactly for the link class —
    /// self/cwd passes the caller's session-cwd forms through
    /// untouched, and non-link spellings resolve to None.
    #[test]
    fn link_target_resolution_matches_classification() {
        if cfg!(windows) {
            let cwd = crate::proc_vfs::self_cwd_forms(std::path::Path::new("C:\\session"));
            let target = synthetic_link_target("/proc/self/cwd", Some(&cwd), None)
                .expect("self/cwd resolves through the session forms");
            assert_eq!(target.native, "C:\\session");
            assert_eq!(target.display, cwd.display);
            assert!(synthetic_link_target("/proc/self/exe", None, None).is_some());
        }
        assert!(synthetic_link_target("/proc/self/status", None, None).is_none());
        assert!(synthetic_link_target("/etc/passwd", None, None).is_none());
    }

    /// niubash#758: the registry face for the root link — it resolves
    /// through the caller's payload-root forms (and only with them),
    /// classifies exactly like its sibling links, and stays a plain
    /// filesystem spelling off Windows, where the real procfs serves
    /// it.
    #[test]
    fn issue758_root_link_registry_face() {
        if cfg!(windows) {
            let root = crate::proc_vfs::self_root_forms(std::path::Path::new("C:\\payload"));
            let target = synthetic_link_target("/proc/self/root", None, Some(&root))
                .expect("self/root resolves through the payload-root forms");
            assert_eq!(target.native, "C:\\payload");
            assert_eq!(target.display, "/");
            assert!(synthetic_link_target("/proc/self/root", None, None).is_none());
            assert_eq!(
                classify_special_path("/proc/self/root"),
                SpecialPathClass::SyntheticLink
            );
        } else {
            assert!(synthetic_link_target("/proc/self/root", None, None).is_none());
            assert_eq!(
                classify_special_path("/proc/self/root"),
                SpecialPathClass::Filesystem
            );
        }
    }

    /// niubash#627 (vfs audit §6.5): the listable /dev table must
    /// agree with the classification judgments in both directions —
    /// every listed name is special to the open points, and every
    /// /dev spelling family the registry treats as special is
    /// listed. Probed over the audit's known /dev vocabulary, so a
    /// future registry arm (a /dev/zero simulation, audit D5) trips
    /// this pin until the table is updated in the same change.
    #[test]
    fn special_dev_entries_match_classification() {
        fn family_is_special(name: &str) -> bool {
            classify_special_path(&format!("/dev/{name}")) != SpecialPathClass::Filesystem
                || matches!(
                    classify_special_path(&format!("/dev/{name}/0")),
                    SpecialPathClass::FdAlias(_)
                )
                || classify_special_path(&format!("/dev/{name}/example.invalid/80"))
                    == SpecialPathClass::NetRedirect
        }

        let listed: Vec<&str> = special_dev_entries()
            .iter()
            .map(|(name, _)| *name)
            .collect();
        for (name, is_dir) in special_dev_entries() {
            assert!(
                family_is_special(name),
                "listed /dev entry is not special: {name}"
            );
            if *is_dir {
                // A prefix dir's own spelling is a plain directory to
                // the open points; only its children are special.
                assert_eq!(
                    classify_special_path(&format!("/dev/{name}")),
                    SpecialPathClass::Filesystem,
                    "prefix dir spelling must stay Filesystem: {name}"
                );
            } else {
                assert_ne!(
                    classify_special_path(&format!("/dev/{name}")),
                    SpecialPathClass::Filesystem,
                    "leaf entry must classify as special: {name}"
                );
            }
        }
        for name in [
            "null", "zero", "full", "stdin", "stdout", "stderr", "fd", "tcp", "udp", "tty", "ptmx",
            "console", "random", "urandom",
        ] {
            assert_eq!(
                listed.contains(&name),
                family_is_special(name),
                "/dev table vs classification drift for {name}"
            );
        }
    }

    #[test]
    fn issue4744_synthetic_dev_dir_entries_matches_supported_surface() {
        let expected: Vec<String> = special_dev_entries()
            .iter()
            .map(|(name, _)| (*name).to_string())
            .collect();
        for spelling in ["/dev", "/dev/", "///dev", "////dev/"] {
            assert_eq!(
                synthetic_dev_dir_entries_for_target(spelling),
                Some(expected.clone()),
                "spelling={spelling}"
            );
        }
        // Double-slash UNC spelling must not be treated as virtual /dev.
        assert_eq!(synthetic_dev_dir_entries_for_target("//dev"), None);
        assert_eq!(synthetic_dev_dir_entries_for_target("/dev/null"), None);
    }
}
