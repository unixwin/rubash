use super::test_path;
use crate::executor::markers::DATA_DOLLAR;
use std::fs;
#[cfg(windows)]
use std::fs::File;
use std::io::{self, IsTerminal};

/// rubash#3432: the (dev, inode, mtime) of an fd-alias operand,
/// from the `__RUBASH_FD_STAT_<fd>` mark the executor mints by
/// fstat(2) on the fd-table entry's kernel handle (unix only). GNU
/// never special-cases these names in test.c — sh_stat
/// (lib/sh/eaccess.c:80) stats the descriptor the process holds,
/// and in GNU the shell's OS fd N IS user fd N, so a plain stat()
/// of /proc/self/fd/N lands on the bound file. Rubash's fd table
/// is virtual: the shell permanently holds its cwd anchor at OS fd
/// 3, so user fd 3's file lands on the next free OS fd and every
/// higher user fd cascades — a plain stat() of /proc/self/fd/N
/// reads OS fd N, the PREVIOUS user fd's file (the anchor directory
/// for N=3). Only the fstat of the entry's handle names the same
/// file, and only it answers for pipes, sockets, devices, and
/// deleted files, which have no re-stat-able path.
fn fd_alias_stat(
    operand: &str,
    env_vars: &crate::shell::var_table::VarTable,
) -> Option<(u64, u64, std::time::SystemTime)> {
    let fd = crate::special_paths::fd_alias_target(operand)?;
    let mark = env_vars.get(&format!("{}{fd}", crate::executor::types::FD_STAT_PREFIX))?;
    let mut parts = mark.split_ascii_whitespace();
    let dev: u64 = parts.next()?.parse().ok()?;
    let ino: u64 = parts.next()?.parse().ok()?;
    let sec: i64 = parts.next()?.parse().ok()?;
    let nsec: i64 = parts.next()?.parse().ok()?;
    Some((dev, ino, stat_mark_time(sec, nsec)))
}

/// rubash#3432: rebuild a SystemTime from a timespec's (sec, nsec)
/// pair. The nanosecond part counts forward from the whole second
/// even before the epoch, so a negative sec subtracts the whole
/// seconds and adds the nanoseconds back.
fn stat_mark_time(sec: i64, nsec: i64) -> std::time::SystemTime {
    let nsec = nsec.clamp(0, 999_999_999) as u32;
    if sec >= 0 {
        std::time::SystemTime::UNIX_EPOCH + std::time::Duration::new(sec as u64, nsec)
    } else {
        std::time::SystemTime::UNIX_EPOCH - std::time::Duration::new(sec.unsigned_abs(), 0)
            + std::time::Duration::new(0, nsec)
    }
}

/// rubash#3432: the bound target path of an fd-alias operand, from
/// the `__RUBASH_FD_TARGET_<fd>` mark — the re-stat-able face of a
/// file-backed fd, and the rung the binary operators fall back to
/// where no STAT mark is minted (Windows).
fn fd_alias_target_path(
    operand: &str,
    env_vars: &crate::shell::var_table::VarTable,
) -> Option<String> {
    let fd = crate::special_paths::fd_alias_target(operand)?;
    env_vars
        .get(&format!("{}{fd}", crate::executor::types::FD_TARGET_PREFIX))
        .cloned()
}

/// Normalize the platform `file_identity` to (u64, u64): unix
/// already is, Windows widens the u32 volume serial.
#[cfg(unix)]
fn identity_u64(identity: (u64, u64)) -> (u64, u64) {
    identity
}

#[cfg(not(unix))]
fn identity_u64(identity: (u32, u64)) -> (u64, u64) {
    (u64::from(identity.0), identity.1)
}

