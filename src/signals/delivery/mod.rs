//! Signal delivery primitives, console-signal hooks, and process-spawn signal policy.

#[cfg(not(unix))]
use crate::signals::mailbox::queue_self_signal;
use crate::signals::mailbox::{signal_mailbox_dir, signal_marker_path, unregister_signal_mailbox};
use std::io;

pub fn process_exists(pid: u32) -> bool {
    pid == std::process::id() || signal_process(pid, 0).is_ok_or_permission_denied()
}

/// Plain kill(2) to one recorded pid: the delivery primitive for the
/// kill builtin's pid operands and for fg/bg's shared-group fallback.
/// It is NOT the resume model for a job-control job: GNU continue_job
/// (jobs.c:3926-3928) addresses the resume SIGCONT to the job's process
/// GROUP with killpg, because the group also holds processes the leader
/// forked after spawn — which no pid list the shell keeps can name — so
/// per-pid delivery over the job's recorded pids is not a killpg
/// equivalent there (rubash#2622). fg/bg use
/// [`send_signal_to_process_group`] whenever the job-control channel is
/// active; this per-pid path remains for the fallback model, where the
/// job's members all live in the shell's own process group and every
/// member is a recorded pid.
pub fn send_signal(pid: u32, signal: i32) -> Result<(), &'static str> {
    signal_process(pid, signal)
}

/// killpg(2) to a job's process group — GNU continue_job's resume
/// delivery (jobs.c:3926-3928 `killpg (jobs[job]->pgrp, SIGCONT)`;
/// start_job is jobs.c:3826). Group addressing reaches every member of
/// the group, including children the job's leader forked after spawn
/// that the shell never recorded as job pids (rubash#2622).
#[cfg(unix)]
pub fn send_signal_to_process_group(pgrp: i32, signal: i32) -> Result<(), &'static str> {
    let result = unsafe { libc::killpg(pgrp as libc::pid_t, signal) };
    if result == 0 {
        return Ok(());
    }
    match std::io::Error::last_os_error().raw_os_error() {
        Some(libc::ESRCH) => Err("No such process"),
        Some(libc::EPERM) => Err("Permission denied"),
        _ => Err("Failed to signal process"),
    }
}

/// Record a console `CTRL_C_EVENT` into this process's self-signal queue.
///
/// The niubash host owns `SetConsoleCtrlHandler` on Windows and must not
/// terminate the shell; it calls this so the engine's wait-slice and
/// command-boundary polls (`observe_signals_while_blocked` /
/// `run_pending_signal_traps`) observe Ctrl+C the same way they would a
/// mailbox SIGINT from another process. Without it, an in-process wait
/// such as `sleep_interruptibly` never sees the console event and the
/// command runs to completion (niubash D8).
///
/// Unix: no-op — the kernel `signal_hook` backend already receives SIGINT
/// for the process; a second injection would double-dispatch.
pub(crate) fn note_console_ctrl_c() {
    // PLAN row 11 (M-3): this hook is engine plumbing now. The
    // consumed faces are `script_driver::inject_console_ctrl_c`
    // (host handlers) and `Executor::inject_signal` /
    // `Executor::interrupt` (Tier A). Demoted to `pub(crate)`
    // in the Session-migration follow-up recorded in the API
    // ledger: niubash's migration consumes the faces above, so
    // nothing outside this crate names the hook any more.
    #[cfg(not(unix))]
    {
        // Linux mailbox wire format: SIGINT = 2.
        queue_self_signal(2);
    }
}

