//! Virtual file-descriptor state for shell-owned redirections.
//!
//! GNU Bash references: `redir.c`, `redir.h`, and `tests/vredir*.sub`.
//! Native Windows handles remain an executor/backend concern.

mod endpoints;
mod entries;
mod placement;
mod read_io;
use entries::FdEntries;

pub(crate) use endpoints::*;

#[cfg(test)]
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::executor::substitution_metadata::bytes_to_shell_text;

/// Keep EISDIR distinct until the consumer chooses its exit status.
/// The read builtin and cat share the diagnostic but not that status.
#[derive(Debug, Clone)]
pub(crate) enum FdReadError {
    Directory,
    BadDescriptor,
    Other(String),
}

impl From<std::io::Error> for FdReadError {
    fn from(error: std::io::Error) -> Self {
        if error.kind() == std::io::ErrorKind::IsADirectory {
            Self::Directory
        } else {
            Self::Other(crate::posix_errors::message(&error))
        }
    }
}

impl std::fmt::Display for FdReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Directory => "Is a directory",
            Self::BadDescriptor => "Bad file descriptor",
            Self::Other(message) => message,
        })
    }
}

#[derive(Debug, Clone)]
pub(crate) struct FdTable {
    pub(crate) entries: FdEntries,
    /// builtins/read.def read_timeout: while `read -t N` runs, handle-backed
    /// reads wait at most until this deadline for input. `None` means an
    /// unbounded read. Only the blocking endpoints (File/CoprocStdout)
    /// consult it; buffered text endpoints answer instantly.
    pub(crate) read_deadline: Option<std::time::Instant>,
    /// Set when a bounded read expired mid-record — GNU still assigns the
    /// partial input and returns 128+SIGALRM (read.def:539-562).
    pub(crate) read_timed_out: bool,
    /// Set when a record read exhausted its input before finding the
    /// delimiter — GNU read.def:949 `retval = eof ? EXECUTION_FAILURE :
    /// EXECUTION_SUCCESS` fails the builtin while still assigning the
    /// partial record.
    pub(crate) read_eof_no_delimiter: bool,
    /// The first hard read(2) failure since the
    /// current record read began (e.g. EISDIR "Is a directory" when the
    /// descriptor names a directory). GNU read.def:911 reports it as
    /// `read: <fd>: read error: <strerror>` and fails the builtin;
    /// treating it as plain EOF made `read x < dir` silent
    /// (rubash#1495). Cleared at the top of every record read.
    pub(crate) read_error: Option<FdReadError>,
    /// One-shot evidence that the coproc stdout pipe behind the current
    /// record read reached EOF (an empty read after the writer closed),
    /// keyed by the coproc pid in the endpoint. This is deliberately not
    /// read_eof_no_delimiter: a line that ends at its delimiter proves
    /// nothing about unread bytes still buffered behind it (rubash#2053).
    pub(crate) read_coproc_pipe_eof: Option<u32>,
    /// rubash#3944: the live `read`'s `-d` option word first raw byte
    /// (read.def:385), mirrored from the executor beside
    /// `read_delim_word_byte` when the read acquisition begins. The
    /// fd-table record scanners key their byte compare on it; serves
    /// outside a `read` (`select`) leave it `None`.
    pub(crate) read_delim_word_byte: Option<u8>,
    // Cache only seekability, never an offset. A weak reference distinguishes
    // descriptor reuse without keeping the previous file open.
    seekable_reader: std::rc::Weak<FileFd>,
    /// rubash#3232: `(handle, is_pipe, is_disk)` classified by the one
    /// fstat the `read` acquisition already paid for (the blocking-read
    /// probe). `read_file_bytes` consumes it for the same handle instead
    /// of statting again; the acquisition clears it on entry and exit, so
    /// it never outlives the read that took it.
    pub(crate) read_kind_hint: Option<(crate::fd::HANDLE, bool, bool)>,
    /// dup2 snapshots for `FdWriteEndpoint::Stdout` markers (rubash#223):
    /// `N>&1` hands fd N the stdout OBJECT fd 1 held at dup time — the
    /// active capture buffer's generation when one was active, or the real
    /// process stdout (`None`) when none was — so later nested captures
    /// rebinding fd 1 never move it. Absent entry = the live fd-1 alias
    /// (the substitution's own fd-1 marker). `write_fd_endpoint` and the
    /// ordered-output model resolve writes through it (rubash#223: inside
    /// `OUT="$(inner 2>&1 1>/dev/null)"` a `$(... 3>&1 1>&4)` body's
    /// stderr writes landed in the INNER capture instead of the outer).
    pub(crate) stdout_alias_generation: std::collections::HashMap<u32, Option<usize>>,
    /// rubash#3917: while the persistent `exec` redirect walk runs
    /// (execute_stdio_only_exec_redirect with place_persistent),
    /// file-backed installs are placed onto their logical kernel
    /// descriptor with dup2 — GNU redir.c:1017/:1120 — so
    /// /proc/$$/fd/N names the file even when the number was
    /// already occupied (an inherited pipe in CI). Scoped redirects
    /// never set this: a scoped dup2 would lose a foreign occupant
    /// the virtual table cannot restore (the scoped undo only
    /// replays the table, not the kernel descriptor). Off Unix the
    /// flag is inert (no kernel placement exists).
    pub(crate) kernel_place_persistent: bool,
    /// rubash#3930 (round 5): the persistent-close analogue of
    /// `kernel_place_persistent` — armed only by the `exec`
    /// wrapper (execute_stdio_only_exec_redirect) at true
    /// persistent scope, so a persistent `exec N<&-` / `N>&-`
    /// (or move-source) close of an adopted entry also closes
    /// the inherited kernel descriptor N (GNU redir.c:1239 case
    /// r_close_this, redir.c:1267 close_buffered_fd). Scoped
    /// closes, subshells and compound brackets never set this:
    /// the scope restore only replays the table, and a kernel
    /// close is irreversible — landing it there would corrupt
    /// the outer scope's descriptors. Off Unix the flag is inert
    /// (no kernel close exists).
    pub(crate) kernel_close_persistent: bool,
    /// rubash#3917: the placement undo log — GNU's undo list
    /// (redir.c add_undo_redirect) ported: before a placement dup2
    /// replaces a kernel descriptor, the displaced occupant is
    /// saved on a CLOEXEC duplicate so a caller that provisionally
    /// applied the redirects (execute_exec's option-parse scope,
    /// whose EX_BADUSAGE outcome undoes them — redir.c's
    /// exec_redirection_undo_list) can roll the kernel back with
    /// `rollback_placements`; a caller that keeps the installs
    /// calls `commit_placements`, which closes the saves. Entries
    /// are raw handles owned by THIS table instance: snapshots
    /// (saved_table) start with an empty log, so a snapshot's
    /// commit/rollback can never close the live table's saves.
    pub(crate) placement_undo: Vec<PlacementUndo>,
}

