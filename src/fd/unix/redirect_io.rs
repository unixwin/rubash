use super::*;

pub fn handle_to_file(h: HANDLE) -> std::fs::File {
    // Takes ownership of the fd, mirroring the Windows side where
    // handle_to_file wraps the raw handle into an owned File (no duplicate).
    // The old unix body dup'd and owned the COPY, leaking the caller's
    // original: BackgroundCapture::duplicate_write (shell_options.rs) hands
    // its fresh write-end dup in here, and the leaked intermediate kept the
    // capture pipe's write end open in the parent forever, so
    // BackgroundCapture::drain's close-then-read-to-EOF could never see EOF
    // -- the redir7.sub backquote-comsub hang (rubash#225), where GNU's
    // comsub read (subst.c:7434-7443: parent closes fildes[1], then
    // read_comsub) completes once every inherited writer exits.
    unsafe { std::fs::File::from_raw_fd(h) }
}

/// rubash#4211: the owned file object a redirect open produces. On
/// Windows this is an enum keeping a Winsock SOCKET out of
/// `std::fs::File` (whose Drop would run CloseHandle instead of
/// closesocket); on Unix every descriptor retires through close(2),
/// sockets and files alike, so the type is a thin File wrapper with
/// the same surface the Windows side exposes.
#[derive(Debug)]
pub struct RedirectFile(pub std::fs::File);

impl From<std::fs::File> for RedirectFile {
    fn from(file: std::fs::File) -> Self {
        Self(file)
    }
}

impl From<std::net::TcpStream> for RedirectFile {
    fn from(stream: std::net::TcpStream) -> Self {
        Self(std::fs::File::from(std::os::fd::OwnedFd::from(stream)))
    }
}

impl From<std::net::UdpSocket> for RedirectFile {
    fn from(socket: std::net::UdpSocket) -> Self {
        Self(std::fs::File::from(std::os::fd::OwnedFd::from(socket)))
    }
}

impl RedirectFile {
    /// Duplicate onto the same open file description (shared offset —
    /// libc::dup semantics).
    pub fn try_clone(&self) -> std::io::Result<Self> {
        self.0.try_clone().map(Self)
    }

    /// The raw fd view of the object.
    pub fn as_raw(&self) -> HANDLE {
        use std::os::fd::AsRawFd;
        self.0.as_raw_fd()
    }

    /// Consume the object and yield its raw fd.
    pub fn into_raw(self) -> HANDLE {
        use std::os::fd::IntoRawFd;
        self.0.into_raw_fd()
    }

    /// Whether the object is a socket descriptor (fstat S_ISSOCK) —
    /// the FileFd `is_socket` flag's unix answer. Both close and dup
    /// are the same syscall on unix, so this is bookkeeping.
    pub fn is_socket(&self) -> bool {
        is_socket_handle(self.as_raw())
    }

    /// Write all bytes through the raw-fd write(2) loop.
    pub fn write_all(&self, bytes: &[u8]) -> std::io::Result<()> {
        write_all(self.as_raw(), bytes)
    }

    /// Child-stdio form at the `Command` boundary.
    pub fn into_stdio(self) -> std::process::Stdio {
        std::process::Stdio::from(self.0)
    }

    /// `Some` unconditionally — every unix redirect object is a File.
    pub fn as_file(&self) -> Option<&std::fs::File> {
        Some(&self.0)
    }

    /// Consume into `Some(File)` unconditionally.
    pub fn into_file(self) -> Option<std::fs::File> {
        Some(self.0)
    }
}

