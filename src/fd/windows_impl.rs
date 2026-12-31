//! Real-handle POSIX fd table (governance doc 3.6, layer 3 — engine landing).
//!
//! Direct port of `experiments/fork-hybrid/fdtable-poc/src/lib.rs`: a slot
//! array where each slot holds one `FdEntry` carrying a raw Windows HANDLE.
//! Core semantic (empirically verified in the POC):
//! **DuplicateHandle duplicates share the source handle's file offset**
//! (both refer to the same kernel file object), which is exactly what GNU
//! bash's fork+dup2 fd semantics need (`dup` in POSIX shares the open file
//! description; `open` does not).
//!
//! Shell-level operations modeled:
//!   - `open`  — CreateFileW / pipe end installed in a slot
//!   - `dup`   — DuplicateHandle (n>&m / <&m / >&m)
//!   - `close` — CloseHandle
//!   - `query` — slot inspection
//!   - `fork_table` — subshell: the whole table duplicated handle-by-handle
//!     (fork copies the fd table, not the file objects)
//!
//! Windows edge case carried over from the POC: a drained anonymous pipe
//! whose write end is closed reports ERROR_BROKEN_PIPE (109) from ReadFile
//! instead of a zero-byte read — `read_n` maps 109 to logical EOF.
//!
//! FFI boundary (rubash#4206): every Win32 function, structure and constant
//! comes from `windows-sys`; the local `sys_*` helpers are snake-case
//! adapters that cross the `isize` handle carrier through
//! `crate::win32_ffi`. Nothing here re-declares a Win32 item, so this module
//! needs no lint suppression.

use crate::win32_ffi::{local_handle, sys_handle};
use std::ffi::c_void;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows_sys::Win32::Networking::WinSock::closesocket;

// clippy::upper_case_acronyms: HANDLE/BOOL/DWORD keep the Win32 API
// spelling every caller and doc reference uses.
#[allow(clippy::upper_case_acronyms)]
pub type HANDLE = isize; // isize so FdEntry/FdTable are Send+Sync
#[allow(clippy::upper_case_acronyms)]
pub type BOOL = i32;
#[allow(clippy::upper_case_acronyms)]
pub type DWORD = u32;

const INVALID_HANDLE_VALUE: HANDLE = -1;
const GENERIC_READ: DWORD = 0x8000_0000;
const GENERIC_WRITE: DWORD = 0x4000_0000;
const FILE_SHARE_READ: DWORD = 0x0000_0001;
const FILE_SHARE_WRITE: DWORD = 0x0000_0002;
// POSIX unlink-while-open: without FILE_SHARE_DELETE Windows refuses to
// delete a file the shell still holds open (GNU redir.tests removes
// $TMPDIR/bash-c while fd 6 is `<>`-open).
const FILE_SHARE_DELETE: DWORD = 0x0000_0004;
const OPEN_EXISTING: DWORD = 3;
const CREATE_ALWAYS: DWORD = 2;
const FILE_ATTRIBUTE_TEMPORARY: DWORD = 0x0000_0100;
const FILE_BEGIN: DWORD = 0;
pub const HANDLE_FLAG_INHERIT: DWORD = 0x0000_0001;
const DUPLICATE_SAME_ACCESS: DWORD = 0x0000_0002;

const FILE_FLAG_BACKUP_SEMANTICS: DWORD = 0x0200_0000;
const FILE_FLAG_DELETE_ON_CLOSE: DWORD = 0x0400_0000;
const FILE_ATTRIBUTE_DIRECTORY: DWORD = 0x0000_0010;
const INVALID_SET_FILE_POINTER: DWORD = u32::MAX;
const INLINE_PIPE_SNAPSHOT_LIMIT: usize = 4096;

// rubash#4206: the Win32 structures in this module are the `windows-sys`
// bindings, not local copies. Hand-written twins are exactly what made one
// Win32 function appear twice with incompatible types and forced the
// crate-wide `clashing_extern_declarations` allow.
pub use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION;

type SysHandle = windows_sys::Win32::Foundation::HANDLE;

#[inline]
unsafe fn sys_security_attributes(attrs: *const SECURITY_ATTRIBUTES) -> *const SECURITY_ATTRIBUTES {
    attrs
}

#[inline]
unsafe fn sys_get_current_process() -> HANDLE {
    local_handle(windows_sys::Win32::System::Threading::GetCurrentProcess())
}

#[inline]
unsafe fn sys_create_file_w(
    name: *const u16,
    access: DWORD,
    share: DWORD,
    sa: *const c_void,
    disposition: DWORD,
    flags: DWORD,
    template: HANDLE,
) -> HANDLE {
    local_handle(windows_sys::Win32::Storage::FileSystem::CreateFileW(
        name,
        access,
        share,
        sa as *const SECURITY_ATTRIBUTES,
        disposition,
        flags,
        sys_handle(template),
    ))
}

#[inline]
unsafe fn sys_create_pipe(
    h_read: *mut HANDLE,
    h_write: *mut HANDLE,
    sa: *const SECURITY_ATTRIBUTES,
    size: DWORD,
) -> BOOL {
    let mut sys_read: SysHandle = std::ptr::null_mut();
    let mut sys_write: SysHandle = std::ptr::null_mut();
    let ok = windows_sys::Win32::System::Pipes::CreatePipe(
        &mut sys_read,
        &mut sys_write,
        sys_security_attributes(sa),
        size,
    );
    if ok != 0 {
        *h_read = local_handle(sys_read);
        *h_write = local_handle(sys_write);
    }
    ok
}

#[inline]
unsafe fn dup_handle_raw(
    h_src_proc: HANDLE,
    h_src: HANDLE,
    h_dst_proc: HANDLE,
    lp_target: *mut HANDLE,
    access: DWORD,
    inherit: BOOL,
    options: DWORD,
) -> BOOL {
    let mut sys_target: SysHandle = std::ptr::null_mut();
    let ok = windows_sys::Win32::Foundation::DuplicateHandle(
        sys_handle(h_src_proc),
        sys_handle(h_src),
        sys_handle(h_dst_proc),
        &mut sys_target,
        access,
        inherit,
        options,
    );
    if ok != 0 {
        *lp_target = local_handle(sys_target);
    }
    ok
}

#[inline]
unsafe fn close_handle_raw(h: HANDLE) -> BOOL {
    windows_sys::Win32::Foundation::CloseHandle(sys_handle(h))
}

#[inline]
unsafe fn sys_read_file(
    h: HANDLE,
    buf: *mut u8,
    n: DWORD,
    read: *mut DWORD,
    overlapped: *mut c_void,
) -> BOOL {
    windows_sys::Win32::Storage::FileSystem::ReadFile(
        sys_handle(h),
        buf,
        n,
        read,
        overlapped as *mut windows_sys::Win32::System::IO::OVERLAPPED,
    )
}

#[inline]
unsafe fn sys_write_file(
    h: HANDLE,
    buf: *const u8,
    n: DWORD,
    written: *mut DWORD,
    overlapped: *mut c_void,
) -> BOOL {
    windows_sys::Win32::Storage::FileSystem::WriteFile(
        sys_handle(h),
        buf,
        n,
        written,
        overlapped as *mut windows_sys::Win32::System::IO::OVERLAPPED,
    )
}

#[inline]
unsafe fn sys_set_file_pointer(h: HANDLE, dist: i32, dist_high: *mut i32, method: DWORD) -> DWORD {
    windows_sys::Win32::Storage::FileSystem::SetFilePointer(sys_handle(h), dist, dist_high, method)
}

#[inline]
unsafe fn sys_set_handle_information(h: HANDLE, mask: DWORD, flags: DWORD) -> BOOL {
    windows_sys::Win32::Foundation::SetHandleInformation(sys_handle(h), mask, flags)
}

#[inline]
unsafe fn sys_get_handle_information(h: HANDLE, flags: *mut DWORD) -> BOOL {
    windows_sys::Win32::Foundation::GetHandleInformation(sys_handle(h), flags)
}

#[inline]
unsafe fn sys_get_file_type(h: HANDLE) -> DWORD {
    windows_sys::Win32::Storage::FileSystem::GetFileType(sys_handle(h))
}

#[inline]
unsafe fn sys_get_final_path_name_by_handle_w(
    h: HANDLE,
    buf: *mut u16,
    len: DWORD,
    flags: DWORD,
) -> DWORD {
    windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW(
        sys_handle(h),
        buf,
        len,
        flags,
    )
}

#[inline]
unsafe fn sys_get_file_information_by_handle(
    h: HANDLE,
    info: *mut BY_HANDLE_FILE_INFORMATION,
) -> BOOL {
    windows_sys::Win32::Storage::FileSystem::GetFileInformationByHandle(sys_handle(h), info)
}

#[inline]
unsafe fn sys_get_console_mode(h: HANDLE, mode: *mut DWORD) -> BOOL {
    windows_sys::Win32::System::Console::GetConsoleMode(sys_handle(h), mode)
}

#[inline]
unsafe fn sys_set_console_mode(h: HANDLE, mode: DWORD) -> BOOL {
    windows_sys::Win32::System::Console::SetConsoleMode(sys_handle(h), mode)
}

#[inline]
unsafe fn sys_wait_for_single_object(h: HANDLE, ms: DWORD) -> DWORD {
    windows_sys::Win32::System::Threading::WaitForSingleObject(sys_handle(h), ms)
}

#[inline]
unsafe fn sys_peek_named_pipe(
    h: HANDLE,
    buf: *mut u8,
    buflen: DWORD,
    bytes_read: *mut DWORD,
    avail: *mut DWORD,
    left: *mut DWORD,
) -> BOOL {
    windows_sys::Win32::System::Pipes::PeekNamedPipe(
        sys_handle(h),
        buf as *mut c_void,
        buflen,
        bytes_read,
        avail,
        left,
    )
}

#[inline]
unsafe fn sys_get_named_pipe_info(
    h: HANDLE,
    flags: *mut DWORD,
    in_size: *mut DWORD,
    out_size: *mut DWORD,
    instances: *mut DWORD,
) -> BOOL {
    windows_sys::Win32::System::Pipes::GetNamedPipeInfo(
        sys_handle(h),
        flags,
        out_size,
        in_size,
        instances,
    )
}

#[inline]
unsafe fn sys_peek_console_input_w(
    h: HANDLE,
    record: *mut INPUT_RECORD,
    length: DWORD,
    read: *mut DWORD,
) -> BOOL {
    windows_sys::Win32::System::Console::PeekConsoleInputW(sys_handle(h), record, length, read)
}

#[inline]
unsafe fn sys_select(
    nfds: i32,
    readfds: *mut windows_sys::Win32::Networking::WinSock::FD_SET,
    writefds: *mut windows_sys::Win32::Networking::WinSock::FD_SET,
    exceptfds: *mut windows_sys::Win32::Networking::WinSock::FD_SET,
    timeout: *const windows_sys::Win32::Networking::WinSock::TIMEVAL,
) -> i32 {
    windows_sys::Win32::Networking::WinSock::select(nfds, readfds, writefds, exceptfds, timeout)
}

#[inline]
unsafe fn sys_get_std_handle(n: DWORD) -> HANDLE {
    local_handle(windows_sys::Win32::System::Console::GetStdHandle(n))
}

#[inline]
unsafe fn sys_nt_query_information_file(
    file_handle: HANDLE,
    io_status_block: *mut [usize; 2],
    file_information: *mut i64,
    length: u32,
    file_information_class: u32,
) -> i32 {
    windows_sys::Wdk::Storage::FileSystem::NtQueryInformationFile(
        sys_handle(file_handle),
        io_status_block as *mut windows_sys::Win32::System::IO::IO_STATUS_BLOCK,
        file_information as *mut c_void,
        length,
        file_information_class as i32,
    )
}

#[inline]
// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
unsafe fn sys_create_process_w(
    app: *const u16,
    cmd: *mut u16,
    pa: *const c_void,
    ta: *const c_void,
    inherit: BOOL,
    flags: DWORD,
    env: *const c_void,
    dir: *const u16,
    si: *const windows_sys::Win32::System::Threading::STARTUPINFOEXW,
    pi: *mut windows_sys::Win32::System::Threading::PROCESS_INFORMATION,
) -> BOOL {
    windows_sys::Win32::System::Threading::CreateProcessW(
        app,
        cmd,
        pa as *const SECURITY_ATTRIBUTES,
        ta as *const SECURITY_ATTRIBUTES,
        inherit,
        flags,
        env,
        dir,
        // lpStartupInfo is LPPROC_THREAD_ATTRIBUTE_LIST-bearing
        // STARTUPINFOW; STARTUPINFOEXW is that header with the attribute
        // list as its tail, so the address is the same.
        si as *const windows_sys::Win32::System::Threading::STARTUPINFOW,
        pi,
    )
}

#[inline]
unsafe fn sys_initialize_proc_thread_attribute_list(
    list: *mut c_void,
    count: DWORD,
    flags: DWORD,
    size: *mut usize,
) -> BOOL {
    windows_sys::Win32::System::Threading::InitializeProcThreadAttributeList(
        list, count, flags, size,
    )
}

#[inline]
unsafe fn sys_update_proc_thread_attribute(
    list: *mut c_void,
    flags: DWORD,
    attr: usize,
    value: *mut c_void,
    size: usize,
    prev: *mut c_void,
    ret_size: *mut usize,
) -> BOOL {
    windows_sys::Win32::System::Threading::UpdateProcThreadAttribute(
        list, flags, attr, value, size, prev, ret_size,
    )
}

#[inline]
unsafe fn sys_delete_proc_thread_attribute_list(list: *mut c_void) {
    windows_sys::Win32::System::Threading::DeleteProcThreadAttributeList(list)
}

