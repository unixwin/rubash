//! Foreground SIGINT guards, spawn-error diagnostics, and `env` command helpers.

mod env_command;
#[cfg(unix)]
mod raw_fork;
mod sigint_guards;
mod spawn_diag;

#[allow(unused_imports)]
pub(super) use env_command::*;
#[cfg(unix)]
#[allow(unused_imports)]
pub(super) use raw_fork::*;
#[allow(unused_imports)]
pub(super) use sigint_guards::*;
#[allow(unused_imports)]
pub(super) use spawn_diag::*;

#[cfg(unix)]
#[allow(unused_imports)]
pub(in crate::executor) use sigint_guards::{
    fg_forward_drain, foreground_sigint_needs_protection, ForegroundBuiltinSigintGuard,
    ForegroundWaitSigintGuard,
};
#[cfg(unix)]
#[allow(unused_imports)]
pub(in crate::executor) use spawn_diag::is_enoexec_candidate;

#[allow(unused_imports)]
pub(crate) use sigint_guards::wait_fg_child_draining;
#[allow(unused_imports)]
pub(crate) use spawn_diag::{slash_command_execve_error_message, spawn_error_diagnostic};
