use super::*;

#[derive(Clone, Copy, Debug)]
pub(in crate::executor) struct TimeCommandMetrics {
    real: std::time::Duration,
    user: std::time::Duration,
    sys: std::time::Duration,
}

/// Start snapshot for a `time` measurement: wall clock plus the process
/// CPU counters. GNU execute_cmd.c print_time_info reports the deltas of
/// getrusage(RUSAGE_SELF) + getrusage(RUSAGE_CHILDREN) between the start
/// and end of the timed command; rubash used to leave user/sys at zero
/// unconditionally (rubash#1212).
#[derive(Clone, Copy, Debug)]
pub(in crate::executor) struct TimeCommandStart {
    instant: std::time::Instant,
    rusage: RusageCounters,
}

#[derive(Clone, Copy, Debug, Default)]
pub(in crate::executor) struct RusageCounters {
    user: std::time::Duration,
    sys: std::time::Duration,
}

#[cfg(unix)]
fn read_rusage(who: libc::c_int) -> (std::time::Duration, std::time::Duration) {
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    if unsafe { libc::getrusage(who, &mut usage) } != 0 {
        return (std::time::Duration::ZERO, std::time::Duration::ZERO);
    }
    let to_duration =
        |tv: libc::timeval| std::time::Duration::new(tv.tv_sec as u64, (tv.tv_usec as u32) * 1_000);
    (to_duration(usage.ru_utime), to_duration(usage.ru_stime))
}

#[cfg(unix)]
fn rusage_counters() -> RusageCounters {
    let (self_user, self_sys) = read_rusage(libc::RUSAGE_SELF);
    let (child_user, child_sys) = read_rusage(libc::RUSAGE_CHILDREN);
    RusageCounters {
        user: self_user + child_user,
        sys: self_sys + child_sys,
    }
}

/// Accumulated CPU of reaped external children (rubash#1776): GNU
/// getrusage(RUSAGE_CHILDREN) sums every waited child, but Windows has
/// no such counter — each child's times must be sampled from its
/// process handle before the executor closes it, so every reap site
/// calls note_reaped_child_cpu while the handle is still live and
/// rusage_counters adds the sum to the SELF half. The dedup key is
/// (pid, process creation time): a child observed at two reap points
/// (poll + formal wait) must count once, and a recycled pid must not
/// be mistaken for the earlier child. Process-wide by necessity — a
/// Windows process has one handle table, so sessions sharing a
/// process share this sum (same caveat class as the executor's other
/// process-global state; a per-Session split rides the 1.5.0
/// state-view work, not this fix). Lock poisoning is tolerated: the
/// accumulator is a sum, not guarded data.
#[cfg(windows)]
// nested aggregate named by its use sites; an alias would only restate it
#[allow(clippy::type_complexity)]
static REAPED_CHILDREN_CPU: std::sync::LazyLock<
    std::sync::Mutex<(std::collections::HashSet<(u32, u64)>, RusageCounters)>,
> = std::sync::LazyLock::new(|| {
    std::sync::Mutex::new((std::collections::HashSet::new(), RusageCounters::default()))
});

/// A reaped child that can still yield its live process handle to the
/// CHILDREN sampler below. std::process::Child and fd::SpawnedChild
/// differ only in how the handle is reached: SpawnedChild's Whitelisted
/// form holds a raw OwnedHandle, not a std Child, so demanding a Child
/// here made the two job_builtins reap sites uncompilable (E0308).
pub(in crate::executor) trait ReapedChildCpu {
    #[cfg_attr(not(windows), allow(dead_code))]
    fn reaped_pid(&self) -> u32;
    #[cfg(windows)]
    fn reaped_handle(&self) -> windows_sys::Win32::Foundation::HANDLE;
}

impl ReapedChildCpu for std::process::Child {
    fn reaped_pid(&self) -> u32 {
        self.id()
    }
    #[cfg(windows)]
    fn reaped_handle(&self) -> windows_sys::Win32::Foundation::HANDLE {
        use std::os::windows::io::AsRawHandle;
        self.as_raw_handle() as windows_sys::Win32::Foundation::HANDLE
    }
}

