//! In-process signal routing queues and RAII route guards.

#[cfg(unix)]
use super::PENDING_ANY;
use super::{LAYER_SIGNALS, LAYER_SIGNALS_PENDING};
#[cfg(unix)]
use crate::signals::dispositions::kernel_signals;

/// rubash#4442: record a delivery the kill builtin already adjudicated —
/// the layer's CURRENT trap table held a trap for the signal — for replay
/// at the layer's next command boundary. The verdict was taken at delivery
/// time (trap armed -> the action will run; ignored -> absorbed), and the
/// boundary dispatch re-reads the CURRENT table the way bash's
/// run_pending_traps does, so a trap re-armed to different text between
/// the kill and the boundary runs the newer text while a disarmed one
/// drops the pending delivery.
pub(crate) fn queue_layer_addressed_signal(depth: usize, signal: i32) {
    LAYER_SIGNALS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push((depth, signal));
    LAYER_SIGNALS_PENDING.store(true, std::sync::atomic::Ordering::Release);
}

/// Drain the entries QUEUED AT EXACTLY `depth` — the calling layer's own
/// deliveries. Entries from deeper nested layers are left for their own
/// boundaries (an inner layer's exit funnel drops its leftovers), and the
/// parent's process mailbox is untouched (the in-layer gate keeps this
/// poll from ever consuming it).
pub(crate) fn take_layer_addressed_signals(depth: usize) -> Vec<i32> {
    let mut queue = LAYER_SIGNALS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut taken = Vec::new();
    queue.retain(|(entry_depth, signal)| {
        if *entry_depth == depth {
            taken.push(*signal);
            false
        } else {
            true
        }
    });
    if queue.is_empty() {
        LAYER_SIGNALS_PENDING.store(false, std::sync::atomic::Ordering::Release);
    }
    taken
}

/// The in-layer boundary poll's cheap gate (the LAYER_SIGNALS counterpart
/// of PENDING_ANY): true only when some layer-addressed delivery may be
/// waiting, so the common no-signal command inside `( … )` skips the lane
/// mutex entirely.
pub(crate) fn layer_addressed_signals_pending() -> bool {
    LAYER_SIGNALS_PENDING.load(std::sync::atomic::Ordering::Acquire)
}