/// What `FdTable::lend_output` displaced.
pub(crate) struct LentOutput {
    fd: u32,
    prior: Option<FdEntry>,
    alias: Option<Option<usize>>,
}

impl FdTable {
    pub(crate) fn new() -> Self {
        let mut table = Self {
            entries: FdEntries::default(),
            read_deadline: None,
            read_timed_out: false,
            read_eof_no_delimiter: false,
            read_error: None,
            read_coproc_pipe_eof: None,
            read_delim_word_byte: None,
            read_kind_hint: None,
            seekable_reader: std::rc::Weak::new(),
            stdout_alias_generation: std::collections::HashMap::new(),
            kernel_place_persistent: false,
            kernel_close_persistent: false,
            placement_undo: Vec::new(),
        };
        table.entries.insert(
            0,
            FdEntry {
                read: Some(FdReadEndpoint::InheritedProcessStdin),
                write: None,
                closed: false,
                dynamic: false,
            },
        );
        table.entries.insert(
            1,
            FdEntry {
                read: None,
                write: Some(FdWriteEndpoint::Stdout),
                closed: false,
                dynamic: false,
            },
        );
        table.entries.insert(
            2,
            FdEntry {
                read: None,
                write: Some(FdWriteEndpoint::Stderr),
                closed: false,
                dynamic: false,
            },
        );
        // rubash#2476: a process BORN with fd 1 closed keeps it
        // closed in the table. GNU never reopens it: builtin output
        // fails at sh_chkwrite (builtins/common.c:319) and reports
        // `write error: Bad file descriptor` with status 1. The Rust
        // runtime reopens a closed standard fd as /dev/null before
        // main, so the live descriptor cannot answer this — the
        // at-exec capture in the fd layer can (crate::fd::
        // std_fd_closed_at_exec). A fd 1 genuinely redirected from
        // /dev/null was open at exec and keeps the Stdout endpoint.
        // Scoped to fd 1 here: fd 2's diagnostic routing has its
        // own inherited-state machinery, and a born-closed fd 2 is
        // observably identical (diagnostics are lost either way).
        // fd 0 is seeded immediately below (rubash#2503).
        if crate::fd::std_fd_closed_at_exec(1) {
            table.close(1);
        }
        // rubash#2503: fd 0 gets the same birth seed. The machinery
        // the #2476 scoping note set fd 0 aside for already
        // predicates on the closed bit (function_stdin_is_command_
        // source requires !is_closed(0)), and with the entry closed
        // the readers behave as GNU's do on the closed descriptor —
        // the faces an in-session `exec 0<&-` already produced:
        // read reports `read: 0: read error: Bad file descriptor`
        // (read.def:911) instead of a silent EOF, and the stdin
        // consumers surface the descriptor's EBADF instead of
        // reading the runtime's /dev/null stand-in.
        if crate::fd::std_fd_closed_at_exec(0) {
            table.close(0);
        }
        table
    }

    /// rubash#1557: adopt the descriptors the process inherited open
    /// (fd >= 3), snapshotted by `crate::fd::inherited_open_fds` at the
    /// top of Executor::new. GNU keeps no registry to consult — redir.c
    /// validates a dup source against the kernel itself
    /// (`fcntl (redirector, F_GETFD, 0) != -1`, redir.c:1160), so an
    /// inherited descriptor is simply usable (`rubash -c 'echo x >&3'
    /// 3>file`). The virtual table must therefore be seeded from kernel
    /// state: each inherited fd becomes a File endpoint over the
    /// executor's own duplicate of the descriptor (see
    /// `crate::fd::dup_adopted_fd`), the read/write arms following the
    /// F_GETFL access mode, both arms sharing ONE FileFd for O_RDWR (a
    /// single open file description — the offset is shared, as dup
    /// requires).
    ///
    /// Slots already claimed (the `__RUBASH_FD_*` respawn restore in
    /// init.rs runs first) keep their restored endpoints. A snapshotted
    /// fd is re-validated before adoption: a transient descriptor that
    /// has since closed is skipped, and the live direction wins over
    /// the snapshot's. The FileFd drop closes the duplicate when the
    /// slot's last reference goes away — exactly the `exec N>&-`
    /// contract from the shell's point of view (GNU closes the kernel
    /// descriptor, and later references report Bad file descriptor),
    /// while the host process's original descriptor is never closed
    /// by the executor (rubash#1838: an embedded Executor does not own
    /// the host's descriptors).
    ///
    /// On Windows the snapshot is always empty (handle inheritance is
    /// opt-in per handle; see the annotated stubs in
    /// fd/windows_impl.rs), so this is a no-op there.
    ///
    /// `adopt_unclaimed` gates the fd>=3 adoption loop (the fd-0
    /// O_RDWR reconciliation above is unconditional). A validated
    /// internal respawn passes false only when the __RUBASH_FD_*
    /// restore provably covers every live descriptor in the birth
    /// snapshot: GNU's forked child holds exactly the parent's fd
    /// table (execute_cmd.c:1576 execute_in_subshell in the make_child
    /// fork), so covered extras are transport/runtime plumbing, never
    /// user fds (rubash#4045 — the carrier surfaced as `fd 12 -> file`
    /// in `( ls /proc/self/fd ) &`). When coverage has a gap the
    /// caller passes true and keeps the #1557 inherited-fd fallback
    /// rather than severing an undelivered face.
    pub(crate) fn register_inherited_process_fds(
        &mut self,
        snapshot: &[(u32, bool, bool)],
        adopt_unclaimed: bool,
    ) {
        // rubash#2530: fd 0's birth seed above claims only the read
        // arm (InheritedProcessStdin), but a process can be BORN with
        // fd 0 open read-write — a parent shell's `<> file` spawn
        // delivery (GNU make_cmd.c:682-683 r_input_output opens
        // O_RDWR|O_CREAT, redir.c:725 redir_open), a terminal, an
        // RDWR /dev/null. GNU keeps no registry to consult: a dup
        // source is validated against the kernel itself
        // (redir.c:1160, F_GETFD in do_redirection_internal's r_dup
        // arm), so a write to fd 0 (`echo x >&0`) succeeds whenever
        // the inherited description is writable. Adopt the write arm
        // from the kernel exactly like the fd>=3 arms below: a
        // duplicate of descriptor 0 itself, so the write side shares
        // the ONE open file description — and its offset — with the
        // read side. Only the unclaimed birth seed is reconciled: a
        // slot the respawn restore claimed (a File read arm) and the
        // born-closed seed (#2503) keep their restored state.
        let fd0_unclaimed_birth_seed = self.entries.get(&0).is_some_and(|entry| {
            !entry.closed
                && entry.write.is_none()
                && matches!(entry.read, Some(FdReadEndpoint::InheritedProcessStdin))
        });
        if fd0_unclaimed_birth_seed {
            if let Some((_, true)) = crate::fd::fd_directions(0) {
                if let Some(handle) = crate::fd::dup_adopted_fd(0) {
                    let file = Rc::new(FileFd {
                        handle,
                        closed: std::cell::Cell::new(false),
                        adopted: true,
                        path: crate::fd::inherited_fd_path(0),
                        is_socket: crate::fd::is_socket_handle(handle),
                        datagram_buf: Default::default(),
                    });
                    // rubash#3655: the adopted write arm joins the
                    // birth read arm on the SAME inherited
                    // description — one open_readwrite install, or
                    // the output bind would retire the read arm.
                    self.open_readwrite(
                        0,
                        FdReadEndpoint::InheritedProcessStdin,
                        FdWriteEndpoint::File(file),
                        false,
                    );
                }
            }
        }
        if adopt_unclaimed {
            for &(fd, _, _) in snapshot {
                if self.entries.contains_key(&fd) {
                    continue;
                }
                let Some((readable, writable)) = crate::fd::fd_directions(fd) else {
                    continue;
                };
                let Some(handle) = crate::fd::dup_adopted_fd(fd) else {
                    continue;
                };
                let file = Rc::new(FileFd {
                    handle,
                    closed: std::cell::Cell::new(false),
                    adopted: true,
                    path: crate::fd::inherited_fd_path(fd),
                    is_socket: crate::fd::is_socket_handle(handle),
                    datagram_buf: Default::default(),
                });
                if readable && writable {
                    // rubash#3655: one inherited description open in
                    // both directions — a single open_readwrite install,
                    // never two sequential binds.
                    self.open_readwrite(
                        fd,
                        FdReadEndpoint::File(file.clone()),
                        FdWriteEndpoint::File(file),
                        false,
                    );
                } else if readable {
                    self.open_input(fd, FdReadEndpoint::File(file.clone()), false);
                } else if writable {
                    self.open_output(fd, FdWriteEndpoint::File(file), false);
                }
            }
        }
    }

