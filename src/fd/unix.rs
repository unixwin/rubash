//! Unix implementation of the fd-layer API surface (Q12 L1).
//!
//! The Windows side models fds as raw HANDLEs in an explicit table because
//! win32 handle inheritance is opt-in per handle. Unix needs none of that:
//! fork inherits everything, `dup`/`pipe`/`open` give real integer fds, and
//! `FdEntry`'s "duplicate shares the file offset" invariant is what the
//! kernel already does. So this shim is a thin POSIX translation of the same
//! 18-symbol surface `crate::fd` exposes to consumers, with HANDLE = RawFd.
//!
//! Semantics preserved (docs/governance 3.6 / fd_table.rs header):
//!   - duplicate_handle shares the open file description (offset shared) --
//!     exactly libc::dup.
//!   - spawn_whitelisted's "exactly these handles survive" rule maps to
//!     close-on-exec: every fd the child must keep is dup'd past the exec
//!     barrier; everything else is CLOEXEC and disappears.

use std::os::fd::{FromRawFd, RawFd};
use std::os::unix::process::ExitStatusExt;

// clippy::upper_case_acronyms: the alias deliberately mirrors the
// Windows HANDLE twin's spelling so both fd modules read alike.
#[allow(clippy::upper_case_acronyms)]
pub type HANDLE = RawFd; // isize-compatible integer fd

/// niubash#519: DOS device names (CON, CONIN$, NUL, COMx, …) are a
/// Windows spelling class — no path is one off Windows. Stub mirror of
/// `windows_impl::is_dos_device_path` so `crate::fd` consumers resolve
/// on every target (the executor's own wrapper documents the same
/// "always false off Windows" contract).
pub fn is_dos_device_path(_path: &std::path::Path) -> bool {
    false
}

pub fn close_handle(h: HANDLE) {
    // fd 0/1/2 are the process's live stdio; closing them is the caller's
    // explicit decision and happens through other paths.
    if h >= 0 {
        unsafe { libc::close(h) };
    }
}

/// Result of a bounded readability wait on an fd.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadWait {
    Ready,
    Timeout,
}

/// rubash#2476: whether a standard descriptor was CLOSED at exec —
/// the state GNU starts from, before any runtime initialization.
///
/// A Rust process cannot observe this from `main`: std::rt::init
/// sanitizes the standard descriptors, opening /dev/null over any
/// that were closed at exec, so by the time user code runs a
/// born-closed fd 1 is indistinguishable from a genuine
/// `>/dev/null` redirect — the descriptor is open and writes to it
/// succeed. GNU (C) keeps the descriptor closed: a builtin's
/// buffered output fails at sh_chkwrite's fflush (builtins/common.c:
/// 319) with EBADF, producing `echo: write error: Bad file
/// descriptor` and status 1.
///
/// The capture therefore runs in a loader constructor (ELF
/// `.init_array`; Mach-O `__mod_init_func`), which the dynamic
/// loader invokes before the Rust runtime's sanitization. It uses
/// only fcntl and atomic stores — no std, no allocation. Values:
/// 0 = never captured (unsupported platform / constructor not
/// linked), 1 = open at exec, 2 = closed at exec. Only the fd
/// table's fd-1 seed consults it (see FdTable::new): a descriptor
/// genuinely redirected from /dev/null was OPEN at exec (value 1)
/// and keeps the normal Stdout endpoint.
static STD_FD_AT_EXEC: [std::sync::atomic::AtomicU8; 3] = [
    std::sync::atomic::AtomicU8::new(0),
    std::sync::atomic::AtomicU8::new(0),
    std::sync::atomic::AtomicU8::new(0),
];

extern "C" fn capture_std_fds_at_exec() {
    for fd in 0..3i32 {
        let open = unsafe { libc::fcntl(fd, libc::F_GETFD, 0) } >= 0;
        STD_FD_AT_EXEC[fd as usize].store(
            if open { 1 } else { 2 },
            std::sync::atomic::Ordering::Relaxed,
        );
    }
}

#[cfg(any(
    target_os = "linux",
    target_os = "android",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "dragonfly"
))]
#[used]
#[link_section = ".init_array"]
static STD_FD_AT_EXEC_CTOR: extern "C" fn() = capture_std_fds_at_exec;

#[cfg(any(target_os = "macos", target_os = "ios"))]
#[used]
#[link_section = "__DATA,__mod_init_func"]
static STD_FD_AT_EXEC_CTOR: extern "C" fn() = capture_std_fds_at_exec;

/// True when descriptor `fd` (0..=2) was closed at exec, per the
/// loader-constructor capture above. False when the descriptor was
/// open, and false when no capture ran (the pre-#2476 behavior is
/// the safe fallback on platforms without a constructor section).
pub fn std_fd_closed_at_exec(fd: u32) -> bool {
    STD_FD_AT_EXEC
        .get(fd as usize)
        .is_some_and(|state| state.load(std::sync::atomic::Ordering::Relaxed) == 2)
}

/// GNU builtins/read.def fstat gate (`tmsec = tmusec = 0` on S_ISREG):
/// a regular-file input disables `read -t` entirely.
// clippy::useless_conversion: the widenings are load-bearing on
// bionic/darwin where the raw types are narrower than u32.
#[allow(clippy::useless_conversion)]
pub fn is_disk_file(h: HANDLE) -> bool {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    unsafe {
        libc::fstat(h, &mut st) == 0
            && (u32::from(st.st_mode) & u32::from(libc::S_IFMT)) == u32::from(libc::S_IFREG)
    }
}

/// One fstat(2) answering both `is_pipe_handle` and `is_disk_file`
/// (rubash#3232): the `read` builtin classifies the same descriptor for
/// the blocking-read window and for the chunked-file arm in one call
/// chain, and each classification used to be its own syscall.
#[allow(clippy::useless_conversion)]
pub fn handle_pipe_disk(h: HANDLE) -> (bool, bool) {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(h, &mut st) } != 0 {
        return (false, false);
    }
    let kind = u32::from(st.st_mode) & u32::from(libc::S_IFMT);
    (
        kind == u32::from(libc::S_IFIFO),
        kind == u32::from(libc::S_IFREG),
    )
}

/// rubash#3432: the (device, inode, mtime seconds, mtime
/// nanoseconds) of the open file description behind `h`, from
/// fstat(2) — the identity/mtime the `__RUBASH_FD_STAT_<fd>` mark
/// carries. GNU's sh_stat (lib/sh/eaccess.c:80) stats the descriptor
/// the process holds; in GNU the shell's OS fd N IS user fd N, so a
/// plain stat() of /proc/self/fd/N lands on the bound file, while
/// here the OS fd namespace is shifted (the cwd anchor holds OS fd
/// 3) and only the fstat of the fd-table entry's handle names the
/// same file. None when the descriptor is closed or fstat fails.
/// The nanosecond arm follows the cp_stat_mtime_nsec idiom in
/// src/executor/external_file_builtins.rs: the libc crate flattens
/// the timespec's nanoseconds into their own field on every unix
/// target the suite builds for, and the remaining targets answer 0.
// clippy::useless_conversion: st_mtime is c_long (i64) on the 64-bit
// linux targets; the widening is real on armv7 bionic.
#[allow(clippy::useless_conversion)]
pub fn fd_stat_parts(h: HANDLE) -> Option<(u64, u64, i64, i64)> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(h, &mut st) } != 0 {
        return None;
    }
    Some((
        st.st_dev as u64,
        st.st_ino as u64,
        i64::from(st.st_mtime),
        stat_mtime_nsec(&st),
    ))
}

#[cfg(any(
    target_os = "android",
    all(target_os = "linux", target_env = "gnu"),
    all(target_os = "linux", not(target_env = "gnu")),
    target_os = "macos",
    target_os = "ios",
))]
// clippy::useless_conversion: the field is c_long (i64) on the 64-bit
// linux targets; the widening is real on armv7 bionic.
#[allow(clippy::useless_conversion)]
fn stat_mtime_nsec(st: &libc::stat) -> i64 {
    // glibc, musl and bionic flatten the nanoseconds into their own
    // field; its width follows the target's c_long (i32 on armv7).
    // Darwin's C header keeps the st_mtimespec pair, but the libc
    // crate flattens it the same way.
    i64::from(st.st_mtime_nsec)
}

