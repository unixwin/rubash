/// RAII guard: SIGPIPE blocked on the current thread while alive.
/// The startup reset (rubash#1333) puts SIGPIPE at SIG_DFL for the
/// shell process itself — GNU parity for the shell's own writes and
/// for signal delivery. But an in-process pipeline member SHARES
/// this process, while GNU forks every member
/// (execute_cmd.c:2620): a member's write to a closed pipe kills
/// only the member there. Blocking SIGPIPE for the duration of a
/// member's execution (and on short-lived payload-writer threads)
/// makes those writes fail with EPIPE instead, and the stage
/// machinery converts the failure into the member's 141 status —
/// the model the pre-#1333 process-wide SIG_IGN provided
/// implicitly (niubash#345 producers must not take the shell down).
pub struct SigpipeBlockGuard {
    previous: libc::sigset_t,
}

impl SigpipeBlockGuard {
    fn new() -> Self {
        let mut set: libc::sigset_t = unsafe { std::mem::zeroed() };
        let mut previous: libc::sigset_t = unsafe { std::mem::zeroed() };
        unsafe {
            libc::sigemptyset(&mut set);
            libc::sigaddset(&mut set, libc::SIGPIPE);
            libc::pthread_sigmask(libc::SIG_BLOCK, &set, &mut previous);
        }
        Self { previous }
    }
}

impl Drop for SigpipeBlockGuard {
    fn drop(&mut self) {
        unsafe {
            // A write to a broken pipe with SIGPIPE blocked returns
            // EPIPE but the kernel still leaves the signal PENDING
            // for this thread; it would deliver the instant the mask
            // clears and kill the shell for what was only a member's
            // broken pipe. When the restored mask leaves SIGPIPE
            // unblocked (outermost guard), consume a pending
            // SIGPIPE first. Nested guards restore a still-blocked
            // mask and skip the drain — the outer guard owns it.
            if libc::sigismember(&self.previous, libc::SIGPIPE) == 0 {
                let mut set: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut set);
                libc::sigaddset(&mut set, libc::SIGPIPE);
                dequeue_pending_sigpipe(&set);
            }
            libc::pthread_sigmask(libc::SIG_SETMASK, &self.previous, std::ptr::null_mut());
        }
    }
}

/// Dequeue a pending SIGPIPE for this thread without ever blocking
/// (SIGPIPE is blocked on the thread at this point, so a pending one
/// just sits in the thread's pending set). Linux/Android spell this
/// `sigtimedwait` with a zero timeout; that call does not exist in
/// Darwin's libc (E0425 there), where the portable equivalent is
/// `sigpending` to test + `sigwait` to consume — sigwait returns
/// immediately because the signal is already pending, and no other
/// thread in this process ever waits on SIGPIPE.
#[cfg(any(target_os = "linux", target_os = "android"))]
unsafe fn dequeue_pending_sigpipe(set: &libc::sigset_t) {
    let timeout = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let _ = libc::sigtimedwait(set, std::ptr::null_mut(), &timeout);
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
unsafe fn dequeue_pending_sigpipe(set: &libc::sigset_t) {
    let mut pending: libc::sigset_t = std::mem::zeroed();
    libc::sigemptyset(&mut pending);
    if libc::sigpending(&mut pending) == 0 && libc::sigismember(&pending, libc::SIGPIPE) == 1 {
        let mut received: libc::c_int = 0;
        let _ = libc::sigwait(set, &mut received);
    }
}

pub(in crate::signals) fn sigpipe_block_guard() -> SigpipeBlockGuard {
    SigpipeBlockGuard::new()
}

/// Block SIGPIPE on the calling thread with no restore (for
/// short-lived writer threads that exit after one payload).
pub(in crate::signals) fn block_sigpipe_on_this_thread() {
    let mut set: libc::sigset_t = unsafe { std::mem::zeroed() };
    unsafe {
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGPIPE);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
    }
}

/// Unblock SIGPIPE on the calling thread (child pre-exec: the
/// pipeline guard's block must not cross an exec).
pub(in crate::signals) fn block_sigpipe_on_this_thread_unblock() {
    let mut set: libc::sigset_t = unsafe { std::mem::zeroed() };
    unsafe {
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGPIPE);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
    }
}