    /// Dynamic-fd ceiling when no `ulimit -n` value is in force. GNU has no
    /// table cap of its own — fcntl F_DUPFD (redir.c:940) hands out the
    /// lowest free descriptor >= SHELL_FD_BASE below the RLIMIT_NOFILE soft
    /// limit — so the honest Windows emulation default is the oracle's own
    /// soft limit (WSL GNU bash 5.3.0, 2026-10-19 probe: soft 10240, hard
    /// 1048576), not a homemade 1024 (rubash#773: the old cap surfaced as
    /// "cannot duplicate fd: Invalid argument" after exactly 1014 `{fd}`
    /// allocations).
    pub(crate) const DEFAULT_OPEN_FILES_SOFT_LIMIT: u32 = 10240;

    /// Dynamic-fd ceiling for the unlimited case (`ulimit -Sn unlimited`
    /// over an unlimited hard). Pinned at the oracle's hard default — on
    /// Windows each slot is one real HANDLE, so the process handle budget,
    /// not this number, is the true wall.
    pub(crate) const UNLIMITED_OPEN_FILES_CEILING: u32 = 1_048_576;

    #[cfg(test)]
    pub(crate) fn allocate_dynamic(&mut self) -> u32 {
        // Bash's F_DUPFD requests the lowest available descriptor at or above
        // SHELL_FD_BASE. Closed dynamic entries are reusable immediately.
        //
        // NOTE: this low-first policy is what GNU uses for `{v}` redirection
        // allocation (`exec {a}</dev/null; exec {b}</dev/null` -> 10, 11, and
        // after closing both the next `{c}` goes back to 10). Coproc does NOT
        // use this path: GNU moves coproc pipe ends to the highest free fd
        // below 64 (move_to_high_fd, maxfd 64) giving the stable `63 60` that
        // coproc.tests golden output shows. Coproc's high-fd choice lives in
        // compound_exec.rs so this general allocator stays low-first.
        self.allocate_dynamic_with_limit(None).unwrap_or(10)
    }

    /// GNU fcntl F_DUPFD with SHELL_FD_BASE=10 (redir.c:940, do_redirection_
    /// internal REDIR_VARASSIGN): the kernel hands out the lowest free
    /// descriptor >= 10 below the RLIMIT_NOFILE *soft* limit, failing with
    /// EMFILE when every slot below it is taken and with EINVAL when the
    /// base itself sits at/above the limit (`ulimit -n 6` then
    /// `exec {v}</dev/null` leaves v unset — vredir6.sub). `limit` is that
    /// soft limit (None = unlimited); walk the occupied slots in fd order
    /// and stop at the first gap, so closed dynamic entries are reusable
    /// exactly like freed kernel descriptors and the capacity follows the
    /// limit instead of a homemade ceiling (rubash#773).
    pub(crate) fn allocate_dynamic_with_limit(&mut self, limit: Option<u32>) -> Option<u32> {
        let upper = limit.unwrap_or(Self::UNLIMITED_OPEN_FILES_CEILING) as usize;
        if upper <= 10 {
            return None;
        }
        let candidate = match self.entries.occupied_through(10) {
            Some(last) => last as usize + 1,
            None => 10,
        };
        if candidate >= upper {
            return None;
        }
        Some(candidate as u32)
    }
    /// rubash#3213: GNU's floor for varredir/save descriptors
    /// (redir.c:86 SHELL_FD_BASE). Slots at or above it are
    /// materialized as real process descriptors (see
    /// materialize_read_endpoint); 0/1/2 are the shell's virtualized
    /// stdio and low fixed fds (3-9) keep current behavior.
    #[cfg(unix)]
    const SHELL_FD_BASE: u32 = 10;

    /// rubash#3706: snapshot slot `fd` for a scope's undo record —
    /// the entry with its kernel-backed endpoints duplicated
    /// (`FdEntry::dup_file_endpoints`), so the descriptor the scope's
    /// redirect is about to displace stays alive until the scope's
    /// restore replays it. A plain clone would share the descriptor
    /// the bind-time retire closes (retire_read_arm /
    /// retire_write_arm, rubash#3213). Fails only when the process
    /// cannot duplicate a descriptor (fd exhaustion) — GNU fails the
    /// whole redirect the same way (redir.c REDIRECTION_ERROR on a
    /// failed F_DUPFD save).
    pub(crate) fn saved_entry(&self, fd: u32) -> std::io::Result<Option<FdEntry>> {
        match self.entries.get(&fd) {
            Some(entry) => Ok(Some(
                entry.dup_file_endpoints(&mut crate::fd::DupSlots::new())?,
            )),
            None => Ok(None),
        }
    }

