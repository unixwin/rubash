use super::*;
use crate::shell::VariableStore;

fn shell_pwd_display(path: &str) -> String {
    // rubash#537: unconditional POSIX persona. The startup PWD (and the
    // self-injected TMPDIR default below) previously kept the native
    // `D:/…` spelling whenever a host exported WINUXSH_SHELL_PATH_STYLE —
    // which niu/winuxsh do for their whole lifetime — so every flagship
    // session ran with a drive-form $PWD and nvm.sh's nvm_find_up
    // death-looped on it (GNU bash on MSYS never reports `D:/…`).
    shell_pwd_display_impl(path)
}

#[cfg(windows)]
fn shell_pwd_display_impl(path: &str) -> String {
    let bytes = path.as_bytes();
    if bytes.len() >= 3 && bytes[1] == b':' && bytes[2] == b'/' {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        return format!("/{drive}/{}", &path[3..]);
    }
    path.to_string()
}

#[cfg(not(windows))]
fn shell_pwd_display_impl(path: &str) -> String {
    path.to_string()
}

/// rubash#3268 (e): the strerror text of a failed birth getcwd, for
/// the shell-init line — GNU prints strerror(errno) verbatim
/// (builtins/common.c:611-614 get_working_directory).
#[cfg(unix)]
fn getcwd_strerror(error: &std::io::Error) -> String {
    match error.raw_os_error() {
        Some(code) => {
            // SAFETY: strerror returns a static string (or NULL for
            // an unknown code); it is only read, never freed.
            let text = unsafe { libc::strerror(code) };
            if text.is_null() {
                error.to_string()
            } else {
                unsafe { std::ffi::CStr::from_ptr(text) }
                    .to_string_lossy()
                    .into_owned()
            }
        }
        None => error.to_string(),
    }
}

