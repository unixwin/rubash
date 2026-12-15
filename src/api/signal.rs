//! The `Send + Sync` console-signal injection handle (rubash#4249
//! Phase 1, the face unixwin/niubash#1121's cross-thread SIGINT row
//! retires behind).
//!
//! A [`Session`] is `!Send`, and the signal faces it carries
//! (`Session::interrupt` / `Session::inject_signal`) need `&mut` —
//! but a Windows console control handler, a console-close funnel or
//! an input watch runs on a thread that holds no session at all.
//! Hosts used to reach the driver module's console hooks directly
//! for exactly those callers. This module is the contract form of
//! the same three notes: a zero-size handle whose methods delegate
//! to the engine's process-level channels, callable from any
//! thread.
//!
//! The channels are the engine's process-level ones (the signal
//! mailbox and the console-stop / console-quit windows), so a handle
//! is not pinned to the session it was obtained from: every session
//! of this process shares them, the same way the kernel shares one
//! console. The handle exists so the host's name for the face is a
//! contract type rather than a driver function, and so the
//! API-ledger census records the consumption.

/// The `Send + Sync` console-signal injection handle (see the
/// [module docs](self) for the shape's reason).
///
/// Obtain it from a session ([`Session::console_signal_handle`]) or
/// construct it directly — the channels are process-level, so both
/// spellings reach the same engine state. Obtain-from-session is
/// the census-facing form; direct construction serves hosts whose
/// handler threads predate any session.
///
/// [`Session::console_signal_handle`]: crate::api::Session::console_signal_handle
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConsoleSignalHandle;

// The handle crosses thread boundaries by design (a console control
// handler thread never owns the session); the zero-size type is
// trivially Send + Sync, and the assertion keeps that promise
// load-bearing if the type ever grows state.
const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ConsoleSignalHandle>();
};

impl ConsoleSignalHandle {
    /// A handle for this process's engine channels. Identical to
    /// [`Default::default`]; the explicit constructor is the
    /// call-site spelling (matching [`crate::api::CancelToken`]).
    pub fn new() -> ConsoleSignalHandle {
        ConsoleSignalHandle
    }

    /// Note a console Ctrl+C in the engine's signal mailbox so its
    /// in-process waits (the virtual `sleep`, the sliced external
    /// waits) see the interrupt. This is the note the host's own
    /// console control handler forwards after it decided to swallow
    /// the event; it queues no prompt-side SIGINT by itself and
    /// never kills the shell. On Unix this is a no-op by design:
    /// the kernel backend already receives the process's SIGINT.
    ///
    /// The session-scoped spelling of the same note is
    /// [`Session::interrupt`], which queues a real SIGINT through
    /// the delivery machinery (traps dispatch, 130 statuses) and
    /// needs `&mut Session` — the two faces differ exactly there.
    ///
    /// [`Session::interrupt`]: crate::api::Session::interrupt
    pub fn console_interrupt(&self) {
        crate::script_driver::inject_console_ctrl_c();
    }

    /// Offer a console Ctrl+Z (the terminal's SIGTSTP keypress) to
    /// the engine's stop face and report whether it took it
    /// (rubash#3467). The keypress is addressed to the foreground
    /// JOB, never to the shell: `true` means a stoppable foreground
    /// wait (an external command, the emulated `sleep`, `fg`'s
    /// wait) held an open stop window at call time and its job
    /// stopped (`[N]+  Stopped …`, `$?` 148, resumable with
    /// `fg`/`bg`); `false` means the shell itself held the terminal
    /// and the request was dropped, as GNU's interactive shell
    /// ignores SIGTSTP for itself. A TSTP trap is never consulted.
    /// On Unix this always answers `false` by design: the kernel
    /// delivers SIGTSTP to the foreground process group and
    /// `waitpid` reports the stop — there is no console keypress to
    /// forward.
    ///
    /// The boolean is the synchronous half of the host's handshake
    /// (unixwin/niubash#1139): the watch consumes its queued key
    /// record only on `true`, and leaves it queued on `false` for
    /// the re-offer. Only the engine can answer — the stoppable
    /// waits are engine-owned, invisible outside it.
    pub fn offer_console_stop(&self) -> bool {
        crate::script_driver::inject_console_ctrl_z()
    }

    /// Offer a console Ctrl+\ (`0x1c`, the terminal's SIGQUIT) to
    /// the engine's foreground-quit face and report whether it took
    /// it (rubash#4607, the Ctrl+\ twin of
    /// [`ConsoleSignalHandle::offer_console_stop`]). `true` means an
    /// interactive foreground wait held an open quit window, the
    /// request landed on that wait's job and the job dies with
    /// `$? = 131` and a `Quit` notice while the shell survives;
    /// `false` means the shell itself held the terminal (prompt
    /// idle) or SIGQUIT is ignored (`trap '' QUIT`) and the press is
    /// a no-op (GNU's interactive SIG_IGN, sig.c:333). The request
    /// never enters the shell's self-signal mailbox, so a QUIT trap
    /// never fires for it and a `false` answer is safe to drop. On
    /// Unix this always answers `false` by design: the kernel
    /// delivers SIGQUIT to the foreground process group itself.
    pub fn offer_console_quit(&self) -> bool {
        crate::script_driver::inject_console_ctrl_quit()
    }
}
