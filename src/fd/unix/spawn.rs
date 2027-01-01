use std::os::unix::process::ExitStatusExt;

use super::*;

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
            // Async-signal-safe: close(2) only, no allocation (the keep
            // check is a linear scan of the already-moved extras).
            for fd in 3..=max_fd {
                if extras.contains(&fd) {
                    continue;
                }
                if Some(fd) == anchor_fd {
                    continue;
                }
                // The whole pre_exec closure body is one unsafe block,
                // so close() needs no nested unsafe of its own.
                libc::close(fd);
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