impl ReapedChildCpu for crate::fd::SpawnedChild {
    fn reaped_pid(&self) -> u32 {
        self.id()
    }
    #[cfg(windows)]
    fn reaped_handle(&self) -> windows_sys::Win32::Foundation::HANDLE {
        self.process_handle() as windows_sys::Win32::Foundation::HANDLE
    }
}

/// Sample one reaped child's CPU into the CHILDREN accumulator. Call
/// only at a reap point, while the child's handle is still live (after
/// try_wait/wait returns a status, before the child is dropped). On
/// non-Windows this is a no-op: getrusage(RUSAGE_CHILDREN) already
/// covers waited children there.
pub(in crate::executor) fn note_reaped_child_cpu<C: ReapedChildCpu>(child: &C) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::GetProcessTimes;
        let handle = child.reaped_handle();
        let mut creation: FILETIME = unsafe { std::mem::zeroed() };
        let mut exit: FILETIME = unsafe { std::mem::zeroed() };
        let mut kernel: FILETIME = unsafe { std::mem::zeroed() };
        let mut user: FILETIME = unsafe { std::mem::zeroed() };
        let ok =
            unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) };
        if ok == 0 {
            return;
        }
        let ticks = |ft: FILETIME| ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64;
        let key = (child.reaped_pid(), ticks(creation));
        let mut guard = REAPED_CHILDREN_CPU
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.0.insert(key) {
            guard.1.user += std::time::Duration::from_nanos(ticks(user).saturating_mul(100));
            guard.1.sys += std::time::Duration::from_nanos(ticks(kernel).saturating_mul(100));
        }
    }
    #[cfg(not(windows))]
    {
        let _ = child;
    }
}

/// The SELF counters on Windows: GetProcessTimes on the current
/// process — also where rubash's no-fork subshell and builtin work
/// lands, so it is the half that moves for in-process timed commands
/// (a pure builtin loop under `time` used to report user 0m0.000s
/// here).
#[cfg(windows)]
fn windows_self_counters() -> RusageCounters {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    fn ticks(ft: FILETIME) -> std::time::Duration {
        // FILETIME counts 100-nanosecond intervals since 1601.
        let raw = ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64;
        std::time::Duration::from_nanos(raw.saturating_mul(100))
    }

    let mut creation: FILETIME = unsafe { std::mem::zeroed() };
    let mut exit: FILETIME = unsafe { std::mem::zeroed() };
    let mut kernel: FILETIME = unsafe { std::mem::zeroed() };
    let mut user: FILETIME = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    };
    if ok == 0 {
        return RusageCounters::default();
    }
    RusageCounters {
        user: ticks(user),
        sys: ticks(kernel),
    }
}

#[cfg(windows)]
fn rusage_counters() -> RusageCounters {
    // Windows has no getrusage. The SELF half of GNU's SELF+CHILDREN
    // sum is windows_self_counters; the CHILDREN half is the reap-site
    // accumulator above (rubash#1776): external children sampled at
    // wait time. One known gap remains: a capture pipeline's last
    // member is consumed by wait_with_output, which closes its handle
    // before any sample point, so that member's CPU is still missing.
    let mut counters = windows_self_counters();
    let reaped = REAPED_CHILDREN_CPU
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    counters.user += reaped.1.user;
    counters.sys += reaped.1.sys;
    counters
}