#[cfg(not(any(
    target_os = "android",
    target_os = "linux",
    target_os = "macos",
    target_os = "ios",
)))]
fn stat_mtime_nsec(_st: &libc::stat) -> i64 {
    0
}

/// S_ISFIFO — the handle refers to a pipe/FIFO. GNU test.c's `-p`
/// file test on an fd path resolves through the descriptor itself, so
/// fd slots backed by a real OS pipe (e.g. `exec N< <(...)`, which
/// stores the pipe reader as a File endpoint) must classify as pipes
/// (rubash#1467).
// clippy::useless_conversion: the widenings are load-bearing on
// bionic/darwin where the raw types are narrower than u32.
#[allow(clippy::useless_conversion)]
pub fn is_pipe_handle(h: HANDLE) -> bool {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    unsafe {
        libc::fstat(h, &mut st) == 0
            && (u32::from(st.st_mode) & u32::from(libc::S_IFMT)) == u32::from(libc::S_IFIFO)
    }
}

/// rubash#2385: open the complementary (write) end of the pipe a
/// read handle refers to — the operation GNU's open() of
/// `/proc/self/fd/N` performs on a pipe descriptor (the magic-link
/// open attaches to the pipe's other end). The returned File owns a
/// NEW open file description of the pipe's write side; closing it
/// never touches `h`. None when `h` is not a FIFO or the link open
/// fails. The O_WRONLY open cannot block: the caller holds the
/// pipe's read end open through `h` itself, so a reader exists.
pub fn complementary_write_file(h: HANDLE) -> Option<std::fs::File> {
    if !is_pipe_handle(h) {
        return None;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .open(format!("/proc/self/fd/{h}"))
        .ok()
}

/// S_ISSOCK — the handle refers to a socket. The Windows twin
/// (windows_impl::is_socket_handle) exists for the spawn layer; the
/// fd-fact classification (rubash#2132) needs the same judgment on
/// unix, where an inherited socketpair end is otherwise
/// indistinguishable from a pipe to a mode-only probe.
// clippy::useless_conversion: the widenings are load-bearing on
// bionic/darwin where the raw types are narrower than u32.
#[allow(clippy::useless_conversion)]
pub fn is_socket_handle(h: HANDLE) -> bool {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    unsafe {
        libc::fstat(h, &mut st) == 0
            && (u32::from(st.st_mode) & u32::from(libc::S_IFMT)) == u32::from(libc::S_IFSOCK)
    }
}

/// The filesystem path an open regular-file descriptor refers to, or
/// None for pipes/ttys/devices. GNU's `open("/proc/self/fd/N", O_RDONLY)`
/// on a regular file performs a FRESH open at offset 0 — callers
/// emulating /dev/fd reopen semantics need the path (dup would share the
/// writer's offset). `/proc` itself is the authority; non-proc hosts fall
/// back to fstat+FCNTL-less unknown → None.
pub fn disk_file_path(h: HANDLE) -> Option<std::path::PathBuf> {
    if !is_disk_file(h) {
        return None;
    }
    std::fs::read_link(format!("/proc/self/fd/{h}")).ok()
}

/// isatty(fd) — `test -t`'s terminal probe (GNU test.c).
pub fn is_console_handle(h: HANDLE) -> bool {
    unsafe { libc::isatty(h) == 1 }
}

/// True when the tty is in canonical (line) input mode — the mode where
/// the kernel line discipline gives the VEOF char (Ctrl-D) its EOF
/// meaning. With ICANON off (the one-char/raw modes read.def installs
/// for `-n`/`-d`/deadline reads) 0x04 is ordinary data. On a canonical
/// tty the kernel never delivers the VEOF byte itself, so this only
/// tells the read transports whether a 0x04 byte they DO receive (a
/// Windows console has no kernel VEOF) carries EOF semantics.
pub fn console_line_input_mode(h: HANDLE) -> bool {
    if !is_console_handle(h) {
        return false;
    }
    let mut termios: libc::termios = unsafe { std::mem::zeroed() };
    unsafe { libc::tcgetattr(h, &mut termios) == 0 && (termios.c_lflag & libc::ICANON) != 0 }
}

/// S_ISCHR — `test -c` (GNU test.c filetest).
// clippy::useless_conversion: the widenings are load-bearing on
// bionic/darwin where the raw types are narrower than u32.
#[allow(clippy::useless_conversion)]
pub fn is_char_device_handle(h: HANDLE) -> bool {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    unsafe {
        libc::fstat(h, &mut st) == 0
            && (u32::from(st.st_mode) & u32::from(libc::S_IFMT)) == u32::from(libc::S_IFCHR)
    }
}

/// Guard that switches a tty input fd to per-character reads for the
/// duration of a `read` builtin call — the termios form of GNU
/// builtins/read.def ttfd_onechar (ICANON off): a single keystroke
/// completes the read without a newline. `None` when `h` is not a tty.
pub struct ConsoleOnecharGuard {
    fd: HANDLE,
    saved: libc::termios,
}

impl ConsoleOnecharGuard {
    /// The tty driver is not echoing in this mode; consumed bytes go back to
    /// the same terminal so `read -n1` looks like its line-mode form.
    pub fn echo_byte(&self, byte: u8) {
        if !is_console_handle(self.fd) {
            return;
        }
        let _ = write_all(self.fd, &[byte]);
    }
}

impl Drop for ConsoleOnecharGuard {
    fn drop(&mut self) {
        unsafe {
            libc::tcsetattr(self.fd, libc::TCSADRAIN, &self.saved);
        }
    }
}

/// Silenced echo with canonical buffering kept — the read.def:603-621
/// `ttfd_noecho` shape (`read -s` without -n/-d).
pub fn enter_console_noecho_mode(h: HANDLE) -> Option<ConsoleOnecharGuard> {
    if !is_console_handle(h) {
        return None;
    }
    let mut saved: libc::termios = unsafe { std::mem::zeroed() };
    unsafe {
        if libc::tcgetattr(h, &mut saved) != 0 {
            return None;
        }
    }
    let mut silenced = saved;
    silenced.c_lflag &= !libc::ECHO;
    unsafe {
        if libc::tcsetattr(h, libc::TCSADRAIN, &silenced) != 0 {
            return None;
        }
    }
    Some(ConsoleOnecharGuard { fd: h, saved })
}

/// Enter per-character tty read mode. Returns `None` (and changes nothing)
/// when `h` is not a tty.
pub fn enter_console_onechar_mode(h: HANDLE) -> Option<ConsoleOnecharGuard> {
    if !is_console_handle(h) {
        return None;
    }
    let mut saved: libc::termios = unsafe { std::mem::zeroed() };
    unsafe {
        if libc::tcgetattr(h, &mut saved) != 0 {
            return None;
        }
    }
    let mut raw = saved;
    raw.c_lflag &= !(libc::ICANON | libc::ECHO);
    raw.c_cc[libc::VMIN] = 1;
    raw.c_cc[libc::VTIME] = 0;
    unsafe {
        if libc::tcsetattr(h, libc::TCSADRAIN, &raw) != 0 {
            return None;
        }
    }
    Some(ConsoleOnecharGuard { fd: h, saved })
}

/// Bounded readability wait — the direct POSIX form of GNU
/// builtins/read.def's select() on fd 0 (`shtimer_select`). HUP/ERR/NVAL
/// count as Ready: select() reports a broken/EOF fd as readable too.
pub fn wait_readable(h: HANDLE, timeout: std::time::Duration) -> ReadWait {
    let ms = timeout.as_millis().min(i32::MAX as u128 - 1) as libc::c_int;
    let mut pfd = libc::pollfd {
        fd: h,
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        let n = unsafe { libc::poll(&mut pfd, 1, ms) };
        if n < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue; // EINTR: the deadline is absolute, not per-poll
            }
            return ReadWait::Ready; // error → treat as readable like select
        }
        return if n == 0 {
            ReadWait::Timeout
        } else {
            ReadWait::Ready
        };
    }
}

pub fn duplicate_handle(h: HANDLE) -> std::io::Result<HANDLE> {
    let n = unsafe { libc::fcntl(h, libc::F_DUPFD_CLOEXEC, 0) };
    if n < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(n)
}

