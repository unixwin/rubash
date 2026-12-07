//! rubash#3467 — the console ^Z stop channel (companion to niubash#877).
//!
//! A console ^Z is the terminal's SIGTSTP, and GNU never hands it to an
//! interactive shell as a shell signal. make_child puts every
//! foreground job in its own process group and gives that group the
//! terminal (jobs.c:2390 setpgid, jobs.c:2400 give_terminal_to; fg
//! does the same for a resumed job, jobs.c:3917-3918 start_job), so
//! the terminal driver's SIGTSTP reaches the JOB's processes alone.
//! The shell — which ignores SIGTSTP for itself anyway
//! (jobs.c:4949-4957 initialize_job_signals) — learns of the stop only
//! through waitchld's WUNTRACED report while it waits for that job
//! (jobs.c:4077), marks the job JSTOPPED (jobs.c:4336-4343) and ends
//! the wait at 128 + the stop signal (jobs.c:3220-3221). With no
//! foreground job the shell owns the terminal, the ^Z lands on the
//! shell's own SIG_IGN, and nothing happens. A TSTP trap the shell set
//! is never consulted on either path.
//!
//! Windows has no terminal process groups: the host sees ^Z as a key
//! record and calls `script_driver::inject_console_ctrl_z`. This
//! channel stands in for the terminal's foreground process group.
//! Every stoppable foreground wait holds a [`ForegroundStopWindow`]
//! for exactly its span; a ^Z becomes a stop request on the innermost
//! held window, and the wait that owns the window stops its job (the
//! WUNTRACED report's stand-in). With no window held the request is
//! dropped — the shell's SIG_IGN. The request never enters the shell's
//! signal mailbox: that queue carries signals addressed to the shell
//! itself (`kill -TSTP $$`, `Session::inject_signal`) and is judged
//! against the shell's trap table, which is exactly what a console ^Z
//! must not be.
//!
//! Linearizability: one mutex guards both the window stack and the
//! request flags, and a request is stored inside the entry of the
//! window that was innermost when the delivery took the lock. A ^Z
//! that raced the end of one wait therefore dies with that wait's
//! window and can never stop the next command — the interleaving the
//! rubash#3538 review (F1) found in a design that checked the window
//! and wrote the request through two separate atomics.
//!
//! Unix never arms a window: its foreground waits are waitpid
//! WUNTRACED waits on real process groups, and the console face is a
//! no-op there. The channel is compiled everywhere so its contract is
//! unit-tested on every target.

#![cfg_attr(unix, allow(dead_code))]

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// One stoppable foreground wait in progress.
#[derive(Debug)]
struct WindowEntry {
    generation: u64,
    requested: bool,
}

/// The console stop channel — see the module docs. A type rather than
/// bare statics so the unit tests can drive private instances without
/// racing the process-global one.
#[derive(Debug)]
pub(crate) struct StopChannel {
    /// Armed windows, innermost last.
    windows: Mutex<Vec<WindowEntry>>,
    next_generation: AtomicU64,
}

impl StopChannel {
    pub(crate) const fn new() -> Self {
        Self {
            windows: Mutex::new(Vec::new()),
            next_generation: AtomicU64::new(1),
        }
    }

    fn windows(&self) -> MutexGuard<'_, Vec<WindowEntry>> {
        // Every critical section is a single push, retain, or flag
        // write, so a panic elsewhere while the lock was held cannot
        // leave the stack half-updated: a poisoned lock is safe to
        // keep using.
        self.windows.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Open a window for one stoppable foreground wait; it closes when
    /// the returned guard drops.
    pub(crate) fn arm(&self) -> ForegroundStopWindow<'_> {
        let generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
        self.windows().push(WindowEntry {
            generation,
            requested: false,
        });
        ForegroundStopWindow {
            channel: self,
            generation,
        }
    }

    /// Deliver one console ^Z: the stop request lands on the innermost
    /// open window (the current foreground job's wait) and the call
    /// returns true; with no window open it is dropped and the call
    /// returns false. Repeated deliveries before the wait polls
    /// coalesce into one request, as repeated SIGTSTPs coalesce into
    /// one stop.
    pub(crate) fn request_stop(&self) -> bool {
        match self.windows().last_mut() {
            Some(window) => {
                window.requested = true;
                true
            }
            None => false,
        }
    }
}

