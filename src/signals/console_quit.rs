//! rubash#4607 — the console Ctrl-\ (`SIGQUIT`) foreground channel (companion
//! to niubash#1215 DT3, mirroring rubash#3467's `console_stop`).
//!
//! A console `Ctrl-\` is the terminal's `SIGQUIT`, and GNU never lets an
//! interactive shell die from it (`sig.c:333` sets `SIGQUIT` to `SIG_IGN`
//! for the shell itself). Instead, the terminal driver delivers `SIGQUIT` to
//! the foreground job's process group: the foreground child dies by `SIGQUIT`
//! (`$? = 131`, `Quit` notice), while the shell survives and returns to its
//! prompt. With no foreground job the shell owns the terminal, the `Ctrl-\`
//! lands on the shell's own `SIG_IGN`, and nothing happens. A `QUIT` trap the
//! shell installed is NOT fired by a foreground child's `SIGQUIT` death, while
//! `trap '' QUIT` causes children to inherit `SIG_IGN` so they ignore `Ctrl-\`
//! too (until `trap - QUIT` restores default child disposition).
//!
//! Windows has no terminal process groups or `CTRL_QUIT` console control
//! event: the host sees `Ctrl-\` (`0x1c`) as a key record and calls
//! `script_driver::inject_console_ctrl_quit`. This channel stands in for the
//! terminal's foreground process group. Every eligible foreground wait holds a
//! [`ForegroundQuitWindow`] for exactly its span; a `Ctrl-\` becomes a quit
//! request on the innermost held window, and the wait that owns the window
//! terminates its job with `SIGQUIT` (`$? = 131`, `Quit` notice). With no
//! window held the request is dropped and `false` is returned — the shell's
//! `SIG_IGN`. The request never enters the shell's self-signal mailbox.
//!
//! Linearizability: one mutex guards both the window stack and the request
//! flags, and a request is stored inside the entry of the window that was
//! innermost when the delivery took the lock. A `Ctrl-\` that raced the end of
//! one wait therefore dies with that wait's window and can never kill the next
//! command.
//!
//! Unix never arms a window: its foreground waits rely on real process groups
//! and `waitpid`, and the console face is a no-op there. The channel is
//! compiled everywhere so its contract is unit-tested on every target.

#![cfg_attr(unix, allow(dead_code))]

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// One quit-eligible foreground wait in progress.
#[derive(Debug)]
struct WindowEntry {
    generation: u64,
    requested: bool,
}

/// The console quit channel — see the module docs. A type rather than bare
/// statics so the unit tests can drive private instances without racing the
/// process-global one.
#[derive(Debug)]
pub(crate) struct QuitChannel {
    /// Armed windows, innermost last.
    windows: Mutex<Vec<WindowEntry>>,
    next_generation: AtomicU64,
}

impl QuitChannel {
    pub(crate) const fn new() -> Self {
        Self {
            windows: Mutex::new(Vec::new()),
            next_generation: AtomicU64::new(1),
        }
    }

    fn windows(&self) -> MutexGuard<'_, Vec<WindowEntry>> {
        self.windows.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Open a window for one quit-eligible foreground wait; it closes when
    /// the returned guard drops.
    pub(crate) fn arm(&self) -> ForegroundQuitWindow<'_> {
        let generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
        self.windows().push(WindowEntry {
            generation,
            requested: false,
        });
        ForegroundQuitWindow {
            channel: self,
            generation,
        }
    }

    /// Deliver one console `Ctrl-\`: the quit request lands on the innermost
    /// open window (the current foreground job's wait) and the call returns
    /// `true`; with no window open it is dropped and the call returns `false`.
    /// Repeated deliveries before the wait polls coalesce into one request.
    pub(crate) fn request_quit(&self) -> bool {
        match self.windows().last_mut() {
            Some(window) => {
                window.requested = true;
                true
            }
            None => false,
        }
    }
}