/// dup + FD_CLOEXEC: the Unix analogue of "inheritable duplicate" -- the
/// duplicate survives into children spawned by the shell.
///
/// rubash#3917 round 6 (f4cond S1): the duplicate is requested at or
/// above SHELL_FD_BASE (10, redir.c:86) — NEVER the lowest free number.
/// A plain dup lands on the lowest free descriptor, which can be a user
/// fd the shell considers CLOSED (e.g. 3 after `exec 3<&-`); made
/// inheritable and inherited by a plain-spawn child (the `>(...)` body,
/// which takes no pre_exec close-all), it resurrects that number in the
/// child's fd table, so the body's `>&3` succeeds where GNU reports
/// `Bad file descriptor`. The number itself is only a transport key —
/// every consumer re-dups it onto its target number at restore
/// (init.rs) or takes it as a stdio slot — so the floor costs nothing
/// and matches dup_adopted_fd's floor below.
pub fn duplicate_handle_inheritable(h: HANDLE) -> std::io::Result<HANDLE> {
    let n = unsafe { libc::fcntl(h, libc::F_DUPFD_CLOEXEC, 10) };
    if n < 0 {
        return Err(std::io::Error::last_os_error());
    }
    set_inheritable(n, true)?;
    Ok(n)
}

/// rubash#4252: parent-side duplicate at or above SHELL_FD_BASE (10)
/// with `FD_CLOEXEC` preserved, for staging descriptors (such as
/// `ambient_procsub_spawn_fd`) that are re-duplicated per child at
/// spawn time and must never leak across `exec` into unrelated
/// children.
pub fn duplicate_handle_cloexec(h: HANDLE) -> std::io::Result<HANDLE> {
    let n = unsafe { libc::fcntl(h, libc::F_DUPFD_CLOEXEC, 10) };
    if n < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(n)
}

/// rubash#4252: duplicate a descriptor for `std::process::Command`
/// `stdin`/`stdout`/`stderr` (`Stdio::from`). On Unix, `dup2` onto
/// fd 0/1/2 in the child clears `FD_CLOEXEC` on the target stdio
/// slot, so keeping `FD_CLOEXEC` set on the source staging fd prevents
/// an extra alias from leaking at `>= 10` across `exec`.
pub fn duplicate_handle_for_stdio(h: HANDLE) -> std::io::Result<HANDLE> {
    duplicate_handle_cloexec(h)
}

/// rubash#1838: duplicate an inherited descriptor for adoption into an
/// executor's fd table. The table's FileFd drop closes the handle it
/// holds, so the adopted handle must be the executor's own duplicate —
/// never the host process's original descriptor: an Executor embedded
/// in a host process (the test harness, niubash) does not own the
/// host's descriptors, and closing one out from under a host-side
/// owner aborts the process on std's IO-safety check when that owner
/// drops. The duplicate names the same open file description (shared
/// offset and status flags), so shell-visible semantics are unchanged.
/// F_DUPFD_CLOEXEC matches this module's other executor-owned
/// descriptors — the spawn path arranges child layouts explicitly, so
/// table handles are never inherited raw.
///
/// The duplicate is requested at or above SHELL_FD_BASE (10,
/// redir.c:86) — the floor GNU's own descriptor saves use
/// (redir.c:940). The adopted duplicate is an executor-internal
/// handle; the low numbers are the user's redirection space. Parking
/// the duplicate on a free low number makes it a phantom occupant of
/// that number: /proc/$$/fd names it there, and the persistent-exec
/// placement (FdTable::place_persistent_file) mistakes the adoption
/// entry holding it for a live binding on the number and refuses the
/// unconditional dup2 GNU performs (redir.c:1017/:1120) — so
/// `exec N>file` stayed virtual whenever an inherited descriptor's
/// adoption had landed on N first (rubash#3917).
pub fn dup_adopted_fd(fd: u32) -> Option<HANDLE> {
    let n = unsafe { libc::fcntl(fd as HANDLE, libc::F_DUPFD_CLOEXEC, 10) };
    if n < 0 {
        None
    } else if high_fd_ceiling() > 64 {
        Some(move_to_high_fd(n))
    } else {
        Some(n)
    }
}

/// Where a run of saved duplicates goes: each to the highest free
/// descriptor from SHELL_FD_BASE up; the low numbers scripts use are the
/// last resort (rubash#3917). Copying a whole table (`FdTable::saved_table`)
/// with one of these is a single walk down the numbers; searching from
/// the ceiling again for every entry cost N * N probes, 45,000 system
/// calls per `( : )` with 240 descriptors.
pub(crate) struct DupSlots {
    /// Every slot from here up was found taken, or was handed out.
    unprobed: i32,
    /// The lowest number a duplicate may take when all others are.
    last_resort: HANDLE,
}

impl DupSlots {
    /// redir.c:86 SHELL_FD_BASE.
    const FLOOR: HANDLE = 10;

    pub(crate) fn new() -> Self {
        let ceiling = high_fd_ceiling();
        if ceiling > 64 {
            Self {
                unprobed: ceiling,
                last_resort: 4,
            }
        } else {
            // A table this small keeps its saves right above the floor and
            // leaves the few numbers below it to the script.
            Self {
                unprobed: Self::FLOOR,
                last_resort: Self::FLOOR,
            }
        }
    }

    /// Duplicate `fd` close-on-exec onto the next free slot, or with none
    /// left below the ceiling onto any from the floor up (redir.c:965
    /// F_DUPFD).
    pub(crate) fn duplicate(&mut self, fd: HANDLE) -> std::io::Result<HANDLE> {
        let _move_guard = HIGH_FD_MOVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(slot) = highest_free_fd(Self::FLOOR, self.unprobed) {
            self.unprobed = slot;
            if unsafe { libc::dup2(fd, slot) } >= 0 {
                unsafe { libc::fcntl(slot, libc::F_SETFD, libc::FD_CLOEXEC) };
                return Ok(slot);
            }
            // Fall through to F_DUPFD_CLOEXEC if a cached high slot became
            // unusable (e.g. an embedding host lowered soft RLIMIT_NOFILE) or
            // return the F_DUPFD_CLOEXEC error if `fd` itself is invalid.
        }
        self.unprobed = Self::FLOOR;
        for floor in [Self::FLOOR, self.last_resort] {
            let low = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, floor) };
            if low >= 0 {
                return Ok(low);
            }
        }
        Err(std::io::Error::last_os_error())
    }
}

/// Serializes the probe-then-dup2 of `move_to_high_fd` and `DupSlots`.
static HIGH_FD_MOVE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// GNU general.h:257 HIGH_FD_MAX and general.c:702-733
/// `move_to_high_fd(fd, check_new=1, maxfd=-1)`: the ceiling a
/// persistent internal descriptor is moved below — the descriptor
/// table size capped at 256 (20 when the query fails). bash spends
/// this on exactly the class the cwd anchor belongs to: fds that must
/// outlive the shell's own bookkeeping but must not collide with the
/// low numbers user redirections walk (script fd shell.c:1700,
/// coproc parent pipe subst.c:6392, saved stdout subst.c:7037).
pub(crate) const HIGH_FD_MAX: i32 = 256;

/// The scan ceiling of `move_to_high_fd` with maxfd=-1: the live
/// descriptor-table size (`sysconf(_SC_OPEN_MAX)`, the
/// getdtablesize(2) equivalent bash's compat layer resolves to),
/// with 20 substituted when the query fails and capped at
/// HIGH_FD_MAX — general.c:705-713.
fn high_fd_ceiling() -> i32 {
    let n = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) };
    if n <= 0 {
        20
    } else {
        n.min(HIGH_FD_MAX as libc::c_long) as i32
    }
}

/// Numbers probed one at a time before the rest of a range is polled.
const HIGH_FD_PROBES: i32 = 8;

/// general.c:718 check_new: a failing F_GETFD is a free descriptor.
fn fd_is_free(fd: HANDLE) -> bool {
    unsafe { libc::fcntl(fd, libc::F_GETFD, 0) < 0 }
}