    /// rubash#4024: the undo save an exec walk materializes — like
    /// `saved_entry`, but the symbolic stdio arms are upgraded to
    /// private descriptor duplicates, the `add_undo_redirect`
    /// `fcntl (fd, F_DUPFD, SHELL_FD_BASE)` port (redir.c:1303).
    /// GNU's save is a REAL descriptor, so the same list's `>&-` /
    /// `<&-` retires only the redirector's number
    /// (close_orphaned_process_fd, rubash#3930) while the save
    /// stays live for a later `N>&<slot>` dup — `exec >&- 1>&10`
    /// must still print. `saved_entry` duplicates only
    /// kernel-backed arms; cloning the `Stdout` / `Stderr` /
    /// `InheritedProcessStdin` markers yields an ALIAS of process
    /// descriptor 1/2/0 — dead the moment the close retires the
    /// real descriptor, so the dup-back bound a dead endpoint and
    /// every later write vanished silently.
    ///
    /// `stdout_is_process` / `stderr_is_process` say whether the
    /// marker resolves to the kernel descriptor at this walk
    /// position (no capture or pipeline stream holds it — the
    /// same question write_fd_endpoint answers, shell_options.rs);
    /// only then does a dup of the process descriptor carry the
    /// arm's object. When the marker names a capture, the symbolic
    /// clone is kept — the pre-#4024 form for that arm. A duplicate
    /// that is attempted and fails propagates as an error instead:
    /// GNU's save is the same fcntl, and its failure fails the
    /// redirection rather than parking a dead alias.
    pub(crate) fn exec_walk_saved_entry(
        &self,
        fd: u32,
        stdout_is_process: bool,
        stderr_is_process: bool,
    ) -> std::io::Result<Option<FdEntry>> {
        let Some(entry) = self.saved_entry(fd)? else {
            return Ok(None);
        };
        // A private duplicate of the process's own standard
        // descriptor: same open file description, exactly what
        // F_DUPFD yields for GNU's save. Not `adopted` — the save is
        // walk-local currency the walk disposes (its FileFd drop is
        // the descriptor's whole lifecycle), never a startup
        // adoption parked for relocation or close-identity probes.
        let stdio_dup = |std_fd: u32| -> std::io::Result<Rc<FileFd>> {
            #[cfg(unix)]
            {
                crate::fd::dup_adopted_fd(std_fd)
                    .map(|handle| {
                        Rc::new(FileFd {
                            handle,
                            closed: std::cell::Cell::new(false),
                            adopted: false,
                            path: crate::fd::inherited_fd_path(std_fd),
                            is_socket: crate::fd::is_socket_handle(handle),
                            datagram_buf: Default::default(),
                        })
                    })
                    .ok_or_else(std::io::Error::last_os_error)
            }
            #[cfg(not(unix))]
            {
                crate::fd::duplicate_handle(crate::fd::process_std_handle(std_fd)).map(|handle| {
                    Rc::new(FileFd {
                        handle,
                        closed: std::cell::Cell::new(false),
                        adopted: false,
                        path: crate::fd::inherited_fd_path(std_fd),
                        is_socket: crate::fd::is_socket_handle(handle),
                        datagram_buf: Default::default(),
                    })
                })
            }
        };
        let read = match &entry.read {
            // `InheritedProcessStdin` is the process descriptor 0 by
            // definition — it always names a kernel descriptor.
            Some(FdReadEndpoint::InheritedProcessStdin) => {
                Some(stdio_dup(0).map(FdReadEndpoint::File)?)
            }
            _ => entry.read.clone(),
        };
        let write = match &entry.write {
            Some(FdWriteEndpoint::Stdout) if stdout_is_process => {
                Some(stdio_dup(1).map(FdWriteEndpoint::File)?)
            }
            Some(FdWriteEndpoint::Stderr) if stderr_is_process => {
                Some(stdio_dup(2).map(FdWriteEndpoint::File)?)
            }
            _ => entry.write.clone(),
        };
        Ok(Some(FdEntry {
            read,
            write,
            closed: entry.closed,
            dynamic: entry.dynamic,
        }))
    }

    /// rubash#3814: whole-table fork-boundary snapshot — the
    /// save/restore half of GNU's forked-child descriptor copies
    /// (execute_cmd.c:1576 execute_in_subshell; subst.c:7143
    /// command_substitute). A plain `clone()` shares every
    /// `Rc<FileFd>`, so a close inside the region
    /// (`( : ) 8<&-`) retires the kernel descriptor the parent's
    /// restored entry still names — the parent then reads EBADF.
    /// Duplicate each kernel-backed endpoint exactly like
    /// `saved_entry` does per slot; the duplicate shares the open
    /// file description (dup(2)), so offset and write visibility
    /// behave as GNU's inherited descriptors do, while the closed
    /// flag and descriptor number stay region-local. Symbolic
    /// endpoints (Text / ProcessSubstitution / markers) carry no
    /// kernel handle and clone as before. A descriptor that cannot
    /// be duplicated (fd exhaustion) keeps its shared entry — the
    /// pre-fix behaviour for that slot only.
    pub(crate) fn saved_table(&self) -> Self {
        let mut table = self.clone();
        let mut slots = crate::fd::DupSlots::new();
        for entry in table.entries.values_mut() {
            if let Ok(dup) = entry.dup_file_endpoints(&mut slots) {
                *entry = dup;
            }
        }
        // rubash#3917: the undo log holds raw saved handles owned
        // by the live table — a snapshot must never commit or roll
        // them back (it would close the live table's saves). The
        // snapshot starts with an empty log; placements made while
        // it is live log against it normally.
        table.placement_undo.clear();
        // Placement arming belongs to the live walk on the live
        // executor: a snapshot (e.g. the table a command-
        // substitution clone starts from, taken while an outer
        // walk is armed) must not inherit it, or the clone's
        // ordinary redirect opens would dup2 the process's
        // descriptors.
        table.kernel_place_persistent = false;
        // rubash#3930 (round 5): the close arming belongs to the
        // live walk exactly like the placement arming above — a
        // snapshot must not inherit it, or the clone's closes
        // would land on the kernel.
        table.kernel_close_persistent = false;
        table
    }

