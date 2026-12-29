use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

#[derive(Debug, Clone)]
pub(crate) struct TextInput {
    pub(super) data: Vec<u8>,
    pub(super) offset: usize,
    /// rubash#1141: production schedule of this materialized stream
    /// (process-substitution bodies), judged against the armed read
    /// deadline in `read_bytes` — see timed_input.rs.
    pub(super) timing: Option<crate::executor::timed_input::SharedTimedInput>,
    /// rubash#2502: the on-disk file this buffered copy was
    /// materialized FROM, when the replaced endpoint was a regular
    /// file that an alias-spelling open re-opens fresh
    /// (`FileFd::reopens_fresh`). The stage-0 materialization
    /// (pipeline_exec::materialize_stage0_alias_source) replaces a
    /// drained handle-backed endpoint with this copy; without the
    /// origin, the descriptor's identity is lost and a later
    /// `< /dev/fd/N` open of the same slot falls to the copy's
    /// remainder instead of GNU's fresh open of the file
    /// (redir.c:725 — the alias spelling is a plain open of the
    /// magic link). Only the stage-0 materialization sets it; every
    /// other TextInput (heredocs, mirrors, channels) leaves it None.
    pub(super) origin_path: Option<PathBuf>,
    /// rubash#4729: the live carrier hand-out of this stream, when a
    /// background / procsub / coproc child was handed the stream
    /// through `FdTable::materialize_ambient_text_fd` and the
    /// hand-out's consumption has not been fully written back yet.
    /// Cursor consultations fold the carrier's real consumption back
    /// first (`FdTable::sync_text_handout`): GNU's shared offset
    /// moves only when a process actually reads, so the hand-out
    /// alone must not move it — the rubash#4720 item-4 hand-out
    /// drain did, emptying streams whose child never read.
    pub(super) handout: Option<TextHandout>,
    /// rubash#4696: when `promote_ambient_numbered_text_inputs` promotes
    /// this stream to a kernel `FileFd`, record it here so any alias
    /// parked on a redirect save stack adopts the same `FileFd` when
    /// restored.
    pub(in crate::executor) promoted: Option<Rc<FileFd>>,
}

/// rubash#4729: one live hand-out of a text stream to a child
/// through the materialized carrier file (see
/// `FdTable::materialize_ambient_text_fd`). The carrier is a real
/// file whose kernel position the child's duplicate shares — GNU's
/// shared open file description — so the child's consumption is
/// observable after the fact as the carrier position's advance.
/// `base` is the parent cursor at hand-out time; carrier position
/// 0 corresponds to `base`.
#[derive(Debug, Clone)]
pub(crate) struct TextHandout {
    pub(super) carrier: Rc<FileFd>,
    pub(super) base: usize,
}

impl TextInput {
    /// rubash#2385: append bytes at the stream's tail — the write
    /// half of a complementary-end open (see
    /// `FdWriteEndpoint::PipeChannel`). The read cursor never moves:
    /// GNU's write() into a pipe lands behind every byte already in
    /// the stream, consumed or not (probe y05: a partially-read
    /// stream serves its remainder first, then the appended bytes).
    pub(crate) fn append_bytes(&mut self, bytes: &[u8]) {
        self.data.extend_from_slice(bytes);
    }

    /// A fresh in-memory stream over already-materialized bytes
    /// (the mapfile record source's shared cursor, rubash#3660).
    pub(crate) fn from_data(data: Vec<u8>) -> Self {
        Self {
            data,
            offset: 0,
            timing: None,
            origin_path: None,
            handout: None,
            promoted: None,
        }
    }

    pub(crate) fn data(&self) -> &[u8] {
        &self.data
    }

    pub(crate) fn offset(&self) -> usize {
        self.offset
    }

    pub(crate) fn set_offset(&mut self, offset: usize) {
        self.offset = offset;
    }
}

/// rubash#2385: one complementary (write) end of an in-memory byte
/// channel — a handle onto the SAME `TextInput` queue a read
/// endpoint serves. Identity is the queue allocation itself
/// (pointer equality): two ends are "the same endpoint" exactly
/// when they append to the same stream, which is what the endpoint
/// equality consumers (dup bookkeeping, target merging) mean.
#[derive(Debug, Clone)]
pub(crate) struct PipeChannelEnd(pub Rc<RefCell<TextInput>>);

impl PipeChannelEnd {
    /// Append at the shared queue's tail (see
    /// `TextInput::append_bytes`).
    pub(crate) fn append(&self, bytes: &[u8]) {
        self.0.borrow_mut().append_bytes(bytes);
    }
}