/// Deliver a console `CTRL_Z` (the host's ^Z keypress) — the stop
/// face beside [`note_console_ctrl_c`] (rubash#3467, companion to
/// niubash#877). Returns whether a stoppable foreground wait took it.
///
/// The niubash host owns the console input on Windows: ^Z is a
/// keypress, not a console control event, so no kernel delivery
/// exists for it — the host's watch thread calls the driver face
/// (`script_driver::inject_console_ctrl_z`). Unlike the ^C hook this
/// does NOT queue a signal for the shell. A console ^Z is the
/// terminal's SIGTSTP, which GNU addresses to the foreground job's
/// process group, never to an interactive shell (jobs.c:2390/2400
/// make_child hands the job its own group and the terminal;
/// jobs.c:4949-4957 the shell ignores SIGTSTP for itself; the shell
/// sees the stop only through waitchld's WUNTRACED report,
/// jobs.c:4077). The self-signal queue is the shell's OWN signal
/// queue, judged against its trap table — a ^Z routed there ended
/// builtin loops and `wait` at 148, killed foreground pipelines, and
/// let a TSTP trap keep a job from stopping. So the request goes to
/// the console stop channel (`signals::console_stop`): the stoppable
/// foreground wait in progress stops its job, and with none in
/// progress the request is dropped — the shell's SIG_IGN.
///
/// Unix: no-op (returns false) — the kernel delivers SIGTSTP to the
/// foreground process group itself and waitpid reports the stop; a
/// second injection would double-dispatch.
pub(crate) fn note_console_ctrl_z() -> bool {
    #[cfg(not(unix))]
    {
        crate::signals::console_stop::console_stop_channel().request_stop()
    }
    #[cfg(unix)]
    {
        false
    }
}

/// Deliver a console `CTRL_\` (the host's `0x1c` keypress) — the quit face
/// beside [`note_console_ctrl_c`] and [`note_console_ctrl_z`] (rubash#4607,
/// companion to niubash#1215 DT3). Returns whether a quit-eligible foreground
/// wait took it.
///
/// Interactive shells ignore `SIGQUIT` for themselves (GNU `sig.c:333`), so
/// routing `Ctrl-\` into the shell's self-signal queue cannot kill a
/// foreground job. Instead, the request goes to the console quit channel
/// (`signals::console_quit`): the eligible foreground wait in progress
/// terminates its job with `SIGQUIT` (`$? = 131`, `Quit` notice), while with
/// no foreground wait open (or when `trap '' QUIT` is active) the request is
/// dropped and `false` is returned.
///
/// Unix: no-op (returns `false`) — the kernel delivers `SIGQUIT` to the
/// foreground process group itself and `waitpid` reports the death.
pub(crate) fn note_console_ctrl_quit() -> bool {
    #[cfg(not(unix))]
    {
        crate::signals::console_quit::console_quit_channel().request_quit()
    }
    #[cfg(unix)]
    {
        false
    }
}

// rubash#375/perf3: the per-command signal-poll's Windows-port catch_flag.
// GNU run_pending_traps (trap.c:336) is `if (catch_flag == 0) return;` —
// one int test, because the KERNEL handler (sig.c trap_handler) sets
// catch_flag asynchronously the instant a signal arrives. Windows has no
// kernel signal delivery into the shell process, so the file mailbox is
// the transport and the empty check used to be a directory pattern query
// every 64th command (~100us per query under real-time scanning,
// 1.7us/command amortized — 15% of the 20000-iteration null-command
// loop's wall). A named auto-reset kernel Event is the faithful
// catch_flag port: cross-process senders SetEvent after their mailbox
// rename; the per-command check is WaitForSingleObject(, 0) on a handle
// opened once (~sub-us); the filesystem query runs only when the event
// fired OR on the retained every-64th safety tick (senders that cannot
// set the event — a different binary version, a restricted session —
// keep today's delivery cadence). Auto-reset coalescing is exactly the
// "at least one delivery is pending" contract: the drain reads ALL
// pending entries whenever it runs, and a delivery landing between the
// wait and the drain leaves the event set for the next command.
#[cfg(windows)]
pub(in crate::signals) mod signal_hint {
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

    const EVENT_NAME_PREFIX: &str = "Local
ubash-signal-hint-";