impl std::io::Read for RedirectFile {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

impl std::io::Write for RedirectFile {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

impl std::io::Seek for RedirectFile {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        self.0.seek(pos)
    }
}

impl From<RedirectFile> for std::process::Stdio {
    fn from(file: RedirectFile) -> Self {
        file.into_stdio()
    }
}

/// Close a descriptor that is a socket (rubash#4211) — on unix the
/// close(2) every handle takes; the name exists so shared code can
/// spell the socket branch the way the Windows twin must.
pub fn close_socket_handle(h: HANDLE) {
    close_handle(h);
}

/// Duplicate a socket descriptor — libc::dup, the same call the file
/// lane uses on unix.
pub fn duplicate_socket_handle(h: HANDLE) -> std::io::Result<HANDLE> {
    duplicate_handle(h)
}

/// Adopt a raw fd into a [`RedirectFile`] — the socket-safe twin of
/// `handle_to_file`; on unix every descriptor adopts the same way.
pub fn handle_to_redirect_file(h: HANDLE) -> RedirectFile {
    RedirectFile(handle_to_file(h))
}

/// Adopt a raw SOCKET fd into a [`RedirectFile`] without the
/// `is_socket_handle` probe — the caller already knows the fd is a
/// socket (the FileFd `is_socket` flag). On unix every descriptor
/// adopts the same way, so this is `handle_to_redirect_file` spelled
/// for the socket branch (rubash#4211).
pub fn socket_handle_to_redirect_file(h: HANDLE) -> RedirectFile {
    RedirectFile(handle_to_file(h))
}

/// `write_file_all` twin for a redirect-target [`RedirectFile`].
pub fn write_redirect_file_all(file: &RedirectFile, bytes: &[u8]) -> std::io::Result<()> {
    file.write_all(bytes)
}

/// Anonymous pipe for background-job output capture (rubash#169); both ends
/// CLOEXEC — per-child writers go through `duplicate_handle_inheritable`.
pub fn create_capture_pipe() -> std::io::Result<(HANDLE, HANDLE)> {
    let mut fds = [0 as libc::c_int; 2];
    // libc::pipe2 is glibc/musl-only; Darwin exposes pipe + fcntl instead.
    #[cfg(target_os = "linux")]
    let rc = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
    #[cfg(not(target_os = "linux"))]
    let rc = unsafe { libc::pipe(fds.as_mut_ptr()) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    #[cfg(not(target_os = "linux"))]
    for fd in fds {
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
    }
    // rubash#3917: keep internal plumbing out of the user range — a
    // persistent `exec N>file` now dup2's onto its kernel number,
    // and a capture pipe sitting on a low number would be the
    // descriptor it displaces. move_to_high_fd returns the fd
    // unchanged when no high slot is free (GNU's own fallback,
    // general.c:730-733), so this never fails the pipe.
    let read_end = move_to_high_fd(fds[0]);
    let write_end = move_to_high_fd(fds[1]);
    Ok((read_end, write_end))
}

/// Read all bytes currently available without blocking (rubash#169
/// background-capture drain): flip O_NONBLOCK, read until EAGAIN, restore.
pub fn read_available(file: &std::fs::File) -> std::io::Result<Vec<u8>> {
    use std::os::fd::AsRawFd;
    let fd = file.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(std::io::Error::last_os_error());
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let got = unsafe { libc::read(fd, chunk.as_mut_ptr().cast(), chunk.len()) };
        if got > 0 {
            out.extend_from_slice(&chunk[..got as usize]);
            continue;
        }
        if got == 0 {
            break; // EOF: every writer (incl. the original end) is gone
        }
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::WouldBlock {
            break;
        }
        if err.kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        unsafe { libc::fcntl(fd, libc::F_SETFL, flags) };
        return Err(err);
    }
    unsafe { libc::fcntl(fd, libc::F_SETFL, flags) };
    Ok(out)
}

pub fn read_into(h: HANDLE, buf: &mut [u8]) -> std::io::Result<usize> {
    if buf.is_empty() {
        return Ok(0);
    }
    loop {
        if let Err(err) = crate::fault_injection::maybe_inject_read_eintr() {
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        let got = unsafe { libc::read(h, buf.as_mut_ptr().cast(), buf.len()) };
        if got >= 0 {
            return Ok(got as usize);
        }
        let err = std::io::Error::last_os_error();
        // A caught signal (the kernel-signal backend, builtins/kill.rs) must
        // not fake EOF or fail the read; retry and let the pending-signal
        // queue dispatch at the next command boundary.
        if err.kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        // Broken pipe on Unix reads as EPIPE -- an EOF-shaped end for the
        // coproc drain loop, matching the Windows ERROR_BROKEN_PIPE mapping.
        if err.raw_os_error() == Some(libc::EPIPE) {
            return Ok(0);
        }
        return Err(err);
    }
}

pub fn read_some(h: HANDLE, n: usize) -> std::io::Result<Vec<u8>> {
    let mut buf = vec![0u8; n.max(1)];
    let got = read_into(h, &mut buf)?;
    buf.truncate(got);
    Ok(buf)
}

pub fn write_all(h: HANDLE, bytes: &[u8]) -> std::io::Result<()> {
    write_all_with_fd(None, h, bytes)
}

/// Keep the shell descriptor distinct from the backing OS handle.
pub(crate) fn write_all_with_fd(fd: Option<u32>, h: HANDLE, bytes: &[u8]) -> std::io::Result<()> {
    crate::fault_injection::maybe_inject_write_fault(fd)?;
    let mut off = 0usize;
    while off < bytes.len() {
        let n = unsafe { libc::write(h, bytes[off..].as_ptr().cast(), bytes.len() - off) };
        if n < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        off += n as usize;
    }
    Ok(())
}

pub fn seek_end(h: HANDLE) -> std::io::Result<()> {
    if unsafe { libc::lseek(h, 0, libc::SEEK_END) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Absolute seek — GNU read.def zsyncfd (builtins/read.def:940) parity,
/// see windows_impl::seek_absolute.
pub fn seek_absolute(h: HANDLE, pos: u64) -> std::io::Result<()> {
    // 32-bit unixes (armv7 android) have off_t = i32; saturate instead of
    // truncating (matching zsyncfd's behavior for absurd offsets).
    let offset = libc::off_t::try_from(pos).unwrap_or(libc::off_t::MAX);
    if unsafe { libc::lseek(h, offset, libc::SEEK_SET) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Relative rewind by `back` bytes (lseek SEEK_CUR with a negative
/// offset): GNU read.def zsyncfd's `lseek (fd, -(nr - ind), SEEK_CUR)`.
pub fn seek_back(h: HANDLE, back: u64) -> std::io::Result<()> {
    let back = libc::off_t::try_from(back)
        .map_err(|_| std::io::Error::from_raw_os_error(libc::EOVERFLOW))?;
    if unsafe { libc::lseek(h, -back, libc::SEEK_CUR) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    #[cfg(test)]
    SEEK_BACK_CALLS.with(|c| c.set(c.get() + 1));
    Ok(())
}

#[cfg(test)]
thread_local! {
    /// Test-only count of relative rewinds on this thread.
    pub(crate) static SEEK_BACK_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Test-only count of origin queries (file_position) on this thread.
    pub(crate) static FILE_POSITION_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Current file position.
pub fn file_position(h: HANDLE) -> std::io::Result<u64> {
    #[cfg(test)]
    FILE_POSITION_CALLS.with(|c| c.set(c.get() + 1));
    let pos = unsafe { libc::lseek(h, 0, libc::SEEK_CUR) };
    if pos < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(pos as u64)
}

pub fn process_std_handle(fd: u32) -> HANDLE {
    match fd {
        0 => 0,
        1 => 1,
        _ => 2,
    }
}

/// Live direction of an open descriptor: `(readable, writable)` from the
/// F_GETFL access mode, or `None` when the descriptor is not open.
pub fn fd_directions(fd: u32) -> Option<(bool, bool)> {
    let flags = unsafe { libc::fcntl(fd as libc::c_int, libc::F_GETFL, 0) };
    if flags < 0 {
        return None;
    }
    match flags & libc::O_ACCMODE {
        libc::O_RDONLY => Some((true, false)),
        libc::O_WRONLY => Some((false, true)),
        _ => Some((true, true)),
    }
}

/// Descriptors >= 3 that are open in this process, each with its live
/// direction — the process-inherited descriptor set a fresh shell starts
/// with. GNU keeps no registry of inherited descriptors: redir.c
/// validates a dup source against the kernel (`fcntl (redirector,
/// F_GETFD, 0) != -1`, redir.c:1160, do_redirection_internal's r_dup
/// arm), so kernel state IS the ground truth rubash's virtual FdTable
/// must be seeded from at Executor::new (rubash#1557).
///
/// Enumeration prefers /proc/self/fd (exact at any descriptor number);
/// the directory stream's own descriptor appears in the listing, so
/// every candidate is validated through `fd_directions` after the
/// stream is dropped — the stream descriptor is closed by then and
/// drops out. Without /proc, probe 3..=1023 directly.
/// rubash#4331: no-op on POSIX — there is no process-wide inheritable
/// flag on the std descriptors to clear; per-descriptor close-on-exec
/// discipline is the fd layer's own business. The Windows
/// implementation lives in windows_impl.rs.
pub fn disable_std_handle_inheritance() {}

pub fn inherited_open_fds() -> Vec<(u32, bool, bool)> {
    let mut candidates: Vec<u32> = Vec::new();
    let mut listed = false;
    if let Ok(stream) = std::fs::read_dir("/proc/self/fd") {
        listed = true;
        for entry in stream.flatten() {
            if let Ok(fd) = entry.file_name().to_string_lossy().parse::<u32>() {
                if fd >= 3 {
                    candidates.push(fd);
                }
            }
        }
    }
    if !listed {
        candidates = (3..=1023).collect();
    }
    candidates.sort_unstable();
    candidates.dedup();
    candidates
        .into_iter()
        .filter_map(|fd| fd_directions(fd).map(|(readable, writable)| (fd, readable, writable)))
        .collect()
}

/// Display/reopen path label for an inherited descriptor: the readlink
/// target when it names a real filesystem object, else the /dev/fd alias
/// (pipes, sockets and anon inodes readlink to `pipe:[...]`-style
/// pseudo-names that no open(2) accepts).
pub fn inherited_fd_path(fd: u32) -> std::path::PathBuf {
    if let Ok(target) = std::fs::read_link(format!("/proc/self/fd/{fd}")) {
        if target.is_absolute() && !target.to_string_lossy().contains(":[") {
            return target;
        }
    }
    std::path::PathBuf::from(format!("/dev/fd/{fd}"))
}

fn open_flags_for(append: bool, create_new: bool) -> (libc::c_int, libc::mode_t) {
    // Mirrors the Windows access mapping in open_file_*: read = GENERIC_READ,
    // write = GENERIC_WRITE, append = write + forced end-of-file writes.
    let base = if append {
        libc::O_WRONLY | libc::O_CREAT | libc::O_APPEND
    } else {
        libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC
    };
    let mode: libc::mode_t = 0o644;
    if create_new {
        (base | libc::O_EXCL, mode)
    } else {
        (base, mode)
    }
}

pub fn open_file_read(path: &std::path::Path) -> std::io::Result<HANDLE> {
    let n = unsafe {
        libc::open(
            std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "NUL in path"))?
                .as_ptr(),
            libc::O_RDONLY | libc::O_CLOEXEC,
        )
    };
    if n < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(n)
}

pub fn open_file_write_trunc(path: &std::path::Path) -> std::io::Result<HANDLE> {
    let (flags, mode) = open_flags_for(false, false);
    open_wr(path, flags, mode)
}

pub fn open_file_create_new(path: &std::path::Path) -> std::io::Result<HANDLE> {
    let (flags, mode) = open_flags_for(false, true);
    open_wr(path, flags, mode)
}

pub fn open_file_append(path: &std::path::Path) -> std::io::Result<HANDLE> {
    let (flags, mode) = open_flags_for(true, false);
    open_wr(path, flags, mode)
}

pub fn open_file_append_existing(path: &std::path::Path) -> std::io::Result<HANDLE> {
    open_wr(path, libc::O_WRONLY | libc::O_APPEND, 0o644)
}

pub fn open_file_readwrite(path: &std::path::Path) -> std::io::Result<HANDLE> {
    let n = unsafe {
        libc::open(
            std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "NUL in path"))?
                .as_ptr(),
            libc::O_RDWR | libc::O_CREAT | libc::O_CLOEXEC,
            0o644,
        )
    };
    if n < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(n)
}

fn open_wr(
    path: &std::path::Path,
    flags: libc::c_int,
    mode: libc::mode_t,
) -> std::io::Result<HANDLE> {
    let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "NUL in path"))?;
    let n = unsafe { libc::open(c.as_ptr(), flags | libc::O_CLOEXEC, mode as libc::c_uint) };
    if n < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(n)
}

/// `/dev/null` on Unix needs no inherit-flag dance: fork/exec inherits all
/// fds by default. Keep the fd CLOEXEC-off so whitelisted spawns inherit it.
pub fn open_null_device() -> std::io::Result<HANDLE> {
    open_file_read(std::path::Path::new("/dev/null"))
}

#[allow(dead_code)]
pub fn open_null_device_inheritable() -> std::io::Result<HANDLE> {
    let fd = open_null_device()?;
    set_inheritable(fd, true)?;
    Ok(fd)
}
