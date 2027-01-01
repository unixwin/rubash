use super::*;

/// rubash#1475: the fatal set, SIGSEGV and SIGBUS. Both are caught
/// by the Rust runtime before main() — its stack-overflow guard
/// installs a handler for them (visible in /proc/self/status SigCgt
/// on every rubash process) — and that handler RETURNS for a signal
/// that was SENT rather than faulted, so an untrapped `kill -SEGV
/// $$`, whether from this shell's own kill builtin (a real raise(2)
/// on unix) or from any other process, was silently swallowed and
/// the shell ran on. GNU runs both at SIG_DFL in a script shell
/// (sig.c initialize_signals never catches them), so an untrapped
/// delivery kills the shell and a trapped one runs its trap.
/// signal_hook cannot serve the pair: its handler is a signo queue
/// writer with no siginfo, and returning from a handler for a
/// synchronous fault re-executes the faulting instruction forever.
///
/// rubash#1511 adds SIGILL and SIGFPE to the set: signal-hook's
/// registry flatly refuses to register them (it panics with
/// "Attempted to register forbidden signal"), so the managed
/// backend cannot route them either. They share the synchronous-
/// fault nature that demands the si_code split below — a SENT
/// delivery gets shell semantics, a genuine fault chains — so they
/// ride this backend rather than the signo queue.
/// The custom handler below splits arrivals on siginfo.si_code:
///   - si_code <= 0 (SI_USER / SI_TKILL / SI_QUEUE / ...): the
///     signal was SENT. With a trap armed, count it for the boundary
///     dispatcher (drained through drain_fatal into the same
///     Vec<i32> as the managed set); with `trap ''`, drop it;
///     untrapped, restore SIG_DFL and re-raise so the process dies
///     BY the signal on the spot, exactly as a default disposition.
///   - si_code > 0: a hardware fault (SEGV_MAPERR, BUS_ADRALN...).
///     Chain to the disposition saved at install time — in practice
///     the runtime's overflow handler — so stack-overflow detection
///     and genuine-fault death keep working byte for byte.
const FATAL: [i32; 4] = [libc::SIGSEGV, libc::SIGBUS, libc::SIGILL, libc::SIGFPE];

/// Queued SENT deliveries per fatal signal (handler increments,
/// drain_fatal swaps out; a plain atomic add is async-signal-safe).
static FATAL_PENDING: [AtomicU64; 4] = [
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
];

/// Trap routing for SENT deliveries, per fatal signal:
/// 0 = Default (die), 1 = Ignore (drop), 2 = Handler (queue).
/// Mirrored from the trap table by reconcile_fatal.
pub(super) static FATAL_STATE: [AtomicU64; 4] = [
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
];

/// Dispositions saved when the fatal handler was installed — the
/// hardware-fault chain targets. Written once inside
/// capture_entry_and_policy's Once before the handler is installed;
/// the Once's happens-before edge covers the handler's later reads.
pub(super) static FATAL_PREV_HANDLER: [AtomicU64; 4] = [
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
];
static FATAL_PREV_FLAGS: [AtomicU64; 4] = [
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
];

pub(super) fn fatal_index(sig: i32) -> Option<usize> {
    FATAL.iter().position(|&f| f == sig)
}

