//! Runtime platform semantic axis.
//!
//! First slice (`unixwin/rubash#2829`): unified, runtime-parameterized
//! signal name/number table replacing the duplicated per-`#[cfg]` `SIGNALS`
//! tables in `builtins::kill` and `builtins::trap`.
//!
//! GNU Bash source ownership:
//! - `support/mksignames.c` / `support/signames.c:69` (`initialize_signames`)
//! - `builtins/kill.def` / `builtins/trap.def` / `trap.c:236` (`decode_signal`)
//!
//! All real OS syscalls (`libc::kill`, `sigaction`, `strsignal`, etc.) remain
//! behind `#[cfg(...)]` for the compiled host target; only the data-shape
//! signal table is keyed by [`Platform`] at runtime so any host can test
//! Linux, macOS/BSD, Android, and Windows signal semantics directly.

/// Target platform whose shell-level data semantics (signal numbering, etc.)
/// are active for an [`crate::Executor`] / [`crate::shell::ShellState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Platform {
    Linux,
    Android,
    MacOs,
    FreeBsd,
    Windows,
}

impl Default for Platform {
    fn default() -> Self {
        Self::host()
    }
}

/// One positional slot in a platform's signal table (1-based `number`).
///
/// Holes (numbers with no signal name on that platform, e.g. Linux 32/33 or
/// Android 32..=40) have empty `sig_name` and `bare_name` strings, matching
/// GNU `signal_names[]` in `support/signames.c`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SignalEntry {
    pub number: i32,
    pub number_str: &'static str,
    pub sig_name: &'static str,
    pub bare_name: &'static str,
}

#[path = "platform_signals.rs"]
mod signals;
use signals::{ANDROID_SIGNALS, BSD_SIGNALS, LINUX_SIGNALS};

impl Platform {
    /// Compiled host platform.
    pub const fn host() -> Self {
        #[cfg(not(unix))]
        {
            Self::Windows
        }
        #[cfg(target_os = "linux")]
        {
            Self::Linux
        }
        #[cfg(target_os = "android")]
        {
            Self::Android
        }
        #[cfg(target_os = "macos")]
        {
            Self::MacOs
        }
        #[cfg(target_os = "freebsd")]
        {
            Self::FreeBsd
        }
        #[cfg(all(
            unix,
            not(any(
                target_os = "linux",
                target_os = "android",
                target_os = "macos",
                target_os = "freebsd"
            ))
        ))]
        {
            Self::MacOs
        }
    }

    /// Positional signal table for this platform (index `n - 1` is signal `n`).
    pub const fn signal_table(self) -> &'static [SignalEntry] {
        match self {
            Self::Linux | Self::Windows => LINUX_SIGNALS,
            Self::Android => ANDROID_SIGNALS,
            Self::MacOs | Self::FreeBsd => BSD_SIGNALS,
        }
    }

    /// Bare signal name (without `SIG`, e.g. `"HUP"`, `"RTMIN"`) for `number`,
    /// or `None` for out-of-range numbers and platform holes.
    pub fn signal_name_for_number(self, number: i32) -> Option<&'static str> {
        let index = usize::try_from(number.checked_sub(1)?).ok()?;
        let entry = self.signal_table().get(index)?;
        (!entry.bare_name.is_empty()).then_some(entry.bare_name)
    }

    /// Canonical `SIG`-prefixed trap name (e.g. `"SIGHUP"`, `"SIGRTMIN"`) for
    /// `number`, or `None` for out-of-range numbers and platform holes.
    pub fn signal_trap_name_for_number(self, number: i32) -> Option<&'static str> {
        let index = usize::try_from(number.checked_sub(1)?).ok()?;
        let entry = self.signal_table().get(index)?;
        (!entry.sig_name.is_empty()).then_some(entry.sig_name)
    }

    /// Look up signal number string (e.g. `"15"`) for a bare (non-`SIG`-prefixed)
    /// signal name, matched case-insensitively.
    pub fn signal_number_str_for_bare_name(self, bare_name: &str) -> Option<&'static str> {
        if bare_name.is_empty() {
            return None;
        }
        self.signal_table().iter().find_map(|entry| {
            (!entry.bare_name.is_empty() && entry.bare_name.eq_ignore_ascii_case(bare_name))
                .then_some(entry.number_str)
        })
    }

    /// Look up signal number for a signal name (bare or `SIG`-prefixed,
    /// case-insensitive).
    pub fn signal_number_for_name(self, name: &str) -> Option<i32> {
        let bare = if name.len() >= 3 && name[..3].eq_ignore_ascii_case("SIG") {
            &name[3..]
        } else {
            name
        };
        if bare.is_empty() {
            return None;
        }
        self.signal_table().iter().find_map(|entry| {
            (!entry.bare_name.is_empty() && entry.bare_name.eq_ignore_ascii_case(bare))
                .then_some(entry.number)
        })
    }

    /// Platform `SIGCHLD` signal number.
    pub const fn sigchld_number(self) -> i32 {
        match self {
            Self::Linux | Self::Android | Self::Windows => 17,
            Self::MacOs | Self::FreeBsd => 20,
        }
    }

    /// Platform `SIGCONT` signal number.
    pub const fn sigcont_number(self) -> i32 {
        match self {
            Self::Linux | Self::Android | Self::Windows => 18,
            Self::MacOs | Self::FreeBsd => 19,
        }
    }

    /// Platform `SIGTSTP` signal number.
    pub const fn sigtstp_number(self) -> i32 {
        match self {
            Self::Linux | Self::Android | Self::Windows => 20,
            Self::MacOs | Self::FreeBsd => 18,
        }
    }

    /// Platform `SIGQUIT` signal number.
    pub const fn sigquit_number(self) -> i32 {
        3
    }

    /// Platform `SIGINT` signal number.
    pub const fn sigint_number(self) -> i32 {
        2
    }
}

/// Look up signal number for `name` (bare or `SIG`-prefixed, case-insensitive)
/// on `platform`.
pub fn signal_number_for_name(platform: Platform, name: &str) -> Option<i32> {
    platform.signal_number_for_name(name)
}

/// Look up bare signal name (without `SIG`) for `num` on `platform`.
pub fn signal_name_for_number(platform: Platform, num: i32) -> Option<&'static str> {
    platform.signal_name_for_number(num)
}
