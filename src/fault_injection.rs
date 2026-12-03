//! Deterministic (seed-reproducible) fault-injection harness for testing
//! `rubash` resilience across four failure arms (rubash#2811):
//!
//! 1. Nth spawn failure, or every spawn of one named program (`ENOENT`,
//!    `EACCES`, `EAGAIN`)
//! 2. fd-table watermark / saturation (constrained `RLIMIT_NOFILE` soft limit)
//! 3. `EINTR` storm on read / wait syscall boundaries
//! 4. Write failure (`EPIPE`, `ENOSPC`, `EIO`)
//!
//! An injected failure is indistinguishable from the real one: every
//! [`FaultErrno`] that the host's error table can express is delivered as
//! a raw OS error (`ENOENT`/`EACCES`/... on Unix, the Win32 code
//! `crate::posix_errors` renders with the same strerror text on Windows),
//! so the engine's errno classification — `execute_cmd.c:6143`
//! `ENOENT ? EX_NOTFOUND : EX_NOEXEC`, the broken-pipe routing, the
//! `sh_chkwrite` wording — sees exactly what a failing syscall hands it.
//!
//! The differential corpus that pins these arms against GNU Bash 5.3.x
//! lives in `tests/fixtures/fault-injection/`; its plans are written in
//! the [`FaultPlan::parse_spec`] grammar.
//!
//! In production release builds (`not(any(test, debug_assertions))`), every
//! hook compiles to an `#[inline(always)]` no-op with zero runtime state or
//! branches.

#[cfg(any(test, debug_assertions))]
mod active {
    use std::cell::RefCell;
    use std::io;
    use std::path::Path;

    /// Deterministic SplitMix64 PRNG so every seed produces an identical
    /// fault schedule across platforms and Rust versions.
    #[derive(Debug, Clone)]
    pub struct SplitMix64 {
        state: u64,
    }

    impl SplitMix64 {
        pub fn new(seed: u64) -> Self {
            Self { state: seed }
        }

        pub fn next_u64(&mut self) -> u64 {
            self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.state;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }

        pub fn next_usize_range(&mut self, lo: usize, hi_inclusive: usize) -> usize {
            debug_assert!(lo <= hi_inclusive);
            let span = (hi_inclusive - lo) as u64 + 1;
            lo + (self.next_u64() % span) as usize
        }
    }

