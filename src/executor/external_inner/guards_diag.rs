use super::*;
use std::hash::BuildHasher;
use std::path::Path;

#[cfg(unix)]
/// Holds untrapped SIGINT at the recording handler across one
/// foreground blocking wait when the shell is an interactive reader
/// session (kernel disposition is SIG_DFL). GNU jobs.c:3086-3102
/// wait_for swaps in wait_sigint_handler for the wait: the handler
/// only RECORDS the delivery (trap.c trap_handler ->
/// set_trap_state), so an interactive shell never dies mid-wait —
/// including when it shares the child's process group (no job
/// control) and its own copy of ^C arrives during waitpid
/// (rubash#1250). This used to install SIG_IGN:
/// the shell survived, but its own copy of the delivery vanished
/// unrecorded, leaving the line-discard verdict nothing to consult.
/// The hold is the same one the builtin-sleep guard uses
/// (kill::hold_fg_sigint): arrivals queue in the kernel backend while
/// FG_INT_HOLD keeps reconcile from flipping SIGINT back to Default
/// mid-wait; Drop releases the hold. Trapped SIGINT keeps its handler
/// (disposition != DFL) so trap recording is untouched, and
/// entry-ignored SIGINT stays ignored. Shared with the pipeline
/// job-control wait (rubash#2836 slice 4), which forwards a shell-side
/// SIGINT to the whole job group the same way this wait forwards it to
/// one child — hence the executor-wide visibility.
pub(in crate::executor) struct ForegroundWaitSigintGuard {
    pub(super) armed: bool,
    /// rubash#2729: the record-only arm GNU installs for every
    /// non-job-controlled foreground wait (jobs.c:3088-3102
    /// wait_sigint_handler), including a non-interactive script
    /// shell's: a shell-addressed SIGINT during the wait is recorded
    /// (wait_sigint_received) and adjudicated by the job's outcome
    /// (jobs.c:4157-4163 child_caught_sigint, 4410ff cleanup) —
    /// never forwarded and never a mid-wait death.
    pub(super) script_recording: bool,
    /// Whether this arm installed the mailbox routing itself
    /// (hold_fg_sigint); Drop releases the hold only then — a
    /// trapped/ignored SIGINT arm changes no disposition, and
    /// releasing would flip the trap table's Handler back to the
    /// steady state mid-session.
    pub(super) held: bool,
    /// Kernel-SIGINT epoch snapshot taken when the wait starts
    /// (rubash#1990): the sliced wait forwards the interrupt to the
    /// child once the epoch moves past this value.
    pub(super) sigint_epoch_at_arm: u64,
}

#[cfg(unix)]
impl ForegroundWaitSigintGuard {
    pub(in crate::executor) fn hold_if_interactive_untrapped(executor: &Executor) -> Self {
        if !foreground_sigint_needs_protection(executor) {
            return Self {
                armed: false,
                script_recording: false,
                held: false,
                sigint_epoch_at_arm: 0,
            };
        }
        crate::signals::hold_fg_sigint();
        Self {
            armed: true,
            script_recording: false,
            held: true,
            sigint_epoch_at_arm: crate::signals::sigint_kernel_epoch(),
        }
    }

    /// rubash#2729: the script-shell arm — GNU installs the recording
    /// handler for a non-interactive wait too (the jobs.c:3088
    /// `job_control == 0` branch; rubash foreground children share the
    /// shell's process group, so the arm covers every script wait).
    /// An untrapped SIG_DFL swaps to the mailbox handler for the
    /// wait's span; a trapped SIGINT is already mailbox-routed (the
    /// arm only enables the drain's swallow, no disposition change);
    /// an ignored SIGINT stays unarmed (GNU restores SIG_IGN:
    /// jobs.c:3100-3101).
    pub(in crate::executor) fn hold_for_script_wait(executor: &Executor) -> Self {
        if executor.interactive_reader_session() || sigint_disposition_is_ignored() {
            return Self {
                armed: false,
                script_recording: false,
                held: false,
                sigint_epoch_at_arm: 0,
            };
        }
        if sigint_disposition_is_default() {
            crate::signals::hold_fg_sigint();
            return Self {
                armed: false,
                script_recording: true,
                held: true,
                sigint_epoch_at_arm: 0,
            };
        }
        Self {
            armed: false,
            script_recording: true,
            held: false,
            sigint_epoch_at_arm: 0,
        }
    }

    pub(in crate::executor) fn records_for_script(&self) -> bool {
        self.script_recording
    }

    pub(in crate::executor) fn is_armed(&self) -> bool {
        self.armed
    }

    pub(in crate::executor) fn sigint_epoch_at_arm(&self) -> u64 {
        self.sigint_epoch_at_arm
    }

    pub(in crate::executor) fn release_and_take_sigint(mut self) -> bool {
        if self.held {
            self.held = false;
            crate::signals::release_fg_sigint_and_take_pending()
        } else {
            false
        }
    }
}

/// Drain the kernel pending queue the way the foreground waits
/// consume it (shared by wait_fg_child_sliced and the rubash#2398
/// job-control wait): arrivals move from the kernel backend into the
/// pending queues (a kernel SIGINT advances the epoch). Everything is
/// requeued for the command boundary EXCEPT the SIGINT that advanced
/// the epoch: that arrival is THIS wait's interrupt, and the wait
/// consumes it the way the builtin guard does — leaving it queued
/// would re-adjudicate it against the NEXT input line (discarding
/// that line as if it were the interrupted one). If the child
/// survives the forward and exits normally, the consumed interrupt is
/// forgotten with it, matching the child_caught_sigint outcome (see
/// wait_fg_child_sliced). Returns true when the SIGINT epoch moved
/// past the guard's arm snapshot, i.e. the caller should forward.
/// Shared with the pipeline job-control wait (rubash#2836 slice 4).
#[cfg(unix)]
pub(in crate::executor) fn fg_forward_drain(sigint_guard: &ForegroundWaitSigintGuard) -> bool {
    let pending = crate::signals::take_pending_signals_now(std::process::id()).unwrap_or_default();
    let epoch_moved = crate::signals::sigint_kernel_epoch() != sigint_guard.sigint_epoch_at_arm();
    if !pending.is_empty() {
        let rest: Vec<i32> = if epoch_moved {
            pending
                .into_iter()
                .filter(|&signal| signal != libc::SIGINT)
                .collect()
        } else {
            pending
        };
        if !rest.is_empty() {
            crate::signals::requeue_pending_signals(rest);
        }
    }
    epoch_moved
}