    fn event_name(pid: u32) -> Vec<u16> {
        let wide: Vec<u16> = format!("{EVENT_NAME_PREFIX}{pid}").encode_utf16().collect();
        let mut name = wide;
        name.push(0);
        name
    }

    /// A kernel HANDLE is an opaque integer the kernel interprets; waiting
    /// on it from any thread is safe (object-level synchronization), so the
    /// OnceLock cell can carry it across threads.
    struct HintHandle(HANDLE);
    unsafe impl Send for HintHandle {}
    unsafe impl Sync for HintHandle {}

    fn open_or_create(pid: u32) -> Option<HintHandle> {
        // CreateEventW on an existing name returns the existing event with
        // ERROR_ALREADY_EXISTS — both directions are fine (the handle is
        // ours to wait on; the kernel refcounts the object).
        let handle = unsafe {
            CreateEventW(
                core::ptr::null(),
                0, // auto-reset
                0, // initially nonsignaled
                event_name(pid).as_ptr(),
            )
        };
        (!handle.is_null()).then_some(HintHandle(handle))
    }

    fn hint_handle() -> Option<HANDLE> {
        static HANDLE_CELL: OnceLock<Option<HintHandle>> = OnceLock::new();
        // The handle lives for the whole process: the OS closes it at exit
        // (same lifecycle as the {pid}.alive marker) — one handle per
        // process is the documented trade.
        HANDLE_CELL
            .get_or_init(|| open_or_create(std::process::id()))
            .as_ref()
            .map(|holder| holder.0)
    }

    /// True when a cross-process sender signaled a pending mailbox entry.
    /// Any failure (restricted session, exhausted handles) reads as false —
    /// the periodic fallback tick keeps polling the filesystem, so delivery
    /// semantics never depend on the event.
    pub fn signaled() -> bool {
        let Some(handle) = hint_handle() else {
            return false;
        };
        const WAIT_OBJECT_0: u32 = 0;
        unsafe { WaitForSingleObject(handle, 0) == WAIT_OBJECT_0 }
    }

    /// Whether this process's hint event exists. When it does, every
    /// same-version sender pulses it at delivery time, so the filesystem
    /// fallback cadence stretches (eventless senders — an older binary, a
    /// foreign tool writing the mailbox format — still get delivered, just
    /// at the stretched cadence instead of the tight one).
    pub fn available() -> bool {
        hint_handle().is_some()
    }

    /// Best-effort signal from the SENDER side (deliver_rubash_signal):
    /// open the target's event and pulse it. Failures are ignored — the
    /// mailbox entry itself is the source of truth.
    pub fn signal_target(pid: u32) {
        use windows_sys::Win32::System::Threading::{OpenEventW, SetEvent};

        const EVENT_MODIFY_STATE: u32 = 0x0002;
        let handle = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, event_name(pid).as_ptr()) };
        if handle.is_null() {
            return;
        }
        unsafe {
            SetEvent(handle);
            CloseHandle(handle);
        }
    }
}

#[cfg(not(windows))]
pub(in crate::signals) mod signal_hint {
    #[cfg_attr(unix, allow(dead_code))]
    pub fn signaled() -> bool {
        false
    }
    #[allow(unused_variables)]
    pub fn signal_target(pid: u32) {}
}