/// rubash#3432: the (dev, inode) identity of a binary-op operand,
/// resolved through the shell's fd table when the operand names an
/// fd alias. Resolution ladder, most exact first: (1) the STAT
/// mark — fstat of the bound descriptor, exact for pipes, sockets,
/// devices and deleted files too; (2) the TARGET mark's path,
/// re-statted (the Windows rung, where no STAT mark is minted);
/// (3) the literal path — the pre-#3432 behaviour, kept for plain
/// paths and for unsynced embedders.
fn operand_identity(
    operand: &str,
    env_vars: &crate::shell::var_table::VarTable,
) -> Option<(u64, u64)> {
    if let Some((dev, ino, _)) = fd_alias_stat(operand, env_vars) {
        return Some((dev, ino));
    }
    if let Some(target) = fd_alias_target_path(operand, env_vars) {
        return file_identity(&test_path(&target, env_vars)).map(identity_u64);
    }
    file_identity(&test_path(operand, env_vars)).map(identity_u64)
}

pub(super) fn modified(
    path: &str,
    env_vars: &crate::shell::var_table::VarTable,
) -> Option<std::time::SystemTime> {
    // rubash#3432: the same ladder as operand_identity — the STAT
    // mark names the bound descriptor's mtime; the TARGET mark's
    // path is the Windows rung; the literal path is the pre-#3432
    // behaviour.
    if let Some((_, _, mtime)) = fd_alias_stat(path, env_vars) {
        return Some(mtime);
    }
    if let Some(target) = fd_alias_target_path(path, env_vars) {
        return fs::metadata(test_path(&target, env_vars))
            .and_then(|metadata| metadata.modified())
            .ok();
    }
    fs::metadata(test_path(path, env_vars))
        .and_then(|metadata| metadata.modified())
        .ok()
}

pub(super) fn modified_since_last_read(
    path: &str,
    env_vars: &crate::shell::var_table::VarTable,
) -> bool {
    // GNU test.c:569-574 (`-N`): stat must succeed, then mtime > atime —
    // strictly newer, so a just-touched file (atime == mtime) is false.
    let Ok(metadata) = fs::metadata(test_path(path, env_vars)) else {
        return false;
    };
    let Ok(modified) = metadata.modified() else {
        return true;
    };
    let Ok(accessed) = metadata.accessed() else {
        return true;
    };
    modified > accessed
}

pub(super) fn fd_is_terminal(operand: &str, env_vars: &crate::shell::var_table::VarTable) -> bool {
    let Ok(fd) = operand.parse::<i32>() else {
        return false;
    };
    // GNU test.c → isatty(fd): the answer tracks the descriptor's CURRENT
    // target, not the process std handle — `t -t 0 < /dev/tty` is true
    // even when the host stdin is a pipe. The executor mirrors its fd
    // table into __RUBASH_FD_TERMINAL_<fd> before dispatching the builtin.
    if let Some(mark) = env_vars.get(&format!("__RUBASH_FD_TERMINAL_{fd}")) {
        return mark == "1";
    }
    match fd {
        0 => io::stdin().is_terminal(),
        1 => io::stdout().is_terminal(),
        2 => io::stderr().is_terminal(),
        _ => false,
    }
}

#[derive(Clone, Copy)]
pub(super) enum UnixFileKind {
    BlockDevice,
    CharDevice,
    Fifo,
    Socket,
}

#[cfg(unix)]
pub(super) fn file_type_matches(
    path: &str,
    env_vars: &crate::shell::var_table::VarTable,
    kind: UnixFileKind,
) -> bool {
    use std::os::unix::fs::FileTypeExt;

    let Ok(metadata) = fs::metadata(test_path(path, env_vars)) else {
        return false;
    };
    let file_type = metadata.file_type();
    match kind {
        UnixFileKind::BlockDevice => file_type.is_block_device(),
        UnixFileKind::CharDevice => file_type.is_char_device(),
        UnixFileKind::Fifo => file_type.is_fifo(),
        UnixFileKind::Socket => file_type.is_socket(),
    }
}

#[cfg(windows)]
pub(super) fn file_type_matches(
    path: &str,
    env_vars: &crate::shell::var_table::VarTable,
    kind: UnixFileKind,
) -> bool {
    // S_ISCHR port: the only character devices the path map can resolve
    // are the console (CON via /dev/tty, CONIN$/CONOUT$ via /dev/std*)
    // and NUL. Open and ask GetFileType rather than probing metadata —
    // device names have no filesystem metadata.
    use std::os::windows::io::AsRawHandle;
    if !matches!(kind, UnixFileKind::CharDevice) {
        return false;
    }
    File::open(test_path(path, env_vars))
        .map(|file| crate::fd::is_char_device_handle(file.as_raw_handle() as _))
        .unwrap_or(false)
}