impl PartialEq for PipeChannelEnd {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for PipeChannelEnd {}

/// A real kernel object behind a file-backed fd. `Rc`-shared across dup'd
/// slots and fork'd (cloned) fd tables so the file offset stays shared —
/// POSIX open file description semantics (governance doc 3.6, P6/P10).
#[derive(Debug)]
pub(crate) struct FileFd {
    pub(crate) handle: crate::fd::HANDLE,
    /// rubash#3213: set once the kernel descriptor behind `handle`
    /// is retired at the logical close point (see close_now). GNU
    /// closes the descriptor when the redirect performs it
    /// (redir.c:1264 close_buffered_fd), not when the last
    /// userspace reference happens to drop — a snapshot's stale
    /// Rc<FileFd> (fd_var_apply_snapshot binds, pending-close
    /// undo stacks) used to keep the materialized descriptor open
    /// past `exec {v}>&-` and the varredir_close command-end drain,
    /// leaking the number into /proc/$$/fd. The flag also keeps a
    /// stale holder's later Drop from re-closing a recycled number.
    pub(crate) closed: std::cell::Cell<bool>,
    /// rubash#3917: this handle is a startup-adopted copy of an
    /// inherited descriptor (see register_inherited_process_fds).
    /// The copy is the executor's private duplicate (rubash#1838),
    /// parked on whatever kernel number the adoption dup landed
    /// on — a number the shell never promised to keep. When a
    /// materialization or placement needs that exact number, the
    /// copy is relocated out of the way (evict_adopted_copy_from)
    /// instead of refusing the bind: GNU has no such copy at all
    /// (its table names the inherited descriptor by its own
    /// number, redir.c:1160), and GNU itself relocates internal
    /// descriptors that would collide with a needed number
    /// (move_to_high_fd, general.c:702). Only adopted copies are
    /// evictable; a real binding's handle is never relocated. The
    /// copy is relocated, never borrowed: the table never names a
    /// descriptor it does not own, so no engine lifecycle can
    /// close a host or sibling-session descriptor by number
    /// (rubash#1838).
    pub(crate) adopted: bool,
    pub(crate) path: PathBuf,
    /// rubash#4211: `handle` is a Winsock SOCKET — the close/dup
    /// primitives differ on Windows (`closesocket` /
    /// `OwnedSocket::try_clone`, never `CloseHandle` /
    /// `DuplicateHandle` on a socket under a non-IFS LSP). On unix
    /// both spellings are the same syscall and the flag is pure
    /// bookkeeping.
    pub(crate) is_socket: bool,
    /// rubash#4482: per-open-file-description overage buffer for datagram
    /// sockets (`/dev/udp/...`). Winsock rejects a `recv` smaller than the
    /// pending datagram with `WSAEMSGSIZE` (and POSIX truncates the tail),
    /// so datagram reads pull a full datagram once and serve bytes from
    /// this buffer until drained. `Rc<FileFd>` shares it across dup'd fds.
    pub(crate) datagram_buf: std::cell::RefCell<std::collections::VecDeque<u8>>,
}

impl PartialEq for FileFd {
    fn eq(&self, other: &Self) -> bool {
        self.handle == other.handle
            && self.closed == other.closed
            && self.adopted == other.adopted
            && self.path == other.path
            && self.is_socket == other.is_socket
    }
}
impl Eq for FileFd {}

impl FileFd {
    /// rubash#4482: whether this descriptor backs a connected UDP datagram
    /// socket (`/dev/udp/host/port`). GNU bash on Unix uses byte-wise
    /// read(2) on /dev/udp (locked by
    /// issue2793_udp_fd_sends_datagram_and_reads_reply). On Windows,
    /// Winsock fails small-buffer recv() with WSAEMSGSIZE and discards
    /// the entire datagram (#4482), so buffer full datagrams on Windows.
    pub(crate) fn is_datagram(&self) -> bool {
        cfg!(windows)
            && self.is_socket
            && self
                .path
                .to_str()
                .is_some_and(|path| path.starts_with("/dev/udp/"))
    }

    pub(crate) fn open_read(path: PathBuf) -> std::io::Result<Rc<Self>> {
        crate::fd::open_file_read(&path).map(|handle| {
            Rc::new(Self {
                handle,
                closed: std::cell::Cell::new(false),
                adopted: false,
                path,
                is_socket: false,
                datagram_buf: Default::default(),
            })
        })
    }

    pub(crate) fn open_write(
        path: PathBuf,
        append: bool,
        create_new: bool,
    ) -> std::io::Result<Rc<Self>> {
        let handle = if create_new {
            crate::fd::open_file_create_new(&path)
        } else if append {
            crate::fd::open_file_append(&path)
        } else {
            crate::fd::open_file_write_trunc(&path)
        }?;
        Ok(Rc::new(Self {
            handle,
            closed: std::cell::Cell::new(false),
            adopted: false,
            path,
            is_socket: false,
            datagram_buf: Default::default(),
        }))
    }

    pub(crate) fn open_readwrite(path: PathBuf) -> std::io::Result<Rc<Self>> {
        crate::fd::open_file_readwrite(&path).map(|handle| {
            Rc::new(Self {
                handle,
                closed: std::cell::Cell::new(false),
                adopted: false,
                path,
                is_socket: false,
                datagram_buf: Default::default(),
            })
        })
    }

    /// `[N]<>file` endpoint pair — O_RDWR|O_CREAT on ONE open file
    /// description for regular paths, so both directions of the slot
    /// share a single offset (GNU redir.c r_input_output). niubash#519:
    /// the console multiplex device CON rejects GENERIC_READ|
    /// GENERIC_WRITE (ERROR_INVALID_PARAMETER — a console is two kernel
    /// objects, not one seekable file), so `<>/dev/tty` binds CONIN$ to
    /// the read endpoint and CONOUT$ to the write endpoint; together
    /// they cover GNU's read+write terminal descriptor.
    pub(crate) fn open_readwrite_pair(path: PathBuf) -> std::io::Result<(Rc<Self>, Rc<Self>)> {
        #[cfg(windows)]
        if crate::executor::execution_misc::is_con_device_path(&path) {
            // rubash#4470: the console multiplex stands for /dev/tty
            // (executor/path.rs maps the spelling here); with no
            // controlling terminal the bind fails ENXIO like GNU's
            // open("/dev/tty") — never a silent console bind.
            if crate::fd::controlling_terminal_missing() {
                return Err(crate::executor::shell_options::enxio_error());
            }
            let read = crate::fd::open_file_read(std::path::Path::new("CONIN$"))?;
            let write = crate::fd::open_file_write(std::path::Path::new("CONOUT$"))?;
            return Ok((
                Rc::new(Self {
                    handle: read,
                    closed: std::cell::Cell::new(false),
                    adopted: false,
                    path: path.clone(),
                    is_socket: false,
                    datagram_buf: Default::default(),
                }),
                Rc::new(Self {
                    handle: write,
                    closed: std::cell::Cell::new(false),
                    adopted: false,
                    path,
                    is_socket: false,
                    datagram_buf: Default::default(),
                }),
            ));
        }
        let file = Self::open_readwrite(path)?;
        Ok((file.clone(), file))
    }