/// rubash#3284: unix sliced form of the UNARMED foreground wait —
/// the shared draining wait for every foreground child wait that has
/// no SIGINT guard to arm (non-interactive shells, trapped SIGINT).
/// GNU jobs.c:3064 wait_for runs CHECK_TERMSIG (quit.h:53) inside its
/// wait loop: a terminating delivery the shell catches (an EXIT trap
/// is armed, or an interactive SIGHUP) calls sig.c:590
/// termsig_handler at once — EXIT trap, then sig.c:650 kill_shell
/// re-raises the signal so the shell dies BY it mid-wait, never at
/// the job's natural end. The mailbox port records such a delivery
/// instead of dying (the handler cannot run the EXIT trap from signal
/// context), so the engine must drain the mailbox between slices
/// (observe_signals_while_blocked); a plain blocking waitpid never
/// observes it, which is the 2.4s-vs-0.05s gap in the issue.
/// rubash#4332: the blocking wait that hid the record was std's
/// `Child::wait`, which retries EINTR internally; this loop blocks
/// in fd::waitpid_blocking, a RAW waitpid — the kernel wakes it at
/// the child's exit (no 10 ms slice tax after the exit) and a
/// handled delivery interrupts it, so the observe below still runs
/// mid-wait, at delivery time rather than slice time.
/// On an untrapped terminating delivery observe records the
/// termsig-death mark and unwinds ExitCode(128+sig); the child is
/// killed and reaped first so the shell's prompt death is observable
/// (a lingering child would hold the shell's stdout pipe open past
/// its death) — the same abort model the non-unix branch of
/// wait_external_child and the pipeline waits use. Trapped
/// deliveries are re-queued by observe and deferred to the command
/// boundary, GNU's trap-completes-first rule (execute_cmd.c:643
/// run_pending_traps). The SIGINT-guarded wait keeps its own sliced
/// form below: it forwards the recorded terminal SIGINT to the child
/// instead of aborting the wait outright.
#[cfg(unix)]
/// rubash#3401: widened from `pub(in crate::executor)` — the `exec`
/// builtin's simulated wait (builtins::exec) is the same draining-wait
/// shape and now calls this directly instead of a bare `child.wait()`.
pub(crate) fn wait_fg_child_draining(
    executor: &mut Executor,
    child: &mut std::process::Child,
) -> Result<std::process::ExitStatus, ExecuteError> {
    loop {
        if let Err(err) = crate::fault_injection::maybe_inject_wait_eintr() {
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(ExecuteError::IoError(err));
        }
        if let Some(status) = child.try_wait().map_err(ExecuteError::IoError)? {
            return Ok(status);
        }
        if let Err(error) = executor.observe_signals_while_blocked() {
            let _ = child.kill();
            let _ = child.wait();
            super::read_helpers::note_reaped_child_cpu(child);
            return Err(error);
        }
        match crate::fd::waitpid_blocking(child.id()) {
            Ok(status) => return Ok(status),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(ExecuteError::IoError(error)),
        }
    }
}

/// rubash#3401: non-unix twin of the draining wait. There is no
/// termsig/mailbox model off unix (no `observe_signals_while_blocked`,
/// no SIGTERM deferral), so the wait is the plain blocking wait — the
/// same shape the fast path's `#[cfg(not(unix))]` arm and the non-unix
/// branches of `wait_external_child` use. It exists so the
/// `builtins::exec` call sites (which are not cfg-gated) resolve on
/// every platform; without it the ungated re-export in `executor/mod.rs`
/// is E0432 on Windows (CI run 43278490674, both windows-latest legs).
#[cfg(not(unix))]
pub(crate) fn wait_fg_child_draining(
    executor: &mut Executor,
    child: &mut std::process::Child,
) -> Result<std::process::ExitStatus, ExecuteError> {
    // A real foreground child wait is wait_for-grade on every
    // platform (jobs.c:3064 blocked in waitchld; jobs.c:3385
    // notify_and_cleanup -> coproc_reap disposal) — move both marks
    // like wait_external_child's arm above (rubash#3948).
    executor.note_foreground_wait();
    while let Err(err) = crate::fault_injection::maybe_inject_wait_eintr() {
        if err.kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        return Err(ExecuteError::IoError(err));
    }
    child.wait().map_err(ExecuteError::IoError)
}

/// rubash#2729: the record-only foreground wait for a script shell —
/// the shape of wait_fg_child_draining with GNU's wait_sigint_handler
/// discipline (jobs.c:2908): a shell-addressed SIGINT arriving during
/// the wait is swallowed into `sigint_received` (wait_sigint_received)
/// instead of adjudicating mid-wait; the caller's tail classifies it
/// by the child's outcome (jobs.c:4157-4163, 4410ff). Every other
/// delivery drains through the shared observe path — a termsig death
/// still aborts the wait (CHECK_TERMSIG, quit.h:53). The tail drain
/// inside the loop's final try_wait covers a SIGINT that lands
/// between the last slice and the reap: GNU's handler stays installed
/// until wait_for's cleanup restores it, so such an arrival is still
/// wait_sigint_received for this wait.
#[cfg(unix)]
pub(super) fn wait_fg_child_recording(
    executor: &mut Executor,
    child: &mut std::process::Child,
    sigint_received: &mut bool,
) -> Result<std::process::ExitStatus, ExecuteError> {
    let status = loop {
        if let Err(err) = crate::fault_injection::maybe_inject_wait_eintr() {
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(ExecuteError::IoError(err));
        }
        if let Some(status) = child.try_wait().map_err(ExecuteError::IoError)? {
            break status;
        }
        if let Err(error) = executor.observe_signals_while_blocked_recording_sigint(sigint_received)
        {
            let _ = child.kill();
            let _ = child.wait();
            super::read_helpers::note_reaped_child_cpu(child);
            return Err(error);
        }
        // rubash#4332: block in a raw waitpid (see
        // wait_fg_child_draining); a handled delivery interrupts
        // the block and the loop's observe records it, as the
        // slice cadence did.
        match crate::fd::waitpid_blocking(child.id()) {
            Ok(status) => break status,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(ExecuteError::IoError(error)),
        }
    };
    // The handler is still installed for one more instant —
    // give a just-landed SIGINT its recorded verdict before
    // the guard's Drop restores the steady disposition.
    let pending = crate::signals::take_pending_signals_now(std::process::id()).unwrap_or_default();
    if !pending.is_empty() {
        let mut rest = Vec::with_capacity(pending.len());
        for signal in pending {
            if signal == libc::SIGINT {
                *sigint_received = true;
            } else {
                rest.push(signal);
            }
        }
        crate::signals::requeue_pending_signals(rest);
    }
    Ok(status)
}