    /// Install a new read description on `fd` (rubash#3655): GNU
    /// dup2 replaces the descriptor WHOLESALE — the previous
    /// description dies in both directions (redir.c
    /// do_redirection_internal applies each redirect with dup2 onto
    /// its redirector). A later `14>file` must therefore retire an
    /// earlier heredoc's read arm, or `read -u 14` would still see
    /// the heredoc text on a write-only descriptor. The `<>`
    /// read-write pair is the only dual-arm install and lands
    /// through open_readwrite, never through these two.
    pub(crate) fn open_input(&mut self, fd: u32, endpoint: FdReadEndpoint, dynamic: bool) {
        // rubash#3917: place the file onto its kernel number for a
        // persistent redirect BEFORE the entry is swapped (the
        // placement scans the table, so it cannot run under the
        // entry_mut borrow below).
        let (endpoint, placed) = self.place_persistent_read_endpoint(fd, endpoint);
        // rubash#3917: a startup-adopted copy parked on this
        // number yields it before materialization consults the
        // kernel (see evict_adopted_copy_from).
        #[cfg(unix)]
        if fd >= Self::SHELL_FD_BASE {
            self.evict_adopted_copy_from(fd as crate::fd::HANDLE);
        }
        let (outgoing_read, outgoing_write);
        {
            let entry = self.entry_mut(fd, dynamic);
            // rubash#3213: drop the previous endpoints BEFORE
            // materializing the new one — dup2 onto fd closes whatever
            // descriptor held that number, and dropping the old FileFd
            // afterwards would close the new descriptor a second time.
            outgoing_read = entry.read.take();
            outgoing_write = entry.write.take();
            // rubash#3917: the replace-dup2 already closed the
            // outgoing descriptor that held this number — mark it
            // retired so the retire step below cannot close the new
            // file now occupying the number.
            if placed {
                if let Some(FdReadEndpoint::File(f) | FdReadEndpoint::CoprocStdout { fd: f, .. }) =
                    &outgoing_read
                {
                    Self::mark_displaced_by_dup2(f, fd);
                }
                if let Some(FdWriteEndpoint::File(f) | FdWriteEndpoint::CoprocStdin { fd: f, .. }) =
                    &outgoing_write
                {
                    Self::mark_displaced_by_dup2(f, fd);
                }
            }
            let endpoint = Self::materialize_read_endpoint(fd, endpoint);
            entry.read = Some(endpoint);
            entry.closed = false;
        }
        self.retire_read_arm(fd, outgoing_read);
        self.retire_write_arm(fd, outgoing_write);
    }

    /// Install a new write description on `fd` (rubash#3655): the
    /// read-side twin of open_input — a later `14<<A` retires an
    /// earlier `14>file` write arm the same way, so the descriptor
    /// never carries arms from two different descriptions.
    pub(crate) fn open_output(&mut self, fd: u32, endpoint: FdWriteEndpoint, dynamic: bool) {
        // rubash#3917: place the file onto its kernel number for a
        // persistent redirect BEFORE the entry is swapped (see
        // open_input).
        let (endpoint, placed) = self.place_persistent_write_endpoint(fd, endpoint);
        // rubash#3917: see open_input.
        #[cfg(unix)]
        if fd >= Self::SHELL_FD_BASE {
            self.evict_adopted_copy_from(fd as crate::fd::HANDLE);
        }
        let (outgoing_read, outgoing_write);
        {
            let entry = self.entry_mut(fd, dynamic);
            // rubash#3213: drop the previous endpoints BEFORE
            // materializing the new one (see open_input).
            outgoing_read = entry.read.take();
            outgoing_write = entry.write.take();
            // rubash#3917: the replace-dup2 already closed the
            // outgoing descriptor that held this number — mark it
            // retired so the retire step below cannot close the new
            // file now occupying the number.
            if placed {
                if let Some(FdReadEndpoint::File(f) | FdReadEndpoint::CoprocStdout { fd: f, .. }) =
                    &outgoing_read
                {
                    Self::mark_displaced_by_dup2(f, fd);
                }
                if let Some(FdWriteEndpoint::File(f) | FdWriteEndpoint::CoprocStdin { fd: f, .. }) =
                    &outgoing_write
                {
                    Self::mark_displaced_by_dup2(f, fd);
                }
            }
            let endpoint = Self::materialize_write_endpoint(fd, endpoint);
            entry.write = Some(endpoint);
            entry.closed = false;
            self.stdout_alias_generation.remove(&fd);
        }
        self.retire_read_arm(fd, outgoing_read);
        self.retire_write_arm(fd, outgoing_write);
    }

    /// Install BOTH arms of one open file description on `fd` at
    /// once (rubash#3655: the `<>` r_input_output form — GNU
    /// redir.c:725 redir_open opens O_RDWR, ONE descriptor serving
    /// both directions). This is the only dual-arm install:
    /// open_input/open_output each retire the opposite arm (dup2
    /// wholesale), so a `<>` pair installed as two sequential calls
    /// would end single-direction.
    pub(crate) fn open_readwrite(
        &mut self,
        fd: u32,
        read: FdReadEndpoint,
        write: FdWriteEndpoint,
        dynamic: bool,
    ) {
        // rubash#3917: place the pair's shared file onto its kernel
        // number for a persistent redirect BEFORE the entry is
        // swapped (see open_input).
        let (read, write, placed) = self.place_persistent_readwrite_endpoint(fd, read, write);
        // rubash#3917: see open_input.
        #[cfg(unix)]
        if fd >= Self::SHELL_FD_BASE {
            self.evict_adopted_copy_from(fd as crate::fd::HANDLE);
        }
        let (outgoing_read, outgoing_write);
        {
            let entry = self.entry_mut(fd, dynamic);
            // rubash#3213: drop the previous endpoints BEFORE
            // materializing the new ones (see open_input).
            outgoing_read = entry.read.take();
            outgoing_write = entry.write.take();
            // rubash#3917: the replace-dup2 already closed the
            // outgoing descriptor that held this number — mark it
            // retired so the retire step below cannot close the new
            // file now occupying the number.
            if placed {
                if let Some(FdReadEndpoint::File(f) | FdReadEndpoint::CoprocStdout { fd: f, .. }) =
                    &outgoing_read
                {
                    Self::mark_displaced_by_dup2(f, fd);
                }
                if let Some(FdWriteEndpoint::File(f) | FdWriteEndpoint::CoprocStdin { fd: f, .. }) =
                    &outgoing_write
                {
                    Self::mark_displaced_by_dup2(f, fd);
                }
            }
            let shared_arms = matches!(
                (&read, &write),
                (FdReadEndpoint::File(r), FdWriteEndpoint::File(w)) if Rc::ptr_eq(r, w)
            );
            let read = Self::materialize_read_endpoint(fd, read);
            let write = if shared_arms {
                match &read {
                    FdReadEndpoint::File(r) => FdWriteEndpoint::File(r.clone()),
                    _ => Self::materialize_write_endpoint(fd, write),
                }
            } else {
                Self::materialize_write_endpoint(fd, write)
            };
            entry.read = Some(read);
            entry.write = Some(write);
            entry.closed = false;
            self.stdout_alias_generation.remove(&fd);
        }
        self.retire_read_arm(fd, outgoing_read);
        self.retire_write_arm(fd, outgoing_write);
    }

