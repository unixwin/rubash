//! Kernel signal-disposition capture, reconciliation, and fatal-signal routing.

#[cfg(unix)]
use std::hash::BuildHasher;

/// Signal numbers (1..=64) whose disposition was SIG_IGN when this
/// process started — GNU trap.c's original_signals snapshot, feeding
/// the trap table's hard-ignore seed (trap.rs seed_startup_traps,
/// rubash#1124). Probed once per process; empty on non-unix, where the
/// trap table is transported through the environment instead.
#[cfg(unix)]
pub(crate) fn entry_ignored_signal_numbers() -> Vec<i32> {
    let mask = kernel_signals::entry_ignored_mask_all();
    (1..=64)
        .filter(|sig| mask & (1u64 << (sig - 1)) != 0)
        .collect()
}

#[cfg(not(unix))]
pub(crate) fn entry_ignored_signal_numbers() -> Vec<i32> {
    Vec::new()
}

/// rubash#1882: the fd-free startup policy capture WITHOUT the mailbox
/// registration, for executor children that must not own a TERM mailbox
/// (coproc children — a blocked coprocess reader cannot consume a queued
/// TERM) but must still run under the shell's signal policy: entry
/// dispositions captured, SIGPIPE reset to SIG_DFL (#1333), SIGQUIT
/// policy applied. Off Unix there is no kernel-disposition capture to
/// run (the mailbox marker is the only registration artifact), so this
/// is a no-op there.
pub fn capture_entry_policy_without_mailbox() {
    #[cfg(unix)]
    kernel_signals::capture_entry_and_policy();
}

/// rubash#2084: root executors take a share of the process signal
/// policy at birth (see kernel_signals::acquire_session_policy); the
/// paired release restores the pre-session dispositions when the
/// last root executor of the era drops. Non-unix processes have no
/// kernel dispositions to scope: no-ops keep the executor call sites
/// platform-uniform.
pub fn session_dispositions_acquire() {
    #[cfg(unix)]
    kernel_signals::acquire_session_policy();
}

/// Pair of [`session_dispositions_acquire`].
pub fn session_dispositions_release() {
    #[cfg(unix)]
    kernel_signals::release_session_policy();
}

/// Real kernel signal backend (the unix half of the signal-delivery seam).
///
/// GNU model (rubash#226): a NON-INTERACTIVE script shell installs no handler
/// for a terminating signal until a `trap` names it. sig.c:102
/// initialize_signals -> sig.c:313 initialize_shell_signals: every shell sets
/// `SIGQUIT -> SIG_IGN` (sig.c:333), but initialize_terminating_signals --
/// which installs termsig_sighandler for the whole terminating set
/// (sig.c:127-260) -- runs only when `interactive` (sig.c:315-316) or when an
/// EXIT trap / `trap` display forces it (sig.c:226-229). Everything else
/// stays SIG_DFL, so the KERNEL kills a blocked script shell on delivery --
/// there is no unkillable state. The `trap` builtin then installs one
/// handler per named signal (trap.c trap_builtin -> sig.c:830
/// set_signal_handler with `act.sa_flags = 0`, sig.c:835 -- NO SA_RESTART:
/// the handler may interrupt blocking syscalls exactly like GNU's), `trap ''`
/// sets SIG_IGN (trap.def: ignore), and `trap -` restores the entry
/// disposition. Arrivals under an installed handler are queued (the
/// record-while-blocked contract, trap.c:537-543 set_trap_state) and
/// dispatched at command boundaries by trap_exec::run_pending_signal_traps.
/// The dispatch side is platform-shared: this backend and the Windows file
/// mailbox both surface as the same `Vec<i32>` from take_pending_signals.
///
/// Deliberately NOT registered:
/// - SIGCHLD: the reap-point dispatcher
///   (Executor::run_sigchld_trap_for_reaped_child) already fires the CHLD
///   trap exactly once per reaped child; a kernel SIGCHLD here would
///   double-fire it.
/// - SIGKILL is uncatchable by design.
///
/// The stop class (SIGTSTP/SIGTTIN/SIGTTOU) and SIGCONT ARE registered
/// (rubash#2344): GNU trap.c:838 set_signal installs trap_handler for
/// ANY trapped signal, the stop class included, and defers execution
/// to trap.c:328 run_pending_traps, so a trapped stop signal never
/// stops the shell. Registration only makes a signal ELIGIBLE for the
/// trap table's wishes: an untrapped stop signal's wish is Default, so
/// its disposition stays SIG_DFL and the kernel stop is unchanged; the
/// handler goes in only while a trap names the signal, and the
/// boundary dispatcher's stale-handler check drops a delivery that
/// raced a trap clear — so registration cannot turn an untrapped stop
/// into a spurious 128+N exit (the failure mode an earlier draft of
/// this comment feared from catching them unconditionally).
#[cfg(unix)]
pub(in crate::signals) mod kernel_signals;
#[cfg(unix)]
mod kernel_sigpipe;