/// The highest free descriptor in `floor..below` (`below` at most
/// HIGH_FD_MAX), the one general.c:715-719 reaches by probing downwards.
/// With many descriptors open that was a probe per number on every
/// `exec N<file` save; on Linux one poll(2) names the free numbers of the
/// whole range. Nothing is remembered between calls.
fn highest_free_fd(floor: HANDLE, below: i32) -> Option<HANDLE> {
    let top = floor.max(below - HIGH_FD_PROBES);
    if let Some(fd) = (top..below).rev().find(|&fd| fd_is_free(fd)) {
        return Some(fd);
    }
    if top <= floor {
        return None;
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let mut slots = [libc::pollfd {
            fd: -1,
            events: 0,
            revents: 0,
        }; HIGH_FD_MAX as usize];
        if let Some(slots) = slots.get_mut(..(top - floor) as usize) {
            for (slot, fd) in slots.iter_mut().zip(floor..top) {
                slot.fd = fd;
            }
            // EINVAL (more entries than RLIMIT_NOFILE) or EINTR: probe below.
            if unsafe { libc::poll(slots.as_mut_ptr(), slots.len() as libc::nfds_t, 0) } >= 0 {
                // POLLNVAL marks every free number, and also an open O_PATH
                // descriptor, which dup2 must not overwrite: confirm each.
                return slots
                    .iter()
                    .rev()
                    .filter(|slot| slot.revents & libc::POLLNVAL != 0)
                    .map(|slot| slot.fd)
                    .find(|&fd| fd_is_free(fd));
            }
        }
    }
    (floor..top).rev().find(|&fd| fd_is_free(fd))
}

/// rubash#3640: GNU general.c:702 `move_to_high_fd` (check_new=1,
/// maxfd=-1). The session cwd anchor (`ShellState::cwd_anchor`) holds
/// a directory descriptor open for the session's whole residence in
/// its cwd so a later deletion still leaves spawns and in-process
/// opens a live inode to land on (rubash#3198/#3268). Opened plainly,
/// that descriptor took the lowest free OS fd — 3 in every ordinary
/// session — shifting the whole user fd space up one kernel
/// descriptor: `exec 3>file` put the file on OS fd 4 while fd 3 still
/// read as the cwd in /proc/$$/fd (the #3432 namespace shift this
/// removes at the root). GNU keeps its own persistent internals out
/// of the low range with move_to_high_fd; the anchor now takes the
/// same treatment.
///
/// Scans DOWN from ceiling-1 to 4 for the first free descriptor
/// (general.c:715-719 `for (nfds--; ...; nfds--)`), dup2's `fd` onto
/// it, closes the original, and returns the new number. dup2 clears
/// FD_CLOEXEC on the target, so the close-on-exec bit the caller's
/// open set is re-armed — internal fds must not leak raw into
/// exec'd children (the anchor is only ever spent pre-exec:
/// stamp_spawn_cwd/spawn_cwd_stamp fchdir in pre_exec,
/// fd::spawn_whitelisted's cwd_anchor_fd likewise). When no slot in
/// (3, ceiling) is free, or the dup fails, `fd` is returned
/// unchanged — GNU's own fallback (general.c:730-733).
pub fn move_to_high_fd(fd: HANDLE) -> HANDLE {
    if fd < 0 {
        return fd;
    }
    // rubash#4274: the probe-then-dup2 scan below is not atomic.
    // Concurrent movers (cwd-anchor installs on the execute path,
    // capture pipes, the signal relay pipe) all scan down from the
    // same ceiling and probe the same first free slot; the second
    // dup2 then closes the first mover's descriptor at that slot,
    // leaving two owners for one fd -- the later close hits EBADF
    // and std's IO Safety check aborts the process. GNU is
    // single-threaded and needs no lock here; serialize the whole
    // scan+dup2+close. The landing band, the cloexec re-arm, and
    // the failure fallbacks are unchanged.
    let _move_guard = HIGH_FD_MOVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(target) = highest_free_fd(4, high_fd_ceiling()) else {
        return fd;
    };
    // `fd` is open, so it is never `target`.
    if unsafe { libc::dup2(fd, target) } < 0 {
        return fd;
    }
    let flags = unsafe { libc::fcntl(target, libc::F_GETFD) };
    unsafe {
        libc::fcntl(target, libc::F_SETFD, flags | libc::FD_CLOEXEC);
        libc::close(fd);
    }
    target
}

/// `move_to_high_fd` for an owned `File`: the returned File owns the
/// relocated descriptor (or the original one when no high slot was
/// free). Used by the cwd-anchor opens so `CwdAnchor::dir` keeps a
/// plain `Arc<File>` while its kernel fd sits above the user range.
pub fn move_file_to_high_fd(file: std::fs::File) -> std::fs::File {
    use std::os::fd::IntoRawFd;
    let fd = file.into_raw_fd();
    // SAFETY: move_to_high_fd either returns `fd` itself (still owned
    // by nobody — into_raw_fd released it) or a fresh dup2 target it
    // now owns; from_raw_fd re-adopts exactly one live descriptor.
    unsafe { std::fs::File::from_raw_fd(move_to_high_fd(fd)) }
}