/// rubash#1990: sliced form of the armed foreground wait. GNU never
/// needs to forward: its children lead their own process groups and
/// the terminal's group delivery reaches them directly, so wait_for
/// (jobs.c:3064) only has to record the shell's own copy. rubash
/// children share the shell's process group, so on a healthy terminal
/// the same delivery reaches them too — but when the spawn
/// arrangement leaves the child outside the terminal's foreground
/// group (the Termux/Android PTY sessions behind rubash#1990, a child
/// that re-sessions itself), the delivery reaches ONLY the shell: the
/// plain blocking wait then sat until the child's natural end and the
/// recorded interrupt was forgotten ($?=0), while the session had no
/// way to make the current command die. Forwarding the recorded
/// kernel SIGINT to the child restores the invariant the group
/// delivery was supposed to provide: the foreground command dies on
/// ^C, is reaped here, and the wait reports its SIGINT death to the
/// #1639 unwind as usual. A child that catches or blocks SIGINT is
/// forwarded to exactly once and then left alone — GNU's
/// child_caught_sigint case (jobs.c waitchld cleanup): the wait
/// completes with the child's own status.
#[cfg(unix)]
pub(super) fn wait_fg_child_sliced(
    child: &mut std::process::Child,
    sigint_guard: &ForegroundWaitSigintGuard,
) -> Result<std::process::ExitStatus, ExecuteError> {
    let child_pid = child.id() as i32;
    let mut forwarded = false;
    loop {
        if let Err(err) = crate::fault_injection::maybe_inject_wait_eintr() {
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(ExecuteError::IoError(err));
        }
        if let Some(status) = child.try_wait().map_err(ExecuteError::IoError)? {
            return Ok(status);
        }
        if !forwarded && fg_forward_drain(sigint_guard) {
            forward_sigint_to_fg_child(child_pid);
            forwarded = true;
        }
        // rubash#4332: block in a raw waitpid (see
        // wait_fg_child_draining); the delivery that records a
        // SIGINT interrupts the block, and the drain above runs
        // before the next block.
        match crate::fd::waitpid_blocking(child.id()) {
            Ok(status) => return Ok(status),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(ExecuteError::IoError(error)),
        }
    }
}

/// Deliver the forwarded SIGINT for wait_fg_child_sliced: group form
/// when the child made itself a process-group leader (the arrangement
/// where it missed the terminal's group delivery), directed form
/// otherwise — the group form against the shell's own group would
/// interrupt the shell and every sibling in it.
#[cfg(unix)]
pub(super) fn forward_sigint_to_fg_child(child_pid: i32) {
    unsafe {
        let pgid = libc::getpgid(child_pid);
        if pgid > 0 && pgid == child_pid {
            libc::kill(-pgid, libc::SIGINT);
        } else {
            libc::kill(child_pid, libc::SIGINT);
        }
    }
}

/// Shared predicate for both foreground SIGINT guards (rubash#1250):
/// an interactive reader session and SIGINT is untrapped, with the
/// kernel disposition in one of the two untrapped steady states —
/// SIG_DFL, or the mailbox handler the rubash#1662 interactive pin
/// installs from the command boundary on (GNU sig.c:315-316: an
/// interactive shell catches SIGINT itself from startup). Before the
/// pin, SIG_DFL alone proved "untrapped"; the pin made that test
/// read Handler for every untrapped interactive SIGINT, the guards
/// never armed, and deliveries queued in the mailbox with no consumer
/// during in-process blocking waits — a `read` ate the next input
/// line and a subshell frame's virtual child slept through the ^C
/// (rubash#1824). A handler alone still does not arm the guard: the
/// trap table decides ownership — a trapped SIGINT (any table entry,
/// including an ignore) keeps the trap path, and an entry-ignored
/// SIGINT (SIG_IGN, no handler) stays untouched.
/// rubash#1639: the session test is interactive_reader_session, not
/// the full expansion-discard rule — the discard rule's frame
/// conditions (depth 0, no comsub body) govern where an expansion
/// error is FATAL, while a foreground wait needs protection at any
/// depth: in the flat model the subshell frame's wait is the
/// process's foreground wait, and GNU protects the corresponding
/// wait_for (the parent's, for the subshell job) identically.
#[cfg(unix)]
pub(in crate::executor) fn foreground_sigint_needs_protection(executor: &Executor) -> bool {
    if !executor.interactive_reader_session() {
        return false;
    }
    if sigint_disposition_is_default() {
        return true;
    }
    crate::signals::kernel_handler_installed(libc::SIGINT)
        && crate::builtins::trap::get_trap_action(&executor.shell_state.env_vars, "SIGINT")
            .is_none()
}

#[cfg(unix)]
pub(super) fn sigint_disposition_is_default() -> bool {
    // sigaction(null) queries without installing (same probe as
    // kill.rs entry-ignored snapshot): only SIG_DFL means "no trap
    // installed, would die" — a handler (trapped) or SIG_IGN
    // (entry-ignored) must be left alone.
    let mut current: libc::sigaction = unsafe { std::mem::zeroed() };
    if unsafe { libc::sigaction(libc::SIGINT, std::ptr::null(), &mut current) } != 0 {
        return false;
    }
    current.sa_sigaction == libc::SIG_DFL
}

