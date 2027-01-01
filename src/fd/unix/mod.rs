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

mod redirect_io;
mod spawn;

pub use redirect_io::*;
pub use spawn::*;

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