extern "C" fn fatal_signal_handler(
    sig: i32,
    info: *mut libc::siginfo_t,
    context: *mut libc::c_void,
) {
    let Some(index) = fatal_index(sig) else {
        return;
    };
    let si_code = if info.is_null() {
        0
    } else {
        unsafe { (*info).si_code }
    };
    if si_code > 0 {
        // Hardware fault: chain to the saved disposition.
        let prev = FATAL_PREV_HANDLER[index].load(Ordering::Relaxed) as usize;
        match prev {
            libc::SIG_IGN => return,
            libc::SIG_DFL => {
                set_kernel_handler(sig, libc::SIG_DFL);
                unsafe { libc::raise(sig) };
                return;
            }
            _ => {}
        }
        let prev_flags = FATAL_PREV_FLAGS[index].load(Ordering::Relaxed) as i32;
        // SAFETY: prev is the handler address the process had
        // installed for this signal at startup (the Rust runtime's
        // overflow guard); invoking it with the delivery's own
        // arguments is exactly what the kernel would have done.
        unsafe {
            if prev_flags & libc::SA_SIGINFO != 0 {
                let handler: extern "C" fn(i32, *mut libc::siginfo_t, *mut libc::c_void) =
                    std::mem::transmute(prev);
                handler(sig, info, context);
            } else {
                let handler: extern "C" fn(i32) = std::mem::transmute(prev);
                handler(sig);
            }
        }
        return;
    }
    // Sent by kill/tgkill/raise/sigqueue: shell semantics apply.
    match FATAL_STATE[index].load(Ordering::Relaxed) {
        2 => {
            FATAL_PENDING[index].fetch_add(1, Ordering::Relaxed);
        }
        1 => {}
        _ => {
            set_kernel_handler(sig, libc::SIG_DFL);
            unsafe { libc::raise(sig) };
        }
    }
}

/// Install the fatal-set handler, saving the current dispositions
/// as the hardware-fault chain targets. Called from
/// capture_entry_and_policy's Once, before any trap can exist, so
/// both signals start at Default routing (an untrapped sent delivery
/// dies). A signal that is SIG_IGN at this point (entry-ignored, or
/// on a platform whose runtime ignores it) starts at Ignore routing
/// and reconcile_fatal never arms it — POSIX hard-ignore.
fn install_fatal_handlers() {
    for (index, &sig) in FATAL.iter().enumerate() {
        let mut current: libc::sigaction = unsafe { std::mem::zeroed() };
        unsafe { libc::sigaction(sig, std::ptr::null(), &mut current) };
        FATAL_PREV_HANDLER[index].store(current.sa_sigaction as u64, Ordering::Relaxed);
        FATAL_PREV_FLAGS[index].store(current.sa_flags as i64 as u64, Ordering::Relaxed);
        if current.sa_sigaction == libc::SIG_IGN {
            FATAL_STATE[index].store(1, Ordering::Relaxed);
        }
        let action = libc::sigaction {
            sa_sigaction: fatal_signal_handler as *const () as usize,
            sa_flags: libc::SA_SIGINFO,
            sa_mask: unsafe { std::mem::zeroed() },
            #[cfg(any(target_os = "linux", target_os = "android"))]
            sa_restorer: None,
        };
        unsafe { libc::sigaction(sig, &action, std::ptr::null_mut()) };
    }
}

/// Drain the fatal set's queued SENT deliveries (take_all_signals
/// merges them with the managed drain).
pub(in crate::signals) fn drain_fatal() -> Vec<i32> {
    let mut signals = Vec::new();
    for (index, &sig) in FATAL.iter().enumerate() {
        let count = FATAL_PENDING[index].swap(0, Ordering::Relaxed);
        for _ in 0..count {
            signals.push(sig);
        }
    }
    signals
}

pub(in crate::signals) fn fatal_pending_any() -> bool {
    FATAL_PENDING
        .iter()
        .any(|count| count.load(Ordering::Relaxed) > 0)
}

/// True when every fatal signal sits at Default routing, so the
/// boundary reconcile's fast path may skip the trap-table walk.
pub(in crate::signals) fn fatal_at_default() -> bool {
    FATAL_STATE
        .iter()
        .all(|state| state.load(Ordering::Relaxed) == 0)
}

/// Mirror the trap table's wishes for the fatal set (the managed
/// reconcile's Disposition mapping): Handler queues sent deliveries
/// for the boundary dispatcher, Ignore drops them, Default restores
/// die-on-delivery. Entry-ignored signals stay pinned at Ignore.
pub(in crate::signals) fn reconcile_fatal(dispositions: &[(i32, Disposition)]) {
    for &(sig, want) in dispositions {
        let Some(index) = fatal_index(sig) else {
            continue;
        };
        if FATAL_PREV_HANDLER[index].load(Ordering::Relaxed) as usize == libc::SIG_IGN {
            continue;
        }
        let target = match want {
            Disposition::Handler => 2u64,
            Disposition::Ignore => 1u64,
            Disposition::Default => 0u64,
        };
        FATAL_STATE[index].store(target, Ordering::Relaxed);
    }
}