    /// rubash#2256: whether an open of this endpoint through its
    /// `/dev/fd/N` alias spelling is a FRESH open of `path` (a new
    /// open file description at offset 0) rather than a dup of this
    /// handle. GNU's alias open is the plain open() of the magic
    /// link — redir.c's RF_DEVFD dup special case (redir.c:603,
    /// :629) compiles only without HAVE_DEV_FD, and the oracle
    /// build defines it — so for a regular file the kernel hands
    /// back a new description, while pipes, sockets and devices
    /// cannot be re-opened that way and keep the dup (a pipe open
    /// attaches to the same stream, which the dup already models).
    /// The handle must be a disk file AND the stored path must
    /// itself name a regular file: synthetic spellings backed by a
    /// disk handle (the /dev/zero pump file) are not their target.
    pub(crate) fn reopens_fresh(&self) -> bool {
        crate::fd::is_disk_file(self.handle)
            && std::fs::metadata(&self.path).is_ok_and(|meta| meta.is_file())
    }

    /// Adopt an already-open std File (a connected socket for
    /// /dev/tcp|/dev/udp redirection, rubash#1026) as a FileFd whose
    /// `path` is the shell-level target name.
    pub(crate) fn from_file(file: std::fs::File, path: PathBuf) -> Rc<Self> {
        Self::from_redirect_file(crate::fd::RedirectFile::from(file), path)
    }

    /// rubash#4211: the RedirectFile twin of `from_file` — a
    /// /dev/tcp|udp endpoint adopts as a SOCKET handle marked
    /// `is_socket`, so close/dup route to `closesocket` /
    /// `OwnedSocket::try_clone` instead of `CloseHandle` /
    /// `DuplicateHandle` (the wrong primitives on a Winsock socket).
    /// The FileFd owns the object from here: `into_raw` hands its
    /// handle to the table's close discipline.
    pub(crate) fn from_redirect_file(file: crate::fd::RedirectFile, path: PathBuf) -> Rc<Self> {
        let is_socket = file.is_socket();
        Self::adopt_redirect_file(file, path, is_socket)
    }

    /// [`Self::from_redirect_file`] for a File that open(2) returned for
    /// a plain filesystem path. That is never a socket (opening a socket
    /// node fails ENXIO, /proc/self/fd/N of a socket included), so on
    /// Linux the fstat that would ask is skipped.
    pub(crate) fn from_filesystem_file(file: crate::fd::RedirectFile, path: PathBuf) -> Rc<Self> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            Self::adopt_redirect_file(file, path, false)
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            Self::from_redirect_file(file, path)
        }
    }

    fn adopt_redirect_file(
        file: crate::fd::RedirectFile,
        path: PathBuf,
        is_socket: bool,
    ) -> Rc<Self> {
        let handle = file.into_raw();
        Rc::new(Self {
            handle,
            closed: std::cell::Cell::new(false),
            adopted: false,
            path,
            is_socket,
            datagram_buf: Default::default(),
        })
    }

    /// rubash#3213: retire the kernel descriptor NOW, at the
    /// logical close point — GNU's performed redirect close runs
    /// close(2) immediately (redir.c:1264 close_buffered_fd for
    /// r_close_this; the same fds disappear from /proc/$$/fd at
    /// once). Idempotent: every later reference — including this
    /// object's own eventual Drop and stale Rc holders the close
    /// outlived — observes the flag and skips the close(2), so a
    /// descriptor number the kernel recycled is never clobbered.
    pub(crate) fn close_now(&self) {
        if !self.closed.replace(true) {
            // rubash#4211: a SOCKET retires through closesocket,
            // never CloseHandle (Winsock contract; a non-IFS LSP
            // leaks user-mode socket state on CloseHandle).
            if self.is_socket {
                crate::fd::close_socket_handle(self.handle);
            } else {
                crate::fd::close_handle(self.handle);
            }
        }
    }

    /// Whether close_now already retired the descriptor.
    pub(crate) fn is_retired(&self) -> bool {
        self.closed.get()
    }

    /// rubash#3706: duplicate this descriptor's kernel handle into a
    /// fresh FileFd naming the same open file description (shared
    /// offset and status flags) — the undo-save dup. GNU's undoable
    /// redirect saves the displaced descriptor BEFORE the redirect
    /// binds, with `fcntl (fd, F_DUPFD, SHELL_FD_BASE)` (redir.c:965
    /// for input, :1082 for duplicating, :1144 for move; SHELL_FD_BASE
    /// is 10, redir.c:86), and records the save with
    /// `add_undo_redirect` so `undo_redirections` can dup it back.
    /// The duplicate carries the table's close-on-exec discipline
    /// (unix: F_DUPFD_CLOEXEC, like `crate::fd::dup_adopted_fd`;
    /// Windows: `duplicate_handle` is already non-inheritable), so
    /// the spawn path still arranges child layouts explicitly and no
    /// saved descriptor ever leaks raw into a child.
    pub(crate) fn duplicate(&self) -> std::io::Result<Rc<Self>> {
        #[cfg(unix)]
        let handle = {
            // The SHELL_FD_BASE floor the doc comment above cites is
            // load-bearing, not cosmetic: a save parked on a free low
            // number is a phantom occupant of that number — the
            // persistent-exec placement mistakes the snapshot entry
            // holding it for a live binding there and refuses GNU's
            // unconditional dup2 (see crate::fd::dup_adopted_fd,
            // rubash#3917).
            let n = unsafe {
                libc::fcntl(
                    self.handle,
                    libc::F_DUPFD_CLOEXEC,
                    super::FdTable::SHELL_FD_BASE as libc::c_int,
                )
            };
            if n < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if unsafe { libc::sysconf(libc::_SC_OPEN_MAX) } > 64 {
                crate::fd::move_to_high_fd(n)
            } else {
                n
            }
        };
        #[cfg(windows)]
        let handle = if self.is_socket {
            // rubash#4211: WSADuplicateSocket (OwnedSocket::try_clone),
            // not DuplicateHandle — a socket duplication must carry
            // the provider's socket state.
            crate::fd::duplicate_socket_handle(self.handle)?
        } else {
            crate::fd::duplicate_handle(self.handle)?
        };
        Ok(Rc::new(Self {
            handle,
            closed: std::cell::Cell::new(false),
            adopted: false,
            path: self.path.clone(),
            is_socket: self.is_socket,
            datagram_buf: Default::default(),
        }))
    }

    /// rubash#4211: the RedirectFile twin of `duplicate` — a fresh
    /// owned object on the same open description, socket-kind
    /// preserved (a SOCKET duplicates through WSADuplicateSocket and
    /// re-wraps as `RedirectFile::Socket`; a plain handle through
    /// DuplicateHandle/dup into `RedirectFile::File`). Consumers are
    /// the child-stdio and RedirectFile lanes that need the object,
    /// not the table descriptor. The `is_socket` flag is trusted —
    /// re-probing the duplicate would pay a `GetFileType` +
    /// `GetNamedPipeInfo` round trip for an answer already known.
    pub(crate) fn duplicate_redirect_file(&self) -> std::io::Result<crate::fd::RedirectFile> {
        if self.is_socket {
            Ok(crate::fd::socket_handle_to_redirect_file(
                crate::fd::duplicate_socket_handle(self.handle)?,
            ))
        } else {
            Ok(crate::fd::RedirectFile::from(crate::fd::handle_to_file(
                crate::fd::duplicate_handle(self.handle)?,
            )))
        }
    }
}