/// The signals `kernel_signals` manages, paired with their trap-table
/// short name and the literal `__RUBASH_TRAP_SIG*` env key. Built once
/// (the realtime block's numbers and names are runtime values, so the
/// table cannot be a const) and reused by every per-command-boundary
/// reconcile, which never allocates a key string after init
/// (rubash#437: the boundary poll runs once or more per loop iteration).
/// Short names match both signal_trap_name's SIG{name} form and the
/// SIGNALS table's spellings. rubash#1511 extends the original seven to
/// the full managed set (see MANAGED_CORE).
#[cfg(unix)]
fn managed_trap_keys() -> &'static [(i32, String, String)] {
    static KEYS: std::sync::OnceLock<Vec<(i32, String, String)>> = std::sync::OnceLock::new();
    KEYS.get_or_init(|| {
        let mut keys: Vec<(i32, String, String)> = Vec::new();
        let push = |keys: &mut Vec<(i32, String, String)>, sig: i32, short: &str| {
            keys.push((sig, short.to_string(), format!("__RUBASH_TRAP_SIG{short}")));
        };
        push(&mut keys, libc::SIGHUP, "HUP");
        push(&mut keys, libc::SIGINT, "INT");
        push(&mut keys, libc::SIGQUIT, "QUIT");
        push(&mut keys, libc::SIGTERM, "TERM");
        push(&mut keys, libc::SIGUSR1, "USR1");
        push(&mut keys, libc::SIGUSR2, "USR2");
        push(&mut keys, libc::SIGPIPE, "PIPE");
        push(&mut keys, libc::SIGTRAP, "TRAP");
        push(&mut keys, libc::SIGABRT, "ABRT");
        push(&mut keys, libc::SIGALRM, "ALRM");
        push(&mut keys, libc::SIGXCPU, "XCPU");
        push(&mut keys, libc::SIGXFSZ, "XFSZ");
        push(&mut keys, libc::SIGVTALRM, "VTALRM");
        push(&mut keys, libc::SIGPROF, "PROF");
        push(&mut keys, libc::SIGIO, "IO");
        push(&mut keys, libc::SIGSYS, "SYS");
        push(&mut keys, libc::SIGURG, "URG");
        push(&mut keys, libc::SIGWINCH, "WINCH");
        push(&mut keys, libc::SIGTSTP, "TSTP");
        push(&mut keys, libc::SIGTTIN, "TTIN");
        push(&mut keys, libc::SIGTTOU, "TTOU");
        push(&mut keys, libc::SIGCONT, "CONT");
        extend_trap_keys(&mut keys);
        keys
    })
}