#[cfg(not(any(unix, windows)))]
pub(super) fn file_type_matches(
    _path: &str,
    _env_vars: &crate::shell::var_table::VarTable,
    _kind: UnixFileKind,
) -> bool {
    false
}

#[cfg(unix)]
pub(super) fn file_mode_has_bit(
    path: &str,
    env_vars: &crate::shell::var_table::VarTable,
    bit: u32,
) -> bool {
    use std::os::unix::fs::PermissionsExt;

    let Ok(metadata) = fs::metadata(test_path(path, env_vars)) else {
        return false;
    };
    metadata.permissions().mode() & bit != 0
}

/// test -r/-w/-x backend on unix: sh_eaccess (lib/sh/eaccess.c:194) is
/// faccessat(AT_FDCWD, path, mode, AT_EACCESS) on Linux glibc builds —
/// the effective-uid access check, so `test -x /etc/hostname` is false
/// for the 644 file even when running as root (kernel X_OK rule).
///
/// Android/bionic: the 4-arg faccessat returns EINVAL for EVERY nonzero
/// flag (the faccessat2 syscall is seccomp-filtered on Android), and the
/// platform linux/fcntl.h resolves AT_EACCESS to 0 — so the GNU build
/// for this platform (Termux bash config.h: HAVE_FACCESSAT=1) compiles
/// the same eaccess.c:203 call but ends up running faccessat(..., 0), a
/// plain real-ids access(2). Real and effective ids are always equal
/// for app processes (no setuid), so access() IS the effective-id check
/// GNU lands on; when the ids ever differ, do the stat-based check GNU
/// itself falls back to (eaccess.c:223-233 -> sh_stataccess).
#[cfg(unix)]
pub(super) fn test_unix_eaccess(
    operand: &str,
    env_vars: &crate::shell::var_table::VarTable,
    mode: std::os::raw::c_int,
) -> bool {
    let path = test_path(operand, env_vars);
    test_unix_eaccess_path(&path, mode)
}

#[cfg(unix)]
pub(super) fn test_unix_eaccess_path(path: &std::path::Path, mode: std::os::raw::c_int) -> bool {
    let Ok(cpath) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
        return false;
    };
    #[cfg(target_os = "android")]
    {
        if unsafe { libc::getuid() == libc::geteuid() && libc::getgid() == libc::getegid() } {
            unsafe { libc::access(cpath.as_ptr(), mode) == 0 }
        } else {
            sh_stataccess(&path, mode)
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        unsafe { libc::faccessat(libc::AT_FDCWD, cpath.as_ptr(), mode, libc::AT_EACCESS) == 0 }
    }
}

/// Port of GNU sh_stataccess (lib/sh/eaccess.c:136-165): what access(2)
/// does, but checked against the EFFECTIVE uid and gid — and without
/// telling root that every file is executable. Reached on Android only
/// when real != effective ids, the same corner where GNU uses it.
#[cfg(target_os = "android")]
fn sh_stataccess(path: &std::path::Path, mode: std::os::raw::c_int) -> bool {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    let euid = unsafe { libc::geteuid() };
    if euid == 0 {
        // Root can read or write any file, and execute any file that has
        // any one of the execute bits set.
        if mode & libc::X_OK == 0 {
            return true;
        }
        if metadata.permissions().mode() & 0o111 != 0 {
            return true;
        }
    }

    let mut shifted = mode;
    if metadata.uid() == euid {
        shifted <<= 6;
    } else if group_member(metadata.gid()) {
        shifted <<= 3;
    }
    metadata.permissions().mode() & shifted as u32 != 0
}

/// Port of GNU group_member (general.c:1334): is `gid` the real gid, the
/// effective gid, or one of the supplementary groups.
#[cfg(target_os = "android")]
fn group_member(gid: libc::gid_t) -> bool {
    if gid == unsafe { libc::getgid() } || gid == unsafe { libc::getegid() } {
        return true;
    }
    let count = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
    if count <= 0 {
        return false;
    }
    let mut groups = vec![0 as libc::gid_t; count as usize];
    let filled = unsafe { libc::getgroups(count, groups.as_mut_ptr()) };
    filled > 0 && groups[..filled as usize].contains(&gid)
}

