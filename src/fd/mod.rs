//! fd layer dispatcher (Q12, docs/TASKBOARD Q12).
//!
//! Two engine landings behind one consumer surface:
//!   - `windows_impl`: the raw-HANDLE table (governance doc 3.6, layer 3).
//!     HANDLE = win32 handle; handle inheritance is opt-in per handle.
//!   - `unix`: POSIX translation. HANDLE = RawFd; fork inherits everything,
//!     `dup` shares the open file description, so the table's core invariant
//!     ("duplicate shares the file offset") is kernel-native.
//!
//! Consumers import `crate::fd::*` unchanged on both platforms.

#[cfg(windows)]
#[allow(dead_code)] // Refs #4206: the FdTable harness + Windows-only helpers; separate slice
pub(crate) mod windows_impl;

#[cfg(windows)]
pub use windows_impl::*;

#[cfg(unix)]
pub(crate) mod unix;

#[cfg(unix)]
pub use unix::*;

/// A redirect's socket takes its own platform-specific send path.
pub(crate) fn write_redirect_for_fd(
    fd: u32,
    file: &RedirectFile,
    bytes: &[u8],
) -> std::io::Result<()> {
    #[cfg(windows)]
    if file.is_socket() {
        return file.write_all(bytes);
    }
    write_all_with_fd(Some(fd), file.as_raw(), bytes)
}