/// Linux/Android-only trap-key additions: SIGSTKFLT and SIGPWR plus
/// the realtime block, spelled with the nearer-anchor form the SIGNALS
/// table (and GNU signames.c) uses — RTMIN+k up to the midpoint,
/// RTMAX-m above it.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn extend_trap_keys(keys: &mut Vec<(i32, String, String)>) {
    keys.push((
        libc::SIGSTKFLT,
        "STKFLT".to_string(),
        "__RUBASH_TRAP_SIGSTKFLT".to_string(),
    ));
    keys.push((
        libc::SIGPWR,
        "PWR".to_string(),
        "__RUBASH_TRAP_SIGPWR".to_string(),
    ));
    let lo = libc::SIGRTMIN();
    let hi = libc::SIGRTMAX();
    if lo > 0 && hi >= lo {
        for n in lo..=hi {
            let k = n - lo;
            let m = hi - n;
            let short = if k == 0 {
                "RTMIN".to_string()
            } else if m == 0 {
                "RTMAX".to_string()
            } else if k <= m {
                format!("RTMIN+{k}")
            } else {
                format!("RTMAX-{m}")
            };
            keys.push((n, short.clone(), format!("__RUBASH_TRAP_SIG{short}")));
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
#[cfg_attr(not(unix), allow(dead_code))]
fn extend_trap_keys(_keys: &mut Vec<(i32, String, String)>) {}

/// rubash#2347: the trap builtin's REVERT special case for an
/// entry-ignored SIGINT (builtins/trap.def:228-251). Called from
/// trap.rs's `trap - SIGINT` path, which remove_trap has already
/// (correctly, per the hard-ignore rule) treated as a table no-op;
/// this is the disposition half GNU's builtin performs anyway.
#[cfg(unix)]
pub fn revert_entry_ignored_sigint(interactive: bool) {
    kernel_signals::revert_sigint(interactive);
}

/// Whether the trap-table key `key` names a signal that was ignored on
/// process entry. The key suffix is the trap short name; the managed set
/// resolves through managed_trap_keys + the managed entry mask, the
/// fatal quartet through the all-signal entry probe
/// (kernel_signals::entry_ignored_mask_all). An unrecognized suffix is
/// NOT entry-ignored (a user-forged key stays conservatively armed,
/// exactly the pre-rubash#2630 verdict).
#[cfg(unix)]
fn trap_key_is_entry_ignored(key: &str) -> bool {
    let Some(short) = key.strip_prefix("__RUBASH_TRAP_SIG") else {
        return false;
    };
    if let Some((sig, _, _)) = managed_trap_keys()
        .iter()
        .find(|(_, name, _)| name == short)
    {
        return kernel_signals::entry_ignored(*sig);
    }
    let sig = match short {
        "SEGV" => libc::SIGSEGV,
        "BUS" => libc::SIGBUS,
        "ILL" => libc::SIGILL,
        "FPE" => libc::SIGFPE,
        _ => return false,
    };
    kernel_signals::entry_ignored_mask_all() & (1u64 << (sig as u64 - 1)) != 0
}

/// Whether the trap-table entry under `key` is a LIVE trap the slow
/// reconcile must apply (rubash#2630's table-side baseline test). A
/// missing key is unarmed; a non-empty action is armed; an empty action
/// is a user's `trap '' SIG` and stays armed — EXCEPT when the signal
/// was ignored on entry: seed_startup_traps materializes exactly such
/// an entry for every entry-ignored signal (GNU trap.c:154's
/// original_signals baseline in table form), and its wish (Ignore) IS
/// the entry disposition, so counting it as armed made the boundary
/// fast path unreachable whenever the shell was launched with ignored
/// signals. The distinction is safe to draw here because the fast path
/// also requires the recorded state words to equal the entry baseline
/// (kernel_signals::at_baseline_state): a baseline-looking table whose
/// kernel state has not converged still takes the slow path.
#[cfg(unix)]
fn trap_entry_is_armed<S: BuildHasher>(
    env_vars: &std::collections::HashMap<String, String, S>,
    key: &str,
) -> bool {
    match env_vars.get(key) {
        None => false,
        Some(action) if !action.is_empty() => true,
        Some(_) => !trap_key_is_entry_ignored(key),
    }
}

/// Map the executor's trap table onto the kernel dispositions (unix arm of
/// rubash#226). Mirrors GNU's per-signal rules: `trap 'action' SIG` installs
/// the handler (sig.c:830, sa_flags=0), `trap '' SIG` sets SIG_IGN, no trap
/// restores the entry disposition (SIG_DFL for a plain script). Called from
/// the `trap` builtin's mutation paths and the command-boundary poll so the
/// kernel state can never lag the trap table by more than one command.
/// The last reconcile's gate key (rubash#3232 plan item 3):
/// `(VarTable instance id, trap-table generation, kernel verdict
/// epoch)`. Instance ids start at 1, so the zeroed initial record can
/// never match a real table.
#[cfg(unix)]
static LAST_RECONCILED: std::sync::Mutex<(u64, u64, u64)> = std::sync::Mutex::new((0, 0, 0));

/// Record a completed reconcile in the gate (rubash#3232). The epoch
/// is re-read here, after the reconcile ran, because the reconcile
/// itself mutates kernel state.
#[cfg(unix)]
fn record_reconciled(env_vars: &crate::shell::var_table::VarTable) {
    if let Ok(mut last) = LAST_RECONCILED.lock() {
        *last = (
            env_vars.instance_id(),
            env_vars.trap_generation(),
            kernel_signals::verdict_epoch(),
        );
    }
}

#[cfg(unix)]
pub fn reconcile_kernel_trap_dispositions(env_vars: &crate::shell::var_table::VarTable) {
    use kernel_signals::Disposition;
    // Generation gate (rubash#3232): the reconcile is a pure function
    // of the trap table plus the kernel-side inputs folded into
    // verdict_epoch(). If both are unchanged since the last completed
    // reconcile, the kernel already holds the verdict — skip the
    // table scan/probes below entirely. The trap builtin's own
    // mutation paths bump the table generation before calling here,
    // so they never skip; the win is the per-command boundary poll,
    // which profiling showed paying the full fast-path probe cost
    // (101-318 samples/case) on every command.
    let gate_key = (
        env_vars.instance_id(),
        env_vars.trap_generation(),
        kernel_signals::verdict_epoch(),
    );
    if let Ok(last) = LAST_RECONCILED.lock() {
        if *last == gate_key {
            return;
        }
    }
    // Steady-state fast path (rubash#437). The overwhelming majority of
    // boundary polls run with no managed signal trapped at all, so every
    // disposition sits at the entry baseline (Default, or Ignore for
    // entry-ignored signals — rubash#2630) and the kernel already holds
    // it. Detect
    // that with six allocation-free `get`s — using the static key table so
    // no `format!` runs — and skip the disposition array entirely.
    // A non-empty reset list forces the slow path even when no key is
    // present, because a reset entry can only exist while a key does; the
    // reverse (key present, no reset) is the common trapped case and falls
    // through anyway.
    let no_reset = !env_vars.contains_key("__RUBASH_TRAP_RESET");
    // Any armed signal trap forces the slow path. Every trap-table key
    // for a signal shares the __RUBASH_TRAP_SIG prefix — the managed
    // set's and the fatal quartet's alike (rubash#1475: the pair's
    // routing bits live outside the managed state, but their keys must
    // still defeat this fast path). Two detections of the same verdict,
    // chosen by table size (rubash#2062): on a small table a prefix
    // pass over the keys is cheaper than hashing ~55 probes; on a
    // large table that pass is Θ(#variables) at every command
    // boundary — Θ(n²) over a script that creates n variables — so
    // probe the fixed key universe instead: the managed table itself
    // (the same generative table the slow path iterates, so the probe
    // set cannot fall behind it the way the rubash#1511-era hand list
    // did) plus the fatal quartet's literal keys, which
    // reconcile_fatal consults below. Those are the only
    // __RUBASH_TRAP_SIG* keys with a reader: a user-forged key outside
    // the universe changes no disposition on either path (the slow
    // path never consults it), so the verdict is unchanged.
    let any_armed = if env_vars.len() <= 512 {
        env_vars
            .keys()
            .filter(|key| key.starts_with("__RUBASH_TRAP_SIG"))
            .any(|key| trap_entry_is_armed(env_vars, key))
    } else {
        managed_trap_keys()
            .iter()
            .any(|(_, _, key)| trap_entry_is_armed(env_vars, key.as_str()))
            || trap_entry_is_armed(env_vars, "__RUBASH_TRAP_SIGSEGV")
            || trap_entry_is_armed(env_vars, "__RUBASH_TRAP_SIGBUS")
            || trap_entry_is_armed(env_vars, "__RUBASH_TRAP_SIGILL")
            || trap_entry_is_armed(env_vars, "__RUBASH_TRAP_SIGFPE")
    };
    // An armed EXIT trap also forces the slow path: it routes every
    // otherwise-untrapped managed signal through the handler
    // (sig.c:226-229, rubash#1332 — see the disposition loop below).
    let exit_armed = env_vars
        .get("__RUBASH_TRAP_EXIT")
        .is_some_and(|action| !action.is_empty());
    // rubash#1662: an interactive shell's untrapped SIGINT is pinned to
    // the mailbox handler (see the disposition loop below), so the
    // all-Default steady state is never the interactive steady state --
    // the fast path must not skip the pin's first application.
    let interactive = env_vars.get("__RUBASH_INTERACTIVE").map(String::as_str) == Some("1");
    if !any_armed && !exit_armed && !interactive && no_reset {
        // rubash#4463 (C): the kernel-side baseline validation and
        // the gate publication below must be atomic against sibling
        // sessions' reconciles, so hold the process-state lock across
        // both (it is reentrant — the slow path re-acquires it
        // harmlessly when validation fails and we fall through).
        // Without it, a sibling's trap write landing between the
        // validation reads and `record_reconciled` would be certified
        // under THIS table's `(instance_id, trap_generation)` at the
        // sibling's epoch, and this session would skip its own
        // reconcile from then on. The table probes above stay
        // lock-free; the lock is paid only on a gate miss, never on
        // the per-poll gate hit.
        let _process_state = crate::executor::local_helpers::acquire_process_state();
        if kernel_signals::at_baseline_state() && kernel_signals::fatal_at_default() {
            // No LIVE trap keys exist on this path (only seeded
            // entry-ignored baseline entries may be present), so the
            // trap '' record can hold at most entry-ignored bits — and
            // those are restored for fork children from the entry snapshot
            // itself (pre_exec_child_dispositions consults ENTRY_IGNORED
            // before TRAP_IGNORED), never from this record (rubash#1991,
            // rubash#2630).
            kernel_signals::clear_trap_ignored_all();
            record_reconciled(env_vars);
            return;
        }
    }
    // G-01: the slow path mutates process-wide kernel dispositions —
    // serialize it against sibling sessions' reconciles.
    let _process_state = crate::executor::local_helpers::acquire_process_state();
    let reset = env_vars
        .get("__RUBASH_TRAP_RESET")
        .map(|value| value.as_str())
        .unwrap_or("");
    // GNU sig.c:226-229: an EXIT trap forces
    // initialize_terminating_signals — `if (signal_is_trapped (EXIT))
    // set_signal_handler for every terminating signal` — even in a
    // non-interactive shell. Without it an untrapped SIGTERM kills the
    // process at the kernel and the EXIT trap never runs; with it the
    // delivery queues here and the boundary dispatch turns it into the
    // 128+signal exit, whose top-level path runs the EXIT trap first
    // (rubash#1332).
    let exit_armed = env_vars
        .get("__RUBASH_TRAP_EXIT")
        .is_some_and(|action| !action.is_empty())
        && !reset_contains(reset, "EXIT");
    let mut dispositions: Vec<(i32, Disposition)> = Vec::new();
    for (sig, short, key) in managed_trap_keys() {
        // rubash#1991: keep the trap '' record in step with the table
        // this reconcile is applying — it is the ONLY ignore source the
        // fork-child restore may consult besides the entry snapshot
        // (see kernel_signals::TRAP_IGNORED).
        kernel_signals::set_trap_ignored(
            *sig,
            matches!(env_vars.get(key.as_str()), Some(action) if action.is_empty())
                && !reset_contains(reset, short),
        );
        let want = match env_vars.get(key.as_str()) {
            // rubash#2347: a reverted entry-ignored SIGINT
            // (trap.def:228-251) outranks the table: the seeded
            // entry-ignore entry (an "" action) must not re-impose
            // Ignore on every boundary reconcile. Non-interactive it
            // sits at the fatal default; interactive it rides the
            // SIGINT pin (GNU's sigint_sighandler).
            _ if *sig == libc::SIGINT && kernel_signals::sigint_reverted() => {
                if interactive {
                    Disposition::Handler
                } else {
                    Disposition::Default
                }
            }
            // A real action and not reset-listed -> handler (trap.c
            // trap_builtin -> sig.c:830 set_signal_handler).
            Some(action) if !action.is_empty() && !reset_contains(reset, short) => {
                Disposition::Handler
            }
            // Reset-listed (subshell reset, trap.c:1480 reset_signal_handlers
            // restores the original disposition) behaves like no trap.
            Some(_) if reset_contains(reset, short) => Disposition::Default,
            // trap '' SIG: ignored (trap.def ignore path, kernel SIG_IGN).
            Some(_) => Disposition::Ignore,
            // No trap of its own: an armed EXIT trap still routes the
            // signal through the handler (sig.c:226-229 above) — but
            // only for GNU's terminating set (see exit_reroutes).
            None if exit_armed && env_vars.terminating_signals.catches(*sig) => {
                Disposition::Handler
            }
            // rubash#1662: GNU sig.c:315-316 -- initialize_terminating_
            // signals is interactive-only: an interactive shell catches
            // SIGINT itself from startup, independent of the trap table.
            // Without the pin, an untrapped interactive SIGINT sits at
            // SIG_DFL in every window the foreground guards do not cover
            // (the prompt reader, in-process builtin execution), and the
            // kernel default action kills the shell on the first ^C.
            // The mailbox delivery becomes the boundary dispatch's
            // 128+SIGINT abort instead. Entry-ignored SIGINT stays
            // ignored (the pin must not un-ignore it).
            None if interactive
                && *sig == libc::SIGINT
                && (!kernel_signals::entry_ignored(*sig) || kernel_signals::sigint_reverted()) =>
            {
                Disposition::Handler
            }
            // rubash#2233: SIGHUP is in the same terminating set
            // (sig.c:128) and the same interactive install: GNU's
            // interactive shell CATCHES a hangup so termsig_handler
            // (sig.c:590) can save history, hang up every job
            // (jobs.c:1783 hangup_all_jobs) and only then die BY the
            // signal (kill_shell restores SIG_DFL and re-raises). At
            // SIG_DFL the kernel kills the shell in place — no job
            // hangup, no EXIT trap, no history save. The mailbox pin
            // routes the delivery to the boundary dispatch, whose
            // untrapped branch records the hangup-death mark for
            // finish_shell's funnel. Entry-ignored SIGHUP stays
            // ignored (the pin must not un-ignore it), exactly like
            // the SIGINT pin above.
            None if interactive && *sig == libc::SIGHUP && !kernel_signals::entry_ignored(*sig) => {
                Disposition::Handler
            }
            // The same sig.c block: an interactive shell also ignores
            // SIGTERM (initialize_shell_signals: `if (interactive) ...
            // set_signal_handler (SIGTERM, SIG_IGN)`), so a directed
            // TERM cannot kill it either. An armed EXIT trap still wins
            // via the reroute arm above (Handler), and a user trap on
            // TERM is unaffected (the Some arms).
            None if interactive
                && *sig == libc::SIGTERM
                && !kernel_signals::entry_ignored(*sig) =>
            {
                Disposition::Ignore
            }
            // rubash#2836(i): GNU jobs.c:4949 initialize_job_signals
            // — an interactive shell ignores the stop class
            // (SIGTSTP/SIGTTOU/SIGTTIN) so ^Z at an empty prompt
            // cannot stop the shell itself; the terminal delivery
            // still reaches the foreground job's own process group.
            // Non-interactive shells keep SIG_DFL (the else-if
            // job_control arm is #2836(ii) territory, not this
            // slice). A user trap still wins via the Some arms
            // above, and a reset still restores Default via the
            // reset arm above. The ignore is a shell-policy
            // disposition like the interactive SIGTERM pin: it is
            // NOT recorded in TRAP_IGNORED, so
            // pre_exec_child_dispositions restores SIG_DFL for
            // children (trap.c:1489 restore_original_signals).
            None if interactive && kernel_signals::is_stop_class(*sig) => Disposition::Ignore,
            None => Disposition::Default,
        };
        dispositions.push((*sig, want));
    }
    let applied = kernel_signals::reconcile(&dispositions);
    // rubash#1475: mirror the fatal set's trap state into the fatal
    // handler's routing bits, with the same mapping as the managed set
    // (a reset-listed fatal trap behaves like no trap; an armed EXIT
    // trap does NOT reroute SIGSEGV/SIGBUS — GNU's sig.c:226-229
    // applies to the terminating-signal handler set, and a fatal
    // signal's default death already runs the EXIT trap through the
    // shell's exit path. SIGILL/SIGFPE below are the exception: GNU's
    // terminating set names them, so they use the rerouting mapping).
    let fatal_want = |short: &str, key: &str| match env_vars.get(key) {
        Some(action) if !action.is_empty() && !reset_contains(reset, short) => Disposition::Handler,
        Some(_) if reset_contains(reset, short) => Disposition::Default,
        Some(_) => Disposition::Ignore,
        None => Disposition::Default,
    };
    // rubash#1511: SIGILL/SIGFPE ride the fatal backend (signal-hook
    // refuses them), but unlike the pair they DO reroute under an
    // armed EXIT trap — GNU's terminating set names them (oracle:
    // EXIT trap + untrapped kill -ILL runs the EXIT trap, dies 132).
    let fatal_want_rerouted = |short: &str, key: &str| match env_vars.get(key) {
        Some(action) if !action.is_empty() && !reset_contains(reset, short) => Disposition::Handler,
        Some(_) if reset_contains(reset, short) => Disposition::Default,
        Some(_) => Disposition::Ignore,
        None if exit_armed => Disposition::Handler,
        None => Disposition::Default,
    };
    kernel_signals::reconcile_fatal(&[
        (libc::SIGSEGV, fatal_want("SEGV", "__RUBASH_TRAP_SIGSEGV")),
        (libc::SIGBUS, fatal_want("BUS", "__RUBASH_TRAP_SIGBUS")),
        (
            libc::SIGILL,
            fatal_want_rerouted("ILL", "__RUBASH_TRAP_SIGILL"),
        ),
        (
            libc::SIGFPE,
            fatal_want_rerouted("FPE", "__RUBASH_TRAP_SIGFPE"),
        ),
    ]);
    // rubash#4463 (B): record the reconcile in the gate only when
    // every managed wish was actually applied. A wish the backend
    // could not install (transient failure, e.g. fd exhaustion at
    // the lazy install) must not be certified: without the record,
    // the next boundary poll re-runs the reconcile and retries it,
    // instead of skipping forever until the next trap-table write.
    if applied {
        record_reconciled(env_vars);
    }
}

/// The original handler saved by trap.c:926 set_original_signal
/// survives a fork. The live installations are local to each shell.
/// Bits use the platform table's one-based signal numbers.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TerminatingSignals {
    original_defaults: u64,
    originals_saved: bool,
    restored_defaults: Option<u64>,
    pub(crate) quit_ignored: bool,
}

impl TerminatingSignals {
    /// sig.c:231 initializes once, on the first nonempty EXIT action
    /// or trap display. Signals already trapped keep their original
    /// dispositions. The others save termsig_sighandler as their original.
    pub(crate) fn initialize(&mut self) {
        self.originals_saved = true;
        self.restored_defaults.get_or_insert(0);
    }

    pub(crate) fn reset_for_subshell(&mut self) {
        // execute_cmd.c:1664 reset_terminating_signals.
        self.restored_defaults = None;
        self.quit_ignored = false;
    }

    /// trap.c:838 set_signal, :992 ignore_signal and :938
    /// restore_default_signal all save a still-unknown original.
    pub(crate) fn note_trap(&mut self, name: &str, reverting_trap: bool) {
        let Some(sig) = crate::platform::Platform::host().signal_number_for_name(name) else {
            return;
        };
        // trap.def:235-251 reinstalls the INT handler explicitly.
        if sig == super::SIGINT_NUMBER || !exit_reroutes(sig) {
            return;
        }
        let bit = 1u64 << (sig - 1);
        if !self.originals_saved {
            self.original_defaults |= bit;
        }
        if reverting_trap {
            if let Some(restored) = &mut self.restored_defaults {
                *restored |= self.original_defaults & bit;
            }
        }
    }

    pub(crate) fn catches(&self, sig: i32) -> bool {
        exit_reroutes(sig) && self.restored_defaults.unwrap_or(0) & (1u64 << (sig - 1)) == 0
    }
}

/// GNU sig.c:127 terminating_signals[] is the positive set installed by
/// initialize_terminating_signals (:231) for an EXIT trap. SIGIOT is
/// named ABRT in our tables. PROF is compiled out (lines 198-202).
/// Use the same host names as kill_request, including the Windows wire
/// numbers, so e.g. USR1 need not have the Linux signal number.
pub(crate) fn exit_reroutes(sig: i32) -> bool {
    matches!(
        crate::platform::Platform::host().signal_name_for_number(sig),
        Some(
            "HUP"
                | "INT"
                | "ILL"
                | "TRAP"
                | "ABRT"
                | "EMT"
                | "FPE"
                | "BUS"
                | "SEGV"
                | "SYS"
                | "PIPE"
                | "ALRM"
                | "TERM"
                | "XCPU"
                | "XFSZ"
                | "VTALRM"
                | "USR1"
                | "USR2"
        )
    )
}

/// Simulated delivery must also model SIG_DFL deaths that bypass
/// termsig_handler entirely. The caller handles explicit traps and
/// ignores (including the parent shell's special SIGQUIT policy).
pub(crate) fn default_fatal(sig: i32) -> bool {
    use crate::platform::Platform;
    let platform = Platform::host();
    match platform.signal_name_for_number(sig) {
        Some("KILL" | "QUIT" | "STKFLT" | "PROF" | "PWR") => true,
        Some("IO") => matches!(
            platform,
            Platform::Linux | Platform::Android | Platform::Windows
        ),
        Some(name) if name.starts_with("RT") => true,
        _ => exit_reroutes(sig),
    }
}

#[cfg(unix)]
fn reset_contains(reset: &str, short: &str) -> bool {
    // Reset entries carry the table's SIG-prefixed name (trap.rs
    // normalize_signal keeps the SIG prefix, e.g. "SIGTERM"). Compare
    // without allocating: iterate the colon-separated entries and match
    // "SIG" + short by parts.
    reset.split(':').any(|entry| {
        entry.len() == short.len() + 3 && entry.starts_with("SIG") && entry[3..] == *short
    })
}

/// Whether `sig` is currently caught by the kernel backend (unix arm). A
/// pending entry whose signal is not caught is stale (see
/// kernel_signals::handler_installed) and must be dropped, not dispatched.
#[cfg(unix)]
pub fn kernel_handler_installed(signal: i32) -> bool {
    kernel_signals::handler_installed(signal)
}

/// Whether `sig` is in the stop class (SIGTSTP/SIGTTIN/SIGTTOU; see
/// kernel_signals::is_stop_class, rubash#2344).
#[cfg(unix)]
pub fn kernel_is_stop_class(signal: i32) -> bool {
    kernel_signals::is_stop_class(signal)
}

/// Whether the most recently drained kernel delivery of `signal` was
/// kernel-caused (terminal-generated, si_code SI_KERNEL) rather than
/// sent by a kill(2) from some process (rubash#1034; see
/// kernel_signals::KERNEL_CAUSED).
#[cfg(unix)]
pub fn last_delivery_kernel_caused(signal: i32) -> bool {
    kernel_signals::last_delivery_kernel_caused(signal)
}

/// Sender pid of the most recently drained kill(2) delivery of
/// `signal`, when one was recorded (rubash#2241; see
/// kernel_signals::LAST_SENDER_PID).
#[cfg(unix)]
pub fn last_delivery_sender_pid(signal: i32) -> Option<u32> {
    kernel_signals::last_delivery_sender_pid(signal)
}

/// Monotonic count of kernel-caused SIGINT deliveries drained so far
/// (rubash#1990) — see kernel_signals::SIGINT_KERNEL_EPOCH.
#[cfg(unix)]
pub fn sigint_kernel_epoch() -> u64 {
    kernel_signals::sigint_kernel_epoch()
}

/// Whether the boundary dispatcher can adjudicate `signal` (managed or
/// fatal set) — see kernel_signals::adjudicable (rubash#1654).
#[cfg(unix)]
pub fn boundary_adjudicable_signal(signal: i32) -> bool {
    kernel_signals::adjudicable(signal)
}

/// rubash#1250: hold untrapped SIGINT at the mailbox handler across a
/// foreground builtin wait (the `sleep` fast path). While held, the
/// reconcile above will not route SIGINT back to Default.
#[cfg(unix)]
pub fn hold_fg_sigint() {
    kernel_signals::hold_fg_sigint()
}

/// Block SIGPIPE on the current thread until the returned guard drops
/// (see kernel_signals::SigpipeBlockGuard for the model).
#[cfg(unix)]
pub fn sigpipe_block_guard() -> kernel_signals::SigpipeBlockGuard {
    kernel_signals::sigpipe_block_guard()
}

/// Block SIGPIPE on the calling thread permanently (writer threads).
#[cfg(unix)]
pub fn block_sigpipe_on_this_thread() {
    kernel_signals::block_sigpipe_on_this_thread()
}

/// rubash#2893: child pre-exec for coproc spawns — undo any SIGPIPE
/// block in force on the spawning thread so it cannot cross the exec.
/// A coproc created while its command runs as a pipeline stage spawns
/// under the stage's sigpipe_block_guard; GNU's forked coproc child
/// (execute_cmd.c:2477 execute_coproc -> make_child) carries the
/// shell's ordinary disposition (SIGPIPE unblocked, SIG_DFL), so a
/// write to a reader-less coproc pipe kills the child silently
/// instead of surfacing a `Broken pipe' diagnostic from the child
/// shell. Only the mask is touched: the respawned child's own startup
/// re-seeds its dispositions, and a foreign (direct-plan) child gets
/// exactly the ambient program environment GNU would give it.
#[cfg(unix)]
pub fn child_pre_exec_unblock_sigpipe() -> std::io::Result<()> {
    kernel_signals::block_sigpipe_on_this_thread_unblock();
    Ok(())
}

/// rubash#1250: release the foreground SIGINT hold (restores the
/// steady state the hold found — Default, or the rubash#1662
/// interactive pin's Handler routing; rubash#1824).
#[cfg(unix)]
pub fn release_fg_sigint() {
    kernel_signals::release_fg_sigint()
}

/// rubash#4630: release the foreground SIGINT hold and report whether a SIGINT
/// landed in the kernel mailbox before `release_fg_sigint` restored SIG_DFL.
#[cfg(unix)]
pub fn release_fg_sigint_and_take_pending() -> bool {
    kernel_signals::release_fg_sigint_and_take_pending()
}

#[cfg(all(test, unix))]
mod kernel_signal_tests {
    use crate::signals::mailbox::{register_signal_mailbox, take_pending_signals};
    #[test]
    fn kernel_signal_reaches_pending_queue() {
        register_signal_mailbox(std::process::id()).unwrap();
        // rubash#226 model: no handler exists until a trap names the signal
        // (GNU leaves non-interactive terminating signals SIG_DFL), so the
        // test must install one first or the raise below would kill the test
        // process through the kernel default action.
        let sig = libc::SIGUSR1;
        super::kernel_signals::reconcile(&[(sig, super::kernel_signals::Disposition::Handler)]);
        assert!(super::kernel_signals::handler_installed(sig));
        unsafe { libc::kill(std::process::id() as libc::pid_t, libc::SIGUSR1) };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if take_pending_signals(std::process::id())
                .unwrap()
                .contains(&libc::SIGUSR1)
            {
                // Restore the default disposition so later tests in this
                // process are not affected by the caught handler.
                super::kernel_signals::reconcile(&[(
                    sig,
                    super::kernel_signals::Disposition::Default,
                )]);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("SIGUSR1 did not reach the pending-signal queue");
    }

    /// The gate pins below drive the process-global kernel state and
    /// the gate record; serialize them against each other.
    static GATE_PIN_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn cloned_table_reconcile_is_not_skipped_by_gate() {
        // rubash#4463 (A): clone one table twice; each clone traps
        // SIGUSR2 differently. Clone A ignores it and reconciles,
        // recording the gate key. Clone B's reconcile must NOT be
        // skipped against A's record — B's handler has to reach the
        // kernel. With a clone-stable instance_id, A and B aliased at
        // (id, generation 1, epoch) and B's reconcile was skipped.
        use crate::shell::var_table::VarTable;
        let _lock = GATE_PIN_LOCK.lock().unwrap();
        let sig = libc::SIGUSR2;
        let base = VarTable::default();
        let mut a = base.clone();
        let mut b = base.clone();
        a.insert("__RUBASH_TRAP_SIGUSR2".to_string(), String::new());
        super::reconcile_kernel_trap_dispositions(&a);
        assert!(!super::kernel_signals::handler_installed(sig));
        b.insert("__RUBASH_TRAP_SIGUSR2".to_string(), ":".to_string());
        // Poll B until its handler lands. On the defective gate the
        // poll skips forever, so the loop can only exit via timeout.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            super::reconcile_kernel_trap_dispositions(&b);
            if super::kernel_signals::handler_installed(sig) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "clone B's reconcile was skipped against clone A's gate record"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // Restore the default disposition for later tests.
        super::reconcile_kernel_trap_dispositions(&VarTable::default());
    }

    #[test]
    fn failed_backend_install_is_not_recorded_as_reconciled() {
        // rubash#4463 (B): when the lazy backend cannot install a
        // Handler wish, the reconcile must not be published in the
        // gate — otherwise the wish is never retried. Force the
        // install failure via the test seam.
        use crate::shell::var_table::VarTable;
        use std::sync::atomic::Ordering;
        let _lock = GATE_PIN_LOCK.lock().unwrap();
        let sig = libc::SIGUSR2;
        // Establish a known kernel state without touching the gate.
        super::kernel_signals::reconcile(&[(sig, super::kernel_signals::Disposition::Default)]);
        assert!(!super::kernel_signals::handler_installed(sig));
        let mut t = VarTable::default();
        t.insert(
            "__RUBASH_TRAP_SIGUSR2".to_string(),
            "echo trapped".to_string(),
        );
        super::kernel_signals::FORCE_BACKEND_INSTALL_FAILURE.store(true, Ordering::SeqCst);
        let applied =
            super::kernel_signals::reconcile(&[(sig, super::kernel_signals::Disposition::Handler)]);
        super::reconcile_kernel_trap_dispositions(&t);
        let recorded = *super::LAST_RECONCILED.lock().unwrap();
        super::kernel_signals::FORCE_BACKEND_INSTALL_FAILURE.store(false, Ordering::SeqCst);
        assert!(!applied, "reconcile reported a failed install as applied");
        assert!(!super::kernel_signals::handler_installed(sig));
        assert_ne!(
            recorded,
            (
                t.instance_id(),
                t.trap_generation(),
                super::kernel_signals::verdict_epoch()
            ),
            "a reconcile whose Handler wish failed was recorded as completed"
        );
        // Backend healthy again: the next poll retries and lands it.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            super::reconcile_kernel_trap_dispositions(&t);
            if super::kernel_signals::handler_installed(sig) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the failed Handler wish was never retried"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // Restore the default disposition for later tests.
        super::reconcile_kernel_trap_dispositions(&VarTable::default());
    }

    #[test]
    fn failed_sibling_reconcile_must_not_strand_victims_trap_ignored() {
        // rubash#4463 round 2 (1): TRAP_IGNORED is a process-global
        // reconcile OUTPUT -- the only SIG_IGN source
        // pre_exec_child_dispositions consults for trap '' signals --
        // but it was not mixed into verdict_epoch(). Session A
        // ignores TERM and the stop class and records its gate key.
        // Session B (interactive, no user traps) takes the slow path,
        // whose pre-loop rewrites TRAP_IGNORED from B's empty table,
        // clearing A's bits, and then FAILS its lazy backend install,
        // so under the record-on-success rule (round 1 (B)) B records
        // nothing and A's record survives. B's kernel wishes were
        // already at target (the interactive pins want Ignore for
        // TERM and the stop class -- exactly what A installed), so no
        // epoch input moved: A's next poll matched its stale record
        // and skipped forever, leaving A's children with SIG_DFL
        // instead of SIG_IGN. Mixing TRAP_IGNORED into the epoch
        // makes B's write drift A's key, so A's poll re-runs and
        // restores the bits.
        use crate::shell::var_table::VarTable;
        use std::sync::atomic::Ordering;
        let _lock = GATE_PIN_LOCK.lock().unwrap();
        let term = libc::SIGTERM;
        let tstp = libc::SIGTSTP;
        // Session A: trap '' on TERM and the stop class.
        let mut a = VarTable::default();
        a.insert("__RUBASH_TRAP_SIGTERM".to_string(), String::new());
        a.insert("__RUBASH_TRAP_SIGTSTP".to_string(), String::new());
        a.insert("__RUBASH_TRAP_SIGTTIN".to_string(), String::new());
        a.insert("__RUBASH_TRAP_SIGTTOU".to_string(), String::new());
        super::reconcile_kernel_trap_dispositions(&a);
        assert!(super::kernel_signals::trap_ignored(term));
        assert!(super::kernel_signals::trap_ignored(tstp));
        // Session B: interactive, no user traps; its reconcile fails
        // at the lazy backend install (test seam, reset immediately).
        let mut b = VarTable::default();
        b.insert("__RUBASH_INTERACTIVE".to_string(), "1".to_string());
        super::kernel_signals::FORCE_BACKEND_INSTALL_FAILURE.store(true, Ordering::SeqCst);
        super::reconcile_kernel_trap_dispositions(&b);
        super::kernel_signals::FORCE_BACKEND_INSTALL_FAILURE.store(false, Ordering::SeqCst);
        // Precondition: B's slow-path loop really did clear A's bits
        // (and B recorded nothing -- its reconcile failed).
        assert!(!super::kernel_signals::trap_ignored(term));
        assert!(!super::kernel_signals::trap_ignored(tstp));
        // A's next boundary poll must NOT skip: poll until the bits
        // are restored. On the defective epoch the poll skips
        // forever, so the loop can only exit via timeout.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            super::reconcile_kernel_trap_dispositions(&a);
            if super::kernel_signals::trap_ignored(term)
                && super::kernel_signals::trap_ignored(tstp)
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "victim A's reconcile was skipped against its stale gate record; \
                 its children would inherit SIG_DFL instead of SIG_IGN"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // Restore the default dispositions for later tests.
        super::reconcile_kernel_trap_dispositions(&VarTable::default());
    }
}
