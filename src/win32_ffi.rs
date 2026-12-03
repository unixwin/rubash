//! Adapters between the fd layer's handle carrier (`crate::fd::HANDLE`: an
//! `isize`, so descriptor tables stay `Send + Sync`) and the `windows-sys`
//! `HANDLE` (a raw pointer) that Win32 calls take. rubash#4206: Win32
//! functions, structures, constants and handle sentinels come from
//! `windows-sys` only — this module adapts the carrier, it declares no
//! Win32 item of its own.

use windows_sys::Win32::Foundation::{HANDLE as SysHandle, INVALID_HANDLE_VALUE};

/// fd-layer handle → `windows-sys` HANDLE.
#[inline]
pub(crate) fn sys_handle(handle: isize) -> SysHandle {
    handle as SysHandle
}

/// `windows-sys` HANDLE → fd-layer handle.
#[inline]
pub(crate) fn local_handle(handle: SysHandle) -> isize {
    handle as isize
}

/// Whether an fd-layer handle names an object. Win32 APIs report "no
/// handle" as either NULL or `INVALID_HANDLE_VALUE` depending on the API
/// (GetStdHandle can return both), so a live handle is neither.
#[inline]
pub(crate) fn is_live_handle(handle: isize) -> bool {
    let handle = sys_handle(handle);
    !handle.is_null() && handle != INVALID_HANDLE_VALUE
}
