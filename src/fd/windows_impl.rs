//! Real-handle POSIX fd layer (governance doc 3.6, layer 3 — engine landing).
//!
//! Port of `experiments/fork-hybrid/fdtable-poc/src/lib.rs`. The engine
//! consumes the free functions below through `crate::fd::*`: open / dup /
//! close / read / write / seek / wait / spawn over raw Windows HANDLEs
//! (the engine's descriptor table itself is `crate::executor::fd_table`).
//! Core semantic (empirically verified in the POC):
//! **DuplicateHandle duplicates share the source handle's file offset**
//! (both refer to the same kernel file object), which is exactly what GNU
//! bash's fork+dup2 fd semantics need (`dup` in POSIX shares the open file
//! description; `open` does not).
//!
//! The POC's slot-array model (`FdTable`: one `FdEntry` per slot, with
//! `open` / `dup` / `close` / `query` / `fork_table` — fork copies the fd
//! table, not the file objects) has no engine consumer; it is compiled for
//! tests only, as the harness that pins those kernel-object semantics
//! through the same primitives the engine calls.
//!
//! FFI boundary (rubash#4206): every Win32 function, structure and
//! constant comes from `windows-sys`; nothing here re-declares one. The fd
//! layer's handle carrier [`HANDLE`] crosses into the bindings through
//! `crate::win32_ffi::{sys_handle, local_handle}`.
//!
//! Windows edge case carried over from the POC: a drained anonymous pipe
//! whose write end is closed reports ERROR_BROKEN_PIPE (109) from ReadFile
//! instead of a zero-byte read — `read_some` maps 109 to logical EOF.