pub(crate) fn deliver_rubash_signal(pid: u32, signal: i32) -> io::Result<bool> {
    // rubash#5583: on the non-unix mailbox path, self-delivery (`kill $$`)
    // never needs the `{pid}.alive` marker — `register_signal_mailbox_async`
    // writes that marker on a background thread off the startup critical path
    // specifically so only OTHER processes consult it (see `mailbox.rs`).
    // Checking `signal_marker_path(pid).is_file()` first raced startup on busy
    // Windows hosts, returning `Ok(false)` and falling back to
    // `signal_process` -> `TerminateProcess` even when the signal was trapped
    // or ignored. Keep uncatchable/native-only signals (KILL=9, CHLD=17,
    // STOP=19) on the `Ok(false)` fallback, and answer signal 0 directly
    // without touching the filesystem. On unix, kernel signal delivery
    // (`libc::raise` in `signal_process`) owns self-signals instead.
    #[cfg(not(unix))]
    if pid == std::process::id() {
        if matches!(signal, 9 | 17 | 19) {
            return Ok(false);
        }
        if signal != 0 {
            queue_self_signal(signal);
        }
        return Ok(true);
    }

    if !signal_marker_path(pid).is_file() {
        return Ok(false);
    }
    // A background Rubash process owns its own mailbox even though it
    // inherits the parent shell identity for expansion semantics. Do not
    // reject that child merely because the marker names the parent.
    // SIGKILL is not trappable. SIGSTOP must use the native Windows
    // process-state backend rather than a mailbox event. SIGCONT (18) IS
    // trappable (rubash#4725): deliver it to the mailbox so a `trap ... CONT`
    // fires, while `kill_pid` also invokes `signal_process` for cross-process
    // targets so suspended threads are resumed and native errors propagate.
    //
    // NOTE: these are Linux wire-format numbers (9=KILL, 17=CHLD, 18=CONT,
    // 19=STOP), and this whole branch is reachable only on the non-unix
    // mailbox path: on unix nothing ever creates the `{pid}.alive` marker
    // (register_signal_mailbox installs the kernel backend instead), so the
    // `is_file()` check above returns first and delivery routes through the
    // real kill(2) in signal_process with platform numbering. Do NOT
    // constant-ize these against libc — that would renumber the Windows
    // mailbox wire format.
    if matches!(signal, 9 | 17 | 19) {
        return Ok(false);
    }
    if !process_exists(pid) {
        unregister_signal_mailbox(pid);
        return Ok(false);
    }
    if signal == 0 {
        return Ok(true);
    }

    std::fs::create_dir_all(signal_mailbox_dir())?;
    // Deliver as a unique per-signal entry: write to a .part file and
    // rename it into place. The rename is atomic, so the reading shell
    // either misses the entry entirely or observes it fully written; a
    // shared append-queue could lose the write to the reader's
    // read-then-remove window.
    static SIGNAL_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SIGNAL_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let base = format!("{pid}.q.{}.{}", std::process::id(), seq);
    let part = signal_mailbox_dir().join(format!("{base}.part"));
    let full = signal_mailbox_dir().join(&base);
    std::fs::write(
        &part,
        format!(
            "{signal}
"
        ),
    )?;
    std::fs::rename(&part, &full)?;
    signal_hint::signal_target(pid);
    Ok(true)
}