/// rubash#1250: foreground-builtin SIGINT hold. While set, the
/// reconcile above refuses to route SIGINT back to Default, so a
/// builtin wait's temporary mailbox routing survives the per-slice
/// reconciles from observe_signals_while_blocked. Single-threaded
/// executor: no concurrent trap-table mutation can interleave, and
/// the hold only ever arms when SIGINT is untrapped (a trapped
/// signal keeps its handler and never reaches the hold).
pub(super) static FG_INT_HOLD: AtomicBool = AtomicBool::new(false);

/// rubash#1824: the steady state the live hold found on entry,
/// recorded by the FIRST holder only (a nested hold finds the
/// outer hold's Handler routing and must not overwrite the
/// record). The release restores this state instead of always
/// routing back to Default: since the rubash#1662 interactive
/// pin, an interactive shell's untrapped SIGINT already sits at
/// the mailbox Handler when a foreground wait begins, and
/// flipping it to Default on release would reopen the unpinned
/// window the pin closed until the next boundary reconcile.
pub(super) static FG_INT_WAS_DEFAULT: AtomicBool = AtomicBool::new(true);

fn sigint_at_default() -> bool {
    // sigaction(null) query, same probe as the entry-ignored
    // snapshot: only SIG_DFL counts as the Default steady state.
    let mut current: libc::sigaction = unsafe { std::mem::zeroed() };
    if unsafe { libc::sigaction(libc::SIGINT, std::ptr::null(), &mut current) } != 0 {
        return false;
    }
    current.sa_sigaction == libc::SIG_DFL
}

/// Route untrapped SIGINT to the mailbox handler and hold it there.
/// Deliveries become observable pending entries (aborted as 128+SIGINT
/// by the waiter's slice loop) instead of DFL deaths.
pub(in crate::signals) fn hold_fg_sigint() {
    // rubash#4463 round 2: mirror of the release_fg_sigint guard
    // below -- the hold mutates the same verdict_epoch inputs
    // (FG_INT_HOLD, FG_INT_WAS_DEFAULT, and DISPOSITION_STATE via
    // reconcile), so it serializes on the same lock.
    let _process_state = crate::executor::local_helpers::acquire_process_state();
    if !FG_INT_HOLD.swap(true, Ordering::SeqCst) {
        FG_INT_WAS_DEFAULT.store(sigint_at_default(), Ordering::SeqCst);
    }
    reconcile(&[(libc::SIGINT, Disposition::Handler)]);
}

/// Release the hold: clear the flag first so the recorded wish
/// applies, then restore the steady state the hold found
/// (rubash#1824) — Default when the wait started from SIG_DFL,
/// Handler when the rubash#1662 pin had already routed SIGINT
/// to the mailbox.
pub(in crate::signals) fn release_fg_sigint() {
    // rubash#4463 round 2: serialize against in-flight reconcile
    // publications. This fn mutates three verdict_epoch inputs
    // (FG_INT_HOLD, FG_INT_WAS_DEFAULT, and DISPOSITION_STATE via
    // the reconcile below), and its callers (executor foreground
    // guard Drops) hold no lock: unlocked, a release landing
    // between a sibling session's reconcile and its
    // record_reconciled live epoch re-read would be certified
    // under that session's gate key, leaving SIGINT at Default
    // against its Handler wish until the next trap write. The
    // lock is reentrant per-thread (local_helpers), so a Drop
    // running under a caller's lock cannot deadlock.
    let _process_state = crate::executor::local_helpers::acquire_process_state();
    FG_INT_HOLD.store(false, Ordering::SeqCst);
    let target = if FG_INT_WAS_DEFAULT.load(Ordering::SeqCst) {
        Disposition::Default
    } else {
        Disposition::Handler
    };
    reconcile(&[(libc::SIGINT, target)]);
}