    /// Which of the 4 fault-injection arms a seeded plan targets.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum FaultArm {
        SpawnFailure,
        FdWatermark,
        EintrStorm,
        WriteFailure,
    }

    /// The POSIX errno an injected spawn or write failure carries.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum FaultErrno {
        /// `ENOENT`: execve of an executable whose loader is missing.
        Enoent,
        /// `EACCES`: the kernel refuses to exec the file.
        Eacces,
        /// `EAGAIN`: fork(2) out of process slots (`RLIMIT_NPROC`).
        Eagain,
        /// `ENOSPC`: quota / device full (`/dev/full`).
        Enospc,
        /// `EPIPE`: the reading end of the pipe is gone.
        Epipe,
        /// `EIO`: low-level I/O error.
        Eio,
    }

    impl FaultErrno {
        pub const ALL: [FaultErrno; 6] = [
            FaultErrno::Enoent,
            FaultErrno::Eacces,
            FaultErrno::Eagain,
            FaultErrno::Enospc,
            FaultErrno::Epipe,
            FaultErrno::Eio,
        ];

        /// The symbolic errno name (`ENOENT`, ...), as the plan grammar spells it.
        pub fn name(self) -> &'static str {
            match self {
                FaultErrno::Enoent => "ENOENT",
                FaultErrno::Eacces => "EACCES",
                FaultErrno::Eagain => "EAGAIN",
                FaultErrno::Enospc => "ENOSPC",
                FaultErrno::Epipe => "EPIPE",
                FaultErrno::Eio => "EIO",
            }
        }

        pub fn from_name(name: &str) -> Option<FaultErrno> {
            FaultErrno::ALL
                .into_iter()
                .find(|errno| errno.name().eq_ignore_ascii_case(name))
        }

        /// glibc `strerror` text for the errno.
        pub fn strerror(self) -> &'static str {
            match self {
                FaultErrno::Enoent => "No such file or directory",
                FaultErrno::Eacces => "Permission denied",
                FaultErrno::Eagain => "Resource temporarily unavailable",
                FaultErrno::Enospc => "No space left on device",
                FaultErrno::Epipe => "Broken pipe",
                FaultErrno::Eio => "Input/output error",
            }
        }

        fn kind(self) -> io::ErrorKind {
            match self {
                FaultErrno::Enoent => io::ErrorKind::NotFound,
                FaultErrno::Eacces => io::ErrorKind::PermissionDenied,
                FaultErrno::Eagain => io::ErrorKind::WouldBlock,
                FaultErrno::Epipe => io::ErrorKind::BrokenPipe,
                FaultErrno::Enospc | FaultErrno::Eio => io::ErrorKind::Other,
            }
        }

        /// The raw OS error code a real failure of this errno surfaces
        /// with on this host, when the host has one the engine's error
        /// table renders with the GNU strerror text.
        #[cfg(unix)]
        fn raw_os_code(self) -> Option<i32> {
            Some(match self {
                FaultErrno::Enoent => libc::ENOENT,
                FaultErrno::Eacces => libc::EACCES,
                FaultErrno::Eagain => libc::EAGAIN,
                FaultErrno::Enospc => libc::ENOSPC,
                FaultErrno::Epipe => libc::EPIPE,
                FaultErrno::Eio => libc::EIO,
            })
        }

        /// Win32 codes `crate::posix_errors::win32_message` maps to the
        /// same strerror text (ERROR_FILE_NOT_FOUND, ERROR_ACCESS_DENIED,
        /// ERROR_DISK_FULL, ERROR_NO_DATA). Windows has no fork-EAGAIN or
        /// EIO counterpart in that table, so those two keep a synthesized
        /// payload carrying the strerror text.
        #[cfg(windows)]
        fn raw_os_code(self) -> Option<i32> {
            match self {
                FaultErrno::Enoent => Some(2),
                FaultErrno::Eacces => Some(5),
                FaultErrno::Enospc => Some(112),
                FaultErrno::Epipe => Some(232),
                FaultErrno::Eagain | FaultErrno::Eio => None,
            }
        }

        #[cfg(not(any(unix, windows)))]
        fn raw_os_code(self) -> Option<i32> {
            None
        }

        pub fn to_io_error(self) -> io::Error {
            match self.raw_os_code() {
                Some(code) => io::Error::from_raw_os_error(code),
                None => io::Error::new(self.kind(), self.strerror()),
            }
        }
    }

    /// Configuration for a deterministic fault-injection run.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct FaultPlan {
        /// Arm 1: 1-based index, among the spawns the arm counts, of the
        /// spawn that fails (None with `spawn_fail_program` set = every
        /// counted spawn fails).
        pub spawn_fail_on: Option<usize>,
        /// Arm 1: count only spawns of this program — its file stem,
        /// ASCII case-insensitive (`noloader` matches `noloader.exe`).
        /// Pins a fault to one command independent of how many helper
        /// spawns the engine performs around it.
        pub spawn_fail_program: Option<String>,
        pub spawn_fail_errno: FaultErrno,

        /// Arm 2: simulated RLIMIT_NOFILE soft limit watermark (None = disabled).
        pub fd_watermark: Option<u32>,

        /// Arm 3: consecutive `EINTR` errors to inject per read/wait boundary,
        /// capped by `eintr_max_total` so every storm terminates deterministically.
        pub eintr_burst_per_op: usize,
        pub eintr_max_total: usize,

        /// Arm 4: 1-based write index that fails (None = disabled).
        pub write_fail_on: Option<usize>,
        pub write_fail_errno: FaultErrno,
        /// Optional fd filter (e.g. `Some(1)` so stderr diagnostics are spared).
        pub write_only_fd: Option<u32>,
    }

    impl Default for FaultPlan {
        fn default() -> Self {
            Self {
                spawn_fail_on: None,
                spawn_fail_program: None,
                spawn_fail_errno: FaultErrno::Enoent,
                fd_watermark: None,
                eintr_burst_per_op: 0,
                eintr_max_total: 0,
                write_fail_on: None,
                write_fail_errno: FaultErrno::Epipe,
                write_only_fd: None,
            }
        }
    }

    impl FaultPlan {
        /// Generate a deterministic plan for `arm` from `seed`.
        pub fn seeded(seed: u64, arm: FaultArm) -> Self {
            let mut rng = SplitMix64::new(seed);
            let mut plan = Self::default();
            match arm {
                FaultArm::SpawnFailure => {
                    plan.spawn_fail_on = Some(rng.next_usize_range(1, 3));
                    let kinds = [FaultErrno::Enoent, FaultErrno::Eacces, FaultErrno::Eagain];
                    plan.spawn_fail_errno = kinds[rng.next_usize_range(0, kinds.len() - 1)];
                }
                FaultArm::FdWatermark => {
                    let watermarks = [6u32, 10, 11, 12, 14];
                    let idx = rng.next_usize_range(0, watermarks.len() - 1);
                    plan.fd_watermark = Some(watermarks[idx]);
                }
                FaultArm::EintrStorm => {
                    plan.eintr_burst_per_op = rng.next_usize_range(2, 8);
                    plan.eintr_max_total = rng.next_usize_range(12, 48);
                }
                FaultArm::WriteFailure => {
                    plan.write_fail_on = Some(rng.next_usize_range(1, 2));
                    let kinds = [FaultErrno::Epipe, FaultErrno::Enospc, FaultErrno::Eio];
                    plan.write_fail_errno = kinds[rng.next_usize_range(0, kinds.len() - 1)];
                    plan.write_only_fd = Some(1);
                }
            }
            plan
        }

        /// Parse the differential corpus's plan grammar
        /// (`tests/fixtures/fault-injection/README.md`): whitespace-separated
        /// clauses, each one arm.
        ///
        /// ```text
        /// spawn:PROGRAM=ERRNO     every spawn of PROGRAM fails
        /// spawn@N=ERRNO           the Nth spawn fails
        /// fd=N                    RLIMIT_NOFILE soft-limit watermark N
        /// eintr=BURST/MAX         EINTR bursts per boundary, capped at MAX
        /// write@N=ERRNO           the Nth write fails
        /// write@N:FD=ERRNO        the Nth write to fd FD fails
        /// ```
        pub fn parse_spec(spec: &str) -> Result<FaultPlan, String> {
            fn number<T: std::str::FromStr>(text: &str, clause: &str) -> Result<T, String> {
                text.parse()
                    .map_err(|_| format!("bad number `{text}` in plan clause `{clause}`"))
            }
            fn errno(text: &str, clause: &str) -> Result<FaultErrno, String> {
                FaultErrno::from_name(text)
                    .ok_or_else(|| format!("unknown errno `{text}` in plan clause `{clause}`"))
            }
            let mut plan = FaultPlan::default();
            let mut clauses = 0usize;
            for clause in spec.split_whitespace() {
                clauses += 1;
                let (lhs, rhs) = clause
                    .split_once('=')
                    .ok_or_else(|| format!("plan clause `{clause}` has no `=`"))?;
                if let Some(target) = lhs.strip_prefix("spawn") {
                    plan.spawn_fail_errno = errno(rhs, clause)?;
                    if let Some(program) = target.strip_prefix(':') {
                        if program.is_empty() {
                            return Err(format!("empty program in plan clause `{clause}`"));
                        }
                        plan.spawn_fail_program = Some(program.to_string());
                    } else if let Some(index) = target.strip_prefix('@') {
                        plan.spawn_fail_on = Some(number(index, clause)?);
                    } else {
                        return Err(format!("spawn clause `{clause}` needs `:PROGRAM` or `@N`"));
                    }
                } else if lhs == "fd" {
                    plan.fd_watermark = Some(number(rhs, clause)?);
                } else if lhs == "eintr" {
                    let (burst, max) = rhs
                        .split_once('/')
                        .ok_or_else(|| format!("eintr clause `{clause}` needs BURST/MAX"))?;
                    plan.eintr_burst_per_op = number(burst, clause)?;
                    plan.eintr_max_total = number(max, clause)?;
                } else if let Some(target) = lhs.strip_prefix("write@") {
                    let (index, fd) = match target.split_once(':') {
                        Some((index, fd)) => (index, Some(number(fd, clause)?)),
                        None => (target, None),
                    };
                    plan.write_fail_on = Some(number(index, clause)?);
                    plan.write_only_fd = fd;
                    plan.write_fail_errno = errno(rhs, clause)?;
                } else {
                    return Err(format!("unknown plan clause `{clause}`"));
                }
            }
            if clauses == 0 {
                return Err("empty fault plan".to_string());
            }
            Ok(plan)
        }
    }

    /// Recorded fault-injection telemetry for determinism assertions.
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct FaultTrace {
        /// Every spawn the engine attempted while the plan was installed.
        pub spawn_calls: usize,
        /// The spawns the arm counted (all of them, or the named program's).
        pub spawn_matches: usize,
        pub spawn_faults: usize,
        pub fd_limit_queries: usize,
        pub fd_limit_clamps: usize,
        pub eintr_read_injections: usize,
        pub eintr_wait_injections: usize,
        pub write_calls: usize,
        pub write_faults: usize,
        pub events: Vec<String>,
    }

    #[derive(Debug, Default)]
    struct InjectorState {
        plan: Option<FaultPlan>,
        trace: FaultTrace,
        eintr_burst_remaining: usize,
    }

    impl InjectorState {
        fn with_plan(plan: FaultPlan) -> Self {
            let burst = plan.eintr_burst_per_op;
            Self {
                plan: Some(plan),
                trace: FaultTrace::default(),
                eintr_burst_remaining: burst,
            }
        }
    }

    thread_local! {
        static INJECTOR: RefCell<InjectorState> = RefCell::new(InjectorState::default());
    }

    /// RAII guard installing a `FaultPlan` on the current thread and restoring
    /// the prior state on drop.
    pub struct FaultScope {
        previous: InjectorState,
    }

    impl FaultScope {
        pub fn install(plan: FaultPlan) -> Self {
            let previous = INJECTOR.with(|cell| {
                let mut guard = cell.borrow_mut();
                std::mem::replace(&mut *guard, InjectorState::with_plan(plan))
            });
            Self { previous }
        }

        pub fn trace(&self) -> FaultTrace {
            INJECTOR.with(|cell| cell.borrow().trace.clone())
        }
    }

    impl Drop for FaultScope {
        fn drop(&mut self) {
            INJECTOR.with(|cell| {
                let mut guard = cell.borrow_mut();
                *guard = std::mem::take(&mut self.previous);
            });
        }
    }

    fn program_stem_matches(program: &Path, wanted: &str) -> bool {
        program
            .file_stem()
            .and_then(|stem| stem.to_str())
            .is_some_and(|stem| stem.eq_ignore_ascii_case(wanted))
    }

    fn inject_spawn_error(program: Option<&Path>) -> io::Result<()> {
        INJECTOR.with(|cell| {
            let mut guard = cell.borrow_mut();
            let InjectorState { plan, trace, .. } = &mut *guard;
            let Some(plan) = plan.as_ref() else {
                return Ok(());
            };
            trace.spawn_calls += 1;
            let counted = match (&plan.spawn_fail_program, program) {
                (None, _) => true,
                (Some(wanted), Some(program)) => program_stem_matches(program, wanted),
                // A spawn hook that cannot name its program (the async
                // respawn) never matches a program-targeted plan.
                (Some(_), None) => false,
            };
            if !counted {
                return Ok(());
            }
            trace.spawn_matches += 1;
            let index = trace.spawn_matches;
            let fires = match plan.spawn_fail_on {
                Some(target) => target == index,
                None => plan.spawn_fail_program.is_some(),
            };
            if !fires {
                return Ok(());
            }
            trace.spawn_faults += 1;
            let name = program
                .and_then(|program| program.file_stem())
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_else(|| "?".to_string());
            trace.events.push(format!(
                "spawn#{index}:{name}:{}",
                plan.spawn_fail_errno.name()
            ));
            Err(plan.spawn_fail_errno.to_io_error())
        })
    }

    pub(crate) fn maybe_inject_spawn_error() -> io::Result<()> {
        inject_spawn_error(None)
    }

    pub(crate) fn spawn_command(
        cmd: &mut std::process::Command,
    ) -> io::Result<std::process::Child> {
        inject_spawn_error(Some(Path::new(cmd.get_program())))?;
        cmd.spawn()
    }

    pub(crate) fn clamp_open_files_limit(limit: Option<u32>) -> Option<u32> {
        INJECTOR.with(|cell| {
            let mut state = cell.borrow_mut();
            let Some(watermark) = state.plan.as_ref().and_then(|p| p.fd_watermark) else {
                return limit;
            };
            state.trace.fd_limit_queries += 1;
            let clamped = match limit {
                Some(current) => current.min(watermark),
                None => watermark,
            };
            if Some(clamped) != limit {
                state.trace.fd_limit_clamps += 1;
                state
                    .trace
                    .events
                    .push(format!("fd_limit:{limit:?}->{clamped}"));
            }
            Some(clamped)
        })
    }

    fn maybe_inject_eintr(is_read: bool) -> io::Result<()> {
        INJECTOR.with(|cell| {
            let mut guard = cell.borrow_mut();
            let InjectorState {
                plan,
                trace,
                eintr_burst_remaining,
            } = &mut *guard;
            let Some(plan) = plan.as_ref() else {
                return Ok(());
            };
            if plan.eintr_burst_per_op == 0 || plan.eintr_max_total == 0 {
                return Ok(());
            }
            let total_eintr = trace.eintr_read_injections + trace.eintr_wait_injections;
            if total_eintr >= plan.eintr_max_total {
                return Ok(());
            }
            if *eintr_burst_remaining > 0 {
                *eintr_burst_remaining -= 1;
                if is_read {
                    trace.eintr_read_injections += 1;
                    let n = trace.eintr_read_injections;
                    trace.events.push(format!("eintr:read#{n}"));
                } else {
                    trace.eintr_wait_injections += 1;
                    let n = trace.eintr_wait_injections;
                    trace.events.push(format!("eintr:wait#{n}"));
                }
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Interrupted system call",
                ));
            }
            // Burst finished for this operation; arm the next operation's burst.
            *eintr_burst_remaining = plan.eintr_burst_per_op;
            Ok(())
        })
    }

    pub(crate) fn maybe_inject_read_eintr() -> io::Result<()> {
        maybe_inject_eintr(true)
    }

    pub(crate) fn maybe_inject_wait_eintr() -> io::Result<()> {
        maybe_inject_eintr(false)
    }

    pub(crate) fn maybe_inject_write_fault(fd: Option<u32>) -> io::Result<()> {
        INJECTOR.with(|cell| {
            let mut guard = cell.borrow_mut();
            let InjectorState { plan, trace, .. } = &mut *guard;
            let Some(plan) = plan.as_ref() else {
                return Ok(());
            };
            let Some(fail_on) = plan.write_fail_on else {
                return Ok(());
            };
            if let (Some(target_fd), Some(actual_fd)) = (plan.write_only_fd, fd) {
                if target_fd != actual_fd {
                    return Ok(());
                }
            }
            trace.write_calls += 1;
            let call_idx = trace.write_calls;
            if call_idx == fail_on {
                trace.write_faults += 1;
                trace.events.push(format!(
                    "write#{call_idx}:fd={fd:?}:{}",
                    plan.write_fail_errno.name()
                ));
                return Err(plan.write_fail_errno.to_io_error());
            }
            Ok(())
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn plan_spec_grammar_round_trips_every_arm() {
            let plan = FaultPlan::parse_spec("spawn:noloader=ENOENT").expect("spawn clause");
            assert_eq!(plan.spawn_fail_program.as_deref(), Some("noloader"));
            assert_eq!(plan.spawn_fail_on, None);
            assert_eq!(plan.spawn_fail_errno, FaultErrno::Enoent);

            let plan = FaultPlan::parse_spec("spawn@2=EACCES fd=13").expect("two clauses");
            assert_eq!(plan.spawn_fail_on, Some(2));
            assert_eq!(plan.spawn_fail_errno, FaultErrno::Eacces);
            assert_eq!(plan.fd_watermark, Some(13));

            let plan = FaultPlan::parse_spec("eintr=5/40").expect("eintr clause");
            assert_eq!((plan.eintr_burst_per_op, plan.eintr_max_total), (5, 40));

            let plan = FaultPlan::parse_spec("write@2:1=ENOSPC").expect("write clause");
            assert_eq!(plan.write_fail_on, Some(2));
            assert_eq!(plan.write_only_fd, Some(1));
            assert_eq!(plan.write_fail_errno, FaultErrno::Enospc);

            for bad in [
                "",
                "spawn=ENOENT",
                "spawn:=ENOENT",
                "spawn@x=ENOENT",
                "fd=",
                "eintr=3",
                "write@1=EBADF",
                "bogus=1",
            ] {
                assert!(FaultPlan::parse_spec(bad).is_err(), "accepted `{bad}`");
            }
        }

        #[test]
        fn injected_errnos_render_the_gnu_strerror_text() {
            for errno in FaultErrno::ALL {
                assert_eq!(FaultErrno::from_name(errno.name()), Some(errno));
                // posix_errors' errno table is the Linux numbering; the BSD
                // EAGAIN (35) keeps the OS text there.
                if errno == FaultErrno::Eagain
                    && cfg!(all(
                        unix,
                        not(any(target_os = "linux", target_os = "android"))
                    ))
                {
                    continue;
                }
                assert_eq!(
                    crate::posix_errors::message(&errno.to_io_error()),
                    errno.strerror(),
                    "{errno:?}"
                );
            }
            assert_eq!(
                FaultErrno::Epipe.to_io_error().kind(),
                io::ErrorKind::BrokenPipe
            );
            // execute_cmd.c:6143 keys EX_NOTFOUND on the raw ENOENT errno,
            // which the engine reads back as raw os error 2 on every host.
            assert_eq!(FaultErrno::Enoent.to_io_error().raw_os_error(), Some(2));
        }

        #[test]
        fn program_targeted_spawn_faults_ignore_other_programs() {
            let plan = FaultPlan::parse_spec("spawn:noloader=ENOENT").expect("plan");
            let scope = FaultScope::install(plan);
            assert!(inject_spawn_error(Some(Path::new("/tmp/ok"))).is_ok());
            assert!(inject_spawn_error(None).is_ok());
            let err = inject_spawn_error(Some(Path::new("C:/x/NoLoader.exe"))).unwrap_err();
            assert_eq!(err.raw_os_error(), Some(2));
            assert!(inject_spawn_error(Some(Path::new("./noloader"))).is_err());
            let trace = scope.trace();
            assert_eq!(trace.spawn_calls, 4);
            assert_eq!(trace.spawn_matches, 2);
            assert_eq!(trace.spawn_faults, 2);
        }
    }
}

#[cfg(any(test, debug_assertions))]
pub(crate) use active::{
    clamp_open_files_limit, maybe_inject_read_eintr, maybe_inject_spawn_error,
    maybe_inject_wait_eintr, maybe_inject_write_fault, spawn_command,
};
#[cfg(any(test, debug_assertions))]
pub use active::{FaultArm, FaultErrno, FaultPlan, FaultScope, FaultTrace, SplitMix64};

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
