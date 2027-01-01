//! Redirection pins. Keep each former target name as a test filter.
#[path = "compat_redir/redir_clobber_readwrite.rs"]
mod redir_clobber_readwrite;

#[path = "compat_redir/redir_fast_lanes.rs"]
mod redir_fast_lanes;

#[path = "compat_redir/redir_exec_parked_fd.rs"]
mod redir_exec_parked_fd;

#[cfg(unix)]
mod common;
#[path = "compat_redir/function_dynamic_fd.rs"]
mod function_dynamic_fd;
