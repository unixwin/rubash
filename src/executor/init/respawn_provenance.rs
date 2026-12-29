use super::super::*;

/// Process-global flag: this process is a respawned internal `rubash -c`
/// child (the __RUBASH_SHELL_PID/__RUBASH_COPROC_CHILD marker was seen at
/// Executor::new AND its provenance validated — see
/// [`respawn_provenance_validated`]). Read by main.rs
/// apply_startup_job_control.
pub static RESPAWNED_CHILD: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Transport key stamping the DIRECT spawner's identity on every
/// fork-shaped respawn (async/subshell wrapper, coproc, both
/// process-substitution forms): its process id, plus its kernel start
/// time where the platform exposes one (see [`spawner_stamp_value`]).
/// rubash#2136: the provenance claims
/// (`__RUBASH_SHELL_PID`, `__RUBASH_COPROC_CHILD`) and the state they
/// unlock (`$$` adoption, BASH_SUBSHELL/BASHPID seeds, the positional
/// transport) are only honored when this stamp names the process that
/// actually spawned us — the same getppid cross-check the PDEATHSIG
/// arming uses (rubash#867). Before the stamp existed, the claim keys
/// alone opened the gate, so any parent could forge a child's `$$`,
/// seed its positional parameters, or rewrite its subshell depth by
/// exporting two strings.
pub const RESPAWN_SPAWNER_PID_KEY: &str = "__RUBASH_SPAWNER_PID";

/// rubash#2521: the fd-delivery contract for the `__RUBASH_FD_*` stamps
/// the startup restore collects. The whitelist respawn transport
/// (fd::spawn_whitelisted, whose only caller is
/// execute_background_ast_command) delivers each stamped descriptor
/// AT its stamped number; every other stamp producer (the external
/// ambient pin pass, the input/output procsub spawns, the coproc
/// spawn) pins each carrier AT its slot fd, so for their stamps the
/// stamped number is the PARENT's descriptor number and designates
/// nothing in the child. The whitelist spawner declares its contract
/// with this key; the restore selects its adoption rule from the
/// declaration, never from which descriptors happen to be open in
/// the child — ec40a88e's occupancy probe read the pin transport's
/// staging leftovers as deliveries and rotated every carrier by one
/// (the #2521 regression of the #2333 restore).
pub const FD_DELIVERY_AT_STAMPED_KEY: &str = "__RUBASH_FD_AT_STAMPED";

/// rubash#3300: transport keys for the per-spawn fd/pipe provenance
/// proof (DESIGN.md in ~/workspace/fix-3300). Every fork-shaped
/// respawn mints a fresh anonymous pipe holding a fresh 16-byte nonce
/// (32 hex chars) and hands the child the read end at a spawner-chosen
/// number >= 100 plus these two keys. The keys are per-spawn proof,
/// not fork-context state: they are NEVER added to
/// FORK_TRANSPORT_KEYS or rubash_spawn_inherited_state, never
/// forwarded to grandchildren (a grandchild's proof is minted fresh
/// by its own spawner), and never surface as shell variables — they
/// are consumed at entry with the other transport keys below.
pub const RESPAWN_PROOF_FD_KEY: &str = "__RUBASH_RESPAWN_PROOF_FD";
pub const RESPAWN_PROOF_KEY: &str = "__RUBASH_RESPAWN_PROOF";

/// rubash#3300: the respawn proof verdict, computed exactly once per
/// process. The helper is called from both entry paths — main.rs's
/// async-child entry (before any Executor exists) and
/// `Executor::new_inner` — and the second call must not re-read or
/// re-close the fd: the pipe is drained on first validation, so a
/// second validation would see EOF and report a false negative. The
/// verdict is a property of this process's birth, not of each
/// Executor, so one process-global cache is the correct shape.
#[cfg(unix)]
static RESPAWN_PROOF_VALIDATED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// rubash#3300: read the two proof keys from the process env,
/// validate the pipe, close it on success, remove the keys from the
/// constructing session's view (they are transport keys, consumed at
/// entry, never to surface as shell variables or ride the session view
/// into children — every executor's construction strips them again
/// below, since rubash#4205 leaves the process block itself untouched),
/// and cache the verdict. Returns false on every failure shape,
/// including absent keys — a child spawned without proof simply takes
/// the old two arms of `respawn_provenance_validated`.
#[cfg(unix)]
pub(super) fn respawn_proof_validated() -> bool {
    *RESPAWN_PROOF_VALIDATED.get_or_init(|| {
        let fd = std::env::var(RESPAWN_PROOF_FD_KEY)
            .ok()
            .and_then(|v| v.parse::<std::os::unix::io::RawFd>().ok());
        let nonce = std::env::var(RESPAWN_PROOF_KEY).ok();
        // Remove the keys either way: even a failed proof leaves
        // nothing behind for a grandchild to inherit or a variable
        // table to import.
        remove_session_env(RESPAWN_PROOF_FD_KEY);
        remove_session_env(RESPAWN_PROOF_KEY);
        let Some(fd) = fd else {
            return false;
        };
        let Some(nonce) = nonce else {
            return false;
        };
        if fd < 0 || !validate_respawn_proof_fd(fd, &nonce) {
            // Failed validation leaves the fd open as an ordinary
            // inherited fd (the #1557 rule: an unclaimed fd is
            // adopted, never closed).
            return false;
        }
        // Success owns the fd: close it so the proof cannot be
        // re-read, replayed, or inherited by a grandchild.
        unsafe {
            libc::close(fd);
        }
        true
    })
}