#[cfg(windows)]
pub(crate) fn signal_process(pid: u32, signal: i32) -> Result<(), &'static str> {
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, STILL_ACTIVE,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, OpenThread, ResumeThread, SuspendThread, TerminateProcess,
        PROCESS_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME,
    };

    // Linux numbering: CONT=18 resumes, STOP=19/TSTP=20 suspend. SIGCHLD
    // (17) is delivered-but-ignored by default, so kill -CHLD succeeds as a
    // no-op instead of terminating (GNU kill.def sends it through kill(2)
    // where the default disposition is SIG_DFL-ignored).
    if signal == 17 {
        return Ok(());
    }
    if signal == 18 || signal == 19 || signal == 20 {
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snapshot == -1isize as _ {
            return Err("Cannot enumerate process threads");
        }
        let mut entry = THREADENTRY32 {
            dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
            ..unsafe { std::mem::zeroed() }
        };
        // A stop/continue acts on every thread of the process, but the
        // snapshot is a moment in the past: a thread can exit between
        // it and the OpenThread / SuspendThread below (process startup
        // and teardown churn loader and worker threads). Such a thread
        // has no state left to change, so it is skipped. Returning at
        // it would leave the threads already visited suspended (or
        // resumed) and the rest not — a mixed state no later single
        // continue or stop can repair: a continue that stopped
        // part-way left a stopped job's main thread suspended forever,
        // and a retried stop suspended the first attempt's threads
        // twice, so one continue no longer resumed them (rubash#3467's
        // ^Z / fg cycle). The delivery fails only when no thread of
        // the process could be changed.
        let mut found = false;
        let mut changed = false;
        let mut change_failed = false;
        let mut result = unsafe { Thread32First(snapshot, &mut entry) } != 0;
        while result {
            if entry.th32OwnerProcessID == pid {
                found = true;
                let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
                if !thread.is_null() {
                    let failed = if signal == 18 {
                        unsafe { ResumeThread(thread) == u32::MAX }
                    } else {
                        unsafe { SuspendThread(thread) == u32::MAX }
                    };
                    unsafe { CloseHandle(thread) };
                    if failed {
                        change_failed = true;
                    } else {
                        changed = true;
                    }
                }
            }
            result = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
        }
        unsafe { CloseHandle(snapshot) };
        return if changed {
            Ok(())
        } else if !found {
            Err("No such process")
        } else if change_failed {
            Err("Failed to change process state")
        } else {
            Err("Cannot open process thread")
        };
    }

    use windows_sys::Win32::System::Threading::PROCESS_TERMINATE;
    let access = if signal == 0 {
        PROCESS_QUERY_LIMITED_INFORMATION
    } else {
        PROCESS_TERMINATE
    };

    let handle = unsafe { OpenProcess(access, 0, pid) };
    if handle.is_null() {
        let error = unsafe { GetLastError() };
        return Err(match error {
            ERROR_ACCESS_DENIED => "Permission denied",
            ERROR_INVALID_PARAMETER => "No such process",
            _ => "Cannot open process",
        });
    }

    if signal == 0 {
        let mut exit_code = 0;
        let process_is_active = unsafe {
            GetExitCodeProcess(handle, &mut exit_code) != 0 && exit_code == STILL_ACTIVE as u32
        };
        if !process_is_active {
            unsafe { CloseHandle(handle) };
            return Err("No such process");
        }
    } else if unsafe { TerminateProcess(handle, (128 + signal) as u32) == 0 } {
        unsafe { CloseHandle(handle) };
        return Err("Failed to terminate process");
    }

    unsafe { CloseHandle(handle) };
    Ok(())
}

#[cfg(unix)]
pub(crate) fn signal_process(pid: u32, signal: i32) -> Result<(), &'static str> {
    // A signal this shell sends to ITSELF must be delivered before the
    // kill builtin returns: GNU's single-threaded bash runs the SIGUSR1
    // handler during kill(2), so the pending-trap dispatch at the very
    // next command boundary (still inside the calling function) sees it —
    // trap9.sub's `func() { kill -USR1 $$; }` runs its trap inside func.
    // This process is multithreaded, and kill(2) hands the signal to any
    // thread that does not block it, so the handler's queue write may lag
    // past the function's last boundary (~35% of runs: the trap fired
    // after the function returned and its `return` errored at top level).
    // raise(3) targets the calling thread: the handler completes before
    // raise returns, restoring GNU's observable ordering.
    if pid == std::process::id() {
        let result = unsafe { libc::raise(signal) };
        return if result == 0 {
            Ok(())
        } else {
            Err("Failed to signal process")
        };
    }
    let result = unsafe { libc::kill(pid as libc::pid_t, signal) };
    if result == 0 {
        return Ok(());
    }

    match std::io::Error::last_os_error().raw_os_error() {
        Some(libc::ESRCH) => Err("No such process"),
        Some(libc::EPERM) => Err("Permission denied"),
        _ => Err("Failed to signal process"),
    }
}