/// rubash#4630: release the foreground SIGINT hold AND unconditionally
/// drain any SIGINT that arrived in the kernel signal_hook mailbox between
/// the waiter's last poll and `reconcile` restoring SIG_DFL. Any non-SIGINT
/// signals drained alongside are re-queued onto SELF_SIGNALS so no other
/// signal is lost.
pub(in crate::signals) fn release_fg_sigint_and_take_pending() -> bool {
    release_fg_sigint();
    let drained = drain();
    let mut saw_sigint = false;
    let mut rest = Vec::new();
    for sig in drained {
        if sig == libc::SIGINT {
            saw_sigint = true;
        } else {
            rest.push(sig);
        }
    }
    if !rest.is_empty() {
        crate::signals::requeue_pending_signals(rest);
    }
    saw_sigint
}

static ENTRY_CAPTURED: std::sync::Once = std::sync::Once::new();

/// rubash#2084: whether the entry *policy* (SIGPIPE reset, SIGQUIT
/// ignore, fatal-handler install) is currently applied to this
/// process. Split from `ENTRY_CAPTURED`: the entry *facts*
/// (`ENTRY_IGNORED`) are birth facts, captured once — but the
/// policy installs are a session resource. The last root
/// executor's drop restores the pre-session dispositions and
/// clears this flag; the next root birth re-applies.
/// Re-application is consistent because `install_fatal_handlers`
/// re-reads the then-current dispositions as its chain targets.
static ENTRY_POLICY_APPLIED: AtomicBool = AtomicBool::new(false);

/// The fd-free part of startup (rubash#1027): capture entry
/// dispositions and apply the SIGQUIT policy ignore. Neither needs
/// the signal_hook self-pipe, so this runs at shell startup without
/// allocating the socketpair that used to sit on fds 3/4 of every
/// shell (and of every process listing /proc/$$/fd) for its whole
/// life. GNU has no self-pipe at all (sig.c handlers set flags), so
/// the pair must not exist before a trap actually needs the backend.
pub(in crate::signals) fn capture_entry_and_policy() {
    ENTRY_CAPTURED.call_once(|| {
        // Capture entry dispositions BEFORE changing anything:
        // signals ignored on entry must stay ignored (POSIX 2.11,
        // GNU sig.c:273). SIGPIPE is not recorded: rubash#1333 —
        // its entry disposition is unobservable (the Rust runtime
        // sets SIG_IGN before main() on every process, whatever
        // the parent did).
        for &sig in managed_signals() {
            if sig == libc::SIGPIPE {
                continue;
            }
            if current_disposition_is_ignored(sig) {
                ENTRY_IGNORED.fetch_or(bit(sig), Ordering::SeqCst);
            }
        }
    });
    apply_entry_policy();
}

fn apply_entry_policy() {
    if ENTRY_POLICY_APPLIED.swap(true, Ordering::SeqCst) {
        return;
    }
    // rubash#1333: SIGPIPE's entry disposition is unobservable —
    // the Rust runtime sets SIG_IGN before main() on every
    // process, whatever the parent did. GNU's script shell runs
    // with SIGPIPE at SIG_DFL (sig.c initialize_signals never
    // ignores it), so reset it: an untrapped delivery (self
    // `kill -PIPE`, EPIPE on a closed pipe) must kill the shell
    // with 141 and a PIPE trap must be installable. This
    // supersedes the rubash#440 rationale for keeping the runtime
    // ignore: write errors now surface as the signal, exactly as
    // under GNU. Applied here rather than in the capture so the
    // entry *facts* stay one-shot while the policy is restorable.
    set_kernel_handler(libc::SIGPIPE, libc::SIG_DFL);
    store_state(libc::SIGPIPE, 0);
    // sig.c:102 initialize_signals -> sig.c:333: every shell
    // ignores SIGQUIT (script shells do not die on ^\).
    if ENTRY_IGNORED.load(Ordering::Relaxed) & bit(libc::SIGQUIT) == 0
        && !current_disposition_is_ignored(libc::SIGQUIT)
    {
        set_kernel_handler(libc::SIGQUIT, libc::SIG_IGN);
    }
    store_state(libc::SIGQUIT, 1);
    // rubash#1475: replace the runtime's SIGSEGV/SIGBUS handlers
    // with the fatal-pair handler (see install_fatal_handlers).
    install_fatal_handlers();
}