#[cfg(not(unix))]
pub(super) fn respawn_proof_validated() -> bool {
    false
}

/// rubash#3300: validate the proof pipe named by `fd` against the
/// 16-byte `nonce` (32 hex chars). Every step must hold:
/// fstat says FIFO (not a file, socket, or tty a hostile parent
/// pre-planted); O_NONBLOCK first, so a hostile fd can never hang
/// entry; exactly 16 bytes read and equal to the nonce; the next read
/// must be EOF — the spawner closed the write end before spawn, so
/// EOF is what distinguishes this pipe (write end already gone) from
/// any pipe a hostile parent still holds open. Returns false on every
/// failure shape; never closes `fd` (the caller owns that decision).
#[cfg(unix)]
// clippy::useless_conversion: the widenings are load-bearing on
// bionic/darwin where the raw types are narrower than u32.
#[allow(clippy::useless_conversion)]
fn validate_respawn_proof_fd(fd: std::os::unix::io::RawFd, nonce_hex: &str) -> bool {
    let Some(want) = crate::fd::respawn_proof_nonce_bytes(nonce_hex) else {
        return false;
    };
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut st) } != 0 {
        return false;
    }
    if (u32::from(st.st_mode) & u32::from(libc::S_IFMT)) != u32::from(libc::S_IFIFO) {
        return false;
    }
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return false;
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return false;
    }
    let mut buf = [0u8; 16];
    let mut got = 0;
    while got < 16 {
        let n = unsafe { libc::read(fd, buf[got..].as_mut_ptr() as *mut libc::c_void, 16 - got) };
        if n == 0 {
            return false; // EOF before 16 bytes: not our pipe.
        }
        if n < 0 {
            let e = std::io::Error::last_os_error().raw_os_error();
            if e == Some(libc::EINTR) {
                continue;
            }
            // EAGAIN: no data yet — the write end is still open (or
            // the pipe is empty), so this is not a mint-closed proof.
            return false;
        }
        got += n as usize;
    }
    if buf != want {
        return false;
    }
    // Second read must be EOF: the spawner closed the write end
    // before spawn. Extra data, or EAGAIN (write end still open),
    // both fail.
    let mut extra = [0u8; 1];
    let n = unsafe { libc::read(fd, extra.as_mut_ptr() as *mut libc::c_void, 1) };
    n == 0
}

