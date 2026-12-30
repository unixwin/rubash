use super::*;

impl FdTable {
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
    pub(super) fn evict_adopted_copy_from(&mut self, target: crate::fd::HANDLE) -> bool {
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
    /// A kernel-backed source (File/Coproc) comes back as arms naming the
    /// placed number: the kernel already shares the open file description,
    /// and the slot must own its descriptor for a close to reach it. A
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
    pub(super) fn place_persistent_dup_arms(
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
        // The slot owns the descriptor just placed: rebuild the arms
        // that named the source on the new number, so closing the slot
        // closes it (redir.c:1267 close_buffered_fd). One FileFd serves
        // both arms, because it is one kernel descriptor.
        let mut placed: Option<Rc<FileFd>> = None;
        let mut own = |file: Rc<FileFd>| {
            if file.handle != source {
                return file;
            }
            placed
                .get_or_insert_with(|| {
                    Rc::new(FileFd {
                        handle: to,
                        closed: std::cell::Cell::new(false),
                        adopted: false,
                        path: file.path.clone(),
                        is_socket: file.is_socket,
                        datagram_buf: Default::default(),
                    })
                })
                .clone()
        };
        let read = read.map(|arm| match arm {
            FdReadEndpoint::File(f) => FdReadEndpoint::File(own(f)),
            FdReadEndpoint::CoprocStdout { pid, fd } => {
                FdReadEndpoint::CoprocStdout { pid, fd: own(fd) }
            }
            other => other,
        });
        let write = write.map(|arm| match arm {
            FdWriteEndpoint::File(f) => FdWriteEndpoint::File(own(f)),
            FdWriteEndpoint::CoprocStdin { pid, fd } => {
                FdWriteEndpoint::CoprocStdin { pid, fd: own(fd) }
            }
            other => other,
        });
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
    pub(super) fn mark_displaced_by_dup2(file: &Rc<FileFd>, fd: u32) {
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
    pub(super) fn place_persistent_read_endpoint(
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
    pub(super) fn place_persistent_write_endpoint(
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
    pub(super) fn place_persistent_readwrite_endpoint(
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
    pub(super) fn materialize_read_endpoint(fd: u32, endpoint: FdReadEndpoint) -> FdReadEndpoint {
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
    pub(super) fn materialize_write_endpoint(
        fd: u32,
        endpoint: FdWriteEndpoint,
    ) -> FdWriteEndpoint {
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
    pub(super) fn retire_read_arm(&self, fd: u32, endpoint: Option<FdReadEndpoint>) {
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
    pub(super) fn retire_write_arm(&self, fd: u32, endpoint: Option<FdWriteEndpoint>) {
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
}