#[inline]
unsafe fn sys_get_exit_code_process(h: HANDLE, code: *mut DWORD) -> BOOL {
    windows_sys::Win32::System::Threading::GetExitCodeProcess(sys_handle(h), code)
}

#[inline]
unsafe fn sys_terminate_process(h: HANDLE, code: DWORD) -> BOOL {
    windows_sys::Win32::System::Threading::TerminateProcess(sys_handle(h), code)
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FdEntry {
    pub handle: HANDLE,
    /// inheritable flag mirrors bash's close-on-exec-adjacent bookkeeping;
    /// precise inheritance whitelists use it.
    pub inheritable: bool,
}

impl FdEntry {
    fn mark_inheritable(&mut self) -> Result<(), String> {
        let ok = unsafe {
            sys_set_handle_information(self.handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT)
        };
        if ok == 0 {
            return Err("SetHandleInformation failed".into());
        }
        self.inheritable = true;
        Ok(())
    }

    pub fn is_inheritable(&self) -> bool {
        let mut flags: DWORD = 0;
        unsafe {
            sys_get_handle_information(self.handle, &mut flags) != 0
                && (flags & HANDLE_FLAG_INHERIT) != 0
        }
    }
}

/// POSIX-style fd table: slots 0.. carry `Option<FdEntry>`.
#[derive(Debug, Default)]
pub struct FdTable {
    slots: Vec<Option<FdEntry>>,
}

impl FdTable {
    pub fn new() -> Self {
        Self { slots: Vec::new() }
    }

    fn grow_to(&mut self, slot: usize) {
        if self.slots.len() <= slot {
            self.slots.resize(slot + 1, None);
        }
    }

    /// Install an already-open handle in a slot (replacing any prior entry,
    /// which is closed — POSIX `dup2` semantics).
    pub fn install(&mut self, slot: usize, handle: HANDLE) -> Result<(), String> {
        if handle == INVALID_HANDLE_VALUE || handle == 0 {
            return Err("install: invalid handle".into());
        }
        self.grow_to(slot);
        if let Some(old) = self.slots[slot].take() {
            let _ = close_os_handle(old.handle);
        }
        self.slots[slot] = Some(FdEntry {
            handle,
            inheritable: false,
        });
        Ok(())
    }

    /// `N<file`: open a file for reading into `slot`.
    pub fn open_read(&mut self, slot: usize, path: &str) -> Result<(), String> {
        // Q11 /proc P1 (docs/proc-vfs-plan.md hook B): synthetic /proc files
        // materialize through an anonymous pipe so downstream reads (and any
        // inherited-handle child) see ordinary byte-stream semantics. The
        // write side is closed immediately: a pipe reports EOF once drained,
        // which is exactly the procfs "static snapshot file" behavior. The
        // class judgment and bytes come from the special-path registry
        // (vfs audit §4.5 slice S1/S2), the same entry open_file_read
        // below asks; only the input shape differs (POSIX spelling here,
        // an already-translated Path there).
        if let Some(content) = crate::special_paths::synthetic_proc_content(path) {
            return self.install_read_bytes(slot, &content);
        }
        let wide = to_wide(path);
        let h = unsafe {
            sys_create_file_w(
                wide.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_TEMPORARY,
                0,
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(format!("open_read({path}): CreateFileW failed"));
        }
        self.install(slot, h)
    }

    /// Create a file for writing into `slot`.
    pub fn open_write(&mut self, slot: usize, path: &str) -> Result<(), String> {
        let wide = to_wide(path);
        let h = unsafe {
            sys_create_file_w(
                wide.as_ptr(),
                GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                CREATE_ALWAYS,
                FILE_ATTRIBUTE_TEMPORARY,
                0,
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(format!("open_write({path}): CreateFileW failed"));
        }
        self.install(slot, h)
    }

    /// Anonymous pipe ends installed in two slots.
    pub fn open_pipe(&mut self, read_slot: usize, write_slot: usize) -> Result<(), String> {
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as DWORD,
            lpSecurityDescriptor: std::ptr::null_mut(),
            bInheritHandle: 1,
        };
        let (mut r, mut w): (HANDLE, HANDLE) = (0, 0);
        if unsafe { sys_create_pipe(&mut r, &mut w, &sa, 0) } == 0 {
            return Err("CreatePipe failed".into());
        }
        self.install(read_slot, r)?;
        self.install(write_slot, w)?;
        Ok(())
    }

    /// Q11 /proc P1: install `content` as a drained-pipe snapshot in `slot`.
    /// The write end is closed before returning, so reads hit EOF at content
    /// end -- the procfs static-snapshot behavior -- and the HANDLE remains a
    /// real byte-stream handle for inheritable-child redirection.
    pub fn install_read_bytes(&mut self, slot: usize, content: &[u8]) -> Result<(), String> {
        let handle =
            install_bytes_read_pipe(content).map_err(|err| format!("install_read_bytes: {err}"))?;
        self.install(slot, handle)
    }

    /// `N>&M` / `N<&M`: duplicate the open file description into `slot`.
    /// Both slots then share the kernel file object (and thus the offset).
    pub fn dup(&mut self, from: usize, to: usize) -> Result<(), String> {
        let src = self.query(from).ok_or(format!("dup: fd {from} not open"))?;
        let mut target: HANDLE = 0;
        let ok = unsafe {
            dup_handle_raw(
                sys_get_current_process(),
                src,
                sys_get_current_process(),
                &mut target,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        };
        if ok == 0 {
            return Err(format!("dup {from}->{to}: DuplicateHandle failed"));
        }
        self.install(to, target)
    }

    /// `N<&-`: close a slot. Only this slot's handle is closed; duplicates
    /// in other slots (or other tables) keep the file object alive.
    pub fn close(&mut self, slot: usize) -> Result<(), String> {
        match self.slots.get_mut(slot).and_then(|s| s.take()) {
            Some(entry) => {
                if !close_os_handle(entry.handle) {
                    return Err(format!("close {slot}: close_os_handle failed"));
                }
                Ok(())
            }
            None => Err(format!("close {slot}: fd not open")),
        }
    }

    pub fn query(&self, slot: usize) -> Option<HANDLE> {
        self.slots
            .get(slot)
            .and_then(|s| s.as_ref().map(|e| e.handle))
    }

    pub fn entry(&self, slot: usize) -> Option<&FdEntry> {
        self.slots.get(slot).and_then(|s| s.as_ref())
    }

    pub fn is_open(&self, slot: usize) -> bool {
        self.query(slot).is_some()
    }

    /// Subshell / background job: duplicate every open slot into a fresh
    /// table. The child's handles are duplicates of the same kernel objects,
    /// so offsets stay shared across the boundary — POSIX fork semantics.
    pub fn fork_table(&self) -> Result<FdTable, String> {
        let mut child = FdTable::new();
        child.grow_to(self.slots.len().saturating_sub(1));
        for (i, slot) in self.slots.iter().enumerate() {
            if let Some(entry) = slot {
                let mut target: HANDLE = 0;
                let ok = unsafe {
                    dup_handle_raw(
                        sys_get_current_process(),
                        entry.handle,
                        sys_get_current_process(),
                        &mut target,
                        0,
                        0,
                        DUPLICATE_SAME_ACCESS,
                    )
                };
                if ok == 0 {
                    return Err(format!("fork_table: DuplicateHandle fd {i} failed"));
                }
                child.slots[i] = Some(FdEntry {
                    handle: target,
                    inheritable: entry.inheritable,
                });
            }
        }
        Ok(child)
    }

    /// Handles of the open slots marked inheritable — the spawn whitelist
    /// fed to PROC_THREAD_ATTRIBUTE_HANDLE_LIST.
    pub fn inheritable_handles(&self) -> Vec<HANDLE> {
        self.slots
            .iter()
            .filter_map(|s| s.as_ref())
            .filter(|e| e.inheritable)
            .map(|e| e.handle)
            .collect()
    }

    pub fn mark_inheritable(&mut self, slot: usize) -> Result<(), String> {
        self.grow_to(slot);
        match self.slots[slot].as_mut() {
            Some(e) => e.mark_inheritable(),
            None => Err(format!("mark_inheritable {slot}: fd not open")),
        }
    }

    // ---- convenience I/O ----

    /// Read up to `n` bytes from a slot (advancing the shared offset).
    pub fn read_n(&self, slot: usize, n: usize) -> Result<Vec<u8>, String> {
        let h = self
            .query(slot)
            .ok_or(format!("read: fd {slot} not open"))?;
        read_some(h, n).map_err(|e| format!("read fd {slot}: {e}"))
    }

    pub fn write_all(&self, slot: usize, bytes: &[u8]) -> Result<(), String> {
        let h = self
            .query(slot)
            .ok_or(format!("write: fd {slot} not open"))?;
        write_all(h, bytes).map_err(|e| format!("write fd {slot}: {e}"))
    }

    /// Explicit seek on the shared file object (SetFilePointer).
    pub fn seek(&self, slot: usize, pos: i32) -> Result<(), String> {
        let h = self
            .query(slot)
            .ok_or(format!("seek: fd {slot} not open"))?;
        let r = unsafe { sys_set_file_pointer(h, pos, std::ptr::null_mut(), FILE_BEGIN) };
        if r == 0xFFFF_FFFF {
            return Err(format!("seek fd {slot}: SetFilePointer failed"));
        }
        Ok(())
    }
}

/// Raw ReadFile on a bare HANDLE — child-side accessor for precisely
/// inherited handles passed via whitelists.
///
/// # Safety
/// `h` must be a valid readable HANDLE; `buf`/`n` a valid region.
pub unsafe fn raw_read(h: HANDLE, buf: *mut u8, n: DWORD, got: *mut DWORD) -> BOOL {
    sys_read_file(h, buf, n, got, std::ptr::null_mut())
}

// ---- engine-facing free functions (FdTable-independent) ----

const CREATE_NEW: DWORD = 1;
const OPEN_ALWAYS: DWORD = 4;
const FILE_END: DWORD = 2;

// FILE_FLAG_BACKUP_SEMANTICS (defined with the other file-flag
// constants above) is what lets CreateFileW open a DIRECTORY
// handle (backup/restore semantics).

fn create_file(
    path: &std::path::Path,
    access: DWORD,
    disposition: DWORD,
) -> std::io::Result<HANDLE> {
    create_file_with_flags(path, access, disposition, 0)
}

fn create_file_with_flags(
    path: &std::path::Path,
    access: DWORD,
    disposition: DWORD,
    flags: DWORD,
) -> std::io::Result<HANDLE> {
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let h = unsafe {
        sys_create_file_w(
            wide.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            disposition,
            flags,
            0,
        )
    };
    if h == INVALID_HANDLE_VALUE || h == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(h)
}

/// `N<file` — O_RDONLY equivalent.
pub fn open_file_read(path: &std::path::Path) -> std::io::Result<HANDLE> {
    // Q11 /proc P1 (docs/proc-vfs-plan.md hook B): every redirect-read path
    // funnels through here (FileFd::open_read), so the synthetic /proc files
    // materialize as a drained pipe handle at this single choke point. The
    // class judgment and bytes come from the special-path registry (vfs
    // audit §4.5 slice S1/S2) — the same entry FdTable::open_read asks;
    // the Path-to-POSIX-text conversion below is only this entry's input
    // adaptation, since callers here hold an already-translated Path.
    let posix_text = path.to_string_lossy().replace('\\', "/");
    if let Some(content) = crate::special_paths::synthetic_proc_content(&posix_text) {
        return install_bytes_read_pipe(&content);
    }
    match create_file(path, GENERIC_READ, OPEN_EXISTING) {
        Ok(handle) => Ok(handle),
        Err(error) => {
            // rubash#2101: a directory is a legal input in GNU —
            // redir.c redir_open opens it and the child receives the
            // descriptor; only a READING child fails, with its own
            // diagnostic. CreateFileW refuses directories without
            // FILE_FLAG_BACKUP_SEMANTICS, so the plain open killed
            // the command at redirect time with Permission denied.
            // Retry directories with the flag; every other failure
            // keeps the original error.
            if std::fs::metadata(path).is_ok_and(|meta| meta.is_dir()) {
                create_file_with_flags(
                    path,
                    GENERIC_READ,
                    OPEN_EXISTING,
                    FILE_FLAG_BACKUP_SEMANTICS,
                )
            } else {
                Err(error)
            }
        }
    }
}

/// Materialize a synthetic read snapshot larger than the anonymous pipe
/// buffer into an inheritable delete-on-close temporary file, rewound to
/// offset 0. Avoids the Windows `CreatePipe(nSize=0)` 4 KiB write deadlock
/// on large `/proc` snapshots such as `/proc/self/environ` (rubash#4472).
fn install_bytes_read_temp_file(content: &[u8]) -> std::io::Result<HANDLE> {
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let filename = format!("rubash-proc-snapshot-{}-{seq}.tmp", std::process::id());
    let path = std::env::temp_dir().join(filename);
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as DWORD,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: 1,
    };
    let h = unsafe {
        sys_create_file_w(
            wide.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            (&sa as *const SECURITY_ATTRIBUTES).cast(),
            CREATE_ALWAYS,
            FILE_ATTRIBUTE_TEMPORARY | FILE_FLAG_DELETE_ON_CLOSE,
            0,
        )
    };
    if h == INVALID_HANDLE_VALUE || h == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut offset = 0usize;
    while offset < content.len() {
        let chunk = &content[offset..];
        let to_write = chunk.len().min(DWORD::MAX as usize) as DWORD;
        let mut written: DWORD = 0;
        let ok = unsafe {
            sys_write_file(
                h,
                chunk.as_ptr(),
                to_write,
                &mut written,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 || written == 0 {
            let err = std::io::Error::last_os_error();
            unsafe { close_handle_raw(h) };
            return Err(err);
        }
        offset += written as usize;
    }
    let pos = unsafe { sys_set_file_pointer(h, 0, std::ptr::null_mut(), FILE_BEGIN) };
    if pos == INVALID_SET_FILE_POINTER {
        let err = std::io::Error::last_os_error();
        unsafe { close_handle_raw(h) };
        return Err(err);
    }
    Ok(h)
}

/// Create a readable snapshot handle pre-filled with `content` (procfs
/// static-snapshot semantics). Small payloads ride an anonymous pipe with
/// the write end closed; payloads exceeding the 4 KiB default pipe buffer
/// spill to an inheritable delete-on-close temp file so opening large
/// `/proc` files like `/proc/self/environ` never deadlocks on `WriteFile`
/// (rubash#4472).
fn install_bytes_read_pipe(content: &[u8]) -> std::io::Result<HANDLE> {
    if content.len() > INLINE_PIPE_SNAPSHOT_LIMIT {
        return install_bytes_read_temp_file(content);
    }
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as DWORD,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: 1,
    };
    let (mut r, mut w): (HANDLE, HANDLE) = (0, 0);
    if unsafe { sys_create_pipe(&mut r, &mut w, &sa, INLINE_PIPE_SNAPSHOT_LIMIT as DWORD) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut written: DWORD = 0;
    let write_ok = content.is_empty()
        || unsafe {
            sys_write_file(
                w,
                content.as_ptr(),
                content.len() as DWORD,
                &mut written,
                std::ptr::null_mut(),
            )
        } != 0;
    if !write_ok || written as usize != content.len() {
        let err = std::io::Error::last_os_error();
        unsafe { close_handle_raw(r) };
        unsafe { close_handle_raw(w) };
        return Err(err);
    }
    unsafe { close_handle_raw(w) };
    Ok(r)
}

/// `N>file` / `N>|file` — O_WRONLY|O_CREAT|O_TRUNC.
pub fn open_file_write_trunc(path: &std::path::Path) -> std::io::Result<HANDLE> {
    create_file(path, GENERIC_WRITE, CREATE_ALWAYS)
}

/// `set -C` non-clobber `>` — O_WRONLY|O_CREAT|O_EXCL.
pub fn open_file_create_new(path: &std::path::Path) -> std::io::Result<HANDLE> {
    create_file(path, GENERIC_WRITE, CREATE_NEW)
}

/// niubash#519: whether `path` is a bare DOS device name — CON, CONIN$,
/// CONOUT$, PRN, AUX, NUL, COM1-9, LPT1-9 (optionally under \\.\). These
/// reject FILE_APPEND_DATA at CreateFileW (ERROR_INVALID_PARAMETER): a
/// character device is a byte stream with no file offset, so O_APPEND
/// does not apply to it. A directory-qualified "dir\CON" is a (reserved,
/// differently-failing) file path, not the device.
pub fn is_dos_device_path(path: &std::path::Path) -> bool {
    let name = path.to_string_lossy();
    let name = name.strip_prefix(r"\\.\").unwrap_or(&name);
    if name.is_empty() || name.contains(['/', '\\']) {
        return false;
    }
    let upper = name.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON" | "CONIN$" | "CONOUT$" | "PRN" | "AUX" | "NUL"
    ) || (upper.len() == 4
        && upper.as_bytes()[3].is_ascii_digit()
        && upper.as_bytes()[3] != b'0'
        && (upper.starts_with("COM") || upper.starts_with("LPT")))
}

/// `N>>file` — O_WRONLY|O_CREAT|O_APPEND.
///
/// rubash#4793: MSYS2/Cygwin probes inherited handles with
/// `NtQueryInformationFile(FileAccessInformation)` and requires
/// `FILE_WRITE_DATA` to mark the descriptor writable; handles carrying
/// only `FILE_APPEND_DATA` cause MSYS children (Git Bash and its tools)
/// to fail every write with `EBADF` (`Bad file descriptor`). Open with
/// `GENERIC_WRITE` (which grants both `FILE_WRITE_DATA` and
/// `FILE_APPEND_DATA`) and seek disk files to EOF so writes append
/// rather than overwriting from offset 0.
pub fn open_file_append(path: &std::path::Path) -> std::io::Result<HANDLE> {
    // niubash#519: DOS devices reject FILE_APPEND_DATA and have no file
    // offset; appending to a stream device is a no-op, so GENERIC_WRITE
    // carries `exec 3>>/dev/tty`.
    if is_dos_device_path(path) {
        return open_file_write(path);
    }
    let h = create_file(path, GENERIC_WRITE, OPEN_ALWAYS)?;
    if is_disk_file(h) {
        if let Err(err) = seek_end(h) {
            close_handle(h);
            return Err(err);
        }
    }
    Ok(h)
}

/// Existing-file append open (`O_WRONLY|O_APPEND` without `O_CREAT`)
/// using `GENERIC_WRITE` + EOF seek so inherited handles stay writable
/// by MSYS2/Git Bash children (rubash#4793).
pub fn open_file_append_existing(path: &std::path::Path) -> std::io::Result<HANDLE> {
    if is_dos_device_path(path) {
        return open_file_write(path);
    }
    let h = create_file(path, GENERIC_WRITE, OPEN_EXISTING)?;
    if is_disk_file(h) {
        if let Err(err) = seek_end(h) {
            close_handle(h);
            return Err(err);
        }
    }
    Ok(h)
}

/// GENERIC_WRITE on an existing path — the device-open shape: DOS
/// devices reject FILE_APPEND_DATA and have no file offset for O_TRUNC
/// to act on, so this is what both the append and the readwrite
/// adaptations fall back to (niubash#519).
pub fn open_file_write(path: &std::path::Path) -> std::io::Result<HANDLE> {
    create_file(path, GENERIC_WRITE, OPEN_EXISTING)
}

/// `N<>file` — O_RDWR|O_CREAT.
pub fn open_file_readwrite(path: &std::path::Path) -> std::io::Result<HANDLE> {
    create_file(path, GENERIC_READ | GENERIC_WRITE, OPEN_ALWAYS)
}

/// The unix table copy's slot cursor: handles carry no numbers to choose.
pub(crate) struct DupSlots;

impl DupSlots {
    pub(crate) fn new() -> Self {
        Self
    }
}

/// `N>&M` at the kernel level: the duplicate refers to the same file
/// object, so the file offset stays shared.
pub fn duplicate_handle(h: HANDLE) -> std::io::Result<HANDLE> {
    let mut target: HANDLE = 0;
    let ok = unsafe {
        dup_handle_raw(
            sys_get_current_process(),
            h,
            sys_get_current_process(),
            &mut target,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(target)
}

/// Close a generic OS handle owned by the fd table, dispatching Winsock
/// `SOCKET` handles to `closesocket()` so Winsock's user-space socket table
/// entry is freed rather than leaked behind `CloseHandle()`.
fn close_os_handle(h: HANDLE) -> bool {
    if is_socket_handle(h) {
        unsafe { closesocket(h as usize) == 0 }
    } else {
        unsafe { close_handle_raw(h) != 0 }
    }
}

pub fn close_handle(h: HANDLE) {
    let _ = close_os_handle(h);
}

/// Result of a bounded readability wait on an OS handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadWait {
    Ready,
    Timeout,
}

const FILE_TYPE_DISK: DWORD = 0x0001;
const FILE_TYPE_CHAR: DWORD = 0x0002;
const FILE_TYPE_PIPE: DWORD = 0x0003;
const WAIT_OBJECT_0: DWORD = 0;
const WAIT_TIMEOUT: DWORD = 0x102;

/// GNU builtins/read.def fstat gate (`tmsec = tmusec = 0` on S_ISREG):
/// a regular-file input disables `read -t` entirely.
pub fn is_disk_file(h: HANDLE) -> bool {
    (unsafe { sys_get_file_type(h) }) == FILE_TYPE_DISK
}

/// `(is_pipe_handle, is_disk_file)` for one handle (the unix twin does
/// both with a single fstat; rubash#3232).
pub fn handle_pipe_disk(h: HANDLE) -> (bool, bool) {
    match unsafe { sys_get_file_type(h) } {
        FILE_TYPE_PIPE => (true, false),
        FILE_TYPE_DISK => (false, true),
        _ => (false, false),
    }
}

/// The handle refers to a pipe (FILE_TYPE_PIPE) — GNU test.c's `-p`
/// file test on an fd path (rubash#1467).
pub fn is_pipe_handle(h: HANDLE) -> bool {
    (unsafe { sys_get_file_type(h) }) == FILE_TYPE_PIPE
}

/// rubash#2385: no Windows twin of the unix magic-link open exists —
/// a pipe handle is directional and carries no complementary-open
/// operation — so the alias layer's complementary resolver always
/// declines for kernel pipes here (in-memory channels still resolve;
/// see the unix implementation for the real open).
pub fn complementary_write_file(_h: HANDLE) -> Option<std::fs::File> {
    None
}

/// The handle is a winsock SOCKET: netopen adoption stores the connected
/// `/dev/tcp|udp` endpoint as the fd's raw handle (rubash#1026), and a
/// SOCKET reports FILE_TYPE_PIPE too. Discriminator: GetNamedPipeInfo
/// succeeds only on a named pipe and fails on a socket (the same split
/// libuv's uv_guess_handle uses to separate UV_NAMED_PIPE from UV_TCP),
/// so FILE_TYPE_PIPE + GetNamedPipeInfo failure = socket.
///
/// This matters because the byte primitives below must not serve a socket
/// through ReadFile/WriteFile: rubash#1976 — `exec 3<>/dev/tcp/host/port`
/// opened the connection, then every fd-3 read AND write failed with
/// `Invalid argument` (ERROR_INVALID_PARAMETER): std's sockets are created
/// WSA_FLAG_OVERLAPPED, and a synchronous ReadFile/WriteFile with a NULL
/// OVERLAPPED on an overlapped handle is rejected outright. GNU has one
/// connected socket descriptor serving both directions of any netopen face
/// (redir.c:660 redir_open calls netopen for RF_DEVTCP/RF_DEVUDP whatever
/// the `<`/`>`/`<>` spelling; lib/sh/netopen.c:282 netopen → socket +
/// connect at :178 _netopen4, then plain read(2)/write(2) on that one fd),
/// so the socket API (recv/send) is the correct primitive for BOTH
/// directions here.
pub fn is_socket_handle(h: HANDLE) -> bool {
    if !is_pipe_handle(h) {
        return false;
    }
    let mut junk: DWORD = 0;
    (unsafe { sys_get_named_pipe_info(h, &mut junk, &mut junk, &mut junk, &mut junk) }) == 0
}

/// Run one byte-I/O operation on a socket HANDLE through std's socket API.
/// `TcpStream::from_raw_socket` is only a recv/send carrier for the raw
/// handle — the fd table owns the close (`CloseHandle` / `FdTable`
/// dispatches socket handles to `closesocket`), so this temporary wrapper
/// is `ManuallyDrop` and does not close the socket on return. recv/send work on an overlapped
/// socket regardless of the overlap flag (that is how every std::net
/// endpoint does its I/O), which is exactly what ReadFile/WriteFile cannot
/// do (rubash#1976). A connected UDP endpoint sends the same way; its
/// datagram record buffering (winsock recv discards a datagram larger than
/// the buffer — WSAEMSGSIZE — where POSIX read truncates and GNU serves
/// records from a chunked zreadc buffer) is a read-builtin concern, not a
/// primitive one.
fn socket_io<T>(
    h: HANDLE,
    io: impl FnOnce(&mut std::net::TcpStream) -> std::io::Result<T>,
) -> std::io::Result<T> {
    use std::os::windows::io::FromRawSocket;
    let mut stream = std::mem::ManuallyDrop::new(unsafe {
        std::net::TcpStream::from_raw_socket(h as std::os::windows::io::RawSocket)
    });
    io(&mut stream)
}

/// The filesystem path an open disk-file handle refers to, or None for
/// pipes/consoles/devices. GNU's `open("/proc/self/fd/N", O_RDONLY)` on a
/// regular-file descriptor performs a FRESH open at offset 0, so callers
/// emulating /dev/fd reopen semantics need the path — a dup of the handle
/// would share the writer's file offset instead.
pub fn disk_file_path(h: HANDLE) -> Option<std::path::PathBuf> {
    if !is_disk_file(h) {
        return None;
    }
    let mut buf = vec![0u16; 1024];
    let n =
        unsafe { sys_get_final_path_name_by_handle_w(h, buf.as_mut_ptr(), buf.len() as DWORD, 0) };
    if n == 0 || n as usize >= buf.len() {
        return None;
    }
    buf.truncate(n as usize);
    let path = String::from_utf16_lossy(&buf);
    // VOLUME_NAME_DOS yields \\?\C:\... — strip the device prefix.
    Some(std::path::PathBuf::from(
        path.strip_prefix(r"\\?\").unwrap_or(&path),
    ))
}

/// The isatty() port for `test -t` (GNU test.c → isatty(fd) → a
/// tty-specific ioctl): GetConsoleMode succeeds only on console handles.
/// NUL and other FILE_TYPE_CHAR devices fail it, matching isatty on
/// /dev/null.
pub fn is_console_handle(h: HANDLE) -> bool {
    let mut mode: DWORD = 0;
    (unsafe { sys_get_console_mode(h, &mut mode) }) != 0
}

/// rubash#4470: whether the process has NO controlling terminal — none
/// of the three standard handles is a console (the same GetConsoleMode
/// judgment `test -t` makes on each fd). POSIX associates a controlling
/// terminal with the session and open("/dev/tty") fails ENXIO when the
/// association is absent; Windows has no such association — a console
/// may exist and `\\.\CON` may open without the process actually having
/// a terminal to call its own (auto-allocated hidden consoles, harness
/// spawns with piped stdio) — so the shell's honest port of "has a
/// controlling terminal" is the judgment every other terminal face
/// (`test -t`, interactive establishment) already makes. Consumers gate
/// `/dev/tty` opens on this before the CON mapping can bind: without a
/// controlling terminal the open fails ENXIO instead of silently
/// succeeding and pointing writes wherever the console goes (reported
/// as stdout pollution) or blocking readers forever.
pub fn controlling_terminal_missing() -> bool {
    !(is_console_handle(process_std_handle(0))
        || is_console_handle(process_std_handle(1))
        || is_console_handle(process_std_handle(2)))
}

/// True when the console input handle is in line-input (cooked) mode.
/// A cooked Windows console has no VEOF of its own: conhost assembles a
/// line and hands its bytes — Ctrl-D included — to ReadFile as data,
/// where a Unix canonical line discipline would have turned the same
/// keystroke into an EOF/flush. The read transports consult this to
/// translate a received 0x04 byte back into those semantics
/// (niubash#684). ENABLE_LINE_INPUT is defined with the one-char guard
/// constants below.
pub fn console_line_input_mode(h: HANDLE) -> bool {
    let mut mode: DWORD = 0;
    (unsafe { sys_get_console_mode(h, &mut mode) }) != 0 && (mode & ENABLE_LINE_INPUT) != 0
}

/// FILE_TYPE_CHAR check for `test -c` (GNU test.c filetest → S_ISCHR):
/// both the console and NUL qualify as character devices.
pub fn is_char_device_handle(h: HANDLE) -> bool {
    (unsafe { sys_get_file_type(h) }) == FILE_TYPE_CHAR
}

const ENABLE_LINE_INPUT: DWORD = 0x0002;
const ENABLE_ECHO_INPUT: DWORD = 0x0004;

/// Guard that switches a console input handle to per-character reads for the
/// duration of a `read` builtin call. cooked mode (ENABLE_LINE_INPUT) makes
/// every ReadFile wait for Enter, so `read -n1` cannot see a single
/// keystroke and `read -t 0.05` cannot time out between keys. GNU
/// builtins/read.def:570-590 switches the tty to one-char (or cbreak, when
/// -s) mode for the same reason and restores it when the builtin exits.
/// `None` when `h` is not a console — pipes and files need no mode change.
pub struct ConsoleOnecharGuard {
    handle: HANDLE,
    saved_mode: DWORD,
}

impl ConsoleOnecharGuard {
    /// Console output handle the read consumed bytes are echoed to. ENABLE_
    /// ECHO_INPUT only applies in line mode, so the onechar guard owns the
    /// echo (read.def ttfd_onechar keeps ECHO on through the tty driver).
    pub fn echo_byte(&self, byte: u8) {
        let out = process_std_handle(1);
        if out == INVALID_HANDLE_VALUE || out == 0 {
            return;
        }
        if !is_console_handle(out) {
            return;
        }
        let _ = write_all(out, &[byte]);
    }
}

impl Drop for ConsoleOnecharGuard {
    fn drop(&mut self) {
        unsafe {
            sys_set_console_mode(self.handle, self.saved_mode);
        }
    }
}

/// Silenced echo with canonical buffering kept — the read.def:603-621
/// `ttfd_noecho` shape (`read -s` without -n/-d): the line discipline still
/// assembles lines, it just does not paint the typed characters.
pub fn enter_console_noecho_mode(h: HANDLE) -> Option<ConsoleOnecharGuard> {
    if !is_console_handle(h) {
        return None;
    }
    let mut mode: DWORD = 0;
    if unsafe { sys_get_console_mode(h, &mut mode) } == 0 {
        return None;
    }
    let saved = mode;
    let silenced = mode & !ENABLE_ECHO_INPUT;
    if unsafe { sys_set_console_mode(h, silenced) } == 0 {
        return None;
    }
    Some(ConsoleOnecharGuard {
        handle: h,
        saved_mode: saved,
    })
}

/// Enter per-character console read mode. Returns `None` (and changes
/// nothing) when `h` is not a console handle.
///
/// rubash#5199 / niubash#1391: enable `ENABLE_VIRTUAL_TERMINAL_INPUT` along
/// with clearing `ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT` so Windows ConPTY
/// delivers raw ESC (`0x1b`) and CSI arrow-key sequences (`\x1b[B`, etc.)
/// through `ReadFile` instead of translating them into `UnicodeChar == 0`
/// virtual-key events or swallowing bare `ESC` into Alt-modified keystrokes.
/// Falls back to the legacy mode without `ENABLE_VIRTUAL_TERMINAL_INPUT` on
/// pre-VT consoles that reject `0x0200`. `ConsoleOnecharGuard::drop` restores
/// `saved_mode` on exit.
pub fn enter_console_onechar_mode(h: HANDLE) -> Option<ConsoleOnecharGuard> {
    if !is_console_handle(h) {
        return None;
    }
    let mut mode: DWORD = 0;
    if unsafe { sys_get_console_mode(h, &mut mode) } == 0 {
        return None;
    }
    let saved = mode;
    let (preferred, fallback) = super::windows_console_onechar_modes(saved);
    if unsafe { sys_set_console_mode(h, preferred) } == 0
        && unsafe { sys_set_console_mode(h, fallback) } == 0
    {
        return None;
    }
    Some(ConsoleOnecharGuard {
        handle: h,
        saved_mode: saved,
    })
}

/// Bounded wait for a spawned child — the Windows stand-in for GNU's
/// interruptible waitpid (jobs.c:3064 wait_for returns early when a caught
/// signal arrives; trap.c:545 trap_handler records it). WAIT_OBJECT_0 means
/// the child exited (the status is still reaped through Child::try_wait);
/// WAIT_TIMEOUT returns None so the caller can observe the signal mailbox
/// between slices and wait again. Unlike a try_wait+sleep poll loop, the
/// kernel wait returns the instant the child exits, so short commands pay
/// no added latency.
pub fn wait_child_slice(
    child: &mut std::process::Child,
    timeout: std::time::Duration,
) -> std::io::Result<Option<std::process::ExitStatus>> {
    use std::os::windows::io::AsRawHandle;
    const WAIT_OBJECT_0: DWORD = 0;
    const WAIT_TIMEOUT: DWORD = 0x102;
    let ms = timeout.as_millis().min(DWORD::MAX as u128) as DWORD;
    let raw = child.as_raw_handle() as HANDLE;
    match unsafe { sys_wait_for_single_object(raw, ms) } {
        WAIT_OBJECT_0 => child.try_wait(),
        WAIT_TIMEOUT => Ok(None),
        _ => Err(std::io::Error::last_os_error()),
    }
}

/// Non-unix twin of unix.rs `sleep_wait_slice` (rubash#4332): the
/// Windows waits slice around handle waits whose timeouts already
/// return on the child's exit, so a plain sleep keeps today's
/// cadence; the symbol exists so the shared poll loops resolve on
/// every platform.
pub fn sleep_wait_slice(slice: std::time::Duration) {
    std::thread::sleep(slice);
}

/// Bounded wait until `h` has readable input — the Windows port of GNU
/// builtins/read.def's select()-backed read_timeout (`shtimer_select`).
/// Regular files are always readable (select reports them ready). Pipes
/// are not waitable objects, so poll PeekNamedPipe — a failed peek means
/// the pipe broke, which select would also report as readable (EOF).
///
// rubash#4206: the canonical wincon INPUT_RECORD/KEY_EVENT_RECORD, so the
// event union's layout and the key-state field widths are the binding's.
use windows_sys::Win32::System::Console::{INPUT_RECORD, KEY_EVENT};

/// The key-down + character test wait_readable applies to each peeked
/// record: exactly the shape a cooked ReadFile consumes.
fn record_is_consumable_key(record: &INPUT_RECORD) -> bool {
    if record.EventType != KEY_EVENT as u16 {
        return false;
    }
    let key = unsafe { record.Event.KeyEvent };
    key.bKeyDown != 0 && unsafe { key.uChar.UnicodeChar } != 0
}

/// Bounded wait until `h` has readable input — the Windows port of GNU
/// builtins/read.def's select()-backed read_timeout (`shtimer_select`).
/// Regular files are always readable (select reports them ready). Pipes
/// are not waitable objects, so poll PeekNamedPipe — a failed peek means
/// the pipe broke, which select would also report as readable (EOF).
///
/// Console input handles are polled through PeekConsoleInputW instead of
/// WaitForSingleObject or GetNumberOfConsoleInputEvents: a ConPTY-backed
/// console can stay SIGNALED with no pending key, and its queue can hold
/// records ReadFile never consumes (focus/mouse events), so both waits
/// report Ready forever and a `read -t` deadline never fires (niubash#280)
/// — the following ReadFile then blocks indefinitely. A key-down record is
/// exactly the event a cooked read consumes.
///
/// rubash#806: the readiness test must look at the whole peeked batch, not
/// only the head record. The Enter that submitted the editing line leaves
/// its key-RELEASE record queued (and ENABLE_WINDOW_INPUT windows add
/// focus/resize records); with such a record at the head, a head-only peek
/// stays un-Ready forever even while a consumable key-down sits right
/// behind it — `read -t 2 -n1` then burned the whole deadline and returned
/// 142 with the variable empty although GNU's select had fired on the same
/// input within 0.2s (WSL GNU 5.3.0 oracle, 2026-10-13). Peek a batch and
/// report Ready when ANY record in it is one the following ReadFile would
/// deliver: a key-down with a character. Peek never consumes, so records
/// stay in order for the readers.
pub fn wait_readable(h: HANDLE, timeout: std::time::Duration) -> ReadWait {
    match unsafe { sys_get_file_type(h) } {
        FILE_TYPE_CHAR => {
            if is_console_handle(h) {
                /// Batch depth of one readiness poll. A keystroke's
                /// press/release pair plus the window/focus noise between
                /// two readers is far below this; peek is non-consuming, so
                /// a deeper queue only costs a re-peek next poll.
                const PEEK_BATCH: DWORD = 16;
                let deadline = std::time::Instant::now() + timeout;
                loop {
                    let mut records = [INPUT_RECORD::default(); PEEK_BATCH as usize];
                    let mut read: DWORD = 0;
                    let ok = unsafe {
                        sys_peek_console_input_w(h, records.as_mut_ptr(), PEEK_BATCH, &mut read)
                    };
                    if ok != 0 && read > 0 {
                        let consumable = records[..read as usize]
                            .iter()
                            .any(record_is_consumable_key);
                        if consumable {
                            return ReadWait::Ready;
                        }
                    }
                    if std::time::Instant::now() >= deadline {
                        return ReadWait::Timeout;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
            }
            let ms = timeout.as_millis().min(DWORD::MAX as u128 - 1) as DWORD;
            match unsafe { sys_wait_for_single_object(h, ms) } {
                WAIT_OBJECT_0 => ReadWait::Ready,
                WAIT_TIMEOUT => ReadWait::Timeout,
                _ => ReadWait::Ready,
            }
        }
        FILE_TYPE_PIPE => {
            // rubash#1976: PeekNamedPipe is a named-pipe API — on a
            // netopen socket it just fails, which degraded every bounded
            // read to an immediate "Ready" followed by a blocking recv.
            // select() is the winsock equivalent of the pipe peek loop.
            if is_socket_handle(h) {
                return wait_socket_readable(h, timeout);
            }
            let deadline = std::time::Instant::now() + timeout;
            loop {
                let mut avail: DWORD = 0;
                let ok = unsafe {
                    sys_peek_named_pipe(
                        h,
                        std::ptr::null_mut(),
                        0,
                        std::ptr::null_mut(),
                        &mut avail,
                        std::ptr::null_mut(),
                    )
                };
                if ok == 0 || avail > 0 {
                    return ReadWait::Ready;
                }
                let now = std::time::Instant::now();
                if now >= deadline {
                    return ReadWait::Timeout;
                }
                std::thread::sleep(
                    deadline
                        .saturating_duration_since(now)
                        .min(std::time::Duration::from_millis(2)),
                );
            }
        }
        _ => ReadWait::Ready,
    }
}

/// Bounded readability wait on a socket handle (rubash#1976): winsock
/// select() on the one descriptor, the direct analogue of the named-pipe
/// PeekNamedPipe loop above. `read -t N -u 3` on `/dev/tcp` then times out
/// while the socket is quiet instead of burning the deadline and blocking
/// forever. SOCKET_ERROR (winsock uninitialized, closed handle) degrades
/// to Ready — the same fallback shape as the pipe branch's failed peek.
fn wait_socket_readable(h: HANDLE, timeout: std::time::Duration) -> ReadWait {
    use windows_sys::Win32::Networking::WinSock::{FD_SET, FD_SETSIZE, SOCKET, TIMEVAL};
    const SOCKET_ERROR: i32 = -1;
    // nfds is ignored on Windows; the set carries the descriptor.
    let mut readfds = FD_SET {
        fd_count: 1,
        fd_array: [0 as SOCKET; FD_SETSIZE as usize],
    };
    readfds.fd_array[0] = h as SOCKET;
    let tv = TIMEVAL {
        tv_sec: timeout.as_secs().min(i32::MAX as u64) as i32,
        tv_usec: timeout.subsec_micros() as i32,
    };
    match unsafe {
        sys_select(
            0,
            &mut readfds,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &tv,
        )
    } {
        0 => ReadWait::Timeout,
        n if n > 0 => ReadWait::Ready,
        _ => ReadWait::Ready,
    }
}

/// Whether `h` names a directory (rubash#3777): a directory handle
/// opened with FILE_FLAG_BACKUP_SEMANTICS reports FILE_TYPE_DISK
/// like a regular file, so neither GetFileType nor the open outcome
/// separates it — only the file attributes do.
fn is_directory_handle(h: HANDLE) -> bool {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let ok = unsafe { sys_get_file_information_by_handle(h, &mut info) } != 0;
    ok && (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0
}

/// Read up to `buf.len()` bytes into `buf`; ERROR_BROKEN_PIPE is EOF (0).
pub fn read_into(h: HANDLE, buf: &mut [u8]) -> std::io::Result<usize> {
    if buf.is_empty() {
        return Ok(0);
    }
    read_into_counted(h, buf, buf.len())
}

// read_some historically gives sockets at least one byte of space, but
// passes the original count (even zero) to ReadFile.
fn read_into_counted(h: HANDLE, buf: &mut [u8], file_count: usize) -> std::io::Result<usize> {
    while let Err(err) = crate::fault_injection::maybe_inject_read_eintr() {
        if err.kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        return Err(err);
    }
    // rubash#1976: a netopen endpoint is a socket handle — recv, not
    // ReadFile (see is_socket_handle). recv returning 0 is the orderly
    // peer shutdown = EOF GNU's read(2) sees on the netopen descriptor;
    // the ERROR_BROKEN_PIPE mapping below stays pipe-only.
    if is_socket_handle(h) {
        return socket_io(h, |stream| {
            use std::io::Read as _;
            stream.read(buf)
        });
    }
    let mut got: DWORD = 0;
    let ok = unsafe {
        sys_read_file(
            h,
            buf.as_mut_ptr(),
            file_count.min(buf.len()) as DWORD,
            &mut got,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        const ERROR_BROKEN_PIPE: DWORD = 109;
        if std::io::Error::last_os_error().raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) {
            return Ok(0);
        }
        // rubash#3777: ReadFile on a directory handle fails with
        // ERROR_INVALID_FUNCTION (1) where GNU read(2) fails EISDIR
        // (read.def:911) — the fd layer reports the POSIX errno, so
        // every reader of a directory descriptor (read, mapfile, the
        // emulated cat drain) sees the same failure GNU's reader sees.
        if is_directory_handle(h) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::IsADirectory,
                "Is a directory",
            ));
        }
        return Err(std::io::Error::last_os_error());
    }
    Ok(got as usize)
}

/// Read up to `n` bytes; ERROR_BROKEN_PIPE (drained anonymous pipe) is EOF.
pub fn read_some(h: HANDLE, n: usize) -> std::io::Result<Vec<u8>> {
    let mut buf = vec![0u8; n.max(1)];
    let got = read_into_counted(h, &mut buf, n)?;
    buf.truncate(got);
    Ok(buf)
}

pub fn write_all(h: HANDLE, bytes: &[u8]) -> std::io::Result<()> {
    write_all_with_fd(None, h, bytes)
}

/// Keep the shell descriptor distinct from the backing OS handle.
pub(crate) fn write_all_with_fd(fd: Option<u32>, h: HANDLE, bytes: &[u8]) -> std::io::Result<()> {
    crate::fault_injection::maybe_inject_write_fault(fd)?;
    // rubash#1976: send, not WriteFile, on a netopen endpoint (see
    // is_socket_handle); write_all loops send until the buffer is out,
    // the same contract as the WriteFile loop below.
    if is_socket_handle(h) {
        return socket_io(h, |stream| {
            use std::io::Write as _;
            stream.write_all(bytes)
        });
    }
    let mut off = 0usize;
    while off < bytes.len() {
        let mut n: DWORD = 0;
        let ok = unsafe {
            sys_write_file(
                h,
                bytes[off..].as_ptr(),
                (bytes.len() - off) as DWORD,
                &mut n,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        off += n as usize;
    }
    Ok(())
}

/// Move the shared file offset to end-of-file (append-by-seek for `<>`
/// readers, or `consume` semantics).
pub fn seek_end(h: HANDLE) -> std::io::Result<()> {
    let mut high: i32 = 0;
    let r = unsafe { sys_set_file_pointer(h, 0, &mut high, FILE_END) };
    if r == 0xFFFF_FFFF {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(0) {
            return Err(err);
        }
    }
    Ok(())
}

/// Absolute 64-bit seek (FILE_BEGIN). The buffered record reader uses it to
/// rewind a disk-file handle to the consumed boundary after a chunked
/// read — GNU read.def's zsyncfd (builtins/read.def:940) does the same
/// lseek so duplicated descriptors keep the shared-offset contract.
pub fn seek_absolute(h: HANDLE, pos: u64) -> std::io::Result<()> {
    let mut high = (pos >> 32) as i32;
    let r = unsafe { sys_set_file_pointer(h, pos as u32 as i32, &mut high, FILE_BEGIN) };
    if r == 0xFFFF_FFFF {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Relative rewind by `back` bytes (FILE_CURRENT with a negative 64-bit
/// distance): GNU read.def zsyncfd's relative lseek.
pub fn seek_back(h: HANDLE, back: u64) -> std::io::Result<()> {
    const FILE_CURRENT: DWORD = 1;
    let distance = -(i64::try_from(back).map_err(|_| std::io::Error::from_raw_os_error(87))?);
    // SetFilePointer's 0xffff_ffff sentinel is also a valid low word.
    use windows_sys::Win32::Storage::FileSystem::SetFilePointerEx;
    if unsafe { SetFilePointerEx(sys_handle(h), distance, std::ptr::null_mut(), FILE_CURRENT) } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Current 64-bit file position (FILE_CURRENT query).
pub fn file_position(h: HANDLE) -> std::io::Result<u64> {
    const FILE_CURRENT: DWORD = 1;
    let mut high: i32 = 0;
    let r = unsafe { sys_set_file_pointer(h, 0, &mut high, FILE_CURRENT) };
    if r == 0xFFFF_FFFF {
        return Err(std::io::Error::last_os_error());
    }
    Ok(((high as i64 as u64) << 32) | (r as u32 as u64))
}

/// Anonymous pipe for background-job output capture (rubash#169). Both ends
/// are NON-inheritable: the caller keeps the read end and hands out per-child
/// duplicates via `duplicate_handle_inheritable`, so the shared write end's
/// inherit flag is never mutated (same discipline as the fd>=3 spawn
/// whitelist). EOF on the read end therefore means "every duplicated writer
/// has exited" — the drain side relies on exactly that (GNU subst.c:7143
/// command_substitute's capture pipe read blocks until all async children
/// that inherited fd 1 are gone).
pub fn create_capture_pipe() -> std::io::Result<(HANDLE, HANDLE)> {
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as DWORD,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: 0,
    };
    let (mut r, mut w): (HANDLE, HANDLE) = (0, 0);
    if unsafe { sys_create_pipe(&mut r, &mut w, &sa, 0) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok((r, w))
}

/// How many bytes a reader of this pipe could take now. None if unknown,
/// also when every writer is gone.
pub(crate) fn pipe_bytes_waiting(handle: HANDLE) -> Option<usize> {
    let mut waiting: DWORD = 0;
    let ok = unsafe {
        sys_peek_named_pipe(
            handle,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            &mut waiting,
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(waiting as usize)
}

/// Read all bytes currently available on an anonymous-pipe read handle
/// without blocking (rubash#169 background-capture drain). Non-pipe handles
/// read to EOF; a pipe is peeked then read in chunks until empty.
pub fn read_available(mut file: &std::fs::File) -> std::io::Result<Vec<u8>> {
    use std::os::windows::io::AsRawHandle;
    const FILE_TYPE_PIPE: DWORD = 0x0000_0003;
    let h = file.as_raw_handle() as HANDLE;
    if unsafe { sys_get_file_type(h) } != FILE_TYPE_PIPE {
        let mut buffer = Vec::new();
        use std::io::Read;
        file.read_to_end(&mut buffer)?;
        return Ok(buffer);
    }
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let mut available: DWORD = 0;
        if unsafe {
            sys_peek_named_pipe(
                h,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                &mut available,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        if available == 0 {
            return Ok(out);
        }
        let want = (available as usize).min(chunk.len());
        let mut read_n: DWORD = 0;
        if unsafe {
            sys_read_file(
                h,
                chunk.as_mut_ptr(),
                want as DWORD,
                &mut read_n,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        out.extend_from_slice(&chunk[..read_n as usize]);
    }
}

/// Adopt a raw HANDLE into a `std::fs::File` (ownership transferred —
/// the File closes it on drop).
pub fn handle_to_file(h: HANDLE) -> std::fs::File {
    use std::os::windows::io::FromRawHandle;
    std::fs::File::from(unsafe {
        std::os::windows::io::OwnedHandle::from_raw_handle(h as std::os::windows::io::RawHandle)
    })
}

/// rubash#4211: the owned file object a redirect open produces. A
/// `/dev/tcp|udp` target connects a Winsock `SOCKET`, and a SOCKET is
/// NOT an OS file handle: wrapping it in `std::fs::File`
/// (`File::from_raw_handle(socket as _)`) runs `CloseHandle` on drop
/// instead of `closesocket`, violating the Winsock contract — under a
/// non-IFS LSP (proxy/VPN/security driver) that leaks user-mode socket
/// state or fails outright. This type keeps the socket in
/// `OwnedSocket` (whose Drop IS `closesocket`, going through
/// `WSADuplicateSocket`-aware std machinery for `try_clone`) and never
/// wraps it in `File`. Plain files keep `File`; on Unix every
/// descriptor retires through close(2) so the unix twin is a thin
/// wrapper with the same surface.
#[derive(Debug)]
pub enum RedirectFile {
    File(std::fs::File),
    Socket(std::os::windows::io::OwnedSocket),
}

impl From<std::fs::File> for RedirectFile {
    fn from(file: std::fs::File) -> Self {
        Self::File(file)
    }
}

impl From<std::net::TcpStream> for RedirectFile {
    fn from(stream: std::net::TcpStream) -> Self {
        Self::Socket(std::os::windows::io::OwnedSocket::from(stream))
    }
}

impl From<std::net::UdpSocket> for RedirectFile {
    fn from(socket: std::net::UdpSocket) -> Self {
        Self::Socket(std::os::windows::io::OwnedSocket::from(socket))
    }
}

impl From<std::os::windows::io::OwnedSocket> for RedirectFile {
    fn from(socket: std::os::windows::io::OwnedSocket) -> Self {
        Self::Socket(socket)
    }
}

impl RedirectFile {
    /// Duplicate onto the same kernel object (same open file
    /// description — shared offset, GNU dup2 semantics). A socket
    /// clones through `OwnedSocket::try_clone` (WSADuplicateSocket),
    /// never DuplicateHandle.
    pub fn try_clone(&self) -> std::io::Result<Self> {
        Ok(match self {
            Self::File(file) => Self::File(file.try_clone()?),
            Self::Socket(socket) => Self::Socket(socket.try_clone()?),
        })
    }

    /// The raw HANDLE view of the object (a SOCKET value for
    /// `Socket`) — for the fd-table handle lanes, which dispatch on
    /// `is_socket_handle` / the FileFd `is_socket` flag.
    pub fn as_raw(&self) -> HANDLE {
        use std::os::windows::io::{AsRawHandle, AsRawSocket};
        match self {
            Self::File(file) => file.as_raw_handle() as HANDLE,
            Self::Socket(socket) => socket.as_raw_socket() as HANDLE,
        }
    }

    /// Consume the object and yield its raw HANDLE (SOCKET value for
    /// `Socket`). The receiver owns the close from here — pass it to
    /// `close_socket_handle`/`handle_to_redirect_file`, never
    /// `handle_to_file`.
    pub fn into_raw(self) -> HANDLE {
        use std::os::windows::io::{IntoRawHandle, IntoRawSocket};
        match self {
            Self::File(file) => file.into_raw_handle() as HANDLE,
            Self::Socket(socket) => socket.into_raw_socket() as HANDLE,
        }
    }

    /// Whether the object is a Winsock SOCKET — the `FileFd::is_socket`
    /// flag and the close/dup dispatch consult this so the socket
    /// primitives (`closesocket`, `try_clone_to_owned`) are used
    /// instead of the file-handle ones.
    pub fn is_socket(&self) -> bool {
        matches!(self, Self::Socket(_))
    }

    /// Write all bytes — a socket sends through `send` (sockets reject
    /// WriteFile with ERROR_INVALID_PARAMETER, rubash#1976); a file
    /// takes the shared-offset WriteFile loop.
    pub fn write_all(&self, bytes: &[u8]) -> std::io::Result<()> {
        use std::os::windows::io::{AsRawHandle, AsRawSocket};
        match self {
            Self::File(file) => write_all(file.as_raw_handle() as HANDLE, bytes),
            Self::Socket(socket) => socket_io(socket.as_raw_socket() as HANDLE, |stream| {
                use std::io::Write as _;
                stream.write_all(bytes)
            }),
        }
    }

    /// Child-stdio form at the `Command` boundary — the one place a
    /// SOCKET legitimately crosses as a bare HANDLE value (the child
    /// inherits the handle value; std's Stdio owns the parent-side
    /// copy from here).
    pub fn into_stdio(self) -> std::process::Stdio {
        match self {
            Self::File(file) => std::process::Stdio::from(file),
            Self::Socket(socket) => {
                use std::os::windows::io::{FromRawHandle, IntoRawSocket};
                unsafe { std::process::Stdio::from_raw_handle(socket.into_raw_socket() as _) }
            }
        }
    }

    /// `Some` only for the plain-file variant — callers that truly
    /// need a `std::fs::File` (never a socket).
    pub fn as_file(&self) -> Option<&std::fs::File> {
        match self {
            Self::File(file) => Some(file),
            Self::Socket(_) => None,
        }
    }

    /// Consume into `Some(File)` only for the plain-file variant.
    pub fn into_file(self) -> Option<std::fs::File> {
        match self {
            Self::File(file) => Some(file),
            Self::Socket(_) => None,
        }
    }
}

impl std::io::Read for RedirectFile {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use std::os::windows::io::AsRawSocket;
        match self {
            Self::File(file) => file.read(buf),
            Self::Socket(socket) => {
                socket_io(socket.as_raw_socket() as HANDLE, |stream| stream.read(buf))
            }
        }
    }
}

impl std::io::Write for RedirectFile {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        use std::os::windows::io::AsRawSocket;
        match self {
            Self::File(file) => file.write(buf),
            Self::Socket(socket) => {
                socket_io(socket.as_raw_socket() as HANDLE, |stream| stream.write(buf))
            }
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::File(file) => file.flush(),
            Self::Socket(_) => Ok(()),
        }
    }
}

impl std::io::Seek for RedirectFile {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        match self {
            Self::File(file) => file.seek(pos),
            Self::Socket(_) => Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "cannot seek a socket",
            )),
        }
    }
}

impl From<RedirectFile> for std::process::Stdio {
    fn from(file: RedirectFile) -> Self {
        file.into_stdio()
    }
}

/// Close a handle that is a Winsock SOCKET — `closesocket`, never
/// `CloseHandle` (rubash#4211). Callers must know the handle is a
/// socket (the FileFd `is_socket` flag, or a successful
/// `is_socket_handle` probe).
pub fn close_socket_handle(h: HANDLE) {
    unsafe { closesocket(h as usize) };
}

/// Duplicate a SOCKET handle the Winsock way (rubash#4211):
/// `OwnedSocket::try_clone` runs `WSADuplicateSocket` +
/// `WSASocket`+`SetHandleInformation`, which is the only duplication
/// that carries the provider's socket state — `DuplicateHandle` on a
/// SOCKET is not a socket duplication under a layered provider.
pub fn duplicate_socket_handle(h: HANDLE) -> std::io::Result<HANDLE> {
    use std::os::windows::io::{BorrowedSocket, IntoRawSocket, RawSocket};
    let borrowed = unsafe { BorrowedSocket::borrow_raw(h as RawSocket) };
    borrowed
        .try_clone_to_owned()
        .map(|socket| socket.into_raw_socket() as HANDLE)
}

/// Adopt a raw HANDLE into a [`RedirectFile`]: a SOCKET goes into
/// `OwnedSocket` (`closesocket` on drop), everything else into
/// `File` — the socket-safe twin of `handle_to_file` (rubash#4211).
pub fn handle_to_redirect_file(h: HANDLE) -> RedirectFile {
    if is_socket_handle(h) {
        use std::os::windows::io::{FromRawSocket, RawSocket};
        RedirectFile::Socket(unsafe {
            std::os::windows::io::OwnedSocket::from_raw_socket(h as RawSocket)
        })
    } else {
        RedirectFile::File(handle_to_file(h))
    }
}

/// Adopt a raw SOCKET handle into a [`RedirectFile`] without the
/// `is_socket_handle` probe — the caller already knows the handle is a
/// socket (the FileFd `is_socket` flag, set when the object was
/// adopted). `OwnedSocket::from_raw_socket` takes ownership and runs
/// `closesocket` on drop (rubash#4211).
pub fn socket_handle_to_redirect_file(h: HANDLE) -> RedirectFile {
    use std::os::windows::io::{FromRawSocket, RawSocket};
    RedirectFile::Socket(unsafe {
        std::os::windows::io::OwnedSocket::from_raw_socket(h as RawSocket)
    })
}

/// `write_file_all` twin for a redirect-target [`RedirectFile`]: the
/// socket arm sends through `send`, the file arm through `WriteFile`.
pub fn write_redirect_file_all(file: &RedirectFile, bytes: &[u8]) -> std::io::Result<()> {
    file.write_all(bytes)
}

/// `N>&M` dup that also marks the duplicate inheritable — a fresh handle we
/// own, so the shared slot handle's inherit flag is never mutated (no
/// cross-thread spawn race).
pub fn duplicate_handle_inheritable(h: HANDLE) -> std::io::Result<HANDLE> {
    let mut target: HANDLE = 0;
    let ok = unsafe {
        dup_handle_raw(
            sys_get_current_process(),
            h,
            sys_get_current_process(),
            &mut target,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(target)
}

/// Non-inheritable duplicate for parent-side staging holders (the
/// Windows twin of `unix::duplicate_handle_cloexec`).
pub fn duplicate_handle_cloexec(h: HANDLE) -> std::io::Result<HANDLE> {
    if is_socket_handle(h) {
        return duplicate_socket_handle(h);
    }
    let mut target: HANDLE = 0;
    let ok = unsafe {
        dup_handle_raw(
            sys_get_current_process(),
            h,
            sys_get_current_process(),
            &mut target,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(target)
}

/// Duplicate a handle for `std::process::Command` stdio (`Stdio::from`).
/// On Windows `CreateProcess` `STARTF_USESTDHANDLES` requires
/// `bInheritHandle = 1`.
pub fn duplicate_handle_for_stdio(h: HANDLE) -> std::io::Result<HANDLE> {
    duplicate_handle_inheritable(h)
}

/// Our own std handle for `fd` (0/1/2). Returns INVALID_HANDLE_VALUE/0 when
/// the process has no console std handle (GUI subsystem).
pub fn process_std_handle(fd: u32) -> HANDLE {
    const STD_INPUT_HANDLE: DWORD = 0xFFFF_FFF6;
    const STD_OUTPUT_HANDLE: DWORD = 0xFFFF_FFF5;
    const STD_ERROR_HANDLE: DWORD = 0xFFFF_FFF4;
    let n = match fd {
        0 => STD_INPUT_HANDLE,
        1 => STD_OUTPUT_HANDLE,
        _ => STD_ERROR_HANDLE,
    };
    unsafe { sys_get_std_handle(n) }
}

/// rubash#4331: clear HANDLE_FLAG_INHERIT on the process's own std
/// handles. They arrive inheritable from the parent, and every external
/// child spawned through std::process::Command (bInheritHandles=TRUE)
/// also receives stray copies of them at their raw handle values; the
/// child does not know it holds those copies, so a long-lived grandchild
/// it spawns keeps the caller's stdout/stderr pipe open long after this
/// shell exits and the caller never sees EOF. Children still get their
/// stdio: std duplicates the std handles for each spawn, and
/// spawn_whitelisted duplicates its own. This is the same hygiene as
/// libuv's uv_disable_stdio_inheritance. A std handle installed later
/// (SetStdHandle) is the installer's own responsibility — niubash's
/// piped_stdout is that case (niubash#1151).
pub fn disable_std_handle_inheritance() {
    for fd in 0..=2 {
        let h = process_std_handle(fd);
        if h != INVALID_HANDLE_VALUE && h != 0 {
            unsafe {
                sys_set_handle_information(h, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

/// Inherited-descriptor surface (rubash#1557) — Windows annotation only.
/// HANDLEs have no enumerable small-integer namespace (they are opaque
/// kernel-object values, and inheritance is opt-in per handle through
/// PROC_THREAD_ATTRIBUTE_HANDLE_LIST), so there is no process-start
/// descriptor set to probe the way POSIX enumerates /proc/self/fd.
/// Cross-process fd state on Windows arrives exclusively through the
/// `__RUBASH_FD_*` env channel (executor/init.rs). These stubs keep the
/// `crate::fd` surface identical across platforms and always report
/// "nothing inherited / not open"; the POSIX implementations live in
/// unix.rs and are the measured ones.
pub fn fd_directions(_fd: u32) -> Option<(bool, bool)> {
    None
}

pub fn inherited_open_fds() -> Vec<(u32, bool, bool)> {
    Vec::new()
}

/// rubash#2476: Windows has no at-exec std-fd capture — standard
/// handles are inherited opt-in per handle and a missing handle
/// surfaces through the handle layer, not through a loader
/// constructor. Always "not closed at exec" (see fd/unix.rs).
pub fn std_fd_closed_at_exec(_fd: u32) -> bool {
    false
}

/// rubash#1838: Windows never snapshots inherited descriptors (handle
/// inheritance is opt-in per handle, so `inherited_open_fds` is always
/// empty), hence there is nothing to adopt. Returning None also keeps
/// the adoption site from ever taking ownership of a raw host handle.
pub fn dup_adopted_fd(_fd: u32) -> Option<HANDLE> {
    None
}

pub fn inherited_fd_path(fd: u32) -> std::path::PathBuf {
    std::path::PathBuf::from(format!("/dev/fd/{fd}"))
}

/// rubash#3094 / rubash#3432: the (device, inode, mtime seconds, mtime
/// nanoseconds) of the open file description behind `h`, mirroring
/// `fd/unix.rs:fd_stat_parts` (GNU `lib/sh/eaccess.c:80 sh_stat` ->
/// `fstat(fd, finfo)`). Files use `GetFileInformationByHandle`; pipes
/// and other kernel objects without file metadata fall back to
/// `NtQueryInformationFile(FileInternalInformation)` so dup'd pipe fds
/// (`exec 3< <(cmd); exec 4<&3`) share an identity.
pub fn fd_stat_parts(h: HANDLE) -> Option<(u64, u64, i64, i64)> {
    if h == INVALID_HANDLE_VALUE || h == 0 {
        return None;
    }
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { sys_get_file_information_by_handle(h, &mut info) } != 0 {
        let dev = u64::from(info.dwVolumeSerialNumber);
        let ino = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        // windows-sys FILETIME is the named pair, not a [u32; 2].
        let ticks = (u64::from(info.ftLastWriteTime.dwHighDateTime) << 32)
            | u64::from(info.ftLastWriteTime.dwLowDateTime);
        // Windows FILETIME epoch is 1601-01-01; Unix epoch is 1970-01-01
        // (11_644_473_600 seconds = 116_444_736_000_000_000 * 100ns).
        const WINDOWS_TO_UNIX_EPOCH_100NS: i64 = 116_444_736_000_000_000;
        let unix_100ns = (ticks as i64).saturating_sub(WINDOWS_TO_UNIX_EPOCH_100NS);
        let sec = unix_100ns.div_euclid(10_000_000);
        let nsec = unix_100ns.rem_euclid(10_000_000) * 100;
        return Some((dev, ino, sec, nsec));
    }

    const FILE_INTERNAL_INFORMATION: u32 = 6;
    let mut iosb = [0usize; 2];
    let mut index_number: i64 = 0;
    let status = unsafe {
        sys_nt_query_information_file(
            h,
            &mut iosb,
            &mut index_number,
            std::mem::size_of::<i64>() as u32,
            FILE_INTERNAL_INFORMATION,
        )
    };
    if status == 0 && index_number != 0 {
        return Some((0, index_number as u64, 0, 0));
    }
    None
}

/// `NUL` device handle (child stdio for a null-redirected fd).
pub fn open_null_device() -> std::io::Result<HANDLE> {
    let h = unsafe {
        sys_create_file_w(
            to_wide("NUL").as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            0,
        )
    };
    if h == INVALID_HANDLE_VALUE || h == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(h)
}

/// Inheritable `NUL` handle — HANDLE_LIST entries must carry
/// HANDLE_FLAG_INHERIT, which sa=null does not set.
pub fn open_null_device_inheritable() -> std::io::Result<HANDLE> {
    let mut sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as DWORD,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: 1,
    };
    let h = unsafe {
        sys_create_file_w(
            to_wide("NUL").as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            &mut sa as *mut SECURITY_ATTRIBUTES as *const c_void,
            OPEN_EXISTING,
            0,
            0,
        )
    };
    if h == INVALID_HANDLE_VALUE || h == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(h)
}

// ---------------------------------------------------------------------------
// STARTUPINFOEXW spawn (governance 3.6 step 3): pass a whitelist of
// inheritable handles to the child via PROC_THREAD_ATTRIBUTE_HANDLE_LIST so
// `rubash -c` children see the parent's fd table instead of inheriting every
// inheritable handle in the process.
// ---------------------------------------------------------------------------

const EXTENDED_STARTUPINFO_PRESENT: DWORD = 0x0008_0000;
const PROC_THREAD_ATTRIBUTE_HANDLE_LIST: usize = 0x0002_0002;
const STARTF_USESTDHANDLES: DWORD = 0x0000_0100;
const CREATE_UNICODE_ENVIRONMENT: DWORD = 0x0000_0400;

// rubash#4206: the canonical windows-sys STARTUPINFO(EX)W /
// PROCESS_INFORMATION, so the header layout and the std-handle field types
// are the binding's, not a local copy kept in step by hand.
use windows_sys::Win32::System::Threading::{PROCESS_INFORMATION, STARTUPINFOEXW};

/// Everything needed to spawn a child whose inherited handles are exactly
/// `std_handles` + `extra_handles`.
pub struct WhitelistedSpawn {
    /// Program image path (passed as lpApplicationName).
    pub program: std::path::PathBuf,
    /// Arguments (excluding argv[0]); joined with msvcrt quoting.
    pub args: Vec<String>,
    /// Complete environment block contents.
    pub env: Vec<(String, String)>,
    /// Child stdin/stdout/stderr (hStdInput/Output/Error).
    pub std_handles: [HANDLE; 3],
    /// Extra handles the child inherits at the same numeric values.
    pub extra_handles: Vec<HANDLE>,
    /// G-02: the child's working directory (the spawning session's cwd),
    /// passed as CreateProcessW's lpCurrentDirectory. None keeps the
    /// process cwd (host-level spawns with no session).
    pub cwd: Option<std::path::PathBuf>,
    /// rubash#3268 (e): the spawning session's cwd anchor fd, spent by
    /// the Unix backend to fchdir the child into a deleted session
    /// cwd. Unix-only semantics (Windows cannot hold a deleted
    /// directory as a process cwd); accepted for struct parity and
    /// ignored by this backend.
    pub cwd_anchor_fd: Option<i32>,
    /// rubash#2241: job-control process grouping for async respawns.
    /// Unix-only semantics (Windows has no process groups); accepted
    /// for struct parity and ignored by this backend.
    pub new_process_group: bool,
}

fn push_quoted_arg(cmdline: &mut Vec<u16>, arg: &str) {
    // msvcrt argument quoting (same rules std::process::Command applies).
    let needs_quotes = arg.is_empty() || arg.chars().any(|c| c == ' ' || c == '\t' || c == '"');
    if !needs_quotes {
        cmdline.extend(arg.encode_utf16());
        return;
    }
    cmdline.push('"' as u16);
    let mut backslashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                for _ in 0..(backslashes * 2 + 1) {
                    cmdline.push('\\' as u16);
                }
                backslashes = 0;
                cmdline.push('"' as u16);
            }
            _ => {
                for _ in 0..backslashes {
                    cmdline.push('\\' as u16);
                }
                backslashes = 0;
                cmdline.extend(c.to_string().encode_utf16());
            }
        }
    }
    for _ in 0..(backslashes * 2) {
        cmdline.push('\\' as u16);
    }
    cmdline.push('"' as u16);
}

/// Encoded UTF-16 length of the command line `CreateProcessW` receives for
/// `program` + `args`, excluding the terminating NUL. Mirrors the
/// `push_quoted_arg` pass in `spawn_whitelisted` (same msvcrt quoting), so a
/// caller can decide up front whether the line fits the 32767-unit
/// lpCommandLine cap before spawning (niubash#362). Builds the buffer in
/// memory only — no process is created.
pub fn encoded_command_line_len(program: &std::path::Path, args: &[String]) -> usize {
    let mut cmdline: Vec<u16> = Vec::new();
    push_quoted_arg(&mut cmdline, &program.to_string_lossy());
    for arg in args {
        cmdline.push(' ' as u16);
        push_quoted_arg(&mut cmdline, arg);
    }
    cmdline.len()
}

/// Spawn `spec.program` with exactly the whitelisted handles inheritable.
/// All handles in `std_handles`/`extra_handles` must be marked inheritable
/// (use `duplicate_handle_inheritable` / `open_null_device`); a
/// non-inheritable entry makes CreateProcessW fail with
/// ERROR_INVALID_PARAMETER. Ownership of the handles stays with the caller —
/// close them after the child has spawned.
pub fn spawn_whitelisted(spec: &WhitelistedSpawn) -> std::io::Result<SpawnedChild> {
    let mut cmdline: Vec<u16> = Vec::new();
    push_quoted_arg(&mut cmdline, &spec.program.to_string_lossy());
    for arg in &spec.args {
        cmdline.push(' ' as u16);
        push_quoted_arg(&mut cmdline, arg);
    }
    cmdline.push(0);

    let program_w = to_wide(&spec.program.to_string_lossy());

    let mut env_pairs: Vec<(String, String)> = spec.env.clone();
    // The Unicode environment block must be sorted (case-insensitive).
    env_pairs.sort_by_key(|a| a.0.to_uppercase());
    let mut env_block: Vec<u16> = Vec::new();
    for (k, v) in &env_pairs {
        env_block.extend(format!("{k}={v}").encode_utf16());
        env_block.push(0);
    }
    env_block.push(0);

    // Whitelist = std handles + extras, deduplicated.
    let mut handles: Vec<HANDLE> = Vec::new();
    for h in spec
        .std_handles
        .iter()
        .copied()
        .chain(spec.extra_handles.iter().copied())
    {
        if h == 0 || h == INVALID_HANDLE_VALUE || handles.contains(&h) {
            continue;
        }
        handles.push(h);
    }

    // Raw attribute list — the HANDLE_LIST value must be a bare HANDLE[]
    // buffer (passing a Vec's address would serialize ptr/len/cap).
    let mut attr_size: usize = 0;
    unsafe {
        let _ =
            sys_initialize_proc_thread_attribute_list(std::ptr::null_mut(), 1, 0, &mut attr_size);
    }
    let layout = std::alloc::Layout::from_size_align(attr_size.max(1), 16)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "attr list layout"))?;
    let attr_buf = unsafe { std::alloc::alloc(layout) };
    if attr_buf.is_null() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::OutOfMemory,
            "attr list",
        ));
    }
    if unsafe { sys_initialize_proc_thread_attribute_list(attr_buf as _, 1, 0, &mut attr_size) }
        == 0
    {
        unsafe { std::alloc::dealloc(attr_buf, layout) };
        return Err(std::io::Error::last_os_error());
    }
    if unsafe {
        sys_update_proc_thread_attribute(
            attr_buf as _,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            handles.as_mut_ptr() as _,
            std::mem::size_of::<HANDLE>() * handles.len(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        unsafe {
            sys_delete_proc_thread_attribute_list(attr_buf as _);
            std::alloc::dealloc(attr_buf, layout);
        }
        return Err(std::io::Error::last_os_error());
    }

    let mut si = STARTUPINFOEXW::default();
    // STARTUPINFOEXW callers pass cb = sizeof(STARTUPINFOEXW) (the
    // documented UpdateProcThreadAttribute pattern), not the plain header.
    si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as DWORD;
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    si.StartupInfo.hStdInput = sys_handle(spec.std_handles[0]);
    si.StartupInfo.hStdOutput = sys_handle(spec.std_handles[1]);
    si.StartupInfo.hStdError = sys_handle(spec.std_handles[2]);
    si.lpAttributeList = attr_buf as _;

    let cwd_w = spec.cwd.as_ref().map(|cwd| to_wide(&cwd.to_string_lossy()));
    let mut pi = PROCESS_INFORMATION::default();
    let orphan_flags = crate::executor::path::orphan_console_creation_flags();
    let ok = unsafe {
        sys_create_process_w(
            program_w.as_ptr(),
            cmdline.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | orphan_flags,
            env_block.as_ptr() as _,
            cwd_w.as_ref().map_or(std::ptr::null(), |cwd| cwd.as_ptr()),
            &si,
            &mut pi,
        )
    };
    unsafe {
        sys_delete_proc_thread_attribute_list(attr_buf as _);
        std::alloc::dealloc(attr_buf, layout);
    }
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    crate::executor::path::adopt_orphan_console(pi.dwProcessId);
    unsafe {
        close_handle_raw(local_handle(pi.hThread));
    }
    use std::os::windows::io::FromRawHandle;
    let owned = unsafe {
        std::os::windows::io::OwnedHandle::from_raw_handle(
            pi.hProcess as std::os::windows::io::RawHandle,
        )
    };
    Ok(SpawnedChild {
        inner: SpawnedChildInner::Whitelisted {
            process: owned,
            pid: pi.dwProcessId,
        },
    })
}

/// Process handle for a spawned child — either a std::process::Child
/// (Command path) or a raw process handle from `spawn_whitelisted`
/// (STARTUPINFOEXW path; stable Rust cannot wrap a raw handle in `Child`).
#[derive(Debug)]
pub struct SpawnedChild {
    inner: SpawnedChildInner,
}

#[derive(Debug)]
enum SpawnedChildInner {
    Std(std::process::Child),
    Whitelisted {
        process: std::os::windows::io::OwnedHandle,
        pid: u32,
    },
}

impl SpawnedChild {
    pub fn id(&self) -> u32 {
        match &self.inner {
            SpawnedChildInner::Std(child) => child.id(),
            SpawnedChildInner::Whitelisted { pid, .. } => *pid,
        }
    }

    /// Raw process handle for the rubash#1776 CHILDREN sampler. The Std
    /// form delegates to its std Child; the Whitelisted form has no std
    /// Child at all (stable Rust cannot wrap a raw handle in one), so it
    /// yields its OwnedHandle directly. Callers sample only at reap
    /// points, while this wrapper is still live.
    pub fn process_handle(&self) -> HANDLE {
        use std::os::windows::io::AsRawHandle;
        match &self.inner {
            SpawnedChildInner::Std(child) => child.as_raw_handle() as HANDLE,
            SpawnedChildInner::Whitelisted { process, .. } => process.as_raw_handle() as HANDLE,
        }
    }

    fn whitelisted_status(
        process: &std::os::windows::io::OwnedHandle,
        timeout_ms: DWORD,
    ) -> std::io::Result<Option<std::process::ExitStatus>> {
        use std::os::windows::io::AsRawHandle;
        use std::os::windows::process::ExitStatusExt;
        const WAIT_OBJECT_0: DWORD = 0;
        const WAIT_TIMEOUT: DWORD = 0x102;
        let raw = process.as_raw_handle() as HANDLE;
        let r = unsafe { sys_wait_for_single_object(raw, timeout_ms) };
        match r {
            WAIT_OBJECT_0 => {
                let mut code: DWORD = 0;
                if unsafe { sys_get_exit_code_process(raw, &mut code) } == 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(Some(std::process::ExitStatus::from_raw(code)))
            }
            WAIT_TIMEOUT => Ok(None),
            _ => Err(std::io::Error::last_os_error()),
        }
    }

    pub fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        match &mut self.inner {
            SpawnedChildInner::Std(child) => child.try_wait(),
            SpawnedChildInner::Whitelisted { process, .. } => Self::whitelisted_status(process, 0),
        }
    }

    pub fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        match &mut self.inner {
            SpawnedChildInner::Std(child) => child.wait(),
            SpawnedChildInner::Whitelisted { process, .. } => {
                Ok(
                    Self::whitelisted_status(process, 0xFFFF_FFFF)?.unwrap_or_else(|| {
                        use std::os::windows::process::ExitStatusExt;
                        std::process::ExitStatus::from_raw(1)
                    }),
                )
            }
        }
    }

    pub fn kill(&mut self) -> std::io::Result<()> {
        match &mut self.inner {
            SpawnedChildInner::Std(child) => child.kill(),
            SpawnedChildInner::Whitelisted { process, .. } => {
                use std::os::windows::io::AsRawHandle;
                let raw = process.as_raw_handle() as HANDLE;
                if unsafe { sys_terminate_process(raw, 1) } == 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            }
        }
    }
}

impl From<std::process::Child> for SpawnedChild {
    fn from(child: std::process::Child) -> Self {
        Self {
            inner: SpawnedChildInner::Std(child),
        }
    }
}

impl SpawnedChild {
    /// Wrap an already-owned process handle as a Whitelisted child
    /// (rubash#3467): the foreground-stop arm duplicates a live
    /// `std::process::Child`'s handle so the stopped process stays
    /// waitable after the caller drops the `Child` that waited on it.
    /// The duplicate carries the same access as the source handle, so
    /// `try_wait`/`wait`/`kill` behave exactly like the Std form.
    pub fn from_owned_handle(handle: std::os::windows::io::OwnedHandle, pid: u32) -> Self {
        Self {
            inner: SpawnedChildInner::Whitelisted {
                process: handle,
                pid,
            },
        }
    }
}

/// Take ownership of a pipe end as a raw HANDLE (coproc endpoints).
pub fn into_handle(pipe: impl std::os::windows::io::IntoRawHandle) -> HANDLE {
    pipe.into_raw_handle() as HANDLE
}

/// Single-handle physical-path resolution for the `$(cd X && pwd)` command
/// substitution fast path (rubash#375). `std::fs::canonicalize` +
/// `Path::is_dir` pay two `CreateFileW` round trips per call (~120µs measured
/// on NTFS under a DEBUG-trap loop); this opens the target ONCE with
/// `FILE_FLAG_BACKUP_SEMANTICS` and reads both the directory attribute and
/// the final (symlink-resolved, verbatim `\\?\`) path off that handle — the
/// same two facts `canonicalize` + `is_dir` deliver.
///
/// Output parity with `fs::canonicalize`:
///   - `GetFinalPathNameByHandleW` (flags 0 = FILE_NAME_NORMALIZED |
///     VOLUME_NAME_DOS) yields the `\\?\C:\...` verbatim form canonicalize
///     returns, with symlinks/reparse points resolved and 8.3 short names
///     expanded to the on-disk long name.
///   - A missing target fails `CreateFileW` exactly where `canonicalize`
///     errors; an existing non-directory keeps the handle open fine (backup
///     semantics) and reports `is_dir == false`, mirroring canonicalize-Ok +
///     `is_dir() == false`.
pub fn canonical_physical_dir(path: &std::path::Path) -> Option<(std::path::PathBuf, bool)> {
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let handle = unsafe {
        sys_create_file_w(
            wide.as_ptr(),
            0, // query attributes only; no access rights to conflict with locks
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            0,
        )
    };
    if handle == INVALID_HANDLE_VALUE || handle == 0 {
        return None;
    }
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let is_dir = unsafe { sys_get_file_information_by_handle(handle, &mut info) } != 0
        && (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0;
    let mut buf: Vec<u16> = vec![0u16; 1024];
    let n = loop {
        let n = unsafe {
            sys_get_final_path_name_by_handle_w(handle, buf.as_mut_ptr(), buf.len() as DWORD, 0)
        };
        if n > 0 && n as usize > buf.len() {
            // Required size (excluding the NUL) — grow and retry.
            buf.resize(n as usize + 1, 0);
            continue;
        }
        break n;
    };
    unsafe { close_handle_raw(handle) };
    if n == 0 {
        return None;
    }
    buf.truncate(n as usize);
    Some((
        std::path::PathBuf::from(String::from_utf16_lossy(&buf)),
        is_dir,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn make_file(name: &str, contents: &[u8]) -> String {
        let dir = std::env::temp_dir().join("fdtable-engine-tests");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        let mut f = std::fs::File::create(&path).unwrap();
        f.write_all(contents).unwrap();
        path.to_str().unwrap().to_string()
    }

    const PAYLOAD: &[u8] = b"abcdefghij";

    #[test]
    fn zero_count_file_read_preserves_offset() {
        use std::os::windows::io::AsRawHandle;
        let path = make_file("zero-count.txt", PAYLOAD);
        let file = std::fs::File::open(path).unwrap();
        let handle = file.as_raw_handle() as HANDLE;
        assert!(read_some(handle, 0).unwrap().is_empty());
        assert_eq!(read_some(handle, 1).unwrap(), b"a");
    }

    #[test]
    fn dup_shares_file_offset() {
        let path = make_file("offset.txt", PAYLOAD);
        let mut t = FdTable::new();
        t.open_read(3, &path).unwrap();
        assert_eq!(t.read_n(3, 4).unwrap(), b"abcd");
        t.dup(3, 4).unwrap();
        // slot 4 continues where slot 3 left off - the core hypothesis.
        assert_eq!(t.read_n(4, 3).unwrap(), b"efg");
        // and slot 3 continues where 4 left off.
        assert_eq!(t.read_n(3, 3).unwrap(), b"hij");
        assert_eq!(t.read_n(4, 1).unwrap(), b"" /* EOF, shared offset */);
    }

    #[test]
    fn seek_via_one_slot_moves_other() {
        let path = make_file("seek.txt", PAYLOAD);
        let mut t = FdTable::new();
        t.open_read(3, &path).unwrap();
        t.dup(3, 5).unwrap();
        t.seek(5, 8).unwrap();
        assert_eq!(t.read_n(3, 2).unwrap(), b"ij");
    }

    #[test]
    fn dos_device_path_detection() {
        use std::path::Path;
        for name in [
            "CON", "con", "CONIN$", "CONOUT$", "PRN", "AUX", "NUL", "COM1", "com9", "LPT1", "lpt9",
        ] {
            assert!(is_dos_device_path(Path::new(name)), "{name}");
        }
        assert!(is_dos_device_path(Path::new(r"\\.\COM3")));
        assert!(is_dos_device_path(Path::new(r"\\.\con")));
        for name in ["COM0", "COM10", "LPT0", "CONSOLE", "CONX", "", "file.txt"] {
            assert!(!is_dos_device_path(Path::new(name)), "{name}");
        }
        // A directory-qualified name is a file path, not the device.
        assert!(!is_dos_device_path(Path::new(r"C:\tmp\CON")));
        assert!(!is_dos_device_path(Path::new("dir/CON")));
    }

    #[test]
    fn close_one_slot_other_slot_alive() {
        let path = make_file("close.txt", PAYLOAD);
        let mut t = FdTable::new();
        t.open_read(3, &path).unwrap();
        t.dup(3, 4).unwrap();
        t.close(3).unwrap();
        assert!(!t.is_open(3));
        assert!(t.is_open(4));
        assert_eq!(
            t.read_n(4, 4).unwrap(),
            b"abcd",
            "duplicate keeps the object alive"
        );
        t.close(4).unwrap();
        assert!(t.read_n(4, 1).is_err());
    }

    #[test]
    fn fork_table_close_isolation() {
        let path = make_file("fork.txt", PAYLOAD);
        let mut parent = FdTable::new();
        parent.open_read(3, &path).unwrap();
        let mut child = parent.fork_table().unwrap();
        // child closes its fd: `( exec 3<&- )` must not touch the parent
        child.close(3).unwrap();
        assert!(parent.is_open(3));
        assert_eq!(parent.read_n(3, 4).unwrap(), b"abcd");
        // and the child's duplicate was properly closed, too
        assert!(child.read_n(3, 1).is_err());
    }

    #[test]
    fn fork_table_offsets_stay_shared_with_parent() {
        let path = make_file("forkshare.txt", PAYLOAD);
        let mut parent = FdTable::new();
        parent.open_read(3, &path).unwrap();
        let child = parent.fork_table().unwrap();
        assert_eq!(child.read_n(3, 4).unwrap(), b"abcd");
        // child's read advanced the shared object: parent continues at 'e'
        assert_eq!(parent.read_n(3, 3).unwrap(), b"efg");
    }

    #[test]
    fn pipe_buffer_shared_across_dup() {
        let mut t = FdTable::new();
        t.open_pipe(3, 9).unwrap();
        t.write_all(9, b"first\nsecond\n").unwrap();
        t.close(9).unwrap(); // EOF for readers; payload stays buffered
        t.dup(3, 4).unwrap();
        assert_eq!(t.read_n(3, 6).unwrap(), b"first\n");
        // duplicate read end consumes the same stream, not a copy
        assert_eq!(t.read_n(4, 7).unwrap(), b"second\n");
        assert_eq!(t.read_n(3, 1).unwrap(), b"");
    }

    #[test]
    fn install_closes_replaced_entry() {
        let p1 = make_file("inst1.txt", PAYLOAD);
        let p2 = make_file("inst2.txt", b"XYZ");
        let mut t = FdTable::new();
        t.open_read(3, &p1).unwrap();
        t.open_read(3, &p2).unwrap(); // replaces fd 3; old handle closed
        assert_eq!(t.read_n(3, 3).unwrap(), b"XYZ");
    }

    #[test]
    fn inheritable_flag_roundtrip() {
        let path = make_file("inh.txt", PAYLOAD);
        let mut t = FdTable::new();
        t.open_read(3, &path).unwrap();
        assert!(!t.entry(3).unwrap().is_inheritable());
        t.mark_inheritable(3).unwrap();
        assert!(t.entry(3).unwrap().is_inheritable());
        assert_eq!(t.inheritable_handles(), vec![t.query(3).unwrap()]);
    }

    #[test]
    fn closesocket_used_for_socket_handles() {
        use std::net::{TcpListener, TcpStream};
        use std::os::windows::io::IntoRawSocket;
        use windows_sys::Win32::Networking::WinSock::{WSAGetLastError, SOCKET_ERROR, WSAENOTSOCK};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        // Case 1: FdTable::close dispatches socket handles to closesocket.
        let client1 = TcpStream::connect(addr).unwrap();
        let _accepted1 = listener.accept().unwrap();
        let h1 = client1.into_raw_socket() as HANDLE;
        assert!(is_socket_handle(h1));

        let mut table = FdTable::new();
        table.install(3, h1).unwrap();
        assert_eq!(table.close(3), Ok(()));
        assert_eq!(unsafe { closesocket(h1 as usize) }, SOCKET_ERROR);
        assert_eq!(unsafe { WSAGetLastError() }, WSAENOTSOCK);

        // Case 2: the fd layer's close_handle dispatches socket handles to
        // closesocket (not to Win32 CloseHandle, which would leave the
        // Winsock table entry behind).
        let client2 = TcpStream::connect(addr).unwrap();
        let _accepted2 = listener.accept().unwrap();
        let h2 = client2.into_raw_socket() as HANDLE;
        assert!(is_socket_handle(h2));

        close_handle(h2);
        assert_eq!(unsafe { closesocket(h2 as usize) }, SOCKET_ERROR);
        assert_eq!(unsafe { WSAGetLastError() }, WSAENOTSOCK);
    }

    #[test]
    fn redirect_file_from_stream_marks_socket() {
        use std::net::{TcpListener, TcpStream, UdpSocket};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = TcpStream::connect(addr).unwrap();
        let _accepted = listener.accept().unwrap();

        let file = RedirectFile::from(client);
        assert!(file.is_socket());
        assert!(is_socket_handle(file.as_raw()));

        let udp_client = UdpSocket::bind("127.0.0.1:0").unwrap();
        udp_client.connect(addr).unwrap();
        let udp = RedirectFile::from(udp_client);
        assert!(udp.is_socket());
    }

    #[test]
    fn redirect_file_from_fs_file_is_not_socket() {
        let path = make_file("redirect-file.txt", PAYLOAD);
        let file = RedirectFile::from(std::fs::File::open(&path).unwrap());
        assert!(!file.is_socket());
        assert!(file.as_file().is_some());
        assert_eq!(file.into_file().map(|_| ()), Some(()));
    }

    #[test]
    fn redirect_file_socket_drop_runs_closesocket() {
        use std::net::{TcpListener, TcpStream, UdpSocket};
        use windows_sys::Win32::Networking::WinSock::{WSAGetLastError, SOCKET_ERROR, WSAENOTSOCK};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = TcpStream::connect(addr).unwrap();
        let _accepted = listener.accept().unwrap();

        let file = RedirectFile::from(client);
        let raw = file.as_raw();
        drop(file);
        // Dropping the socket variant must run closesocket: a second
        // closesocket on the same value reports WSAENOTSOCK (the
        // pre-#4211 File wrapper would have run CloseHandle instead,
        // leaving the socket alive and this call succeeding).
        assert_eq!(unsafe { closesocket(raw as usize) }, SOCKET_ERROR);
        assert_eq!(unsafe { WSAGetLastError() }, WSAENOTSOCK);

        // The UdpSocket arm wraps the same OwnedSocket and drops the
        // same way.
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        udp.connect(addr).unwrap();
        let udp_file = RedirectFile::from(udp);
        let udp_raw = udp_file.as_raw();
        drop(udp_file);
        assert_eq!(unsafe { closesocket(udp_raw as usize) }, SOCKET_ERROR);
        assert_eq!(unsafe { WSAGetLastError() }, WSAENOTSOCK);
    }

    #[test]
    fn redirect_file_try_clone_duplicates_socket() {
        use std::net::{TcpListener, TcpStream};
        use windows_sys::Win32::Networking::WinSock::{WSAGetLastError, SOCKET_ERROR, WSAENOTSOCK};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = TcpStream::connect(addr).unwrap();
        let _accepted = listener.accept().unwrap();

        let file = RedirectFile::from(client);
        let dup = file.try_clone().unwrap();
        assert!(dup.is_socket());
        assert!(is_socket_handle(dup.as_raw()));
        assert_ne!(dup.as_raw(), file.as_raw());

        // Both owned duplicates close cleanly through closesocket.
        let dup_raw = dup.as_raw();
        let raw = file.as_raw();
        drop(dup);
        drop(file);
        assert_eq!(unsafe { closesocket(dup_raw as usize) }, SOCKET_ERROR);
        assert_eq!(unsafe { WSAGetLastError() }, WSAENOTSOCK);
        assert_eq!(unsafe { closesocket(raw as usize) }, SOCKET_ERROR);
        assert_eq!(unsafe { WSAGetLastError() }, WSAENOTSOCK);
    }

    #[test]
    fn file_fd_socket_close_now_runs_closesocket() {
        use std::net::{TcpListener, TcpStream};
        use windows_sys::Win32::Networking::WinSock::{WSAGetLastError, SOCKET_ERROR, WSAENOTSOCK};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = TcpStream::connect(addr).unwrap();
        let _accepted = listener.accept().unwrap();

        let file_fd = crate::executor::fd_table::FileFd::from_redirect_file(
            RedirectFile::from(client),
            std::path::PathBuf::from("/dev/tcp/127.0.0.1"),
        );
        assert!(file_fd.is_socket);

        // duplicate_redirect_file runs the WSADuplicateSocket path;
        // the result keeps the socket classification.
        let dup = file_fd.duplicate_redirect_file().unwrap();
        assert!(dup.is_socket());
        assert!(is_socket_handle(dup.as_raw()));
        drop(dup);

        let raw = file_fd.handle;
        file_fd.close_now();
        assert_eq!(unsafe { closesocket(raw as usize) }, SOCKET_ERROR);
        assert_eq!(unsafe { WSAGetLastError() }, WSAENOTSOCK);
    }

    #[test]
    fn file_fd_duplicate_preserves_socket_flag() {
        use std::net::{TcpListener, TcpStream};
        use windows_sys::Win32::Networking::WinSock::{WSAGetLastError, SOCKET_ERROR, WSAENOTSOCK};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = TcpStream::connect(addr).unwrap();
        let _accepted = listener.accept().unwrap();

        let file_fd = crate::executor::fd_table::FileFd::from_redirect_file(
            RedirectFile::from(client),
            std::path::PathBuf::from("/dev/tcp/127.0.0.1"),
        );
        let dup = file_fd.duplicate().unwrap();
        assert!(dup.is_socket);
        assert!(is_socket_handle(dup.handle));
        let dup_raw = dup.handle;
        dup.close_now();
        assert_eq!(unsafe { closesocket(dup_raw as usize) }, SOCKET_ERROR);
        assert_eq!(unsafe { WSAGetLastError() }, WSAENOTSOCK);
    }

    #[test]
    fn handle_to_redirect_file_adopts_socket_as_socket() {
        use std::net::{TcpListener, TcpStream};
        use std::os::windows::io::IntoRawSocket;
        use windows_sys::Win32::Networking::WinSock::{WSAGetLastError, SOCKET_ERROR, WSAENOTSOCK};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = TcpStream::connect(addr).unwrap();
        let _accepted = listener.accept().unwrap();
        let raw = client.into_raw_socket() as HANDLE;

        let file = handle_to_redirect_file(raw);
        assert!(file.is_socket());
        drop(file);
        assert_eq!(unsafe { closesocket(raw as usize) }, SOCKET_ERROR);
        assert_eq!(unsafe { WSAGetLastError() }, WSAENOTSOCK);
    }

    #[test]
    fn redirect_file_write_all_sends_on_socket() {
        use std::io::Read as _;
        use std::net::{TcpListener, TcpStream};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = TcpStream::connect(addr).unwrap();
        let (mut accepted, _) = listener.accept().unwrap();

        let file = RedirectFile::from(client);
        file.write_all(b"ping").unwrap();

        let mut buf = [0u8; 16];
        let n = accepted.read(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"ping");
    }
}