/// The parent process id of this process, where the platform exposes it
/// cheaply. Windows enumerates a Toolhelp snapshot, so callers invoke
/// this only when a provenance claim is actually present.
pub(crate) fn parent_process_id() -> Option<u32> {
    #[cfg(unix)]
    {
        // SAFETY: getppid has no failure mode; it returns 1 (or the
        // subreaper) for an orphaned process.
        let pid = unsafe { libc::getppid() };
        if pid > 0 {
            return Some(pid as u32);
        }
        None
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        };
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return None;
        }
        let own = std::process::id();
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..unsafe { std::mem::zeroed() }
        };
        let mut result = None;
        unsafe {
            if Process32FirstW(snapshot, &mut entry) != 0 {
                loop {
                    if entry.th32ProcessID == own {
                        result = Some(entry.th32ParentProcessID);
                        break;
                    }
                    if Process32NextW(snapshot, &mut entry) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snapshot);
        }
        result
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

/// The value a fork-shaped spawn site stamps under
/// [`RESPAWN_SPAWNER_PID_KEY`]: the spawner's own pid, plus — on Linux —
/// its kernel start time (`/proc/self/stat` field 22, clock ticks since
/// boot) so a validated child can tell the spawner apart from an
/// unrelated process that later reused the pid.
pub(crate) fn spawner_stamp_value() -> String {
    #[cfg(target_os = "linux")]
    {
        if let Some((_, Some(start), _)) = linux_proc_stat(std::process::id()) {
            return format!("{}:{start}", std::process::id());
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(info) = macos_proc_bsdinfo(std::process::id()) {
            return format!("{}:{}", std::process::id(), macos_start_us(&info));
        }
    }
    std::process::id().to_string()
}

/// Parse a spawner stamp into (pid, optional kernel start time).
pub(super) fn parse_spawner_stamp(value: &str) -> Option<(u32, Option<u64>)> {
    match value.split_once(':') {
        Some((pid, start)) => Some((pid.parse().ok()?, start.parse().ok())),
        None => Some((value.parse().ok()?, None)),
    }
}

#[cfg(target_os = "macos")]
fn macos_start_us(info: &libc::proc_bsdinfo) -> u64 {
    info.pbi_start_tvsec
        .saturating_mul(1_000_000)
        .saturating_add(info.pbi_start_tvusec)
}

#[cfg(target_os = "macos")]
fn macos_proc_bsdinfo(pid: u32) -> Option<libc::proc_bsdinfo> {
    let Ok(pid) = libc::c_int::try_from(pid) else {
        return None;
    };
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let rc = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    if rc == size {
        Some(info)
    } else {
        None
    }
}

/// Linux `/proc/<pid>/stat`: the process state letter, kernel start
/// time, and virtual memory size. The comm in parentheses may contain
/// spaces or parentheses, so fields are counted from the LAST ')':
/// state is the first field after it, starttime the 20th (stat field
/// 22 overall), vsize the 21st (field 23).
#[cfg(target_os = "linux")]
fn linux_proc_stat(pid: u32) -> Option<(char, Option<u64>, Option<u64>)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, rest) = stat.rsplit_once(')')?;
    let mut fields = rest.split_whitespace();
    let state = fields.next()?.chars().next()?;
    let start = fields.nth(18).and_then(|token| token.parse::<u64>().ok());
    let vsize = fields.next().and_then(|token| token.parse::<u64>().ok());
    Some((state, start, vsize))
}

/// Whether the stamped spawner is GONE — the orphan clause of
/// [`respawn_provenance_validated`]. A zombie does not count as alive:
/// an exited-but-unreaped spawner answers `kill(pid, 0)` and
/// `OpenProcess` exactly like a live one, but it will never run again.
/// Neither does an unrelated process that REUSED the dead spawner's
/// pid: where the stamp carries the spawner's kernel start time, a
/// live process whose start time differs is a reuser, not the spawner
/// (pid reuse inside the orphan window is routine under parallel test
/// load, and mistaking the reuser for a live spawner would strand a
/// genuine orphan's provenance).
fn stamped_spawner_gone(pid: u32, stamp_start: Option<u64>) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        match linux_proc_stat(pid) {
            None => true,
            Some((state, start, vsize)) => {
                // Z/X: zombie or dead. vsize 0: the process has already
                // released its address space in do_exit but its state
                // letter has not flipped to Z yet — the window in which
                // a just-orphaned child (already reparented to init,
                // which happens before the Z flip becomes visible) sees
                // its spawner as still "running". No live user process
                // has a zero address space, so this cannot misfire.
                matches!(state, 'Z' | 'X')
                    || vsize == Some(0)
                    || matches!((stamp_start, start), (Some(want), Some(got)) if want != got)
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        // rubash#4252: a pipe-capturing parent (`Command::output()` /
        // `wait_with_output()`) drains stdout/stderr pipes to EOF
        // BEFORE calling `waitpid(spawner)`, so an exited spawner whose
        // detached `>(...)` child still holds the pipe open sits as an
        // unreaped zombie while the child starts. `kill(pid, 0)` returns
        // 0 for a zombie, rejecting the child's provenance and skipping
        // respawn cleanup. Query `proc_bsdinfo` directly so `SZOMB` (or
        // a reused pid's mismatched start time) counts as gone, matching
        // `linux_proc_stat`'s `'Z'`/`'X'` check above.
        match macos_proc_bsdinfo(pid) {
            Some(info) => {
                let got_start = macos_start_us(&info);
                return info.pbi_status == libc::SZOMB
                    || matches!(stamp_start, Some(want) if got_start != want);
            }
            None => {
                let err = std::io::Error::last_os_error().raw_os_error();
                if err == Some(libc::ESRCH) {
                    return true;
                }
                if err == Some(libc::EPERM) {
                    return false;
                }
            }
        }
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if rc == 0 {
            return false;
        }
        return std::io::Error::last_os_error().raw_os_error() != Some(libc::EPERM);
    }
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
    {
        let _ = stamp_start;
        // SAFETY: signal 0 performs the existence/permission check
        // without delivering anything. (A zombie still answers here, so
        // on these platforms the orphan clause only fires once the
        // spawner has also been reaped.)
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if rc == 0 {
            return false;
        }
        return std::io::Error::last_os_error().raw_os_error() != Some(libc::EPERM);
    }
    #[cfg(windows)]
    {
        let _ = stamp_start;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return true;
        }
        let mut exit_code = 0u32;
        // STILL_ACTIVE: the spawner has not exited yet.
        let live = unsafe { GetExitCodeProcess(handle, &mut exit_code) } != 0 && exit_code == 259;
        unsafe { CloseHandle(handle) };
        !live
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = stamp_start;
        false
    }
}

