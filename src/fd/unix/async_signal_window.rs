//! rubash#2925: leave the parent a bounded chance to signal a fresh
//! async child before setup_async_signals (execute_cmd.c:5709). Once
//! the parent blocks waiting for that child, it cannot issue another
//! immediate kill. End the grace period then, without sending a signal
//! or consuming a child status. Use the raw futex timeout only on
//! 64-bit Linux, where the kernel and libc timespec layouts agree.

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
use std::{ptr::NonNull, sync::atomic::AtomicU32};

#[derive(Debug)]
pub(crate) struct AsyncSignalWindow {
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    word: Option<NonNull<AtomicU32>>,
}

// SAFETY: the mapping is process-wide and only accessed atomically.
// Each process owns its own mapping after fork, through drop or exec.
unsafe impl Send for AsyncSignalWindow {}
unsafe impl Sync for AsyncSignalWindow {}

impl AsyncSignalWindow {
    pub(crate) fn new() -> Self {
        Self {
            #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
            word: {
                // A zero-filled, page-aligned shared futex word. Unlike a
                // pipe, this doesn't reserve a shell fd for each live job.
                let ptr = unsafe {
                    libc::mmap(
                        std::ptr::null_mut(),
                        size_of::<AtomicU32>(),
                        libc::PROT_READ | libc::PROT_WRITE,
                        libc::MAP_ANONYMOUS | libc::MAP_SHARED,
                        -1,
                        0,
                    )
                };
                if ptr == libc::MAP_FAILED {
                    None
                } else {
                    NonNull::new(ptr.cast())
                }
            },
        }
    }

    /// Child, post-fork. Only raw syscalls here. FUTEX_WAIT checks for
    /// zero atomically with sleeping, so a release before this call works
    /// just as well as one during it.
    pub(crate) fn wait(&self) {
        let delay = libc::timespec {
            tv_sec: 0,
            tv_nsec: 5_000_000,
        };
        #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
        if let Some(word) = self.word {
            let rc = unsafe {
                libc::syscall(libc::SYS_futex, word.as_ptr(), libc::FUTEX_WAIT, 0, &delay)
            };
            if rc == 0
                || matches!(
                    std::io::Error::last_os_error().raw_os_error(),
                    Some(libc::EAGAIN | libc::EINTR | libc::ETIMEDOUT)
                )
            {
                return;
            }
        }
        // Other Unix targets, mapping failure or unavailable futex.
        unsafe { libc::nanosleep(&delay, std::ptr::null_mut()) };
    }

    pub(crate) fn release(self) {
        #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
        if let Some(word) = self.word {
            // SAFETY: self keeps the mapping alive for both operations.
            unsafe {
                word.as_ref().store(1, std::sync::atomic::Ordering::Release);
                libc::syscall(libc::SYS_futex, word.as_ptr(), libc::FUTEX_WAKE, 1);
            }
        }
    }
}

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
impl Drop for AsyncSignalWindow {
    fn drop(&mut self) {
        if let Some(word) = self.word {
            // SAFETY: this is the sole owner in this process. The child
            // retains its mapping even if the parent drops first.
            unsafe { libc::munmap(word.as_ptr().cast(), size_of::<AtomicU32>()) };
        }
    }
}