/// rubash#2729: SIGINT at SIG_IGN (an entry-ignored launch keeps it —
/// GNU restores the ignore across the wait, jobs.c:3100-3101).
#[cfg(unix)]
pub(super) fn sigint_disposition_is_ignored() -> bool {
    let mut current: libc::sigaction = unsafe { std::mem::zeroed() };
    if unsafe { libc::sigaction(libc::SIGINT, std::ptr::null(), &mut current) } != 0 {
        return false;
    }
    current.sa_sigaction == libc::SIG_IGN
}

#[cfg(unix)]
impl Drop for ForegroundWaitSigintGuard {
    fn drop(&mut self) {
        if !self.armed && !self.held {
            return;
        }
        crate::signals::release_fg_sigint();
    }
}

/// SIGINT guard for builtins that block in-process (rubash#1250: the
/// `sleep` fast path, which is what the issue's `sleep 30` repro actually
/// exercises — `sleep` is a rubash builtin). SIG_IGN would be WRONG here:
/// GNU's sleep is an external child that DIES from the pgroup SIGINT and
/// the shell reports 130, while an ignored SIGINT would let the builtin
/// sleep run to completion with rc=0. So this guard routes untrapped SIGINT
/// to the mailbox handler and HOLDS it there (kill::hold_fg_sigint) for
/// the wait: the delivery becomes an observable pending entry, the slice
/// loop's observe_signals_while_blocked converts it to Err(ExitCode(130))
/// via the same untrapped path external deaths take, and Drop restores
/// Default. Trapped SIGINT keeps its handler (predicate false, mailbox
/// path untouched); non-interactive shells keep SIG_DFL and die like GNU
/// scripts. (A pthread_sigmask BLOCK was tried first and reverted: the
/// process is multithreaded, so a per-thread mask cannot stop delivery
/// to the DFL main thread — verified by probe, guard armed yet shell
/// still died.)
#[cfg(unix)]
pub(in crate::executor) struct ForegroundBuiltinSigintGuard {
    pub(super) armed: bool,
}

#[cfg(unix)]
impl ForegroundBuiltinSigintGuard {
    pub(in crate::executor) fn hold_if_interactive_untrapped(executor: &Executor) -> Self {
        if !foreground_sigint_needs_protection(executor) {
            return Self { armed: false };
        }
        crate::signals::hold_fg_sigint();
        Self { armed: true }
    }

    pub(in crate::executor) fn is_armed(&self) -> bool {
        self.armed
    }

    /// Consume a pending untrapped SIGINT for this wait (true = caller aborts
    /// with 128+SIGINT). Gated on armed: a TRAPPED SIGINT must flow through
    /// observe_signals_while_blocked so its action runs — stealing it here
    /// would silently drop the trap. kernel_handler_installed rejects stale
    /// registry flags (same stale rule observe uses); anything else goes
    /// back for the trapped-abort check and observe.
    pub(in crate::executor) fn take_sigint_abort(&self) -> bool {
        if !self.armed {
            return false;
        }
        let pending =
            crate::signals::take_pending_signals_now(std::process::id()).unwrap_or_default();
        if pending.is_empty() {
            return false;
        }
        let mut rest = Vec::new();
        let mut interrupted = false;
        for signal in pending {
            // rubash#1640: only a KERNEL-caused SIGINT (the terminal
            // driver's group delivery, ^C) kills the virtual child —
            // that is the delivery GNU's real foreground child dies
            // from. A kill(2) addressed to the shell alone leaves the
            // real child running, so it is not an abort: put it back
            // for observe_signals_while_blocked, which consumes it
            // without ending the wait (the recorded interrupt is
            // forgotten when the child completes normally, exactly
            // like the trapped path's origin check in
            // sleep_interruptibly).
            if signal == libc::SIGINT
                && crate::signals::kernel_handler_installed(signal)
                && crate::signals::last_delivery_kernel_caused(signal)
            {
                interrupted = true;
            } else {
                rest.push(signal);
            }
        }
        crate::signals::requeue_pending_signals(rest);
        interrupted
    }
}

#[cfg(unix)]
impl Drop for ForegroundBuiltinSigintGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        crate::signals::release_fg_sigint();
    }
}

