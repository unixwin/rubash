//! Deterministic (seed-reproducible) fault-injection harness for testing
//! `rubash` resilience across four failure arms (rubash#2811):
//!
//! 1. Nth spawn failure (`NotFound`, `PermissionDenied`, `WouldBlock`, etc.)
//! 2. fd-table watermark / saturation (constrained `RLIMIT_NOFILE` soft limit)
//! 3. `EINTR` storm on read / wait syscall boundaries
//! 4. Write failure (`BrokenPipe`, `ENOSPC`, `EIO`)
//!
//! In production release builds (`not(any(test, debug_assertions))`), every
//! hook compiles to an `#[inline(always)]` no-op with zero runtime state or
//! branches.

#[cfg(any(test, debug_assertions))]
#[path = "fault_injection_active.rs"]
mod active;

#[cfg(any(test, debug_assertions))]
pub(crate) use active::{
    clamp_open_files_limit, maybe_inject_read_eintr, maybe_inject_spawn_error,
    maybe_inject_wait_eintr, maybe_inject_write_fault, spawn_command, write_fault_armed,
};
#[cfg(any(test, debug_assertions))]
pub use active::{FaultArm, FaultPlan, FaultScope, FaultTrace, SplitMix64, WriteFaultKind};

#[cfg(not(any(test, debug_assertions)))]
mod disabled {
    use std::io;

    #[inline(always)]
    pub(crate) fn maybe_inject_spawn_error() -> io::Result<()> {
        Ok(())
    }

    #[inline(always)]
    pub(crate) fn spawn_command(
        cmd: &mut std::process::Command,
    ) -> io::Result<std::process::Child> {
        cmd.spawn()
    }

    #[inline(always)]
    pub(crate) fn clamp_open_files_limit(limit: Option<u32>) -> Option<u32> {
        limit
    }

    #[inline(always)]
    pub(crate) fn maybe_inject_read_eintr() -> io::Result<()> {
        Ok(())
    }

    #[inline(always)]
    pub(crate) fn maybe_inject_wait_eintr() -> io::Result<()> {
        Ok(())
    }

    #[inline(always)]
    pub(crate) fn maybe_inject_write_fault(_fd: Option<u32>) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(not(any(test, debug_assertions)))]
pub(crate) use disabled::{
    clamp_open_files_limit, maybe_inject_read_eintr, maybe_inject_spawn_error,
    maybe_inject_wait_eintr, maybe_inject_write_fault, spawn_command,
};