impl FileFd {
    /// Hand the open descriptor itself to the caller, keeping its
    /// number: the adopting walk then holds exactly what its own open
    /// would have returned. None for a socket or a shared handle, which
    /// are closed by the drop here.
    pub(crate) fn into_redirect_file(this: Rc<Self>) -> Option<crate::fd::RedirectFile> {
        let file = Rc::into_inner(this)?;
        if file.is_socket || file.closed.replace(true) {
            return None;
        }
        Some(crate::fd::RedirectFile::from(crate::fd::handle_to_file(
            file.handle,
        )))
    }
}

impl Drop for FileFd {
    fn drop(&mut self) {
        self.close_now();
    }
}

#[derive(Debug, Clone)]
pub(crate) enum FdReadEndpoint {
    Text(Rc<RefCell<TextInput>>),
    File(Rc<FileFd>),
    InheritedProcessStdin,
    ProcessSubstitution(Rc<RefCell<TextInput>>),
    CoprocStdout {
        pid: u32,
        fd: Rc<FileFd>,
    },
    /// A descriptor bound to a DIRECTORY (rubash#1937): GNU's open of
    /// a directory succeeds (O_RDONLY) and every read fails EISDIR —
    /// the read builtin reports `read error: Is a directory`
    /// (read.def:911). The variant exists for the Windows synthetic
    /// -link bind of /proc/self/cwd, where no directory handle can be
    /// opened at all: the bind succeeds with this endpoint and reads
    /// fabricate the EISDIR failure, so the in-shell readers report
    /// exactly GNU's shape. Off Windows a real directory FileFd
    /// serves the same descriptor.
    Directory,
}

#[derive(Debug, Clone)]
pub(crate) enum FdWriteEndpoint {
    Stdout,
    Stderr,
    File(Rc<FileFd>),
    CoprocStdin {
        pid: u32,
        fd: Rc<FileFd>,
    },
    ProcessSubstitution {
        path: PathBuf,
        command: String,
        /// rubash#1022: fork-placeholder pid registered as $! for a
        /// persistent `>(...)` output substitution (set at open, completed
        /// at close). `None` for the per-command temp form, whose $! is
        /// registered with its finished status at finish time instead.
        /// Bookkeeping only — excluded from endpoint identity below.
        procsub_pid: Option<u32>,
    },
    /// rubash#1898: an fd bound to /dev/full. The bind succeeds;
    /// every write fails ENOSPC, which the write faces render through
    /// sh_chkwrite (`<name>: write error: No space left on device`,
    /// builtins/common.c:320-334). No Windows handle has that failure
    /// profile, so the endpoint is carried symbolically and the
    /// faces produce the failure — the registry's answer travels
    /// with the descriptor instead of being re-derived per face.
    FullDevice,
    /// rubash#2385: the complementary (write) end of an in-memory
    /// byte channel — the write-mode open of a pipe read end whose
    /// stream the fd model materialized (`FdReadEndpoint::Text` /
    /// `::ProcessSubstitution`). GNU's open() of the fd's magic link
    /// attaches to the pipe's other end in the kernel (redir.c
    /// redir_open's plain open, redir.c:725); a materialized stream
    /// has no kernel pipe, so the write end is a handle onto the SAME
    /// queue: writes append at the tail through the shared Rc, reads
    /// consume from the shared cursor. Minted only by the alias
    /// layer's complementary resolver
    /// (`Executor::fd_alias_complementary_write_endpoint`), never by
    /// a dup — `>&N` of a read end keeps failing EBADF exactly like
    /// GNU's dup2 of a read-only description.
    PipeChannel(PipeChannelEnd),
    /// rubash#2042: an fd bound to a 0644-class synthetic /proc
    /// content entry (`/proc/self/status`, `/proc/<pid>/cmdline`).
    /// The open succeeds (procfs 0644) and every WRITE fails EINVAL —
    /// procfs content files without a write handler answer
    /// `write error: Invalid argument` (measured on real procfs,
    /// bash 5.3.20: `echo hi >&3` after `exec 3<>/proc/self/status`
    /// fails with rc 1 in the writer's name). No Windows handle
    /// reproduces a per-write EINVAL, so — exactly like FullDevice —
    /// the endpoint is carried symbolically and the in-shell write
    /// faces produce the failure. The read side stays the generated
    /// snapshot byte channel; the failed write never alters what a
    /// later read serves (GNU's observable too).
    ProcContentWrite,
}

