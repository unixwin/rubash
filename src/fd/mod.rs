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

#[cfg(windows)]
#[allow(dead_code)] // Refs #4206: the FdTable harness + Windows-only helpers; separate slice
pub(crate) mod windows_impl;

#[cfg(windows)]
pub use windows_impl::*;

#[cfg(unix)]
pub(crate) mod unix;

#[cfg(unix)]
pub use unix::*;

#[cfg(any(windows, test))]
pub(crate) const WIN_ENABLE_LINE_INPUT: u32 = 0x0002;
#[cfg(any(windows, test))]
pub(crate) const WIN_ENABLE_ECHO_INPUT: u32 = 0x0004;
#[cfg(any(windows, test))]
pub(crate) const WIN_ENABLE_VIRTUAL_TERMINAL_INPUT: u32 = 0x0200;

/// Compute the `(preferred, fallback)` Win32 console input modes for
/// per-character `read` (`enter_console_onechar_mode`, Refs #5199 /
/// niubash#1391).
///
/// Clears `ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT` so `ReadFile` returns
/// immediately per keystroke, and sets `ENABLE_VIRTUAL_TERMINAL_INPUT` so
/// ConPTY delivers raw ESC / arrow-key sequences (`0x1b`, `[`, `B`, ...)
/// instead of translating them into `UnicodeChar == 0` virtual-key events or
/// swallowing bare `ESC` into Alt-modified keystrokes. `fallback` omits
/// `ENABLE_VIRTUAL_TERMINAL_INPUT` for legacy consoles that reject `0x0200`.
#[cfg(any(windows, test))]
#[inline]
pub(crate) fn windows_console_onechar_modes(saved_mode: u32) -> (u32, u32) {
    let fallback = saved_mode & !(WIN_ENABLE_LINE_INPUT | WIN_ENABLE_ECHO_INPUT);
    let preferred = fallback | WIN_ENABLE_VIRTUAL_TERMINAL_INPUT;
    (preferred, fallback)
}

#[cfg(test)]
mod issue5199_tests {
    use super::{
        windows_console_onechar_modes, WIN_ENABLE_ECHO_INPUT, WIN_ENABLE_LINE_INPUT,
        WIN_ENABLE_VIRTUAL_TERMINAL_INPUT,
    };

    const WIN_ENABLE_PROCESSED_INPUT: u32 = 0x0001;
    const WIN_ENABLE_EXTENDED_FLAGS: u32 = 0x0080;

    #[test]
    fn issue5199_onechar_mode_enables_vt_input_and_preserves_other_bits() {
        let cooked = WIN_ENABLE_PROCESSED_INPUT
            | WIN_ENABLE_LINE_INPUT
            | WIN_ENABLE_ECHO_INPUT
            | WIN_ENABLE_EXTENDED_FLAGS;
        let (preferred, fallback) = windows_console_onechar_modes(cooked);

        assert_eq!(preferred & WIN_ENABLE_LINE_INPUT, 0);
        assert_eq!(preferred & WIN_ENABLE_ECHO_INPUT, 0);
        assert_ne!(preferred & WIN_ENABLE_VIRTUAL_TERMINAL_INPUT, 0);
        assert_ne!(preferred & WIN_ENABLE_PROCESSED_INPUT, 0);
        assert_ne!(preferred & WIN_ENABLE_EXTENDED_FLAGS, 0);

        assert_eq!(fallback & WIN_ENABLE_LINE_INPUT, 0);
        assert_eq!(fallback & WIN_ENABLE_ECHO_INPUT, 0);
        assert_eq!(fallback & WIN_ENABLE_VIRTUAL_TERMINAL_INPUT, 0);
        assert_ne!(fallback & WIN_ENABLE_PROCESSED_INPUT, 0);
        assert_ne!(fallback & WIN_ENABLE_EXTENDED_FLAGS, 0);
    }

    #[test]
    fn issue5199_onechar_mode_idempotent_when_vt_input_already_set() {
        let already_vt = WIN_ENABLE_PROCESSED_INPUT
            | WIN_ENABLE_LINE_INPUT
            | WIN_ENABLE_ECHO_INPUT
            | WIN_ENABLE_VIRTUAL_TERMINAL_INPUT;
        let (preferred, fallback) = windows_console_onechar_modes(already_vt);

        assert_eq!(
            preferred,
            WIN_ENABLE_PROCESSED_INPUT | WIN_ENABLE_VIRTUAL_TERMINAL_INPUT
        );
        assert_eq!(fallback, preferred);
    }
}
