//! Materialize `/dev/std*` / `/dev/fd/N` / `/proc/self/fd/N` operands into
//! concrete paths for external children.
//!
//! GNU passes these words through literally (execute_cmd.c shell_execve
//! hands argv to execve unchanged); the child resolves them because POSIX
//! systems expose /dev/fd/N as an alias for descriptor N. Windows has no
//! such OS-level contract, so the literal only works when the child's own
//! emulation understands the inherited handle — MSYS2 tools cannot reopen
//! a foreign anonymous pipe through /proc/self/fd, which is why
//! `printf | cat /dev/stdin` hung. The equivalent of dup(N) here is a
//! concrete path: a bound file endpoint yields its real path, buffered
//! input is drained into a temp file, and a write-only std
//! endpoint becomes a temp file whose bytes flush into the endpoint after
//! the child exits. A live stream that IS the child's own fd 0 (a device
//! redirect, the incoming pipeline feed) is never drained either
//! (`DevOperandStdin::OwnStream`): the word stays literal and the child
//! resolves it against the descriptor it already owns, because draining
//! an unbounded device is the niubash#1497 hang one level up. The one
//! exception is a pipeline-feed consumer whose class has no layer to
//! resolve the literal (see `consumer_resolves_dev_stdin`): it receives
//! a bounded spool of the feed instead (`DevOperandStdin::Spooled`) —
//! the path delivery every consumer used to get, with the drain capped
//! so an unbounded producer fails the stage instead of hanging it. The
//! inherited process stdin is likewise never drained (niubash#1147):
//! a file stdin hands over its reopen path,
//! and a pipe/console stdin declines, because draining the live handle
//! reads to an EOF a held-open writer never delivers — the spawn wedged
//! before the child existed. The fd DIRECTORY as an operand
//! (`/proc/self/fd` and its twins) materializes as a snapshot directory
//! holding one entry per open fd.

use std::collections::HashMap;
use std::hash::BuildHasher;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
#[cfg(windows)]
use std::sync::{atomic::AtomicBool, Arc};

use super::fd_table::{FdReadEndpoint, FdWriteEndpoint, FileFd};
use super::Executor;
use super::{is_closed_redirect_target, redirect_target_fd, FUNCTION_STDIN, FUNCTION_STDIN_OFFSET};
use crate::parser::{CommandNode, Redirect, RedirectKind};

/// How the child's fd 0 is wired when it does not come from the fd table
/// (pipeline stages receive a buffered payload or own a live stream).
pub(in crate::executor) enum DevOperandStdin {
    FdTable,
    /// fd 0 is this buffered payload (sequential pipeline stage input);
    /// consumed by the first fd-0 operand, like GNU's shared offset.
    Payload(Vec<u8>),
    /// fd 0 is a real file the caller already opened for the child.
    Path(PathBuf),
    /// fd 0 is a live stream the spawn site wires as the child's own
    /// descriptor (a device redirect, the incoming pipeline feed). The
    /// operand word stays literal: the child resolves `/dev/stdin`
    /// against the fd 0 it already owns — the same stream the GNU child
    /// reads, since shell_execve passes argv unchanged. The stream is
    /// never drained into a temp file: draining an unbounded device is
    /// the niubash#1497 hang one level up, and a child with no layer to
    /// resolve the literal fails loudly at open instead of hanging
    /// the shell.
    #[cfg_attr(not(windows), allow(dead_code))]
    OwnStream,
    /// fd 0 is a live stream the spawn site spooled into this temp
    /// file under `PIPELINE_FEED_SPOOL_CAP` (the pipeline-feed arm for
    /// a consumer whose class cannot resolve the literal — see
    /// `consumer_resolves_dev_stdin`). The operand rewrites to the
    /// temp path, the delivery the retired Reader arm gave finite
    /// feeds; the materialization record removes the temp with the
    /// other operand temps.
    #[cfg_attr(not(windows), allow(dead_code))]
    Spooled(PathBuf),
}

/// How the child's fd 1 is wired when it does not come from the fd table.
pub(in crate::executor) enum DevOperandStdout {
    FdTable,
    /// fd 1 is a real file the caller already opened for the child.
    Path(PathBuf),
    /// A duplicate of the pipeline writer handed to the child as fd 1;
    /// the operand temp flushes into it after the child exits.
    #[cfg_attr(not(windows), allow(dead_code))]
    PipeWriter(crate::fd::HANDLE),
    /// The caller captures fd 1; flushed operand bytes are handed back.
    Capture,
}