/// Fork-face baseline for the `times` builtin (rubash#3387).
///
/// GNU forks every subshell / command-substitution / pipeline element
/// (builtins/times.def:65-84 reads getrusage(RUSAGE_SELF) in the
/// forked child, so the child sees its own near-zero clocks;
/// execute_cmd.c:1576 execute_in_subshell, subst.c:7143
/// command_substitute, subst.c:6362 process_substitute,
/// execute_cmd.c:2620 execute_pipeline). rubash runs those faces
/// in-process on the host's rusage, so `times` printed the host's
/// accumulated counters there. Each fork face therefore snapshots
/// the process's raw counters at entry; `process_times` reports the
/// current counters minus the innermost snapshot (saturating).
/// The `time` keyword is unaffected: it reads `rusage_counters()`
/// differentially and never goes through this stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TimesBaselineKind {
    /// `( )` flat region / in-place comsub fast path / fresh-shell
    /// child script — pushed by `ShellState::clone_for_child_save`,
    /// popped by `restore_flat_subshell` (or the direct-assignment
    /// restore in external_finish.rs) when the stack top is this
    /// boundary at the same depth.
    CloneBoundary,
    /// One `execute_pipeline_stage` call — the guard at its top
    /// pushes, its `Drop` pops. The lastpipe last element never
    /// comes through that funnel (execute_lastpipe_stage), so its
    /// `times` keeps the accumulated reading (execute_cmd.c:2758).
    PipelineStage,
    /// A `$( )` / `${ }` / `<( )` body running on a
    /// `command_substitution_executor` clone — the guard around the
    /// body execution pushes, its `Drop` pops.
    ComsubBody,
}

#[derive(Clone, Copy, Debug)]
struct TimesBaseline {
    kind: TimesBaselineKind,
    depth: usize,
    self_user: std::time::Duration,
    self_sys: std::time::Duration,
    child_user: std::time::Duration,
    child_sys: std::time::Duration,
}

thread_local! {
    static TIMES_BASELINES: RefCell<Vec<TimesBaseline>> = const { RefCell::new(Vec::new()) };
}

/// Snapshot the current raw counters as a fork-face baseline
/// (rubash#3387). `depth` is the `subshell_depth` the face was
/// entered from — the pop side matches on (kind, depth) so a
/// restore belonging to another boundary can never pop this entry.
pub(crate) fn push_times_baseline(kind: TimesBaselineKind, depth: usize) {
    let (self_user, self_sys, child_user, child_sys) = raw_process_times();
    TIMES_BASELINES.with(|stack| {
        stack.borrow_mut().push(TimesBaseline {
            kind,
            depth,
            self_user,
            self_sys,
            child_user,
            child_sys,
        });
    });
}

/// Pop the innermost baseline iff it is the named boundary at the
/// given depth; returns whether anything was popped. A mismatch
/// means the matching push never happened (or an inner face is
/// still live) — the stack is left untouched, so a stray restore
/// cannot eat an outer face's baseline.
pub(crate) fn pop_times_baseline_if(kind: TimesBaselineKind, depth: usize) -> bool {
    TIMES_BASELINES.with(|stack| {
        let mut stack = stack.borrow_mut();
        if stack
            .last()
            .is_some_and(|top| top.kind == kind && top.depth == depth)
        {
            stack.pop();
            true
        } else {
            false
        }
    })
}

/// RAII fork-face baseline (rubash#3387): pushes on creation, pops
/// on drop iff the stack top is still this entry (the same (kind,
/// depth) predicate as `pop_times_baseline_if`). The guard must
/// live exactly for the face's body — a guard that outlives its
/// face would keep subtracting after the parent resumes.
pub(crate) struct TimesBaselineGuard {
    kind: TimesBaselineKind,
    depth: usize,
}

impl TimesBaselineGuard {
    pub(crate) fn enter(kind: TimesBaselineKind, depth: usize) -> Self {
        push_times_baseline(kind, depth);
        Self { kind, depth }
    }
}

impl Drop for TimesBaselineGuard {
    fn drop(&mut self) {
        pop_times_baseline_if(self.kind, self.depth);
    }
}