/// kill(2) with a signed pid: a negative value addresses a process
/// group (GNU kill.def kill_pid passes the operand through verbatim).
/// rubash#1631.
#[cfg(unix)]
pub(crate) fn signal_process_group(pid: i32, signal: i32) -> Result<(), &'static str> {
    let result = unsafe { libc::kill(pid as libc::pid_t, signal) };
    if result == 0 {
        return Ok(());
    }
    match std::io::Error::last_os_error().raw_os_error() {
        Some(libc::ESRCH) => Err("No such process"),
        Some(libc::EPERM) => Err("Permission denied"),
        _ => Err("Failed to signal process"),
    }
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn signal_process(_pid: u32, signal: i32) -> Result<(), &'static str> {
    if signal == 0 {
        Err("No such process")
    } else {
        Err("Failed to signal process")
    }
}

/// The outcome of one [`kill_pid`] attempt, in the terms of GNU
/// kill.def:196-207 (what the operand loop does with jobs.c:3961
/// kill_pid's return value and errno).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum KillPidVerdict {
    /// kill_pid returned 0: `any_succeeded++`.
    Delivered,
    /// kill_pid returned -1 with errno EINVAL: sh_invalidsig(sigspec)
    /// (kill.def:198-199), `any_failed++`.
    InvalidSignal,
    /// kill_pid returned -1 with any other errno: kill_error(pid,
    /// errno), i.e. `(pid) - <strerror>` (kill.def:200-201),
    /// `any_failed++`.
    Failed(String),
    /// No delivery was attempted and neither counter moves: a process
    /// group operand on a target without process groups (Windows; the
    /// signal-0 probes of the current group are answered before this,
    /// rubash#1631).
    #[cfg_attr(unix, allow(dead_code))]
    Unaddressable,
}