/// rubash#2473: the machine-level proof key that re-arms the #1903
/// fifo-marker rendezvous for procsub argv operands (see
/// `procsub_operand_delivery`). "1" asserts the installed WinuxCmd
/// runtime bridges `!<fifo>` markers on its applet operand READ path —
/// WinuxCmd 1.1.20 does not (paste/wc/od/comm read the 7 marker bytes
/// plainly; their own `od` does not rendezvous with their own `mkfifo`
/// marker — unixwin/WinuxCmd#1493), so the default is the byte-correct
/// drain for every consumer.
#[cfg_attr(not(windows), allow(dead_code))]
const PROCSUB_FIFO_MARKER_PROOF_ENV: &str = "RUBASH_PROCSUB_FIFO_MARKER";

enum DevOperandFlush {
    Stdout,
    Stderr,
    /// A borrowed endpoint handle (coproc stdin); written but not closed.
    Handle(crate::fd::HANDLE),
    /// A dup'd pipeline writer owned by this record; written then closed
    /// so the downstream stage sees EOF.
    OwnedHandle(crate::fd::HANDLE),
    Capture,
    /// rubash#2385: a complementary channel end — the operand temp's
    /// bytes append to the shared queue at finish, the same deferred
    /// delivery the Stdout/Stderr arms give their streams.
    Channel(crate::executor::fd_table::PipeChannelEnd),
}

/// Deferred work from operand materialization: GNU's dup shares the fd's
/// offset, so reads by the child must advance the parent's endpoint —
/// modelled by consuming the fd after the child exits. Temp files are
/// removed and owned handles closed either way (Drop).
///
/// rubash#2602: the deferred finish itself is RAII. The record is born
/// armed; dropping it performs the finish (flush the self-contained
/// flush arms, consume the recorded donor endpoints) unless the finish
/// already ran through `finish_dev_fd_operands` or the record was
/// disarmed because no child ever ran. Call sites therefore cannot
/// skip the finish with an early `?` return — the class the manual
/// per-site bookkeeping kept reopening (five skip windows in the
/// concurrent pipeline loop alone).
#[derive(Default)]
pub(in crate::executor) struct DevOperandMaterialization {
    temps: Vec<PathBuf>,
    /// Windows procsub FIFO pump ownership. Each pump carries a
    /// cancellation token tied to this materialization's lifetime; Drop
    /// cancels and reclaims the helper instead of leaving a thread parked
    /// in a FIFO write-open forever when no marker-aware consumer arrives
    /// (rubash#4211).
    #[cfg(windows)]
    procsub_fifo_pumps: Vec<ProcsubFifoPump>,
    /// Snapshot directories (the fd-directory operand, niubash#1147):
    /// removed recursively when the record drops, like the temps.
    dirs: Vec<PathBuf>,
    consume_fds: Vec<u32>,
    /// rubash#2602: clones of the read endpoints `consume_fds` names,
    /// recorded at the same sites. The explicit finish resolves the
    /// donors through the live table; the Drop finish has no Executor,
    /// so it settles through these clones — the table's entries hold
    /// the same Rc endpoints, so advancing a clone's shared cursor /
    /// handle is the table-visible effect (`FdReadEndpoint::
    /// consume_deferred`, the same match `consume_all_text` runs).
    consume_endpoints: Vec<(u32, FdReadEndpoint)>,
    flushes: Vec<(PathBuf, DevOperandFlush)>,
    /// rubash#2602: the deferred finish has been performed (explicit
    /// finish) or deliberately suppressed (disarm — no child ran).
    /// Drop finishes only while this is false.
    settled: bool,
    /// Unix: parent-held pipe read ends to pin at their `/dev/fd/N` numbers
    /// in the child between fork and exec (see materialize_dev_fd_operands).
    /// Closed when the record drops, like GNU closing the parent's pipe end
    /// once the forked child owns its copy.
    #[cfg(unix)]
    pub(in crate::executor) unix_fd_attach: Vec<(u32, std::os::fd::RawFd)>,
}

impl Drop for DevOperandMaterialization {
    fn drop(&mut self) {
        #[cfg(windows)]
        for pump in self.procsub_fifo_pumps.drain(..) {
            pump.cancel_and_reclaim(std::time::Duration::from_millis(250));
        }
        // rubash#2602: the deferred finish runs first (its flush writes
        // land in the owned handles below before they close), then the
        // unconditional cleanup — the same division the explicit
        // finish + drop pair always had on the success path.
        if !self.settled {
            self.finish_on_drop();
        }
        for temp in &self.temps {
            let _ = std::fs::remove_file(temp);
        }
        for dir in &self.dirs {
            let _ = std::fs::remove_dir_all(dir);
        }
        for (_, target) in &self.flushes {
            if let DevOperandFlush::OwnedHandle(handle) = target {
                crate::fd::close_handle(*handle);
            }
        }
        #[cfg(unix)]
        for (_, source) in &self.unix_fd_attach {
            crate::fd::close_handle(*source);
        }
    }
}