/// The four counters the `times` builtin prints, kept SEPARATE
/// (rubash#2932): GNU builtins/times.def:65-88 calls
/// getrusage(RUSAGE_SELF) for the first line and
/// getrusage(RUSAGE_CHILDREN) for the second. Unlike rusage_counters
/// (the `time` keyword's merged SELF+CHILDREN sum), the halves must
/// not merge here. Returns (self_user, self_sys, child_user,
/// child_sys). On Windows the children half is the reap accumulator's
/// current sum — the same source rusage_counters merges in.
/// A live fork-face baseline (rubash#3387) is subtracted from each
/// half (saturating), so `times` inside a subshell, a command
/// substitution, or a pipeline element reads that face's own clocks.
pub(crate) fn process_times() -> (
    std::time::Duration,
    std::time::Duration,
    std::time::Duration,
    std::time::Duration,
) {
    let (self_user, self_sys, child_user, child_sys) = raw_process_times();
    let (base_self_user, base_self_sys, base_child_user, base_child_sys) =
        TIMES_BASELINES.with(|stack| match stack.borrow().last() {
            Some(top) => (top.self_user, top.self_sys, top.child_user, top.child_sys),
            None => (
                std::time::Duration::ZERO,
                std::time::Duration::ZERO,
                std::time::Duration::ZERO,
                std::time::Duration::ZERO,
            ),
        });
    (
        self_user.saturating_sub(base_self_user),
        self_sys.saturating_sub(base_self_sys),
        child_user.saturating_sub(base_child_user),
        child_sys.saturating_sub(base_child_sys),
    )
}

/// The process's current raw counters in `process_times` order
/// (self user/sys, children user/sys) — the snapshot source for the
/// fork-face baselines, factored out of `process_times` so the push
/// and the read cannot drift apart.
fn raw_process_times() -> (
    std::time::Duration,
    std::time::Duration,
    std::time::Duration,
    std::time::Duration,
) {
    #[cfg(unix)]
    {
        let (self_user, self_sys) = read_rusage(libc::RUSAGE_SELF);
        let (child_user, child_sys) = read_rusage(libc::RUSAGE_CHILDREN);
        (self_user, self_sys, child_user, child_sys)
    }
    #[cfg(windows)]
    {
        let self_counters = windows_self_counters();
        let reaped = REAPED_CHILDREN_CPU
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .1;
        (
            self_counters.user,
            self_counters.sys,
            reaped.user,
            reaped.sys,
        )
    }
    #[cfg(not(any(unix, windows)))]
    {
        Default::default()
    }
}

#[cfg(not(any(unix, windows)))]
fn rusage_counters() -> RusageCounters {
    RusageCounters::default()
}

impl TimeCommandMetrics {
    pub(in crate::executor) fn from_start(started: TimeCommandStart) -> Self {
        Self::from_start_until(started, std::time::Instant::now())
    }

    /// Metrics with the real interval ending at a CAPTURED instant
    /// instead of now (rubash#1528): GNU's waitchld stamps a job's
    /// timeval when the child is reaped, so a timed coproc's report
    /// shows the true lifetime even when the completion is only
    /// APPLIED at a later command boundary (a long foreground command
    /// in between must not inflate `real`). user/sys stay delta-based:
    /// RUSAGE_CHILDREN cannot be backdated, and the intervening
    /// commands' own children are the only over-attribution (their
    /// CPU is ~0 for the sleep-class commands this affects).
    pub(in crate::executor) fn from_start_until(
        started: TimeCommandStart,
        end: std::time::Instant,
    ) -> Self {
        let now = rusage_counters();
        Self {
            real: end.saturating_duration_since(started.instant),
            user: now.user.saturating_sub(started.rusage.user),
            sys: now.sys.saturating_sub(started.rusage.sys),
        }
    }
}

pub(in crate::executor) fn time_command_started() -> TimeCommandStart {
    TimeCommandStart {
        instant: std::time::Instant::now(),
        rusage: rusage_counters(),
    }
}

pub(in crate::executor) fn print_time<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    posix_format: bool,
    started: TimeCommandStart,
) {
    let metrics = TimeCommandMetrics::from_start(started);
    if let Some(report) = format_time_report(env_vars, posix_format, metrics) {
        eprintln!("{report}");
    }
}