    /// `N<&M` / `N>&M` — POSIX dup2 semantics: the descriptor is copied
    /// wholesale, both directions. GNU redir.c dup_redirects only uses the
    /// operator to pick the default fd; `exec 8<&1` makes fd 8 share fd 1's
    /// (write-only) open file description, so `echo >&8` works and
    /// `read <&8` fails. Endpoint sharing (Rc clone) makes the kernel file
    /// object — and its offset — common to both slots.
    fn dup_entry(&mut self, target: u32, source: u32) -> Result<(), FdError> {
        let (read, write) = self
            .entries
            .get(&source)
            .filter(|entry| !entry.closed)
            .filter(|entry| entry.read.is_some() || entry.write.is_some())
            .map(|entry| (entry.read.clone(), entry.write.clone()))
            .ok_or(FdError::Closed)?;
        // dup2 snapshot bookkeeping (rubash#223): copying the live `Stdout`
        // marker freezes WHICH stdout object the fd holds — the active
        // capture's generation, or the real process stdout when no capture
        // is active — so nested command substitutions rebinding fd 1 never
        // hijack the write. A dup ONTO fd 1 propagates the source's record
        // (the fd takes the source's object wholesale); fd 1 without a
        // record stays the live alias.
        if matches!(write, Some(FdWriteEndpoint::Stdout)) {
            if target == 1 {
                match self.stdout_alias_generation.get(&source) {
                    Some(record) => {
                        self.stdout_alias_generation.insert(target, *record);
                    }
                    None => {
                        self.stdout_alias_generation.remove(&target);
                    }
                }
            } else {
                // rubash#4529: preserve the source fd's recorded capture
                // generation when duping an alias onto another fd (e.g. `2>&3`
                // inside `$(...)` where fd 3 holds an outer capture); freeze
                // the active capture only when `source` has no record yet.
                let record = match self.stdout_alias_generation.get(&source) {
                    Some(existing) => *existing,
                    None if crate::executor::shell_options::stdout_capture_active() => {
                        Some(crate::executor::shell_options::stdout_capture_generation())
                    }
                    None => None,
                };
                self.stdout_alias_generation.insert(target, record);
            }
        } else {
            self.stdout_alias_generation.remove(&target);
        }
        // rubash#3917: see open_input — the dup target's number
        // is yielded by any adopted copy parked on it before the
        // copies below materialize.
        #[cfg(unix)]
        if target >= Self::SHELL_FD_BASE {
            self.evict_adopted_copy_from(target as crate::fd::HANDLE);
        }
        // rubash#3938 face A: at the persistent-exec scope the dup
        // dup2's its source onto the target number (redir.c:1190),
        // like the file placement does (place_persistent_file,
        // redir.c:1017/:1120).
        #[cfg(unix)]
        let (read, write, dup_placed) = self.place_persistent_dup_arms(target, read, write);
        #[cfg(unix)]
        if dup_placed {
            // dup2 already closed whatever held the number: retire
            // the outgoing arms that name it so the retire step below
            // cannot close the placed descriptor a second time (the
            // mark_displaced_by_dup2 discipline open_input/open_output
            // apply to their placements).
            if let Some(entry) = self.entries.get_mut(&target) {
                if let Some(FdReadEndpoint::File(f))
                | Some(FdReadEndpoint::CoprocStdout { fd: f, .. }) = &entry.read
                {
                    Self::mark_displaced_by_dup2(f, target);
                }
                if let Some(FdWriteEndpoint::File(f))
                | Some(FdWriteEndpoint::CoprocStdin { fd: f, .. }) = &entry.write
                {
                    Self::mark_displaced_by_dup2(f, target);
                }
            }
        }
        let dynamic = self.is_dynamic(target);
        let (outgoing_read, outgoing_write);
        {
            let entry = self.entry_mut(target, dynamic);
            // rubash#3213: drop the target's previous endpoints BEFORE
            // materializing the copies (see open_input): dup2 onto the
            // target closes whatever descriptor held that number, and
            // dropping the old FileFd afterwards would close the new
            // descriptor a second time.
            outgoing_read = entry.read.take();
            outgoing_write = entry.write.take();
            #[cfg(unix)]
            if dup_placed {
                entry.read = read;
                entry.write = write;
            } else {
                entry.read = read.map(|endpoint| Self::materialize_read_endpoint(target, endpoint));
                entry.write =
                    write.map(|endpoint| Self::materialize_write_endpoint(target, endpoint));
            }
            #[cfg(not(unix))]
            {
                entry.read = read.map(|endpoint| Self::materialize_read_endpoint(target, endpoint));
                entry.write =
                    write.map(|endpoint| Self::materialize_write_endpoint(target, endpoint));
            }
            entry.closed = false;
        }
        self.retire_read_arm(target, outgoing_read);
        self.retire_write_arm(target, outgoing_write);
        Ok(())
    }

    pub(crate) fn dup_input(&mut self, target: u32, source: u32) -> Result<(), FdError> {
        self.dup_entry(target, source)
    }

    pub(crate) fn dup_output(&mut self, target: u32, source: u32) -> Result<(), FdError> {
        self.dup_entry(target, source)
    }

    #[allow(dead_code)]
    pub(crate) fn move_input(&mut self, target: u32, source: u32) -> Result<(), FdError> {
        self.dup_input(target, source)?;
        self.close(source);
        Ok(())
    }

    #[allow(dead_code)]
    pub(crate) fn move_output(&mut self, target: u32, source: u32) -> Result<(), FdError> {
        self.dup_output(target, source)?;
        self.close(source);
        Ok(())
    }

    pub(crate) fn close_input(&mut self, fd: u32) {
        let outgoing;
        {
            let entry = self.entry_mut(fd, false);
            outgoing = entry.read.take();
            entry.closed = entry.write.is_none();
        }
        self.retire_read_arm(fd, outgoing);
    }

    pub(crate) fn close_output(&mut self, fd: u32) {
        let outgoing;
        {
            let entry = self.entry_mut(fd, false);
            outgoing = entry.write.take();
            entry.closed = entry.read.is_none();
            self.stdout_alias_generation.remove(&fd);
        }
        self.retire_write_arm(fd, outgoing);
    }

    pub(crate) fn close(&mut self, fd: u32) {
        let (outgoing_read, outgoing_write);
        {
            let entry = self.entry_mut(fd, false);
            outgoing_read = entry.read.take();
            outgoing_write = entry.write.take();
            entry.closed = true;
        }
        self.retire_read_arm(fd, outgoing_read);
        self.retire_write_arm(fd, outgoing_write);
    }