/// The span of one quit-eligible foreground wait (see the module docs).
/// The wait polls [`ForegroundQuitWindow::take_request`] between its slices;
/// dropping the guard closes the window and discards a request it never
/// consumed.
#[must_use = "the quit window is open only while the guard is held"]
#[derive(Debug)]
pub(crate) struct ForegroundQuitWindow<'a> {
    channel: &'a QuitChannel,
    generation: u64,
}

impl ForegroundQuitWindow<'_> {
    /// Consume this window's pending quit request, if any.
    pub(crate) fn take_request(&self) -> bool {
        self.channel
            .windows()
            .iter_mut()
            .find(|window| window.generation == self.generation)
            .is_some_and(|window| std::mem::replace(&mut window.requested, false))
    }
}

impl Drop for ForegroundQuitWindow<'_> {
    fn drop(&mut self) {
        let generation = self.generation;
        self.channel
            .windows()
            .retain(|window| window.generation != generation);
    }
}

static CONSOLE_QUIT_CHANNEL: QuitChannel = QuitChannel::new();

/// The process-global channel the console `Ctrl-\` face feeds and eligible
/// foreground waits arm.
pub(crate) fn console_quit_channel() -> &'static QuitChannel {
    &CONSOLE_QUIT_CHANNEL
}

#[cfg(test)]
mod tests {
    use super::QuitChannel;

    #[test]
    fn a_quit_with_no_window_open_is_dropped() {
        let channel = QuitChannel::new();
        assert!(
            !channel.request_quit(),
            "no foreground wait: the shell's SIG_IGN drops the Ctrl-\\"
        );
        let window = channel.arm();
        assert!(
            !window.take_request(),
            "a Ctrl-\\ delivered before the wait began must not kill its job"
        );
    }

    #[test]
    fn a_quit_reaches_the_open_window_once() {
        let channel = QuitChannel::new();
        let window = channel.arm();
        assert!(!window.take_request());
        assert!(channel.request_quit());
        assert!(
            channel.request_quit(),
            "a second Ctrl-\\ before the poll coalesces"
        );
        assert!(window.take_request());
        assert!(
            !window.take_request(),
            "the poll that acts on the request consumes it"
        );
    }

    #[test]
    fn an_unconsumed_quit_dies_with_its_window() {
        let channel = QuitChannel::new();
        let first = channel.arm();
        assert!(channel.request_quit());
        drop(first);
        assert!(
            !channel.request_quit(),
            "between the two waits the shell owns the terminal"
        );
        let second = channel.arm();
        assert!(
            !second.take_request(),
            "the first wait's Ctrl-\\ leaked into the next command"
        );
        assert!(channel.request_quit());
        assert!(second.take_request());
    }

    #[test]
    fn the_innermost_window_takes_the_quit() {
        let channel = QuitChannel::new();
        let outer = channel.arm();
        let inner = channel.arm();
        assert!(channel.request_quit());
        assert!(!outer.take_request());
        assert!(inner.take_request());
        drop(inner);
        assert!(channel.request_quit());
        assert!(outer.take_request());
    }

    #[test]
    fn closing_an_outer_window_first_keeps_the_inner_one_open() {
        let channel = QuitChannel::new();
        let outer = channel.arm();
        let inner = channel.arm();
        drop(outer);
        assert!(channel.request_quit());
        assert!(inner.take_request());
        drop(inner);
        assert!(!channel.request_quit());
    }

    #[test]
    fn cross_thread_deliveries_never_outlive_the_windows() {
        let channel = std::sync::Arc::new(QuitChannel::new());
        let host = {
            let channel = std::sync::Arc::clone(&channel);
            std::thread::spawn(move || {
                let mut delivered = 0usize;
                for _ in 0..2000 {
                    if channel.request_quit() {
                        delivered += 1;
                    }
                }
                delivered
            })
        };
        for _ in 0..500 {
            let window = channel.arm();
            let _ = window.take_request();
        }
        let _ = host.join().expect("host thread panicked");
        assert!(!channel.request_quit());
        let final_window = channel.arm();
        assert!(!final_window.take_request());
    }
}
