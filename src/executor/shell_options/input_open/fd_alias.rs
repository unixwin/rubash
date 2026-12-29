//! Inherited and aliased fd reopen and read-endpoint helpers.

use super::super::*;

impl Executor {
    /// rubash#2256: the path an open of fd `fd`'s alias spelling
    /// (`/dev/fd/N`, `/proc/self/fd/N`, the stdio spellings) re-opens,
    /// when the descriptor's endpoint is a regular file. GNU's alias
    /// open is the plain open() of the magic link (redir.c's RF_DEVFD
    /// dup special case at redir.c:603/:629 compiles only without
    /// HAVE_DEV_FD), so it is judged against the descriptor's TARGET:
    /// the read endpoint answers first, then the write endpoint (a
    /// write-only file fd's target re-opens for reading too — the
    /// #1963 fallback in the stream serve below relies on that).
    /// fd 0's inherited endpoint has no FileFd, so the process
    /// stdin's own disk path answers when stdin is a regular file;
    /// the inherited stdout/stderr endpoints (fd 1/2) answer the
    /// same way through their process handles (rubash#2359).
    /// Every other endpoint kind (pipe, socket, device, byte
    /// channel) cannot be re-opened and yields None: the alias open
    /// keeps the dup/stream serve. The inherited-stdin arm below is
    /// the one exception for devices: fd 0's own disk path answers
    /// for a character device as well as a regular file (rubash#2359),
    /// because the process handle names the device path directly.
    pub(in crate::executor) fn fd_alias_reopen_path(&self, fd: u32) -> Option<PathBuf> {
        if let Some(FdReadEndpoint::File(file_fd)) = self.fd_table.read_endpoint(fd) {
            if file_fd.reopens_fresh() {
                return Some(file_fd.path.clone());
            }
        }
        // rubash#2502: a stage-0 materialized copy (see
        // FdReadEndpoint::bytes_with_origin) stands in for the
        // regular-file descriptor it was drained from; the alias
        // open re-opens that file fresh, as GNU's open of the magic
        // link does against the live descriptor (redir.c:725). The
        // origin answers only while it still names a regular file —
        // an unlinked origin keeps the copy's own serve.
        if let Some(path) = self
            .fd_table
            .read_endpoint(fd)
            .and_then(|endpoint| endpoint.text_origin_path())
        {
            if std::fs::metadata(&path).is_ok_and(|meta| meta.is_file()) {
                return Some(path);
            }
        }
        if let Some(FdWriteEndpoint::File(file_fd)) = self.fd_table.write_endpoint(fd) {
            if file_fd.reopens_fresh() {
                return Some(file_fd.path.clone());
            }
        }
        // The inherited-stdin arm: fd 0 itself, and every dup of it
        // (`exec 3<&0`) — the dup names the same open file
        // description, so the alias open resolves through the
        // process stdin handle whatever number carries it
        // (rubash#2359: `exec 3<&0; echo x > /dev/fd/3` with stdin a
        // regular file failed EBADF where GNU opens the file fresh).
        if matches!(
            self.fd_table.read_endpoint(fd),
            Some(FdReadEndpoint::InheritedProcessStdin)
        ) {
            // rubash#2359: a character device answers too, but
            // disk_file_path cannot name one — it answers regular
            // files only, by design (fd/unix.rs: its is_disk_file
            // gate returns None for devices). GNU's open of
            // /dev/stdin with stdin a device (/dev/null, a tty)
            // opens the device fresh — `echo x > /dev/stdin` with
            // stdin /dev/null succeeds and the bytes are discarded —
            // while the dup serve this resolver feeds cannot write
            // through a read endpoint at all (the builtin's flush
            // failed EBADF). The device path comes from the magic
            // link itself on unix; pipes and sockets earn no path
            // here because their link text is the kernel's
            // pipe:[ino] / socket:[ino] form, whose metadata lookup
            // fails below, so the complementary-end shapes keep the
            // dup serve (the engine's remaining model gap — the
            // pipe's other end exists only in the kernel).
            let path = crate::fd::disk_file_path(crate::fd::process_std_handle(0)).or({
                #[cfg(unix)]
                {
                    std::fs::read_link("/proc/self/fd/0").ok()
                }
                #[cfg(not(unix))]
                {
                    None
                }
            })?;
            let stdin_reopens = std::fs::metadata(&path).is_ok_and(|meta| {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::FileTypeExt;
                    if meta.file_type().is_char_device() {
                        return true;
                    }
                }
                meta.is_file()
            });
            if stdin_reopens {
                return Some(path);
            }
        }
        // rubash#2359: the fd-1/fd-2 twins of the fd-0 arm above.
        // The inherited process stdout/stderr endpoints carry no
        // FileFd either, so without these arms `/dev/stdout`,
        // `/dev/stderr`, `/dev/fd/1` and `/dev/fd/2` never resolved
        // to their target file: every gated fresh-open face fell
        // back to the shared-description serve, and the noclobber
        // refusal GNU applies to the resolved regular file
        // (redir.c:676 noclobber_open's stat gate, reached because
        // the stdio spellings take redir_open's plain open on a
        // HAVE_DEV_STDIN build) never fired for them — `set -C;
        // echo x > /dev/stdout` with stdout a regular file clobbered
        // where GNU refuses (bash 5.3.20 oracle probes). The
        // routing walk had a private copy of this resolution
        // (open_command_output_target's stdio fallback) without
        // the gate; the resolver is the one home, so the gate now
        // rides every face that asks it.
        // Any fd whose write endpoint IS the process stdout/stderr
        // resolves the same way — fds 1 and 2 themselves, and every
        // dup of them (`exec 3>&1`): the alias open names the dup'd
        // open file description, not the descriptor number, so a
        // numbered spelling of a stdout-bound fd re-opens stdout's
        // file (and takes the noclobber refusal under `set -C`)
        // exactly like /dev/stdout itself (rubash#2359: the stage
        // shape `echo x > /dev/fd/3 | cat` with `3>&1` and stdout a
        // regular file wrote through where GNU refuses).
        if matches!(
            self.fd_table.write_endpoint(fd),
            Some(FdWriteEndpoint::Stdout)
        ) {
            let path = crate::fd::disk_file_path(crate::fd::process_std_handle(1))?;
            if std::fs::metadata(&path).is_ok_and(|meta| meta.is_file()) {
                return Some(path);
            }
        }
        if matches!(
            self.fd_table.write_endpoint(fd),
            Some(FdWriteEndpoint::Stderr)
        ) {
            let path = crate::fd::disk_file_path(crate::fd::process_std_handle(2))?;
            if std::fs::metadata(&path).is_ok_and(|meta| meta.is_file()) {
                return Some(path);
            }
        }
        None
    }

    /// rubash#2385: the write endpoint a WRITE-MODE spelling open
    /// of fd `fd` yields when the fd's stream is a pipe — GNU's
    /// open() of the magic link attaches to the pipe's OTHER end
    /// (redir.c redir_open's plain open, redir.c:725), so the open
    /// succeeds even though the descriptor itself is read-only, and
    /// the bytes land in the very stream the read end serves. The
    /// alias layer's third question, after `fd_alias_reopen_path`
    /// (fresh open) and `fd_alias_spelling_open_error` (ENXIO):
    /// callers consult it only where those two have declined and no
    /// write endpoint exists to share — a descriptor WITH a write
    /// endpoint keeps the dup/shared serve, and a dup INSTRUCTION
    /// (`>&N`) never consults it at all (a dup of a read end keeps
    /// failing EBADF at the write, GNU's dup2 semantics).
    ///
    /// By the fd's READ endpoint kind (endpoint-keyed, never
    /// number-keyed — a dup of stdin carries InheritedProcessStdin,
    /// so its alias resolves to stdin's pipe exactly like
    /// /dev/stdin's):
    /// - a materialized byte channel (`Text` /
    ///   `ProcessSubstitution`) pairs with
    ///   `FdWriteEndpoint::PipeChannel` over the SAME queue;
    /// - a handle-backed FIFO (a streamed procsub's real pipe, an
    ///   inherited pipe fd, a coproc's stdout pipe, the process
    ///   stdin when it is a pipe) pairs, on unix, with the kernel's
    ///   own complementary end — `crate::fd::complementary_write_file`
    ///   performs the magic-link open GNU performs — wrapped as a
    ///   plain File endpoint so every downstream face already knows
    ///   how to carry it. Off unix there is no such open and the
    ///   resolver declines (the pre-#2385 EBADF stands there for
    ///   kernel pipes; in-memory channels still resolve);
    /// - every other kind (regular file, socket, directory, device)
    ///   declines: the existing arms own those opens.
    ///   rubash#2385: the pure predicate twin of
    ///   `fd_alias_complementary_write_endpoint` — whether a write-mode
    ///   spelling open of `fd` would mint a complementary end, without
    ///   performing the kernel-pipe magic open. Judgment faces (the
    ///   ordered walk's dup shortcut) consult it to decline shapes
    ///   that are opens, not dups; the resolver itself stays the only
    ///   place that mints the endpoint.
    pub(in crate::executor) fn fd_alias_complementary_write_available(&self, fd: u32) -> bool {
        match self.fd_table.read_endpoint(fd) {
            Some(FdReadEndpoint::Text(_)) | Some(FdReadEndpoint::ProcessSubstitution(_)) => true,
            Some(FdReadEndpoint::File(file)) => crate::fd::is_pipe_handle(file.handle),
            Some(FdReadEndpoint::CoprocStdout { fd: file, .. }) => {
                crate::fd::is_pipe_handle(file.handle)
            }
            Some(FdReadEndpoint::InheritedProcessStdin) => {
                crate::fd::is_pipe_handle(crate::fd::process_std_handle(0))
            }
            _ => false,
        }
    }

    pub(in crate::executor) fn fd_alias_complementary_write_endpoint(
        &self,
        fd: u32,
    ) -> Option<FdWriteEndpoint> {
        match self.fd_table.read_endpoint(fd) {
            Some(FdReadEndpoint::Text(input))
            | Some(FdReadEndpoint::ProcessSubstitution(input)) => {
                Some(FdWriteEndpoint::PipeChannel(PipeChannelEnd(input)))
            }
            Some(FdReadEndpoint::File(file)) => crate::fd::complementary_write_file(file.handle)
                .map(|opened| FdWriteEndpoint::File(FileFd::from_file(opened, file.path.clone()))),
            Some(FdReadEndpoint::CoprocStdout { fd: file, .. }) => {
                crate::fd::complementary_write_file(file.handle).map(|opened| {
                    FdWriteEndpoint::File(FileFd::from_file(opened, file.path.clone()))
                })
            }
            Some(FdReadEndpoint::InheritedProcessStdin) => {
                let handle = crate::fd::process_std_handle(0);
                crate::fd::complementary_write_file(handle).map(|file| {
                    FdWriteEndpoint::File(FileFd::from_file(file, PathBuf::from("/dev/stdin")))
                })
            }
            _ => None,
        }
    }

    /// rubash#2276: the error a spelling-open of fd `fd`'s alias
    /// (`/dev/fd/N`, `/dev/stdin`, ...) must fail with when the fd's
    /// endpoint is a connected socket — ENXIO — or None when the
    /// endpoint takes the ordinary alias rules. On a HAVE_DEV_FD
    /// build GNU performs no descriptor resolution at all: the
    /// spelling is a plain open() of the fd magic link
    /// (do_redirections' r_input/r_output arms via redir_open), and
    /// the kernel refuses to open a socket's magic link with ENXIO
    /// (`cat /dev/fd/3` on a /dev/tcp-connected fd 3 reports
    /// `No such device or address`, GNU 5.3.20 oracle). A pipe's
    /// magic link attaches and a regular file's re-opens, so only
    /// the socket kind fails. Descriptor faces are NOT spelling
    /// opens and never consult this: `<&N` still dups a socket and
    /// `read -u N` still reads it.
    pub(in crate::executor) fn fd_alias_spelling_open_error(&self, fd: u32) -> Option<io::Error> {
        let socket = match self.fd_table.read_endpoint(fd) {
            Some(FdReadEndpoint::File(file)) => {
                file.is_socket || crate::fd::is_socket_handle(file.handle)
            }
            _ => false,
        } || match self.fd_table.write_endpoint(fd) {
            Some(FdWriteEndpoint::File(file)) => {
                file.is_socket || crate::fd::is_socket_handle(file.handle)
            }
            _ => false,
        };
        socket.then(enxio_error)
    }

    /// rubash#2256: bind fd 0 to a fresh open of fd `source_fd`'s
    /// alias target when that endpoint re-opens fresh (the function
    /// call face, whose save/restore bookkeeping the caller owns);
    /// false when the endpoint keeps the dup model or the fresh
    /// open fails, leaving the caller's dup bind to proceed.
    pub(in crate::executor) fn bind_fd0_fresh_alias(&mut self, source_fd: u32) -> bool {
        let Some(path) = self.fd_alias_reopen_path(source_fd) else {
            return false;
        };
        match FileFd::open_read(path) {
            Ok(fresh) => {
                self.set_fd_input_file(0, fresh, false);
                true
            }
            Err(_) => false,
        }
    }

    /// Open fd `fd`'s endpoint the way an open of its alias spelling
    /// does (rubash#2256): a regular-file endpoint re-opens its
    /// target path — a fresh open file description at offset 0, the
    /// source descriptor's offset untouched — and every other
    /// endpoint kind takes the stream serve. A fresh open that
    /// fails (the file was unlinked while open: GNU's magic-link
    /// open still succeeds through the descriptor) falls back to
    /// the stream serve rather than failing the alias open.
    pub(in crate::executor) fn open_fd_read_endpoint(
        &self,
        fd: u32,
        target: &str,
    ) -> io::Result<crate::fd::RedirectFile> {
        // rubash#2276: a socket endpoint's spelling-open fails ENXIO
        // before any serve — the dup/stream fallback below is the
        // pipe rule, not the socket rule. (Descriptor-dup faces —
        // the `<&N` arm in apply_external_stdin_redirect and the
        // own-input-binding replay — call open_fd_read_endpoint_stream
        // directly since rubash#2530, so a dup never passes through
        // this spelling-open dispatch at all.)
        if let Some(error) = self.fd_alias_spelling_open_error(fd) {
            return Err(error);
        }
        if let Some(path) = self.fd_alias_reopen_path(fd) {
            if let Ok(file) = File::open(&path) {
                return Ok(crate::fd::RedirectFile::from(file));
            }
        }
        // rubash#3792: the #1963 alias fallback moved here from the
        // stream serve below — it belongs to the ALIAS shape only.
        // The stream serve is the `<&N` dup model (see its docs): a
        // dup serves the descriptor's own description, and a
        // write-only description's reads fail EBADF — it must never
        // re-open the descriptor's path for reading. The alias open
        // keeps its old answer: a file binding re-opens its path
        // (tried above; the retry here only re-reports the failure
        // for an unlinked target), any other open descriptor reads
        // EOF off the null device, and a descriptor with no endpoint
        // at all keeps the EBADF answer.
        if self.fd_table.read_endpoint(fd).is_none() {
            match self.fd_table.write_endpoint(fd) {
                Some(FdWriteEndpoint::File(file)) => {
                    return File::open(&file.path)
                        .map(crate::fd::RedirectFile::from)
                        .map_err(|e| crate::posix_errors::path_error(target, e));
                }
                Some(_) => {
                    return File::open(shell_path_to_windows(
                        "/dev/null",
                        &self.shell_state.env_vars,
                    ))
                    .map(crate::fd::RedirectFile::from);
                }
                None => {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("{target}: Bad file descriptor"),
                    ));
                }
            }
        }
        self.open_fd_read_endpoint_stream(fd, target)
    }

    /// The stream serve behind [`Executor::open_fd_read_endpoint`]:
    /// a duplicate of the endpoint's own description (shared
    /// offset), the materialized remainder for byte-channel
    /// endpoints. This is the right model for the `<&N` dup
    /// instruction and for consumers of the descriptor's own stream
    /// (fd 0's ambient stdin), never for an alias-spelling open of a
    /// regular file — that dispatch lives in the caller above.
    pub(in crate::executor) fn open_fd_read_endpoint_stream(
        &self,
        fd: u32,
        target: &str,
    ) -> io::Result<crate::fd::RedirectFile> {
        match self.fd_table.read_endpoint(fd) {
            // DuplicateHandle shares the kernel file object: the child sees
            // the fd at its current offset (POSIX open file description).
            Some(FdReadEndpoint::File(file_fd)) => file_fd
                .duplicate_redirect_file()
                .map_err(|e| crate::posix_errors::path_error(&file_fd.path.to_string_lossy(), e)),
            // rubash#1659: a coproc pipe read end is handle-backed
            // exactly like a file (its FileFd carries the pipe
            // handle); every sibling reader (read_all_bytes,
            // take_buffered_input_line, inherited_async_stdin)
            // already serves it, but this helper dropped it to
            // Bad file descriptor — so mapfile's `<&${COPROC[0]}`
            // string channel failed and fell through to reading
            // inherited process stdin (a hang on a held-open
            // pipe, or 0 lines on /dev/null).
            Some(FdReadEndpoint::CoprocStdout { fd: file_fd, .. }) => file_fd
                .duplicate_redirect_file()
                .map_err(|e| crate::posix_errors::path_error(&file_fd.path.to_string_lossy(), e)),
            Some(FdReadEndpoint::Text(_)) | Some(FdReadEndpoint::ProcessSubstitution(_)) => {
                let bytes = self
                    .virtual_fd_stdin_remaining_bytes(fd)
                    .unwrap_or_default();
                // GNU hands the child a dup of the same open file
                // description: bytes the child reads move the shared
                // offset — drain the source so the next consumer sees
                // the remainder, not a replay (procsub.tests
                // count_lines → 1,0,0,0,0).
                self.fd_table.drain_input_to_eof(fd);
                let path = self
                    .write_process_substitution_temp_bytes(&bytes)
                    .map_err(|_| io::Error::other("failed to materialize fd input"))?;
                // rubash#1691: same ad-hoc carrier bookkeeping as
                // open_input_redirect's consume branch.
                self.shell_state
                    .procsub_adhoc_carriers
                    .borrow_mut()
                    .push(path.clone());
                File::open(&path).map(crate::fd::RedirectFile::from)
            }
            Some(FdReadEndpoint::InheritedProcessStdin) => {
                super::super::inherited_stdin::duplicate_process_stdin()
                    .map(crate::fd::RedirectFile::from)
            }
            _ => {
                // rubash#3792: no read endpoint — the descriptor is
                // closed, or open write-only. This serve is the `<&N`
                // dup model (see the fn docs): it hands the consumer
                // the descriptor's OWN description, and a write-only
                // description's reads fail EBADF exactly as GNU's
                // dup2'd child reads do (redir.c:1193). The #1963
                // alias re-open (a fresh open of the descriptor's
                // target path) used to live here and served a dup of
                // a write-only fd with the file's content — the
                // emulated-cat face of #3792. It now lives in
                // open_fd_read_endpoint above, the alias dispatch,
                // where it belongs; a dup never passes through it.
                Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("{target}: Bad file descriptor"),
                ))
            }
        }
    }

    /// Drain a fd-table read endpoint to bytes (rubash#2793): the
    /// socket-aware form of the `read_to_end` the stdin text channel
    /// performs on the stream `open_fd_read_endpoint_stream` returns.
    /// A netopen endpoint's File wraps a SOCKET handle, and std's
    /// `File::read_to_end` reaches ReadFile, which rejects an
    /// overlapped socket with ERROR_INVALID_PARAMETER (rubash#1976)
    /// — the channel declined and the consumer saw an empty stdin
    /// (or the emulation declined and the command fell through to a
    /// foreign spawn that failed the same way). Socket endpoints
    /// drain through `crate::fd::read_some` (recv) until EOF instead;
    /// every other endpoint keeps the existing shared-offset dup +
    /// `read_to_end` exactly. Partial bytes survive a later hard
    /// error, like the call sites' existing `is_err() &&
    /// buf.is_empty()` decline; a hard error with zero bytes read
    /// is the Err (the call sites decline the text channel on it).
    pub(in crate::executor) fn read_fd_read_endpoint_bytes(
        &self,
        fd: u32,
        target: &str,
    ) -> io::Result<Vec<u8>> {
        #[cfg(windows)]
        if let Some(FdReadEndpoint::File(file_fd)) = self.fd_table.read_endpoint(fd) {
            if file_fd.is_socket || crate::fd::is_socket_handle(file_fd.handle) {
                let mut out = Vec::new();
                loop {
                    match crate::fd::read_some(file_fd.handle, 8192) {
                        Ok(chunk) if chunk.is_empty() => break,
                        Ok(chunk) => out.extend_from_slice(&chunk),
                        Err(error) => {
                            if out.is_empty() {
                                return Err(error);
                            }
                            break;
                        }
                    }
                }
                return Ok(out);
            }
        }
        let mut file = self.open_fd_read_endpoint_stream(fd, target)?;
        use std::io::Read as _;
        let mut buf = Vec::new();
        if file.read_to_end(&mut buf).is_err() && buf.is_empty() {
            return Err(io::Error::other("failed to read fd endpoint"));
        }
        Ok(buf)
    }
}