use crate::win32_ffi::{is_live_handle, local_handle, sys_handle};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows_sys::Wdk::Storage::FileSystem::{
    FileInternalInformation, NtQueryInformationFile, FILE_INTERNAL_INFORMATION,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, DuplicateHandle, SetHandleInformation, DUPLICATE_SAME_ACCESS, ERROR_BROKEN_PIPE,
    GENERIC_READ, GENERIC_WRITE, HANDLE as SysHandle, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE,
    STATUS_SUCCESS, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Networking::WinSock::{
    closesocket, select, FD_SET, FD_SETSIZE, SOCKET, TIMEVAL,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, GetFileInformationByHandle, GetFileType, GetFinalPathNameByHandleW, ReadFile,
    SetFilePointer, WriteFile, BY_HANDLE_FILE_INFORMATION, CREATE_ALWAYS, CREATE_NEW,
    FILE_APPEND_DATA, FILE_ATTRIBUTE_DIRECTORY, FILE_BEGIN, FILE_CURRENT, FILE_END,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_NAME_NORMALIZED, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_TYPE_CHAR, FILE_TYPE_DISK, FILE_TYPE_PIPE, INVALID_SET_FILE_POINTER,
    OPEN_ALWAYS, OPEN_EXISTING, SYNCHRONIZE, VOLUME_NAME_DOS,
};
use windows_sys::Win32::System::Console::{
    GetConsoleMode, GetStdHandle, PeekConsoleInputW, SetConsoleMode, CONSOLE_MODE,
    ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, INPUT_RECORD, KEY_EVENT, STD_ERROR_HANDLE,
    STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::Pipes::{CreatePipe, GetNamedPipeInfo, PeekNamedPipe};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetCurrentProcess, GetExitCodeProcess,
    InitializeProcThreadAttributeList, UpdateProcThreadAttribute, WaitForSingleObject,
    CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, STARTF_USESTDHANDLES, STARTUPINFOEXW,
    STARTUPINFOW,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

/// The fd layer's handle carrier: a Win32 HANDLE value held as `isize` so
/// handle tables stay `Send + Sync` (the `windows-sys` HANDLE is a raw
/// pointer). Convert at the binding boundary with `crate::win32_ffi`.
pub type HANDLE = isize;

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// DuplicateHandle within this process with the source's access rights.
/// The duplicate names the same kernel object, so a file offset stays
/// shared between the two handles (POSIX `dup`).
fn duplicate_same_access(h: HANDLE, inheritable: bool) -> std::io::Result<HANDLE> {
    let process = unsafe { GetCurrentProcess() };
    let mut target: SysHandle = std::ptr::null_mut();
    let ok = unsafe {
        DuplicateHandle(
            process,
            sys_handle(h),
            process,
            &mut target,
            0,
            i32::from(inheritable),
            DUPLICATE_SAME_ACCESS,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(local_handle(target))
}

/// Anonymous pipe `(read, write)`; both ends inheritable, or neither.
fn create_pipe(inheritable: bool) -> std::io::Result<(HANDLE, HANDLE)> {
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: i32::from(inheritable),
    };
    let mut read: SysHandle = std::ptr::null_mut();
    let mut write: SysHandle = std::ptr::null_mut();
    if unsafe { CreatePipe(&mut read, &mut write, &sa, 0) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok((local_handle(read), local_handle(write)))
}

/// One slot of the POC table (test harness; see the module doc).
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FdEntry {
    pub handle: HANDLE,
    /// inheritable flag mirrors bash's close-on-exec-adjacent bookkeeping;
    /// precise inheritance whitelists use it.
    pub inheritable: bool,
}

#[cfg(test)]
impl FdEntry {
    fn mark_inheritable(&mut self) -> Result<(), String> {
        let ok = unsafe {
            SetHandleInformation(
                sys_handle(self.handle),
                HANDLE_FLAG_INHERIT,
                HANDLE_FLAG_INHERIT,
            )
        };
        if ok == 0 {
            return Err("SetHandleInformation failed".into());
        }
        self.inheritable = true;
        Ok(())
    }

    pub fn is_inheritable(&self) -> bool {
        use windows_sys::Win32::Foundation::GetHandleInformation;
        let mut flags: u32 = 0;
        unsafe {
            GetHandleInformation(sys_handle(self.handle), &mut flags) != 0
                && (flags & HANDLE_FLAG_INHERIT) != 0
        }
    }
}

/// POSIX-style fd table: slots 0.. carry `Option<FdEntry>` (test harness;
/// see the module doc).
#[cfg(test)]
#[derive(Debug, Default)]
pub struct FdTable {
    slots: Vec<Option<FdEntry>>,
}

#[cfg(test)]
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
        if !is_live_handle(handle) {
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
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_TEMPORARY;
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
        let h = create_file_with_flags(
            std::path::Path::new(path),
            GENERIC_READ,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_TEMPORARY,
        )
        .map_err(|_| format!("open_read({path}): CreateFileW failed"))?;
        self.install(slot, h)
    }

    /// Anonymous pipe ends installed in two slots.
    pub fn open_pipe(&mut self, read_slot: usize, write_slot: usize) -> Result<(), String> {
        let (r, w) = create_pipe(true).map_err(|_| "CreatePipe failed".to_string())?;
        self.install(read_slot, r)?;
        self.install(write_slot, w)?;
        Ok(())
    }

    /// Q11 /proc P1: install `content` as a drained-pipe snapshot in `slot`.
    /// The write end is closed before returning, so reads hit EOF at content
    /// end -- the procfs static-snapshot behavior -- and the HANDLE remains a
    /// real byte-stream handle for inheritable-child redirection.
    pub fn install_read_bytes(&mut self, slot: usize, content: &[u8]) -> Result<(), String> {
        let r = install_bytes_read_pipe(content).map_err(|e| format!("install_read_bytes: {e}"))?;
        self.install(slot, r)
    }

    /// `N>&M` / `N<&M`: duplicate the open file description into `slot`.
    /// Both slots then share the kernel file object (and thus the offset).
    pub fn dup(&mut self, from: usize, to: usize) -> Result<(), String> {
        let src = self.query(from).ok_or(format!("dup: fd {from} not open"))?;
        let target = duplicate_same_access(src, false)
            .map_err(|_| format!("dup {from}->{to}: DuplicateHandle failed"))?;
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
                let target = duplicate_same_access(entry.handle, false)
                    .map_err(|_| format!("fork_table: DuplicateHandle fd {i} failed"))?;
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
    pub fn seek(&self, slot: usize, pos: u64) -> Result<(), String> {
        let h = self
            .query(slot)
            .ok_or(format!("seek: fd {slot} not open"))?;
        seek_absolute(h, pos).map_err(|_| format!("seek fd {slot}: SetFilePointer failed"))
    }
}

// ---- engine-facing free functions (FdTable-independent) ----

fn create_file(path: &std::path::Path, access: u32, disposition: u32) -> std::io::Result<HANDLE> {
    create_file_with_flags(path, access, disposition, 0)
}

/// CreateFileW with POSIX sharing (read, write AND delete: without
/// FILE_SHARE_DELETE Windows refuses to unlink a file the shell still holds
/// open — GNU redir.tests removes $TMPDIR/bash-c while fd 6 is `<>`-open).
/// FILE_FLAG_BACKUP_SEMANTICS in `flags` is what lets it open a DIRECTORY
/// handle (backup/restore semantics).
fn create_file_with_flags(
    path: &std::path::Path,
    access: u32,
    disposition: u32,
    flags: u32,
) -> std::io::Result<HANDLE> {
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let h = unsafe {
        CreateFileW(
            wide.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            disposition,
            flags,
            std::ptr::null_mut(),
        )
    };
    if h.is_null() || h == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error());
    }
    Ok(local_handle(h))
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

/// Create an anonymous pipe pre-filled with `content`, write end closed:
/// reads return the bytes then EOF (procfs static-snapshot semantics).
fn install_bytes_read_pipe(content: &[u8]) -> std::io::Result<HANDLE> {
    let (r, w) = create_pipe(true)?;
    let mut written: u32 = 0;
    let write_ok = content.is_empty()
        || unsafe {
            WriteFile(
                sys_handle(w),
                content.as_ptr(),
                content.len() as u32,
                &mut written,
                std::ptr::null_mut(),
            )
        } != 0;
    if !write_ok || written as usize != content.len() {
        let err = std::io::Error::last_os_error();
        unsafe { CloseHandle(sys_handle(r)) };
        unsafe { CloseHandle(sys_handle(w)) };
        return Err(err);
    }
    unsafe { CloseHandle(sys_handle(w)) };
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

/// `N>>file` — O_WRONLY|O_CREAT|O_APPEND. A handle must carry
/// FILE_APPEND_DATA and NOT FILE_WRITE_DATA for Windows to force every
/// write to end-of-file regardless of the shared offset (MSDN:
/// FILE_APPEND_DATA "and not FILE_WRITE_DATA"); GENERIC_WRITE includes
/// FILE_WRITE_DATA, so a GENERIC_WRITE handle wrote at offset 0 and
/// `cmd >>existing` overwrote the head instead of appending.
pub fn open_file_append(path: &std::path::Path) -> std::io::Result<HANDLE> {
    // niubash#519: DOS devices reject FILE_APPEND_DATA; appending to a
    // stream device is a no-op anyway, so GENERIC_WRITE carries `exec
    // 3>>/dev/tty` (redir.c redir_open's open() — O_APPEND on a POSIX tty
    // succeeds, the Windows adaptation must not fail the open).
    if is_dos_device_path(path) {
        return open_file_write(path);
    }
    create_file(path, FILE_APPEND_DATA | SYNCHRONIZE, OPEN_ALWAYS)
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

/// `N>&M` at the kernel level: the duplicate refers to the same file
/// object, so the file offset stays shared.
pub fn duplicate_handle(h: HANDLE) -> std::io::Result<HANDLE> {
    duplicate_same_access(h, false)
}

/// Close a generic OS handle owned by the fd table, dispatching Winsock
/// `SOCKET` handles to `closesocket()` so Winsock's user-space socket table
/// entry is freed rather than leaked behind `CloseHandle()`.
fn close_os_handle(h: HANDLE) -> bool {
    if is_socket_handle(h) {
        unsafe { closesocket(h as SOCKET) == 0 }
    } else {
        unsafe { CloseHandle(sys_handle(h)) != 0 }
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

/// GNU builtins/read.def fstat gate (`tmsec = tmusec = 0` on S_ISREG):
/// a regular-file input disables `read -t` entirely.
pub fn is_disk_file(h: HANDLE) -> bool {
    (unsafe { GetFileType(sys_handle(h)) }) == FILE_TYPE_DISK
}

/// The handle refers to a pipe (FILE_TYPE_PIPE) — GNU test.c's `-p`
/// file test on an fd path (rubash#1467).
pub fn is_pipe_handle(h: HANDLE) -> bool {
    (unsafe { GetFileType(sys_handle(h)) }) == FILE_TYPE_PIPE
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
    let mut junk: u32 = 0;
    (unsafe { GetNamedPipeInfo(sys_handle(h), &mut junk, &mut junk, &mut junk, &mut junk) }) == 0
}

/// Run one byte-I/O operation on a socket HANDLE through std's socket API.
/// `TcpStream::from_raw_socket` is only a recv/send carrier for the raw
/// handle — the fd table owns the close (`close_handle` / `FdTable`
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
    let n = unsafe {
        GetFinalPathNameByHandleW(
            sys_handle(h),
            buf.as_mut_ptr(),
            buf.len() as u32,
            FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
        )
    };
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
    let mut mode: CONSOLE_MODE = 0;
    (unsafe { GetConsoleMode(sys_handle(h), &mut mode) }) != 0
}

/// True when the console input handle is in line-input (cooked) mode.
/// A cooked Windows console has no VEOF of its own: conhost assembles a
/// line and hands its bytes — Ctrl-D included — to ReadFile as data,
/// where a Unix canonical line discipline would have turned the same
/// keystroke into an EOF/flush. The read transports consult this to
/// translate a received 0x04 byte back into those semantics
/// (niubash#684).
pub fn console_line_input_mode(h: HANDLE) -> bool {
    let mut mode: CONSOLE_MODE = 0;
    (unsafe { GetConsoleMode(sys_handle(h), &mut mode) }) != 0 && (mode & ENABLE_LINE_INPUT) != 0
}

/// FILE_TYPE_CHAR check for `test -c` (GNU test.c filetest → S_ISCHR):
/// both the console and NUL qualify as character devices.
pub fn is_char_device_handle(h: HANDLE) -> bool {
    (unsafe { GetFileType(sys_handle(h)) }) == FILE_TYPE_CHAR
}

/// Guard that switches a console input handle to per-character reads for the
/// duration of a `read` builtin call. cooked mode (ENABLE_LINE_INPUT) makes
/// every ReadFile wait for Enter, so `read -n1` cannot see a single
/// keystroke and `read -t 0.05` cannot time out between keys. GNU
/// builtins/read.def:570-590 switches the tty to one-char (or cbreak, when
/// -s) mode for the same reason and restores it when the builtin exits.
/// `None` when `h` is not a console — pipes and files need no mode change.
pub struct ConsoleOnecharGuard {
    handle: HANDLE,
    saved_mode: CONSOLE_MODE,
}

impl ConsoleOnecharGuard {
    /// Console output handle the read consumed bytes are echoed to. ENABLE_
    /// ECHO_INPUT only applies in line mode, so the onechar guard owns the
    /// echo (read.def ttfd_onechar keeps ECHO on through the tty driver).
    pub fn echo_byte(&self, byte: u8) {
        let out = process_std_handle(1);
        if !is_live_handle(out) {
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
            SetConsoleMode(sys_handle(self.handle), self.saved_mode);
        }
    }
}

/// Switch console input `h` to its current mode minus `cleared`, returning
/// the guard that restores the saved mode. `None` (and nothing changed)
/// when `h` is not a console handle — GetConsoleMode succeeds only on
/// consoles — or the console refuses the new mode.
fn enter_console_mode_without(h: HANDLE, cleared: CONSOLE_MODE) -> Option<ConsoleOnecharGuard> {
    let mut saved: CONSOLE_MODE = 0;
    if unsafe { GetConsoleMode(sys_handle(h), &mut saved) } == 0 {
        return None;
    }
    if unsafe { SetConsoleMode(sys_handle(h), saved & !cleared) } == 0 {
        return None;
    }
    Some(ConsoleOnecharGuard {
        handle: h,
        saved_mode: saved,
    })
}

/// Silenced echo with canonical buffering kept — the read.def:603-621
/// `ttfd_noecho` shape (`read -s` without -n/-d): the line discipline still
/// assembles lines, it just does not paint the typed characters.
pub fn enter_console_noecho_mode(h: HANDLE) -> Option<ConsoleOnecharGuard> {
    enter_console_mode_without(h, ENABLE_ECHO_INPUT)
}

/// Enter per-character console read mode. Returns `None` (and changes
/// nothing) when `h` is not a console handle.
pub fn enter_console_onechar_mode(h: HANDLE) -> Option<ConsoleOnecharGuard> {
    enter_console_mode_without(h, ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT)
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
    let ms = timeout.as_millis().min(u128::from(u32::MAX)) as u32;
    match unsafe { WaitForSingleObject(child.as_raw_handle(), ms) } {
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

/// A peeked console input record (wincon INPUT_RECORD) that a following
/// ReadFile on the input handle would deliver: a key-down event carrying a
/// character.
fn is_consumable_key_down(record: &INPUT_RECORD) -> bool {
    if u32::from(record.EventType) != KEY_EVENT {
        return false;
    }
    // EventType == KEY_EVENT selects the KeyEvent arm of the event union.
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
    match unsafe { GetFileType(sys_handle(h)) } {
        FILE_TYPE_CHAR => {
            if is_console_handle(h) {
                /// Batch depth of one readiness poll. A keystroke's
                /// press/release pair plus the window/focus noise between
                /// two readers is far below this; peek is non-consuming, so
                /// a deeper queue only costs a re-peek next poll.
                const PEEK_BATCH: usize = 16;
                let deadline = std::time::Instant::now() + timeout;
                loop {
                    let mut records = [INPUT_RECORD::default(); PEEK_BATCH];
                    let mut read: u32 = 0;
                    let ok = unsafe {
                        PeekConsoleInputW(
                            sys_handle(h),
                            records.as_mut_ptr(),
                            PEEK_BATCH as u32,
                            &mut read,
                        )
                    };
                    if ok != 0
                        && read > 0
                        && records[..read as usize].iter().any(is_consumable_key_down)
                    {
                        return ReadWait::Ready;
                    }
                    if std::time::Instant::now() >= deadline {
                        return ReadWait::Timeout;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
            }
            let ms = timeout.as_millis().min(u128::from(u32::MAX) - 1) as u32;
            match unsafe { WaitForSingleObject(sys_handle(h), ms) } {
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
                let mut avail: u32 = 0;
                let ok = unsafe {
                    PeekNamedPipe(
                        sys_handle(h),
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
    // nfds is ignored on Windows; the set carries the descriptor.
    let mut readfds = FD_SET {
        fd_count: 1,
        fd_array: [h as SOCKET; FD_SETSIZE as usize],
    };
    let tv = TIMEVAL {
        tv_sec: timeout.as_secs().min(i32::MAX as u64) as i32,
        tv_usec: timeout.subsec_micros() as i32,
    };
    match unsafe {
        select(
            0,
            &mut readfds,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &tv,
        )
    } {
        0 => ReadWait::Timeout,
        // A ready count, or SOCKET_ERROR (see above).
        _ => ReadWait::Ready,
    }
}

/// Whether `h` names a directory (rubash#3777): a directory handle
/// opened with FILE_FLAG_BACKUP_SEMANTICS reports FILE_TYPE_DISK
/// like a regular file, so neither GetFileType nor the open outcome
/// separates it — only the file attributes do.
fn is_directory_handle(h: HANDLE) -> bool {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let ok = unsafe { GetFileInformationByHandle(sys_handle(h), &mut info) } != 0;
    ok && (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0
}

/// Read up to `n` bytes; ERROR_BROKEN_PIPE (drained anonymous pipe) is EOF.
pub fn read_some(h: HANDLE, n: usize) -> std::io::Result<Vec<u8>> {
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
            let mut buf = vec![0u8; n.max(1)];
            let got = stream.read(&mut buf)?;
            buf.truncate(got);
            Ok(buf)
        });
    }
    let mut buf = vec![0u8; n.max(1)];
    let mut got: u32 = 0;
    let ok = unsafe {
        ReadFile(
            sys_handle(h),
            buf.as_mut_ptr(),
            n as u32,
            &mut got,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        if std::io::Error::last_os_error().raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) {
            return Ok(Vec::new());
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
    buf.truncate(got as usize);
    Ok(buf)
}

/// Write all bytes to an opened redirect-target `File` through the
/// raw-handle primitive (rubash#2102). A netopen target's File wraps a
/// SOCKET handle: std's `File::write_all` reaches WriteFile, which
/// rejects a socket with ERROR_INVALID_PARAMETER — every write failed
/// `Invalid argument`, live peer or dead, and a dead peer never
/// surfaced its real error. The primitive routes sockets through send
/// (see is_socket_handle / rubash#1976), so a closed peer reports its
/// genuine failure (the WSAECONNRESET/EPIPE family) through
/// sh_chkwrite. The File keeps owning the handle; this only borrows it.
pub fn write_file_all(file: &std::fs::File, bytes: &[u8]) -> std::io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    write_all(local_handle(file.as_raw_handle()), bytes)
}

pub fn write_all(h: HANDLE, bytes: &[u8]) -> std::io::Result<()> {
    crate::fault_injection::maybe_inject_write_fault(None)?;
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
        let mut n: u32 = 0;
        let ok = unsafe {
            WriteFile(
                sys_handle(h),
                bytes[off..].as_ptr(),
                (bytes.len() - off) as u32,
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
    let r = unsafe { SetFilePointer(sys_handle(h), 0, std::ptr::null_mut(), FILE_END) };
    if r == INVALID_SET_FILE_POINTER {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Absolute 64-bit seek (FILE_BEGIN). The buffered record reader uses it to
/// rewind a disk-file handle to the consumed boundary after a chunked
/// read — GNU read.def's zsyncfd (builtins/read.def:940) does the same
/// lseek so duplicated descriptors keep the shared-offset contract.
pub fn seek_absolute(h: HANDLE, pos: u64) -> std::io::Result<()> {
    let mut high = (pos >> 32) as i32;
    let r = unsafe { SetFilePointer(sys_handle(h), pos as u32 as i32, &mut high, FILE_BEGIN) };
    if r == INVALID_SET_FILE_POINTER {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Current 64-bit file position (FILE_CURRENT query).
pub fn file_position(h: HANDLE) -> std::io::Result<u64> {
    let mut high: i32 = 0;
    let r = unsafe { SetFilePointer(sys_handle(h), 0, &mut high, FILE_CURRENT) };
    if r == INVALID_SET_FILE_POINTER {
        return Err(std::io::Error::last_os_error());
    }
    Ok(((high as i64 as u64) << 32) | (r as u64))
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
    create_pipe(false)
}

/// Read all bytes currently available on an anonymous-pipe read handle
/// without blocking (rubash#169 background-capture drain). Non-pipe handles
/// read to EOF; a pipe is peeked then read in chunks until empty.
pub fn read_available(mut file: &std::fs::File) -> std::io::Result<Vec<u8>> {
    use std::os::windows::io::AsRawHandle;
    let h = file.as_raw_handle();
    if unsafe { GetFileType(h) } != FILE_TYPE_PIPE {
        let mut buffer = Vec::new();
        use std::io::Read;
        file.read_to_end(&mut buffer)?;
        return Ok(buffer);
    }
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let mut available: u32 = 0;
        if unsafe {
            PeekNamedPipe(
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
        let mut read_n: u32 = 0;
        if unsafe {
            ReadFile(
                h,
                chunk.as_mut_ptr(),
                want as u32,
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
        std::os::windows::io::OwnedHandle::from_raw_handle(sys_handle(h))
    })
}

/// `N>&M` dup that also marks the duplicate inheritable — a fresh handle we
/// own, so the shared slot handle's inherit flag is never mutated (no
/// cross-thread spawn race).
pub fn duplicate_handle_inheritable(h: HANDLE) -> std::io::Result<HANDLE> {
    duplicate_same_access(h, true)
}

/// Non-inheritable duplicate for parent-side staging holders (the
/// Windows twin of `unix::duplicate_handle_cloexec`).
pub fn duplicate_handle_cloexec(h: HANDLE) -> std::io::Result<HANDLE> {
    duplicate_same_access(h, false)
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
    let id = match fd {
        0 => STD_INPUT_HANDLE,
        1 => STD_OUTPUT_HANDLE,
        _ => STD_ERROR_HANDLE,
    };
    local_handle(unsafe { GetStdHandle(id) })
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
        if is_live_handle(h) {
            unsafe {
                SetHandleInformation(sys_handle(h), HANDLE_FLAG_INHERIT, 0);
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
    if !is_live_handle(h) {
        return None;
    }
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(sys_handle(h), &mut info) } != 0 {
        let dev = u64::from(info.dwVolumeSerialNumber);
        let ino = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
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

    let mut iosb = IO_STATUS_BLOCK::default();
    let mut internal = FILE_INTERNAL_INFORMATION::default();
    let status = unsafe {
        NtQueryInformationFile(
            sys_handle(h),
            &mut iosb,
            (&mut internal as *mut FILE_INTERNAL_INFORMATION).cast(),
            std::mem::size_of::<FILE_INTERNAL_INFORMATION>() as u32,
            FileInternalInformation,
        )
    };
    if status == STATUS_SUCCESS && internal.IndexNumber != 0 {
        return Some((0, internal.IndexNumber as u64, 0, 0));
    }
    None
}

/// Inheritable `NUL` handle (child stdio for a null-redirected fd) —
/// HANDLE_LIST entries must carry HANDLE_FLAG_INHERIT, which sa=null does
/// not set.
pub fn open_null_device_inheritable() -> std::io::Result<HANDLE> {
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: 1,
    };
    let name = to_wide("NUL");
    let h = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            &sa,
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if h.is_null() || h == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error());
    }
    Ok(local_handle(h))
}

// ---------------------------------------------------------------------------
// STARTUPINFOEXW spawn (governance 3.6 step 3): pass a whitelist of
// inheritable handles to the child via PROC_THREAD_ATTRIBUTE_HANDLE_LIST so
// `rubash -c` children see the parent's fd table instead of inheriting every
// inheritable handle in the process.
// ---------------------------------------------------------------------------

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
    #[expect(
        dead_code,
        reason = "unix-only semantics; the shared spawn site sets it on every platform"
    )]
    pub cwd_anchor_fd: Option<i32>,
    /// rubash#2241: job-control process grouping for async respawns.
    /// Unix-only semantics (Windows has no process groups); accepted
    /// for struct parity and ignored by this backend.
    #[expect(
        dead_code,
        reason = "unix-only semantics; the shared spawn site sets it on every platform"
    )]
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
/// (use `duplicate_handle_inheritable` / `open_null_device_inheritable`); a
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
    env_pairs.sort_by(|a, b| a.0.to_uppercase().cmp(&b.0.to_uppercase()));
    let mut env_block: Vec<u16> = Vec::new();
    for (k, v) in &env_pairs {
        env_block.extend(format!("{k}={v}").encode_utf16());
        env_block.push(0);
    }
    env_block.push(0);

    // Whitelist = std handles + extras, deduplicated. The HANDLE_LIST
    // value must be a bare HANDLE[] buffer (passing a Vec's address would
    // serialize ptr/len/cap) that outlives the attribute list.
    let mut handles: Vec<SysHandle> = Vec::new();
    for h in spec
        .std_handles
        .iter()
        .chain(spec.extra_handles.iter())
        .copied()
        .filter(|&h| is_live_handle(h))
        .map(sys_handle)
    {
        if !handles.contains(&h) {
            handles.push(h);
        }
    }

    // Raw attribute list, sized by the probing first call.
    let mut attr_size: usize = 0;
    unsafe {
        let _ = InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut attr_size);
    }
    let attr_layout = std::alloc::Layout::from_size_align(attr_size.max(1), 16)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::OutOfMemory, "attr list"))?;
    let attr_buf = unsafe { std::alloc::alloc(attr_layout) };
    if attr_buf.is_null() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::OutOfMemory,
            "attr list",
        ));
    }
    let attr_list: LPPROC_THREAD_ATTRIBUTE_LIST = attr_buf.cast();
    if unsafe { InitializeProcThreadAttributeList(attr_list, 1, 0, &mut attr_size) } == 0 {
        let err = std::io::Error::last_os_error();
        unsafe { std::alloc::dealloc(attr_buf, attr_layout) };
        return Err(err);
    }
    if unsafe {
        UpdateProcThreadAttribute(
            attr_list,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            handles.as_ptr().cast(),
            std::mem::size_of_val(handles.as_slice()),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    } == 0
    {
        let err = std::io::Error::last_os_error();
        unsafe {
            DeleteProcThreadAttributeList(attr_list);
            std::alloc::dealloc(attr_buf, attr_layout);
        }
        return Err(err);
    }

    let si = STARTUPINFOEXW {
        StartupInfo: STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOEXW>() as u32,
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: sys_handle(spec.std_handles[0]),
            hStdOutput: sys_handle(spec.std_handles[1]),
            hStdError: sys_handle(spec.std_handles[2]),
            ..STARTUPINFOW::default()
        },
        lpAttributeList: attr_list,
    };

    let cwd_w = spec.cwd.as_ref().map(|cwd| to_wide(&cwd.to_string_lossy()));
    let mut pi = PROCESS_INFORMATION::default();
    let orphan_flags = crate::executor::path::orphan_console_creation_flags();
    let ok = unsafe {
        CreateProcessW(
            program_w.as_ptr(),
            cmdline.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | orphan_flags,
            env_block.as_ptr().cast(),
            cwd_w.as_ref().map_or(std::ptr::null(), |cwd| cwd.as_ptr()),
            (&si as *const STARTUPINFOEXW).cast(),
            &mut pi,
        )
    };
    let spawn_error = (ok == 0).then(std::io::Error::last_os_error);
    unsafe {
        DeleteProcThreadAttributeList(attr_list);
        std::alloc::dealloc(attr_buf, attr_layout);
    }
    if let Some(err) = spawn_error {
        return Err(err);
    }
    crate::executor::path::adopt_orphan_console(pi.dwProcessId);
    unsafe {
        CloseHandle(pi.hThread);
    }
    use std::os::windows::io::FromRawHandle;
    let owned = unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(pi.hProcess) };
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
            SpawnedChildInner::Std(child) => local_handle(child.as_raw_handle()),
            SpawnedChildInner::Whitelisted { process, .. } => local_handle(process.as_raw_handle()),
        }
    }

    fn whitelisted_status(
        process: &std::os::windows::io::OwnedHandle,
        timeout_ms: u32,
    ) -> std::io::Result<Option<std::process::ExitStatus>> {
        use std::os::windows::io::AsRawHandle;
        use std::os::windows::process::ExitStatusExt;
        let raw = process.as_raw_handle();
        match unsafe { WaitForSingleObject(raw, timeout_ms) } {
            WAIT_OBJECT_0 => {
                let mut code: u32 = 0;
                if unsafe { GetExitCodeProcess(raw, &mut code) } == 0 {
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
    /// `try_wait` behaves exactly like the Std form.
    pub fn from_owned_handle(handle: std::os::windows::io::OwnedHandle, pid: u32) -> Self {
        Self {
            inner: SpawnedChildInner::Whitelisted {
                process: handle,
                pid,
            },
        }
    }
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
        assert_eq!(unsafe { closesocket(h1 as SOCKET) }, SOCKET_ERROR);
        assert_eq!(unsafe { WSAGetLastError() }, WSAENOTSOCK);

        // Case 2: close_handle dispatches socket handles to closesocket.
        let client2 = TcpStream::connect(addr).unwrap();
        let _accepted2 = listener.accept().unwrap();
        let h2 = client2.into_raw_socket() as HANDLE;
        assert!(is_socket_handle(h2));

        close_handle(h2);
        assert_eq!(unsafe { closesocket(h2 as SOCKET) }, SOCKET_ERROR);
        assert_eq!(unsafe { WSAGetLastError() }, WSAENOTSOCK);
    }
}

/// Take ownership of a pipe end as a raw HANDLE (coproc endpoints).
pub fn into_handle(pipe: impl std::os::windows::io::IntoRawHandle) -> HANDLE {
    local_handle(pipe.into_raw_handle())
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
///   - `GetFinalPathNameByHandleW` (FILE_NAME_NORMALIZED | VOLUME_NAME_DOS)
///     yields the `\\?\C:\...` verbatim form canonicalize returns, with
///     symlinks/reparse points resolved and 8.3 short names expanded to the
///     on-disk long name.
///   - A missing target fails `CreateFileW` exactly where `canonicalize`
///     errors; an existing non-directory keeps the handle open fine (backup
///     semantics) and reports `is_dir == false`, mirroring canonicalize-Ok +
///     `is_dir() == false`.
pub fn canonical_physical_dir(path: &std::path::Path) -> Option<(std::path::PathBuf, bool)> {
    // Desired access 0: query attributes only, no access rights to
    // conflict with locks.
    let handle = sys_handle(
        create_file_with_flags(path, 0, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS).ok()?,
    );
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let is_dir = unsafe { GetFileInformationByHandle(handle, &mut info) } != 0
        && (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0;
    let mut buf: Vec<u16> = vec![0u16; 1024];
    let n = loop {
        let n = unsafe {
            GetFinalPathNameByHandleW(
                handle,
                buf.as_mut_ptr(),
                buf.len() as u32,
                FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
            )
        };
        if n > 0 && n as usize > buf.len() {
            // Required size (excluding the NUL) — grow and retry.
            buf.resize(n as usize + 1, 0);
            continue;
        }
        break n;
    };
    unsafe { CloseHandle(handle) };
    if n == 0 {
        return None;
    }
    buf.truncate(n as usize);
    Some((
        std::path::PathBuf::from(String::from_utf16_lossy(&buf)),
        is_dir,
    ))
}
