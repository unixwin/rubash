//! Cross-thread signal injection (rubash#4249 Phase 1): the
//! `Send + Sync` handle a host's console / Ctrl+C thread holds.
//!
//! [`Session::interrupt`](super::Session::interrupt) and
//! [`Session::inject_signal`](super::Session::inject_signal) take
//! `&mut Session`, and a session is single-threaded by construction
//! (design Q5) — but the code that observes a keyboard interrupt
//! seldom runs on the session's thread: a Windows console control
//! handler runs on a thread the system creates, a GUI host's stop
//! button on its UI thread. [`CancelToken`](super::CancelToken) is
//! cross-thread, but it is deliberately not a signal (no `trap INT`
//! fires, no 128+N status is synthesized). This handle is the
//! signal-shaped twin: what it delivers is a real signal delivery,
//! adjudicated by the engine exactly as the `&mut` faces' deliveries
//! are.
//!
//! The delivery queue is the process's (the same queue the `kill`
//! builtin's self-deliveries and the console hooks feed), so the
//! handle is plain data: it never touches session state from the
//! foreign thread, and the session thread services the delivery at
//! its next command boundary — inside a run, or through
//! [`Session::poll_pending_traps`](super::Session::poll_pending_traps)
//! while the session is idle. Adjudication is GNU's, as documented on
//! [`Session::interrupt`](super::Session::interrupt): a trapped signal
//! runs its trap; an interactive session's untrapped SIGINT is a
//! DISCARD of the current input with status 130 (rubash#1662); a
//! non-interactive untrapped delivery is judged by the platform's
//! disposition rule (on Unix the kernel form, never a queued copy,
//! ends a non-interactive process, so the queued copy is dropped as
//! stale — rubash#1986; on Windows the mailbox delivery is the
//! signal's only form and ends the run with 128+N).

/// SIGINT's number — 2 in every numbering the engine speaks (Linux,
/// the BSDs/macOS, and the Windows mailbox's Linux wire format).
const SIGINT: i32 = 2;

/// A cloneable, `Send + Sync` signal-injection handle for one
/// session's process (rubash#4249 Phase 1; take one from
/// [`Session::interrupt_handle`](super::Session::interrupt_handle)).
///
/// Every clone delivers into the same process-level queue, from any
/// thread; nothing is executed on the calling thread. The calls are
/// ordinary thread-safe code (a mutex-guarded queue push), not
/// async-signal-safe: call them from a normal thread — a Windows
/// console control handler thread qualifies — never from inside a
/// Unix signal handler.
///
/// On Windows, [`InterruptHandle::interrupt`] is exactly the delivery
/// `script_driver::inject_console_ctrl_c` performs for a console
/// `CTRL_C_EVENT`, so a host's console handler can hold this handle
/// instead of reaching the driver hook. On Unix the console hook is a
/// no-op (the kernel already delivered the terminal's SIGINT to the
/// process, and a second copy would double-dispatch); this handle
/// always delivers, because its callers are the interrupt paths that
/// have no kernel delivery behind them (a prompt Ctrl+C read as a
/// keystroke in raw mode, a GUI stop request).
#[derive(Debug, Clone)]
pub struct InterruptHandle {
    _private: (),
}

// The handle's whole contract is that it crosses threads: make the
// auto traits a compile-time fact of the type, not an accident of
// its (empty) field set.
const _: fn() = || {
    fn assert_send_sync<T: Send + Sync + 'static>() {}
    assert_send_sync::<InterruptHandle>();
};

impl InterruptHandle {
    pub(crate) fn new() -> InterruptHandle {
        InterruptHandle { _private: () }
    }

    /// Deliver SIGINT — the keyboard interrupt — to the session's
    /// process: the cross-thread form of
    /// [`Session::interrupt`](super::Session::interrupt), with the
    /// same adjudication (a trapped INT runs its trap at the next
    /// boundary; an interactive session's untrapped INT discards the
    /// current input with status 130). Each call queues one delivery,
    /// and the session's next boundary dispatches every delivery
    /// queued before it.
    pub fn interrupt(&self) {
        self.inject_signal(SIGINT);
    }

    /// Deliver `signal` to the session's process through the engine's
    /// delivery queue — the cross-thread form of
    /// [`Session::inject_signal`](super::Session::inject_signal).
    /// `signal` is in the engine's numbering for this build (the
    /// numbers `kill -l` prints).
    pub fn inject_signal(&self, signal: i32) {
        crate::builtins::kill::queue_self_signal(signal);
    }
}