impl DevOperandMaterialization {
    /// rubash#1497: deferred flushes copy buffered bytes back to the
    /// real target after the child exits — a process-replacing exec
    /// has no "after", so the spawn site must refuse exec replacement
    /// while any flush is pending.
    #[cfg(unix)]
    pub(in crate::executor) fn has_deferred_flushes(&self) -> bool {
        !self.flushes.is_empty()
    }

    /// rubash#2602: record a donor the child will read through this
    /// materialization. Both faces of the record are written together
    /// so they cannot drift: the fd number the explicit finish looks
    /// up in the live table, and the endpoint clone the Drop finish
    /// settles through.
    fn record_consume(&mut self, fd: u32, endpoint: &FdReadEndpoint) {
        self.consume_fds.push(fd);
        self.consume_endpoints.push((fd, endpoint.clone()));
    }

    /// rubash#2602: the Drop-side deferred finish — everything the
    /// finish owes that this record owns outright. Handle and channel
    /// flushes write their temp bytes; donor endpoints consume. Two
    /// arms are deliberately NOT settled here: `Capture` bytes belong
    /// to the caller's output assembly (the explicit finish returns
    /// them; on a drop path there is no caller left to hand them to),
    /// and the `Stdout`/`Stderr` flush destinations are the shell's
    /// LIVE fd-1/2 dispatch — capture generations resolve at finish
    /// time, so only `finish_dev_fd_operands` can route them. A record
    /// reaching Drop with those arms unsettled loses exactly what the
    /// pre-#2602 manual bookkeeping lost on the same abort paths (the
    /// temp is still removed below); every success path finishes
    /// explicitly and settles them.
    fn finish_on_drop(&mut self) {
        for (temp, target) in &self.flushes {
            let Ok(bytes) = std::fs::read(temp) else {
                continue;
            };
            if bytes.is_empty() {
                continue;
            }
            match target {
                DevOperandFlush::Handle(handle) | DevOperandFlush::OwnedHandle(handle) => {
                    let _ = crate::fd::write_all(*handle, &bytes);
                }
                DevOperandFlush::Channel(channel) => channel.append(&bytes),
                DevOperandFlush::Stdout | DevOperandFlush::Stderr | DevOperandFlush::Capture => {}
            }
        }
        for (_, endpoint) in &self.consume_endpoints {
            endpoint.consume_deferred();
        }
    }

    /// rubash#2602: declare that this record's operands were never
    /// consumed — the spawn produced no child, so there are no child
    /// reads for the donor advance to model and no child writes to
    /// flush. Drop then performs only the unconditional cleanup (temp
    /// removal, handle closes). Spawn sites that bail before a child
    /// exists call this on the failing stage's own record; records of
    /// stages that DID spawn stay armed and settle on drop.
    pub(in crate::executor) fn disarm_finish(&mut self) {
        self.settled = true;
    }

    /// rubash#2602: re-arm the deferred finish after `disarm_finish`.
    /// The sequential pipeline stage spawner materializes before a
    /// long setup span (process construction and stdio wiring precede
    /// the spawn) and disarms across it; once its child exists, the
    /// finish is owed again and this arms it.
    pub(in crate::executor) fn arm_finish(&mut self) {
        self.settled = false;
    }

    /// rubash#2589: drop the records for the std descriptors (0/1/2).
    /// For a caller whose std descriptors are its own OS plumbing
    /// (the Unix concurrent pipeline loop: fd 0 is the upstream pipe,
    /// fd 1 the capture/inherit wiring — real descriptors by the time
    /// the child spawns), a literal std operand resolves through the
    /// child's real descriptor, the kernel serving the spelling
    /// natively, and the shell's fd-table entries for 0/1/2 must NOT
    /// be consumed or re-pinned on the stage's behalf (entry 0 in
    /// particular is the enclosing context's binding, not the
    /// stage's).
    #[cfg(unix)]
    pub(in crate::executor) fn exclude_std_fd_records(&mut self) {
        self.consume_fds.retain(|fd| *fd > 2);
        self.consume_endpoints.retain(|(fd, _)| *fd > 2);
        #[cfg(unix)]
        self.unix_fd_attach.retain(|(fd, _)| *fd > 2);
    }
}