/// Decide whether a respawn provenance claim is established by this
/// process's actual parentage (rubash#2136). The claim keys and their
/// transported state ride the environment, which any parent can write,
/// so the strings alone prove nothing; the spawner stamp must agree
/// with a fact only the real spawner and the kernel share:
///
/// * the stamp names our live parent (`getppid()`), or
/// * we were orphaned to the namespace init (ppid 1) and the stamped
///   spawner is gone — the async child whose shell exited while it
///   started, or
/// * (rubash#3300) we were orphaned to a live unrelated parent — a
///   subreaper that adopted us after our spawner died — and we hold a
///   valid per-spawn fd/pipe proof (`proof_valid`): the pipe is
///   unforgeable evidence that the stamped spawner really spawned us,
///   which no ppid value can supply after reparenting. The proof arm
///   still requires the stamped spawner to be gone, so a live
///   unrelated parent with a planted claim and no proof fails every
///   arm, exactly as before.
///
/// A parent that deliberately stamps its own pid is in the same trust
/// class GNU extends to BASH_ENV/SHELLOPTS: it already controls the
/// child's whole environment and command line.
pub(crate) fn respawn_provenance_validated(
    claim_present: bool,
    spawner_stamp: Option<(u32, Option<u64>)>,
    proof_valid: bool,
) -> bool {
    if !claim_present {
        return false;
    }
    let Some((stamp_pid, stamp_start)) = spawner_stamp else {
        return false;
    };
    match parent_process_id() {
        Some(ppid) if ppid == stamp_pid => true,
        Some(1) => stamped_spawner_gone(stamp_pid, stamp_start),
        // rubash#3300: orphaned to a live unrelated parent (a
        // subreaper, not init). The ppid cannot testify here, so the
        // per-spawn fd/pipe proof carries the verdict — but only
        // together with the stamped spawner being gone. Never relax
        // this arm to any ppid: that would reopen the #2136 stranger
        // hole the first two arms closed.
        _ => proof_valid && stamped_spawner_gone(stamp_pid, stamp_start),
    }
}

/// [`respawn_provenance_validated`] against the live process
/// environment — the form main.rs needs before `Executor::new` imports
/// it (the async-child entry face, rubash#2134).
pub fn respawn_provenance_validated_from_process_env() -> bool {
    let claim = std::env::var_os("__RUBASH_SHELL_PID").is_some()
        || std::env::var("__RUBASH_COPROC_CHILD").as_deref() == Ok("1");
    let stamp = std::env::var(RESPAWN_SPAWNER_PID_KEY)
        .ok()
        .and_then(|value| parse_spawner_stamp(&value));
    // rubash#3300: the proof verdict comes from the OnceLock helper —
    // exactly once per process, even though this form and new_inner
    // below both ask for it.
    respawn_provenance_validated(claim, stamp, respawn_proof_validated())
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod init_zombie_provenance_tests {
    use super::*;

    #[test]
    fn stamped_spawner_gone_treats_unreaped_zombie_as_gone() {
        let mut child = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg("exit 0")
            .spawn()
            .expect("spawn exiting child");
        let pid = child.id();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !stamped_spawner_gone(pid, None) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let gone_while_unreaped = stamped_spawner_gone(pid, None);
        let _ = child.wait();
        assert!(
            gone_while_unreaped,
            "unreaped zombie spawner must count as gone"
        );
    }
}