/// GNU jobs.c:3961 kill_pid for one numeric `kill` operand (kill.def:192
/// resolves it with valid_number; see `table::parse_pid_operand`), with
/// rubash's in-process routing in front of the OS delivery. rubash#4205:
/// extracted from the kill builtin's operand loop so the builtin and the
/// executor's tracked-job paths share one delivery decision instead of
/// the executor re-entering the builtin with synthesized argv.
pub(crate) fn kill_pid(pid: i32, signal: i32) -> KillPidVerdict {
    // Negative pid → Unix process group (GNU kill.def:194-216 kill_pid:
    // a valid negative number is delivered through kill(2) as-is — the
    // negative value IS the group addressing — and a failure reports
    // `({pid}) - {strerror}` and moves any_failed, exactly like a
    // positive pid). Windows has no such target, so the operand moves no
    // counter there. rubash#1631.
    if pid < 0 {
        return kill_process_group_operand(pid, signal);
    }
    let pid = pid as u32;

    // Bash treats pid 0 as the current process group. Windows does not
    // expose that target through OpenProcess, but signal 0 is only an
    // existence probe, so the shell can answer it from its own group
    // context without attempting to terminate a process.
    if pid == 0 && signal == 0 {
        return KillPidVerdict::Delivered;
    }

    // rubash#1654: a delivery addressed to the shell's own pid
    // from inside a flat subshell layer (ancestor route armed) is
    // judged by the top-level layer that OWNS the pid, not by the
    // subshell layer's just-reprogrammed kernel disposition —
    // queue it for the depth-0 boundary dispatch instead of
    // raising it into the child's SIG_IGN / handler. Signal 0
    // probes and non-adjudicable signals (SIGKILL, stop class)
    // keep the raw path.
    #[cfg(unix)]
    if pid == std::process::id()
        && signal != 0
        && crate::signals::mailbox::ancestor_route_active()
        && crate::signals::dispositions::boundary_adjudicable_signal(signal)
    {
        crate::signals::mailbox::queue_ancestor_signal(signal);
        return KillPidVerdict::Delivered;
    }

    // rubash#2236: a delivery addressed to the process's own pid
    // from inside an in-process child shell (direct-child route
    // armed) is addressed to the CHILD — GNU's child is a separate
    // process whose $$ is its own pid, so the kill can only kill
    // the child. It joins the ancestor lane (ANCESTOR_SIGNALS):
    // that lane's contract is exactly the child's — no kernel
    // disposition judges it (the stale-handler check in
    // run_pending_signal_traps does not apply), the boundary
    // dispatch adjudicates it against the then-current (child)
    // trap table, and an untrapped verdict ends only the child's
    // run. The plain self-signal queue would be wrong here: its
    // entries carry the stale check, and an untrapped signal has
    // no kernel handler installed by design (#226), so the
    // delivery would be dropped instead of adjudicated. Raising
    // it into the hosting process instead killed the outer shell
    // with the child's signal.
    #[cfg(unix)]
    if pid == std::process::id()
        && signal != 0
        && crate::signals::mailbox::direct_child_route_active()
        && crate::signals::dispositions::boundary_adjudicable_signal(signal)
    {
        crate::signals::mailbox::queue_ancestor_signal(signal);
        return KillPidVerdict::Delivered;
    }

    // rubash#2926: a trap pseudo-signal (65/66/67) must never be
    // delivered — kill(2) rejects it with EINVAL — and it must
    // never reach the mailbox path either. Adjudicate by the
    // kernel's order (kill.def:194-216): a dead pid reports
    // "No such process" (ESRCH first); a live pid reports the
    // invalid signal specification. process_exists probes with
    // signal 0, which never EINVALs.
    if crate::signals::table::is_trap_pseudo_signal(signal) {
        return if process_exists(pid) {
            KillPidVerdict::InvalidSignal
        } else {
            KillPidVerdict::Failed("No such process".to_string())
        };
    }

    // rubash#4725: on the non-unix mailbox path, cross-process SIGCONT (18)
    // must BOTH enqueue a mailbox notification (so a trapped CONT runs) AND
    // natively resume any suspended threads via `signal_process` — a mailbox
    // write error must not block resuming a stopped target, and a native
    // resume failure must propagate rather than falsely reporting Delivered.
    if signal == 18 && pid != std::process::id() {
        let _ = deliver_rubash_signal(pid, signal);
        return match signal_process(pid, signal) {
            Ok(()) => KillPidVerdict::Delivered,
            Err(message) => KillPidVerdict::Failed(message.to_string()),
        };
    }

    match deliver_rubash_signal(pid, signal) {
        Ok(true) => return KillPidVerdict::Delivered,
        Ok(false) => {}
        Err(error) => return KillPidVerdict::Failed(error.to_string()),
    }

    match signal_process(pid, signal) {
        Ok(()) => KillPidVerdict::Delivered,
        Err(message) => KillPidVerdict::Failed(message.to_string()),
    }
}

/// The group arm of [`kill_pid`] (a negative operand).
#[cfg(unix)]
fn kill_process_group_operand(pid: i32, signal: i32) -> KillPidVerdict {
    if crate::signals::table::is_trap_pseudo_signal(signal) {
        // rubash#2926: kill.def:194-216 — the kernel decides: ESRCH
        // (dead group) beats EINVAL (live group, bad signal). Probe
        // with signal 0 (which never EINVALs) and report the probe's
        // verdict, not a delivery.
        return match signal_process_group(pid, 0) {
            Ok(()) => KillPidVerdict::InvalidSignal,
            Err(message) => KillPidVerdict::Failed(message.to_string()),
        };
    }
    match signal_process_group(pid, signal) {
        Ok(()) => KillPidVerdict::Delivered,
        Err(message) => KillPidVerdict::Failed(message.to_string()),
    }
}

/// The group arm of [`kill_pid`] where no process groups exist.
#[cfg(not(unix))]
fn kill_process_group_operand(_pid: i32, _signal: i32) -> KillPidVerdict {
    KillPidVerdict::Unaddressable
}

trait KillResultExt {
    fn is_ok_or_permission_denied(&self) -> bool;
}

impl KillResultExt for Result<(), &'static str> {
    fn is_ok_or_permission_denied(&self) -> bool {
        self.is_ok() || matches!(self, Err(message) if *message == "Permission denied")
    }
}