/// The span of one stoppable foreground wait (see the module docs).
/// The wait polls [`ForegroundStopWindow::take_request`] between its
/// slices; dropping the guard closes the window and discards a request
/// it never consumed.
#[must_use = "the stop window is open only while the guard is held"]
#[derive(Debug)]
pub(crate) struct ForegroundStopWindow<'a> {
    channel: &'a StopChannel,
    generation: u64,
}

impl ForegroundStopWindow<'_> {
    /// Consume this window's pending stop request, if any. A request
    /// the wait could not act on (its job finished in the race) is
    /// consumed all the same: the job it addressed is gone.
    pub(crate) fn take_request(&self) -> bool {
        self.channel
            .windows()
            .iter_mut()
            .find(|window| window.generation == self.generation)
            .is_some_and(|window| std::mem::replace(&mut window.requested, false))
    }
}

impl Drop for ForegroundStopWindow<'_> {
    fn drop(&mut self) {
        let generation = self.generation;
        self.channel
            .windows()
            .retain(|window| window.generation != generation);
    }
}

static CONSOLE_STOP_CHANNEL: StopChannel = StopChannel::new();

/// The process-global channel the console ^Z face feeds and the
/// stoppable foreground waits arm.
pub(crate) fn console_stop_channel() -> &'static StopChannel {
    &CONSOLE_STOP_CHANNEL
}

#[cfg(test)]
mod tests {
    use super::StopChannel;

    #[test]
    fn a_stop_with_no_window_open_is_dropped() {
        let channel = StopChannel::new();
        assert!(
            !channel.request_stop(),
            "no foreground wait: the shell's SIG_IGN drops the ^Z"
        );
        let window = channel.arm();
        assert!(
            !window.take_request(),
            "a ^Z delivered before the wait began must not stop its job"
        );
    }

    #[test]
    fn a_stop_reaches_the_open_window_once() {
        let channel = StopChannel::new();
        let window = channel.arm();
        assert!(!window.take_request());
        assert!(channel.request_stop());
        assert!(
            channel.request_stop(),
            "a second ^Z before the poll coalesces"
        );
        assert!(window.take_request());
        assert!(
            !window.take_request(),
            "the poll that acts on the request consumes it"
        );
    }

    /// The rubash#3538 review F1 interleaving: a ^Z the previous wait
    /// never consumed dies with that wait's window — the next wait
    /// opens clean, and only a ^Z delivered while IT is open stops it.
    #[test]
    fn an_unconsumed_stop_dies_with_its_window() {
        let channel = StopChannel::new();
        let first = channel.arm();
        assert!(channel.request_stop());
        drop(first);
        assert!(
            !channel.request_stop(),
            "between the two waits the shell owns the terminal"
        );
        let second = channel.arm();
        assert!(
            !second.take_request(),
            "the first wait's ^Z leaked into the next command"
        );
        assert!(channel.request_stop());
        assert!(second.take_request());
    }

    #[test]
    fn the_innermost_window_takes_the_stop() {
        let channel = StopChannel::new();
        let outer = channel.arm();
        let inner = channel.arm();
        assert!(channel.request_stop());
        assert!(!outer.take_request());
        assert!(inner.take_request());
        drop(inner);
        assert!(channel.request_stop());
        assert!(outer.take_request());
    }

    #[test]
    fn closing_an_outer_window_first_keeps_the_inner_one_open() {
        let channel = StopChannel::new();
        let outer = channel.arm();
        let inner = channel.arm();
        drop(outer);
        assert!(channel.request_stop());
        assert!(inner.take_request());
        drop(inner);
        assert!(!channel.request_stop());
    }

    /// Deliveries from another thread (the host's console watch)
    /// either land on a window that is open at that instant or are
    /// dropped; once every window has closed, nothing is pending.
    #[test]
    fn cross_thread_deliveries_never_outlive_the_windows() {
        let channel = std::sync::Arc::new(StopChannel::new());
        let host = {
            let channel = std::sync::Arc::clone(&channel);
            std::thread::spawn(move || {
                let mut delivered = 0usize;
                for _ in 0..2000 {
                    if channel.request_stop() {
                        delivered += 1;
                    }
                }
                delivered
            })
        };
        let mut taken = 0usize;
        for _ in 0..500 {
            let window = channel.arm();
            if window.take_request() {
                taken += 1;
            }
        }
        let delivered = host.join().expect("host thread");
        assert!(taken <= delivered, "a window took a stop nobody delivered");
        assert!(!channel.request_stop(), "a closed window left a request");
        let window = channel.arm();
        assert!(!window.take_request());
    }
}