/// GNU shell_execve (execute_cmd.c:6126) classification of a failed
/// execve/spawn against the resolved program path, in the C arm order:
/// the status switch (execute_cmd.c:6143 — ENOENT is EX_NOTFOUND, every
/// other errno EX_NOEXEC), the non-executable file_error arm (:6150),
/// the E2BIG/ENOMEM file_error arm (:6156), then the sample check —
/// an executable file with a `#!` line is the bad-interpreter refusal
/// (:6184, EX_NOEXEC) for ANY errno, because the kernel hands the
/// interpreter's own failure back as the execve errno (a missing
/// interpreter is ENOENT, a non-executable one EACCES); an executable
/// non-`#!` file the kernel cannot load at all is the ENOENT-only
/// "cannot execute: required file not found" internal_error (:6193);
/// anything else keeps the plain errno text via file_error (:6198).
/// Returns the diagnostic body (the caller prepends the report prolog
/// and the reported pathname) and the exit status. Shared by the
/// executor's spawn faces and the `exec` builtin face (rubash#3148).
/// The bool is the prolog family: GNU shell_execve reports the
/// bad-interpreter refusal through sys_error (error_prolog(0) — no
/// line segment, rubash#2755) and every sibling classification
/// through internal_error / file_error (error_prolog(1)).
pub(crate) fn spawn_error_diagnostic(
    program: &Path,
    cwd: &std::path::Path,
    error: &io::Error,
) -> (String, i32, bool) {
    const EX_NOTFOUND: i32 = 127;
    const EX_NOEXEC: i32 = 126;
    // ENOENT on unix and ERROR_FILE_NOT_FOUND on Windows share the value 2;
    // no libc dependency is needed for this classification.
    const OS_ERROR_FILE_NOT_FOUND: i32 = 2;
    // E2BIG / ENOMEM (execute_cmd.c:6156): the only errnos the C code
    // routes to file_error before the sample check. The values are the
    // unix ones and MSVC's CRT agrees on both. Windows surfaces the
    // E2BIG condition as ERROR_FILENAME_EXCED_RANGE (206): an oversize
    // lpCommandLine fails CreateProcess with that code, and the
    // generic strerror table renders 206 "File name too long" — right
    // for path opens, wrong here (niubash#993 S4).
    const OS_ERROR_ARG_LIST_TOO_LONG: i32 = 7;
    const OS_ERROR_NOT_ENOUGH_MEMORY: i32 = 12;
    const OS_ERROR_FILENAME_EXCED_RANGE: i32 = 206;
    let enoent = error.raw_os_error() == Some(OS_ERROR_FILE_NOT_FOUND);
    let e2big = matches!(
        error.raw_os_error(),
        Some(OS_ERROR_ARG_LIST_TOO_LONG) | Some(OS_ERROR_FILENAME_EXCED_RANGE)
    );
    let sample_preempted = e2big || error.raw_os_error() == Some(OS_ERROR_NOT_ENOUGH_MEMORY);
    // GNU file_error(command) (execute_cmd.c:6159) prints the E2BIG
    // strerror — "Argument list too long" — where the generic table
    // would render the Win32 surface of it as "File name too long".
    let message = if e2big {
        "Argument list too long".to_string()
    } else {
        crate::posix_errors::message(error).to_string()
    };
    // The probes below must stat the file the CHILD tried to exec:
    // children are born in the session cwd (G-02), so a relative program
    // (a hash-recorded spelling, rubash#2696, or a `hash -p` pathname)
    // anchors there — probing it against the process cwd stats a
    // different file and misclassifies a missing recorded target as
    // a bad interpreter.
    let probe = if program.is_absolute() {
        program.to_path_buf()
    } else {
        cwd.join(program)
    };
    let metadata = std::fs::metadata(&probe).ok();
    let executable = metadata
        .as_ref()
        .is_some_and(|meta| meta.is_file() && file_has_exec_bit(meta));
    if executable {
        if !sample_preempted {
            if let Ok(sample) = std::fs::read(&probe) {
                if sample.len() >= 2 && sample[0] == b'#' && sample[1] == b'!' {
                    let line_end = sample
                        .iter()
                        .position(|&byte| byte == b'\n')
                        .unwrap_or(sample.len());
                    let line = String::from_utf8_lossy(&sample[2..line_end]);
                    // GNU getinterp (execute_cmd.c) terminates the interpreter
                    // name at a blank or tab only — a CR stays part of the
                    // name (and is displayed as ^M below), so do not split on
                    // the full whitespace class here.
                    let interp = line.split([' ', '\t']).next().unwrap_or_default();
                    if !interp.is_empty() {
                        // GNU getinterp + sys_error (execute_cmd.c:6170-6184):
                        // a trailing CR in the interpreter name is displayed
                        // as ^M (`#!/bin/sh\r` -> "/bin/sh^M"). sys_error
                        // appends the ACTUAL errno text, so an EACCES
                        // interpreter reads "bad interpreter: Permission
                        // denied", not the ENOENT wording.
                        let interp = match interp.strip_suffix('\r') {
                            Some(stem) => format!("{stem}^M"),
                            None => interp.to_string(),
                        };
                        return (
                            format!(
                                "{interp}: bad interpreter: {}",
                                crate::posix_errors::message(error)
                            ),
                            EX_NOEXEC,
                            true,
                        );
                    }
                }
            }
        }
        if enoent {
            // An executable file the kernel cannot load at all (missing
            // PT_INTERP loader): execute_cmd.c:6193 internal_error.
            return (
                "cannot execute: required file not found".to_string(),
                EX_NOTFOUND,
                false,
            );
        }
        return (message.clone(), EX_NOEXEC, false);
    }
    (message, if enoent { EX_NOTFOUND } else { EX_NOEXEC }, false)
}

/// Write byte slices to fd 2, ignoring errors (GNU ignores the failed
/// fprintf). Async-signal-safe: raw `write(2)` in a loop, no
/// allocation — the only output path a post-fork child may use.
#[cfg(unix)]
unsafe fn write_stderr_parts(parts: &[&[u8]]) {
    for part in parts {
        let mut offset = 0;
        while offset < part.len() {
            let written = unsafe {
                libc::write(
                    libc::STDERR_FILENO,
                    part[offset..].as_ptr() as *const libc::c_void,
                    part.len() - offset,
                )
            };
            if written < 0 {
                if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                return;
            }
            if written == 0 {
                return;
            }
            offset += written as usize;
        }
    }
}