    /// rubash#4181: GNU execute_cmd.c:1713-1715 (execute_in_subshell)
    /// runs coproc_closeall in the forked child — a subshell never
    /// inherits the parent's coproc endpoints, live or dead, so a
    /// redirect naming one inside `( )` fails EBADF while the
    /// parent's own endpoints stay untouched. The in-place subshell
    /// region runs on this live table after the parent's saved_table
    /// snapshot (whose duplicated descriptors insulate the parent),
    /// so the child's view is severed by dropping the coproc arms
    /// WITHOUT retiring them: the retire path closes the shared
    /// descriptor, and GNU's child-side close releases only the
    /// child's inherited copy — the coproc sees no EOF the parent
    /// does not hold open itself through the snapshot's duplicate.
    pub(crate) fn close_coproc_endpoints_for_subshell(&mut self) {
        let fds: Vec<u32> = self.entries.keys().copied().collect();
        for fd in fds {
            let has_coproc_arm = self.entries.get(&fd).is_some_and(|entry| {
                matches!(entry.read, Some(FdReadEndpoint::CoprocStdout { .. }))
                    || matches!(entry.write, Some(FdWriteEndpoint::CoprocStdin { .. }))
            });
            if !has_coproc_arm {
                continue;
            }
            let entry = self.entry_mut(fd, false);
            if matches!(entry.read, Some(FdReadEndpoint::CoprocStdout { .. })) {
                entry.read = None;
            }
            if matches!(entry.write, Some(FdWriteEndpoint::CoprocStdin { .. })) {
                entry.write = None;
            }
            entry.closed = entry.read.is_none() && entry.write.is_none();
        }
    }

    pub(crate) fn is_open_for_read(&self, fd: u32) -> bool {
        self.entries
            .get(&fd)
            .is_some_and(|entry| !entry.closed && entry.read.is_some())
    }

    pub(crate) fn is_open_for_write(&self, fd: u32) -> bool {
        self.entries
            .get(&fd)
            .is_some_and(|entry| !entry.closed && entry.write.is_some())
    }

    /// Open in either direction — POSIX descriptors are not directional.
    pub(crate) fn is_open(&self, fd: u32) -> bool {
        self.entries
            .get(&fd)
            .is_some_and(|entry| !entry.closed && (entry.read.is_some() || entry.write.is_some()))
    }

    pub(crate) fn is_closed(&self, fd: u32) -> bool {
        self.entries.get(&fd).is_some_and(|entry| entry.closed)
    }

    pub(crate) fn is_dynamic(&self, fd: u32) -> bool {
        self.entries.get(&fd).is_some_and(|entry| entry.dynamic)
    }

    pub(crate) fn has_entry(&self, fd: u32) -> bool {
        self.entries.contains_key(&fd)
    }

    pub(crate) fn read_endpoint(&self, fd: u32) -> Option<FdReadEndpoint> {
        self.entries
            .get(&fd)
            .filter(|entry| !entry.closed)
            .and_then(|entry| entry.read.as_ref().map(FdReadEndpoint::resolve_promoted))
    }

    pub(crate) fn write_endpoint(&self, fd: u32) -> Option<FdWriteEndpoint> {
        self.entries
            .get(&fd)
            .filter(|entry| !entry.closed)
            .and_then(|entry| entry.write.clone())
    }

    /// True when fd 0's read endpoint is a descriptor the shell owns — a
    /// real file (the enclosing compound's `done < file` binding,
    /// command_input_scope.rs compound_fd0_stream_file), a virtual text
    /// fd, a procsub stream or a coproc pipe — rather than the process's
    /// inherited stdin. GNU builtin_read reads exactly ONE descriptor: fd
    /// 0 as do_redirections bound it (read.def:294; redir.c:767-955), so
    /// in this state an exhausted record means EOF on that descriptor —
    /// read.def:762-768 breaks with eof=1 and :949 returns
    /// EXECUTION_FAILURE. There is no second transport to fall through
    /// to: reading the inherited process stdin instead blocks forever on
    /// the parent's still-open stdin pipe (the readhang regression:
    /// `while read; done < list.txt` under a piped-open stdin).
    pub(crate) fn fd0_bound_away_from_process_stdin(&self) -> bool {
        !matches!(
            self.read_endpoint(0),
            None | Some(FdReadEndpoint::InheritedProcessStdin)
        )
    }

    fn entry_mut(&mut self, fd: u32, dynamic: bool) -> &mut FdEntry {
        self.entries.get_or_insert_with(fd, || FdEntry {
            read: None,
            write: None,
            closed: false,
            dynamic,
        })
    }