impl FdReadEndpoint {
    /// rubash#4696: when a `TextInput` was promoted in place to a kernel
    /// `FileFd` (for example inside a command substitution or sibling
    /// `saved_table` copy), follow the promotion pointer so parent/sibling
    /// tables and redirect save records share the same OS open-file
    /// description and read offset.
    pub(crate) fn resolve_promoted(&self) -> Self {
        match self {
            Self::Text(text_rc) => text_rc
                .borrow()
                .promoted
                .clone()
                .map(Self::File)
                .unwrap_or_else(|| self.clone()),
            other => other.clone(),
        }
    }

    /// rubash#2212: the (handle, path label) backing this endpoint for
    /// cross-process fd delivery when the endpoint names one of the
    /// process's own standard descriptors. GNU's forked children
    /// inherit the descriptor itself (execute_cmd.c fork inheritance;
    /// subst.c:6362 for the process_substitute fork), but the symbolic
    /// endpoint carries no FileFd, so the delivery transports resolve
    /// it to the process standard handle at spawn time. `None` for
    /// endpoints that carry their own FileFd and for endpoints with
    /// no descriptor behind them (Text snapshots, carriers — those
    /// ride their own delivery passes).
    pub(crate) fn standard_backing(&self) -> Option<(crate::fd::HANDLE, &'static str)> {
        match self {
            FdReadEndpoint::InheritedProcessStdin => {
                Some((crate::fd::process_std_handle(0), "ambient:stdin"))
            }
            _ => None,
        }
    }
}