/// The forked half of [`Executor::spawn_async_direct`] (rubash#2925).
/// Runs in the child between fork and execve: async-signal-safe calls
/// only, no allocation, no locks, no Rust heap access beyond reading
/// the pre-built parent values passed in. Every path ends in `_exit`
/// — the child must never fall through to parent code. The stdio
/// setup precedes the signal reset on purpose: the parent's kill has
/// the whole pre-exec window (fork, chdir, stdio, fd close, the
/// ~65-signal restore loop) to land before the ignore installs, which
/// is what makes `kill -INT $!` report 130 instead of 0.
#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
pub(super) unsafe fn raw_fork_async_child(
    exec_c: &std::ffi::CString,
    argv_p: *const *const libc::c_char,
    env_p: *const *const libc::c_char,
    cwd_c: &std::ffi::CString,
    anchor_fd: Option<libc::c_int>,
    stdio_fd: [Option<libc::c_int>; 3],
    stdio_null: [bool; 3],
    max_fd: libc::c_int,
    monitor: bool,
    fail_prefix_c: &std::ffi::CString,
    fail_enoent_c: &std::ffi::CString,
    enoent_status: i32,
    limit_pairs: &[(char, u64, u64)],
) -> ! {
    // rubash#3420: seat the child in the session cwd. GNU's child
    // inherits the process cwd across fork (execute_cmd.c:5771
    // execute_disk_command forks via make_child with no chdir in the
    // child), so the session cwd's INODE is the seat — the anchor fd
    // names it. fchdir the anchor first: it wins over a ghost path
    // recreated at the same spelling, exactly as stamp_spawn_cwd's
    // two-state rule. The path spelling is the fallback for the
    // no-anchor case and for a failed fchdir. Only when both fail is
    // the diagnostic printed and the job exited 1 — the failure mode
    // stays rubash-specific, it just no longer fires for a deleted
    // cwd whose inode the session still holds.
    let seated = match anchor_fd {
        Some(fd) => (unsafe { libc::fchdir(fd) }) == 0,
        None => false,
    };
    if !seated && unsafe { libc::chdir(cwd_c.as_ptr()) } != 0 {
        let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        unsafe {
            write_stderr_parts(&[
                fail_prefix_c.as_bytes(),
                b"chdir: ",
                cwd_c.as_bytes(),
                b": ",
                crate::posix_errors::os_error_message(code).as_bytes(),
                b"\n",
            ]);
            libc::_exit(1);
        }
    }
    for target in 0..3 {
        if stdio_null[target] {
            let fd = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_RDWR) };
            if fd >= 0 {
                unsafe {
                    libc::dup2(fd, target as libc::c_int);
                    if fd > 2 {
                        libc::close(fd);
                    }
                }
            }
        } else if let Some(source) = stdio_fd[target] {
            unsafe { libc::dup2(source, target as libc::c_int) };
        }
    }
    // GNU close_fd_bitmap: nothing above fd 2 survives into the exec.
    for fd in 3..=max_fd {
        unsafe { libc::close(fd) };
    }
    // rubash#2925: align the child's fork-to-ignore latency with GNU's
    // measured ~2 ms (strace 2026-11-07: GNU's child installs
    // SIGINT->IGN at +1.98 ms, its parent's kill lands at +0.37 ms).
    // Rubash's parent dispatch (`p=$!` + `kill`, ~1.0-1.5 ms idle) is
    // ~4x GNU's, while the raw-fork child reaches the ignore in ~0.3 ms
    // — without this pause the parent loses the race 8/10 and the job
    // survives (`w=0`). The pause puts the install at ~5.3 ms, giving
    // the parent GNU's ~1.6 ms margin plus headroom for its dispatch
    // tail under load (the parent's dispatch stretches past 3 ms when
    // this 2-core VM is saturated — a 3 ms pause still lost 1/20 at
    // load ~7 and the pin's 5-run vote failed once at load ~9, while
    // GNU itself went 18/20 at load ~7: the race is load-dependent in
    // both shells, and the pin votes over 5 runs for that reason).
    // Cost: +5 ms per direct async spawn (100-spawn loop: 499 ms with
    // no pause, 695 ms with a 3 ms pause; the 5 ms loop number is in
    // the REPORT) — background spawns are not the hot path (Pareto: the
    // Top-4 foreground shapes are 72.5% of executions).
    unsafe {
        let delay = libc::timespec {
            tv_sec: 0,
            tv_nsec: 5_000_000,
        };
        libc::nanosleep(&delay, std::ptr::null_mut());
    }
    let pre_exec: std::io::Result<()> = if monitor {
        crate::signals::child_pre_exec_reset_grouped()
    } else {
        crate::signals::child_pre_exec_reset_async()
    };
    if let Err(error) = pre_exec {
        let code = error.raw_os_error().unwrap_or(0);
        unsafe {
            write_stderr_parts(&[
                fail_prefix_c.as_bytes(),
                b"cannot set signal dispositions: ",
                crate::posix_errors::os_error_message(code).as_bytes(),
                b"\n",
            ]);
            libc::_exit(126);
        }
    }
    // rubash#3219: take the spawning region's recorded ulimit pairs
    // (computed parent-side from the emulated-limit cells; the
    // virtualized set moved only the parent process's soft side, so
    // the hard side must land here). Empty slice — the common
    // no-region spawn — is a no-op.
    crate::builtins::ulimit::apply_emulated_limits_in_child(limit_pairs);
    unsafe { libc::execve(exec_c.as_ptr(), argv_p, env_p) };
    // execve failed (TOCTOU — the gate resolved the program moments
    // earlier): diagnose per the spawn classifier and exit.
    let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
    if errno == libc::ENOENT {
        unsafe {
            write_stderr_parts(&[fail_enoent_c.as_bytes()]);
            libc::_exit(enoent_status);
        }
    }
    unsafe {
        write_stderr_parts(&[
            fail_prefix_c.as_bytes(),
            crate::posix_errors::os_error_message(errno).as_bytes(),
            b"\n",
        ]);
        libc::_exit(126);
    }
}

/// GNU executable_file (execute_cmd.c / findcmd.c file_status FS_EXECABLE):
/// any execute permission bit set. Non-unix hosts have no mode bits; an
/// existing regular file counts as executable there.
pub(super) fn file_has_exec_bit(metadata: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        true
    }
}

/// The binary-file gate itself is `crate::script_driver::check_binary_file`
/// (general.c:718-741) — one shared implementation for the script-entry
/// and external-command gates (redundancy R9: the two copies were
/// byte-identical logic and could only drift apart).

#[derive(Default)]
pub(super) struct EnvCommandConfig {
    pub(super) ignore_environment: bool,
    pub(super) null_terminated: bool,
    pub(super) debug: bool,
    pub(super) unset_names: Vec<String>,
    // Kept in argument order: coreutils env applies its NAME=value
    // operands in order (later operands supersede in place), and the
    // composed environment's print order exposes it (rubash#1806).
    pub(super) assignments: Vec<(String, String)>,
    pub(super) file: Option<String>,
    pub(super) chdir: Option<String>,
    pub(super) argv0: Option<String>,
    pub(super) command: Vec<String>,
}

pub(super) fn parse_env_assignment_arg(arg: &str) -> Option<(String, String)> {
    let (name, value) = arg.split_once('=')?;
    (!name.is_empty()).then(|| (name.to_string(), value.to_string()))
}

pub(super) fn long_option_value(arg: &str, long_prefix: &str) -> Option<String> {
    if let Some(value) = arg.strip_prefix(long_prefix) {
        return Some(value.to_string());
    }
    None
}

/// Insert into an ordered environment composition with GNU
/// add_or_supercede semantics (variables.c): an existing name is
/// replaced in place, a new name is appended (rubash#1806).
pub(super) fn ordered_env_insert(entries: &mut Vec<(String, String)>, name: String, value: String) {
    if let Some(slot) = entries.iter_mut().find(|(existing, _)| *existing == name) {
        slot.1 = value;
    } else {
        entries.push((name, value));
    }
}