fn set_inheritable(fd: HANDLE, on: bool) -> std::io::Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let flags = if on {
        flags & !libc::FD_CLOEXEC
    } else {
        flags | libc::FD_CLOEXEC
    };
    if unsafe { libc::fcntl(fd, libc::F_SETFD, flags) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// rubash#3300: decode a 32-hex-char respawn proof nonce into its 16
/// raw bytes. Shared by the spawner (`mint_respawn_proof`, below) and
/// the child's entry check (`respawn_proof_validated`, init.rs) so the
/// two sides can never disagree on the encoding.
pub(crate) fn respawn_proof_nonce_bytes(hex: &str) -> Option<[u8; 16]> {
    // Byte arithmetic only — no byte->char widening (the utf8
    // boundary hygiene script forbids widening a byte that could be
    // a UTF-8 continuation byte; a nonce is hex ASCII, but the
    // decode must not assume that before validating).
    fn hex_val(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }
    let bytes = hex.as_bytes();
    if bytes.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for i in 0..16 {
        let hi = hex_val(bytes[2 * i])?;
        let lo = hex_val(bytes[2 * i + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

/// rubash#3300: mint a per-spawn provenance proof for a fork-shaped
/// respawn child — a fresh anonymous pipe holding a fresh 16-byte
/// nonce, with the write end already closed (so the child reads nonce
/// + EOF whenever it runs), and the read end placed at the lowest free
///   descriptor >= 100 with CLOEXEC cleared so it survives exec.
///
/// The nonce is NOT a secret (it rides the environment in the clear
/// next to the fd number); its job is binding — it ties this pipe to
/// this spawn, so a coincidental pipe at the same number cannot
/// validate (2^-128). The unforgeability comes from pipe possession,
/// not nonce secrecy: env text can be copied, an inherited fd cannot.
///
/// Mint failure is fail-open: any failure returns None and the caller
/// spawns without proof keys, i.e. today's behavior — a spawn must
/// never fail because the proof could not be minted. The caller closes
/// the returned fd after the spawn lands (like every other
/// parent-side dup); the child closes its own copy on successful
/// validation.
pub(crate) fn mint_respawn_proof(nonce_hex: &str) -> Option<(RawFd, String)> {
    let nonce = respawn_proof_nonce_bytes(nonce_hex)?;
    let mut pipe_fds = [0 as RawFd; 2];
    if unsafe { libc::pipe(pipe_fds.as_mut_ptr()) } != 0 {
        return None;
    }
    let (read_end, write_end) = (pipe_fds[0], pipe_fds[1]);
    // Write the nonce, EINTR-tolerant; the 16 bytes always fit the
    // pipe buffer, so this completes before the write end closes.
    let mut written = 0;
    while written < nonce.len() {
        let n = unsafe {
            libc::write(
                write_end,
                nonce[written..].as_ptr() as *const libc::c_void,
                nonce.len() - written,
            )
        };
        if n < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            unsafe {
                libc::close(read_end);
                libc::close(write_end);
            }
            return None;
        }
        if n == 0 {
            unsafe {
                libc::close(read_end);
                libc::close(write_end);
            }
            return None;
        }
        written += n as usize;
    }
    // Close the write end BEFORE spawn: the pipe now holds nonce +
    // EOF, so the proof is valid from spawn until consumed regardless
    // of when the spawner dies — the time-independence the orphan
    // race needs.
    unsafe {
        libc::close(write_end);
    }
    // Lowest free descriptor >= 100 (above stdio and the coproc
    // save-slot scan 10..64; F_DUPFD_CLOEXEC skips open fds, so the
    // number can never collide with a carrier). CLOEXEC first so a
    // racing spawn cannot observe it half-staged; cleared below so it
    // survives exec.
    let chosen = unsafe { libc::fcntl(read_end, libc::F_DUPFD_CLOEXEC, 100) };
    if chosen < 0 {
        unsafe {
            libc::close(read_end);
        }
        return None;
    }
    unsafe {
        libc::close(read_end);
    }
    if set_inheritable(chosen, true).is_err() {
        unsafe {
            libc::close(chosen);
        }
        return None;
    }
    Some((chosen, nonce_hex.to_string()))
}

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

/// Child-spawn spec. The Unix translation uses std::process::Command with
/// pre-exec number mapping: `extra_handles` are dup2'd into their target
/// fd numbers by the child between fork and exec (via a tiny argv0
/// trampoline-free approach: std Command pre_exec).
pub struct WhitelistedSpawn {
    pub program: std::path::PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub std_handles: [HANDLE; 3],
    pub extra_handles: Vec<HANDLE>,
    /// G-02: the child's working directory (the spawning session's cwd).
    /// None keeps the process cwd (host-level spawns with no session).
    pub cwd: Option<std::path::PathBuf>,
    /// rubash#3268 (e): raw fd of the spawning session's cwd anchor,
    /// spent only when `cwd` no longer resolves (the directory was
    /// deleted): the child is fchdir'd into the anchor inode between
    /// fork and exec — the same landing stamp_spawn_cwd gives
    /// Command-based spawns. The fd is borrowed: it must stay open in
    /// this process for the duration of the spawn call. None (or a
    /// resolvable `cwd`) leaves the spawn exactly as before.
    pub cwd_anchor_fd: Option<HANDLE>,
    /// rubash#2241: job-control grouping for async respawns — the child
    /// takes its own process group between fork and exec (GNU jobs.c:2390
    /// make_child) and the parent repeats the call after spawn
    /// (jobs.c:2455). Set from the spawning shell's monitor option.
    pub new_process_group: bool,
}

#[derive(Debug)]
pub struct SpawnedChild {
    inner: SpawnedChildInner,
}

#[derive(Debug)]
enum SpawnedChildInner {
    Std(std::process::Child),
    /// A child created by a raw `fork()` (rubash#2925: the direct async
    /// spawn cannot use `Command::spawn`, whose error-pipe sync blocks
    /// the parent until the child execs and loses the kill-before-ignore
    /// race). Stable Rust cannot wrap a bare pid in a `Child`, so this
    /// variant owns the pid plus the cached reap status — the same cache
    /// `Child` keeps, so a second `try_wait`/`wait` returns the recorded
    /// status instead of ECHILD (the multi-member wait's ECHILD arm
    /// consults the handle's word exactly this way).
    RawFork {
        pid: u32,
        status: Option<std::process::ExitStatus>,
    },
}

impl SpawnedChild {
    pub fn id(&self) -> u32 {
        match &self.inner {
            SpawnedChildInner::Std(child) => child.id(),
            SpawnedChildInner::RawFork { pid, .. } => *pid,
        }
    }

    /// Construct from a bare pid (raw-fork spawn, rubash#2925).
    pub fn from_pid(pid: u32) -> Self {
        Self {
            inner: SpawnedChildInner::RawFork { pid, status: None },
        }
    }

    pub fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        match &mut self.inner {
            SpawnedChildInner::Std(child) => child.try_wait(),
            SpawnedChildInner::RawFork { pid, status } => {
                if let Some(done) = status {
                    return Ok(Some(*done));
                }
                let mut raw: libc::c_int = 0;
                let reaped = unsafe { libc::waitpid(*pid as libc::pid_t, &mut raw, libc::WNOHANG) };
                if reaped == *pid as libc::pid_t {
                    let done = std::process::ExitStatus::from_raw(raw);
                    *status = Some(done);
                    Ok(Some(done))
                } else if reaped == 0 {
                    Ok(None)
                } else {
                    Err(std::io::Error::last_os_error())
                }
            }
        }
    }

    #[allow(dead_code)]
    pub fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        match &mut self.inner {
            SpawnedChildInner::Std(child) => child.wait(),
            SpawnedChildInner::RawFork { pid, status } => {
                if let Some(done) = status {
                    return Ok(*done);
                }
                loop {
                    let mut raw: libc::c_int = 0;
                    let reaped = unsafe { libc::waitpid(*pid as libc::pid_t, &mut raw, 0) };
                    if reaped == *pid as libc::pid_t {
                        let done = std::process::ExitStatus::from_raw(raw);
                        *status = Some(done);
                        return Ok(done);
                    }
                    if reaped < 0 {
                        let error = std::io::Error::last_os_error();
                        if error.raw_os_error() == Some(libc::EINTR) {
                            continue;
                        }
                        return Err(error);
                    }
                }
            }
        }
    }

    #[allow(dead_code)]
    pub fn kill(&mut self) -> std::io::Result<()> {
        match &mut self.inner {
            SpawnedChildInner::Std(child) => child.kill(),
            SpawnedChildInner::RawFork { pid, .. } => {
                if unsafe { libc::kill(*pid as libc::pid_t, libc::SIGKILL) } == 0 {
                    Ok(())
                } else {
                    Err(std::io::Error::last_os_error())
                }
            }
        }
    }
}

impl From<std::process::Child> for SpawnedChild {
    fn from(child: std::process::Child) -> Self {
        Self {
            inner: SpawnedChildInner::Std(child),
        }
    }
}

/// Numeric gaps in the old inclusive 3..=max_fd sweep, computed before
/// fork. Descriptor identity matters: neither renumber the extras nor
/// close the cwd anchor. u32 also represents i32::MAX + 1 at the end.
fn child_close_spans(max_fd: RawFd, extras: &[RawFd], anchor: Option<RawFd>) -> Vec<(u32, u32)> {
    let mut keep = extras.to_vec();
    keep.extend(anchor);
    keep.sort_unstable();
    let mut first = 3u32;
    let mut spans = Vec::new();
    for fd in keep.into_iter().filter(|&fd| (3..=max_fd).contains(&fd)) {
        let fd = fd as u32;
        if first < fd {
            spans.push((first, fd - 1));
        }
        first = fd + 1;
    }
    if max_fd >= 3 && first <= max_fd as u32 {
        spans.push((first, max_fd as u32));
    }
    spans
}

/// Child half of the spawn: each span contains only unlisted descriptors.
/// GNU execute_cmd.c:4566 closes its private fd bitmap before piping the
/// forked command. Keep exactly the old Rubash descriptor set, including
/// the same upper bound, with no allocation or locking after fork.
unsafe fn close_child_span(first: u32, last: u32) {
    // A raw syscall does not require a recent glibc. Older kernels or
    // filters that reject it fall back to the same per-fd close loop.
    #[cfg(all(target_os = "linux", any(target_env = "gnu", target_env = "musl")))]
    if unsafe { libc::syscall(libc::SYS_close_range, first, last, 0u32) } == 0 {
        return;
    }
    for fd in first..=last {
        unsafe { libc::close(fd as RawFd) };
    }
}

/// Spawn with exactly the whitelisted fd numbers visible to the child.
/// Unix translation of the HANDLE_LIST whitelist: between fork and exec,
/// dup2 each spec fd onto its own number, then close everything else.
pub fn spawn_whitelisted(spec: &WhitelistedSpawn) -> std::io::Result<SpawnedChild> {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args);
    if let Some(cwd) = &spec.cwd {
        // rubash#3198: a session cwd whose directory has been unlinked
        // must not refuse the respawn — `current_dir` re-resolves the
        // path in the child and fails ENOENT for a deleted directory.
        //
        // rubash#3268 (e): "unstamped" used to be the whole story —
        // the child silently inherited THIS process's cwd, a live but
        // foreign directory, and was born there believing it was the
        // session's directory. When the caller supplies the session's
        // anchor fd, land the child in the anchor inode instead
        // (fchdir between fork and exec — the stamp_spawn_cwd
        // mechanism the executor's own spawn faces use for foreign
        // children): the respawned child is then born inside the
        // deleted directory itself, its birth getcwd fails, and its
        // own birth machinery (birth anchor on "." plus the
        // transported-PWD adoption in Executor::new) reconstructs the
        // session there. GNU's forked child never leaves the inode:
        // cd moves the shell process itself (builtins/cd.def:531-605
        // change_to_directory, chdir at :600), the `&` connection
        // executes the first command asynchronously (execute_cmd.c:2811
        // execute_connection, `&` arm at :2822-2844), and the disk
        // command child is make_child's fork (execute_cmd.c:5771
        // execute_disk_command, fork at :5833-5835) with no path-string
        // chdir in the child.
        //
        // rubash#3420: the anchor fd takes precedence over a live path
        // spelling. `Path::is_dir` follows the spelling, so after the
        // original directory is deleted and a ghost is recreated at the
        // same path it answers true for the NEW inode; seating with
        // `current_dir` there would move the child out of the session's
        // old inode. `Command::current_dir` also runs before pre_exec,
        // so it must not be installed in the anchored arm at all. The
        // path spelling remains the fallback when no anchor exists and
        // the spelling still resolves, or when the anchor's fchdir
        // itself fails — the same precedence raw_fork_async_child
        // implements.
        if let Some(anchor_fd) = spec.cwd_anchor_fd {
            use std::os::unix::ffi::OsStrExt as _;
            let cwd_c = std::ffi::CString::new(cwd.as_os_str().as_bytes()).map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "working directory contains an interior NUL",
                )
            })?;
            // SAFETY: pre_exec runs in the forked child before exec;
            // fchdir/chdir are async-signal-safe, the fd is the caller's
            // live anchor handle (open in this process, inherited across
            // the fork), and cwd_c was allocated parent-side before fork.
            unsafe {
                use std::os::unix::process::CommandExt as _;
                cmd.pre_exec(move || {
                    if libc::fchdir(anchor_fd) == 0 || libc::chdir(cwd_c.as_ptr()) == 0 {
                        Ok(())
                    } else {
                        Err(std::io::Error::last_os_error())
                    }
                });
            }
        } else if cwd.is_dir() {
            cmd.current_dir(cwd);
        }
    }
    // The spec's env IS the child environment (the caller composes it from
    // the ingested process environment plus the shell's exported state,
    // then strips what a
    // subshell must not inherit — e.g. the __RUBASH_TRAP* keys, POSIX
    // 2.11: caught traps reset in a subshell). Merging with this process's
    // environment instead would resurrect every stripped key as a stale
    // OS-env copy (trap.tests: background `rubash -c` children ran the
    // parent's inherited EXIT trap at exit — three spurious "exiting").
    cmd.env_clear();
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }
    cmd.stdin(unsafe { Stdio::from_raw_fd(dup_for_child(spec.std_handles[0])?) });
    cmd.stdout(unsafe { Stdio::from_raw_fd(dup_for_child(spec.std_handles[1])?) });
    cmd.stderr(unsafe { Stdio::from_raw_fd(dup_for_child(spec.std_handles[2])?) });
    // extra_handles: the Windows side maps "handle value == child fd number",
    // and the __RUBASH_FD_HANDLE_{fd} env keys the child replays its fd table
    // from carry those numbers, so each extra must arrive AT ITS OWN NUMBER:
    // dup2(fd, fd) between fork and exec pins the number and clears CLOEXEC
    // (the inheritable-duplicate effect).
    let extras = spec.extra_handles.clone();
    let new_process_group = spec.new_process_group;
    // rubash#3917 (round 5, follow-up): the whitelist contract above
    // ("dup2 each spec fd onto its own number, then close everything
    // else") was only half implemented — the close half was missing, so
    // a runtime descriptor leaked into every respawned child and was
    // adopted there as a user fd, resurrecting a number the user had
    // explicitly closed (`exec N<&-`, issue1184 f4cond S1/S2). The leak
    // is the signal self-pipe socketpair: installed lazily on the first
    // Handler wish (kill.rs install), its ends land on the lowest free
    // fds — fd 3 once the close above freed it — and, being non-CLOEXEC,
    // survive execve into the child because this spawn never closed
    // them. Highest fd the close loop must cover: every fd the parent
    // holds, floored at 1024 (the spawn_async_direct floor).
    let mut max_fd: libc::c_int = 1024;
    for &extra in &extras {
        max_fd = max_fd.max(extra);
    }
    // The cwd anchor is spent by the fchdir pre_exec above (registered
    // first, so it runs first); keep it out of the close loop as
    // belt-and-braces against hook ordering. It is a high directory fd
    // (#3640 move_to_high_fd), not a user-visible low number.
    let anchor_fd = spec.cwd_anchor_fd;
    if let Some(anchor) = anchor_fd {
        max_fd = max_fd.max(anchor);
    }
    // rubash#3219: if the composed spawn env carries emulated-limit
    // cells (a fork region's recorded ulimit pairs ride the spawn env
    // for child shells), the child is born with those pairs applied —
    // the virtualized set never moved the spawning process's hard side.
    let limit_pairs = crate::builtins::ulimit::emulated_limit_pairs_from_env(&spec.env);
    let close_spans = child_close_spans(max_fd, &extras, anchor_fd);
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(move || {
            for &fd in &extras {
                // The child keeps these at their own numbers; dup2 onto self
                // clears CLOEXEC, which is the inheritable-duplicate effect.
                if libc::dup2(fd, fd) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            // Close everything else above fd 2: stdio (0,1,2) was already
            // arranged by std before pre_exec, the extras above were just
            // pinned to their numbers, and the cwd anchor is excluded (see
            // above). Every other inherited descriptor — the signal
            // self-pipe included — dies here, so the child's startup
            // adoption can only see what the parent's table stamped.
            for &(first, last) in &close_spans {
                close_child_span(first, last);
            }
            // GNU's forked children restore the entry signal dispositions
            // between fork and exec (trap.c:1489 restore_original_signals,
            // rubash#229): a policy/trap ignore in the shell must not make
            // exec'd children unkillable by SIGQUIT et al. rubash#737/#866:
            // the PDEATHSIG arm is decided INSIDE this hook from the
            // spawning process's in-process wrapper role (never the ambient
            // env — rubash#866 — and the race is adjudicated against the
            // expected parent pid, never the constant 1 — rubash#867).
            crate::signals::child_pre_exec_reset()?;
            // rubash#2241: job-control grouping, decided by the parent
            // and carried into the closure as a plain bool (never
            // re-read from ambient state in the child).
            if new_process_group {
                crate::signals::child_pre_exec_setpgid()?;
            }
            // rubash#3219: apply the region's recorded ulimit pairs
            // carried in the spawn env (computed above, parent-side).
            crate::builtins::ulimit::apply_emulated_limits_in_child(&limit_pairs);
            Ok(())
        });
    }
    let child = cmd.spawn()?;
    // rubash#2241: parent half of the grouping (GNU jobs.c:2455).
    if new_process_group {
        crate::signals::group_spawned_child(child.id());
    }
    // Parent side: the extras were dup2'd onto their own numbers in the
    // child by pre_exec; the parent's originals stay open (callers own them,
    // as on Windows).
    Ok(SpawnedChild {
        inner: SpawnedChildInner::Std(child),
    })
}