impl FdWriteEndpoint {
    /// rubash#2212: the write-side twin of
    /// `FdReadEndpoint::standard_backing` — a `N>&1` / `N>&2` dup binds
    /// the shell's own stdout/stderr description into the table as
    /// the symbolic Stdout/Stderr endpoint (bats' `exec 3<&1` in
    /// bats_tee is the driving shape).
    pub(crate) fn standard_backing(&self) -> Option<(crate::fd::HANDLE, &'static str)> {
        match self {
            FdWriteEndpoint::Stdout => Some((crate::fd::process_std_handle(1), "ambient:stdout")),
            FdWriteEndpoint::Stderr => Some((crate::fd::process_std_handle(2), "ambient:stderr")),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct FdEntry {
    pub(crate) read: Option<FdReadEndpoint>,
    pub(crate) write: Option<FdWriteEndpoint>,
    pub(crate) closed: bool,
    pub(crate) dynamic: bool,
}

impl FdEntry {
    /// rubash#3706: clone this entry with every kernel-backed
    /// endpoint replaced by a fresh duplicate of its descriptor
    /// (same open file description, shared offset) — the undo-save
    /// form. A plain Rc clone shares the descriptor the bind-time
    /// retire (`retire_read_arm` / `retire_write_arm`, rubash#3213)
    /// closes when the scope's redirect binds, so a scope that saved
    /// the clone restores a dead entry; the duplicate keeps the saved
    /// descriptor alive until the scope's restore replays it, exactly
    /// like GNU's `fcntl (fd, F_DUPFD, SHELL_FD_BASE)` save
    /// (redir.c:965/1082/1144). Only the File-backed endpoints carry
    /// a kernel descriptor (File, CoprocStdout/CoprocStdin); text,
    /// directory, marker and channel endpoints are in-memory or
    /// symbolic and clone exactly. A `<>` pair's two arms share one
    /// Rc (open_readwrite_pair); that sharing is preserved — the
    /// write arm reuses the read arm's duplicate — so closing one
    /// direction still retires the shared descriptor.
    pub(crate) fn dup_file_endpoints(&self) -> std::io::Result<Self> {
        let resolved_read = self.read.as_ref().map(FdReadEndpoint::resolve_promoted);
        let read = match &resolved_read {
            // A retired kernel endpoint is already dead — its descriptor
            // number may have been recycled onto an unrelated file, so
            // there is no live descriptor to duplicate; share the dead
            // endpoint like a symbolic one (rubash#3865). Duplicating it
            // would fcntl whatever now owns the number and silently bind
            // the snapshot to the wrong open file description.
            Some(FdReadEndpoint::File(file)) if !file.is_retired() => {
                Some(FdReadEndpoint::File(file.duplicate()?))
            }
            Some(FdReadEndpoint::CoprocStdout { pid, fd }) if !fd.is_retired() => {
                Some(FdReadEndpoint::CoprocStdout {
                    pid: *pid,
                    fd: fd.duplicate()?,
                })
            }
            other => other.clone(),
        };
        let write = match &self.write {
            Some(FdWriteEndpoint::File(file)) if !file.is_retired() => {
                // A `<>` pair shares ONE open file description
                // between its arms (open_readwrite_pair mints a
                // single Rc for both); reuse the read arm's
                // duplicate so the saved entry preserves that
                // sharing — closing one direction must retire the
                // shared descriptor, as GNU's close(2) closes the
                // whole descriptor.
                match (&self.read, &read) {
                    (Some(FdReadEndpoint::File(orig)), Some(FdReadEndpoint::File(dup)))
                        if Rc::ptr_eq(orig, file) =>
                    {
                        Some(FdWriteEndpoint::File(dup.clone()))
                    }
                    _ => Some(FdWriteEndpoint::File(file.duplicate()?)),
                }
            }
            Some(FdWriteEndpoint::CoprocStdin { pid, fd }) if !fd.is_retired() => {
                Some(FdWriteEndpoint::CoprocStdin {
                    pid: *pid,
                    fd: fd.duplicate()?,
                })
            }
            other => other.clone(),
        };
        Ok(Self {
            read,
            write,
            closed: self.closed,
            dynamic: self.dynamic,
        })
    }
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MaterializedFd {
    pub(crate) read: Option<MaterializedRead>,
    pub(crate) write: Option<MaterializedWrite>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MaterializedRead {
    Bytes(Vec<u8>),
    InheritedProcessStdin,
    File(PathBuf),
    CoprocStdout(u32),
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MaterializedWrite {
    Stdout,
    Stderr,
    File(PathBuf),
    CoprocStdin(u32),
    ProcessSubstitution { path: PathBuf, command: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FdError {
    Closed,
}

/// rubash#3917: one placement undo record (see
/// FdTable::placement_undo): the kernel number a placement dup2
/// landed on, and the displaced occupant's saved duplicate
/// (None when the number was free — rollback then just closes
/// the number).
#[derive(Debug, Clone)]
pub(crate) struct PlacementUndo {
    pub(crate) fd: u32,
    pub(crate) displaced: Option<crate::fd::HANDLE>,
}

/// The byte sequences that terminate a `read` record for `delimiter`
/// (builtins/read.def zread matches raw bytes): the delimiter's UTF-8
/// encoding, plus — for a delimiter char in U+0080..=U+00FF, which a
/// byte-oriented locale yields from ONE raw byte — that single byte. The
/// old `delimiter as u8` truncation searched for a byte that never occurs
/// in a UTF-8 stream, so `read -d é` over a captured pipeline record ran
/// to EOF and reported failure (rubash#1062).
pub(crate) struct ReadDelimiterSeqs {
    seqs: [[u8; 4]; 2],
    lens: [usize; 2],
    count: usize,
}

pub(crate) fn read_delimiter_seqs(delimiter: char) -> ReadDelimiterSeqs {
    let mut seqs = [[0u8; 4]; 2];
    let mut lens = [0usize; 2];
    let mut count = 0;
    let mut buf = [0u8; 4];
    let utf8 = delimiter.encode_utf8(&mut buf).as_bytes().to_vec();
    seqs[count][..utf8.len()].copy_from_slice(&utf8);
    lens[count] = utf8.len();
    count += 1;
    let code = delimiter as u32;
    if (0x80..=0xFF).contains(&code) && utf8.len() > 1 {
        seqs[count][0] = code as u8;
        lens[count] = 1;
        count += 1;
    }
    ReadDelimiterSeqs { seqs, lens, count }
}

/// Length of a delimiter sequence ending at `end` (exclusive) in `bytes`,
/// if any.
pub(crate) fn delimiter_seq_ending_at(
    seqs: &ReadDelimiterSeqs,
    bytes: &[u8],
    end: usize,
) -> Option<usize> {
    for i in 0..seqs.count {
        let len = seqs.lens[i];
        if len <= end && bytes[end - len..end] == seqs.seqs[i][..len] {
            return Some(len);
        }
    }
    None
}

/// What one fed byte means for the record a byte-oriented reader is
/// accumulating (the caller has already appended the byte to its
/// accumulation buffer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FdScanAction {
    /// The byte is record data; keep scanning.
    Data,
    /// The byte is record data and completes the `-n`/`-N` budget:
    /// stop here (the byte stays in the record).
    DataLimit,
    /// The byte terminates the record as the delimiter: stop here and
    /// drop `drop` bytes from the tail of the accumulation (the
    /// delimiter is consumed but never returned).
    Delimiter { drop: usize },
}

/// Incremental replay of GNU's read loop (builtins/read.def) over a
/// raw byte stream, shared by the fd_table byte readers (in-memory
/// scan, byte-wise file reader, buffered file reader).
///
/// The loop's unit is one read_mbchar consumption: in a multibyte
/// locale a whole valid character, or the bytes of an invalid
/// sequence up to and including the byte that invalidated it (a
/// truncated tail is one unit); in a byte locale every byte is a
/// unit. The delimiter is tested ONLY at a unit start, before the
/// unit is consumed (read.def:834 compares the stream byte against
/// the FIRST byte of the `-d` word) — a multibyte character's inner
/// bytes never terminate a record, but when an invalid sequence is
/// invalidated BY the delimiter byte, read_mbchar's pushback
/// (delim_ind) makes that byte a unit start of its own, so it
/// terminates after all. The previous sequence match
/// (`delimiter_seq_ending_at` over the whole UTF-8 encoding) consumed
/// the continuation byte into the delimiter in a multibyte locale:
/// for stream `a C3 A9 b C3 A9` with `-d é` the second record lost
/// its leading 0xA9 (rubash#3291); it remains the rule in byte
/// locales, where the sequence forms are how the delimiter word's
/// bytes can appear (rubash#1062/#2662).
///
/// The `-n`/`-N` budget counts POST-ESCAPE units (rubash#1328) at
/// unit COMPLETION (read.def:884-886 `nr++` after read_mbchar): an
/// escape pair costs one unit, a backslash-newline continuation zero,
/// and the budget never stops inside a character — the earlier
/// lead-byte accounting stopped after a multibyte character's first
/// byte (rubash#3294). Escape state follows the read.def order at a
/// unit start: an escaped unit is data (never a terminator), a
/// backslash is the escape introducer (never a terminator without
/// -r; rubash#1300), only then does the delimiter compare run.
pub(crate) struct FdRecordScan {
    /// Multibyte mode: the delimiter's first stream byte
    /// (read_helpers::delimiter_stream_byte). None selects the
    /// byte-locale sequence forms.
    first_byte: Option<u8>,
    seqs: ReadDelimiterSeqs,
    char_limit: Option<usize>,
    exact: bool,
    raw: bool,
    /// Post-escape unit count (the -n/-N budget).
    chars: usize,
    /// The next unit is an escaped character (a backslash unit start
    /// was just consumed).
    escaped: bool,
    /// Continuation bytes still expected for the in-progress unit;
    /// zero means the next byte starts a unit.
    unit_left: usize,
    /// First byte of the in-progress unit (its identity for the
    /// post-escape count: an escaped newline costs zero).
    unit_first: u8,
    /// The in-progress unit is an escaped character.
    unit_escaped: bool,
}

impl FdRecordScan {
    pub(crate) fn new(
        delimiter: char,
        word_first_byte: Option<u8>,
        char_limit: Option<usize>,
        exact: bool,
        raw: bool,
    ) -> Self {
        let multi_byte = crate::locale::is_multi_byte();
        FdRecordScan {
            // rubash#3944: the operative delimiter byte is the `-d` WORD's
            // first raw byte (read.def:385 `delim = (unsigned char)
            // *list_optarg`), not the first byte of the widened char's
            // UTF-8 encoding — a byte word (`-d $'\377'`) widens to a
            // Latin-1 char whose encoding starts with 0xC3, a byte GNU
            // never compares. Callers without the word (select, mapfile
            // serves) pass None and keep the derived form.
            first_byte: multi_byte.then(|| {
                word_first_byte.unwrap_or_else(|| {
                    crate::executor::read_helpers::delimiter_stream_byte(delimiter, true)
                })
            }),
            seqs: read_delimiter_seqs(delimiter),
            char_limit,
            exact,
            raw,
            chars: 0,
            escaped: false,
            unit_left: 0,
            unit_first: 0,
            unit_escaped: false,
        }
    }

    /// Length of a delimiter sequence ending at `end` (exclusive) in
    /// the caller's accumulation, in byte-locale sequence mode; the
    /// caller computes it after appending the current byte. Always
    /// None in multibyte first-byte mode.
    pub(crate) fn sequence_ending_at(&self, bytes: &[u8], end: usize) -> Option<usize> {
        if self.first_byte.is_some() {
            return None;
        }
        delimiter_seq_ending_at(&self.seqs, bytes, end)
    }

    /// Begin the unit whose first byte is `byte`; returns its action
    /// when the unit completes on this same byte (width one).
    fn begin_unit(&mut self, byte: u8, escaped: bool) -> Option<FdScanAction> {
        self.unit_first = byte;
        self.unit_escaped = escaped;
        let width = if self.first_byte.is_some() {
            crate::executor::read_helpers::utf8_lead_width(byte)
        } else {
            1
        };
        self.unit_left = width - 1;
        if self.unit_left == 0 {
            Some(self.complete_unit())
        } else {
            None
        }
    }

    /// Count the just-completed unit (post-escape rules) and report
    /// whether the budget stops the record at this byte.
    fn complete_unit(&mut self) -> FdScanAction {
        if self.unit_escaped {
            if self.unit_first != b'\n' {
                self.chars += 1;
            }
        } else {
            self.chars += 1;
        }
        if self.char_limit.is_some_and(|limit| self.chars >= limit) {
            FdScanAction::DataLimit
        } else {
            FdScanAction::Data
        }
    }

    /// Feed one byte (already appended to the caller's accumulation).
    /// `seq_end` is the caller's `sequence_ending_at` result for this
    /// byte (byte-locale mode only).
    pub(crate) fn on_byte(&mut self, byte: u8, seq_end: Option<usize>) -> FdScanAction {
        if self.unit_left > 0 {
            // Inside a unit: continuation bytes are data. A
            // non-continuation byte invalidates the sequence —
            // read_mbchar consumes it into the unit, EXCEPT the
            // delimiter byte, which is pushed back and terminates
            // the record as the next unit start (delim_ind).
            if (byte & 0xC0) == 0x80 {
                self.unit_left -= 1;
                if self.unit_left == 0 {
                    return self.complete_unit();
                }
                return FdScanAction::Data;
            }
            if !self.exact && self.first_byte == Some(byte) {
                let _ = self.complete_unit();
                return FdScanAction::Delimiter { drop: 1 };
            }
            self.unit_left = 0;
            return self.complete_unit();
        }
        // Unit start. An escaped unit is data, never a terminator.
        if self.escaped {
            self.escaped = false;
            if let Some(action) = self.begin_unit(byte, true) {
                return action;
            }
            return FdScanAction::Data;
        }
        // A backslash introduces an escape (never a terminator).
        if !self.raw && byte == b'\\' {
            self.escaped = true;
            return FdScanAction::Data;
        }
        // The delimiter compare (read.def:834), before consumption.
        if !self.exact {
            if let Some(delim) = self.first_byte {
                if byte == delim {
                    return FdScanAction::Delimiter { drop: 1 };
                }
            } else if let Some(len) = seq_end {
                return FdScanAction::Delimiter { drop: len };
            }
        }
        if let Some(action) = self.begin_unit(byte, false) {
            return action;
        }
        FdScanAction::Data
    }
}

impl PartialEq for FdReadEndpoint {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Text(a), Self::Text(b)) => Rc::ptr_eq(a, b),
            (Self::File(a), Self::File(b)) => Rc::ptr_eq(a, b),
            (Self::InheritedProcessStdin, Self::InheritedProcessStdin) => true,
            (Self::ProcessSubstitution(a), Self::ProcessSubstitution(b)) => Rc::ptr_eq(a, b),
            (Self::CoprocStdout { pid: a, .. }, Self::CoprocStdout { pid: b, .. }) => a == b,
            _ => false,
        }
    }
}

impl PartialEq for FdWriteEndpoint {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Stdout, Self::Stdout) | (Self::Stderr, Self::Stderr) => true,
            // rubash#1898: /dev/full endpoints are interchangeable.
            (Self::FullDevice, Self::FullDevice) => true,
            // rubash#2042: all 0644-class synthetic /proc write binds
            // are interchangeable, like the device class above.
            (Self::ProcContentWrite, Self::ProcContentWrite) => true,
            (Self::File(a), Self::File(b)) => Rc::ptr_eq(a, b),
            // rubash#2385: channel identity is the shared queue
            // (PipeChannelEnd's own pointer equality).
            (Self::PipeChannel(a), Self::PipeChannel(b)) => a == b,
            (Self::CoprocStdin { pid: a, .. }, Self::CoprocStdin { pid: b, .. }) => a == b,
            (
                Self::ProcessSubstitution {
                    path: p1,
                    command: c1,
                    ..
                },
                Self::ProcessSubstitution {
                    path: p2,
                    command: c2,
                    ..
                },
            ) => p1 == p2 && c1 == c2,
            _ => false,
        }
    }
}

impl FdReadEndpoint {
    /// rubash#2602: perform the per-endpoint effect of
    /// [`FdTable::consume_all_text`] on this endpoint directly: a File
    /// endpoint's handle seeks to end, a buffered (Text /
    /// ProcessSubstitution) endpoint's shared cursor advances to its
    /// end. The deferred operand finish (DevOperandMaterialization's
    /// Drop) holds endpoint clones, not table access, so it settles
    /// through this; the endpoints are Rc-shared with the table's
    /// entries, so the effect is the same object the table would have
    /// advanced. Returns the buffered cursor for the Text arms, like
    /// consume_all_text.
    pub(crate) fn consume_deferred(&self) -> Option<usize> {
        match self {
            FdReadEndpoint::File(file) => {
                let _ = crate::fd::seek_end(file.handle);
                None
            }
            FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input) => {
                let mut input = input.borrow_mut();
                input.offset = input.data.len();
                Some(input.offset)
            }
            _ => None,
        }
    }