/// rubash#2084: root-executor ownership of the process signal
/// policy, behind the one process-state critical section (the
/// same lock the reconcile slow path and the env mirror use), so
/// acquire/snapshot and release/restore are atomic against
/// disposition reconciles and env writes of concurrent sessions.
/// `(live root count, pre-policy snapshot)`.
// nested aggregate named by its use sites; an alias would only restate it
#[allow(clippy::type_complexity)]
static SESSION_POLICY: Mutex<(u64, Option<Vec<(i32, libc::sigaction)>>)> = Mutex::new((0, None));

fn current_sigaction(sig: i32) -> libc::sigaction {
    let mut current: libc::sigaction = unsafe { std::mem::zeroed() };
    // SAFETY: querying this process's own disposition; the
    // out-pointer is a valid stack slot.
    unsafe {
        libc::sigaction(sig, std::ptr::null(), &mut current);
    }
    current
}

/// Take a share of the process signal policy. The first share of
/// an era snapshots the full `sigaction` structs of every managed
/// signal and every fatal signal — taken before any policy of
/// this era is applied (the caller acquires before the mailbox
/// registration that applies it), so the snapshot is exactly the
/// dispositions the host had.
pub(in crate::signals) fn acquire_session_policy() {
    let _process_state = crate::executor::local_helpers::acquire_process_state();
    let mut slot = SESSION_POLICY.lock().unwrap_or_else(|e| e.into_inner());
    if slot.0 == 0 {
        let mut snapshot = Vec::new();
        for &sig in managed_signals() {
            snapshot.push((sig, current_sigaction(sig)));
        }
        for &sig in FATAL.iter() {
            snapshot.push((sig, current_sigaction(sig)));
        }
        slot.1 = Some(snapshot);
    }
    slot.0 += 1;
}

/// Drop one share; the last drop reinstalls the snapshot verbatim
/// and rewinds the recorded-state words to match it, so the host
/// process is exactly as it was before the session era (the #2084
/// evidence: a child spawned after an in-process Session inherited
/// an ignored SIGQUIT and showed `trap -- '' SIGQUIT`). A snapshot
/// handler that is neither SIG_DFL nor SIG_IGN records state 3
/// ("foreign"): it never equals a reconcile target, so a later
/// era's reconciles always re-apply, and the baseline-state fast
/// path stays honestly closed.
pub(in crate::signals) fn release_session_policy() {
    let _process_state = crate::executor::local_helpers::acquire_process_state();
    let mut slot = SESSION_POLICY.lock().unwrap_or_else(|e| e.into_inner());
    slot.0 = slot.0.saturating_sub(1);
    if slot.0 > 0 {
        return;
    }
    let Some(snapshot) = slot.1.take() else {
        return;
    };
    for (sig, action) in &snapshot {
        // SAFETY: reinstalling a disposition this process itself
        // queried earlier; `sig` is a managed or fatal signal.
        unsafe {
            libc::sigaction(*sig, action, std::ptr::null_mut());
        }
        if let Some(idx) = fatal_index(*sig) {
            FATAL_STATE[idx].store(
                if action.sa_sigaction == libc::SIG_IGN {
                    1
                } else {
                    0
                },
                Ordering::SeqCst,
            );
        } else {
            store_state(
                *sig,
                match action.sa_sigaction {
                    libc::SIG_DFL => 0,
                    libc::SIG_IGN => 1,
                    _ => 3,
                },
            );
            HANDLER_SET.fetch_and(!bit(*sig), Ordering::SeqCst);
        }
    }
    ENTRY_POLICY_APPLIED.store(false, Ordering::SeqCst);
}