fn dup_for_child(fd: HANDLE) -> std::io::Result<HANDLE> {
    // Dup off the caller's fd for Stdio::from_raw_fd. On Unix, Command
    // dup2()s the descriptor onto 0/1/2 in the child (clearing FD_CLOEXEC
    // on 0/1/2), so keeping FD_CLOEXEC set on the staging descriptor
    // prevents an extra fd >= 10 from leaking into sibling threads' spawns.
    duplicate_handle_for_stdio(fd)
}

/// Unix counterpart of the Windows sliced child wait (windows_impl.rs
/// wait_child_slice): kernel signal delivery interrupts waitpid and the
/// signal_hook backend (builtins/kill.rs kernel_signals) records arrivals
/// in memory, which the unthrottled take_all_signals drains at the command
/// boundary — the plain blocking wait already carries GNU's
/// interruptible-wait semantics (jobs.c:3064 wait_for), so no slicing is
/// needed and the timeout is unused.
#[allow(dead_code)]
pub fn wait_child_slice(
    child: &mut std::process::Child,
    _timeout: std::time::Duration,
) -> std::io::Result<Option<std::process::ExitStatus>> {
    child.wait().map(Some)
}

/// One multi-member wait-poll slice sleep that returns as soon as
/// a handled signal is delivered instead of sleeping out the full
/// quantum (rubash#4332). `std::thread::sleep` guarantees AT LEAST
/// the requested duration — its nanosleep loop resumes the
/// remainder after EINTR — so a delivery landing ~1 ms into a
/// slice still cost the whole quantum before the poll re-ran. The
/// shell's handlers are installed without SA_RESTART
/// (signals/dispositions.rs clears it — GNU sig.c:835 shape), so a
/// single raw nanosleep returns EINTR on the first delivery and
/// the caller re-polls at once; with no delivery it sleeps the
/// full slice, so the poll cadence for a live job is unchanged.
/// Single-child foreground waits do not slice around a sleep:
/// they block in `waitpid_blocking` below, whose wake is the
/// child's state change itself (a sleep is never woken by the
/// child's exit — SIGCHLD is deliberately unregistered, see
/// signals/dispositions.rs). The Linux form's internal poll
/// slice bounds only the observation latency for a delivery
/// that lands on a different thread; it never delays a reap.
pub fn sleep_wait_slice(slice: std::time::Duration) {
    let ts = libc::timespec {
        tv_sec: slice.as_secs() as _,
        tv_nsec: slice.subsec_nanos() as _,
    };
    unsafe {
        libc::nanosleep(&ts, std::ptr::null_mut());
    }
}