#[cfg(not(unix))]
pub(super) fn file_mode_has_bit(
    _path: &str,
    _env_vars: &crate::shell::var_table::VarTable,
    _bit: u32,
) -> bool {
    false
}

#[cfg(unix)]
pub(super) fn file_owned_by_effective_user(
    path: &str,
    env_vars: &crate::shell::var_table::VarTable,
) -> bool {
    use std::os::unix::fs::MetadataExt;

    let Ok(metadata) = fs::metadata(test_path(path, env_vars)) else {
        return false;
    };
    metadata.uid() == unsafe { libc::geteuid() }
}

#[cfg(not(unix))]
pub(super) fn file_owned_by_effective_user(
    path: &str,
    env_vars: &crate::shell::var_table::VarTable,
) -> bool {
    test_path(path, env_vars).exists()
}

#[cfg(unix)]
pub(super) fn file_owned_by_effective_group(
    path: &str,
    env_vars: &crate::shell::var_table::VarTable,
) -> bool {
    use std::os::unix::fs::MetadataExt;

    let Ok(metadata) = fs::metadata(test_path(path, env_vars)) else {
        return false;
    };
    metadata.gid() == unsafe { libc::getegid() }
}

#[cfg(not(unix))]
pub(super) fn file_owned_by_effective_group(
    path: &str,
    env_vars: &crate::shell::var_table::VarTable,
) -> bool {
    test_path(path, env_vars).exists()
}

pub(super) fn same_file(
    left: &str,
    right: &str,
    env_vars: &crate::shell::var_table::VarTable,
) -> bool {
    // GNU general.c:652-670 same_file: stat both operands and compare
    // (st_dev, st_ino) — hardlinks are distinct paths sharing one inode,
    // so a canonical-path comparison misses them. On Windows the
    // equivalent identity is (volume serial, file index).
    // rubash#3432: an fd-alias operand resolves through the fd table
    // (operand_identity), never through the raw OS fd namespace — the
    // shell's OS fd N is the previous user fd's file, so a plain
    // stat() of /proc/self/fd/N answers for the wrong file.
    match (
        operand_identity(left, env_vars),
        operand_identity(right, env_vars),
    ) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

#[cfg(windows)]
fn file_identity(path: &std::path::Path) -> Option<(u32, u64)> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING,
    };
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // DesiredAccess 0 queries metadata without requiring data access;
    // FILE_FLAG_BACKUP_SEMANTICS lets directories resolve an identity too.
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(handle, &mut info) };
    unsafe {
        CloseHandle(handle);
    }
    (ok != 0).then(|| {
        (
            info.dwVolumeSerialNumber,
            ((info.nFileIndexHigh as u64) << 32) | u64::from(info.nFileIndexLow),
        )
    })
}

#[cfg(unix)]
fn file_identity(path: &std::path::Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path)
        .ok()
        .map(|metadata| (metadata.dev(), metadata.ino()))
}

pub(crate) const EMULATED_FILE_MODES: &str = "__RUBASH_FILE_MODES";

/// The mode recorded by the emulated chmod for this path, if any. Entries are
/// stored as windows-path=octal pairs separated by the unit separator.
/// Windows-port-only layer: unix reads the real inode mode (faccessat /
/// PermissionsExt) and never consults this store.
#[cfg_attr(unix, allow(dead_code))]
pub(crate) fn emulated_file_mode(
    operand: &str,
    env_vars: &crate::shell::var_table::VarTable,
) -> Option<u32> {
    let windows = test_path(operand, env_vars).to_string_lossy().to_string();
    let entries = env_vars.get(EMULATED_FILE_MODES)?;
    for entry in entries.split(DATA_DOLLAR) {
        let (path, mode) = entry.rsplit_once('=')?;
        if path == windows {
            return u32::from_str_radix(mode, 8).ok();
        }
    }
    None
}