/// rubash#4442: a flat layer at `exited_depth` is leaving the process (the
/// restore_flat_subshell funnel) without having consumed its own lane
/// entries — the kill was the body's last command, or an unwind skipped the
/// remaining boundaries. GNU's addressed process would die (or exit) with
/// the delivery still pending and the action never runs; dropping the
/// exiting layer's entries mirrors that. Deeper entries cannot exist past
/// their own layer's exit funnel, and shallower ones belong to enclosing
/// layers, so both stay.
pub(crate) fn drop_layer_addressed_signals_at_depth(exited_depth: usize) {
    let mut queue = LAYER_SIGNALS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // Entries were stamped with the depth the kill RAN at, which is the
    // exiting layer's own depth; drop exactly those.
    queue.retain(|(entry_depth, _)| *entry_depth != exited_depth);
    if queue.is_empty() {
        LAYER_SIGNALS_PENDING.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// rubash#1654: signals a flat subshell layer addressed to the shell's
/// own pid (`kill -s TERM $$` inside `( ... )`). In GNU the subshell
/// is a separate process and `$$` names the PARENT shell, whose own
/// dispositions judge the delivery; here the layers share one process
/// and one kernel disposition table, which the subshell body's
/// `trap ''` / `trap '...'` may just have reprogrammed — a raw
/// raise(2) is swallowed by the child's SIG_IGN, or queued under the
/// child's handler and then dropped as stale once the parent boundary
/// reconciles back. So while the ancestor route is armed (see below),
/// the kill builtin queues such deliveries here instead, and the
/// first depth-0 boundary poll dispatches them against the restored
/// top-level table (trap_exec::run_pending_signal_traps): trapped ->
/// run the action, ignored -> drop, untrapped -> the 128+sig death —
/// exactly the verdicts the addressed process would have produced.
/// Each entry also carries the sender exit status (rubash#2352, see
/// ANCESTOR_SENDER_STATUS): the last status completed before the
/// delivering kill builtin started, which is the addressed shell's
/// last_command_exit_value at the moment GNU's wait is preempted.
#[cfg(unix)]
static ANCESTOR_SIGNALS: std::sync::Mutex<Vec<(i32, i32)>> = std::sync::Mutex::new(Vec::new());

#[cfg(unix)]
pub(crate) fn queue_ancestor_signal(signal: i32) {
    ANCESTOR_SIGNALS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push((signal, ancestor_sender_status()));
    #[cfg(unix)]
    {
        PENDING_ANY.store(true, std::sync::atomic::Ordering::Release);
        // An in-process routed delivery is by construction not a
        // kernel/group delivery (same record queue_self_signal makes).
        kernel_signals::note_self_delivery(signal);
    }
}

/// The queued ancestor deliveries: (signal, sender exit status) — see
/// ANCESTOR_SIGNALS for the status half's contract (rubash#2352).
#[cfg(unix)]
pub(crate) fn take_ancestor_signals() -> Vec<(i32, i32)> {
    let mut queue = ANCESTOR_SIGNALS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    std::mem::take(&mut *queue)
}

#[cfg(unix)]
thread_local! {
    /// The exit status the queueing layer presents for the in-flight
    /// kill builtin (rubash#2352): Executor::execute_kill snapshots
    /// its exit_code — the last command completed BEFORE the builtin
    /// started — for the span of the dispatch, and queue_ancestor_
    /// signal stamps it onto the entry. The boundary dispatch needs
    /// it because GNU preempts the carrier command: the addressed
    /// shell is still WAITING for the delivering layer's construct,
    /// whose own status is therefore never committed to the parent's
    /// last_command_exit_value before the termsig verdict reads it
    /// (trap.c:1036). A plain Cell (no guard object) suffices next to
    /// ANCESTOR_ROUTE: execute_kill saves and restores it around the
    /// same span that arms the routes, so nested kill invocations
    /// cannot leak a stale snapshot.
    static ANCESTOR_SENDER_STATUS: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
}

#[cfg(unix)]
fn ancestor_sender_status() -> i32 {
    ANCESTOR_SENDER_STATUS.with(|cell| cell.get())
}

/// RAII arm for the sender-status snapshot (rubash#2352), the same
/// save/replace discipline as AncestorRouteGuard: nested kill
/// invocations restore the outer dispatch's snapshot on drop.
#[cfg(unix)]
pub(crate) struct AncestorSenderStatusGuard {
    previous: i32,
}

#[cfg(unix)]
pub(crate) fn arm_ancestor_sender_status(status: i32) -> AncestorSenderStatusGuard {
    let previous = ANCESTOR_SENDER_STATUS.with(|cell| cell.replace(status));
    AncestorSenderStatusGuard { previous }
}

#[cfg(unix)]
impl Drop for AncestorSenderStatusGuard {
    fn drop(&mut self) {
        ANCESTOR_SENDER_STATUS.with(|cell| cell.set(self.previous));
    }
}

#[cfg(unix)]
thread_local! {
    /// Armed by Executor::execute_kill while the current executor is
    /// a flat subshell layer sharing this process (rubash#1654): kill
    /// deliveries addressed to the shell's own pid then route to
    /// ANCESTOR_SIGNALS instead of raise(2). A Session is confined to
    /// one thread and the builtin's delivery is synchronous, so a
    /// thread-local flag is exact; the guard restores the prior value
    /// so nested kill invocations cannot leak the routing.
    static ANCESTOR_ROUTE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(unix)]
pub(crate) fn ancestor_route_active() -> bool {
    ANCESTOR_ROUTE.with(|flag| flag.get())
}

/// RAII arm for the ancestor route (rubash#1654).
#[cfg(unix)]
pub(crate) struct AncestorRouteGuard {
    previous: bool,
}

#[cfg(unix)]
pub(crate) fn arm_ancestor_route() -> AncestorRouteGuard {
    let previous = ANCESTOR_ROUTE.with(|flag| flag.replace(true));
    AncestorRouteGuard { previous }
}

#[cfg(unix)]
impl Drop for AncestorRouteGuard {
    fn drop(&mut self) {
        ANCESTOR_ROUTE.with(|flag| flag.set(self.previous));
    }
}

thread_local! {
    /// Armed by Executor::execute_direct_shell_script for the span of
    /// an in-process child shell's run (rubash#2236): a kill delivery
    /// addressed to the hosting process's own pid from inside the
    /// child is judged by the CHILD, not delivered to the host. GNU
    /// runs the child as its own process, where the same kill(2) can
    /// only terminate the child; the emulation runs the child on this
    /// thread, so an unrouted raise(2) killed the outer shell with the
    /// child's signal. Routed deliveries join the ancestor lane
    /// (ANCESTOR_SIGNALS), whose boundary dispatch
    /// (run_pending_signal_traps) adjudicates against the
    /// then-current — child — trap table without a kernel-disposition
    /// judge: a trapped signal runs the child's action, an untrapped
    /// one ends the child with 128+signal and the parent survives.
    /// Signal 0 probes and
    /// non-adjudicable signals (SIGKILL, stop class) keep the raw
    /// path, the same boundary the ancestor route (#1654) draws.
    static DIRECT_CHILD_ROUTE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The signal of the most recent untrapped-signal adjudication
/// (rubash#2236). run_pending_signal_traps and
/// observe_signals_while_blocked record it when they end a layer with
/// 128+signal, so an in-process child's exit boundary can tell "the
/// child died by signal N" apart from a plain exit and queue the
/// parent's job-death notice, the way a wait(2) status would report
/// it. Cleared by execute_direct_shell_script on entry and taken on
/// exit, so a record can never cross a child boundary in either
/// direction.
static ADJUDICATED_SIGNAL_DEATH: std::sync::Mutex<Option<i32>> = std::sync::Mutex::new(None);

#[cfg(unix)]
pub(crate) fn direct_child_route_active() -> bool {
    DIRECT_CHILD_ROUTE.with(|flag| flag.get())
}

/// RAII arm for the direct-child route (rubash#2236).
pub(crate) struct DirectChildRouteGuard {
    previous: bool,
}

pub(crate) fn arm_direct_child_route() -> DirectChildRouteGuard {
    let previous = DIRECT_CHILD_ROUTE.with(|flag| flag.replace(true));
    DirectChildRouteGuard { previous }
}

impl Drop for DirectChildRouteGuard {
    fn drop(&mut self) {
        DIRECT_CHILD_ROUTE.with(|flag| flag.set(self.previous));
    }
}

pub(crate) fn note_adjudicated_signal_death(signal: i32) {
    *ADJUDICATED_SIGNAL_DEATH
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(signal);
}

pub(crate) fn take_adjudicated_signal_death() -> Option<i32> {
    ADJUDICATED_SIGNAL_DEATH
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take()
}