/// Blocking waitpid for ONE child that surfaces EINTR instead of
/// hiding it (rubash#4332). std's `Child::wait` retries EINTR
/// internally, which is what forced the foreground waits into
/// 10 ms try_wait slices in the first place (rubash#3284: a
/// recorded terminating delivery was never observed until the
/// child ended) — and the slices charged up to a full quantum of
/// dead time after every child exit, because no SIGCHLD handler
/// exists to cut a sleep short (SIGCHLD is deliberately
/// unregistered, see signals/dispositions.rs). A raw blocking
/// waitpid is GNU's waitchld shape (jobs.c:3064): the kernel
/// wakes it the instant the child exits, and a managed signal's
/// delivery — handlers are installed without SA_RESTART
/// (signals/dispositions.rs) — interrupts it with EINTR, so the
/// caller observes the mailbox and re-blocks, at delivery time
/// rather than slice time. The status is reaped through the raw
/// call, so the caller must not expect the `Child` handle to
/// reap it again (the existing raw-waitpid wait,
/// wait_fg_child_job_control, follows the same contract). EINTR
/// is returned as an `Interrupted` error; any other error
/// (ECHILD included) propagates exactly as try_wait's does.
///
/// rubash#4332 round 2 (Linux): the EINTR wake above has a hole
/// the raw-waitpid form cannot see. EINTR is per-thread: a
/// process-directed delivery interrupts only the thread the
/// kernel picks for it, and the executor does not run on the
/// process's initial thread — it runs on a spawned thread
/// ("rubash-main") while the initial thread parks. Linux
/// delivers process-directed signals to the parked initial
/// thread (strace-verified: the SIGTERM lands on the initial
/// tid, the executor tid's wait4 runs on to the child's natural
/// exit), so a recorded terminating delivery sat in the mailbox
/// until the child ended — the #3284 disease through the other
/// door (issue2352's EXIT trap then saw the completed child's
/// status instead of the last completed command's, and
/// issue2730's prompt-death shape waited out the sleep). GNU is
/// single-threaded, so its waitchld never faces this. The Linux
/// form below therefore waits on the child's pidfd with poll:
/// the kernel makes the pidfd readable the instant the child
/// exits (the reap is immediate — no quantum returns), poll is
/// never restarted after a handler runs, so a delivery that
/// lands on THIS thread still interrupts at once, and a bounded
/// slice caps the observation latency for a delivery that
/// landed on the parked thread at the pre-#4332 observe cadence
/// (the slice bounds signal latency only, never exit latency).
/// A pidfd failure (pre-5.3 kernel) falls back to the raw
/// blocking waitpid; an already-reaped pid fails pidfd_open and
/// the raw call surfaces ECHILD, preserving the error contract.
#[cfg(not(target_os = "linux"))]
pub fn waitpid_blocking(pid: u32) -> std::io::Result<std::process::ExitStatus> {
    use std::os::unix::process::ExitStatusExt;
    let mut raw: libc::c_int = 0;
    let waited = unsafe { libc::waitpid(pid as libc::pid_t, &mut raw, 0) };
    if waited == pid as libc::pid_t {
        return Ok(std::process::ExitStatus::from_raw(raw));
    }
    Err(std::io::Error::last_os_error())
}

/// Linux form of `waitpid_blocking` (see its doc comment):
/// pidfd + poll, reaping through a raw WNOHANG waitpid.
#[cfg(target_os = "linux")]
pub fn waitpid_blocking(pid: u32) -> std::io::Result<std::process::ExitStatus> {
    use std::os::unix::process::ExitStatusExt;
    // The observation slice: the pre-#4332 sliced waits observed
    // the mailbox every 10 ms, and every promptness pin in the
    // wait/signal families was calibrated against that cadence.
    const SLICE_MS: libc::c_int = 10;
    let pidfd =
        unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0 as libc::c_uint) };
    if pidfd < 0 {
        // No pidfd (ancient kernel, or the pid is already gone):
        // the raw blocking waitpid keeps round 1's behavior for a
        // live child and surfaces ECHILD for a reaped one.
        let mut raw: libc::c_int = 0;
        let waited = unsafe { libc::waitpid(pid as libc::pid_t, &mut raw, 0) };
        if waited == pid as libc::pid_t {
            return Ok(std::process::ExitStatus::from_raw(raw));
        }
        return Err(std::io::Error::last_os_error());
    }
    let pidfd = pidfd as libc::c_int;
    let result = loop {
        let mut pfd = libc::pollfd {
            fd: pidfd,
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, SLICE_MS) };
        if rc < 0 {
            // poll is never restarted after a handler runs, so a
            // delivery on this thread surfaces here as EINTR —
            // last_os_error already carries the Interrupted kind
            // the callers match on.
            break Err(std::io::Error::last_os_error());
        }
        // Readable, timed out, or spurious: the reap check is the
        // verdict either way. A timeout with the child still
        // running returns Interrupted so the caller observes the
        // mailbox (a delivery may have landed on the parked
        // initial thread) and re-blocks.
        let mut raw: libc::c_int = 0;
        let waited = unsafe { libc::waitpid(pid as libc::pid_t, &mut raw, libc::WNOHANG) };
        if waited == pid as libc::pid_t {
            break Ok(std::process::ExitStatus::from_raw(raw));
        }
        if waited < 0 {
            break Err(std::io::Error::last_os_error());
        }
        if rc == 0 {
            break Err(std::io::Error::from(std::io::ErrorKind::Interrupted));
        }
        // POLLIN without a reapable state change (cannot happen
        // for a plain child, but never spin): keep waiting.
    };
    unsafe {
        libc::close(pidfd);
    }
    result
}

/// Wait until one of `pids` exits, for at most one observation slice,
/// without reaping. Unlike waitpid_blocking, the wait builtin must check
/// its signal queue before consuming a status. Returns whether an exit
/// ended the slice, or `None` to use the usual sleep if there is nothing
/// to poll or a pidfd is unavailable (including when the fd limit is
/// reached).
#[cfg(target_os = "linux")]
pub(crate) fn poll_child_exit(pids: &[u32], timeout_ms: u16) -> Option<bool> {
    let mut polled = Vec::with_capacity(pids.len());
    for &pid in pids {
        // SAFETY: pidfd_open takes a pid and flags, with no pointer arguments.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0u32) };
        if fd < 0 {
            break;
        }
        polled.push(libc::pollfd {
            fd: fd as RawFd,
            events: libc::POLLIN,
            revents: 0,
        });
    }
    let mut exited = None;
    if !polled.is_empty() && polled.len() == pids.len() {
        // SAFETY: initialized pollfds, owned here for this call only.
        let rc = unsafe {
            libc::poll(
                polled.as_mut_ptr(),
                polled.len() as libc::nfds_t,
                timeout_ms.into(),
            )
        };
        if rc >= 0 || std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
            exited = Some(rc > 0);
        }
    }
    for pfd in polled {
        close_handle(pfd.fd);
    }
    exited
}

/// Take ownership of a pipe end as a raw fd (coproc endpoints).
pub fn into_handle(pipe: impl std::os::unix::io::IntoRawFd) -> HANDLE {
    pipe.into_raw_fd()
}

/// rubash#4470: Unix has the kernel's controlling-terminal association —
/// the native open("/dev/tty") fails ENXIO on its own when the session
/// has none, so the Windows-side deny gate is always off here and the
/// spelling stays a plain device open.
pub fn controlling_terminal_missing() -> bool {
    false
}