#[cfg(unix)]
/// Pin every recorded `/dev/fd/N` pipe read end at its own descriptor number
/// in the child between fork and exec (std Command pre_exec): the child then
/// resolves the literal argv word through the OS /dev/fd layer exactly as a
/// GNU-bash forked child does (execute_cmd.c hands argv to execve unchanged;
/// the descriptor's existence is the whole contract). Runs in the child —
/// dup2/close/fcntl only.
pub(in crate::executor) fn attach_unix_dev_fd_operands(
    process: &mut std::process::Command,
    m: &DevOperandMaterialization,
) {
    if m.unix_fd_attach.is_empty() {
        return;
    }
    use std::os::unix::process::CommandExt;
    let attach = m.unix_fd_attach.clone();
    unsafe {
        process.pre_exec(move || {
            for &(number, source) in attach.iter() {
                let number = number as libc::c_int;
                // A fresh pipe fd can land on the target number itself in
                // the parent; dup2(fd, fd) is a no-op that does NOT clear
                // FD_CLOEXEC, so exec would close the descriptor the argv
                // word names — clear the flag explicitly instead.
                if source == number {
                    let flags = libc::fcntl(source, libc::F_GETFD);
                    if flags < 0
                        || libc::fcntl(source, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0
                    {
                        return Err(std::io::Error::last_os_error());
                    }
                } else if libc::dup2(source, number) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
}

/// rubash#2484: park an attach source above every descriptor number
/// the spawn machinery can target, BEFORE the record crosses to the
/// spawn site. The recorded source is a raw descriptor number in THIS
/// process, and the child's pin pass (`pin_ambient_fds_in_child`,
/// registered ahead of the attach closure at every spawn site) dup2's
/// the shell's ambient bindings onto their fd numbers in the child
/// first. A source recorded at a number inside that range is
/// overwritten before the attach pass reads it — systematically the
/// bats_tee shape: the shell's fd 3 is virtual (no OS descriptor), so
/// a carrier handle opened in the parent lands on the parent's lowest
/// free number, 3, and the child's fd-3 pin (the stage pipe) clobbers
/// it; the attach then copies the PIPE onto the operand number and
/// the consumer writes into the pipe instead of the carrier.
/// F_DUPFD_CLOEXEC to the lowest free number above the fd table's
/// range makes the source unreachable by any pin target (pin targets
/// are fd-table numbers) and by pin staging (which only takes FREE
/// numbers, and this one is occupied). A failed park keeps the
/// original handle — the pre-#2484 behavior — rather than failing
/// the spawn.
#[cfg(unix)]
fn park_attach_source(handle: crate::fd::HANDLE, floor: libc::c_int) -> crate::fd::HANDLE {
    let parked = unsafe { libc::fcntl(handle as libc::c_int, libc::F_DUPFD_CLOEXEC, floor) };
    if parked >= 0 {
        crate::fd::close_handle(handle);
        parked as crate::fd::HANDLE
    } else {
        handle
    }
}

/// Whether `arg` is (or `KEY=` carries) a `/dev/std*` / `/dev/fd/N` /
/// `/proc/self/fd/N` operand naming `fd`.
pub(in crate::executor) fn dev_operand_targets_fd(arg: &str, fd: u32) -> bool {
    matches!(split_dev_operand(arg), Some((_, value)) if dev_operand_fd(value) == Some(fd))
}

/// The operand word-shape discipline shared by the operand passes
/// (the dev-fd pass here, the synthetic-/proc pass in proc_operands):
/// a word carries an operand when it IS the operand spelling, or when
/// it carries it after `=` under an option-looking key. `value_ok`
/// judges whether a (whole or post-`=`) word is the pass's operand
/// spelling.
pub(in crate::executor) fn split_keyed_operand(
    arg: &str,
    value_ok: impl Fn(&str) -> bool,
) -> Option<(&str, &str)> {
    if value_ok(arg) {
        return Some(("", arg));
    }
    // `dd of=/dev/stdout`, `tar --file=/dev/stdin` and similar carry the
    // operand after `=`. Option-looking keys (`--x`, lowercase dd-style
    // keys) rewrite; `FOO=/dev/stdin` environment assignments stay literal.
    let (key, value) = arg.split_once('=')?;
    if !value_ok(value) {
        return None;
    }
    if key.starts_with('-')
        || key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        let split = key.len() + 1;
        Some((&arg[..split], &arg[split..]))
    } else {
        None
    }
}

fn split_dev_operand(arg: &str) -> Option<(&str, &str)> {
    split_keyed_operand(arg, |value| dev_operand_fd(value).is_some())
}

/// The fd-DIRECTORY operand split (niubash#1147): same word-shape
/// discipline as the leaf split, judged by the registry's directory
/// spelling (`/dev/fd`, `/proc/self/fd`, the own-pid twin).
fn split_fd_dir_operand(arg: &str) -> Option<(&str, &str)> {
    split_keyed_operand(arg, |value| {
        crate::special_paths::is_fd_directory_spelling(value)
    })
}

/// Link `entry` at `target` for a snapshot directory entry, where the
/// platform lets an unprivileged caller create the link.
fn link_snapshot_entry(target: &Path, entry: &Path) -> bool {
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, entry).is_ok()
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(target, entry).is_ok()
    }
}

fn dev_operand_dir(m: &mut DevOperandMaterialization) -> Option<PathBuf> {
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "rubash-fddir-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&path).ok()?;
    m.dirs.push(path.clone());
    Some(path)
}

/// The descriptor a `/dev/std*` / `/dev/fd/N` / `/proc/self/fd/N` operand
/// names. `pub(in crate::executor)` so in-process file builtins (emulated
/// `cat`, `sed`, ...) can resolve the same names against the fd table —
/// they have no child descriptor table, so the endpoint itself is read.
///
/// The spelling judgment itself is the registry's
/// (`special_paths::fd_alias_target`): this face used to re-parse the
/// tail with `str::parse`, which also accepted `/dev/fd/+3` — a spelling
/// GNU rejects on every face (the open fails ENOENT) — so the two
/// answers drifted apart (redundancy audit R3/D1). The registry also
/// owns the own-pid spelling (rubash#1974: `/proc/<pid>/fd/N` with the
/// shell's own pid is the same alias, exactly as procfs serves it);
/// this face previously carried the only private copy of that rewrite.
/// Foreign pids stay plain filesystem paths.
pub(in crate::executor) fn dev_operand_fd(value: &str) -> Option<u32> {
    crate::special_paths::fd_alias_target(value)
}

/// The resolved content of a `/dev/fd/N`-family operand together with the
/// flag GNU cat.c needs: whether the operand lands on the same file the
/// command's fd 1 writes to ("input file is output file").
pub(in crate::executor) struct DevFdOperandRead {
    pub bytes: Vec<u8>,
    pub stdout_file: bool,
}

/// Whether two paths name the same file: device+inode identity
/// where the platform exposes it (hard links and symlink spellings
/// name the same file), else canonicalized-path equality (which
/// still resolves symlink and `.` spellings). An unreadable side
/// never matches.
#[cfg(unix)]
fn paths_name_same_file(first: &Path, second: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(first), std::fs::metadata(second)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

/// Whether two paths name the same file: device+inode identity
/// where the platform exposes it (hard links and symlink spellings
/// name the same file), else canonicalized-path equality (which
/// still resolves symlink and `.` spellings). An unreadable side
/// never matches.
#[cfg(not(unix))]
fn paths_name_same_file(first: &Path, second: &Path) -> bool {
    match (std::fs::canonicalize(first), std::fs::canonicalize(second)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// The redirect a command applies to descriptor `fd` — the ordered
/// `redirects` list carries every redirection (a `None` fd means the
/// kind's default descriptor), while `2>` is kept only in `redirect_err`.
/// The list wins on overlap because it preserves the do_redirections
/// left-to-right order the dedicated fields flatten.
fn command_redirect_for_fd(cmd: &CommandNode, fd: u32) -> Option<&Redirect> {
    cmd.redirects
        .iter()
        .rev()
        .find(|redirect| redirect.fd_var.is_none() && redirect_binds_fd(redirect, fd))
        .or(match fd {
            0 => cmd.redirect_in.as_deref(),
            1 => cmd.redirect_out.as_deref().or(cmd.append.as_deref()),
            2 => cmd
                .redirect_err
                .as_deref()
                .or(cmd.redirect_err_append.as_deref()),
            _ => None,
        })
}

/// Whether `redirect` binds descriptor `fd`: an explicit `N` matches
/// directly; `fd: None` means the kind's default (input-ish kinds bind
/// fd 0, output kinds fd 1, `&>`/`&>>` both fd 1 and fd 2).
fn redirect_binds_fd(redirect: &Redirect, fd: u32) -> bool {
    match redirect.fd {
        Some(n) => n == fd,
        None => match redirect.kind {
            RedirectKind::Input
            | RedirectKind::ReadWrite
            | RedirectKind::DuplicateInput
            | RedirectKind::CloseInput
            | RedirectKind::HereDoc
            | RedirectKind::HereString => fd == 0,
            RedirectKind::CombinedOutput | RedirectKind::CombinedAppend => fd == 1 || fd == 2,
            _ => fd == 1,
        },
    }
}

/// Input-side redirect kinds fail the operand lookup when their target is
/// missing (GNU aborts the command on the failed redirection); output
/// kinds create their target, so a missing file reads as empty.
fn redirect_input_kind(kind: &RedirectKind) -> bool {
    matches!(
        kind,
        RedirectKind::Input | RedirectKind::ReadWrite | RedirectKind::DuplicateInput
    )
}

fn dev_operand_temp_path() -> PathBuf {
    static SEQ: AtomicU32 = AtomicU32::new(0);
    std::env::temp_dir().join(format!(
        "rubash-devfd-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ))
}

fn dev_operand_temp(bytes: &[u8], m: &mut DevOperandMaterialization) -> Option<String> {
    let path = dev_operand_temp_path();
    std::fs::write(&path, bytes).ok()?;
    m.temps.push(path.clone());
    Some(path.to_string_lossy().into_owned())
}

/// rubash#5569: the cap on the pipeline-feed spool. The retired Reader
/// arm drained the incoming pipe without bound before the consumer
/// existed — the niubash#1497 hang for an unbounded producer. The
/// spool that replaces it (for a consumer with no layer to resolve
/// the literal `/dev/stdin`) streams through to the temp file and
/// stops at this cap: 8 MiB is far past any finite feed a
/// path-needing consumer is handed in practice (generated file
/// lists, captured tables), while an unbounded producer trips it
/// after a bounded slice instead of running toward an EOF that
/// never comes.
#[cfg_attr(not(windows), allow(dead_code))]
pub(in crate::executor) const PIPELINE_FEED_SPOOL_CAP: usize = 8 * 1024 * 1024;

/// Why a bounded feed spool produced no operand path.
#[derive(Debug)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(in crate::executor) enum SpoolFeedError {
    /// The feed ran past the cap: it is not a finite feed. The
    /// partial temp is removed rather than handed over — a truncated
    /// operand would be silent byte corruption, the one outcome
    /// worse than the stage failing loudly.
    Overflow,
    /// The temp file itself could not be created or written.
    Io(std::io::Error),
}

/// rubash#5569: spool a live stream handle into a temp file, bounded
/// by `cap` — the bounded successor of `drain_handle_to_temp` for the
/// pipeline-feed arm. Chunks stream through a fixed buffer (the feed
/// is never held in memory). The caller keeps ownership of `handle`
/// and of the returned path until the path is handed to a
/// `DevOperandStdin::Spooled`, whose materialization record removes
/// it with the other operand temps.
#[cfg_attr(not(windows), allow(dead_code))]
pub(in crate::executor) fn spool_handle_to_temp(
    handle: crate::fd::HANDLE,
    cap: usize,
) -> Result<PathBuf, SpoolFeedError> {
    use std::io::Write;
    let path = dev_operand_temp_path();
    let mut file = std::fs::File::create(&path).map_err(SpoolFeedError::Io)?;
    let mut total: usize = 0;
    let outcome = loop {
        match crate::fd::read_some(handle, 65536) {
            Ok(chunk) if chunk.is_empty() => break Ok(()),
            Ok(chunk) => {
                total = total.saturating_add(chunk.len());
                if total > cap {
                    break Err(SpoolFeedError::Overflow);
                }
                if let Err(error) = file.write_all(&chunk) {
                    break Err(SpoolFeedError::Io(error));
                }
            }
            // A read error ends the feed, as in drain_handle_to_temp:
            // a producer that died mid-feed leaves the bytes it sent.
            Err(_) => break Ok(()),
        }
    };
    match outcome {
        Ok(()) => Ok(path),
        Err(error) => {
            drop(file);
            let _ = std::fs::remove_file(&path);
            Err(error)
        }
    }
}

/// rubash#5569: whether a pipeline stage's consumer resolves a
/// literal `/dev/stdin` operand against the fd 0 it inherits, so the
/// incoming feed may stay that literal stream
/// (`DevOperandStdin::OwnStream`). The class is the composition of
/// the two existing child-class policies, not a new axis:
///
/// - the WinuxCmd runtime class (`posix_aware_child`): its file
///   layer serves the /dev faces against the child's own
///   descriptors;
/// - the synthetic-/proc class (`child_resolves_synthetic_proc`):
///   MSYS2/Cygwin-hosted tools (their runtime serves /dev/stdin as
///   the alias of their own fd 0), scripts a POSIX-layer shell
///   interprets (the interpreter owns the namespace), and namespace
///   bridges (the argv is interpreted in another namespace entirely,
///   where a local temp path would name nothing).
///
/// Every other consumer — a native program with no such layer —
/// cannot open the literal at all and takes the bounded spool
/// instead; a wrong verdict in that direction costs the streaming
/// shape, never bytes. Off Windows the question is empty (the
/// kernel serves the spelling to every child), so the answer is
/// true and the Windows spawner's spool arm stays inert there.
#[cfg_attr(not(windows), allow(dead_code))]
pub(in crate::executor) fn consumer_resolves_dev_stdin<S: BuildHasher>(
    program: &Path,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    #[cfg(windows)]
    {
        super::path::posix_aware_child(program, env_vars)
            || super::path::child_resolves_synthetic_proc(program)
    }
    #[cfg(not(windows))]
    {
        let _ = program;
        let _ = env_vars;
        true
    }
}

fn drain_handle_to_temp(
    handle: crate::fd::HANDLE,
    m: &mut DevOperandMaterialization,
) -> Option<String> {
    let mut bytes = Vec::new();
    loop {
        match crate::fd::read_some(handle, 65536) {
            Ok(chunk) if chunk.is_empty() => break,
            Ok(chunk) => bytes.extend_from_slice(&chunk),
            Err(_) => break,
        }
    }
    dev_operand_temp(&bytes, m)
}

/// How a procsub read end delivered to an external child as an argv word
/// reaches that child (rubash#2225 gate on the #1959 rendezvous).
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ProcsubOperandDelivery {
    /// The #1903 fifo-marker rendezvous: the word names an on-disk
    /// `!<fifo>` marker and the child bridges it to the live pipe.
    /// Streaming — but only a consumer whose own runtime bridges
    /// markers ever sees the producer's bytes through it.
    FifoMarker,
    /// The parent drains the producer into a temp file before spawn
    /// (the pre-#2156 general shape). Byte-correct for every consumer;
    /// the consumer starts only after the producer exits.
    DrainToTemp,
}

/// rubash#2225: choose the delivery for a procsub argv operand from the
/// CONSUMER's class. #2156 sent every argv-word procsub through the
/// fifo-marker rendezvous; a consumer that is not marker-aware (Windows'
/// own findstr.exe is the niu#720/#723 shape) opens the marker path with
/// a plain CreateFile and reads the 7 marker bytes instead of the
/// producer's stream — GNU subst.c:6362 process_substitute names a live
/// pipe whose bytes ANY consumer opening the name must receive, so
/// streaming may never change the bytes a non-aware consumer reads.
///
/// rubash#2473: the aware CLASS is no longer PROOF of bridging. Every
/// `<(...)` occurrence is its own substitution — expand_word_internal
/// calls process_substitute per occurrence (subst.c:11364-11385), each
/// with its own pipe (subst.c:6381) under its own /dev/fd name
/// (move_to_high_fd + make_dev_fd_filename, subst.c:6392-6394) — and the
/// contract for every one of them is the same: whatever consumer opens
/// the name receives the producer's bytes. Identity-based awareness
/// ("the binary IS the WinuxCmd runtime") predicted that the runtime's
/// applet reads bridge `!<fifo>` markers; measured against WinuxCmd
/// 1.1.20 the prediction is false on the READ side for the applets that
/// matter (`paste <(echo 1) <(echo x)` printed `!<fifo>\t!<fifo>`;
/// `wc -c <(printf hello)` counted the 7 marker bytes; od/comm the
/// same), and WinuxCmd's own runtime does not rendezvous with its own
/// mkfifo marker (its `od` reads the marker bytes plainly while the
/// writer blocks in the pipe open). A wrong prediction here is silent
/// byte corruption in the operand, so the marker rendezvous now
/// requires an explicit machine-level proof: `RUBASH_PROCSUB_FIFO_MARKER=1`
/// asserts "the installed WinuxCmd runtime bridges `!<fifo>` markers on
/// its applet operand read path" (the WinuxCmd-side read-open gap is
/// unixwin/WinuxCmd#1493; a version probe can replace the manual key
/// once a bridging release exists). Without the key every consumer —
/// including the WinuxCmd class — takes the byte-correct drain; the
/// failure direction costs the #1959 streaming win, never bytes,
/// exactly the #2225 safe direction.
#[cfg_attr(not(windows), allow(dead_code))]
fn procsub_operand_delivery<S: BuildHasher>(
    consumer_program: Option<&Path>,
    env_vars: &HashMap<String, String, S>,
) -> ProcsubOperandDelivery {
    #[cfg(windows)]
    {
        if env_vars.get(PROCSUB_FIFO_MARKER_PROOF_ENV) == Some(&"1".to_string()) {
            if let Some(program) = consumer_program {
                if super::path::winuxcmd_fifo_marker_aware(program, env_vars) {
                    return ProcsubOperandDelivery::FifoMarker;
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = consumer_program;
        let _ = env_vars;
    }
    ProcsubOperandDelivery::DrainToTemp
}

/// rubash#1959: the Windows rendezvous for a procsub read end delivered
/// as an argv word to an external child (`head -1 <(body)`, `$(cat
/// <(body))`, and the pipeline word form alike — every spawn site funnels
/// through `dev_fd_table_operand`). The anonymous pipe's read end has no
/// openable path and the child cannot inherit numbered handles into argv
/// names, so the face used to drain the producer to EOF into a temp file
/// before spawn — the consumer started only after the producer exited.
/// GNU's contract (subst.c:6362 process_substitute) is a live pipe under
/// the operand name: the child reads while the producer still runs.
///
/// The endpoint is the #1903 WinuxCmd FIFO marker rendezvous (the same
/// design piece the issue names): the argv word carries a path to an
/// on-disk `!<fifo>` marker whose reader opens bridge to a deterministic
/// named pipe. The external child's own runtime (WinuxCmd
/// file_io.cppm open_binary_file → open_fifo_read_handle) creates the
/// INBOUND server for the marker and blocks in ConnectNamedPipe; the
/// pump thread below is the WRITER client (`open_winuxcmd_fifo_write`,
/// GNU's blocking O_WRONLY fifo open), copying the procsub read end
/// into the pipe byte-wise. A consumer that is not marker-aware reads
/// the 7 marker bytes — the same degradation every WinuxCmd fifo shows
/// a non-protocol consumer. rubash#2225: for procsub argv words that
/// degradation is NOT acceptable (GNU's contract is the producer's
/// bytes for any consumer), so this rendezvous is only reached when
/// `procsub_operand_delivery` has classified the consumer as
/// marker-aware; every other consumer takes the drain in
/// `dev_fd_table_operand` and never sees a marker path.
///
/// Ownership and lifetime: the pump owns a DuplicateHandle reference of
/// the read end, so fd-table cleanup after the child exits (consume's
/// seek-to-end, the command-scoped close of the procsub fd, FileFd drop)
/// cannot race its reads. Closing the writer client is the child's EOF;
/// a consumer gone early (GNU's SIGPIPE shape, `head -1`) fails the
/// pump's writes and tears the pump down, which breaks the producer's
/// pipe the same way. If no marker-aware reader opens the path while the
/// materialization is live, the pump parks in the write open and the
/// producer parks on its full pipe — the running-producer shape GNU leaves
/// behind for an unconsumed substitution; nothing in the parent blocks on
/// either. The materialization record owns the pump, though: dropping the
/// record signals cancellation and reclaims the helper, so an embedded
/// host cannot accumulate a thread parked in that open forever
/// (rubash#4211). The marker file itself is removed with the record
/// (after the child exits, like every operand temp).
#[cfg(windows)]
struct ProcsubFifoPump {
    cancel: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

#[cfg(windows)]
impl ProcsubFifoPump {
    /// Stop the pump and reclaim it when it observes cancellation. A pump
    /// parked in the FIFO write-open polls the token every 10ms; the copy
    /// loop checks it between chunks. If a kernel write is already blocked
    /// on a live consumer, dropping the handle here detaches rather than
    /// deadlocking shell cleanup — that shape means a consumer still owns
    /// the rendezvous, so the write remains semantically live and exits
    /// when that endpoint closes.
    fn cancel_and_reclaim(mut self, timeout: std::time::Duration) -> bool {
        self.cancel.store(true, Ordering::Release);
        let Some(handle) = self.handle.take() else {
            return true;
        };
        let deadline = std::time::Instant::now() + timeout;
        while !handle.is_finished() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        if handle.is_finished() {
            let _ = handle.join();
            true
        } else {
            false
        }
    }

    #[cfg(test)]
    fn is_finished(&self) -> bool {
        self.handle
            .as_ref()
            .is_some_and(std::thread::JoinHandle::is_finished)
    }
}

#[cfg(windows)]
impl Drop for ProcsubFifoPump {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

#[cfg(windows)]
fn spawn_procsub_fifo_pump(path: PathBuf, source: crate::fd::HANDLE) -> ProcsubFifoPump {
    let cancel = Arc::new(AtomicBool::new(false));
    let open_cancel = Arc::clone(&cancel);
    let copy_cancel = Arc::clone(&cancel);
    let handle = std::thread::spawn(move || {
        // Blocks until the child's reader creates the endpoint (and on
        // ERROR_PIPE_BUSY waits its slice) — no parent-side thread is
        // involved in that wait. The token is the materialization's close
        // channel: without it a consumer that never arrives parked this
        // helper forever (rubash#4211).
        if let Ok(sink) = crate::winuxcmd_fifo::open_winuxcmd_fifo_write(&path, &|| {
            open_cancel.load(Ordering::Acquire)
        }) {
            use std::os::windows::io::IntoRawHandle;
            let sink = sink.into_raw_handle() as crate::fd::HANDLE;
            loop {
                if copy_cancel.load(Ordering::Acquire) {
                    break;
                }
                match crate::fd::read_some(source, 65536) {
                    Ok(chunk) if chunk.is_empty() => break,
                    Ok(chunk) => {
                        if crate::fd::write_all(sink, &chunk).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            crate::fd::close_handle(sink);
        }
        crate::fd::close_handle(source);
    });
    ProcsubFifoPump {
        cancel,
        handle: Some(handle),
    }
}

#[cfg(windows)]
fn procsub_fifo_marker_operand(file: &FileFd, m: &mut DevOperandMaterialization) -> Option<String> {
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "rubash-procsub-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    if crate::winuxcmd_fifo::create_winuxcmd_fifo(&path, false).is_err() {
        return None;
    }
    let source = match crate::fd::duplicate_handle(file.handle) {
        Ok(source) => source,
        Err(_) => {
            let _ = std::fs::remove_file(&path);
            return None;
        }
    };
    let pump = spawn_procsub_fifo_pump(path.clone(), source);
    m.procsub_fifo_pumps.push(pump);
    m.temps.push(path.clone());
    Some(path.to_string_lossy().into_owned())
}

mod executor_ops;
mod read_ops;
#[cfg(test)]
mod tests;