/// The composed `time` report (no trailing newline), or None when the active
/// format produces nothing. An invalid TIMEFORMAT still reports its
/// diagnostic on the raw stderr — the caller never sees it.
pub(in crate::executor) fn format_time_report<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    posix_format: bool,
    metrics: TimeCommandMetrics,
) -> Option<String> {
    if posix_format {
        return Some(format!(
            "real {}\nuser {}\nsys {}",
            format_time_seconds(metrics.real, Some(2), false),
            format_time_seconds(metrics.user, Some(2), false),
            format_time_seconds(metrics.sys, Some(2), false),
        ));
    }

    // GNU execute_cmd.c:1245: without `time -p` the default format is
    // BASH_TIMEFORMAT — a leading blank line, tab separators and the
    // minute form (`\nreal\t%3lR\nuser\t%3lU\nsys\t%3lS`, with REAL
    // control characters in the value); only a set TIMEFORMAT
    // overrides it (print_time_info, execute_cmd.c:1552-1557).
    // POSIX_TIMEFORMAT (:1244) is exclusively the `time -p` format above.
    let format = env_vars
        .get("TIMEFORMAT")
        .map(String::as_str)
        .unwrap_or("\nreal\t%3lR\nuser\t%3lU\nsys\t%3lS");

    if format.is_empty() {
        return None;
    }

    match expand_time_format(format, metrics) {
        Ok(output) => Some(output),
        Err(invalid) => {
            eprintln!(
                "{}TIMEFORMAT: `{invalid}': invalid format character",
                crate::builtins::set::builtin_error_prefix(env_vars)
            );
            None
        }
    }
}

fn expand_time_format(format: &str, metrics: TimeCommandMetrics) -> Result<String, char> {
    let mut output = String::new();
    let mut chars = format.chars().peekable();

    // GNU print_formatted_time (execute_cmd.c:1346): only `%`
    // directives are special — every other byte, backslash included,
    // is copied verbatim (rubash#1939: `TIMEFORMAT='A\nB'` prints
    // the two characters `\` and `n`, not a newline).
    while let Some(ch) = chars.next() {
        match ch {
            '%' => expand_time_format_percent(&mut output, &mut chars, metrics)?,
            other => output.push(other),
        }
    }

    Ok(output)
}

fn expand_time_format_percent<I>(
    output: &mut String,
    chars: &mut std::iter::Peekable<I>,
    metrics: TimeCommandMetrics,
) -> Result<(), char>
where
    I: Iterator<Item = char>,
{
    let precision = if chars.peek().is_some_and(|ch| ch.is_ascii_digit()) {
        chars
            .next()
            .and_then(|ch| ch.to_digit(10))
            .map(|value| value as usize)
    } else {
        None
    };
    let long = chars.peek().is_some_and(|ch| *ch == 'l');
    if long {
        chars.next();
    }

    match chars.next() {
        Some('%') if precision.is_none() && !long => {
            output.push('%');
        }
        Some('%') => return Err('%'),
        Some('R') => output.push_str(&format_time_seconds(metrics.real, precision, long)),
        Some('U') => output.push_str(&format_time_seconds(metrics.user, precision, long)),
        Some('S') => output.push_str(&format_time_seconds(metrics.sys, precision, long)),
        Some('P') if precision.is_none() && !long => output.push_str(&format_cpu_percent(metrics)),
        Some('P') => return Err('P'),
        Some(other) => return Err(other),
        None => {
            output.push('%');
            return Ok(());
        }
    }

    Ok(())
}

fn format_time_seconds(
    duration: std::time::Duration,
    precision: Option<usize>,
    long: bool,
) -> String {
    let precision = precision.unwrap_or(3);
    let seconds = duration.as_secs_f64();
    if precision == 0 {
        if long {
            let minutes = (seconds / 60.0).floor() as u64;
            let remainder = (seconds - (minutes as f64 * 60.0)).round() as u64;
            return format!("{minutes}m{remainder}s");
        }
        return format!("{seconds:.0}");
    }

    if long {
        let minutes = (seconds / 60.0).floor() as u64;
        let remainder = seconds - (minutes as f64 * 60.0);
        format!("{minutes}m{remainder:.precision$}s")
    } else {
        format!("{seconds:.precision$}")
    }
}

fn format_cpu_percent(metrics: TimeCommandMetrics) -> String {
    let real = metrics.real.as_secs_f64();
    if real <= f64::EPSILON {
        return "0.00".to_string();
    }
    let cpu = metrics.user.as_secs_f64() + metrics.sys.as_secs_f64();
    format!("{:.2}", (cpu / real) * 100.0)
}
