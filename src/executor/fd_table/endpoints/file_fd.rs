use std::path::PathBuf;
use std::rc::Rc;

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
        self.duplicate_into(&mut crate::fd::DupSlots::new())
    }

    /// `duplicate`, taking the next of `slots`: one walk down the
    /// descriptor numbers serves every entry of a table copy.
    pub(crate) fn duplicate_into(
        &self,
        slots: &mut crate::fd::DupSlots,
    ) -> std::io::Result<Rc<Self>> {
        // The SHELL_FD_BASE floor the doc comment above cites is
        // load-bearing, not cosmetic: a save parked on a free low
        // number is a phantom occupant of that number — the
        // persistent-exec placement mistakes the snapshot entry
        // holding it for a live binding there and refuses GNU's
        // unconditional dup2 (see crate::fd::dup_adopted_fd,
        // rubash#3917).
        #[cfg(unix)]
        let handle = slots.duplicate(self.handle)?;
        #[cfg(windows)]
        let _ = slots;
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
