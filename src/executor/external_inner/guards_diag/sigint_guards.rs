use super::super::*;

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
    pub(in crate::executor::external_inner) armed: bool,
    /// rubash#2729: the record-only arm GNU installs for every
    /// non-job-controlled foreground wait (jobs.c:3088-3102
    /// wait_sigint_handler), including a non-interactive script
    /// shell's: a shell-addressed SIGINT during the wait is recorded
    /// (wait_sigint_received) and adjudicated by the job's outcome
    /// (jobs.c:4157-4163 child_caught_sigint, 4410ff cleanup) —
    /// never forwarded and never a mid-wait death.
    pub(in crate::executor::external_inner) script_recording: bool,
    /// Whether this arm installed the mailbox routing itself
    /// (hold_fg_sigint); Drop releases the hold only then — a
    /// trapped/ignored SIGINT arm changes no disposition, and
    /// releasing would flip the trap table's Handler back to the
    /// steady state mid-session.
    pub(in crate::executor::external_inner) held: bool,
    /// Kernel-SIGINT epoch snapshot taken when the wait starts
    /// (rubash#1990): the sliced wait forwards the interrupt to the
    /// child once the epoch moves past this value.
    pub(in crate::executor::external_inner) sigint_epoch_at_arm: u64,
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
            crate::executor::read_helpers::note_reaped_child_cpu(child);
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
pub(in crate::executor::external_inner) fn wait_fg_child_recording(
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
            crate::executor::read_helpers::note_reaped_child_cpu(child);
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
pub(in crate::executor::external_inner) fn wait_fg_child_sliced(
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
pub(in crate::executor::external_inner) fn forward_sigint_to_fg_child(child_pid: i32) {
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
pub(in crate::executor::external_inner) fn sigint_disposition_is_default() -> bool {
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
pub(in crate::executor::external_inner) fn sigint_disposition_is_ignored() -> bool {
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
    pub(in crate::executor::external_inner) armed: bool,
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
