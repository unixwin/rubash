//! bash-rs - A Rust implementation of GNU Bash
//!
//! This crate provides a complete implementation of a POSIX-compatible shell.

#[cfg(feature = "alloc-counter")]
pub mod alloc_counter;
pub mod api;
pub mod build_info;
pub mod builtins;
pub mod console_readline;
pub(crate) mod debugger;
pub mod executor;
pub mod expand;
#[cfg(any(test, debug_assertions))]
pub mod fault_injection;
#[cfg(not(any(test, debug_assertions)))]
pub(crate) mod fault_injection;
#[cfg(any(windows, unix))]
pub(crate) mod fd;
pub mod history;
// rubash#4207: history expansion lives in the `rubash-history-expand`
// workspace crate (`crates/history-expand`, std-only, no backward edge
// into the shell). This re-export keeps `rubash::history_expand` and
// every internal `crate::history_expand` call site unchanged.
pub use rubash_history_expand as history_expand;
pub mod invocation;
// rubash#4207: job-table semantics live in the `rubash-jobs` workspace
// crate (`crates/jobs`, std-only, no backward edge into the shell).
// This re-export keeps `rubash::jobs` and every internal `crate::jobs`
// call site unchanged.
pub use rubash_jobs as jobs;
pub mod lexer;
pub mod locale;
pub mod parser;
pub mod platform;
// rubash#4207: POSIX/Win32 strerror formatting lives in the
// `rubash-posix-errors` workspace crate (`crates/posix-errors`,
// std-only, no backward edge into the shell). This re-export keeps
// `rubash::posix_errors` and every internal `crate::posix_errors`
// call site unchanged.
pub use rubash_posix_errors as posix_errors;
pub mod proc_vfs;
pub mod readline_editor;
pub mod script_driver;
pub mod shell;
pub(crate) mod signals;
pub mod special_paths;
pub(crate) mod stack_growth;
// rubash#4207: TokStr lives in the `rubash-token-str` workspace crate
// (`crates/token-str`, std-only, no backward edge into the shell). This
// re-export keeps the `rubash::token_str` public path and every internal
// `crate::token_str` call site exactly where they were before the split.
pub use rubash_token_str as token_str;
pub mod usage;
#[cfg(windows)]
pub(crate) mod win32_ffi;
pub(crate) mod winuxcmd_fifo;
// Byte-pin gate for the vendored ecosuite fixture trees. Test-only: it
// reads `tests/fixtures/` from the crate root at run time, so it is not a
// compile-time input of the library.
#[cfg(test)]
mod ecosuite_pin_tests;

// The DAP frontend entry points (1.5.0 debugger design section
// 13; PLAN row 10): the one part of the debugger the binaries and
// embedding hosts dispatch to. The session core stays crate-
// private behind this facade until the API finalization gives it
// a curated public surface.
pub use debugger::{
    run_dap_server, run_dap_stdio, run_debug_cli, run_debug_cli_with_stream, DapLaunchPreset,
    DebugCliPreset,
};

#[cfg(feature = "alloc-counter")]
pub use alloc_counter::{alloc_stats, reset_alloc_stats, AllocStats};

// Re-export commonly used types
#[cfg(windows)]
pub use executor::{ElevationOutput, ElevationRequest, SudoMode};
pub use executor::{ExecuteError, Executor};
pub use lexer::{Token, TokenKind};
pub use locale::decode_to_visible_text;
pub use parser::{Ast, CommandNode, Redirect};
pub use platform::Platform;