    fn occupied(entry: &FdEntry) -> bool {
        !entry.closed && (entry.read.is_some() || entry.write.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lent_output_is_write_only_until_returned() {
        let mut table = FdTable::new();
        table.open_input(2, FdReadEndpoint::text("a\n"), false);
        table.close(1);
        let lent = [1, 2].map(|fd| table.lend_output(fd, FdWriteEndpoint::Stdout));
        for fd in [1, 2] {
            let entry = &table.entries[&fd];
            assert!(entry.read.is_none() && entry.write.is_some() && !entry.closed);
        }
        for borrowed in lent.into_iter().rev() {
            table.return_output(borrowed);
        }
        assert!(table.entries[&1].closed);
        let entry = &table.entries[&2];
        assert!(entry.read.is_some() && entry.write.is_none() && !entry.closed);
    }

    #[test]
    fn dynamic_slots_reuse_closed_entries() {
        let mut table = FdTable::new();
        let first = table.allocate_dynamic();
        table.open_input(first, FdReadEndpoint::text("a\n"), true);
        let second = table.allocate_dynamic();
        table.open_input(second, FdReadEndpoint::text("b\n"), true);
        table.close(first);
        table.close(second);
        assert_eq!(table.allocate_dynamic(), first);
        table.open_input(first, FdReadEndpoint::text("c\n"), true);
        assert_eq!(table.allocate_dynamic(), second);
    }

    #[test]
    fn input_dup_shares_offset_and_move_closes_source() {
        let mut table = FdTable::new();
        table.open_input(10, FdReadEndpoint::text("one\ntwo\n"), true);
        assert_eq!(
            table
                .read_text(10, '\n', None, false, false, false)
                .as_deref(),
            Some("one")
        );
        table.move_input(11, 10).unwrap();
        assert!(table.is_closed(10));
        assert_eq!(
            table
                .read_text(11, '\n', None, false, false, false)
                .as_deref(),
            Some("two")
        );
    }

    #[test]
    fn input_offset_tracks_consumption_without_a_snapshot() {
        // perf-round F6: the per-record offset write-back must consult
        // the cursor through input_offset; it tracks read consumption
        // exactly like the snapshot's offset half, and stays None for
        // fds with no materialized endpoint.
        let mut table = FdTable::new();
        assert_eq!(table.input_offset(10), None);
        table.open_input(
            10,
            FdReadEndpoint::process_substitution_bytes(b"one\ntwo\n".to_vec()),
            true,
        );
        assert_eq!(table.input_offset(10), Some(0));
        assert_eq!(
            table.read_text(10, '\n', None, false, false, true),
            Some("one".to_string())
        );
        assert_eq!(table.input_offset(10), Some(4));
        assert_eq!(
            table.input_offset(10),
            Some(table.input_snapshot(10).unwrap().1)
        );
        assert_eq!(
            table.read_text(10, '\n', None, false, false, true),
            Some("two".to_string())
        );
        assert_eq!(table.input_offset(10), Some(8));
        assert_eq!(table.read_text(10, '\n', None, false, false, true), None);
        assert_eq!(table.input_offset(99), None);
    }

    #[test]
    fn materialization_does_not_consume_input() {
        let mut table = FdTable::new();
        table.open_input(10, FdReadEndpoint::text("value\n"), true);
        let materialized = table.materialize_for_child();
        assert_eq!(
            materialized[&10].read,
            Some(MaterializedRead::Bytes(b"value\n".to_vec()))
        );
        assert_eq!(table.input_snapshot(10).unwrap().1, 0);
    }

    #[test]
    fn materialization_preserves_invalid_input_bytes() {
        let mut table = FdTable::new();
        table.open_input(10, FdReadEndpoint::bytes(vec![0xff, b'\n']), true);
        let materialized = table.materialize_for_child();
        assert_eq!(
            materialized[&10].read,
            Some(MaterializedRead::Bytes(vec![0xff, b'\n']))
        );
        assert_eq!(
            table.input_snapshot_bytes(10).unwrap(),
            (vec![0xff, b'\n'], 0)
        );
    }

    #[test]
    fn output_bind_retires_read_arm() {
        // rubash#3655: dup2 wholesale — `exec 14<<A 14>file` leaves
        // fd 14 write-only; the heredoc text must not survive as a
        // read arm for a later `read -u 14`.
        let mut table = FdTable::new();
        table.open_input(14, FdReadEndpoint::text("first\n"), false);
        assert!(table.is_open_for_read(14));
        table.open_output(14, FdWriteEndpoint::Stdout, false);
        assert!(!table.is_open_for_read(14));
        assert!(table.is_open_for_write(14));
        assert!(table.read_endpoint(14).is_none());
    }

    #[test]
    fn input_bind_retires_write_arm() {
        // rubash#3655: the mirror direction — `exec 14>file 14<<A`
        // leaves fd 14 read-only on the heredoc.
        let mut table = FdTable::new();
        table.open_output(14, FdWriteEndpoint::Stdout, false);
        assert!(table.is_open_for_write(14));
        table.open_input(14, FdReadEndpoint::text("first\n"), false);
        assert!(!table.is_open_for_write(14));
        assert!(table.is_open_for_read(14));
        assert!(table.output_endpoint(14).is_none());
    }

    #[test]
    fn open_readwrite_keeps_both_arms() {
        // rubash#3655: the `<>` pair is ONE description — the only
        // dual-arm install — and survives as both arms.
        let mut table = FdTable::new();
        table.open_readwrite(
            14,
            FdReadEndpoint::text("first\n"),
            FdWriteEndpoint::Stdout,
            false,
        );
        assert!(table.is_open_for_read(14));
        assert!(table.is_open_for_write(14));
        // A later single-direction bind still retires the pair
        // wholesale (`exec 14<>f 14>g` leaves fd 14 write-only).
        table.open_output(14, FdWriteEndpoint::Stderr, false);
        assert!(!table.is_open_for_read(14));
        assert!(table.is_open_for_write(14));
    }
}

#[cfg(all(test, unix))]
mod seekable_read_rewind_tests {
    use super::*;

    fn handle_of(table: &FdTable, fd: u32) -> crate::fd::HANDLE {
        match table.read_endpoint(fd) {
            Some(FdReadEndpoint::File(live)) => live.handle,
            _ => panic!("expected a file endpoint"),
        }
    }

    #[test]
    fn nonseekable_disk_hint_does_not_discard_the_next_record() {
        use std::io::Write;
        use std::os::fd::OwnedFd;

        let (reader, mut writer) = std::io::pipe().unwrap();
        writer.write_all(b"a\nb\n").unwrap();
        drop(writer);
        let file = FileFd::from_file(OwnedFd::from(reader).into(), "pipe".into());
        let mut table = FdTable::new();
        // Model a disk-classified handle on which SEEK_CUR fails.
        table.read_kind_hint = Some((file.handle, false, true));
        table.open_input(10, FdReadEndpoint::File(file), true);
        for expected in ["a", "b"] {
            assert_eq!(
                table
                    .read_text(10, '\n', None, false, false, false)
                    .as_deref(),
                Some(expected)
            );
        }
    }

    /// The seekable record reader reads at the live shared offset and
    /// rewinds relatively (GNU zsyncfd): one seekability probe per file, the
    /// shared offset lands exactly past each record, and an in-place
    /// same-size rewrite between two reads is seen immediately (nothing is
    /// served from a cache).
    #[test]
    fn seekable_reads_rewind_relatively_and_never_serve_stale_bytes() {
        let path = std::env::temp_dir().join(format!("rubash_rdrewind_{}", std::process::id()));
        std::fs::write(&path, "a\nb\nc\n").unwrap();
        let file = FileFd::open_read(path.clone()).unwrap();
        let mut table = FdTable::new();
        table.open_input(10, FdReadEndpoint::File(file), true);
        let handle = handle_of(&table, 10);
        let positions = crate::fd::FILE_POSITION_CALLS.with(|c| c.get());
        let rewinds = crate::fd::SEEK_BACK_CALLS.with(|c| c.get());
        assert_eq!(
            table
                .read_text(10, '\n', None, false, false, false)
                .as_deref(),
            Some("a")
        );
        assert_eq!(crate::fd::file_position(handle).unwrap(), 2);
        // same-size in-place rewrite between two reads (rubash §16.5 kill case)
        std::fs::write(&path, "A\nB\nC\n").unwrap();
        assert_eq!(
            table
                .read_text(10, '\n', None, false, false, false)
                .as_deref(),
            Some("B")
        );
        assert_eq!(crate::fd::file_position(handle).unwrap(), 4);
        let origin_queries = crate::fd::FILE_POSITION_CALLS.with(|c| c.get()) - positions - 2;
        assert_eq!(origin_queries, 1, "probe seekability once for both reads");
        assert_eq!(crate::fd::SEEK_BACK_CALLS.with(|c| c.get()) - rewinds, 2);
        let _ = std::fs::remove_file(&path);
    }
}