#[cfg(not(unix))]
fn getcwd_strerror(error: &std::io::Error) -> String {
    error.to_string()
}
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
fn respawn_proof_validated() -> bool {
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
fn respawn_proof_validated() -> bool {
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

/// Device+inode identity of a live descriptor, for distinguishing
/// internal standard-stream transport duplicates from independent user
/// descriptors. GNU's forked subshell copies the parent's descriptor
/// table as-is (`execute_cmd.c:1576 execute_in_subshell`); it never
/// mints extra aliases of stdin/stdout/stderr. The spawned-child
/// plumbing around rubash's exec-emulated fork sometimes does, so an
/// unstamped alias at respawn birth is transport residue rather than a
/// user redirection.
#[cfg(unix)]
fn fd_device_inode(fd: u32) -> Option<(u64, u64)> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd as std::os::unix::io::RawFd, &mut st) } != 0 {
        return None;
    }
    Some((st.st_dev as u64, st.st_ino as u64))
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
        return None;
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
        return result;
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
fn parse_spawner_stamp(value: &str) -> Option<(u32, Option<u64>)> {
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
        return !live;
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

impl Executor {
    pub fn new() -> Self {
        Self::new_inner(false)
    }

    /// startup21: the process's outermost executor, dropped immediately
    /// before process exit (main.rs run_main). Identical to
    /// [`Executor::new`] except the process-env snapshot is not built:
    /// its only reader is the Drop-time environment restore, which the
    /// process-exit executor skips (nothing can observe a dying process's
    /// environment), so the extra full-map clone per spawn was pure cost.
    pub fn new_process_exit() -> Self {
        Self::new_inner(true)
    }

    fn new_inner(process_exit: bool) -> Self {
        // rubash#4331: drop the inherit flag on the process's own std
        // handles before anything in this constructor (or later) can
        // spawn a child that would receive stray copies of them.
        crate::fd::disable_std_handle_inheritance();
        let saved_thread_locale = crate::locale::snapshot_synced_thread_locale();
        // rubash#1557: snapshot the process-inherited descriptor set
        // (fd >= 3) before anything in this constructor can open or
        // close a descriptor of our own (the signal-mailbox thread, env
        // import, ...). Registration happens at the end of construction,
        // after the __RUBASH_FD_* respawn restore, and re-validates each
        // descriptor live — a transient fd captured here but closed by
        // then is skipped. GNU has no such snapshot because it has no
        // table: redir.c checks the kernel per redirect (redir.c:1160).
        let inherited_fds_snapshot = crate::fd::inherited_open_fds();
        // rubash#4205: this lineage's session environment — its view of
        // the process block it is born into, over which every former
        // process-env mirror write now lands (see session_env). Pushed
        // for the rest of construction so the init-time transport strips
        // below are recorded as this lineage's own removals. No birth
        // snapshot and no process lock: no runtime path writes the
        // process environment any more, so it cannot tear under us, and
        // Drop has nothing to restore.
        let session_env: SessionEnv =
            std::rc::Rc::new(std::cell::RefCell::new(SessionEnvOverlay::over_process()));
        let _session_env_guard = push_session_env(&session_env);
        // VarTable::from_values also imports any __RUBASH_*_VARS attribute
        // lists a parent rubash left in the environment — the structured
        // form of the cross-process attribute transport.
        // rubash#2884: the imported values are entry-encoded at this
        // funnel (env_helpers::entry_encode_imported_env) — GNU
        // variables.c:368 stores environ verbatim, but this engine's
        // stored spelling is a transport domain and environment import
        // was the one entry that skipped the encoding every other
        // value channel applies. The session view keeps the raw values.
        // rubash#3049: the respawn provenance must be decided on the RAW
        // environment, before VarTable::from_values imports any
        // `__RUBASH_*_VARS` attribute strings — and every other member
        // of the fork/respawn transport family
        // (compound_exec::fork_respawn_transport_key). Those keys are
        // the respawn protocol's state channel: legitimate only in an
        // env a rubash spawner deliberately minted for a `rubash -c`
        // fork child. Anywhere else they are foreign pollution — GNU's
        // exec boundary hands a fresh shell exactly the export
        // environment (variables.c maybe_make_export_env /
        // make_env_array_from_var_list), so attribute lists, spawn
        // stamps and serialized table state must be inert: stripped
        // from the import below AND removed from the session view so
        // they cannot ride the compose_child_environment projection into
        // this process's own children either. Without this, a
        // respawned process's transport residue crossed the exec
        // boundary into bats-exec-test and VarTable::from_values
        // applied the parent's readonly/array marks to a fresh shell —
        // BATS_TEST_TAGS was born `declare -ar` and its registration
        // assignment (`BATS_TEST_TAGS=("${tags[@]+${tags[@]}}")`,
        // bats-core test_functions.bash) failed "readonly variable",
        // deadlocking bats-core test #71.
        let mut raw_env: HashMap<String, String> =
            crate::executor::env_helpers::process_env_pairs()
                .into_iter()
                .collect();
        let coproc_child_claimed =
            raw_env.get("__RUBASH_COPROC_CHILD").map(String::as_str) == Some("1");
        let provenance_claim = coproc_child_claimed || raw_env.contains_key("__RUBASH_SHELL_PID");
        let spawner_stamp = raw_env
            .get(RESPAWN_SPAWNER_PID_KEY)
            .and_then(|value| parse_spawner_stamp(value));
        let internal_respawn = respawn_provenance_validated(
            provenance_claim,
            spawner_stamp,
            respawn_proof_validated(),
        );
        // rubash#3932: the respawn payload face — the -c body's GNU
        // nofork face (simple async / subshell body / process-substitution
        // body) the spawn site transported. Consumed only by a validated
        // internal respawn; stripped unconditionally so a forged ambient
        // key arms nothing and never surfaces as a variable or export.
        let respawn_payload_face = if internal_respawn {
            match raw_env
                .get(crate::signals::BACKGROUND_WRAPPER_PAYLOAD_FACE_KEY)
                .map(String::as_str)
            {
                Some("simple") => 1u8,
                Some("subshell") => 2u8,
                Some("procsub") => 3u8,
                // rubash#4046: the async compound root whose own
                // redirect list replays in the child — RX_ACTIVE like
                // GNU's execute_in_subshell pass (execute_cmd.c:1761),
                // consumed before the root's body executes.
                Some("compound") => 4u8,
                _ => 0,
            }
        } else {
            0
        };
        raw_env.remove(crate::signals::BACKGROUND_WRAPPER_PAYLOAD_FACE_KEY);
        remove_session_env(crate::signals::BACKGROUND_WRAPPER_PAYLOAD_FACE_KEY);
        if !internal_respawn {
            let foreign: Vec<String> = raw_env
                .keys()
                .filter(|key| super::compound_exec::fork_respawn_transport_key(key))
                .cloned()
                .collect();
            for key in foreign {
                raw_env.remove(&key);
                remove_session_env(&key);
            }
        }
        // rubash#3965 (captain graft of #4010): a validated respawn's
        // environ is the parent's minted state transport, its user
        // values already in stored spelling — import those verbatim
        // (entry_encode_imported_env_respawn) so raw-byte marker pairs
        // survive the fork this respawn emulates. Every other birth
        // keeps the rubash#2884 entry-encoding of foreign environ data.
        let mut env_vars = crate::shell::var_table::VarTable::from_values(if internal_respawn {
            crate::executor::env_helpers::entry_encode_imported_env_respawn(raw_env)
        } else {
            crate::executor::env_helpers::entry_encode_imported_env(raw_env)
        });
        // rubash#2356: out-of-band respawn state transport — the
        // spawn side moved every oversized environment entry into a
        // temp file and left only its path under
        // RESPAWN_STATE_FILE_ENV_KEY (see
        // Executor::spill_respawn_env_entries), because execve caps
        // each single env string (MAX_ARG_STRLEN) and a state payload
        // that scales with the parent's function table crossed it.
        // Splice the entries back into the table HERE, at import,
        // before the PATH normalization, trap seeding, provenance
        // validation and every transport consumer below, so a spliced
        // entry is indistinguishable from one that rode the process
        // environment directly. The key is consumed unconditionally
        // (and the file removed after a successful read) so neither
        // can leak into a grandchild or surface as a shell variable,
        // exactly the __RUBASH_CMD_FILE contract; a malformed file
        // applies nothing (decode is all-or-nothing).
        // rubash#3049: only a validated respawn may splice — for every
        // other birth the key was already stripped from raw_env above
        // (a planted pointer must not make this shell read and delete
        // a file it was never spawned through).
        if internal_respawn {
            if let Some(state_path) = env_vars
                .get(crate::invocation::RESPAWN_STATE_FILE_ENV_KEY)
                .cloned()
            {
                env_vars.remove(crate::invocation::RESPAWN_STATE_FILE_ENV_KEY);
                remove_session_env(crate::invocation::RESPAWN_STATE_FILE_ENV_KEY);
                if let Ok(bytes) = std::fs::read(&state_path) {
                    let _ = std::fs::remove_file(&state_path);
                    if let Some(entries) = crate::invocation::decode_respawn_state_entries(&bytes) {
                        for (key, value) in entries {
                            env_vars.insert(key.clone(), value.clone());
                            // rubash#3049: restore the execve-shape block
                            // as INHERITED, not as a session write — these
                            // entries are transport residue of this
                            // process's own birth, and a write would let
                            // compose_child_environment's session-write
                            // gate re-project them into this process's
                            // real children. rubash#4205: grafted into
                            // the session view, never set_var'd into the
                            // process block.
                            session_env.borrow_mut().graft_inherited(&key, &value);
                        }
                    }
                }
            }
        }
        // On Windows, std::env::vars() returns PATH as "Path" (capital P).
        // Every rubash command-lookup site reads env_vars.get("PATH") (all caps),
        // which is a case-sensitive HashMap lookup — it misses on Windows.
        // Mirror the value into the all-caps key so external command lookup works.
        #[cfg(windows)]
        if let Some(path_val) = env_vars.remove("Path") {
            env_vars.entry("PATH".to_string()).or_insert(path_val);
        }
        // rubash#175: a script's $PATH must be the `:`-separated shell
        // semantic form (drive entries as /c/...), the way GNU shell.c
        // imports environ verbatim into a POSIX variable space. The Windows
        // process PATH is `;`-separated drive-letter text; importing it
        // verbatim leaves `${PATH%%:*}` sliced at the `C:` colon and
        // `PATH=/usr/bin:$PATH` glued to a `;`-list (ltmain func_path_progs,
        // rbenv-commands). Normalize once at this import boundary; native
        // children get the reverse conversion at materialization
        // (child_env_value -> shell_path_to_process). The process
        // environment itself keeps its Windows spelling for OS spawns that
        // inherit it unchanged.
        #[cfg(windows)]
        if let Some(path_val) = env_vars.remove("PATH") {
            env_vars.insert(
                "PATH".to_string(),
                crate::executor::path::process_path_to_shell(&path_val),
            );
        }

        // rubash#2078: name this executor's command-lookup cache slice. The
        // process-global cache in executor::path is a map keyed on this
        // token instead of a single fingerprint slot, so two Sessions in one
        // process (the embed API's supported shape, contract Q5) with
        // different PATH or hash states stop serving each other's parse
        // results. Fresh stamp per constructor entry; an env that already
        // carries the token keeps it — a lineage re-entering this
        // constructor on a cloned env (the fork-copy shape
        // command_substitution_executor uses) stays on the parent's slice,
        // which is exactly the sharing the hashed_cache_fork_guard brackets
        // assume. In-memory only: `__RUBASH_*` names are excluded from the
        // initial export set (env_helpers is_initial_export_candidate) and
        // from the spawn env (the rubash_spawn_inherited_state filter), so
        // the token never crosses a process boundary and each process
        // slices its own static map.
        if !env_vars.contains_key(crate::executor::path::SESSION_SCOPE_KEY) {
            static NEXT_SESSION_SCOPE: std::sync::atomic::AtomicU64 =
                std::sync::atomic::AtomicU64::new(0);
            let scope = NEXT_SESSION_SCOPE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            env_vars.insert(
                crate::executor::path::SESSION_SCOPE_KEY.to_string(),
                format!("s{scope}"),
            );
        }

        // rubash#588: record the imported (normalized) PATH once at the
        // startup boundary. GNU command search walks the PATH variable
        // verbatim — search_for_command feeds value_cell(path) straight to
        // find_user_command_in_path (findcmd.c:383-386), and that walk
        // (findcmd.c:623-697 find_user_command_in_path) consults NOTHING
        // beyond the variable's elements; the only default a PATH-less
        // shell ever gets is a real startup assignment
        // (variables.c:550 set_if_not("PATH", DEFAULT_PATH_VALUE)). Rubash's
        // Windows fixture adds out-of-band namespaces (the winuxcmd
        // dispatcher, the /bin display paths) that stand in for that
        // default — legitimate only while PATH still holds its startup
        // value. path::path_is_user_owned compares the live PATH against
        // this snapshot: an explicit assignment — including a starving one
        // like `PATH=/nonexistent; hash -r; ls`, which GNU 5.3.0 answers
        // with 127 and `command -v ls` with rc 1 (WSL probe 2026-10-13) —
        // owns resolution from then on and the fixture stands down
        // (findcmd.c:623-697: a PATH element that resolves nothing yields
        // no command). The contains_key guard keeps subshell and
        // command-substitution executors, which re-enter this constructor
        // on an inherited env_vars map, on the process's original snapshot.
        if !env_vars.contains_key(crate::executor::path::INITIAL_PATH_KEY) {
            let startup_path = env_vars.get("PATH").cloned().unwrap_or_default();
            env_vars.insert(
                crate::executor::path::INITIAL_PATH_KEY.to_string(),
                startup_path,
            );
        }

        // Pin the host's POSIX toolset directory before scripts can
        // overwrite PATH: `PATH=/bin:/usr/bin` (invocation.tests) and
        // `command -p` (command.def _CS_PATH) both need the logical bin
        // namespace to keep resolving. env_var writes sync into the process
        // environment, so a runtime probe of std::env PATH is polluted.
        // startup21: the filesystem probe (3 is_file stats per PATH entry,
        // ~0.28ms per spawn) is deferred — record the startup PATH as the
        // probe source and pin it into __RUBASH_POSIX_TOOLS_DIR; the first
        // consumer (path.rs windows_posix_tools_dir) resolves it lazily,
        // memoized per PATH string, to the same directory the eager probe
        // found.
        #[cfg(windows)]
        if !env_vars.contains_key("__RUBASH_POSIX_TOOLS_DIR") {
            if let Some(startup_path) = env_vars.get("PATH").cloned() {
                crate::executor::path::pin_startup_tools_dir_source(startup_path.clone());
                env_vars.insert("__RUBASH_POSIX_TOOLS_DIR".to_string(), startup_path);
            }
        }

        // Seed the trap table a shell inherits from its environment: traps
        // ignored at startup become hard-ignores (trap.c), and WSL's init
        // leaves SIGRTMIN ignored for every child, which the GNU 5.3.0
        // baseline lists as "trap -- '' SIGRTMIN" in fresh shells.
        crate::builtins::trap::seed_startup_traps(&mut env_vars);

        // MSYS Bash exposes HOME even when the native Windows environment
        // only provides USERPROFILE.  Keep `$HOME` usable for scripts that
        // pass it to cd and other builtins, while preserving an explicitly
        // supplied (including empty) HOME value.
        #[cfg(windows)]
        if !env_vars.contains_key("HOME") {
            let fallback_home = env_vars.get("USERPROFILE").cloned().or_else(|| {
                env_vars
                    .get("HOMEDRIVE")
                    .zip(env_vars.get("HOMEPATH"))
                    .map(|(drive, path)| format!("{drive}{path}"))
            });
            if let Some(home) = fallback_home {
                env_vars.insert("HOME".to_string(), home);
            }
        }

        // niubash#1183: a validated internal respawn is a fork
        // emulation — GNU's fork inherits the parent's parser state
        // wholesale and never re-parses a definition, so the import
        // below must see the parent's parse-time extglob gate, which
        // the transport carries as the serialized shopt state. Seed
        // the gate from it before the import parses the transported
        // definitions: since rubash#3250 the parser judges extglob
        // legality at read time against the live gate, and a fresh
        // process starts with the gate off, so definitions the parent
        // parsed legally with extglob on (the bash-completion
        // `_comp_*` family is the field case) were rejected here and
        // the functions silently vanished from every respawned child.
        // A foreign birth keeps the default gate: GNU parses the
        // FUNCTION_IMPORT values before initialize_bashopts applies
        // BASHOPTS, and rejects extglob bodies there even when the
        // environment carries BASHOPTS=extglob (verified against the
        // GNU bash 5.3.20 oracle) — that rejection is parity, not a
        // bug, and stays.
        if internal_respawn
            && env_vars.get("__RUBASH_SHOPT_STATE").is_some_and(|state| {
                state
                    .split(crate::executor::markers::DATA_DOLLAR)
                    .any(|entry| entry == "extglob")
            })
        {
            crate::lexer::set_parse_extended_glob(true);
        }

        let (mut imported_functions, imported_function_def_infos, failed_function_imports) =
            import_exported_functions_from_env(&env_vars);
        // GNU variables.c: an imported function keeps att_exported — it
        // shows as `declare -fx` and re-exports to grandchildren
        // (rubash#1275). The import stripped the BASH_FUNC_* env entry
        // but never recorded the attribute.
        for name in imported_functions.keys() {
            mark_env_name(&mut env_vars, EXPORTED_FUNCTIONS, name);
        }
        // GNU variables.c import refusals report under the shell's
        // invocation name, split by failure class (rubash#2728): a
        // parse failure prints the parser's own diagnostics first
        // (evalstring.c parse_command failure arm), a parsed-but-not-
        // a-definition attempt prints only the warning
        // (evalstring.c:478); both end with variables.c:441's single
        // error line and leave last_command_exit_value at
        // EXECUTION_FAILURE (variables.c:440), seeded below.
        let function_import_failed = !failed_function_imports.is_empty();
        if function_import_failed {
            let shell_name = std::env::args()
                .next()
                .unwrap_or_else(|| "rubash".to_string());
            for failure in &failed_function_imports {
                match failure {
                    ImportedFunctionFailure::Parse { name, diagnostics } => {
                        for (line, message) in diagnostics {
                            eprintln!("{shell_name}: {name}: line {line}: {message}");
                        }
                        eprintln!("{shell_name}: error importing function definition for `{name}'");
                    }
                    ImportedFunctionFailure::IgnoredAttempt { name } => {
                        eprintln!(
                            "{shell_name}: warning: {name}: ignoring function definition attempt"
                        );
                        eprintln!("{shell_name}: error importing function definition for `{name}'");
                    }
                }
            }
        }
        // GNU variables.c:397-446 (initialize_shell_variables,
        // FUNCTION_IMPORT): a successfully imported exported function
        // becomes a shell function, NOT a variable — the BASH_FUNC_name%%
        // entry vanishes from the variable table and is re-exported to
        // children through the function export path
        // (make_func_export_array, variables.c:5124). Leaving it in
        // env_vars made `export -p` print `declare -x BASH_FUNC_x%%=() ...`
        // lines whose source is a syntax error (niubash issue #102).
        // A FAILED import keeps the raw entry: its name still fails the
        // valid-identifier filters, so listings stay clean while children
        // still receive the original value (GNU bind_invalid_envvar,
        // variables.c:3307).
        let imported_fn_env_names: Vec<String> = env_vars
            .keys()
            .filter(|env_name| {
                imported_function_name(env_name)
                    .is_some_and(|name| imported_functions.contains_key(name))
            })
            .cloned()
            .collect();
        for env_name in imported_fn_env_names {
            env_vars.remove(&env_name);
        }
        env_vars.remove("__RUBASH_CURRENT_FUNCTION");
        env_vars.remove("__RUBASH_IN_SOURCE");
        // rubash#2135: the function-stdin staging pair is execution
        // state, not import state. Every legitimate write happens
        // in-process long after import (the function-call stdin scope
        // in command_input_scope.rs / ast_exec.rs, the source builtin's
        // explicit-path staging) and every read consults this live
        // table, so an ambient copy can only be a plant: pre-fix, a
        // parent exporting __RUBASH_FUNCTION_STDIN=<file> made the
        // child's first function-call `read` — and external commands in
        // the staged scope — consume the named file instead of the
        // process's real stdin. Strip both keys (and their process-env
        // mirrors, so respawn builders seeded from the process env
        // cannot re-import them downstream).
        env_vars.remove(super::types::FUNCTION_STDIN);
        env_vars.remove(super::types::FUNCTION_STDIN_OFFSET);
        // rubash#2137 (F8): the command-substitution body marker is
        // bracketed execution state — set inside this process around an
        // embedded comsub run (command_substitution.rs) and around the
        // mutation fold (embedded_mutations.rs), then restored. An
        // ambient copy at import rewrote the fatal-expansion exit
        // status of a top-level shell (127 -> 1,
        // parameter_errors.rs expansion_fatal_status). Strip it; the
        // in-process writers re-establish it per run.
        env_vars.remove("__RUBASH_COMSUB_BODY");
        // rubash#2137 (F7): debugger mode is invocation state. Its only
        // legitimate writers are this process's own argv handling
        // (invocation.rs --debugger, main.rs option arms), which run
        // after import and write the live table; an ambient copy made
        // every -c child attempt a debugger startup (including the
        // ATTEMPTED latch, which then suppressed the real thing). Strip
        // both keys; own-argv handling re-establishes them.
        env_vars.remove("__RUBASH_DEBUGGER_MODE");
        env_vars.remove("__RUBASH_DEBUGGER_ATTEMPTED");
        // rubash#2259: the rest of the invocation-classification family
        // (local_helpers::INVOCATION_STATE_ENV_KEYS) gets the F7
        // adjudication above. Interactivity, login shape and the `-c`
        // shape are derived by THIS process's own argv/tty handling
        // after import (main.rs / invocation.rs — GNU shell.c:540-549
        // derives interactive_shell from the process's own shape,
        // never from the environment); an ambient copy is a parent's
        // classification leaking into this process, and pre-fix a
        // nested shell classified itself by it (the discard
        // classification rubash#2236 observed). Strip the whole family
        // (and its process-env mirrors below, so respawn builders
        // seeded from the process env cannot re-import it either);
        // own-argv handling re-establishes whatever applies.
        env_vars.remove("__RUBASH_INTERACTIVE");
        env_vars.remove("__RUBASH_INTERACTIVE_FLAG_OFF");
        env_vars.remove("__RUBASH_IS_C");
        env_vars.remove("__RUBASH_LOGIN_SHELL");
        // rubash#2537: the read-from-stdin marker joins the family
        // above (it is in INVOCATION_STATE_ENV_KEYS): GNU's
        // read_from_stdin (shell.c:301) is set by a process's own
        // invocation handling, never inherited, so an ambient copy —
        // e.g. one a `-s` parent's mirror wrote into the environment
        // this `-c` child was spawned with — must not classify this
        // process as a stdin reader. This process's own drivers /
        // invocation surface re-arm it after import when they apply.
        env_vars.remove(crate::script_driver::READ_STDIN_MARKER);
        // rubash#2136: a respawn provenance claim is honored only when
        // the spawner stamp agrees with this process's actual parent
        // (respawn_provenance_validated). An unvalidated claim is
        // indistinguishable from a planted one, so every piece of state
        // the claim unlocks below — `$$` adoption, the subshell-depth
        // and BASHPID seeds, the positional transport, the startup
        // door — falls back to the plain top-level defaults, while the
        // keys themselves are still consumed so they never surface as
        // shell variables or ride the process-env mirror into children.
        // rubash#3049: provenance was already decided on the raw env
        // before import (above — the transport family must be stripped
        // for non-respawns BEFORE from_values reads the attribute
        // strings). The claim keys are consumed here either way so
        // they never surface as shell variables.
        env_vars.remove(RESPAWN_SPAWNER_PID_KEY);
        env_vars.remove("__RUBASH_COPROC_CHILD");
        // rubash#2137 (F9): POSIX mode gets ONE source of truth — the
        // option state. Pre-fix the state was split: posix_mode_enabled
        // and ~30 dialect read sites consult the __RUBASH_POSIX_MODE
        // marker while `set -o` reports the __RUBASH_SETOPT_posix key,
        // and both were ambient-writable, so the two halves could
        // disagree in both directions (dialect on / option off, and
        // option on with inconsistent fatality). The only legitimate
        // in-tree writer keeps them in sync
        // (apply_posix_mode_transition), and the GNU entry channels —
        // POSIXLY_CORRECT and a SHELLOPTS/BASHOPTS naming posix — write
        // through it in initialize_fresh_shell_env_vars below. At
        // import, therefore:
        //   * a validated respawn is a fork-shaped child whose option
        //     state is transported state — re-project the marker from
        //     the transported option truth so the pair cannot split;
        //   * anything else is a top-level entry: drop the marker and
        //     the whole transported SETOPT family, and let the GNU
        //     channels re-derive the pair in sync below.
        if internal_respawn {
            if env_vars.get("__RUBASH_SETOPT_posix").map(String::as_str) == Some("1") {
                env_vars.insert("__RUBASH_POSIX_MODE".to_string(), "1".to_string());
            } else {
                env_vars.remove("__RUBASH_POSIX_MODE");
            }
        } else {
            env_vars.remove("__RUBASH_POSIX_MODE");
            env_vars.retain(|key, _| !key.starts_with("__RUBASH_SETOPT_"));
        }
        // rubash#1074: a respawned `&`/coproc child is GNU's forked subshell
        // (execute_cmd.c:1576 execute_in_subshell: subshell_level++ in the
        // child), so BASH_SUBSHELL inside it is parent_depth + 1, not 0.
        // The spawn sites carry the target depth in this marker; consume it
        // here so it never surfaces as a shell variable.
        let respawned_subshell_depth = if internal_respawn {
            env_vars
                .get("__RUBASH_SUBSHELL_DEPTH")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0)
        } else {
            0
        };
        env_vars.remove("__RUBASH_SUBSHELL_DEPTH");
        // rubash#4205: the init-time transport clears route through
        // remove_session_env — recorded in this executor's own session
        // view (the push above is still held); the process block, and
        // with it every sibling session, is left untouched.
        remove_session_env("__RUBASH_SUBSHELL_DEPTH");
        // rubash#2456: the process-substitution spawner stamps its
        // effective login state under FORK_LOGIN_SHELL_TRANSPORT
        // because GNU's procsub fork (subst.c:6412-6445
        // process_substitute) never passes through the login_shell
        // reset sites (execute_cmd.c:1636-1637 / 5474-5475), so the
        // child is born with the parent's current login global. Every
        // other respawn form crosses one of those reset sites in GNU
        // and is born non-login, so no other spawner stamps the key.
        // The key itself is stripped by the FORK_TRANSPORT_KEYS sweep
        // below, validated or not.
        let respawn_login_shell = internal_respawn
            && env_vars
                .get(super::compound_exec::FORK_LOGIN_SHELL_TRANSPORT)
                .map(String::as_str)
                == Some("1");
        // Rubash#234: a respawned `rubash -c` child is GNU's forked child —
        // it inherits the parent's job_control state and never re-runs
        // initialize_job_control. The env marker is stripped below, so
        // record it in a process global for main.rs's startup job-control
        // gate (which must not print the terminal-grab diagnostics here).
        if internal_respawn {
            RESPAWNED_CHILD.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        // trap.c:1433-1452 reset_or_restore_signal_handlers: an ignored signal
        // survives the process-substitution fork (subst.c:6426) while
        // caught traps reset. Install only the validated respawn's
        // transport, as ordinary (re-trappable) empty trap entries.
        if internal_respawn {
            if let Some(signals) = env_vars
                .get(super::compound_exec::FORK_IGNORED_SIGNALS_TRANSPORT)
                .cloned()
            {
                for signal in signals.split(':').filter(|signal| !signal.is_empty()) {
                    crate::builtins::trap::install_fork_inherited_ignore(&mut env_vars, signal);
                }
            }
        }
        if !internal_respawn {
            env_vars.remove("__RUBASH_SCRIPT_NAME");
            // rubash#2588: the extglob enabled-line stamp is per-shell
            // parse state (shopt.rs writes it on `shopt -s extglob`
            // with THIS shell's current line). An ambient copy in a
            // fresh shell would mis-gate the command_execute.rs
            // extglob reparse checks against a foreign parent's line
            // numbers; a validated respawn keeps it, as the fork
            // inherits the parent's parse state.
            env_vars.remove("__RUBASH_EXTGLOB_ENABLED_LINE");
            // rubash#2586: the top-level name is the same script-identity
            // transport as the script name — the source builtin installs
            // it only when absent (source/execution.rs), so an ambient
            // copy inherited from a foreign parent made a fresh shell
            // report the PARENT's script as BASH_SOURCE[0]'s owner. GNU
            // derives $0/BASH_SOURCE from the shell's own argv at entry
            // (shell.c dollar_vars reset), never from the environment.
            env_vars.remove("__RUBASH_TOP_LEVEL_NAME");
            // rubash#2259: the script's current-line frame is the same
            // diagnostic transport as the script name — a validated
            // respawn child keeps the frame its spawner stamped, any
            // other entry must not execute under a foreign parent's
            // line number.
            env_vars.remove("__RUBASH_CURRENT_LINE");
            // rubash#3035: the frame FILE half of the same diagnostic
            // transport — a validated respawn child keeps the stamped
            // frame file, any other entry must not execute under a
            // foreign parent's definition-file name.
            env_vars.remove("__RUBASH_CURRENT_FILE");
            // dollar_vars[0] slot reset at script entry (shell.c:1613) —
            // see main.rs; the snapshot rides the process env otherwise.
            env_vars.remove("__RUBASH_ARGV0_AFTER_UNSET");
        }
        env_vars.remove("__RUBASH_SHELL_NAME");
        env_vars.remove(crate::executor::path::COMPATIBLE_SHELL_PATH_ENV);
        remove_session_env("__RUBASH_CURRENT_FUNCTION");
        remove_session_env("__RUBASH_IN_SOURCE");
        remove_session_env(super::types::FUNCTION_STDIN);
        remove_session_env(super::types::FUNCTION_STDIN_OFFSET);
        remove_session_env("__RUBASH_COMSUB_BODY");
        remove_session_env("__RUBASH_DEBUGGER_MODE");
        remove_session_env("__RUBASH_DEBUGGER_ATTEMPTED");
        // rubash#2259: the invocation-classification family's mirrors
        // leave with the table copies stripped above.
        remove_session_env("__RUBASH_INTERACTIVE");
        remove_session_env("__RUBASH_INTERACTIVE_FLAG_OFF");
        remove_session_env("__RUBASH_IS_C");
        remove_session_env("__RUBASH_LOGIN_SHELL");
        // Only the posix pair leaves the process-env mirror (rubash#2137
        // F9): the non-posix SETOPT keys stay as the diagnostic surface
        // they were, and the niu host's pretty-print read of
        // __RUBASH_POSIX_MODE consults a live shell's own mirror.
        remove_session_env("__RUBASH_POSIX_MODE");
        remove_session_env("__RUBASH_SETOPT_posix");
        remove_session_env(RESPAWN_SPAWNER_PID_KEY);
        remove_session_env(SPAWN_PPID_TRANSPORT_KEY);
        remove_session_env("__RUBASH_COPROC_CHILD");
        if !internal_respawn {
            remove_session_env("__RUBASH_SCRIPT_NAME");
            remove_session_env("__RUBASH_TOP_LEVEL_NAME");
            remove_session_env("__RUBASH_CURRENT_LINE");
            remove_session_env("__RUBASH_CURRENT_FILE");
            remove_session_env("__RUBASH_ARGV0_AFTER_UNSET");
        }
        remove_session_env("__RUBASH_SHELL_NAME");
        remove_session_env(crate::executor::path::COMPATIBLE_SHELL_PATH_ENV);
        // Birth context: the session cwd field (set in the ShellState
        // literal below) starts at the process cwd.
        //
        // rubash#3268 (e): the birth cwd is captured ONCE, here, and
        // the single value feeds both this env seed and the ShellState
        // field below — the two used to call current_dir()
        // independently and could disagree across a getcwd boundary.
        // A FAILED capture has no honest string form: GNU keeps no
        // cwd string state at all (the process inode IS the state;
        // variables.c:907 set_pwd seeds only $PWD), so the field
        // takes the empty path — the "unknown" spelling, which never
        // resolves and never equals a real directory — in place of
        // the old "/" fabrication, which transplanted the whole
        // session to the root directory (pwd printed /, children
        // were stamped into /, relative operands resolved against
        // /). The inode itself is still known — the process sits in
        // it — so the literal below opens the birth anchor on "."
        // and the two-state anchor machinery (stamp_spawn_cwd /
        // read_session_anchored) serves the session from the inode
        // until the first successful cd replaces field and anchor.
        let (birth_cwd, birth_anchor): (PathBuf, Option<crate::shell::state::CwdAnchor>) =
            match std::env::current_dir() {
                Ok(path) => (path, None),
                Err(error) => {
                    // GNU prints the shell-init line once at startup
                    // when set_pwd's get_working_directory fails
                    // (variables.c:907 -> builtins/common.c:611, errstr
                    // general.c:70). A validated respawn is GNU's forked
                    // child (execute_cmd.c), which never re-runs startup,
                    // so it stays silent; the per-command
                    // job-working-directory repeats GNU prints after
                    // later commands are its working-directory cache
                    // bookkeeping and are deliberately not followed.
                    if !internal_respawn {
                        eprintln!(
                            "shell-init: error retrieving current directory: \
                         getcwd: cannot access parent directories: {}",
                            getcwd_strerror(&error)
                        );
                    }
                    // The respawned child's fork snapshot is its
                    // inheritance: GNU's fork child keeps
                    // the_current_working_directory verbatim, with no
                    // set_pwd revalidation, so a validated respawn adopts
                    // the transported PWD as its field when it names an
                    // absolute path — its spawner stamped it into the
                    // very inode that string names (stamp_spawn_cwd, or
                    // the whitelisted spawn's anchor fchdir), and the
                    // #3275 identity gate keeps the adopted string from
                    // ever being mistaken for a resolution of it. Any
                    // other birth leaves the field empty: an ambient PWD
                    // is never trusted, because variables.c:907's
                    // same_file gate cannot pass for a directory the
                    // kernel can no longer stat through its name.
                    let adopted = if internal_respawn {
                        env_vars.get("PWD").and_then(|transported| {
                            let candidate = PathBuf::from(transported);
                            candidate.is_absolute().then_some(candidate)
                        })
                    } else {
                        None
                    };
                    let field = adopted.unwrap_or_default();
                    // The process sits in the birth inode even though
                    // its name is gone: open "." once so the anchor can
                    // name the field from birth. Off Unix the anchor
                    // holds no directory handle, so none is constructed
                    // (the spawn stamp there falls back to the
                    // unstamped spawn, as before).
                    #[cfg(unix)]
                    let anchor = std::fs::File::open(".")
                        .ok()
                        .map(crate::fd::move_file_to_high_fd)
                        .map(|dir| crate::shell::state::CwdAnchor {
                            path: field.clone(),
                            dir: std::sync::Arc::new(dir),
                        });
                    #[cfg(not(unix))]
                    let anchor: Option<crate::shell::state::CwdAnchor> = None;
                    (field, anchor)
                }
            };
        let startup_logical_cwd = Self::initialize_fresh_shell_env_vars(
            &mut env_vars,
            &birth_cwd,
            internal_respawn,
            process_exit,
        );
        // rubash#3534: a scalar PIPESTATUS cell arriving with the
        // environment is GNU's imported scalar — pipelines never write
        // it (variables.c:6301-6303 set_pipestatus_array returns early
        // on a non-array cell).
        let env_vars_pipestatus_scalar = env_vars.contains_key("PIPESTATUS");

        // rubash#2136: the stamped pid is adopted as `$$` only for a
        // validated respawn (GNU fork semantics: a forked child's `$$`
        // stays the main shell's pid, variables.c). An ambient copy at a
        // top-level entry named a process that may not even exist; the
        // shell's own pid is the only honest default there.
        let shell_pid = if internal_respawn {
            env_vars
                .get("__RUBASH_SHELL_PID")
                .and_then(|value| value.parse::<u32>().ok())
                .unwrap_or_else(std::process::id)
        } else {
            std::process::id()
        };
        env_vars.remove("__RUBASH_SHELL_PID");
        remove_session_env("__RUBASH_SHELL_PID");

        // rubash#1095: an async-wrapper spawn (compound_exec.rs) already is
        // GNU's single async/subshell fork (execute_cmd.c:701), so the
        // child seeds its subshell depth from the parent and records which
        // level its own pid answers for $BASHPID (variables.c:1511
        // get_bashpid = getpid). Ordinary shells see neither key and keep
        // depth 0 / origin 0. Stripped like __RUBASH_SHELL_PID so they
        // never surface as shell variables.
        let bg_depth = if internal_respawn {
            env_vars
                .get("__RUBASH_BG_DEPTH")
                .and_then(|value| value.parse::<usize>().ok())
        } else {
            None
        };
        env_vars.remove("__RUBASH_BG_DEPTH");
        remove_session_env("__RUBASH_BG_DEPTH");
        let bg_bashpid_base = if internal_respawn {
            env_vars
                .get("__RUBASH_BG_BASHPID_BASE")
                .and_then(|value| value.parse::<usize>().ok())
        } else {
            None
        };
        env_vars.remove("__RUBASH_BG_BASHPID_BASE");
        remove_session_env("__RUBASH_BG_BASHPID_BASE");

        // rubash#2032: every fork-shaped respawn (async/subshell wrapper,
        // coproc, both process-substitution forms) stamps the parent's
        // live positional window under POSITIONAL_PARAMS_TRANSPORT — a
        // GNU fork carries dollar_vars verbatim (variables.c; the fork
        // sites are execute_cmd.c:1576 execute_in_subshell and
        // subst.c:6362 process_substitute), but a respawned `rubash -c`
        // child re-imports only its process environment, so without the
        // stamp the body saw $# = 0. Consume the stamp only for internal
        // respawns; strip it either way so it never surfaces as a shell
        // variable. The seed lands in the ShellState literal below, and
        // ShellInvocation::apply_to_executor_before_startup keeps it
        // when the invocation carries no parameters of its own (the
        // respawn argv is just `-c source`).
        let respawn_positional_params: Vec<String> =
            match env_vars.get(super::compound_exec::POSITIONAL_PARAMS_TRANSPORT) {
                Some(value) if internal_respawn => array_values(value),
                _ => Vec::new(),
            };
        env_vars.remove(super::compound_exec::POSITIONAL_PARAMS_TRANSPORT);
        remove_session_env(super::compound_exec::POSITIONAL_PARAMS_TRANSPORT);

        // rubash#3605: the fork-shaped children that execute the
        // parent's flagged command node (the async `&` wrapper and
        // the coproc respawn — execute_cmd.c:1576/:2546 through
        // execute_in_subshell) stamp the live CMD_IGNORE_RETURN
        // depth under SUPPRESS_ERREXIT_TRANSPORT; seed it only for
        // internal respawns and strip it either way so it never
        // surfaces as a shell variable. A nonzero seed suppresses
        // `set -e` inside the body, matching GNU's node-flag model —
        // exec16's `! coproc C { set -e; false; echo reached coproc
        // body; }`.
        let respawn_suppress_errexit = internal_respawn
            && env_vars.contains_key(super::compound_exec::SUPPRESS_ERREXIT_TRANSPORT);
        env_vars.remove(super::compound_exec::SUPPRESS_ERREXIT_TRANSPORT);
        remove_session_env(super::compound_exec::SUPPRESS_ERREXIT_TRANSPORT);

        // rubash#2058: the fork-context stamp (see
        // Executor::fork_context_transport_entries) — the parent's
        // effective call-stack views, its PIPESTATUS cell, and the
        // BASH_ARGV bottom-frame state. A GNU fork copies all of it
        // verbatim (variables.c); the respawn child re-imports only
        // its environment, so the stamp is consumed here for internal
        // respawns and stripped either way, exactly like
        // POSITIONAL_PARAMS_TRANSPORT above. The frames land in
        // ShellState::inherited_fork_frames (the dynamic views read
        // the child's own frames above them), the bottom frame seeds
        // bash_arg_bottom when the parent's arrays had materialized,
        // and the PIPESTATUS cell seeds the literal's pipestatus
        // fields.
        let mut respawn_inherited_frames: Option<crate::shell::state::InheritedForkFrames> = None;
        let mut respawn_function_line_spans: std::collections::HashMap<
            String,
            Vec<crate::parser::CommandLineSpan>,
        > = std::collections::HashMap::new();
        // rubash#2332: (prelude definition count, root-body spans)
        // from the __RUBASH_FORK_ROOT_SPANS stamp; lands in the
        // ShellState literal below for the -c driver's re-seed.
        let mut respawn_root_line_spans: Option<(usize, Vec<crate::parser::CommandLineSpan>)> =
            None;
        let mut respawn_argv_bottom: Option<Vec<String>> = None;
        // rubash#3909: the bash_argv_initialized flag from the
        // __RUBASH_FORK_BASH_ARGV_INITIALIZED stamp; false unless the
        // parent stamped it (see the transport doc).
        let mut respawn_bash_argv_initialized: bool = false;
        let mut respawn_pipestatus: Option<(
            crate::shell::state::PipestatusShape,
            Vec<(i64, i32)>,
        )> = None;
        if internal_respawn && env_vars.contains_key(super::compound_exec::FORK_FUNCNAME_TRANSPORT)
        {
            let stamped_list = |key: &str| -> Vec<String> {
                env_vars
                    .get(key)
                    .map(|value| array_values(value))
                    .unwrap_or_default()
            };
            respawn_inherited_frames = Some(crate::shell::state::InheritedForkFrames {
                function_names: stamped_list(super::compound_exec::FORK_FUNCNAME_TRANSPORT),
                sources: stamped_list(super::compound_exec::FORK_SOURCE_TRANSPORT),
                linenos: stamped_list(super::compound_exec::FORK_LINENO_TRANSPORT),
                argv_frames: stamped_list(super::compound_exec::FORK_ARGV_TRANSPORT),
                argc_frames: stamped_list(super::compound_exec::FORK_ARGC_TRANSPORT),
                in_function: env_vars
                    .contains_key(super::compound_exec::FORK_IN_FUNCTION_TRANSPORT),
                has_main_frame: env_vars
                    .contains_key(super::compound_exec::FORK_MAIN_FRAME_TRANSPORT),
            });
            // Key presence is the materialization bit (see the
            // FORK_ARGV_BOTTOM_TRANSPORT doc): present-but-empty is a
            // materialized empty frame, absent is unmaterialized.
            if let Some(value) = env_vars.get(super::compound_exec::FORK_ARGV_BOTTOM_TRANSPORT) {
                respawn_argv_bottom = Some(array_values(value));
            }
            // rubash#3909: presence is the flag bit (see the
            // FORK_BASH_ARGV_INITIALIZED_TRANSPORT doc).
            if env_vars.contains_key(super::compound_exec::FORK_BASH_ARGV_INITIALIZED_TRANSPORT) {
                respawn_bash_argv_initialized = true;
            }
            if let Some(value) = env_vars.get(super::compound_exec::FORK_PIPESTATUS_TRANSPORT) {
                respawn_pipestatus = crate::shell::state::decode_pipestatus_state(value);
            }
            // rubash#2202: per-function source-line spans (see
            // FORK_FN_SPANS_TRANSPORT); define_function re-seeds the
            // prelude's re-parsed bodies from these at definition
            // time and consumes each entry.
            if let Some(value) = env_vars.get(super::compound_exec::FORK_FN_SPANS_TRANSPORT) {
                respawn_function_line_spans =
                    super::compound_exec::decode_function_line_spans(value);
            }
            // rubash#2332: root-body source-line spans (see
            // FORK_ROOT_SPANS_TRANSPORT); the -c driver's reader units
            // re-seed the re-parsed body's node lines from these
            // (script_driver::run_source_impl).
            if let Some(value) = env_vars.get(super::compound_exec::FORK_ROOT_SPANS_TRANSPORT) {
                respawn_root_line_spans = super::compound_exec::decode_root_line_spans(value);
            }
        }
        // rubash#2202: function bodies that crossed as BASH_FUNC
        // entries — the coproc and process-substitution producer
        // spawns transport the function table that way, not as
        // prelude text — get the same span re-seed at birth. The
        // entry is consumed here (not left for define_function): the
        // imported body is the definition this shell holds, and a
        // definition executed later must keep its own lines.
        if !respawn_function_line_spans.is_empty() {
            let names: Vec<String> = imported_functions.keys().cloned().collect();
            for name in names {
                if let Some(spans) = respawn_function_line_spans.remove(&name) {
                    if let Some(body) = imported_functions.get_mut(&name) {
                        let mut commands = body.commands.clone();
                        if crate::parser::apply_command_line_spans(&mut commands, &spans) {
                            *body = std::rc::Rc::new(crate::parser::Ast { commands });
                        }
                    }
                }
            }
        }
        for key in super::compound_exec::FORK_TRANSPORT_KEYS {
            env_vars.remove(key);
            remove_session_env(key);
        }
        // rubash#2521: the fd-delivery contract declaration (see
        // FD_DELIVERY_AT_STAMPED_KEY) — consumed here with the other
        // transport keys so it never surfaces as a shell variable or
        // rides the process-env mirror into children.
        #[cfg_attr(not(unix), allow(unused_variables))]
        let fd_delivery_at_stamped =
            env_vars.remove(FD_DELIVERY_AT_STAMPED_KEY).as_deref() == Some("1");
        remove_session_env(FD_DELIVERY_AT_STAMPED_KEY);
        // rubash#3300: the respawn proof keys are consumed here with
        // the other transport keys so they never surface as shell
        // variables or ride the process-env mirror into children. The
        // OnceLock helper already removed the process-env copies at
        // first validation; this removes the imported-table copies the
        // construction-start snapshot may still carry. (Deliberately
        // NOT in FORK_TRANSPORT_KEYS: the proof is per-spawn, never
        // forwarded — a grandchild's proof is minted fresh by its own
        // spawner.)
        // The proof fd is transport plumbing, never a user slot. Keep
        // its number for the birth-fd coverage verdict below: validation
        // has already closed the live descriptor, but the construction-
        // start snapshot still names it.
        #[cfg(unix)]
        let respawn_proof_fd = env_vars
            .get(RESPAWN_PROOF_FD_KEY)
            .and_then(|value| value.parse::<u32>().ok());
        env_vars.remove(RESPAWN_PROOF_FD_KEY);
        env_vars.remove(RESPAWN_PROOF_KEY);
        remove_session_env(RESPAWN_PROOF_FD_KEY);
        remove_session_env(RESPAWN_PROOF_KEY);

        // Forked-child fd table restore: a `rubash -c` background/subshell
        // child inherits the parent's fd>=3 File endpoints through the
        // PROC_THREAD_ATTRIBUTE_HANDLE_LIST whitelist; the inherited handle
        // values arrive in __RUBASH_FD_* env keys (see
        // execute_background_ast_command). GNU execute_cmd.c
        // execute_in_subshell: fork copies the whole fd table. Collect and
        // strip the keys here so they never surface as shell variables.
        let mut inherited_fd_handles: BTreeMap<
            u32,
            (
                Option<crate::fd::HANDLE>,
                Option<crate::fd::HANDLE>,
                Option<String>,
            ),
        > = BTreeMap::new();
        env_vars.retain(|key, value| {
            let (is_write, num) = if let Some(num) = key.strip_prefix("__RUBASH_FD_HANDLE_") {
                (false, num)
            } else if let Some(num) = key.strip_prefix("__RUBASH_FD_WHANDLE_") {
                (true, num)
            } else if let Some(num) = key.strip_prefix("__RUBASH_FD_PATH_") {
                if let Ok(fd) = num.parse::<u32>() {
                    inherited_fd_handles.entry(fd).or_default().2 = Some(value.clone());
                }
                remove_session_env(key);
                return false;
            } else if let Some(_num) = key.strip_prefix("__RUBASH_FD_WPATH_") {
                remove_session_env(key);
                return false;
            } else {
                return true;
            };
            if let Ok(fd) = num.parse::<u32>() {
                let handle =
                    crate::fd::HANDLE::from_str_radix(value.trim_start_matches("0x"), 16).ok();
                let entry = inherited_fd_handles.entry(fd).or_default();
                if is_write {
                    entry.1 = handle;
                } else {
                    entry.0 = handle;
                }
            }
            remove_session_env(key);
            false
        });
        // rubash#2084: a root executor that outlives its construction
        // (the library form) holds a share of the process signal
        // policy; the acquisition snapshots the host dispositions
        // BEFORE the registration below applies the entry policy, and
        // the last root's Drop restores them. The process-exit form
        // holds no share: the process dies with the executor, so its
        // dispositions are unobservable afterwards.
        let owns_session_process_state = !process_exit;
        if owns_session_process_state {
            crate::signals::session_dispositions_acquire();
        }
        let owns_signal_mailbox = if coproc_child_claimed && internal_respawn {
            // A blocked coprocess reader cannot consume a queued TERM,
            // so the child never owns the mailbox registration. The
            // startup signal-policy capture is a separate step and
            // must still run: on Unix the registration call is the
            // only other trigger for capture_entry_and_policy, and
            // skipping it left the exec image's runtime SIG_IGN for
            // SIGPIPE in place — the child's writes to a dead coproc
            // pipe then surfaced as reported-and-continued io errors
            // where GNU's forked child dies silently on the signal
            // (rubash#1882; the #1333 disposition reset is part of
            // the capture).
            crate::signals::capture_entry_policy_without_mailbox();
            false
        } else {
            // startup21: registration moved off the critical path —
            // create_dir_all + marker write cost ~0.5ms per spawn and
            // only cross-process kill consults the marker. Drop joins
            // the registration thread before unregistering, so the
            // marker never outlives a normally exiting shell.
            crate::signals::register_signal_mailbox_async(std::process::id());
            true
        };

        // variables.c:6168-6177 sv_histtimefmt runs for the variables
        // imported from the process environment too: a HISTTIMEFORMAT
        // present at birth has already armed history_comment_char
        // before the first command runs (rubash#3535).
        let history_comment_char_armed_seed = env_vars.contains_key("HISTTIMEFORMAT");

        // rubash#3534: an import-severed BASH_ARGC/BASH_ARGV (the
        // UNSET_DYNAMIC_VARS mark the fresh-shell adjudication in
        // initialize_fresh_shell_env_vars leaves for an imported
        // scalar) must never materialize the bottom frame: with
        // bash_argv_initialized set and no frame installed, the
        // composed views stay empty and every read defers to the
        // plain imported cell — the same initialized-but-empty
        // record a runtime `unset` leaves behind (rubash#3909).
        // Computed here because the ShellState literal below moves
        // env_vars.
        let import_severed_arg_arrays = is_marked_var(&env_vars, UNSET_DYNAMIC_VARS, "BASH_ARGC")
            || is_marked_var(&env_vars, UNSET_DYNAMIC_VARS, "BASH_ARGV");

        let mut executor = Self {
            shell_state: ShellState {
                // rubash#3108: bind from the table with its attribute
                // provenance, not as a raw environment — the table is
                // already seeded with the shell's own variables, and
                // only the genuinely imported entries are exported
                // (variables.c:511-518).
                variables: VariableStore::from_var_table(&env_vars),
                env_vars,
                // G-02: a root session is born in the process cwd (the
                // host's directory at Executor::new, exactly what GNU's
                // startup getcwd reports); from here on the field, not
                // the process, carries the session's cwd. The value is
                // the single birth capture taken above (rubash#3268
                // (e)): empty when the capture failed — the honest
                // "unknown" — never a fabricated "/".
                cwd: birth_cwd,
                // rubash#3198: the cwd inode anchor is a lazy cache —
                // it is opened by the first spawn stamp (or cd) that
                // finds the path resolvable, never at construction.
                // rubash#3268 (e): the one birth exception — when the
                // birth capture failed, the process still sits in the
                // inode it was born in, so the anchor opens "."
                // eagerly and names the (empty or respawn-adopted)
                // field; the two-state machinery then serves the
                // session from that inode. A successful capture keeps
                // the anchor lazy: no per-birth open is added to the
                // respawn-hot path.
                cwd_anchor: std::cell::RefCell::new(birth_anchor),
                // variables.c:907 set_pwd via initialize_fresh_shell_env_vars
                // above: the adopted-or-physical logical cwd. An empty
                // startup value is the failed-birth-capture state: GNU
                // set_pwd leaves the_current_working_directory NULL
                // there, and the session store's None is that NULL — a
                // Some("") would read as a live base, so the cd entry
                // re-derivation (the `chdir:` line, rubash#4120) never
                // fired for a shell born in a deleted cwd, though the
                // mid-session resetpwd poison (also None) fired it.
                logical_cwd: (!startup_logical_cwd.is_empty()).then_some(startup_logical_cwd),
                array_compact_budget: HashMap::new(),
                // rubash#2130: born unshaped — the ambient carriers
                // were stripped from the import above (#2259), and
                // the owning host declares the shape through the
                // funnels (builder / argv classification) after
                // construction. The one birth-shape exception is the
                // procsub fork stamp consumed above (rubash#2456):
                // GNU's forked child inherits login_shell, so the
                // validated stamp IS this child's invocation shape.
                invocation_interactive: false,
                invocation_login: respawn_login_shell,
                // rubash#2961: forced_interactive is seeded by the
                // same funnels that seed invocation_interactive
                // (the host declares the shape after construction);
                // a respawned child re-derives it there too.
                forced_interactive: false,
                history_comment_char_armed: history_comment_char_armed_seed,
                aliases: HashMap::new(),
                alias_generation: 0,
                functions: imported_functions.into(),
                function_definition_redirects: HashMap::new().into(),
                function_def_infos: imported_function_def_infos.into(),
                function_definition_locations: HashMap::new().into(),
                // rubash#2032: a fork-shaped respawn's transported
                // positional window (consumed above); ordinary shells
                // start empty and get their parameters from the
                // invocation (ShellInvocation::apply_to_executor_before_startup).
                positional_params: respawn_positional_params,
                positional_offset: 0,
                // GNU: PIPESTATUS starts unset (empty); it materializes on
                // the first pipeline/simple-command execution (rubash#1364).
                // A fork-shaped respawn instead inherits the parent's
                // fork-time cell verbatim (rubash#2058).
                pipestatus: respawn_pipestatus
                    .as_ref()
                    .map(|(_, vector)| vector.clone())
                    .unwrap_or_default(),
                pipestatus_shape: respawn_pipestatus
                    .as_ref()
                    .map(|(shape, _)| *shape)
                    .unwrap_or_else(|| {
                        // rubash#3534: an imported scalar PIPESTATUS is
                        // the same frozen-scalar state a `PIPESTATUS=99`
                        // bind produces (variables.c:6301-6303
                        // set_pipestatus_array no-ops on non-arrays).
                        if env_vars_pipestatus_scalar {
                            crate::shell::state::PipestatusShape::Scalar
                        } else {
                            crate::shell::state::PipestatusShape::Absent
                        }
                    }),
                function_name_stack: Vec::new(),
                this_command_name: std::rc::Rc::new(std::cell::RefCell::new(None)),
                expansion_command_name: std::rc::Rc::new(std::cell::RefCell::new(None)),
                bash_argc_stack: Vec::new(),
                bash_argv_stack: Vec::new(),
                // rubash#2058: a materialized bottom frame crosses the
                // respawn verbatim; None keeps the arrays unmaterialized
                // exactly as the parent's fork left them.
                bash_arg_bottom: std::cell::RefCell::new(respawn_argv_bottom),
                // rubash#3909: the flag crosses with the frame — a
                // flag-set/bottom-None parent must not become a
                // synthesizing child (see the transport doc).
                // rubash#3534: an import-severed BASH_ARGC/BASH_ARGV
                // (the UNSET_DYNAMIC_VARS mark the fresh-shell
                // adjudication in initialize_fresh_shell_env_vars
                // leaves for an imported scalar) must never
                // materialize the bottom frame: with the flag set and
                // no frame installed, the composed views stay empty
                // and every read defers to the plain imported cell —
                // the same initialized-but-empty record a runtime
                // `unset` leaves behind (rubash#3909).
                bash_argv_initialized: std::cell::Cell::new(
                    respawn_bash_argv_initialized || import_severed_arg_arrays,
                ),
                dynamic_cells: std::cell::RefCell::new(
                    crate::shell::state::DynamicCellState::default(),
                ),
                bash_lineno_stack: Vec::new(),
                bash_source_stack: Vec::new(),
                bash_source_seed: None,
                script_name_from_argv0: false,
                exit_unwind_leaked_frames: std::cell::Cell::new(0),
                inherited_fork_frames: respawn_inherited_frames,
                respawn_function_line_spans,
                respawn_root_line_spans: respawn_root_line_spans
                    .as_ref()
                    .map(|(_, spans)| spans.clone()),
                respawn_root_span_skip: respawn_root_line_spans
                    .as_ref()
                    .map(|(skip, _)| *skip)
                    .unwrap_or(0),
                respawn_root_span_cursor: 0,
                local_var_scopes: Vec::new(),
                local_attr_scopes: Vec::new(),
                local_typed_scopes: Vec::new(),
                expanding_aliases: Vec::new(),
                comsub_alias_newlines: std::collections::HashMap::new(),
                loop_depth: 0,
                inherited_loop_depth: 0,
                subshell_saved_loop_depth: 0,
                loop_breaking: 0,
                loop_continuing: 0,
                read_generation: 0,
                read_generation_ceiling: 0,
                command_number: 1,
                function_depth: 0,
                dollar_vars_changed_by_set: false,
                last_dispatch_was_eval_or_source: false,
                this_builtin_class: crate::shell::BuiltinDispatchClass::None,
                last_builtin_class: crate::shell::BuiltinDispatchClass::None,
                random_state: RandomGen::seeded(),
                // rubash#1095's __RUBASH_BG_DEPTH is the authoritative seed
                // for async `&` children (it deliberately under-seeds the
                // level when the serialized command still carries a paren
                // node that bumps in-process); __RUBASH_SUBSHELL_DEPTH
                // (rubash#1074) covers coproc/other respawns where BG_DEPTH
                // is absent.
                subshell_depth: Cell::new(bg_depth.unwrap_or(respawned_subshell_depth)),
                // A fresh process starts with GNU's login_shell as invoked
                // (invocation_login above carries it); no subshell boundary
                // has been crossed yet (rubash#2438).
                subshell_login_cleared: Cell::new(false),
                // shell.c:647: a fresh process starts with
                // job_control == interactive_shell; the interactive
                // and `-m` startup funnels raise it through
                // Executor::set_shell_option's monitor sync
                // (shell.c:1858), and a respawned child — GNU's
                // forked subshell — must NOT inherit it across the
                // process boundary (rubash#2487).
                job_control: Cell::new(false),
                subshell_source_text: None,
                subshell_body_no_fork: Cell::new(false),
                reader_unit_source: std::cell::RefCell::new(None),
                in_command_substitution: Cell::new(false),
                stdin_redir: Cell::new(false),
                element_pipe_stdin: Cell::new(false),
                xtrace_indirection_level: Cell::new(0),
                xtrace_suspended: Cell::new(0),
                job_table: crate::jobs::table::JobTable::default(),
                last_background_pid: None,
                last_procsub_pid: None,
                coproc_names: HashMap::new(),
                completion_specs: crate::builtins::complete::CompletionRegistry::new(),
                pcomp_curcs: std::rc::Rc::new(std::cell::RefCell::new(None)),
                pcomp_curcmd: std::rc::Rc::new(std::cell::RefCell::new(None)),
                line_completion_depth: 0,
                bind_registry: std::rc::Rc::new(std::cell::RefCell::new(
                    crate::shell::bind_registry::BindRegistry::default(),
                )),
                session_history: None,
                interactive_hist_engine: crate::history_expand::HistEngineState::default(),
                arithmetic_expansion_error: Cell::new(false),
                arithmetic_nonfatal_error: Cell::new(false),
                arithmetic_fatal_error: Cell::new(false),
                arithmetic_nounset_error: Cell::new(false),
                arithmetic_readonly_error: Cell::new(false),
                conditional_nounset_error: Cell::new(false),
                arithmetic_last_error_category: Cell::new(None),
                parameter_bad_substitution: Cell::new(false),
                bad_substitution_discard_only: Cell::new(false),
                bad_substitution_reported: Cell::new(false),
                redirect_failglob_error: Cell::new(false),
                redirect_failglob_seen: Cell::new(false),
                debug_trap_command: std::cell::RefCell::new(None),
                xtrace_fd: Cell::new(-1),
                xtrace_fd_source: std::cell::RefCell::new(String::new()),
                procsub_streams: std::cell::RefCell::new(HashMap::new()),
                procsub_adhoc_carriers: std::cell::RefCell::new(Vec::new()),
                fork_saved_process_umask: None,
                fork_saved_process_rlimits: None,
                platform: crate::platform::Platform::host(),
            },
            fd_table: FdTable::new(),
            // variables.c:440: a refused function import leaves
            // last_command_exit_value = EXECUTION_FAILURE, so the
            // first command observes `$?` = 1 (rubash#2728).
            exit_code: if function_import_failed { 1 } else { 0 },
            parse_error_occurred: false,
            signal_discard_pending: false,
            errexit_unwind_pending: false,
            errexit_unwind_armed: false,
            errexit_suppressed_terminal: Cell::new(false),
            unit_signal_discard: false,
            unit_cancelled: false,
            unit_expansion_error_discard: false,
            termsig_death_pending: None,
            termsig_death_trap_status: None,
            comsub_drain_permit: Cell::new(false),
            comsub_parent_exit_armed: Cell::new(false),
            comsub_termsig_pending: Cell::new(None),
            comsub_untrapped_termsig_pending: Cell::new(None),
            bash_logout_sourced: false,
            shell_pid,
            bashpid_origin_depth: bg_bashpid_base.unwrap_or(0),
            owns_signal_mailbox,
            owns_session_process_state,
            birth_process_umask: if owns_session_process_state {
                crate::builtins::umask::snapshot_process_umask()
            } else {
                None
            },
            session_set_umask: None,
            is_process_exit_executor: process_exit,
            background_children: HashMap::new(),
            subshell_process_saves: Vec::new(),
            procsub_feed_handles: Vec::new(),
            procsub_stream_children: HashMap::new(),
            pending_job_completions: Vec::new(),
            pending_coproc_retirements: Vec::new(),
            pending_timed_coproc_reports: Vec::new(),
            timed_coproc_death_instants: std::collections::HashMap::new(),
            reap_prev_mark: Cell::new((0, None, 0)),
            execute_generation: Cell::new(0),
            foreground_wait_count: Cell::new(0),
            disposal_wait_count: Cell::new(0),
            disposal_prev_mark: Cell::new(0),
            pipe_read_drained_coprocs: Vec::new(),
            coproc_stderr_forwarders: HashMap::new(),
            assignment_output_process_substitutions: Vec::new(),
            assignment_input_process_substitution_files: Vec::new(),
            defer_locale_assignment_warnings: Cell::new(false),
            deferred_locale_assignment_binds: Vec::new(),
            external_dispatch_ran: Cell::new(false),
            dispatch_net_bound_fds: Vec::new(),
            pipestatus_write_absorbed: Cell::new(false),
            tempenv_pipestatus_state: None,
            command_scoped_procsub_input_fds: Vec::new(),
            conditional_output_procsubs: Vec::new(),
            current_conditional_redirects: None,
            pending_scalar_assignment: false,
            suppress_errexit: if respawn_suppress_errexit { 1 } else { 0 },
            comsub_ignore_return: 0,
            errexit_ignore_frame: 0,
            parse_and_execute_frames: Vec::new(),
            command_builtin_depth: 0,
            builtin_wrapper_depth: 0,
            compound_redirect_scope_depth: 0,
            compound_binder_saves: None,
            exec_walk_save_slots: Vec::new(),
            exec_scoped_redirect_walk_depth: 0,
            standard_path_scope: None,
            debug_trap_running: false,
            debug_action_running: false,
            suppress_debug_trap_verbose: std::cell::Cell::new(false),
            debug_trap_action_cache: std::cell::RefCell::new(None),
            runtime_parse_cache: std::cell::RefCell::new(RuntimeParseCache::new()),
            debug_driver: None,
            debug_syntax_unit_file: None,
            line_session_env_value: std::cell::RefCell::new(None),
            file_session_env_value: std::cell::RefCell::new(None),
            pre_stamped_line: std::cell::Cell::new(false),
            expansion_probe_active: std::rc::Rc::new(std::cell::Cell::new(false)),
            return_trap_running: false,
            signal_trap_running: false,
            error_trap_running: false,
            exit_trap_running: false,
            subshell_element_root_depth: std::cell::Cell::new(None),
            subshell_fork_collapse: std::cell::Cell::new(false),
            trap_saved_exit_value: None,
            trap_saved_exit_context: 0,
            exec_replaced: false,
            subshell_signal_death: None,
            fg_sigint_unwind: false,
            cancel_token: None,
            stopped_loop_breaking: 0,
            // rubash#1175: a process root IS its process's shell; the
            // image-replacement gates live at the exec dispatcher.
            owns_process_image: true,
            emulated_child_depth: std::cell::Cell::new(0),
            source_nest_depth: 0,
            sigchld_notifications_pending: std::cell::Cell::new(0),
            pending_signal_notices: std::cell::RefCell::new(Vec::new()),
            wait_notice_pids: Vec::new(),
            host_internal_depth: std::cell::Cell::new(0),
            debug_trap_function_line: None,
            arithmetic_last_error_expression: std::cell::RefCell::new(String::new()),
            arithmetic_last_eval_input: std::cell::RefCell::new(String::new()),
            assignment_command_name: None,
            getopts_optind_arith_fatal: false,
            defer_stage_time_report: false,
            pending_stage_time_report: None,
            defer_list_time_report: false,
            pending_list_time_reports: Vec::new(),
            parameter_assignment_failure: Cell::new(false),
            parameter_assignment_failure_prev_status: Cell::new(None),
            no_closing_brace_failure: Cell::new(false),
            tempenv_names: Vec::new(),
            tempenv_marks: Vec::new(),
            tempenv_bound_frames: Vec::new(),
            applying_temporary_assignments: false,
            tempenv_promoted_names: Vec::new(),
            tempenv_previous: HashMap::new(),
            tempenv_propagated_names: Vec::new(),
            function_tempenv_names: Vec::new(),
            evalerror_pending: Cell::new(false),
            nounset_force_eof: Cell::new(false),
            conditional_expansion_fatal: Cell::new(false),
            conditional_fatal_status: Cell::new(None),
            conditional_expansion_error_status: Cell::new(None),
            conditional_procsub_span_targets: Vec::new(),
            evalerror_subscript_pending: Cell::new(false),
            evalerror_failglob_pending: Cell::new(false),
            evalerror_arith_pending: Cell::new(false),
            evalerror_exit_toomany_pending: Cell::new(false),
            eval_list_depth: Cell::new(None),
            evalerror_line: Cell::new(None),
            command_expansion_failed: Cell::new(false),
            err_trap_fired_at_dispatch: Cell::new(false),
            exit_trap_ran: Cell::new(false),
            nohist_parse_depth: Cell::new(0),
            err_trap_armed_sample: Cell::new(None),
            evalerror_exec_depth: Cell::new(0),
            reader_command_line: Cell::new(None),
            break_failure_status: Cell::new(None),
            procsub_carrier_memo: std::cell::RefCell::new(HashMap::new()),
            reader_last_list_line: Cell::new(None),
            command_string_mode: Cell::new(false),
            command_string_final_pending: Cell::new(false),
            exec_replace_final_frame: Cell::new(false),
            exec_replace_dispatch_stamp: Cell::new(0),
            root_line_span_run_armed: Cell::new(false),
            source_run_active: Cell::new(false),
            exec_replace_stamp_counter: Cell::new(0),
            exec_replace_stamp_hold: Cell::new(0),
            exec_replace_shlvl_snapshot: Cell::new(None),
            nofork_spawn_dispatch_stamp: Cell::new(0),
            nofork_spawn_stamp_counter: Cell::new(0),
            nofork_spawn_stamp_hold: Cell::new(0),
            nofork_spawn_body_candidate_pending: Cell::new(false),
            nofork_spawn_body_candidate: Cell::new(false),
            nofork_spawn_face_allows_redirects: Cell::new(false),
            nofork_spawn_face_unconditional: Cell::new(false),
            nofork_spawn_face_child_trap_reset: Cell::new(false),
            respawn_payload_face: Cell::new(respawn_payload_face),
            line_lex_locales: std::cell::RefCell::new(HashMap::new()),
            unit_lex_locale: std::cell::RefCell::new(None),
            line_lex_extquotes: std::cell::RefCell::new(HashMap::new()),
            ambient_line: Cell::new(None),
            err_trap_line: Cell::new(None),
            inside_compound_condition: Cell::new(false),
            conditional_invert_pending: Cell::new(false),
            inside_assignment_rhs: Cell::new(false),
            last_command_substitution_status: Cell::new(None),
            word_expansion_comsub_exit: Cell::new(None),
            comsub_stdin_writeback: Cell::new(None),
            pipeline_stdin_consumed: Cell::new(None),
            pipeline_stage_fds_pre_wired: std::cell::Cell::new(false),
            stage_dup_channel_payloads: std::cell::RefCell::new(Vec::new()),
            pipeline_stage_ordered_chunks: std::cell::RefCell::new(None),
            pipeline_final_stage: std::cell::Cell::new(false),
            pipeline_stage_pre_traced: std::cell::Cell::new(false),
            pipeline_stage_restricted_refused: std::cell::Cell::new(false),
            pipeline_stage_bad_substitution_discarded: std::cell::Cell::new(false),
            pipeline_stage_word_memo: std::cell::RefCell::new(None),
            pipeline_stage_added_errexit_suppression: std::cell::Cell::new(false),
            last_heredoc_warning_source: RefCell::new(None),
            heredoc_admission_declined_source: RefCell::new(None),
            comsub_leading_newlines: Cell::new(0),
            comsub_site_frame: Cell::new(None),
            comsub_site_mark: Cell::new(None),
            heredoc_warning_sites: RefCell::new(std::collections::HashSet::new()),
            heredoc_warning_sites_generation: Cell::new(0),
            current_shell_substitution_exit: Cell::new(None),
            last_command_substitution_parse_error: Cell::new(false),
            last_command_substitution_error_reported: Cell::new(false),
            comsub_error_reported_out: Cell::new(false),
            last_command_substitution_parse_error_backtick: Cell::new(false),
            backtick_body_diagnostic: Cell::new(false),
            arith_fallback_comsub_body: Cell::new(false),
            parser_error_errexited: Cell::new(false),
            last_command_inverted: Cell::new(false),
            compound_redirect_failed: Cell::new(false),
            noclobber_prepared_targets: std::cell::RefCell::new(std::collections::HashSet::new()),
            pending_preopened_redirects: std::cell::RefCell::new(std::collections::HashMap::new()),
            preopened_pending_preserved_once: std::cell::Cell::new(false),
            preopened_generation: std::cell::Cell::new(0),
            open_files_limit_snapshot: std::cell::Cell::new(None),
            cwd_anchor_verdict_memo: std::cell::RefCell::new(None),
            redirect_probe_verdicts: std::cell::RefCell::new(std::collections::HashMap::new()),
            exit_jump_pending: Cell::new(false),
            run_diagnostics: std::cell::RefCell::new(None),
            errexit_status_converted: Cell::new(false),
            posix_special_status_converted: Cell::new(false),
            exec_do_redirections_failed: Cell::new(false),
            timed_dispatch_depth: Cell::new(0),
            timed_root_redirect_failure: Cell::new(false),
            timed_err_owned_by_body: Cell::new(None),
            special_builtin_failed: Cell::new(false),
            last_builtin_write_failed: Cell::new(false),
            external_write_diagnosed: Cell::new(false),
            alias_introduced_words: Cell::new(0),
            redirect_target_memo: RefCell::new(HashMap::new()),
            redirect_target_single_glob_match: RefCell::new(std::collections::HashSet::new()),
            redirect_target_arith_error: RefCell::new(std::collections::HashMap::new()),
            redirect_target_transport_spellings: RefCell::new(HashMap::new()),
            redirect_target_node_spellings: RefCell::new(HashMap::new()),
            assignment_expansion_memo: RefCell::new(HashMap::new()),
            alias_select_scan_memo: RefCell::new(None),
            fd_var_external_undo: Vec::new(),
            fd_var_deferred_closes: Vec::new(),
            fd_var_pending_closes: Vec::new(),
            fd_var_close_generation: 0,
            fd_var_apply_snapshot: None,
            fd_var_pending_close_generation: 0,
            fd_var_close_restore: Vec::new(),
            deferred_varredir_closes: Vec::new(),
            read_deadline: None,
            read_timed_out: false,
            read_interrupted_signal: None,
            read_sigint_guard_armed: false,
            read_eof_no_delimiter: false,
            read_process_stdin_eof: false,
            read_delim_word_byte: None,
            read_edit_armed: false,
            read_edit_initial_text: None,
            read_edit_prompt: None,
            timed_stdin: None,
            stdout_capture: None,
            stderr_capture: None,
            pipeline_stdout_stream: None,
            pipeline_stdin_stream: None,
            pipeline_stage_stderr_live: false,
            pipeline_stage_dead_pipe: false,
            pipeline_stage_feed_sigpipe: Cell::new(false),
            pipeline_stage_spawn_dead: Cell::new(false),
            external_stdio_outcome: None,
            external_stdio_piped_fallback: false,
            host_external_command_handler: None,
            own_input_bindings: std::collections::HashMap::new(),
            pending_stdin_fold: None,
            pending_own_binding_folds: Vec::new(),
            #[cfg(windows)]
            elevation_handler: None,
            external_command_backend: ExternalCommandBackend::EmulatedInProcess,
            saved_thread_locale,
            session_env,
            session_env_owner: true,
            history_provider: None,
            provider_stamp_ledger: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
        };
        // rubash#4045: a stamped handle names the SPAWNER's carrier
        // duplicate — transport staging, not the descriptor GNU's
        // forked child ends up with (execute_cmd.c:1576
        // execute_in_subshell runs in the make_child fork, which
        // copies the parent's fd table wholesale at the user slot
        // numbers and closes only the redirect bitmap,
        // execute_cmd.c:1709/:377). On Unix the carrier arrives open
        // in this process — at its stamped number under
        // FD_DELIVERY_AT_STAMPED, or at its own number as the pin
        // contract's restore fallback — and left open after the
        // restore it leaks twice: the process-inherited adoption
        // below installs its number as a user slot, and the
        // non-CLOEXEC descriptor rides every spawned child raw
        // (`( ls /proc/self/fd ) &` showed `fd 12 -> file` where
        // GNU has only 0/1/2/3). The restore therefore installs
        // its own CLOEXEC duplicate of each carrier (the same
        // dup_adopted_fd contract as the slot adoption) and records
        // the carrier number; the staging descriptors are retired
        // after the whole table is installed — deferred because one
        // carrier can serve several slots (a shared read/write
        // description dups onto each arm) and a later consume must
        // still find it open.
        #[cfg(unix)]
        let mut spent_carriers: std::collections::BTreeSet<crate::fd::HANDLE> =
            std::collections::BTreeSet::new();
        // The slot numbers this delivery names: a carrier whose
        // stamped number lands on one of them is NOT retired (see the
        // keep rules in restore_handle).
        #[cfg(unix)]
        let delivered_slots: std::collections::BTreeSet<u32> =
            inherited_fd_handles.keys().copied().collect();
        #[cfg(unix)]
        let stamped_carrier_numbers: std::collections::BTreeSet<u32> = inherited_fd_handles
            .values()
            .flat_map(|(read_h, write_h, _)| [read_h, write_h])
            .flatten()
            .map(|handle| *handle as u32)
            .collect();
        // rubash#4045: descriptor numbers the restore itself installed.
        // A pin transport can already have retired its carrier in
        // pre_exec, in which case the restore's CLOEXEC duplicate often
        // reuses the carrier's just-freed number. The number is then no
        // longer a spent carrier — it is the table's only copy — and
        // closing it as transport residue is the EBADF regression the
        // retirement pass exists to avoid. The set also keeps a raw
        // stamped descriptor open when the fallback could not duplicate
        // it: until EVERY slot the carrier serves owns a copy, the
        // carrier is still delivery, not residue.
        #[cfg(unix)]
        let mut restored_transport_handles: std::collections::BTreeSet<crate::fd::HANDLE> =
            std::collections::BTreeSet::new();
        for (fd, (read_h, write_h, path)) in inherited_fd_handles {
            let path = PathBuf::from(path.unwrap_or_default());
            // rubash#2333: on Unix the stamped handle is the PARENT's
            // descriptor number. The spawn's pin pass installed that
            // descriptor AT `fd` in this child (pre_exec dup2), so
            // the endpoint must adopt THIS process's descriptor at
            // `fd`; reading the stamped number verbatim reads
            // whatever the pins left at that number — with two or
            // more delivered carriers that is the NEXT slot's
            // carrier (a +1 rotation: fd 3 served fd 4's heredoc
            // body, fd 4 served fd 5's, the last slot served EOF).
            // With one carrier the numbers coincide, which is why
            // single-heredoc nesting passed. Windows handle values
            // transfer verbatim across CreateProcess inheritance —
            // dup_adopted_fd returns None there, and the stamped
            // value stays authoritative.
            // rubash#4045: the slot-fd probe is only consulted by the
            // pin contract; the AT_STAMPED transport never reads it —
            // the probe's dup would just linger as an unowned
            // descriptor.
            let adopted = if fd_delivery_at_stamped {
                None
            } else {
                crate::fd::dup_adopted_fd(fd)
            };
            // rubash#2212/#2521: which descriptor a stamp names in
            // THIS process is a fact of the transport that delivered
            // it, declared by the spawner (FD_DELIVERY_AT_STAMPED_KEY):
            // the whitelist respawn transport delivers each extra AT
            // ITS STAMPED NUMBER (fd/unix.rs spawn_whitelisted), and
            // this child's raw `fd` can be its own startup file (the
            // respawn script file, opened read-only) — adopting it
            // made `>&3` write to a read-only descriptor (EBADF) for
            // every std-stream ambient delivery. Every other
            // transport pins the carrier AT `fd` (the #2333 rule
            // above): there the stamped number is the parent's
            // descriptor number, and whatever the pin pass left open
            // at that number in the child is a staging leftover of
            // ANOTHER slot's carrier — ec40a88e's occupancy probe
            // ("prefer the stamped descriptor when it is open")
            // adopted exactly those leftovers and rotated every
            // carrier by one (#2521).
            // mut is needed only on unix (spent_carriers is
            // unix-only state; Windows restores stamped verbatim).
            #[allow(unused_mut)]
            let mut restore_handle = |stamped: crate::fd::HANDLE| {
                #[cfg(unix)]
                {
                    if fd_delivery_at_stamped || adopted.is_none() {
                        // The carrier sits at `stamped` in this
                        // process (the AT_STAMPED contract, or the
                        // uninstalled pin's fallback): install the
                        // table's own CLOEXEC duplicate and retire
                        // the carrier — see the spent_carriers note
                        // above the loop. A stamp whose number is a
                        // delivered slot is kept, not retired:
                        // AT_STAMPED delivers each carrier at its own
                        // number, so a stamp coinciding with THIS
                        // entry's slot is the slot's own descriptor —
                        // while one coinciding with ANOTHER slot's
                        // number still shows that slot a foreign
                        // description and must close. Under the pin
                        // contract the pin pass already overwrote
                        // every delivered slot number with that
                        // slot's descriptor.
                        if let Some(handle) = crate::fd::dup_adopted_fd(stamped as u32) {
                            let keep = stamped as u32 == fd
                                || (!fd_delivery_at_stamped
                                    && delivered_slots.contains(&(stamped as u32)));
                            if !keep {
                                spent_carriers.insert(stamped);
                            }
                            return handle;
                        }
                    } else if !delivered_slots.contains(&(stamped as u32)) {
                        // rubash#4045: the pin landed — `adopted`
                        // restores the slot and the carrier left at
                        // `stamped` is spent staging: the same
                        // retire-after-pin contract the external
                        // child's pin_ambient_fds_and_close_carriers
                        // applies, run here because a rubash child's
                        // pin pass keeps the carrier open as the
                        // adopted.is_none() fallback.
                        spent_carriers.insert(stamped);
                    }
                }
                adopted.unwrap_or(stamped)
            };
            let read_rc = read_h.map(|handle| {
                let handle = restore_handle(handle);
                Rc::new(FileFd {
                    handle,
                    closed: std::cell::Cell::new(false),
                    adopted: false,
                    path: path.clone(),
                    // rubash#4211: a delivered /dev/tcp|udp endpoint
                    // restores as a SOCKET — mark it so close/dup take
                    // the Winsock primitives.
                    is_socket: crate::fd::is_socket_handle(handle),
                })
            });
            let write_rc = match write_h {
                Some(handle) => match &read_rc {
                    // Same stamped value: parent's read/write endpoints
                    // shared one open file description — keep it shared.
                    Some(rc) if read_h == Some(handle) => Some(rc.clone()),
                    _ => {
                        let handle = restore_handle(handle);
                        Some(Rc::new(FileFd {
                            handle,
                            closed: std::cell::Cell::new(false),
                            adopted: false,
                            path: path.clone(),
                            is_socket: crate::fd::is_socket_handle(handle),
                        }))
                    }
                },
                None => None,
            };
            #[cfg(unix)]
            {
                if let Some(rc) = &read_rc {
                    restored_transport_handles.insert(rc.handle);
                }
                if let Some(rc) = &write_rc {
                    restored_transport_handles.insert(rc.handle);
                }
            }
            // rubash#3655: when both arms restore, they are ONE
            // description — a single open_readwrite install, or the
            // output restore would retire the read arm (dup2
            // wholesale). Either arm alone keeps its
            // single-direction install.
            match (read_rc, write_rc) {
                (Some(read), Some(write)) => {
                    executor.fd_table.open_readwrite(
                        fd,
                        FdReadEndpoint::File(read),
                        FdWriteEndpoint::File(write),
                        false,
                    );
                }
                (Some(rc), None) => {
                    executor
                        .fd_table
                        .open_input(fd, FdReadEndpoint::File(rc), false);
                }
                (None, Some(rc)) => {
                    executor
                        .fd_table
                        .open_output(fd, FdWriteEndpoint::File(rc), false);
                }
                (None, None) => {}
            }
        }
        // rubash#4045: the carriers the restore consumed are spent —
        // each is a spawner-side duplicate whose role ended when the
        // table installed its own CLOEXEC copy (the
        // pin_ambient_fds_and_close_carriers contract, applied to
        // deliveries that arrive at their staging number rather than
        // at their slot). Retire them now, before the
        // process-inherited adoption below reclaims their numbers as
        // user slots and before any spawn can inherit the raw
        // non-CLOEXEC descriptors.
        #[cfg(unix)]
        for carrier in spent_carriers {
            if !restored_transport_handles.contains(&carrier) {
                crate::fd::close_handle(carrier);
            }
        }
        // rubash#1557: adopt whatever descriptors the process itself
        // inherited open (CI log channels, socket activation, a parent
        // shell's `3>file`) that the respawn channel did not claim.
        //
        // rubash#4045 narrows that rule for a validated internal
        // respawn rather than abolishing it. GNU's forked child holds
        // exactly the parent's descriptor table
        // (execute_cmd.c:1576 execute_in_subshell); in rubash that
        // table is the serialized __RUBASH_FD_* delivery. Therefore an
        // unclaimed descriptor is ignorable ONLY when the coverage set
        // (delivered slot numbers plus stamped carrier numbers) accounts
        // for every still-live birth descriptor. When a face is not
        // covered — the ambient/nested-body fallback shapes pinned by
        // rubash#3560/#2305 — adoption stays enabled so the descriptor
        // is not silently severed.
        //
        // Two birth entries are transport plumbing rather than coverage
        // gaps: the already-consumed proof fd, and unstamped aliases of
        // stdin/stdout/stderr minted by spawn/stdio plumbing. GNU's
        // fork never mints such aliases (execute_cmd.c:1576), while
        // shell-owned save descriptors are CLOEXEC implementation detail
        // (redir.c:1296 add_undo_redirect). Close those aliases and do
        // not let them force adoption. Any OTHER uncovered live
        // descriptor keeps the #1557 fallback.
        #[cfg(unix)]
        let adopt_unclaimed_process_fds = if !internal_respawn {
            true
        } else {
            let mut covered = delivered_slots.clone();
            covered.extend(stamped_carrier_numbers.iter().copied());
            let stdio_identities: std::collections::BTreeSet<(u64, u64)> =
                (0u32..=2).filter_map(fd_device_inode).collect();
            let mut stdio_aliases = Vec::new();
            let mut has_uncovered_face = false;
            for (fd, _, _) in &inherited_fds_snapshot {
                if covered.contains(fd)
                    || Some(*fd) == respawn_proof_fd
                    || crate::fd::fd_directions(*fd).is_none()
                {
                    continue;
                }
                if fd_device_inode(*fd).is_some_and(|identity| stdio_identities.contains(&identity))
                {
                    stdio_aliases.push(*fd);
                    continue;
                }
                has_uncovered_face = true;
            }
            // Retire the aliases only when they are the last residue:
            // with any other coverage gap the #1557 fallback below must
            // see the birth set intact.
            if !has_uncovered_face {
                for fd in stdio_aliases {
                    crate::fd::close_handle(fd as crate::fd::HANDLE);
                }
            }
            !has_uncovered_face
        };
        #[cfg(not(unix))]
        let adopt_unclaimed_process_fds = !internal_respawn;
        executor
            .fd_table
            .register_inherited_process_fds(&inherited_fds_snapshot, adopt_unclaimed_process_fds);
        executor
    }

    /// Finalizes an env_vars map into a fresh shell's variable environment:
    /// managed variables, attribute marks, option replay, and id/host
    /// defaults. GNU reference: variables.c:511-526
    /// (initialize_shell_variables) plus shell.c:1974-1986
    /// (initialize_shell_options SHELLOPTS/BASHOPTS replay).
    ///
    /// Shared by `Executor::new` (real process start) and the in-process
    /// `${THIS_SH} ./x.sub` child path (executor/external_finish.rs
    /// execute_direct_shell_script), so in-process children get the same
    /// managed variables and attribute marks a spawned rubash.exe would.
    /// Callers must provide env_vars that already contains only the env a
    /// fresh shell inherits (exported names, BASH_FUNC_* payloads, and the
    /// required Windows host vars).
    pub(in crate::executor) fn initialize_fresh_shell_env_vars(
        env_vars: &mut crate::shell::var_table::VarTable,
        cwd: &std::path::Path,
        // rubash#2058: true for a validated internal respawn — a fork
        // is not a new shell, so SHLVL keeps the parent's value
        // instead of taking the startup increment.
        keep_shlvl: bool,
        // rubash#2212: true only for the standalone shell process's
        // own birth (Executor::new_process_exit via main) — its
        // environment import follows GNU wholesale (see
        // env_helpers::is_process_startup_export_candidate).
        // In-process children and embedded executors keep the
        // anti-leak heuristic: their "environment" is a parent
        // session's serialization or a shared host process env.
        process_startup: bool,
    ) -> String {
        // variables.c:1850 (initialize_dynamic_variables)
        // INIT_DYNAMIC_VAR("BASH_ARGV0", NULL, get_bash_argv0, ...)
        // rebinds the imported cell valueless — the imported
        // att_exported survives on the attributes — and get_bash_argv0
        // materializes dollar_vars[0] on each read. The env entry
        // therefore dies like GNU's NULL cell; the -x mark is
        // re-applied below when the name was imported (rubash#3534).
        // A validated respawn (keep_shlvl) keeps the transported cell:
        // GNU's fork copies the variable table, materialized values
        // included (execute_cmd.c execute_in_subshell).
        let bash_argv0_imported = !keep_shlvl && env_vars.remove("BASH_ARGV0").is_some();
        // BASH_EXECUTION_STRING is bound only while a -c string
        // executes (variables.c:638): an imported cell survives a
        // script-mode shell untouched, and the -c bind replaces it
        // through the ordinary bind path either way.
        // GNU variables.c:907 set_pwd: an imported $PWD that is
        // absolute and names the current directory (same_file with
        // ".") is ADOPTED as the shell's logical cwd,
        // the_current_working_directory, canonicalized by sh_canonpath
        // — and the $PWD variable keeps its imported spelling in
        // non-POSIX mode. Only a value naming ANOTHER directory (or no
        // directory) is replaced: WSL interop forwards the Windows
        // session's PWD (e.g. D:/repo/rubash) rather than the WSL
        // shell's actual CWD, and trusting THAT value desynchronized
        // cd/OLDPWD (`cd $OLDPWD` in assoc.tests landed in the wrong
        // directory). The unconditional overwrite also discarded a
        // VALID inherited logical PWD — a child shell born in a
        // symlinked directory reset its logical cwd to the physical
        // path (rubash#2799). G-02: the "real CWD" is the caller's
        // session cwd field, passed in (at process birth it is the
        // process cwd; for an in-process fresh shell it is the parent
        // session's cwd). The adopted-or-physical logical cwd is this
        // function's return value; the caller stores it in
        // ShellState::logical_cwd.
        //
        // rubash#3268 (e): an empty cwd is the unknown birth state
        // (the birth getcwd failed). GNU does not rebind PWD there:
        // set_pwd calls get_working_directory("shell-init"), which
        // fails WITHOUT binding the variable (variables.c:907), so an
        // imported PWD keeps its stale value and an absent one stays
        // unbound; no logical value is adopted either — the readers
        // gate on the empty field itself.
        // rubash#3347: a validated internal respawn (keep_shlvl) is
        // GNU's forked child — its tcwd is the spawner's logical cwd,
        // carried in the fork-context stamp (LOGICAL_CWD_TRANSPORT),
        // not re-derived from the exported $PWD. Adopt the transported
        // value verbatim once it still names this session's cwd (the
        // same_file judgment variables.c:907 set_pwd applies, in the
        // runtime form logical_value_names_cwd); any other value —
        // stale, foreign, or naming another directory — falls through
        // to the $PWD adoption below. A fresh shell (keep_shlvl false:
        // explicit `-c`, script file, top-level) is a fresh exec in
        // GNU too and keeps adopting from $PWD. The key itself is
        // stripped by the FORK_TRANSPORT_KEYS sweep in Executor::new,
        // so it never surfaces as a shell variable.
        let transported_logical_cwd = if keep_shlvl {
            env_vars
                .get(crate::executor::compound_exec::LOGICAL_CWD_TRANSPORT)
                .cloned()
                .filter(|value| {
                    !value.is_empty()
                        && crate::builtins::pwd::logical_value_names_cwd(value, cwd, env_vars)
                })
        } else {
            None
        };
        // rubash#3570: the `\`→`/` rewrite is a Windows path-form
        // normalization — on Unix a backslash is an ordinary filename byte
        // (general.h:264-270 ABSPATH), and GNU set_pwd (variables.c:907)
        // binds the get_working_directory spelling verbatim, so a physical
        // cwd named `dir\name` must NOT become the nonexistent `dir/name`.
        #[cfg(windows)]
        let physical_pwd = shell_pwd_display(&cwd.to_string_lossy().replace('\\', "/"));
        #[cfg(not(windows))]
        let physical_pwd = shell_pwd_display(cwd.to_string_lossy().as_ref());
        let startup_logical_cwd = if cwd.as_os_str().is_empty() {
            String::new()
        } else if let Some(logical) = transported_logical_cwd {
            logical
        } else {
            match crate::builtins::pwd::adopted_logical_pwd(env_vars, cwd) {
                Some(logical) => logical,
                None => {
                    env_vars.insert("PWD".to_string(), physical_pwd.clone());
                    physical_pwd
                }
            }
        };
        // Windows-only: suites write $TMPDIR/$HOME into generated scripts
        // unquoted (posix2.tests conftest2: `$TMPDIR/conftest2 "$@"`; exp.tests
        // `${x#$HOME}`), and an inherited Windows backslash path is escape
        // syntax to the shell reader (`D:\repo` corrupts to `D:repo`). Windows
        // filesystem APIs accept forward slashes, so normalize to the
        // shell-safe form. Unix never rewrites inherited values: `\` is a
        // legal filename byte there and GNU bash imports the environment
        // verbatim (variables.c initialize_shell_variables) — a HOME of
        // /home/a\b must survive as-is.
        #[cfg(windows)]
        for name in ["TMPDIR", "HOME"] {
            if let Some(value) = env_vars.get_mut(name) {
                if value.contains('\\') {
                    *value = value.replace('\\', "/");
                }
            }
        }
        // Whether SHELL/PATH arrived with the environment: the fabricated
        // fallbacks below are bound WITHOUT att_exported in GNU (a
        // passwd-derived SHELL and the set_if_not PATH default are plain
        // shell variables; `env -i` export -p lists neither), so any name
        // fabricated here must be unmarked again after
        // mark_initial_exported_vars sweeps the table (rubash#1325).
        let shell_inherited = env_vars.contains_key("SHELL");
        env_vars
            .entry("SHELL".to_string())
            .or_insert_with(login_shell_value);
        // GNU variables.c:550 initialize_shell_variables:
        // set_if_not("PATH", DEFAULT_PATH_VALUE) with config-top.h:60-61
        // DEFAULT_PATH_VALUE "/usr/local/bin:/usr/local/sbin:/usr/bin:
        // /usr/sbin:/bin:/sbin:." — a shell started with no PATH in its
        // environment (env -i) still resolves the standard utilities; a
        // PATH that is present but empty is imported verbatim (rubash#1129).
        #[cfg(unix)]
        let path_inherited = env_vars.contains_key("PATH");
        #[cfg(unix)]
        env_vars.entry("PATH".to_string()).or_insert_with(|| {
            "/usr/local/bin:/usr/local/sbin:/usr/bin:/usr/sbin:/bin:/sbin:.".to_string()
        });
        // Whether THIS_SH arrived with the environment: like the
        // SHELL/PATH fallbacks above, a value fabricated here is a
        // shell-internal convenience (the shell-under-test pointer for
        // ${THIS_SH} recursion), not a GNU shell variable — GNU has no
        // THIS_SH at all — so a fabricated one must NOT carry the export
        // mark into child environments (rubash#1806). An inherited
        // THIS_SH keeps its imported mark, as any imported variable does.
        let this_sh_inherited = env_vars.contains_key("THIS_SH");
        // GNU test scripts use ${THIS_SH} to invoke the shell under test
        // (e.g. `${THIS_SH} -c '...'`). Rubash is always the shell under
        // test, so the auto-detected executable path must OVERRIDE any
        // inherited value: the winuxsh wrapper exports THIS_SH pointing at
        // its own shim in the Windows environment, and WSL interop feeds
        // that Windows value to every rubash.exe spawned from the test
        // harness - keeping it would silently run test children under the
        // old shim instead of rubash (found via func.tests: func5 children
        // executed niu.exe semantics and truncated the family output).
        // Exception: a suite that copies THIS_SH to an `sh`-named file
        // (`cp ${THIS_SH} $TMPDIR/sh`; posixexp.tests) relies on the argv[0]
        // basename to select posix mode for child invocations. Keeping the
        // inherited name preserves that signal — the copy is still the
        // rubash binary, and a nonexistent target keeps the auto-detected
        // path so a stale winuxsh export cannot hijack children. The same
        // applies to a `bash`-named wrapper a harness installs so test
        // scripts see the GNU-conventional shell name in ${THIS_SH##*/}
        // (type.tests expects `bash`, not the product binary name).
        let inherited_sh = env_vars.get("THIS_SH").is_some_and(|value| {
            let basename = value.rsplit(['/', '\\']).next().unwrap_or(value.as_str());
            let stem = basename.strip_suffix(".exe").unwrap_or(basename);
            (stem.eq_ignore_ascii_case("sh") || stem.eq_ignore_ascii_case("bash"))
                && crate::executor::path::shell_path_to_windows(value, env_vars).is_file()
        });
        if !inherited_sh {
            env_vars.insert(
                "THIS_SH".to_string(),
                std::env::current_exe()
                    .map(|path| path.to_string_lossy().replace('\\', "/").to_string())
                    .unwrap_or_else(|_| "rubash".to_string()),
            );
        }
        // GNU variables.c:952-963 initialize_shell_variables: an imported
        // OLDPWD is kept only when it names a directory
        // (OLDPWD_CHECK_DIRECTORY, config-top.h:183); otherwise Bash binds a
        // dummy invisible variable, which is why `cd -` then reports
        // "OLDPWD not set". The directory check runs in the shell path
        // namespace, so a WSL-style /mnt/d/... value counts when its
        // Windows translation exists.
        let keep_oldpwd = env_vars.get("OLDPWD").is_some_and(|value| {
            !value.is_empty()
                && crate::executor::path::shell_path_to_windows(value, env_vars).is_dir()
        });
        if !keep_oldpwd {
            env_vars.remove("OLDPWD");
            // Word expansion falls back to the live process environment
            // when a name is absent from env_vars, so clear it there too or
            // `$OLDPWD` would still expand to the rejected value.
            remove_session_env("OLDPWD");
        }
        // rubash#2058: see the keep_shlvl parameter.
        if !keep_shlvl {
            initialize_shell_level(env_vars);
            mark_initial_exported_vars(env_vars, process_startup);
            mark_env_name(env_vars, EXPORTED_VARS, "OLDPWD");
            // Undo the export mark for the SHELL/PATH fallbacks
            // fabricated above (see the note at the SHELL bind): GNU
            // binds both without att_exported, so `env -i` shells must
            // not export them (rubash#1325). Inherited values keep
            // their imported mark.
            if !shell_inherited {
                unmark_env_name(env_vars, EXPORTED_VARS, "SHELL");
            }
            #[cfg(unix)]
            if !path_inherited {
                unmark_env_name(env_vars, EXPORTED_VARS, "PATH");
            }
            if !this_sh_inherited {
                unmark_env_name(env_vars, EXPORTED_VARS, "THIS_SH");
            }
            // rubash#3534 — GNU initialize_dynamic_variables
            // (variables.c:1844-1878): each scalar INIT_DYNAMIC_VAR
            // rebinds its name to a NULL cell with the getter
            // installed — the imported VALUE dies at the rebind while
            // the imported att_exported survives on the attributes.
            // A kept env entry would let the stale value shadow reads
            // GNU answers from the getter (imported RANDOM=1 must not
            // fix the stream) and would emit the stale value into
            // child environments where GNU emits nothing until the
            // cell materializes. The export mark applied above stands.
            for name in [
                "RANDOM",
                "SRANDOM",
                "LINENO",
                "BASHPID",
                "BASH_COMMAND",
                "BASH_SUBSHELL",
                "EPOCHSECONDS",
                "EPOCHREALTIME",
                "BASH_MONOSECONDS",
                "HISTCMD",
            ] {
                env_vars.remove(name);
            }
            // init_seconds_var (variables.c:1350-1361) is the one
            // exception: the imported value is rebound into the cell
            // AND seeds the offset (seconds_value_assigned =
            // valid_number(value)), so $SECONDS starts counting from
            // the imported base — keep the cell and record the offset
            // under its own key. The offset stays OUT of
            // __RUBASH_SHELL_START_EPOCH: shell.c:470 sets
            // shell_start_time at startup and printf %T -2 reads it
            // directly (printf.def:626-627), so folding the offset
            // into the epoch shifted %T -2 by -offset (rubash#4059).
            // Every SECONDS reader computes now - epoch + offset, so
            // the pair (true epoch, imported offset) reproduces the
            // imported base exactly, and the assignment arms (which
            // read the same epoch when they install the offset key
            // themselves) stay self-consistent. A raw
            // __RUBASH_SECONDS_OFFSET riding a fresh shell's birth
            // environment without SECONDS is foreign state, not an
            // import, and is dropped; continuity across the respawn
            // boundary rides the keep_shlvl transport, which skips
            // this whole block.
            if let Some(imported) = env_vars.get("SECONDS").cloned() {
                let offset = imported.trim().parse::<i64>().unwrap_or(0);
                env_vars.insert(SECONDS_OFFSET.to_string(), offset.to_string());
            } else {
                env_vars.remove(SECONDS_OFFSET);
            }
            // A foreign __RUBASH_SHELL_START_EPOCH in the birth
            // environment is likewise not an import: a fresh start
            // derives the epoch at the insert site below, and the key
            // is only ever read from the environment across the
            // validated keep_shlvl respawn transport.
            env_vars.remove(SHELL_START_EPOCH);
        }
        // keep_shlvl (a validated respawn) skips the whole export-set
        // recompute: GNU's forked child copies the variable table
        // verbatim (execute_cmd.c execute_in_subshell / make_child;
        // subst.c process_substitute), so the exported set is exactly
        // the parent's — already imported into the structured attrs
        // from the transported __RUBASH_EXPORTED_VARS list.
        // mark_initial_exported_vars would promote every serialized
        // env entry — including the parent's UNEXPORTED variables, which
        // ride the respawn env as the fork channel — to att_exported,
        // after which compose_child_environment emitted them into real
        // exec'd children as a snowballing leak (rubash#3049).
        // GNU variables.c initialize_shell_variables only imports TMPDIR from
        // the environment — it never invents a value (WSL probe: `env -i
        // bash -c 'echo ${TMPDIR-UNSET}'` prints UNSET), and a value it never
        // had is never exported either. The injection below is the Windows
        // fixture: suites write unquoted `$TMPDIR/...` paths and /tmp
        // resolution needs a backing directory, so keep the SHELL variable —
        // but it MUST be inserted after mark_initial_exported_vars so the
        // injected default never enters the exported set (unixwin/niubash#162):
        // an exported POSIX-form `/c/...` TMPDIR reaches every foreign child
        // (Bun-compiled opencode resolves TMPDIR ahead of TEMP/TMP, treats the
        // slash-drive value as a drive-relative path, and its bunfs `B:`
        // virtual-drive extraction fails -> dlopen falls back to
        // `B:/~BUN/root/...` -> ERROR_MOD_NOT_FOUND 126). An inherited TMPDIR
        // still is: the or_insert no-ops and the import-time export marking
        // stands.
        // The /var/tmp backing directory is NOT created here: GNU touches
        // $TMPDIR only when a scratch file is actually needed (rubash#328 —
        // an eager `var/tmp` subtree below every TMPDIR, including the
        // caller's cwd, was visible to `ls`/globs of untouched directories;
        // the mapping in path.rs now materializes it lazily on first
        // /var/tmp use).
        #[cfg(windows)]
        {
            env_vars.entry("TMPDIR".to_string()).or_insert_with(|| {
                // rubash#331: the injected TMPDIR default is a value WE
                // produce, so it renders in POSIX form (/d/...) like $PWD
                // — the doc's FFmpeg-TMPDIR corollary and the form clash
                // with $PWD both die here. path.rs resolves /d/ paths for
                // /tmp mapping, so the internal consumers are unaffected.
                shell_pwd_display(&safe_temp_dir_string().replace('\\', "/"))
            });
        }
        // GNU variables.c initialize_shell_variables: IFS is never
        // imported from the environment — a fresh shell always binds it
        // to the default " \t\n", discarding any inherited value (even an
        // empty one, which would disable field splitting entirely). This
        // initializer runs exactly at fresh-shell starts (process start
        // and the in-process child path), never for state-cloned
        // subshells, so an unconditional bind is the GNU shape
        // (rubash#1334).
        env_vars.insert("IFS".to_string(), " \t\n".to_string());
        // GNU variables.c initialize_shell_variables binds these defaults
        // for every fresh shell: OPTERR=1 unconditionally
        // (variables.c:612-613 bind_variable, getopts diagnostic default —
        // an imported value dies but the imported export mark survives,
        // rubash#3534), PS4="+ " unconditionally for euid==0 and only
        // when absent otherwise (variables.c:575-579, xtrace prefix),
        // and the compiled-in BASH_LOADABLES_PATH search list
        // (rubash#1075, rubash#1076). They are ordinary (non-exported)
        // variables, so introspection (`${OPTERR-unset}`, `declare -p
        // PS4`) sees them exactly like GNU.
        env_vars.insert("OPTERR".to_string(), "1".to_string());
        if real_euid() == 0 {
            env_vars.insert("PS4".to_string(), "+ ".to_string());
        } else {
            env_vars
                .entry("PS4".to_string())
                .or_insert_with(|| "+ ".to_string());
        }
        env_vars
            .entry("BASH_LOADABLES_PATH".to_string())
            .or_insert_with(|| {
                "/usr/local/lib/bash:/usr/lib/bash:/opt/local/lib/bash:/usr/pkg/lib/bash:/opt/pkg/lib/bash:."
                    .to_string()
            });
        // GNU shell.c/variables.c: at startup $_ falls back to the
        // absolute pathname of the shell itself when the environment did
        // not carry one (the invoking parent normally supplies it, and
        // env -i script runs showed the binary path) — rubash#1076.
        env_vars
            .entry("_".to_string())
            .or_insert_with(bash_path_value);
        // GNU bashline.c initializes COMP_WORDBREAKS at startup from
        // rl_basic_word_break_characters, so the variable is always set
        // (declare -p COMP_WORDBREAKS succeeds in a fresh shell) even
        // non-interactively (rubash#1086). variables.c:1878 binds the
        // INIT_DYNAMIC_VAR cell NULL unconditionally — an imported
        // value dies while its export mark survives (rubash#3534) —
        // and get_comp_wordbreaks materializes the compiled-in
        // default on first read, so store the default directly.
        env_vars.insert(
            "COMP_WORDBREAKS".to_string(),
            " \t\n\"'@><=;|&(:".to_string(),
        );
        // GNU binds COMP_WORDBREAKS with att_invisible: the variable
        // exists (`declare -p COMP_WORDBREAKS` succeeds) but print_var_list
        // (the `set` listing) skips invisible variables (rubash#1325).
        mark_env_name(env_vars, INVISIBLE_VARS, "COMP_WORDBREAKS");
        // BASH_ARGV0 carries att_invisible in GNU too (variables.c
        // table registration): the same two listing rules apply — the
        // `set` form skips it, and declaration listings render the
        // bare name (show_var_attributes) while a NAMED lookup still
        // prints its value (rubash#2973).
        mark_env_name(env_vars, INVISIBLE_VARS, "BASH_ARGV0");
        // GNU shell.c: a shell whose environment carries no TERM binds
        // TERM="dumb" (plain, unexported) instead of leaving it unset
        // (rubash#1325).
        env_vars
            .entry("TERM".to_string())
            .or_insert_with(|| "dumb".to_string());
        // GNU shell.c:470: shell_start_time is this shell's own
        // start on a fresh start; a validated respawn (keep_shlvl) is
        // a fork, whose shell_start_time is the parent's — the
        // transported value stands (or_insert). Fresh starts removed
        // any foreign copy above, so or_insert cannot adopt one
        // (rubash#4059).
        env_vars
            .entry(SHELL_START_EPOCH.to_string())
            .or_insert_with(|| current_epoch_seconds().to_string());
        // GNU shell.c:1974-1986 (shell_initialize -> initialize_shell_options
        // set.def:607-630 via parse_shellopts set.def:600-604, and
        // initialize_bashopts shopt.def): a non-privileged shell applies the
        // inherited $SHELLOPTS / $BASHOPTS ADDITIVELY - every colon-separated
        // name is turned on, while options absent from the value keep their
        // defaults. The rebuilds below overwrite the imported values, so the
        // inherited names must be applied first (invocation1.sub/2.sub child
        // inheritance).
        // The option imports below must consume the values the shell was
        // BORN with (GNU shell.c:1974-1986 applies the imported strings,
        // then rebuilds them). Snapshot both before any mutation:
        // set_shell_option / the compat sync REBUILD BASHOPTS (and
        // SHELLOPTS) into env_vars as a side effect, and reading the
        // rebuilt BASHOPTS back as if it were imported re-applies the
        // compatNN flags through the toggling path, whose
        // set_compatibility_level side effect rebinds an inherited
        // verbatim BASH_COMPAT="4.3" to "43" (audit B4-F09; GNU keeps
        // "4.3" — the rebind fires only for a genuinely imported
        // BASHOPTS carrying compatNN, shopt.def parse_bashopts).
        let imported_shellopts = env_vars.get("SHELLOPTS").cloned();
        let imported_bashopts = env_vars.get("BASHOPTS").cloned();
        // GNU variables.c:5820 + 6257 (sv_strict_posix in the special-var
        // table, run by initialize_shell_variables): an IMPORTED
        // POSIXLY_CORRECT — present with ANY value, even empty — turns
        // posix mode on at startup (rubash#1054). This must run before
        // the SHELLOPTS/BASHOPTS snapshots below so both list posix and
        // the posix_vars walk results.
        if env_vars.contains_key("POSIXLY_CORRECT") {
            crate::builtins::set::set_shell_option(env_vars, "posix", true);
        }
        //
        // GNU variables.c:5760 { "BASH_COMPAT", sv_shcompat }: an inherited
        // BASH_COMPAT already synced the compatNN flags at import time, but
        // VarTable imports the process environment verbatim — derive the
        // flags here instead (before the BASHOPTS loop, which may itself
        // carry compatNN names additively like initialize_bashopts'
        // parse_bashopts). The range diagnostic is a BIND-time report:
        // GNU emits it when initialize_shell_variables binds the imported
        // value, i.e. at a real process birth — so it is printed only on
        // the process_startup path; re-entered constructors (in-process
        // children whose parent session already reported the same value
        // at bind time) stay silent. The level/flags are still exact.
        if let Err(diagnostic) =
            crate::builtins::shopt::sync_compat_flags_from_bash_compat(env_vars)
        {
            if process_startup {
                let shell_name = std::env::args()
                    .next()
                    .filter(|arg| !arg.is_empty())
                    .unwrap_or_else(|| "bash".to_string());
                eprintln!("{shell_name}: {diagnostic}");
            }
        }
        if let Some(value) = imported_shellopts {
            for name in value.split(':').filter(|name| !name.is_empty()) {
                if crate::builtins::set::is_shell_option(name) {
                    crate::builtins::set::set_shell_option(env_vars, name, true);
                } else {
                    // GNU shell.c initialize_shell_options -> set.def
                    // parse_shellopts: an unknown inherited name is
                    // reported once at startup (`<shell>: line 0: <name>:
                    // invalid option name`) and startup continues
                    // (rubash#1246). The value is rebuilt sanitized below,
                    // so re-entered constructors (subshells) never repeat
                    // the report.
                    let shell_name = std::env::args()
                        .next()
                        .filter(|arg| !arg.is_empty())
                        .unwrap_or_else(|| "bash".to_string());
                    eprintln!("{shell_name}: line 0: {name}: invalid option name");
                }
            }
        }
        if let Some(value) = imported_bashopts {
            for name in value.split(':').filter(|name| !name.is_empty()) {
                if crate::builtins::shopt::is_supported_option(name) {
                    let _ = crate::builtins::shopt::set_option(env_vars, name, true);
                }
            }
        }
        let shelopts = crate::builtins::set::shellopts_value(env_vars);
        env_vars.insert("SHELLOPTS".to_string(), shelopts);
        mark_env_name(env_vars, READONLY_VARS, "SHELLOPTS");
        let bashopts = crate::builtins::shopt::bashopts_value(env_vars);
        env_vars.insert("BASHOPTS".to_string(), bashopts);
        mark_env_name(env_vars, READONLY_VARS, "BASHOPTS");
        // GNU variables.c:6291-6303 set_pipestatus_array does nothing
        // to a non-array cell — an imported scalar PIPESTATUS keeps
        // its value and its scalar shape (rubash#3534); only an absent
        // cell gets the array mark.
        if !env_vars.contains_key("PIPESTATUS") {
            mark_env_name(env_vars, ARRAY_VARS, "PIPESTATUS");
        }
        // variables.c:609-611: OPTIND is bound unconditionally to "1"
        // with att_integer — the imported value dies while the
        // imported att_exported survives (rubash#3534).
        env_vars.insert("OPTIND".to_string(), "1".to_string());
        // GNU variables.c creates OPTIND with att_integer (it prints as
        // `declare -i OPTIND="1"`), which is also why a getopts name bind
        // into OPTIND arith-evaluates (rubash#1270).
        mark_env_name(env_vars, INTEGER_VARS, "OPTIND");
        // OPTARG is bound by getopts at runtime only (builtins/
        // getopts.def) — an imported cell keeps its value and mark
        // (rubash#3534); nothing is bound here.
        env_vars.remove("__RUBASH_GETOPTS_OFFSET");
        // rubash#2586: the readonly-OPTIND shadow counter is the OFFSET
        // key's pair (temporary_assignments.rs drops both together on an
        // OPTIND bind). GNU's getopts scan state is the shell-internal
        // sh_optind (builtins/getopts.def), reset for a new shell — an
        // ambient shadow surviving fresh construction made getopts
        // resume a foreign parent's counter and replay consumed args.
        env_vars.remove("__RUBASH_GETOPTS_OPTIND");
        // variables.c:618-634 (initialize_shell_variables): BASH and
        // BASH_VERSION are bound unconditionally — the imported value
        // dies while the imported att_exported survives (rubash#3534).
        env_vars.insert("BASH_VERSION".to_string(), bash_version_value());
        env_vars.insert("BASH".to_string(), bash_path_value());
        // variables.c:1010-1033 make_vers_array: BASH_VERSINFO is
        // unbound and rebuilt as a readonly array — one of the two
        // managed names that also lose the imported att_exported
        // (PPID is the other, set_ppid).
        env_vars.remove("BASH_VERSINFO");
        store_indexed_array(env_vars, "BASH_VERSINFO", bash_versinfo_values());
        mark_env_name(env_vars, READONLY_VARS, "BASH_VERSINFO");
        unmark_env_name(env_vars, EXPORTED_VARS, "BASH_VERSINFO");
        // The cell-level half of that same adjudication is above (the
        // guarded defaults); this is its dynamic-face half. Keeping
        // the imported cell is not enough while the name still
        // resolves through the live dynamic machinery: declaration
        // views render the stack/owner-table state instead of the
        // cell, the stack read arms answer from the views, and
        // DIRSTACK materializes from the live stack — the imported
        // scalar was shadowed or overwritten on every face. Sever
        // the dynamic link for an imported name with the tree's
        // existing severance record, UNSET_DYNAMIC_VARS — the same
        // mark `unset` leaves behind (variables.c:3839: the name
        // loses its special meaning for the shell's lifetime). Every
        // dynamic face consults it: declaration views return None,
        // DIRSTACK defers via dirstack_shadowed, the
        // BASH_ALIASES/BASH_CMDS owner-table views fall through to
        // the plain binding. The ARRAY/ASSOC marks come off so the
        // surviving cell renders and reads as the scalar it is.
        // Fresh shells only: a validated respawn (keep_shlvl) is a
        // fork — its dynamic arrays are live state, not imports.
        if !keep_shlvl {
            for name in [
                "BASH_ALIASES",
                "BASH_ARGC",
                "BASH_ARGV",
                "BASH_CMDS",
                "BASH_LINENO",
                "BASH_SOURCE",
                "DIRSTACK",
                "FUNCNAME",
                // GROUPS has no stored seed below (its dynamic face is
                // the live group set), but an imported GROUPS cell is
                // the same GNU shape: init_dynamic_array_var returns
                // it unchanged, so the sever mark alone stands the
                // dynamic face down for it (rubash#4060).
                "GROUPS",
            ] {
                if env_vars.contains_key(name) {
                    mark_env_name(env_vars, UNSET_DYNAMIC_VARS, name);
                    unmark_env_name(env_vars, ARRAY_VARS, name);
                    unmark_env_name(env_vars, ASSOC_VARS, name);
                }
            }
        }
        // variables.c:1255-1277 init_dynamic_array_var /
        // init_dynamic_assoc_var and variables.c:1831 init_funcname_var
        // return an EXISTING variable unchanged — an imported scalar
        // cell for BASH_ARGC/BASH_ARGV/BASH_LINENO/BASH_SOURCE/
        // BASH_CMDS/BASH_ALIASES/DIRSTACK/FUNCNAME keeps its value,
        // its scalar shape, and the imported att_exported; the dynamic
        // array/assoc object is never installed (rubash#3534). Only
        // absent names get the fresh cells below.
        if !env_vars.contains_key("BASH_ARGC") {
            store_indexed_array(env_vars, "BASH_ARGC", Vec::new());
        }
        if !env_vars.contains_key("BASH_ARGV") {
            store_indexed_array(env_vars, "BASH_ARGV", Vec::new());
        }
        if !env_vars.contains_key("BASH_LINENO") {
            store_indexed_array(env_vars, "BASH_LINENO", vec!["0".to_string()]);
        }
        if !env_vars.contains_key("BASH_SOURCE") {
            store_indexed_array(env_vars, "BASH_SOURCE", Vec::new());
        }
        if !env_vars.contains_key("BASH_CMDS") {
            env_vars.insert("BASH_CMDS".to_string(), "()".to_string());
            mark_env_name(env_vars, ASSOC_VARS, "BASH_CMDS");
        }
        if !env_vars.contains_key("BASH_ALIASES") {
            env_vars.insert("BASH_ALIASES".to_string(), "()".to_string());
            mark_env_name(env_vars, ASSOC_VARS, "BASH_ALIASES");
        }
        // The stored DIRSTACK cell starts as an empty indexed array, not
        // scalar-empty: a bare `declare -a` listing prints the last
        // materialized cell (variables.c get_dirstack runs on named access
        // only), and GNU shows `declare -a DIRSTACK=()` there.
        if !env_vars.contains_key("DIRSTACK") {
            store_indexed_array(env_vars, "DIRSTACK", Vec::new());
        }
        if !env_vars.contains_key("FUNCNAME") {
            env_vars.insert("FUNCNAME".to_string(), String::new());
            mark_env_name(env_vars, ARRAY_VARS, "FUNCNAME");
        }
        env_vars
            .entry("HOSTTYPE".to_string())
            .or_insert_with(hosttype_value);
        env_vars
            .entry("HOSTNAME".to_string())
            .or_insert_with(hostname_value);
        env_vars
            .entry("OSTYPE".to_string())
            .or_insert_with(ostype_value);
        env_vars
            .entry("MACHTYPE".to_string())
            .or_insert_with(machtype_value);
        // variables.c:984-1008 uidset binds UID/EUID only when the
        // name is ABSENT — an imported cell keeps its scalar value and
        // the imported att_exported, and never gains readonly/integer
        // (rubash#3534). The fresh binds get V_INTEGER|V_READONLY
        // (`declare -p UID` reports -ir, rubash#1326).
        if !env_vars.contains_key("UID") {
            env_vars.insert("UID".to_string(), uid_value());
            mark_env_name(env_vars, READONLY_VARS, "UID");
            mark_env_name(env_vars, INTEGER_VARS, "UID");
        }
        if !env_vars.contains_key("EUID") {
            env_vars.insert("EUID".to_string(), euid_value());
            mark_env_name(env_vars, READONLY_VARS, "EUID");
            mark_env_name(env_vars, INTEGER_VARS, "EUID");
        }
        // variables.c:970-982 set_ppid: PPID is the ONE managed name
        // that always loses its imported att_exported (VUNSETATTR
        // before the forced readonly-integer rebind).
        // rubash#4446: an emulated-layer spawner stamps the
        // shell-observable parent pid under SPAWN_PPID_TRANSPORT_KEY;
        // adopt it only when the stamp's spawner field names our real
        // parent (spawn_ppid_from_transport) — GNU's fork tree makes the
        // child's getppid name the enclosing subshell fork, and the
        // in-process layer emulation must present the same observable —
        // and consume the key either way so it never surfaces as a
        // variable or rides into grandchildren.
        let spawn_ppid = env_vars
            .get(SPAWN_PPID_TRANSPORT_KEY)
            .and_then(|value| spawn_ppid_from_transport(value))
            .map(|pid| pid.to_string());
        env_vars.remove(SPAWN_PPID_TRANSPORT_KEY);
        env_vars.insert(
            "PPID".to_string(),
            spawn_ppid.unwrap_or_else(|| ppid_value()),
        );
        mark_env_name(env_vars, READONLY_VARS, "PPID");
        mark_env_name(env_vars, INTEGER_VARS, "PPID");
        unmark_env_name(env_vars, EXPORTED_VARS, "PPID");
        if bash_argv0_imported {
            mark_env_name(env_vars, EXPORTED_VARS, "BASH_ARGV0");
        }
        startup_logical_cwd
    }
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