pub(super) fn ordered_env_contains(entries: &[(String, String)], name: &str) -> bool {
    entries.iter().any(|(existing, _)| existing == name)
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn ordered_env_get<'a>(
    entries: &'a [(String, String)],
    name: &str,
) -> Option<&'a String> {
    entries
        .iter()
        .find(|(existing, _)| existing == name)
        .map(|(_, value)| value)
}

pub(super) fn ordered_env_remove(entries: &mut Vec<(String, String)>, name: &str) {
    entries.retain(|(existing, _)| existing != name);
}

pub(super) fn apply_env_command_environment(
    process: &mut Command,
    program: &std::path::Path,
    env_vars: &[(String, String)],
    inherit_required_windows: bool,
) {
    process.env_clear();
    let env_map: HashMap<String, String> = env_vars.iter().cloned().collect();
    #[cfg(windows)]
    let convert_native = crate::executor::path::external_child_uses_native_env(program, &env_map);
    #[cfg(not(windows))]
    let _ = program;
    for (name, value) in env_vars {
        if is_valid_process_env(name, value) {
            let value: std::ffi::OsString = if cfg!(windows) && name.eq_ignore_ascii_case("PATH") {
                shell_path_to_process(value, &env_map).into()
            } else if cfg!(windows) && name == "TMPDIR" {
                // Same child-boundary contract as child_env_value
                // (unixwin/niubash#162): exported TMPDIR crosses in
                // Windows-native forward-slash form, never the slash-drive
                // `/c/...` display form that foreign children (Bun-compiled
                // executables) resolve drive-relative and fail on.
                shell_path_to_windows(value, &env_map)
                    .to_string_lossy()
                    .replace('\\', "/")
                    .into()
            } else {
                // Never leak the U+E000 pair into the child's environment
                // block (rubash#141 contract, same as child_env_value /
                // the argv boundary). Windows decodes marker pairs to
                // byte chars and then takes the #4064 native-child path
                // conversion when the child is a native program; Unix
                // decodes pairs directly to raw OS bytes instead of
                // widening `0xFF` to `U+00FF` (`0xC3 0xBF`, rubash#3965).
                #[cfg(windows)]
                {
                    let decoded =
                        crate::executor::substitution_metadata::decode_raw_byte_markers_to_byte_chars(
                            value,
                        );
                    if convert_native {
                        crate::executor::path::external_env_value(name, &decoded, &env_map).into()
                    } else {
                        decoded.into()
                    }
                }
                #[cfg(not(windows))]
                crate::executor::substitution_metadata::env_value_to_os_string(value)
            };
            process.env(name, value);
        }
    }
    if inherit_required_windows {
        apply_required_windows_child_environment(process, &env_map);
    }
}

#[cfg(windows)]
pub(super) fn materialize_required_windows_env<S: BuildHasher>(
    env_vars: &mut Vec<(String, String)>,
    shell_env_vars: &HashMap<String, String, S>,
    ignore_environment: bool,
) {
    if ignore_environment {
        return;
    }

    for name in ["SystemRoot", "WINDIR", "ComSpec"] {
        if ordered_env_contains(env_vars, name) {
            continue;
        }
        if let Some(value) = shell_env_vars
            .get(name)
            .cloned()
            .or_else(|| crate::executor::session_env::active_session_env_var(name))
        {
            ordered_env_insert(env_vars, name.to_string(), value);
        }
    }

    let home = ordered_env_get(env_vars, "USERPROFILE")
        .cloned()
        .or_else(|| shell_env_vars.get("USERPROFILE").cloned())
        .or_else(|| crate::executor::session_env::active_session_env_var("USERPROFILE"))
        .or_else(|| {
            ordered_env_get(env_vars, "HOME")
                .or_else(|| shell_env_vars.get("HOME"))
                .map(|value| {
                    shell_path_to_windows(value, shell_env_vars)
                        .to_string_lossy()
                        .into_owned()
                })
        });
    let Some(home) = home.filter(|value| !value.trim().is_empty() && !value.contains('\0')) else {
        return;
    };

    let native_home = home.replace('/', "\\");
    if !ordered_env_contains(env_vars, "USERPROFILE") {
        ordered_env_insert(env_vars, "USERPROFILE".to_string(), native_home.clone());
    }
    if !ordered_env_contains(env_vars, "HOME") {
        ordered_env_insert(env_vars, "HOME".to_string(), native_home.clone());
    }
    if let Some((drive, path)) = windows_drive_and_home_path(&native_home) {
        if !ordered_env_contains(env_vars, "HOMEDRIVE") {
            ordered_env_insert(env_vars, "HOMEDRIVE".to_string(), drive);
        }
        if !ordered_env_contains(env_vars, "HOMEPATH") {
            ordered_env_insert(env_vars, "HOMEPATH".to_string(), path);
        }
    }
    let base = native_home.trim_end_matches('\\');
    if !ordered_env_contains(env_vars, "APPDATA") {
        ordered_env_insert(
            env_vars,
            "APPDATA".to_string(),
            format!("{base}\\AppData\\Roaming"),
        );
    }
    if !ordered_env_contains(env_vars, "LOCALAPPDATA") {
        ordered_env_insert(
            env_vars,
            "LOCALAPPDATA".to_string(),
            format!("{base}\\AppData\\Local"),
        );
    }
}

#[cfg(not(windows))]
pub(super) fn materialize_required_windows_env<S: BuildHasher>(
    _env_vars: &mut Vec<(String, String)>,
    _shell_env_vars: &HashMap<String, String, S>,
    _ignore_environment: bool,
) {
}

#[cfg(windows)]
pub(super) fn windows_drive_and_home_path(path: &str) -> Option<(String, String)> {
    let bytes = path.as_bytes();
    if bytes.len() < 3 || bytes[1] != b':' || !bytes[0].is_ascii_alphabetic() {
        return None;
    }
    let drive = path[..2].to_string();
    let rest = path[2..].trim_start_matches(['\\', '/']);
    Some((drive, format!("\\{}", rest.replace('/', "\\"))))
}

pub(super) fn is_exec_format_error(error: &io::Error) -> bool {
    #[cfg(unix)]
    {
        error.raw_os_error() == Some(8)
    }

    #[cfg(not(unix))]
    {
        let _ = error;
        false
    }
}