#[cfg(test)]
mod tests {
    #[test]
    fn dup_slots_walks_down_past_taken_descriptors() {
        use super::{close_handle, DupSlots};
        // The order holds only while nothing else opens descriptors or lowers
        // the limit, so the check runs in a process with no other tests.
        const ALONE: &str = "RUBASH_TEST_DUP_SLOTS_ALONE";
        if std::env::var_os(ALONE).is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "--test-threads=1"])
                .arg("fd::unix::tests::dup_slots_walks_down_past_taken_descriptors")
                .env(ALONE, "1")
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && text.contains("1 passed"), "{text}");
            return;
        }
        let null = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY) };
        assert!(null >= 0);
        let mut slots = DupSlots::new();
        let descending = slots.unprobed > DupSlots::FLOOR;
        let dups: Vec<_> = (0..40).map(|_| slots.duplicate(null).unwrap()).collect();
        for pair in dups.windows(2) {
            if descending {
                assert!(pair[1] < pair[0], "each below the last: {dups:?}");
            } else {
                assert!(pair[1] > pair[0], "each above the last: {dups:?}");
            }
        }
        assert!(dups[39] >= DupSlots::FLOOR);
        for fd in &dups {
            let flags = unsafe { libc::fcntl(*fd, libc::F_GETFD) };
            assert_eq!(flags & libc::FD_CLOEXEC, libc::FD_CLOEXEC);
        }
        // None left below the ceiling: any number from the floor up.
        let mut full = DupSlots {
            unprobed: DupSlots::FLOOR,
            last_resort: 4,
        };
        let low = full.duplicate(null).unwrap();
        assert!(low >= DupSlots::FLOOR);
        assert!(slots.duplicate(-1).is_err());
        dups.into_iter().chain([low, null]).for_each(close_handle);
    }

    use super::*;

    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn highest_free_fd_passes_over_open_o_path_descriptors() {
        // poll(2) reports POLLNVAL for an O_PATH descriptor although it is open.
        let held = unsafe { libc::open(c"/".as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
        assert!(held >= 0);
        // From 100 up, so that free numbers remain below the run. Other tests
        // lower the process's descriptor limit, so claim nothing without it.
        let run: Vec<_> = (0..24)
            .map(|_| unsafe { libc::fcntl(held, libc::F_DUPFD_CLOEXEC, 100) })
            .filter(|fd| *fd >= 0)
            .collect();
        if let Some(&top) = run.iter().max() {
            if let Some(found) = highest_free_fd(DupSlots::FLOOR, (top + 1).min(HIGH_FD_MAX)) {
                assert!(!run.contains(&found), "{found} is taken: {run:?}");
            }
        }
        run.into_iter().chain([held]).for_each(close_handle);
    }

    #[test]
    fn duplicate_shares_offset_like_windows() {
        use std::io::Write as _;
        let mut f = std::fs::File::create(std::env::temp_dir().join("rubash-fd-dup")).unwrap();
        f.write_all(b"hello world").unwrap();
        f.sync_all().unwrap();
        drop(f);
        let fd = open_file_read(std::path::Path::new("/dev/null")).unwrap();
        let d = duplicate_handle(fd).unwrap();
        close_handle(fd);
        close_handle(d);
        let _ = std::fs::remove_file(std::env::temp_dir().join("rubash-fd-dup"));
    }

    #[test]
    fn handle_pipe_disk_agrees_with_the_single_probes() {
        use std::os::fd::IntoRawFd;
        let (r, w) = std::io::pipe().unwrap();
        let r = r.into_raw_fd();
        assert_eq!(handle_pipe_disk(r), (true, false));
        assert_eq!(handle_pipe_disk(r), (is_pipe_handle(r), is_disk_file(r)));
        close_handle(r);
        drop(w);
        let path = std::env::temp_dir().join("rubash-fd-kind");
        std::fs::write(&path, b"x").unwrap();
        let file = open_file_read(&path).unwrap();
        assert_eq!(handle_pipe_disk(file), (false, true));
        assert_eq!(
            handle_pipe_disk(file),
            (is_pipe_handle(file), is_disk_file(file))
        );
        close_handle(file);
        let _ = std::fs::remove_file(&path);
        assert_eq!(handle_pipe_disk(-1), (false, false));
    }

    #[test]
    fn read_some_on_closed_pipe_returns_eof_shape() {
        use std::os::fd::IntoRawFd;
        let (r, w) = std::io::pipe().unwrap();
        // into_raw_fd, not as_raw_fd: the test's trailing close_handle must
        // be the ONLY close — as_raw_fd leaves `r` owning the fd too, and
        // its Drop closes it a second time, tripping the io_safety abort.
        let rfd = r.into_raw_fd();
        drop(w);
        let buf = read_some(rfd, 64).unwrap();
        assert!(buf.is_empty());
        close_handle(rfd);
    }

    #[test]
    fn child_close_spans_preserve_sparse_and_adjacent_handles() {
        assert_eq!(child_close_spans(8, &[], None), vec![(3, 8)]);
        assert!(child_close_spans(2, &[4], None).is_empty());
        assert_eq!(
            child_close_spans(12, &[11, 3, 7, 7, 4, 15, -1], Some(8)),
            vec![(5, 6), (9, 10), (12, 12)]
        );
        assert_eq!(
            child_close_spans(i32::MAX, &[i32::MAX], None),
            vec![(3, i32::MAX as u32 - 1)]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn spawn_whitelisted_closes_holes_between_kept_descriptors() {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        let file = std::fs::File::open("/dev/null").unwrap();
        let dup = || {
            // Non-CLOEXEC on purpose: only the whitelist pass can close it.
            let fd = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_DUPFD, 32) };
            assert!(fd >= 32);
            unsafe { OwnedFd::from_raw_fd(fd) }
        };
        let handles = [dup(), dup(), dup(), dup(), dup()];
        let [a, b, c, d, e] = handles.each_ref().map(|h| h.as_raw_fd());
        let check = format!(
            "test ! -e /proc/self/fd/{a} && test -e /proc/self/fd/{b} && \
             test ! -e /proc/self/fd/{c} && test -e /proc/self/fd/{d} && \
             test ! -e /proc/self/fd/{e}"
        );
        let mut child = spawn_whitelisted(&WhitelistedSpawn {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), check],
            env: vec![],
            std_handles: [0, 1, 2],
            extra_handles: vec![d, b],
            cwd: None,
            cwd_anchor_fd: None,
            new_process_group: false,
        })
        .unwrap();
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn spawn_whitelisted_keeps_extra_handles_at_their_numbers() {
        use std::os::fd::AsRawFd;
        let dir = std::env::temp_dir();
        let path = dir.join("rubash-fd-extra-probe");
        std::fs::write(&path, b"rubash-extra-probe").unwrap();
        let file = std::fs::File::open(&path).unwrap();
        let extra = duplicate_handle_inheritable(file.as_raw_fd()).unwrap();
        // The child must find the SAME fd number open: the
        // __RUBASH_FD_HANDLE_{fd} env keys replayed in init.rs name these
        // numbers, so a spawn that renumbers them breaks fd>=3 inheritance.
        let mut child = spawn_whitelisted(&WhitelistedSpawn {
            // bash, not POSIX sh: the SHELL_FD_BASE floor puts the extra
            // at >= 10 and dash rejects a multi-digit dup target outright
            // ("sh: 1: Syntax error: Bad fd number" for <&10 under dash
            // 0.5.12 — verified: the literal AND the variable-expanded
            // form are both refused, left side included). The fd-number
            // contract under test cannot be expressed in the dash lexer
            // past fd 9, so the numeric-dup probe needs bash; the
            // /proc/self/fd alternative stays rejected because macOS has
            // no /proc.
            program: "bash".into(),
            args: vec![
                "-c".to_string(),
                format!("exec grep -q rubash-extra-probe <&{extra}"),
            ],
            env: Vec::new(),
            std_handles: [0, 1, 2],
            extra_handles: vec![extra],
            cwd: None,
            cwd_anchor_fd: None,
            new_process_group: false,
        })
        .unwrap();
        let status = child.wait().unwrap();
        close_handle(extra);
        drop(file);
        let _ = std::fs::remove_file(&path);
        assert!(status.success(), "child could not read extra fd {extra}");
    }
}