mod background_wrapper;
#[cfg(unix)]
mod pre_exec;

pub(crate) use background_wrapper::consume_background_wrapper_handshake;
pub use background_wrapper::{
    background_wrapper_flag_consumer_present, background_wrapper_role_armed,
    new_background_wrapper_nonce, WrapperRelayTargetGuard, BACKGROUND_WRAPPER_ENV_KEY,
    BACKGROUND_WRAPPER_FLAG, BACKGROUND_WRAPPER_PAYLOAD_FACE_KEY,
};
#[cfg(unix)]
pub(crate) use pre_exec::async_child_entry;
#[cfg(unix)]
pub use pre_exec::{
    apply_async_child_entry_ignores, child_pre_exec_reset, child_pre_exec_reset_async,
    child_pre_exec_reset_grouped, child_pre_exec_reset_join_group, child_pre_exec_setpgid,
    group_spawned_child, group_spawned_child_into, ASYNC_CHILD_ENV_KEY,
};

/// rubash#4205: the shared kill_pid delivery decision, on targets that
/// never deliver a real signal (pid 0 / dead pids / group operands that
/// name no live group), so the pins are safe in the shared test process.
#[cfg(test)]
mod kill_pid_tests {
    use super::{kill_pid, KillPidVerdict};

    /// A pid past every live pid on both platforms.
    const DEAD: i32 = 2_147_483_646;

    #[test]
    fn signal_zero_probe_of_the_current_group_succeeds() {
        assert_eq!(kill_pid(0, 0), KillPidVerdict::Delivered);
    }

    #[test]
    fn dead_pids_report_esrch_for_real_and_pseudo_signals() {
        let dead = KillPidVerdict::Failed("No such process".to_string());
        assert_eq!(kill_pid(DEAD, 0), dead);
        assert_eq!(kill_pid(DEAD, 15), dead);
        // rubash#2926: ESRCH beats EINVAL for the trap pseudo-signals.
        assert_eq!(kill_pid(DEAD, 66), dead);
    }

    #[test]
    fn group_operands_follow_the_platform() {
        let verdict = kill_pid(-DEAD, 15);
        #[cfg(unix)]
        assert_eq!(
            verdict,
            KillPidVerdict::Failed("No such process".to_string())
        );
        #[cfg(not(unix))]
        assert_eq!(verdict, KillPidVerdict::Unaddressable);
    }

    #[cfg(not(unix))]
    #[test]
    fn self_signal_queues_without_alive_marker() {
        let pid = std::process::id();
        // rubash#5583: simulate the startup race before
        // `register_signal_mailbox_async` writes `{pid}.alive`. Self-delivery
        // must still queue into `SELF_SIGNALS` instead of returning `Ok(false)`
        // and falling back to `TerminateProcess`.
        crate::signals::mailbox::join_signal_mailbox_registration();
        crate::signals::mailbox::unregister_signal_mailbox(pid);
        assert!(
            !crate::signals::mailbox::signal_marker_path(pid).is_file(),
            "precondition: own alive marker must be absent"
        );
        let _ = crate::signals::mailbox::take_pending_signals(pid);

        assert!(super::deliver_rubash_signal(pid, 0).unwrap());
        assert!(crate::signals::mailbox::take_pending_signals(pid)
            .unwrap()
            .is_empty());

        // SIGKILL (9), SIGCHLD (17), and SIGSTOP (19) stay on native fallback.
        assert!(!super::deliver_rubash_signal(pid, 9).unwrap());
        assert!(!super::deliver_rubash_signal(pid, 17).unwrap());
        assert!(!super::deliver_rubash_signal(pid, 19).unwrap());

        // Trappable self-signal (SIGTERM = 15) queues in-process.
        assert!(super::deliver_rubash_signal(pid, 15).unwrap());
        assert_eq!(
            crate::signals::mailbox::take_pending_signals(pid).unwrap(),
            vec![15]
        );
    }
}