/// Whether execve(2) would refuse `program` with ENOEXEC: a regular
/// file whose first bytes are neither a `#!` interpreter line nor a
/// structurally valid native ELF image (the only two formats the kernel
/// takes directly on modern Linux). Directories and unreadable files are
/// left to the normal spawn-error classification.
#[cfg(unix)]
pub(in crate::executor) fn is_enoexec_candidate(program: &std::path::Path) -> bool {
    if !std::fs::metadata(program).is_ok_and(|meta| meta.is_file()) {
        return false;
    }
    // The ENOEXEC shell-script fallback (execute_cmd.c:6139-6233
    // shell_execve) is only reached when execve actually fails with
    // ENOEXEC. A file without any execute bit fails earlier with
    // EACCES, and GNU reports it as Permission denied / exit 126
    // (findcmd.c:591/695 keep such files out of the runnable set the
    // same way). Without this gate a non-executable text file was run
    // as a script with status 0 (rubash#1459).
    if !crate::executor::path::is_executable_file(program) {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(program) else {
        return false;
    };
    let mut head = [0u8; crate::executor::path::MACHO_SNIFF_BYTES];
    let read = crate::executor::path::read_exec_sniff_head(&mut file, &mut head);
    let head = &head[..read];
    // execute_cmd.c:6126 shell_execve takes whatever the local kernel
    // loads: a binary format is an ENOEXEC candidate exactly on the
    // platforms whose kernel refuses it.
    //   - ELF: native only where execve(2) accepts it. Darwin's kernel
    //     refuses ELF with ENOEXEC like any other non-Mach-O file, so
    //     an ELF operand on macOS MUST stay a candidate — the
    //     classification then refuses it through check_binary_file
    //     ("cannot execute binary file", 126) instead of libc's silent
    //     /bin/sh substitution running its bytes as a script
    //     (`./x: line 1: ELFgarbage: command not found`, rc 127).
    //     On Linux the structural validator must match the kernel's
    //     binfmt_elf header checks: a truncated header, bad
    //     EI_CLASS/EI_DATA/EI_VERSION, or non-executable e_type (ET_REL)
    //     is refused by execve and therefore remains an ENOEXEC candidate
    //     here too (rubash#3605). GNU shell_execve's post-refusal
    //     check_binary_file then rejects the `\x7fELF` prefix with 126
    //     (execute_cmd.c:6228-6232, general.c:745-746); only a valid
    //     ET_EXEC/ET_DYN header is excluded as directly executable.
    //   - Mach-O (rubash#3510 rework): a native binary the Darwin
    //     kernel execs directly, so on macOS it is not an ENOEXEC
    //     candidate. On Linux the kernel refuses it with ENOEXEC, so
    //     it stays a candidate there and GNU's post-ENOEXEC binary
    //     refusal (126) is preserved — an ungated exclusion would have
    //     flipped a Mach-O file on Linux from GNU's 126 to the glibc
    //     /bin/sh fallback's 127.
    //   - (MZ stays a candidate here on every platform: on unix the
    //     kernel refuses a PE image with ENOEXEC.)
    !head.starts_with(b"#!")
        && !(cfg!(not(target_vendor = "apple")) && crate::executor::path::is_elf_binary_magic(head))
        && !(cfg!(target_os = "macos") && crate::executor::path::is_macho_binary_magic(head))
}

/// GNU general.c:843 absolute_program: a name containing `/` (or `\` on a
/// MSYS-like host). Such a name is never PATH-searched (findcmd.c:385-386
/// search_for_command), so its failure text is classified by the execve
/// result, not by the PATH miss: execute_cmd.c:6126-6159 shell_execve —
/// ENOENT ("No such file or directory", 127), ENOTDIR ("Not a
/// directory", 126, when a path component is a regular file), a
/// directory (EISDIR text, 126), an unexecutable file ("Permission
/// denied", 126). Returns None for
/// slash-free names, which keep the "command not found" PATH wording
/// (execute_cmd.c:5910 notfound_str).
pub(crate) fn slash_command_execve_error_message<S: BuildHasher>(
    name: &str,
    env_vars: &HashMap<String, String, S>,
) -> Option<(&'static str, i32)> {
    // Mirror path.rs has_path_separator (general.c:843 absolute_program):
    // the backslash is a separator only on Windows/MSYS hosts; on unix
    // `a\b` is an ordinary name that goes through the PATH search and
    // earns "command not found", not the execve classification
    // (rubash#1482).
    // The classification probes the real file: fold the stored E400
    // pair to the raw char first, or an existing non-executable file
    // stats as missing and earns 127 instead of GNU's 126
    // (rubash#3076).
    let folded_name = crate::executor::substitution_metadata::fold_literal_char_escapes(name);
    let name = folded_name.as_str();
    let has_separator = if cfg!(windows) {
        name.contains('/') || name.contains('\\')
    } else {
        name.contains('/')
    };
    if !has_separator {
        return None;
    }
    let candidate = crate::executor::path::shell_path_to_windows(name, env_vars);
    let (metadata, probe_error) = match std::fs::metadata(&candidate) {
        Ok(metadata) => (Some(metadata), None),
        Err(_) => match std::fs::metadata(name) {
            Ok(metadata) => (Some(metadata), None),
            Err(error) => (None, Some(error)),
        },
    };
    match metadata {
        None => {
            // The metadata probe must not flatten every failure into
            // ENOENT: when a path COMPONENT is a regular file, stat
            // fails ENOTDIR and GNU's classification (the execve errno
            // via file_error, execute_cmd.c:6126-6159) is
            // "Not a directory" with 126, not 127 (`zz/x` with `zz` a
            // plain file, rubash#3182). The kind comparison is the
            // portable form of the errno test: std maps ENOTDIR to
            // NotADirectory on unix, and the shared code must not
            // name the unix-only libc crate (Windows E0433).
            if probe_error.is_some_and(|error| error.kind() == std::io::ErrorKind::NotADirectory) {
                Some(("Not a directory", 126))
            } else {
                Some(("No such file or directory", 127))
            }
        }
        Some(metadata) if metadata.is_dir() => Some(("Is a directory", 126)),
        Some(_) => Some(("Permission denied", 126)),
    }
}
