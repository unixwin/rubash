//! Virtual file-descriptor state for shell-owned redirections.
//!
//! GNU Bash references: `redir.c`, `redir.h`, and `tests/vredir*.sub`.
//! Native Windows handles remain an executor/backend concern.

mod endpoints;
mod entries;
use entries::FdEntries;

pub(crate) use endpoints::*;

#[cfg(test)]
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::executor::substitution_metadata::bytes_to_shell_text;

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
    /// The strerror text of the first hard read(2) failure since the
    /// current record read began (e.g. EISDIR "Is a directory" when the
    /// descriptor names a directory). GNU read.def:911 reports it as
    /// `read: <fd>: read error: <strerror>` and fails the builtin;
    /// treating it as plain EOF made `read x < dir` silent
    /// (rubash#1495). Cleared at the top of every record read.
    pub(crate) read_error: Option<String>,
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

    /// rubash#3213: dup a handle-backed endpoint's descriptor onto
    /// its logical number in this process (GNU redir.c:963-968:
    /// open, then fcntl(fd, F_DUPFD, SHELL_FD_BASE), then
    /// redir_varassign binds the number; the low original is
    /// closed), so /proc/$$/fd shows the number and readlink
    /// resolves the target. The table used to keep only a virtual
    /// entry (the FileFd's raw handle sat at some other low number),
    /// visible to children only through the spawn pin pass.
    /// Returns the materialized descriptor, or None when the
    /// endpoint must stay virtual: the number is already occupied
    /// in this process (another entry's raw handle, an inherited
    /// descriptor, a transient spawn pipe) or the dup fails — never
    /// clobber a live descriptor. Callers first relocate any
    /// startup-adopted copy parked on the number
    /// (evict_adopted_copy_from): the copy is the executor's own
    /// private duplicate, never a binding, so it yields the
    /// number instead of refusing the bind.
    #[cfg(unix)]
    fn materialized_handle(fd: u32, raw: crate::fd::HANDLE) -> Option<crate::fd::HANDLE> {
        let target = fd as crate::fd::HANDLE;
        if raw == target {
            return Some(raw);
        }
        if unsafe { libc::fcntl(target, libc::F_GETFD) } >= 0 {
            return None;
        }
        if unsafe { libc::dup2(raw, target) } < 0 {
            return None;
        }
        let flags = unsafe { libc::fcntl(target, libc::F_GETFD) };
        if flags >= 0 {
            unsafe {
                libc::fcntl(target, libc::F_SETFD, flags | libc::FD_CLOEXEC);
            }
        }
        Some(target)
    }

    /// rubash#3930 (round 5): the adopted `FileFd` backing logical
    /// fd `fd`, if either arm is a startup-adopted copy of an
    /// inherited descriptor (see register_inherited_process_fds).
    /// Read arm first, then write — a `<>` pair shares one Rc,
    /// and the fd-0 write arm is the only split case; coproc arms
    /// are shell-created, never adopted, so they are not consulted.
    /// A dup shares the source's Rc, so a dup'd entry reports the
    /// SOURCE's adopted copy — the caller must not assume the copy
    /// came from `fd` itself; the fstat identity check in
    /// close_adopted_process_fd is what proves kernel fd `fd` is
    /// that description.
    #[cfg(unix)]
    pub(crate) fn adopted_file(&self, fd: u32) -> Option<Rc<FileFd>> {
        let entry = self.entries.get(&fd)?;
        if let Some(FdReadEndpoint::File(file)) = &entry.read {
            if file.adopted {
                return Some(file.clone());
            }
        }
        if let Some(FdWriteEndpoint::File(file)) = &entry.write {
            if file.adopted {
                return Some(file.clone());
            }
        }
        None
    }

    /// rubash#3917: relocate every startup-adopted copy parked on
    /// kernel descriptor `target` to a fresh descriptor at or
    /// above SHELL_FD_BASE, updating the table entries that name
    /// it. Returns true when at least one copy was relocated.
    ///
    /// The adopted copy is a phantom occupant: GNU's table names
    /// the inherited descriptor by its own number (redir.c:1160),
    /// so no GNU number is ever blocked by bookkeeping; the copy
    /// exists only to keep the executor from closing host
    /// descriptors (rubash#1838). Blocking a materialization on
    /// it inverts that purpose — the pin face it produced was a
    /// {var} fd staying virtual because an adopted copy of an
    /// inherited pipe sat on the var's number. Relocation is a
    /// plain F_DUPFD_CLOEXEC of the copy (the same primitive GNU
    /// uses for its saves, redir.c:965/:1082/:1144, and the same
    /// idea as move_to_high_fd, general.c:702): the inherited
    /// descriptor itself, on its own number, is never touched.
    /// The victim FileFd then drops like any replaced endpoint
    /// and closes the now-redundant copy on the number, while
    /// the description it carried lives on at the relocated
    /// number under the replacement entry — the same replacement
    /// semantics materialize_read_endpoint already relies on.
    /// The copy is relocated, never borrowed: the table never
    /// names a descriptor it does not own, so no engine
    /// lifecycle can close a host or sibling-session descriptor
    /// by number (rubash#1838).
    #[cfg(unix)]
    fn evict_adopted_copy_from(&mut self, target: crate::fd::HANDLE) -> bool {
        let mut victims: Vec<Rc<FileFd>> = Vec::new();
        for fd in self.entries.naming(target) {
            let Some(entry) = self.entries.get(&fd) else {
                continue;
            };
            for f in [
                match &entry.read {
                    Some(FdReadEndpoint::File(f)) => Some(f),
                    _ => None,
                },
                match &entry.write {
                    Some(FdWriteEndpoint::File(f)) => Some(f),
                    _ => None,
                },
            ]
            .into_iter()
            .flatten()
            {
                if f.adopted
                    && !f.is_retired()
                    && f.handle == target
                    && !victims.iter().any(|v| Rc::ptr_eq(v, f))
                {
                    victims.push(f.clone());
                }
            }
        }
        let mut relocated_any = false;
        for victim in victims {
            let relocated = unsafe {
                libc::fcntl(
                    target,
                    libc::F_DUPFD_CLOEXEC,
                    Self::SHELL_FD_BASE as libc::c_int,
                )
            };
            if relocated < 0 {
                continue;
            }
            let replacement = Rc::new(FileFd {
                handle: relocated,
                closed: std::cell::Cell::new(victim.closed.get()),
                adopted: true,
                path: victim.path.clone(),
                is_socket: victim.is_socket,
                datagram_buf: Default::default(),
            });
            for entry in self.entries.values_mut() {
                if let Some(FdReadEndpoint::File(f)) = &mut entry.read {
                    if Rc::ptr_eq(f, &victim) {
                        *f = replacement.clone();
                    }
                }
                if let Some(FdWriteEndpoint::File(f)) = &mut entry.write {
                    if Rc::ptr_eq(f, &victim) {
                        *f = replacement.clone();
                    }
                }
            }
            relocated_any = true;
        }
        relocated_any
    }

    /// Whether another live entry holds kernel descriptor `target`.
    /// File-backed endpoints name their own descriptor; the symbolic
    /// stdio endpoints alias process descriptors 0/1/2 and therefore
    /// hold those numbers too (GNU redir.c:1190 makes a dup such as
    /// `exec 5>&1` an independent descriptor of the same open file
    /// description, so a later replacement of fd 1 must not clobber
    /// the kernel number the alias still resolves through).
    #[cfg(unix)]
    fn other_entry_holds_kernel_fd(&self, exclude_fd: u32, target: crate::fd::HANDLE) -> bool {
        self.entries.naming(target).iter().any(|other| {
            let Some(entry) = self.entries.get(other) else {
                return false;
            };
            *other != exclude_fd
                && !entry.closed
                && (matches!(&entry.read,
                    Some(FdReadEndpoint::File(f))
                    | Some(FdReadEndpoint::CoprocStdout { fd: f, .. })
                    if !f.is_retired() && f.handle == target)
                    || matches!(&entry.write,
                        Some(FdWriteEndpoint::File(f))
                        | Some(FdWriteEndpoint::CoprocStdin { fd: f, .. })
                        if !f.is_retired() && f.handle == target)
                    || (target == 0
                        && matches!(&entry.read, Some(FdReadEndpoint::InheritedProcessStdin)))
                    || (target == 1 && matches!(&entry.write, Some(FdWriteEndpoint::Stdout)))
                    || (target == 2 && matches!(&entry.write, Some(FdWriteEndpoint::Stderr))))
        })
    }

    /// rubash#3917: dup `file`'s handle onto kernel descriptor `fd`
    /// (GNU redir.c:1017/:1120 — the redirector IS the file,
    /// whatever occupied the number before), returning a fresh
    /// FileFd naming the placed descriptor, or None when the
    /// install must stay virtual. Placement covers every fixed
    /// number: rubash#3938 lifted the SHELL_FD_BASE ceiling — the
    /// free-only materialization used to leave `exec 12>file`
    /// virtual whenever 12 was already occupied (an earlier
    /// materialized holder, an inherited descriptor, a spawn
    /// transient), while GNU's dup2 (redir.c:1017) replaces the
    /// occupant unconditionally. The {var} allocations that live
    /// at/above SHELL_FD_BASE stay protected by the held scan below
    /// (a live table entry's own handle refuses the bind; their
    /// replay snapshots share the Rc and are retired by
    /// mark_displaced_by_dup2 when the number does move).
    /// Placement is refused when the number is held by another live
    /// table entry's non-retired File/Coproc handle, or when the
    /// kernel descriptor currently on the number is a directory (the
    /// cwd anchor) or a socket (the signal socketpair, a /dev/tcp
    /// socket) — those are rubash-internal or user state a
    /// replace-dup2 must not destroy. Pipes and regular files are
    /// replaced: that is the CI case (an inherited pipe on fd 3) and
    /// GNU's own behaviour. The caller drops the returned Rc's
    /// predecessor, which closes the source handle; the placed
    /// descriptor is left inheritable (dup2 clears CLOEXEC),
    /// matching GNU's `exec 3>file` and the #3213 materialized
    /// handles.
    #[cfg(unix)]
    // clippy::useless_conversion: the widenings are load-bearing on
    // bionic/darwin where the raw types are narrower than u32.
    #[allow(clippy::useless_conversion)]
    fn place_persistent_file(&mut self, fd: u32, file: &Rc<FileFd>) -> Option<Rc<FileFd>> {
        if !self.kernel_place_persistent {
            return None;
        }
        let target = fd as crate::fd::HANDLE;
        if file.handle == target {
            return None;
        }
        // A startup-adopted copy parked on this number is not a
        // holder: relocate it first (see evict_adopted_copy_from),
        // so the held scan below only sees real bindings.
        self.evict_adopted_copy_from(target);
        // Another live entry's handle on this number: never clobber.
        if self.other_entry_holds_kernel_fd(fd, target) {
            return None;
        }
        // A directory (cwd anchor) or socket (signal pair, /dev/tcp)
        // on the number: never clobber. Pipes and regular files are
        // replaced (the CI inherited-pipe case).
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(target, &mut st) } == 0 {
            // st_mode and the S_IF* constants disagree in width on
            // some targets (u32 vs u16 on linux/android) — compare
            // through u32 like external_file_builtins does.
            let mode = u32::from(st.st_mode) & u32::from(libc::S_IFMT);
            if mode == u32::from(libc::S_IFDIR) || mode == u32::from(libc::S_IFSOCK) {
                return None;
            }
        }
        // GNU saves the displaced descriptor BEFORE the dup2
        // whenever the redirection is undoable (redir.c
        // add_undo_redirect); the provisional exec scope rolls the
        // placement back from this save (see placement_undo). If
        // the occupant cannot be saved, stay virtual rather than
        // destroy it irrecoverably.
        let displaced = if unsafe { libc::fcntl(target, libc::F_GETFD) } >= 0 {
            let saved = unsafe {
                libc::fcntl(
                    target,
                    libc::F_DUPFD_CLOEXEC,
                    Self::SHELL_FD_BASE as crate::fd::HANDLE,
                )
            };
            if saved < 0 {
                return None;
            }
            Some(saved as crate::fd::HANDLE)
        } else {
            None
        };
        if unsafe { libc::dup2(file.handle, target) } < 0 {
            if let Some(saved) = displaced {
                unsafe { libc::close(saved) };
            }
            return None;
        }
        self.placement_undo.push(PlacementUndo { fd, displaced });
        // dup2 cleared the descriptor's close-on-exec bit; restore
        // it so the placed descriptor keeps the table's CLOEXEC
        // discipline (every executor-owned handle is CLOEXEC —
        // src/fd/unix.rs). Children receive the binding through
        // the pin/env delivery like any other entry; leaving the
        // bit clear would leak the raw descriptor into every
        // spawned child, bypassing the delivery's close/rebind
        // decisions (rubash#3917: a `{v}<&-` close for the child
        // must close a placed fd too).
        unsafe {
            libc::fcntl(target, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        Some(Rc::new(FileFd {
            handle: target,
            closed: std::cell::Cell::new(false),
            adopted: false,
            path: file.path.clone(),
            is_socket: file.is_socket,
            datagram_buf: Default::default(),
        }))
    }

    /// rubash#3938 face A: the dup-redirect twin of
    /// place_persistent_file. GNU's duplicating redirector dup2's the
    /// SOURCE descriptor onto the target number (redir.c:1190, inside
    /// case r_duplicating_input/r_duplicating_output: "This is
    /// correct. 2>&1 means dup2 (1, 2);"), so after `exec 3>&1` the
    /// kernel descriptor 3 EXISTS and names the same open file
    /// description as fd 1 - `/proc/$$/fd/3` resolves like
    /// `/proc/$$/fd/1` (redir.c dup semantics). The free-only
    /// materialization (materialize_read_endpoint, rubash#3213) could
    /// not express this below SHELL_FD_BASE nor onto an occupied
    /// number, so the dup stayed a table-only alias and the number
    /// never materialized. Same guard suite as place_persistent_file:
    /// armed only by the persistent-exec walk; an adopted copy parked
    /// on the number is evicted first; a number held by another live
    /// entry's handle, a directory (cwd anchor) or a socket (signal
    /// pair) refuses the bind; the displaced occupant is saved into
    /// the placement undo log before the dup2 (redir.c:1101-1108
    /// add_undo_redirect for the dup case); the dup2 clears CLOEXEC
    /// and the table's discipline is restored after.
    ///
    /// The table arms stay the caller's clones: a kernel-backed source
    /// (File/Coproc) keeps sharing the source's Rc (the dup shares one
    /// open file description; the Rc share models that exactly), and a
    /// symbolic stdio source keeps its MARKER arm - the fd-fact marks
    /// (rubash#3432: FD_TARGET/ACCESS/STAT) are minted per endpoint
    /// kind, and a marker slot's fact faces answer from the access
    /// class without a path stat, which is what keeps
    /// `[ -e /proc/$$/fd/N ]` true for a dup of the process stdio. The
    /// caller retires the target slot's displaced arms after this
    /// (dup2 closed whatever held the number) and installs the arms
    /// without the free-only materialization step.
    #[cfg(unix)]
    // clippy::useless_conversion: the widenings are load-bearing on
    // bionic/darwin where the raw types are narrower than u32.
    #[allow(clippy::useless_conversion)]
    fn place_persistent_dup_arms(
        &mut self,
        target: u32,
        read: Option<FdReadEndpoint>,
        write: Option<FdWriteEndpoint>,
    ) -> (Option<FdReadEndpoint>, Option<FdWriteEndpoint>, bool) {
        if !self.kernel_place_persistent {
            return (read, write, false);
        }
        // Source number: a kernel-backed arm's own descriptor, else the
        // process stdio a symbolic stdio arm stands for. A stdout
        // capture active in-process refuses: the capture is a
        // rubash-internal buffer the kernel number does not name.
        let source = match read.as_ref() {
            Some(FdReadEndpoint::File(f)) => Some(f.handle),
            Some(FdReadEndpoint::CoprocStdout { fd: f, .. }) => Some(f.handle),
            Some(FdReadEndpoint::InheritedProcessStdin) => Some(0),
            _ => match write.as_ref() {
                Some(FdWriteEndpoint::File(f)) => Some(f.handle),
                Some(FdWriteEndpoint::CoprocStdin { fd: f, .. }) => Some(f.handle),
                Some(FdWriteEndpoint::Stdout) => {
                    if crate::executor::shell_options::stdout_capture_active() {
                        None
                    } else {
                        Some(1)
                    }
                }
                Some(FdWriteEndpoint::Stderr) => Some(2),
                _ => None,
            },
        };
        let Some(source) = source else {
            return (read, write, false);
        };
        let to = target as crate::fd::HANDLE;
        if source == to {
            return (read, write, false);
        }
        // The same "never destroy what we cannot name" guards as
        // place_persistent_file.
        self.evict_adopted_copy_from(to);
        if self.other_entry_holds_kernel_fd(target, to) {
            return (read, write, false);
        }
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(to, &mut st) } == 0 {
            let mode = u32::from(st.st_mode) & u32::from(libc::S_IFMT);
            if mode == u32::from(libc::S_IFDIR) || mode == u32::from(libc::S_IFSOCK) {
                return (read, write, false);
            }
        }
        // rubash#3938: the dup placement lands on a FREE number only.
        // An occupied number means another descriptor of this very
        // install chain (or a foreign binding) sits there - the
        // rubash#2385 complementary-write flow opens the O_WRONLY end
        // at the slot's number and then adds the read arm through
        // dup_input; dup2-ing the read source over that number would
        // destroy the fresh description behind the caller's back and
        // the kept arm would answer EBADF. GNU's dup2 would replace
        // the occupant (redir.c:1190); that face stays with the
        // pre-#3938 virtual model for the dup direction and is
        // documented in the lane report.
        if unsafe { libc::fcntl(to, libc::F_GETFD) } >= 0 {
            return (read, write, false);
        }
        if unsafe { libc::dup2(source, to) } < 0 {
            return (read, write, false);
        }
        self.placement_undo.push(PlacementUndo {
            fd: target,
            displaced: None,
        });
        unsafe {
            libc::fcntl(to, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        (read, write, true)
    }

    /// rubash#3938 face C: land a restored scope-snapshot entry back
    /// onto its logical descriptor. The scope saves
    /// (saved_entry / saved_table, rubash#3706/#3814) duplicate every
    /// kernel-backed endpoint (F_DUPFD_CLOEXEC at/above SHELL_FD_BASE)
    /// so the bind-time retire cannot kill the description the save
    /// names; when the restore replays such an entry into a slot whose
    /// number the scope's bind vacated, the entry used to keep naming
    /// the PARKED duplicate — kernel descriptor `fd` no longer
    /// existed and the private duplicate stayed open until process end
    /// (the /proc-visible dup-relationship leak). GNU's undo replays a
    /// r_move_input record: dup2 the save back onto the number, close
    /// the save (redir.c:1399 add_undo_fd_redirect; the move's dup2 at
    /// redir.c:1190 and its source close at :1230). This lands the
    /// same way: kernel `fd` free, the entry's kernel-backed arms
    /// naming handles other than the slot's number → dup2, rebuild
    /// the arms on the slot's number, close the parked duplicate once
    /// no other entry names it. Split-model entries (distinct
    /// read/write files) land each arm only when the slot's number is
    /// free for its own dup2 — which can hold for just one arm; the
    /// other keeps its parked handle, exactly the pre-fix shape for
    /// that arm. The landing never clobbers.
    #[cfg(unix)]
    pub(crate) fn land_restored_entry(&mut self, fd: u32, mut entry: FdEntry) -> FdEntry {
        if entry.closed {
            return entry;
        }
        // rubash#4696: if this saved text stream was promoted to a kernel
        // FileFd while parked on a redirect save stack, restore the promoted
        // FileFd so the restored slot still shares the kernel offset.
        if let Some(read) = entry.read.as_ref() {
            entry.read = Some(read.resolve_promoted());
        }
        // Read arm first, then the write arm. A shared two-arm entry
        // (both arms name ONE duplicate - a saved `<>` pair is one Rc
        // across the arms) lands ONCE: the read pass dup2's it onto
        // the slot, and the write pass - seeing the read arm already
        // sitting on the slot's number - rebuilds itself on the same
        // landed descriptor and drops the shared duplicate. Split-model
        // entries (distinct arm descriptions) land each arm on its own
        // turn; an arm whose slot number is taken keeps its parked
        // shape. The landing never clobbers.
        let (read_handle, read_path) = match entry.read.as_ref() {
            Some(FdReadEndpoint::File(f)) => (Some(f.handle), Some(f.path.clone())),
            Some(FdReadEndpoint::CoprocStdout { fd: f, .. }) => {
                (Some(f.handle), Some(f.path.clone()))
            }
            _ => (None, None),
        };
        let write_handle = match entry.write.as_ref() {
            Some(FdWriteEndpoint::File(f)) => Some(f.handle),
            Some(FdWriteEndpoint::CoprocStdin { fd: f, .. }) => Some(f.handle),
            _ => None,
        };
        let read_landed = self
            .land_handle_onto_slot(fd, read_handle, write_handle)
            .is_some();
        if read_landed {
            let landed = Self::landed_file(fd, read_path.unwrap_or_default());
            entry.read = entry.read.take().map(|endpoint| match endpoint {
                FdReadEndpoint::File(_) => FdReadEndpoint::File(landed.clone()),
                FdReadEndpoint::CoprocStdout { pid, .. } => {
                    FdReadEndpoint::CoprocStdout { pid, fd: landed }
                }
                other => other,
            });
        }
        let (write_handle_now, write_path) = match entry.write.as_ref() {
            Some(FdWriteEndpoint::File(f)) => (Some(f.handle), Some(f.path.clone())),
            Some(FdWriteEndpoint::CoprocStdin { fd: f, .. }) => {
                (Some(f.handle), Some(f.path.clone()))
            }
            _ => (None, None),
        };
        let read_handle_now = match entry.read.as_ref() {
            Some(FdReadEndpoint::File(f)) | Some(FdReadEndpoint::CoprocStdout { fd: f, .. }) => {
                Some(f.handle)
            }
            _ => None,
        };
        let write_shared_with_landed_read = read_landed && write_handle_now == read_handle;
        if write_shared_with_landed_read {
            // The shared duplicate's description now lives at the
            // slot's number (the read pass landed it); the duplicate
            // itself is dead weight - close it unless another table
            // entry still names the number.
            let still_named = self.entries.values().any(|entry| {
                entry
                    .read
                    .as_ref()
                    .and_then(|endpoint| match endpoint {
                        FdReadEndpoint::File(f) | FdReadEndpoint::CoprocStdout { fd: f, .. } => {
                            Some(f.handle)
                        }
                        _ => None,
                    })
                    .is_some_and(|h| Some(h) == write_handle_now)
                    || entry
                        .write
                        .as_ref()
                        .and_then(|endpoint| match endpoint {
                            FdWriteEndpoint::File(f)
                            | FdWriteEndpoint::CoprocStdin { fd: f, .. } => Some(f.handle),
                            _ => None,
                        })
                        .is_some_and(|h| Some(h) == write_handle_now)
            });
            if !still_named {
                if let Some(handle) = write_handle_now {
                    unsafe {
                        libc::close(handle);
                    }
                }
            }
        }
        let write_landed = self
            .land_handle_onto_slot(fd, write_handle_now, read_handle_now)
            .is_some();
        if write_landed || write_shared_with_landed_read {
            let landed = Self::landed_file(fd, write_path.unwrap_or_default());
            entry.write = entry.write.take().map(|endpoint| match endpoint {
                FdWriteEndpoint::File(_) => FdWriteEndpoint::File(landed),
                FdWriteEndpoint::CoprocStdin { pid, .. } => {
                    FdWriteEndpoint::CoprocStdin { pid, fd: landed }
                }
                other => other,
            });
        }
        entry
    }

    #[cfg(not(unix))]
    pub(crate) fn land_restored_entry(&mut self, _fd: u32, mut entry: FdEntry) -> FdEntry {
        if !entry.closed {
            if let Some(read) = entry.read.as_ref() {
                entry.read = Some(read.resolve_promoted());
            }
        }
        entry
    }

    /// rubash#3938 face C: the kernel half of the landing for one
    /// arm. `handle` is the arm's parked descriptor, `opposite` the
    /// entry's other arm's handle. Lands when the parked handle is
    /// not the slot's own number and the slot's kernel number is
    /// free (never clobber); after the dup2 the parked duplicate is
    /// closed once no other table entry names it. Answers the entry's
    /// path so the caller can rebuild the arm on the landed number.
    #[cfg(unix)]
    fn land_handle_onto_slot(
        &self,
        fd: u32,
        handle: Option<crate::fd::HANDLE>,
        opposite: Option<crate::fd::HANDLE>,
    ) -> Option<()> {
        let handle = handle?;
        let to = fd as crate::fd::HANDLE;
        if handle == to {
            return None;
        }
        // Never clobber: the slot's kernel number must be free.
        if unsafe { libc::fcntl(to, libc::F_GETFD) } >= 0 {
            return None;
        }
        // A shared two-arm entry (both arms name one description)
        // lands once: if the opposite arm already sits on the slot's
        // number, its description IS the landed one.
        if opposite == Some(to) {
            return None;
        }
        if unsafe { libc::dup2(handle, to) } < 0 {
            return None;
        }
        // The table's executor-owned handles carry FD_CLOEXEC; dup2
        // cleared it on the landed descriptor.
        unsafe {
            libc::fcntl(to, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        let shared = self.entries.values().any(|entry| {
            entry
                .read
                .as_ref()
                .and_then(|endpoint| match endpoint {
                    FdReadEndpoint::File(f) | FdReadEndpoint::CoprocStdout { fd: f, .. } => {
                        Some(f.handle)
                    }
                    _ => None,
                })
                .is_some_and(|h| h == handle)
                || entry
                    .write
                    .as_ref()
                    .and_then(|endpoint| match endpoint {
                        FdWriteEndpoint::File(f) | FdWriteEndpoint::CoprocStdin { fd: f, .. } => {
                            Some(f.handle)
                        }
                        _ => None,
                    })
                    .is_some_and(|h| h == handle)
        });
        if !shared {
            unsafe {
                libc::close(handle);
            }
        }
        Some(())
    }

    /// rubash#3938 face C: a fresh FileFd naming the landed slot.
    #[cfg(unix)]
    fn landed_file(fd: u32, path: std::path::PathBuf) -> Rc<FileFd> {
        Rc::new(FileFd {
            handle: fd as crate::fd::HANDLE,
            closed: std::cell::Cell::new(false),
            adopted: false,
            path,
            is_socket: crate::fd::is_socket_handle(fd as crate::fd::HANDLE),
            datagram_buf: Default::default(),
        })
    }

    /// rubash#3917: the current placement-undo depth — a caller
    /// that provisionally applies persistent redirects records
    /// this mark first, then settles the placements it caused
    /// with commit_placements / rollback_placements.
    pub(crate) fn placement_mark(&self) -> usize {
        self.placement_undo.len()
    }

    /// rubash#3917: settle every placement above `mark` as
    /// permanent: close the saved displaced occupants (GNU
    /// disposes the exec undo list once the exec stands). A mark
    /// at or above the current depth is a no-op.
    pub(crate) fn commit_placements(&mut self, mark: usize) {
        while self.placement_undo.len() > mark {
            let Some(undo) = self.placement_undo.pop() else {
                break;
            };
            if let Some(saved) = undo.displaced {
                #[cfg(unix)]
                unsafe {
                    libc::close(saved);
                }
                #[cfg(not(unix))]
                let _ = saved;
            }
        }
    }

    /// rubash#3917: undo every placement above `mark`, newest
    /// first (GNU undo_exec_redirects): a saved displaced
    /// occupant is dup2'd back onto its number and its save
    /// closed; a number that was free is closed. The placed
    /// entries are marked retired so dropping them cannot close
    /// the restored descriptor a second time. The caller must
    /// discard the table's entries for the rolled-back numbers
    /// (execute_exec restores its pre-walk snapshot immediately
    /// after rolling back) — the entries still name the placed
    /// files, which the kernel no longer holds on those numbers.
    pub(crate) fn rollback_placements(&mut self, mark: usize) {
        while self.placement_undo.len() > mark {
            let Some(undo) = self.placement_undo.pop() else {
                break;
            };
            #[cfg(unix)]
            {
                let target = undo.fd as crate::fd::HANDLE;
                match undo.displaced {
                    Some(saved) => unsafe {
                        libc::dup2(saved, target);
                        libc::close(saved);
                    },
                    None => unsafe {
                        libc::close(target);
                    },
                }
            }
            #[cfg(not(unix))]
            let _ = undo.fd;
            if let Some(entry) = self.entries.get_mut(&undo.fd) {
                if let Some(FdReadEndpoint::File(f) | FdReadEndpoint::CoprocStdout { fd: f, .. }) =
                    &entry.read
                {
                    if f.handle == undo.fd as crate::fd::HANDLE {
                        f.closed.set(true);
                    }
                }
                if let Some(FdWriteEndpoint::File(f) | FdWriteEndpoint::CoprocStdin { fd: f, .. }) =
                    &entry.write
                {
                    if f.handle == undo.fd as crate::fd::HANDLE {
                        f.closed.set(true);
                    }
                }
            }
        }
    }

    /// rubash#3917: after a replace-dup2 onto `fd`, the outgoing
    /// descriptor that held the number was already closed BY the
    /// dup2 — record the retirement on its FileFd so the retire
    /// step (retire_file) and a later Drop do not close the new
    /// descriptor now occupying the number. Only the FileFd whose
    /// handle IS the number is marked; a shared Rc keeps its other
    /// bindings alive (their handles differ). Off Unix this is a
    /// no-op (no placement ever runs).
    fn mark_displaced_by_dup2(file: &Rc<FileFd>, fd: u32) {
        #[cfg(unix)]
        {
            if file.handle == fd as crate::fd::HANDLE {
                file.closed.set(true);
            }
        }
        #[cfg(not(unix))]
        {
            let _ = (file, fd);
        }
    }

    /// rubash#3917: place a read endpoint's File/Coproc handle onto
    /// its logical kernel number for a persistent redirect (see
    /// place_persistent_file). Returns the endpoint to install and
    /// whether a replace-dup2 ran (the caller then marks the
    /// displaced outgoing descriptor retired — dup2 already closed
    /// it — so its retire step cannot close the new file).
    fn place_persistent_read_endpoint(
        &mut self,
        fd: u32,
        endpoint: FdReadEndpoint,
    ) -> (FdReadEndpoint, bool) {
        #[cfg(unix)]
        {
            match endpoint {
                FdReadEndpoint::File(file) => match self.place_persistent_file(fd, &file) {
                    Some(placed) => (FdReadEndpoint::File(placed), true),
                    None => (FdReadEndpoint::File(file), false),
                },
                FdReadEndpoint::CoprocStdout { pid, fd: file } => {
                    match self.place_persistent_file(fd, &file) {
                        Some(placed) => (FdReadEndpoint::CoprocStdout { pid, fd: placed }, true),
                        None => (FdReadEndpoint::CoprocStdout { pid, fd: file }, false),
                    }
                }
                other => (other, false),
            }
        }
        #[cfg(not(unix))]
        {
            let _ = fd;
            (endpoint, false)
        }
    }

    /// rubash#3917: the write-side twin of
    /// place_persistent_read_endpoint.
    fn place_persistent_write_endpoint(
        &mut self,
        fd: u32,
        endpoint: FdWriteEndpoint,
    ) -> (FdWriteEndpoint, bool) {
        #[cfg(unix)]
        {
            match endpoint {
                FdWriteEndpoint::File(file) => match self.place_persistent_file(fd, &file) {
                    Some(placed) => (FdWriteEndpoint::File(placed), true),
                    None => (FdWriteEndpoint::File(file), false),
                },
                FdWriteEndpoint::CoprocStdin { pid, fd: file } => {
                    match self.place_persistent_file(fd, &file) {
                        Some(placed) => (FdWriteEndpoint::CoprocStdin { pid, fd: placed }, true),
                        None => (FdWriteEndpoint::CoprocStdin { pid, fd: file }, false),
                    }
                }
                other => (other, false),
            }
        }
        #[cfg(not(unix))]
        {
            let _ = fd;
            (endpoint, false)
        }
    }

    /// rubash#3917: place a `<>` pair's shared FileFd once (see
    /// place_persistent_file) — both arms share one Rc, so the
    /// placed descriptor serves both directions on one open file
    /// description, as GNU's O_RDWR redirect does. Where a platform
    /// lacks a kernel device (Windows `/dev/zero` pump + `NUL`), an
    /// arm whose FileFd is a different file keeps its own endpoint —
    /// only the arm sharing the placed Rc is rebound.
    fn place_persistent_readwrite_endpoint(
        &mut self,
        fd: u32,
        read: FdReadEndpoint,
        write: FdWriteEndpoint,
    ) -> (FdReadEndpoint, FdWriteEndpoint, bool) {
        #[cfg(unix)]
        {
            // rubash#3938: refuse the placement when the OTHER arm's
            // own kernel handle currently sits ON the target number -
            // the rubash#2385 complementary write holds its OWN
            // O_WRONLY handle at the slot's number, and the placement
            // dup2 (the read arm's description onto that number)
            // would clobber it: the kept arm would answer EBADF. An
            // arm parked elsewhere (or the shared one-Rc pair) places
            // as before.
            let other_handle_on_target = match (&read, &write) {
                (FdReadEndpoint::File(read_file), FdWriteEndpoint::File(write_file)) => {
                    read_file.handle != write_file.handle
                        && write_file.handle == fd as crate::fd::HANDLE
                }
                _ => false,
            };
            if other_handle_on_target {
                return (read, write, false);
            }
            let file = match &read {
                FdReadEndpoint::File(file) => file.clone(),
                _ => match &write {
                    FdWriteEndpoint::File(file) => file.clone(),
                    _ => return (read, write, false),
                },
            };
            match self.place_persistent_file(fd, &file) {
                Some(placed) => {
                    let read = match read {
                        FdReadEndpoint::File(f) if Rc::ptr_eq(&f, &file) => {
                            FdReadEndpoint::File(placed.clone())
                        }
                        other => other,
                    };
                    let write = match write {
                        FdWriteEndpoint::File(f) if Rc::ptr_eq(&f, &file) => {
                            FdWriteEndpoint::File(placed)
                        }
                        other => other,
                    };
                    (read, write, true)
                }
                None => (read, write, false),
            }
        }
        #[cfg(not(unix))]
        {
            let _ = fd;
            (read, write, false)
        }
    }

    /// rubash#3213: materialize a read endpoint at its logical
    /// number (see materialized_handle). The replacement FileFd owns
    /// the materialized descriptor, so every existing close path —
    /// which drops the endpoint — closes it; no new bookkeeping.
    /// Off Unix this is the identity: there is no /proc view to
    /// serve and the virtual table is the whole model.
    fn materialize_read_endpoint(fd: u32, endpoint: FdReadEndpoint) -> FdReadEndpoint {
        #[cfg(unix)]
        {
            if fd < Self::SHELL_FD_BASE {
                return endpoint;
            }
            match endpoint {
                FdReadEndpoint::File(file) => match Self::materialized_handle(fd, file.handle) {
                    Some(handle) => {
                        // rubash#3917: when the descriptor already
                        // sat on its number (raw == target — a dup
                        // of an adopted copy onto the copy's own
                        // parking number is the live case), the
                        // replacement below owns that number now;
                        // the source object must not close it on
                        // drop.
                        Self::mark_displaced_by_dup2(&file, fd);
                        FdReadEndpoint::File(Rc::new(FileFd {
                            handle,
                            closed: std::cell::Cell::new(false),
                            adopted: false,
                            path: file.path.clone(),
                            is_socket: file.is_socket,
                            datagram_buf: Default::default(),
                        }))
                    }
                    None => FdReadEndpoint::File(file),
                },
                FdReadEndpoint::CoprocStdout { pid, fd: file } => {
                    match Self::materialized_handle(fd, file.handle) {
                        Some(handle) => {
                            // rubash#3917: see the File arm above.
                            Self::mark_displaced_by_dup2(&file, fd);
                            FdReadEndpoint::CoprocStdout {
                                pid,
                                fd: Rc::new(FileFd {
                                    handle,
                                    closed: std::cell::Cell::new(false),
                                    adopted: false,
                                    path: file.path.clone(),
                                    is_socket: file.is_socket,
                                    datagram_buf: Default::default(),
                                }),
                            }
                        }
                        None => FdReadEndpoint::CoprocStdout { pid, fd: file },
                    }
                }
                other => other,
            }
        }
        #[cfg(not(unix))]
        {
            let _ = fd;
            endpoint
        }
    }

    /// rubash#3213: the write-side twin of
    /// materialize_read_endpoint.
    fn materialize_write_endpoint(fd: u32, endpoint: FdWriteEndpoint) -> FdWriteEndpoint {
        #[cfg(unix)]
        {
            if fd < Self::SHELL_FD_BASE {
                return endpoint;
            }
            match endpoint {
                FdWriteEndpoint::File(file) => match Self::materialized_handle(fd, file.handle) {
                    Some(handle) => {
                        // rubash#3917: see materialize_read_endpoint.
                        Self::mark_displaced_by_dup2(&file, fd);
                        FdWriteEndpoint::File(Rc::new(FileFd {
                            handle,
                            closed: std::cell::Cell::new(false),
                            adopted: false,
                            path: file.path.clone(),
                            is_socket: file.is_socket,
                            datagram_buf: Default::default(),
                        }))
                    }
                    None => FdWriteEndpoint::File(file),
                },
                FdWriteEndpoint::CoprocStdin { pid, fd: file } => {
                    match Self::materialized_handle(fd, file.handle) {
                        Some(handle) => {
                            // rubash#3917: see materialize_read_endpoint.
                            Self::mark_displaced_by_dup2(&file, fd);
                            FdWriteEndpoint::CoprocStdin {
                                pid,
                                fd: Rc::new(FileFd {
                                    handle,
                                    closed: std::cell::Cell::new(false),
                                    adopted: false,
                                    path: file.path.clone(),
                                    is_socket: file.is_socket,
                                    datagram_buf: Default::default(),
                                }),
                            }
                        }
                        None => FdWriteEndpoint::CoprocStdin { pid, fd: file },
                    }
                }
                other => other,
            }
        }
        #[cfg(not(unix))]
        {
            let _ = fd;
            endpoint
        }
    }

    /// rubash#3213: the kernel descriptor a departing arm carried
    /// is retired the moment the table drops the arm — GNU closes
    /// it when the redirect performs (redir.c:1264
    /// close_buffered_fd for r_close_this; the RX_UNDOABLE twins
    /// save a dup first but still close the ORIGINAL number), not
    /// when the last Rust reference happens to drop. Snapshot and
    /// undo stores (fd_var_apply_snapshot binds, pending-close
    /// restore stacks) clone entries and keep an Rc<FileFd> alive
    /// past the logical close; without an explicit retirement the
    /// materialized descriptor stayed open until process teardown
    /// — /proc/$$/fd listed a number GNU already reported closed —
    /// and the delayed Drop then risked closing a recycled number.
    /// Skipped while another table arm still shares the FileFd: a
    /// dup kept virtual holds ONE Rc across slots, and retiring it
    /// on one slot's close would kill the description the siblings
    /// still name. On non-unix targets there is no /proc view to
    /// keep honest, so the drop timing stays as it was.
    fn retire_read_arm(&self, fd: u32, endpoint: Option<FdReadEndpoint>) {
        #[cfg(unix)]
        {
            let file = endpoint.and_then(|endpoint| match endpoint {
                FdReadEndpoint::File(file) | FdReadEndpoint::CoprocStdout { fd: file, .. } => {
                    Some(file)
                }
                _ => None,
            });
            self.retire_file(fd, file);
        }
        #[cfg(not(unix))]
        {
            let _ = (fd, endpoint);
        }
    }

    /// The write-side twin of retire_read_arm.
    fn retire_write_arm(&self, fd: u32, endpoint: Option<FdWriteEndpoint>) {
        #[cfg(unix)]
        {
            let file = endpoint.and_then(|endpoint| match endpoint {
                FdWriteEndpoint::File(file) | FdWriteEndpoint::CoprocStdin { fd: file, .. } => {
                    Some(file)
                }
                _ => None,
            });
            self.retire_file(fd, file);
        }
        #[cfg(not(unix))]
        {
            let _ = (fd, endpoint);
        }
    }

    /// Close `file`'s descriptor at the logical close point (see
    /// retire_read_arm), unless another arm anywhere in the table
    /// still holds the same FileFd — a shared Rc is one open file
    /// description and retiring it here would dead-end the sibling
    /// bindings (their own close retires it later).
    #[cfg(unix)]
    fn retire_file(&self, fd: u32, file: Option<Rc<FileFd>>) {
        let _ = fd;
        let Some(file) = file else { return };
        if file.is_retired() {
            return;
        }
        let still_bound = self.entries.naming(file.handle).iter().any(|fd| {
            let Some(entry) = self.entries.get(fd) else {
                return false;
            };
            let read_shares = match &entry.read {
                Some(FdReadEndpoint::File(other))
                | Some(FdReadEndpoint::CoprocStdout { fd: other, .. }) => Rc::ptr_eq(other, &file),
                _ => false,
            };
            let write_shares = match &entry.write {
                Some(FdWriteEndpoint::File(other))
                | Some(FdWriteEndpoint::CoprocStdin { fd: other, .. }) => Rc::ptr_eq(other, &file),
                _ => false,
            };
            read_shares || write_shares
        });
        if !still_bound {
            file.close_now();
        }
    }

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

    pub(crate) fn read_text(
        &mut self,
        fd: u32,
        delimiter: char,
        char_limit: Option<usize>,
        exact: bool,
        escape_aware: bool,
        raw: bool,
    ) -> Option<String> {
        self.read_bytes(fd, delimiter, char_limit, exact, escape_aware, raw)
            .map(|bytes| bytes_to_shell_text(&bytes))
    }

    pub(crate) fn read_bytes(
        &mut self,
        fd: u32,
        delimiter: char,
        char_limit: Option<usize>,
        exact: bool,
        escape_aware: bool,
        raw: bool,
    ) -> Option<Vec<u8>> {
        self.read_error = None;
        let endpoint = self.entries.get(&fd)?.read.as_ref()?.resolve_promoted();
        self.sync_text_handout(fd);
        // rubash#1937: a directory descriptor fails every read with
        // EISDIR (read.def:911) — record the strerror the read
        // builtin's error channel renders, and serve no record.
        if matches!(endpoint, FdReadEndpoint::Directory) {
            self.read_error = Some("Is a directory".to_string());
            return None;
        }
        let coproc_pid = match &endpoint {
            FdReadEndpoint::CoprocStdout { pid, .. } => Some(*pid),
            _ => None,
        };
        let file = match &endpoint {
            FdReadEndpoint::File(file) | FdReadEndpoint::CoprocStdout { fd: file, .. } => {
                Some(file.clone())
            }
            _ => None,
        };
        if let Some(file) = file {
            return self.read_file_bytes(
                file,
                delimiter,
                char_limit,
                exact,
                escape_aware,
                raw,
                coproc_pid,
            );
        }
        let input = match endpoint {
            FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input) => input,
            _ => return None,
        };
        let mut input = input.borrow_mut();
        // rubash#1141: a materialized stream (process substitution) whose
        // production was timed is judged against the armed read deadline
        // exactly like a real pipe: GNU's consumer blocks in zread
        // (read.def) and the alarm fires at the deadline, so a record
        // whose bytes — or the EOF itself — only "arrive" after the
        // deadline is a timeout (128+SIGALRM at the read builtin), and
        // only the prefix that arrived in time may be served. The
        // schedule is consulted on every read (deadline or not) so the
        // virtual clock keeps accounting untimed consumption.
        let timing = input.timing.clone();
        if input.offset >= input.data.len() {
            if let Some(timing) = &timing {
                let mut timing = timing.borrow_mut();
                if timing.matches_len(input.data.len())
                    && matches!(
                        timing.judge(None, input.offset, self.read_deadline),
                        super::timed_input::TimedVerdict::Timeout { .. }
                    )
                {
                    self.read_timed_out = true;
                }
            }
            return None;
        }
        if char_limit == Some(0) {
            return Some(Vec::new());
        }
        // One scan of a byte window, returning (consumed, delimiter
        // found, delimiter length, char limit reached, payload length).
        // Runs once on the full remaining slice and, on a timing timeout,
        // once more on the in-time prefix. The scan itself is the shared
        // FdRecordScan replay of the GNU read loop (unit consumption,
        // first-byte delimiter compare, post-escape budget).
        let scan = |slice: &[u8]| -> (usize, bool, usize, bool, usize) {
            let mut scan =
                FdRecordScan::new(delimiter, self.read_delim_word_byte, char_limit, exact, raw);
            let mut consumed = 0;
            let mut delimiter_found = false;
            let mut delimiter_len = 0usize;
            let mut limit_reached = false;
            let mut result_len = 0usize;
            for (index, byte) in slice.iter().copied().enumerate() {
                let seq_end = scan.sequence_ending_at(slice, index + 1);
                consumed = index + 1;
                match scan.on_byte(byte, seq_end) {
                    FdScanAction::Data => {
                        result_len = index + 1;
                    }
                    FdScanAction::DataLimit => {
                        result_len = index + 1;
                        limit_reached = true;
                        break;
                    }
                    FdScanAction::Delimiter { drop } => {
                        result_len = index + 1 - drop;
                        delimiter_found = true;
                        delimiter_len = drop;
                        break;
                    }
                }
            }
            (
                consumed,
                delimiter_found,
                delimiter_len,
                limit_reached,
                result_len,
            )
        };
        let slice = &input.data[input.offset..];
        let (consumed, delimiter_found, _delimiter_len, limit_reached, result_len) = scan(slice);
        // read.def:949 eof rule: the slice ran out without the delimiter
        // (and without a -n/-N limit ending the record). Served-record
        // invariant: only a returned record may set the eof flag (see
        // read_file_bytes).
        if consumed == 0 {
            return None;
        }
        if let Some(timing) = &timing {
            let mut timing = timing.borrow_mut();
            if timing.matches_len(input.data.len()) {
                // A record that runs to the end of the materialized data
                // without delimiter or limit is bounded by the EOF, whose
                // arrival is the production duration.
                let record_end = if delimiter_found || limit_reached {
                    Some(input.offset + consumed)
                } else {
                    None
                };
                if let super::timed_input::TimedVerdict::Timeout { available_end } =
                    timing.judge(record_end, input.offset, self.read_deadline)
                {
                    let prefix = &input.data[input.offset..available_end];
                    let (p_consumed, _, _, _, p_result_len) = scan(prefix);
                    self.read_timed_out = true;
                    self.read_eof_no_delimiter = false;
                    let result = prefix[..p_result_len].to_vec();
                    input.offset += p_consumed;
                    return Some(result);
                }
            }
        }
        self.read_eof_no_delimiter = !delimiter_found && !limit_reached;
        let result = slice[..result_len].to_vec();
        input.offset += consumed;
        Some(result)
    }

    /// rubash#1141: preset a materialized endpoint's read offset (an
    /// fd-0 binding serving a process-substitution stream starts at the
    /// stream's shared offset, not at 0). No-op for other endpoint
    /// kinds.
    pub(crate) fn set_input_offset(&self, fd: u32, offset: usize) {
        if let Some(FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input)) =
            self.entries.get(&fd).and_then(|entry| entry.read.as_ref())
        {
            let mut input = input.borrow_mut();
            input.offset = offset.min(input.data.len());
        }
    }

    /// rubash#1141: attach a production schedule to a materialized
    /// Text/ProcessSubstitution endpoint (registered after the endpoint
    /// is opened, e.g. for a process-substitution fd). No-op for other
    /// endpoint kinds.
    pub(crate) fn set_input_timing(
        &mut self,
        fd: u32,
        timing: super::timed_input::SharedTimedInput,
    ) {
        if let Some(FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input)) =
            self.entries.get(&fd).and_then(|entry| entry.read.as_ref())
        {
            input.borrow_mut().timing = Some(timing);
        }
    }

    pub(crate) fn read_all_text(&mut self, fd: u32) -> Option<String> {
        self.read_all_bytes(fd)
            .map(|bytes| bytes_to_shell_text(&bytes))
    }

    /// Byte-wise ReadFile loop for handle-backed endpoints. Reads exactly
    /// up to the delimiter / character limit without over-consuming — the
    /// offset is shared across every duplicate of this file object, so
    /// prefetching would steal bytes from sibling slots (GNU zread reads
    /// one byte at a time off unbuffered fds for the same reason).
    // wide flat parameter list mirrors the upstream bash call shape
    #[allow(clippy::too_many_arguments)]
    fn read_file_bytes(
        &mut self,
        file: Rc<FileFd>,
        delimiter: char,
        char_limit: Option<usize>,
        exact: bool,
        escape_aware: bool,
        raw: bool,
        coproc_pid: Option<u32>,
    ) -> Option<Vec<u8>> {
        if char_limit == Some(0) {
            return Some(Vec::new());
        }
        // Seekable disk file without a read deadline: GNU buffers this
        // case (read.def:664-671 keeps unbuffered_read == 0 for non-tty,
        // non-pipe input and read.def:737 zreadc serves from a buffer),
        // then rewinds the descriptor to the consumed boundary at exit
        // (read.def:940 zsyncfd) so the shared offset lands exactly past
        // the record. Chunked reads + explicit rewind reproduce that
        // syscall profile — a 1-byte ReadFile loop would make a
        // while-read over a large file O(bytes) syscalls where GNU is
        // O(bytes/chunk). Deadline reads stay byte-wise (per-byte
        // wait_readable, read.def check_read_timeout).
        let is_disk = match self.read_kind_hint {
            Some((handle, _, disk)) if handle == file.handle => disk,
            _ => crate::fd::is_disk_file(file.handle),
        };
        // GNU general.c:634 fd_ispipe probes SEEK_CUR before buffered
        // input. Disk classification alone does not prove seekability.
        if self.read_deadline.is_none() && is_disk && self.can_rewind_reader(&file) {
            return self.read_file_bytes_buffered(
                file,
                delimiter,
                char_limit,
                exact,
                escape_aware,
                raw,
            );
        }
        let mut result = Vec::new();
        let mut consumed = false;
        let mut delimiter_found = false;
        let mut limit_reached = false;
        let mut source_eof = false;
        // The shared FdRecordScan replay of the GNU read loop (unit
        // consumption, first-byte delimiter compare, post-escape
        // budget), as in read_bytes.
        let mut scan =
            FdRecordScan::new(delimiter, self.read_delim_word_byte, char_limit, exact, raw);
        let is_datagram = file.is_datagram();
        loop {
            let byte = if is_datagram {
                // rubash#4482: pop the overage buffer first (the RefMut is
                // dropped before any recv below re-borrows to extend it).
                let buffered = file.datagram_buf.borrow_mut().pop_front();
                if let Some(buffered) = buffered {
                    buffered
                } else {
                    // read.def check_read_timeout + shtimer_select: each
                    // byte read is bounded by the remaining deadline.
                    if let Some(deadline) = self.read_deadline {
                        let now = std::time::Instant::now();
                        let timed_out = now >= deadline
                            || crate::fd::wait_readable(file.handle, deadline - now)
                                == crate::fd::ReadWait::Timeout;
                        if timed_out {
                            self.read_timed_out = true;
                            break;
                        }
                    }
                    // rubash#4482: receive a full UDP datagram (up to max
                    // payload 65535 bytes) in one recv so Winsock never
                    // fails with WSAEMSGSIZE and POSIX never drops the tail.
                    match crate::fd::read_some(file.handle, 65536) {
                        Ok(buf) if buf.is_empty() => {
                            source_eof = true;
                            break;
                        }
                        Ok(buf) => {
                            let mut iter = buf.into_iter();
                            let Some(first) = iter.next() else {
                                source_eof = true;
                                break;
                            };
                            file.datagram_buf.borrow_mut().extend(iter);
                            first
                        }
                        Err(error) => {
                            // A hard read failure (EISDIR on a directory
                            // descriptor, EIO, ...) is NOT EOF: GNU
                            // read.def:911 reports it (`read: 0: read
                            // error: Is a directory`) and fails the
                            // builtin. Record the first such failure for
                            // the read builtin's None handling
                            // (rubash#1495); bytes already consumed keep
                            // the plain partial-record path.
                            if result.is_empty() && self.read_error.is_none() {
                                self.read_error = Some(crate::posix_errors::message(&error));
                            }
                            break;
                        }
                    }
                }
            } else {
                // read.def check_read_timeout + shtimer_select: each byte read
                // is bounded by the remaining deadline.
                if let Some(deadline) = self.read_deadline {
                    let now = std::time::Instant::now();
                    let timed_out = now >= deadline
                        || crate::fd::wait_readable(file.handle, deadline - now)
                            == crate::fd::ReadWait::Timeout;
                    if timed_out {
                        self.read_timed_out = true;
                        break;
                    }
                }
                match crate::fd::read_some(file.handle, 1) {
                    Ok(buf) if buf.is_empty() => {
                        source_eof = true;
                        break;
                    }
                    Ok(buf) => buf[0],
                    Err(error) => {
                        // A hard read failure (EISDIR on a directory
                        // descriptor, EIO, ...) is NOT EOF: GNU read.def:911
                        // reports it (`read: 0: read error: Is a directory`)
                        // and fails the builtin. Record the first such
                        // failure for the read builtin's None handling
                        // (rubash#1495); bytes already consumed keep the
                        // plain partial-record path.
                        if result.is_empty() && self.read_error.is_none() {
                            self.read_error = Some(crate::posix_errors::message(&error));
                        }
                        break;
                    }
                }
            };
            consumed = true;
            result.push(byte);
            let seq_end = scan.sequence_ending_at(&result, result.len());
            match scan.on_byte(byte, seq_end) {
                FdScanAction::Data => {}
                FdScanAction::DataLimit => {
                    limit_reached = true;
                    break;
                }
                FdScanAction::Delimiter { drop } => {
                    // The delimiter is consumed but not returned.
                    result.truncate(result.len() - drop);
                    delimiter_found = true;
                    break;
                }
            }
        }
        if source_eof {
            if let Some(pid) = coproc_pid {
                self.read_coproc_pipe_eof = Some(pid);
            }
        }
        // EOF with zero bytes read must surface as None — `read` at EOF
        // exits 1, distinct from an empty line (delimiter consumed).
        // read.def:949 eof rule: the stream ended without the delimiter
        // (a -n/-N limit ending the record is not EOF). The flag is a
        // property of the SERVED record only: a reader that yields no
        // record must not leave it set, or a later fallback path's record
        // (e.g. FUNCTION_STDIN after this endpoint was probed empty —
        // `exec 0</dev/null; while read w; done <<EOF`) inherits a bogus
        // EOF status and the loop exits after zero iterations.
        if !consumed {
            return None;
        }
        self.read_eof_no_delimiter = !delimiter_found && !limit_reached && !self.read_timed_out;
        Some(result)
    }

    fn can_rewind_reader(&mut self, file: &Rc<FileFd>) -> bool {
        if self.seekable_reader.ptr_eq(&Rc::downgrade(file)) {
            return true;
        }
        if crate::fd::file_position(file.handle).is_err() {
            return false;
        }
        self.seekable_reader = Rc::downgrade(file);
        true
    }

    /// Chunked record read for seekable disk files (see read_file_bytes):
    /// read 8 KiB chunks, scan for the delimiter / char limit, then seek
    /// the shared handle back to the consumed boundary — zreadc + zsyncfd
    /// parity (read.def:737, :940). Byte accounting matches the byte-wise
    /// loop exactly (the shared FdRecordScan replay: delimiter consumed
    /// but not returned in non-exact mode; the budget counts completed
    /// read_mbchar units).
    fn read_file_bytes_buffered(
        &mut self,
        file: Rc<FileFd>,
        delimiter: char,
        char_limit: Option<usize>,
        exact: bool,
        _escape_aware: bool,
        raw: bool,
    ) -> Option<Vec<u8>> {
        // GNU read.def zsyncfd: read a chunk at the live shared offset, then
        // rewind RELATIVELY over the unconsumed suffix. No origin query is
        // needed and every record is served from bytes read by this call,
        // so the shared offset and the data can never go stale.
        let mut result: Vec<u8> = Vec::new();
        let mut consumed = false;
        let mut delimiter_found = false;
        let mut limit_reached = false;
        let mut rewind: Option<u64> = None;
        // GNU builtins/read.def:834 read_builtin, :1193-1209 read_mbchar:
        // NUL is never a UTF-8 continuation. Even after a malformed lead
        // byte it is pushed back for the delimiter test. With -r and no
        // character budget, the first NUL alone decides the boundary.
        let raw_nul = raw
            && !exact
            && char_limit.is_none()
            && delimiter == '\0'
            && self.read_delim_word_byte.unwrap_or(0) == 0;
        let mut scan = (!raw_nul).then(|| {
            FdRecordScan::new(delimiter, self.read_delim_word_byte, char_limit, exact, raw)
        });
        'chunks: loop {
            // All previous chunks were consumed in full. Only result and
            // scan carry state across reads; keep the prefetched suffix
            // in the current chunk until the shared offset is rewound.
            let chunk = match crate::fd::read_some(file.handle, 8192) {
                Ok(chunk) if chunk.is_empty() => break,
                Ok(chunk) => chunk,
                Err(error) => {
                    // rubash#3777: the byte-wise loop records the first
                    // hard read error on an otherwise empty record
                    // (rubash#1495); the buffered loop swallowed it, so
                    // a directory bound to the fd read as silent EOF
                    // instead of `read: 0: read error: Is a directory`
                    // (read.def:911). Bytes already consumed keep the
                    // plain partial-record path, as in the byte-wise arm.
                    if result.is_empty() && self.read_error.is_none() {
                        self.read_error = Some(crate::posix_errors::message(&error));
                    }
                    break;
                }
            };
            let Some(scan) = &mut scan else {
                consumed = true;
                let mut chunk = chunk;
                if let Ok(record) = std::ffi::CStr::from_bytes_until_nul(&chunk) {
                    let end = record.to_bytes().len();
                    // GNU lib/sh/zread.c:294 zsyncfd rewinds the unread suffix.
                    rewind = Some((chunk.len() - end - 1) as u64);
                    chunk.truncate(end);
                    delimiter_found = true;
                }
                // Reuse the read allocation for the first chunk. Never
                // keep the prefetched suffix for a later command.
                if result.is_empty() {
                    result = chunk;
                } else {
                    result.extend_from_slice(&chunk);
                }
                if delimiter_found {
                    break;
                }
                continue;
            };
            for (index, &byte) in chunk.iter().enumerate() {
                consumed = true;
                result.push(byte);
                let seq_end = scan.sequence_ending_at(&result, result.len());
                match scan.on_byte(byte, seq_end) {
                    FdScanAction::Data => {}
                    FdScanAction::DataLimit => {
                        limit_reached = true;
                        rewind = Some((chunk.len() - index - 1) as u64);
                        break 'chunks;
                    }
                    FdScanAction::Delimiter { drop } => {
                        // Delimiter consumed but not returned; everything
                        // after its end position is prefetched data to
                        // rewind over.
                        result.truncate(result.len() - drop);
                        delimiter_found = true;
                        rewind = Some((chunk.len() - index - 1) as u64);
                        break 'chunks;
                    }
                }
            }
        }
        if let Some(back) = rewind.filter(|&back| back > 0) {
            if let Err(error) = crate::fd::seek_back(file.handle, back) {
                self.seekable_reader = std::rc::Weak::new();
                self.read_error = Some(crate::posix_errors::message(&error));
                return None;
            }
        }
        if !consumed {
            return None;
        }
        // read.def:949 eof rule: the stream ended before the delimiter (a
        // -n/-N limit ending the record is not EOF). The byte-wise path
        // (:553) and the in-memory path (:454) both set this; the seekable
        // fast path used to serve the trailing partial record with the flag
        // still clear, so `{ read l; } < f` and `read l <&9` reported
        // success at EOF-without-newline and `while read` ran one extra
        // iteration (niubash#701).
        self.read_eof_no_delimiter = !delimiter_found && !limit_reached && !self.read_timed_out;
        Some(result)
    }

    pub(crate) fn read_all_bytes(&mut self, fd: u32) -> Option<Vec<u8>> {
        let endpoint = self.entries.get(&fd)?.read.as_ref()?.resolve_promoted();
        self.sync_text_handout(fd);
        if let FdReadEndpoint::File(file) | FdReadEndpoint::CoprocStdout { fd: file, .. } = endpoint
        {
            // rubash#4482: serve any buffered datagram overage first, and
            // read datagram sockets in full-datagram chunks (65535-byte max
            // payload) so Winsock never rejects a small recv with
            // WSAEMSGSIZE.
            let mut out: Vec<u8> = file.datagram_buf.borrow_mut().drain(..).collect();
            let chunk_size = if file.is_datagram() { 65536 } else { 8192 };
            loop {
                match crate::fd::read_some(file.handle, chunk_size) {
                    Ok(buf) if buf.is_empty() => break,
                    Ok(buf) => out.extend_from_slice(&buf),
                    Err(error) => {
                        // rubash#2101: a hard read error on an
                        // otherwise empty drain is a fact a caller
                        // may own — the same first-error discipline
                        // read_file_bytes keeps for the read builtin
                        // (rubash#1495). A directory bound to the fd
                        // reads EISDIR; swallowing it made a draining
                        // consumer (the emulated cat) report success
                        // where GNU's reader fails with its own
                        // diagnostic. read_bytes resets the slot at
                        // entry, so recording here cannot leak into an
                        // unrelated later read.
                        if out.is_empty() && self.read_error.is_none() {
                            self.read_error = Some(crate::posix_errors::message(&error));
                        }
                        break;
                    }
                }
            }
            return Some(out);
        }
        let input = match endpoint {
            FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input) => input,
            _ => return None,
        };
        let mut input = input.borrow_mut();
        let result = input.data.get(input.offset..)?.to_vec();
        input.offset = input.data.len();
        Some(result)
    }

    /// GNU redir.c: a consumer handed this fd's stream through a dup owns
    /// the shared offset — bytes it took are gone for the next reader
    /// (procsub.tests count_lines: five `wc -l < $1` calls see 1,0,0,0,0).
    /// `&self` variant of consume_all_text for the pure-read serving
    /// paths (Text/ProcessSubstitution carry their offset in a RefCell).
    pub(crate) fn drain_input_to_eof(&self, fd: u32) {
        let endpoint = self
            .entries
            .get(&fd)
            .and_then(|entry| entry.read.as_ref().map(FdReadEndpoint::resolve_promoted));
        if let Some(FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input)) =
            endpoint
        {
            let mut input = input.borrow_mut();
            input.offset = input.data.len();
        }
    }

    /// rubash#4729: record a carrier hand-out on a text endpoint
    /// (see [`Self::sync_text_handout`]). A later hand-out replaces
    /// the record: the superseded carrier's consumption up to that
    /// moment has already been folded in by the snapshot sync that
    /// precedes every materialization.
    pub(crate) fn record_text_handout(&self, fd: u32, carrier: Rc<FileFd>, base: usize) {
        let endpoint = self.entries.get(&fd).and_then(|entry| entry.read.clone());
        if let Some(FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input)) =
            endpoint
        {
            input.borrow_mut().handout = Some(TextHandout { carrier, base });
        }
    }

    /// rubash#4729: fold a handed-out carrier's real consumption
    /// back into the in-memory cursor before the cursor is
    /// consulted. The carrier a background / procsub / coproc child
    /// was handed is a real file whose kernel position the child's
    /// duplicate shares (GNU's shared open file description), so
    /// the position's advance past the hand-out base is exactly
    /// what the child actually read — no more (a child that never
    /// reads moves nothing; the rubash#4720 item-4 hand-out drain
    /// moved the cursor to EOF regardless, rubash#4729) and no
    /// less (a child that reads to EOF consumes the stream for the
    /// next reader, rubash#4598 item 4). The fold is monotonic:
    /// bytes the parent itself read since hand-out are never
    /// rewound. A carrier observed at its end retires the record,
    /// so its handle is not held past its usefulness.
    pub(crate) fn sync_text_handout(&self, fd: u32) {
        let endpoint = self.entries.get(&fd).and_then(|entry| entry.read.clone());
        let input = match endpoint {
            Some(FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input)) => input,
            _ => return,
        };
        let mut input = input.borrow_mut();
        let Some(handout) = input.handout.take() else {
            return;
        };
        let carrier_pos = crate::fd::file_position(handout.carrier.handle).unwrap_or(0);
        let candidate = handout
            .base
            .saturating_add(carrier_pos as usize)
            .min(input.data.len());
        if candidate > input.offset {
            input.offset = candidate;
        }
        if candidate < input.data.len() {
            input.handout = Some(handout);
        }
    }

    pub(crate) fn consume_all_text(&mut self, fd: u32) -> Option<usize> {
        let endpoint = self.entries.get(&fd)?.read.as_ref()?.resolve_promoted();
        endpoint.consume_deferred()
    }

    /// Current read offset of a materialized (Text /
    /// ProcessSubstitution) endpoint, without copying its bytes.
    /// Callers that only mirror the cursor (the `read` builtin's
    /// per-record offset write-back, scope restore, existence probes)
    /// must use this rather than [`Self::input_snapshot`]: GNU serves
    /// each record off the shared descriptor cursor in O(record)
    /// (read.def zreadc), so consulting the cursor after a record
    /// must not clone and re-convert the whole stream — doing so made
    /// every `read` on a procsub endpoint cost O(stream), i.e.
    /// `while read; done < <(...)` quadratic in the stream size
    /// (perf-round F6: subst.lad_procsub_read@20000 at 27x GNU).
    pub(crate) fn input_offset(&self, fd: u32) -> Option<usize> {
        self.sync_text_handout(fd);
        let endpoint = self.entries.get(&fd)?.read.as_ref()?.resolve_promoted();
        let input = match endpoint {
            FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input) => input,
            _ => return None,
        };
        let offset = input.borrow().offset;
        Some(offset)
    }

    pub(crate) fn input_snapshot_bytes(&self, fd: u32) -> Option<(Vec<u8>, usize)> {
        self.sync_text_handout(fd);
        let endpoint = self.entries.get(&fd)?.read.as_ref()?.resolve_promoted();
        let input = match endpoint {
            FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input) => input,
            _ => return None,
        };
        let input = input.borrow();
        Some((input.data.clone(), input.offset))
    }

    /// rubash#1952: drain a live File read endpoint (a streamed
    /// procsub's pipe, an exec-bound file) from its current offset to
    /// EOF through the shared OS handle — the &self counterpart of
    /// read_all_bytes for expansion-time readers (the comsub
    /// quick-read ladder) that cannot take &mut. The reads advance
    /// the shared offset, exactly like a GNU fork child's reads.
    pub(crate) fn read_file_endpoint_bytes(&self, fd: u32) -> Option<Vec<u8>> {
        let FdReadEndpoint::File(file) = self.read_endpoint(fd)? else {
            return None;
        };
        let mut out = Vec::new();
        loop {
            match crate::fd::read_some(file.handle, 8192) {
                Ok(buf) if buf.is_empty() => break,
                Ok(buf) => out.extend_from_slice(&buf),
                Err(_) => break,
            }
        }
        Some(out)
    }

    pub(crate) fn input_snapshot(&self, fd: u32) -> Option<(String, usize)> {
        self.input_snapshot_bytes(fd)
            .map(|(bytes, offset)| (bytes_to_shell_text(&bytes), offset))
    }

    /// Pull one `\n`-terminated line from a buffered text read endpoint,
    /// advancing the shared offset so the `read` builtin and the script
    /// driver consume the fd sequentially like GNU's buffered fd-0 stream
    /// (input.c bash_input). Returns `None` when the fd is not a buffered
    /// text endpoint, `Some(vec![])` at end of the buffer.
    pub(crate) fn take_buffered_input_line(&self, fd: u32) -> Option<Vec<u8>> {
        self.sync_text_handout(fd);
        let resolved = self
            .entries
            .get(&fd)
            .filter(|entry| !entry.closed)
            .and_then(|entry| entry.read.as_ref().map(FdReadEndpoint::resolve_promoted));
        if let Some(FdReadEndpoint::File(file) | FdReadEndpoint::CoprocStdout { fd: file, .. }) =
            resolved
        {
            let mut line = Vec::new();
            loop {
                match crate::fd::read_some(file.handle, 1) {
                    Ok(buf) if buf.is_empty() => break,
                    Ok(buf) => {
                        line.push(buf[0]);
                        if buf[0] == b'\n' {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            if line.is_empty() {
                return None;
            }
            return Some(line);
        }
        let input = match self
            .entries
            .get(&fd)
            .filter(|entry| !entry.closed)?
            .read
            .as_ref()?
        {
            FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input) => {
                input.clone()
            }
            _ => return None,
        };
        let mut input = input.borrow_mut();
        if input.offset >= input.data.len() {
            return Some(Vec::new());
        }
        let rest = &input.data[input.offset..];
        let line_len = rest
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(rest.len(), |position| position + 1);
        let line = rest[..line_len].to_vec();
        input.offset += line_len;
        Some(line)
    }

    pub(crate) fn output_endpoint(&self, fd: u32) -> Option<FdWriteEndpoint> {
        self.entries.get(&fd)?.write.clone()
    }

    /// `materialize_for_child()[fd].read` for one descriptor, without
    /// materializing the rest of the table (rubash#3232: every function
    /// call asked for fd 0 through the whole-table snapshot).
    pub(crate) fn materialize_read_of(&self, fd: u32) -> Option<MaterializedRead> {
        let entry = self.entries.get(&fd).filter(|entry| !entry.closed)?;
        entry.read.as_ref().map(materialize_read)
    }

    #[cfg(test)]
    pub(crate) fn materialize_for_child(&self) -> BTreeMap<u32, MaterializedFd> {
        self.entries
            .iter()
            .filter(|(_, entry)| !entry.closed)
            .map(|(fd, entry)| {
                let read = entry.read.as_ref().map(materialize_read);
                let write = entry.write.as_ref().map(|endpoint| match endpoint {
                    FdWriteEndpoint::Stdout => MaterializedWrite::Stdout,
                    FdWriteEndpoint::Stderr => MaterializedWrite::Stderr,
                    FdWriteEndpoint::File(file) => MaterializedWrite::File(file.path.clone()),
                    FdWriteEndpoint::CoprocStdin { pid, .. } => {
                        MaterializedWrite::CoprocStdin(*pid)
                    }
                    FdWriteEndpoint::ProcessSubstitution { path, command, .. } => {
                        MaterializedWrite::ProcessSubstitution {
                            path: path.clone(),
                            command: command.clone(),
                        }
                    }
                    FdWriteEndpoint::FullDevice => {
                        // rubash#1898: materializing a /dev/full
                        // binding for a child stage hands it an
                        // absorbed sink file — the ENOSPC failure
                        // profile cannot cross this boundary (the
                        // in-shell write faces carry it exactly);
                        // GNU hands the child the real device.
                        let path = std::env::temp_dir().join(format!(
                            "rubash-full-sink-{}-{}",
                            std::process::id(),
                            fd
                        ));
                        let _ = std::fs::File::create(&path);
                        MaterializedWrite::File(path)
                    }
                    FdWriteEndpoint::ProcContentWrite => {
                        // rubash#2042: same boundary as FullDevice —
                        // the child gets an absorbed sink file; the
                        // EINVAL write profile cannot cross into a
                        // child handle (the in-shell write faces
                        // carry it exactly); GNU hands the child the
                        // real procfs entry.
                        let path = std::env::temp_dir().join(format!(
                            "rubash-proc-sink-{}-{}",
                            std::process::id(),
                            fd
                        ));
                        let _ = std::fs::File::create(&path);
                        MaterializedWrite::File(path)
                    }
                    FdWriteEndpoint::PipeChannel(_) => {
                        // rubash#2385: same boundary as FullDevice —
                        // the in-memory queue cannot cross the spawn
                        // boundary, so a child inheriting a
                        // complementary write fd gets an absorbed
                        // sink file; the in-shell write faces append
                        // to the queue exactly. (Kernel-pipe
                        // complementary ends are plain File endpoints
                        // and DO reach children as working
                        // descriptors.) GNU hands the child the real
                        // pipe write end.
                        let path = std::env::temp_dir().join(format!(
                            "rubash-channel-sink-{}-{}",
                            std::process::id(),
                            fd
                        ));
                        let _ = std::fs::File::create(&path);
                        MaterializedWrite::File(path)
                    }
                });
                (*fd, MaterializedFd { read, write })
            })
            .collect()
    }

    /// Bind `fd` to `endpoint`, write-only like `open_output`, for one
    /// builtin, leaving the displaced descriptions open. `return_output`
    /// must follow.
    pub(crate) fn lend_output(&mut self, fd: u32, endpoint: FdWriteEndpoint) -> LentOutput {
        let alias = self.stdout_alias_generation.remove(&fd);
        let dynamic = self.entries.get(&fd).is_some_and(|entry| entry.dynamic);
        let prior = self.entries.insert(
            fd,
            FdEntry {
                read: None,
                write: Some(endpoint),
                closed: false,
                dynamic,
            },
        );
        LentOutput { fd, prior, alias }
    }

    pub(crate) fn return_output(&mut self, lent: LentOutput) {
        let LentOutput { fd, prior, alias } = lent;
        match prior {
            Some(entry) => self.entries.insert(fd, entry),
            None => self.entries.remove(&fd),
        };
        if let Some(generation) = alias {
            self.stdout_alias_generation.insert(fd, generation);
        }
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

fn materialize_read(endpoint: &FdReadEndpoint) -> MaterializedRead {
    let resolved = endpoint.resolve_promoted();
    match &resolved {
        FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input) => {
            let input = input.borrow();
            MaterializedRead::Bytes(input.data[input.offset..].to_vec())
        }
        FdReadEndpoint::File(file) => MaterializedRead::File(file.path.clone()),
        FdReadEndpoint::InheritedProcessStdin => MaterializedRead::InheritedProcessStdin,
        FdReadEndpoint::CoprocStdout { pid, .. } => MaterializedRead::CoprocStdout(*pid),
        FdReadEndpoint::Directory => {
            // rubash#1937: the snapshot has no directory
            // shape; the rebound fd reads as empty
            // instead of failing EISDIR (cross-boundary
            // residual — the in-shell faces are exact).
            MaterializedRead::Bytes(Vec::new())
        }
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