    pub(crate) fn bytes(input: Vec<u8>) -> Self {
        Self::Text(Rc::new(RefCell::new(TextInput {
            data: input,
            offset: 0,
            timing: None,
            origin_path: None,
            handout: None,
            promoted: None,
        })))
    }

    /// rubash#2502: a buffered copy that stands in for a drained
    /// regular-file endpoint (the stage-0 alias materialization) —
    /// the copy remembers the file it was drained from so an
    /// alias-spelling open of the slot can still re-open that file
    /// fresh, exactly as GNU's open of /dev/fd/N does against the
    /// live descriptor (redir.c:725).
    pub(crate) fn bytes_with_origin(input: Vec<u8>, origin_path: Option<PathBuf>) -> Self {
        Self::Text(Rc::new(RefCell::new(TextInput {
            data: input,
            offset: 0,
            timing: None,
            origin_path,
            handout: None,
            promoted: None,
        })))
    }

    /// rubash#2502: the file a buffered copy was materialized from
    /// (see `bytes_with_origin`); None for every other endpoint.
    pub(crate) fn text_origin_path(&self) -> Option<PathBuf> {
        match self {
            Self::Text(text) => text.borrow().origin_path.clone(),
            _ => None,
        }
    }

    /// rubash#3945: zero-timeout readiness of a materialized text stream.
    /// A stream carrying a production schedule stands for GNU's live pipe
    /// (rubash#1141): ready only once a byte past the stream's own offset
    /// has arrived on the schedule's virtual clock. An unscheduled stream
    /// is fully materialized — the temp-file shape GNU reads heredocs and
    /// herestrings from — and always ready. `None` for every non-text
    /// endpoint: the caller polls those kernel objects directly.
    pub(crate) fn timed_text_stream_ready(&self) -> Option<bool> {
        match self {
            Self::Text(input) | Self::ProcessSubstitution(input) => {
                let input = input.borrow();
                let timing = input.timing.clone()?;
                let ready = timing.borrow().available_now(input.offset);
                Some(ready)
            }
            _ => None,
        }
    }

    pub(crate) fn text(input: impl Into<String>) -> Self {
        Self::bytes(input.into().into_bytes())
    }

    pub(crate) fn process_substitution(input: impl Into<String>) -> Self {
        Self::ProcessSubstitution(Rc::new(RefCell::new(TextInput {
            data: input.into().into_bytes(),
            offset: 0,
            timing: None,
            origin_path: None,
            handout: None,
            promoted: None,
        })))
    }

    /// Byte-payload form of `process_substitution` — a substitution body
    /// may produce arbitrary bytes (rubash#355 fd-carried words).
    pub(crate) fn process_substitution_bytes(input: Vec<u8>) -> Self {
        Self::ProcessSubstitution(Rc::new(RefCell::new(TextInput {
            data: input,
            offset: 0,
            timing: None,
            origin_path: None,
            handout: None,
            promoted: None,
        })))
    }
}
