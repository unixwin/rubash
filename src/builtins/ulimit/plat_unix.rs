use super::*;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// get_limit (ulimit.def:519-576): getrlimit for table resources, the
/// pipesize() special for `-p` (ulimit.def:681-713: pathconf, falling
/// back to PIPE_BUF).
///
/// rubash#3605: inside an in-process fork region (`virtualized`) the
/// effective limit is the env-cell overlay — a cell carries the
/// region's own `ulimit` sets; absent cells inherit the real rlimit
/// (the parent process's value, exactly like GNU's child).
pub(super) fn get<S: BuildHasher>(
    option: char,
    env_vars: &HashMap<String, String, S>,
    virtualized: bool,
) -> io::Result<(u64, u64)> {
    if option == 'p' {
        let configured = unsafe { libc::pathconf(c".".as_ptr(), libc::_PC_PIPE_BUF) };
        let pipe_buf: u64 = if configured >= 0 {
            configured as u64
        } else {
            4096
        };
        return Ok((pipe_buf, pipe_buf));
    }
    if virtualized {
        if let Some(cell) = env_vars.get(&key(option)) {
            return Ok(parse_limit_cell(cell));
        }
    }
    rlimit_get(resource(option))
}

/// set_limit (ulimit.def:578-638): `-p` has no settable limit
/// (EINVAL); everything else goes through setrlimit with the
/// non-root `unlimited` softening of ulimit.def:623-626.
///
/// rubash#3605: inside an in-process fork region (`virtualized`) the
/// requested pair is recorded in the env-cell overlay and only the
/// SOFT side reaches the kernel — a soft set is always restorable by
/// the region's apply_process_rlimits, while a hard drop below the
/// parent's value would be irreversible without CAP_SYS_RESOURCE and
/// would leak into the parent the way GNU's real child cannot leak
/// (builtins/ulimit.def set_limit -> setrlimit, ulimit.def:632). The
/// kernel still enforces the soft side for real opens, so an EMFILE
/// consumer sees the same errno as under GNU.
pub(super) fn set(
    option: char,
    newlim: u64,
    mode: u8,
    env_vars: &mut VarTable,
    virtualized: bool,
) -> io::Result<()> {
    if option == 'p' {
        return Err(io::Error::from_raw_os_error(libc::EINVAL));
    }
    if virtualized {
        let (cur_soft, cur_hard) = env_vars
            .get(&key(option))
            .map(|cell| parse_limit_cell(cell))
            .unwrap_or_else(|| rlimit_get(resource(option)).unwrap_or((0, 0)));
        let soft = if mode & LIMIT_SOFT != 0 {
            newlim
        } else {
            cur_soft
        };
        let hard = if mode & LIMIT_HARD != 0 {
            newlim
        } else {
            cur_hard
        };
        // The kernel's own pair check (setrlimit EINVAL): a
        // submitted soft above the effective hard fails, exactly
        // like the oracle.
        if soft > hard {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        // A hard raise an unprivileged GNU child could not perform
        // fails with its errno; the root case models as a pure cell
        // update (the kernel keeps the parent's higher value).
        if mode & LIMIT_HARD != 0 && newlim > cur_hard && unsafe { libc::geteuid() } != 0 {
            return Err(io::Error::from_raw_os_error(libc::EPERM));
        }
        env_vars.insert(key(option), format!("{soft}:{hard}"));
        if mode & LIMIT_SOFT != 0 {
            let res = resource(option);
            let mut limit: libc::rlimit = unsafe { std::mem::zeroed() };
            if unsafe { libc::getrlimit(res, &mut limit) } < 0 {
                return Err(io::Error::last_os_error());
            }
            limit.rlim_cur = newlim as libc::rlim_t;
            journal_prior(option);
            if unsafe { libc::setrlimit(res, &limit) } < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        return Ok(());
    }
    let res = resource(option);
    let mut limit: libc::rlimit = unsafe { std::mem::zeroed() };
    if unsafe { libc::getrlimit(res, &mut limit) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let val = if unsafe { libc::geteuid() } != 0
        && newlim == UNLIMITED
        && (mode & LIMIT_HARD) == 0
        && (limit.rlim_cur as u64) <= (limit.rlim_max as u64)
    {
        limit.rlim_max as u64
    } else {
        newlim
    };
    if mode & LIMIT_SOFT != 0 {
        limit.rlim_cur = to_rlim_t(val);
    }
    if mode & LIMIT_HARD != 0 {
        limit.rlim_max = to_rlim_t(val);
    }
    journal_prior(option);
    if unsafe { libc::setrlimit(res, &limit) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// glibc spells the resource selector `__rlimit_resource_t` (= c_uint);
/// musl and the OpenHarmony libc (target_os = "linux", target_env =
/// "musl"/"ohos") do not define that typedef at all and take a plain
/// c_int. Alias it once so all three libcs compile from one body.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
type RlimitResource = libc::__rlimit_resource_t;

#[cfg(all(target_os = "linux", not(target_env = "gnu")))]
type RlimitResource = libc::c_int;

#[cfg(target_os = "linux")]
fn resource(option: char) -> RlimitResource {
    match option {
        'R' => libc::RLIMIT_RTTIME,
        'c' => libc::RLIMIT_CORE,
        'd' => libc::RLIMIT_DATA,
        'e' => libc::RLIMIT_NICE,
        'f' => libc::RLIMIT_FSIZE,
        'i' => libc::RLIMIT_SIGPENDING,
        'l' => libc::RLIMIT_MEMLOCK,
        'm' => libc::RLIMIT_RSS,
        'n' => libc::RLIMIT_NOFILE,
        'q' => libc::RLIMIT_MSGQUEUE,
        'r' => libc::RLIMIT_RTPRIO,
        's' => libc::RLIMIT_STACK,
        't' => libc::RLIMIT_CPU,
        'u' => libc::RLIMIT_NPROC,
        'v' => libc::RLIMIT_AS,
        'x' => libc::RLIMIT_LOCKS,
        _ => libc::RLIMIT_FSIZE, // unreachable: parser only admits table letters
    }
}

#[cfg(target_os = "macos")]
fn resource(option: char) -> libc::c_int {
    match option {
        'c' => libc::RLIMIT_CORE,
        'd' => libc::RLIMIT_DATA,
        'f' => libc::RLIMIT_FSIZE,
        'l' => libc::RLIMIT_MEMLOCK,
        'm' => libc::RLIMIT_RSS,
        'n' => libc::RLIMIT_NOFILE,
        's' => libc::RLIMIT_STACK,
        't' => libc::RLIMIT_CPU,
        'u' => libc::RLIMIT_NPROC,
        'v' => libc::RLIMIT_AS,
        _ => libc::RLIMIT_FSIZE, // unreachable: parser only admits table letters
    }
}

#[cfg(all(unix, not(target_os = "linux"), not(target_os = "macos")))]
fn resource(option: char) -> libc::c_int {
    match option {
        'c' => libc::RLIMIT_CORE,
        'd' => libc::RLIMIT_DATA,
        'f' => libc::RLIMIT_FSIZE,
        'n' => libc::RLIMIT_NOFILE,
        's' => libc::RLIMIT_STACK,
        't' => libc::RLIMIT_CPU,
        'u' => libc::RLIMIT_NPROC,
        _ => libc::RLIMIT_FSIZE, // unreachable: parser only admits table letters
    }
}

#[cfg(target_os = "linux")]
fn rlimit_get(res: RlimitResource) -> io::Result<(u64, u64)> {
    let mut limit: libc::rlimit = unsafe { std::mem::zeroed() };
    if unsafe { libc::getrlimit(res, &mut limit) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((norm_in(limit.rlim_cur), norm_in(limit.rlim_max)))
}

/// The kernel's own infinity sentinel does not always equal the
/// internal UNLIMITED (u64::MAX): Darwin's RLIM_INFINITY is
/// (1<<63)-1, so a raw `rlim_cur == u64::MAX` comparison misses it
/// and printone (ulimit.def:754-777) renders `unlimited / factor`
/// as a giant number. Read: anything at or above the platform
/// infinity normalizes to UNLIMITED. Write (to_rlim_t): UNLIMITED
/// maps back to the platform infinity — passing u64::MAX to
/// Darwin's setrlimit counts as a hard-limit RAISE above the real
/// maximum and fails EPERM for a non-root `ulimit -f unlimited`
/// that GNU treats as a no-op.
// clippy::absurd_extreme_comparisons: on platforms where rlim_t is
// unsigned and RLIM_INFINITY is the type max the bound is vacuous,
// but the guard mirrors the signed-rlim_t contract shared with the
// Darwin port and must stay one shape.
// clippy::unnecessary_cast: the widening is load-bearing where
// rlim_t is 32-bit (bionic); linux clippy alone sees it as redundant.
#[allow(clippy::absurd_extreme_comparisons, clippy::unnecessary_cast)]
fn norm_in(value: libc::rlim_t) -> u64 {
    if value >= libc::RLIM_INFINITY {
        UNLIMITED
    } else {
        value as u64
    }
}

fn to_rlim_t(value: u64) -> libc::rlim_t {
    if value == UNLIMITED {
        libc::RLIM_INFINITY
    } else {
        value as libc::rlim_t
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn rlimit_get(res: libc::c_int) -> io::Result<(u64, u64)> {
    let mut limit: libc::rlimit = unsafe { std::mem::zeroed() };
    if unsafe { libc::getrlimit(res, &mut limit) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((norm_in(limit.rlim_cur), norm_in(limit.rlim_max)))
}

/// rubash#2636: the pre-`setrlimit` values this process has
/// overwritten, so a flat fork boundary can put them back. A
/// boundary only remembers the journal's length: every `$( )`,
/// `( )` and pipeline element opens one, and reading all sixteen
/// resources at each (plus re-setting all sixteen on the way out)
/// cost about a fifth of a `$(<file)`. Only the `ulimit` builtin
/// changes the shell's limits, and it records the old pair here
/// first.
struct Journal {
    /// (option letter, soft, hard) as they were before a set.
    prior: Vec<(char, u64, u64)>,
    /// No live boundary starts above this index, so one entry per
    /// resource past it is enough (bounds a `ulimit` loop).
    last_mark: usize,
}

static JOURNAL: Mutex<Journal> = Mutex::new(Journal {
    prior: Vec::new(),
    last_mark: 0,
});

fn journal() -> MutexGuard<'static, Journal> {
    JOURNAL.lock().unwrap_or_else(PoisonError::into_inner)
}

fn journal_prior(option: char) {
    let mut journal = journal();
    let live = journal.last_mark;
    if journal.prior[live..]
        .iter()
        .any(|&(recorded, ..)| recorded == option)
    {
        return;
    }
    if let Ok((soft, hard)) = rlimit_get(resource(option)) {
        journal.prior.push((option, soft, hard));
    }
}

/// Open a boundary: the journal position to rewind to.
pub(super) fn mark_rlimits() -> usize {
    let mut journal = journal();
    journal.last_mark = journal.prior.len();
    journal.last_mark
}

/// Put back every limit set since `mark`, each to its value at the
/// mark (the oldest entry wins).
pub(super) fn rewind_rlimits(mark: usize) {
    let mut journal = journal();
    if journal.prior.len() <= mark {
        return;
    }
    let mut oldest: Vec<(char, u64, u64)> = Vec::new();
    for entry in journal.prior.split_off(mark) {
        if !oldest.iter().any(|&(option, ..)| option == entry.0) {
            oldest.push(entry);
        }
    }
    journal.last_mark = mark;
    apply_rlimits(&oldest);
}

/// rubash#2636: put journalled limits back. Best effort per
/// resource: a pair whose HARD side the region lowered cannot be
/// raised back without CAP_SYS_RESOURCE (setrlimit EPERM), so on
/// a failed pair restore fall back to the soft side alone,
/// clamped to the hard limit currently in force — the parent
/// must never be left with a soft limit above its hard limit,
/// and a soft restore that IS permitted must not be skipped
/// just because the hard side is pinned.
fn apply_rlimits(snapshot: &[(char, u64, u64)]) {
    for &(option, soft, hard) in snapshot {
        let res = resource(option);
        let mut limit: libc::rlimit = unsafe { std::mem::zeroed() };
        limit.rlim_cur = to_rlim_t(soft);
        limit.rlim_max = to_rlim_t(hard);
        if unsafe { libc::setrlimit(res, &limit) } == 0 {
            continue;
        }
        if let Ok((_, current_hard)) = rlimit_get(res) {
            let mut fallback: libc::rlimit = unsafe { std::mem::zeroed() };
            fallback.rlim_cur = to_rlim_t(soft.min(current_hard));
            fallback.rlim_max = to_rlim_t(current_hard);
            unsafe {
                libc::setrlimit(res, &fallback);
            }
        }
    }
}

/// rubash#3219: the post-fork half of the emulated-limit spawn
/// application — put each recorded pair into THIS (child)
/// process. GNU needs no such step: a subshell there is a real
/// fork (execute_cmd.c make_child), so the region's setrlimit
/// pair is simply inherited by the child. The flat model's
/// region lives in this shared process, whose hard side never
/// moved, so the recorded pair is applied here, between fork
/// and exec. Best effort per resource and never a raise: a cell
/// hard above the real hard (the root pure-cell raise model in
/// set) clamps to the real hard, and the soft clamps to the
/// resulting hard, so the submitted pair is always kernel-valid.
/// Post-fork context: libc calls only, no allocation.
pub(super) fn apply_emulated_limits_in_child(pairs: &[(char, u64, u64)]) {
    for &(option, soft, hard) in pairs {
        if option == 'p' {
            continue;
        }
        let res = resource(option);
        let mut current: libc::rlimit = unsafe { std::mem::zeroed() };
        if unsafe { libc::getrlimit(res, &mut current) } < 0 {
            continue;
        }
        let current_hard = norm_in(current.rlim_max);
        let new_hard = hard.min(current_hard);
        let new_soft = soft.min(new_hard);
        let mut limit: libc::rlimit = unsafe { std::mem::zeroed() };
        limit.rlim_cur = to_rlim_t(new_soft);
        limit.rlim_max = to_rlim_t(new_hard);
        unsafe {
            libc::setrlimit(res, &limit);
        }
    }
}
