//! Async child startup signal policy and post-fork `pre_exec` reset helpers.

#[cfg(target_os = "linux")]
use super::background_wrapper::{BACKGROUND_WRAPPER_EXPECTED_PARENT, BACKGROUND_WRAPPER_ROLE};
use crate::signals::dispositions::kernel_signals;

/// rubash#1035: environment key marking a `rubash -c` respawn as an
/// asynchronous (`&`) job child while job_control is off (the `monitor`
/// option is unset). GNU execute_cmd.c setup_async_signals forces
/// SIGINT/SIGQUIT to SIG_IGN in every such forked child; a respawned
/// process cannot inherit that disposition through spawn (the parent holds
/// no ignore itself), so the background spawn site stamps this key into
/// the child's environment block and startup consumes it (see
/// [`apply_async_child_entry_ignores`]) before the trap table seeds and
/// the kernel backend captures entry dispositions.
///
/// Forgery note (rewritten by rubash#2134): an earlier reading held
/// that a user `export` of this key "only buys the spawner kernel
/// ignore for that process subtree — the same disposition `trap '' INT`
/// achieves deliberately". That equivalence is false in the direction
/// that matters: `trap '' INT` is a deliberate act INSIDE the victim
/// shell, while this key is set by a DIFFERENT process — any script a
/// user runs can export it and every shell that script spawns is then
/// born ignoring SIGINT/SIGQUIT (the F3 census probe: a child launched
/// with the key ambient survived `kill -INT $own_pid` and exited 0
/// where the control died 130; with `-i` the same key reached the
/// interactive face). GNU reaches this disposition only through actual
/// parentage — jobs.c's async fork path (setup_async_signals,
/// jobs.c:4043) sets it in the forked child itself, and dispositions
/// are inherited across fork/exec, never asserted by data. The entry
/// point below therefore applies the ignore only when the process's
/// respawn provenance validates against its actual parent
/// (rubash#2136) and the invocation is not interactive-shaped; the key
/// is scrubbed either way. It still never arms traps or PDEATHSIG
/// (those read the trap table / the nonce handshake, rubash#866), and
/// the spawn site overwrites a forged ambient value on every
/// background respawn and removes it otherwise, so `set -m` (job
/// control on) children never see it.
#[cfg(unix)]
pub const ASYNC_CHILD_ENV_KEY: &str = "__RUBASH_ASYNC_CHILD";

/// Consume [`ASYNC_CHILD_ENV_KEY`] at process startup (rubash#1035): a
/// background-job respawn starts life with SIGINT/SIGQUIT ignored, exactly
/// as if forked by GNU's setup_async_signals path. Must run before the
/// executor seeds the trap table and before the kernel backend captures
/// entry dispositions, so the ignore surfaces both as `trap -- '' SIGINT`
/// (via the ORIG_IGN transport the spawn site adds for exec-like bodies)
/// and as the kernel entry disposition (ENTRY_IGNORED) for the rest.
/// Scrubs the key unconditionally afterwards so it never reaches
/// `export -p` or grandchildren environments (kernel inheritance carries
/// the disposition there, as fork does in GNU).
///
/// The async-child ignore is a setup_async_signals disposition, NOT a
/// hard ignore: GNU's forked async child lists `trap -- '' SIGINT` yet
/// still lets a later `trap` override it (trap.c's ASYNCSIG special-case
/// in set_signal — the golden trap-signal-matrix fires its INT handler).
/// The entry-disposition fold in seed_startup_traps must therefore tell
/// this ignore apart from a foreign parent's inherited ignore, which IS
/// hard (trap.c original_signals). This flag is the marker: it is set
/// here, before the trap table seeds, and read only by that fold.
#[cfg(unix)]
static ASYNC_CHILD_ENTRY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// True when this process started as an asynchronous (`&`) job child
/// (entry SIGINT/SIGQUIT ignored by the spawn site, not by inheritance).
#[cfg(unix)]
pub(crate) fn async_child_entry() -> bool {
    ASYNC_CHILD_ENTRY.load(std::sync::atomic::Ordering::Acquire)
}

/// True when this process's own command line is interactive-shaped:
/// an `-i`/`--interactive` flag before the command operand, or no `-c`
/// and no script operand at all (a stdin-driven session). Genuine
/// async respawns are always `-c` children (the command-file spill
/// variant keeps `-c` with an empty operand), so the scan stops —
/// not-interactive — at the first `-c`, `--`, or non-option operand.
#[cfg(unix)]
fn invocation_is_interactive_shaped() -> bool {
    for arg in std::env::args_os().skip(1) {
        let token = arg.to_string_lossy();
        if token == "-c" || token == "--" || token == "-" || !token.starts_with('-') {
            return false;
        }
        if token == "--interactive" {
            return true;
        }
        if !token.starts_with("--") && token[1..].contains('i') {
            return true;
        }
    }
    // No command operand anywhere: commands come from stdin, which is
    // the interactive session shape when attached to a terminal.
    true
}

#[cfg(unix)]
pub fn apply_async_child_entry_ignores() {
    let claimed = std::env::var(ASYNC_CHILD_ENV_KEY).as_deref() == Ok("1");
    crate::executor::session_env::scrub_process_env_at_startup(ASYNC_CHILD_ENV_KEY);
    if !claimed {
        return;
    }
    // rubash#2134: the marker is data in the environment, which any
    // parent can write — it classifies nothing by itself. Apply the
    // entry ignores only for a process whose async-child classification
    // is established by its actual parentage (the rubash#2136
    // provenance validation over the live process environment) and
    // whose invocation is a `-c` respawn shape, never an interactive
    // one: an interactive shell must be born with default dispositions
    // so Ctrl+C keeps its meaning (jobs.c has no path where an
    // interactive shell inherits an async child's ignores).
    if !crate::executor::respawn_provenance_validated_from_process_env()
        || invocation_is_interactive_shaped()
    {
        return;
    }
    ASYNC_CHILD_ENTRY.store(true, std::sync::atomic::Ordering::Release);
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_IGN);
        libc::signal(libc::SIGQUIT, libc::SIG_IGN);
    }
}

/// PR_SET_PDEATHSIG + race check against the EXPECTED parent pid. Runs
/// between fork and exec: syscalls and atomic loads only, no allocation.
#[cfg(target_os = "linux")]
fn arm_pdeathsig(expected_parent: u32) -> std::io::Result<()> {
    // PR_SET_PDEATHSIG: send SIGKILL to this process when its parent dies.
    const PR_SET_PDEATHSIG: i32 = 1;
    let ret = unsafe { libc::prctl(PR_SET_PDEATHSIG, libc::SIGKILL as u64, 0, 0, 0) };
    if ret != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // rubash#867: race — the parent may have died between fork and prctl,
    // in which case we were reparented (to init, a subreaper, or the
    // namespace's PID 1). Self-kill only when the observed parent DIVERGES
    // from the expected one; never against the constant 1, which a healthy
    // child of a namespace-PID-1 parent matches before any race is possible.
    if unsafe { libc::getppid() } != expected_parent as libc::pid_t {
        unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
    }
    Ok(())
}

/// pre_exec hook for spawned child processes (unix arm of rubash#229):
/// restore GNU's child signal dispositions between fork and exec. A no-op
/// when the backend was never installed (the process then still holds its
/// entry dispositions everywhere).
///
/// rubash#737/#866: a process that consumed the background-wrapper handshake
/// additionally arms PDEATHSIG for the children IT spawns, decided from the
/// in-process role — the ambient environment is never consulted here (it is
/// user-forgeable), and the race check compares against the wrapper's own
/// pid instead of the constant 1 (rubash#867).
///
/// Behavior note (why this is an exact predicate swap): pre_exec runs in the
/// forked child BEFORE execve, so the old `env::var` probe here read the
/// FORKING PARENT's environ — the check was always a parent-state predicate,
/// never a property of the child's own environment block. Swapping "parent
/// env contains the marker" for "parent holds the in-process role" keeps
/// every spawn's arming decision byte-identical in clean environments (the
/// main shell never arms — so a wrapper itself survives its shell's exit, as
/// GNU's background jobs do — and a wrapper arms every child it spawns),
/// while a forged `export` arms nothing.
#[cfg(unix)]
pub fn child_pre_exec_reset() -> std::io::Result<()> {
    kernel_signals::pre_exec_child_dispositions()?;
    // rubash#737: if this process is a background-job wrapper, arrange for
    // this child to die when the wrapper dies. Without this, `kill $!` kills
    // the wrapper but leaves the actual work (grandchild) orphaned and
    // running.
    #[cfg(target_os = "linux")]
    if BACKGROUND_WRAPPER_ROLE.load(std::sync::atomic::Ordering::Acquire) {
        let expected =
            BACKGROUND_WRAPPER_EXPECTED_PARENT.load(std::sync::atomic::Ordering::Acquire);
        arm_pdeathsig(expected)?;
    }
    Ok(())
}

/// pre_exec hook for asynchronous (`&`) child spawns (unix arm of
/// rubash#1035): GNU execute_cmd.c setup_async_signals runs in every
/// forked async child while job_control == 0 and forces SIGINT/SIGQUIT to
/// SIG_IGN before exec — a background `sleep` survives `kill -INT $!`,
/// and an exec'd script inherits the ignore as SIG_HARD_IGNORE (trap.c
/// set_signal refuses to trap it, `trap -p` shows `trap -- '' SIGINT`).
/// Runs after the plain entry-disposition restore on purpose: a parent
/// `trap '...' INT` must not leak a catchable disposition into the async
/// child (GNU ignores unconditionally). The background spawn site selects
/// this hook instead of [`child_pre_exec_reset`]; the hook itself takes no
/// decision input beyond the call — pre_exec runs post-fork and must not
/// consult user-forgeable ambient state (rubash#866).
#[cfg(unix)]
pub fn child_pre_exec_reset_async() -> std::io::Result<()> {
    child_pre_exec_reset()?;
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_IGN);
        libc::signal(libc::SIGQUIT, libc::SIG_IGN);
    }
    Ok(())
}

/// rubash#2241: the child side of job-control process grouping. GNU
/// jobs.c make_child places every job child into the job's process
/// group between fork and exec (jobs.c:2390 `setpgid (mypid,
/// pipeline_pgrp)`); for a single-process job pipeline_pgrp is the
/// child's own pid (jobs.c:2446-2449). Without it the child stays in
/// the shell's inherited group and the group-addressed signal form
/// `kill -SIG -- -$!` — the only way to emulate a terminal ^C against
/// a whole job tree — fails with ESRCH. Spawn sites select this
/// fragment only when the monitor option is on; the decision is the
/// parent's, made at hook-selection time, never re-read in the child
/// (rubash#866). The parent repeats the call after the spawn returns
/// (see [`group_spawned_child`]).
#[cfg(unix)]
pub fn child_pre_exec_setpgid() -> std::io::Result<()> {
    if unsafe { libc::setpgid(0, 0) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Composed pre_exec hook for a job-control async spawn: the plain
/// entry-disposition reset, then the grouping fragment above.
#[cfg(unix)]
pub fn child_pre_exec_reset_grouped() -> std::io::Result<()> {
    child_pre_exec_reset()?;
    child_pre_exec_setpgid()
}

/// Child side of joining an EXISTING job process group (rubash#2836
/// slice 4: pipeline stages after the first). GNU jobs.c make_child
/// places every job child into the job's process group between fork
/// and exec (jobs.c:2390 `setpgid (mypid, pipeline_pgrp)`); the first
/// stage leads the group (pgrp 0 == its own pid, the
/// `child_pre_exec_reset_grouped` shape), later stages join it. The
/// entry-disposition reset runs first for the same reason as the
/// single-child hook: the interactive shell ignores the stop signals
/// (slice 1's reconcile arm), and without the trap.c:1489 restore the
/// stage would inherit SIG_IGN for SIGTSTP and a terminal ^Z could
/// never stop it. Returns the closure so the spawn site passes it to
/// pre_exec directly (pre_exec composes: an earlier reset call is
/// kept, not replaced).
#[cfg(unix)]
pub fn child_pre_exec_reset_join_group(
    pgrp: i32,
) -> impl FnMut() -> std::io::Result<()> + Send + Sync + 'static {
    move || {
        child_pre_exec_reset()?;
        if unsafe { libc::setpgid(0, pgrp) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
}

/// Parent half of the job-control grouping (rubash#2241): GNU repeats
/// the child's setpgid in the parent after fork (jobs.c:2455, "to
/// avoid possible race conditions", POSIX Rationale B.4.3.3) so the
/// group already exists when the spawn returns and `$!` names it. A
/// failure is an expected race — the child grouped itself first, or
/// already exited — and is ignored, as in GNU.
#[cfg(unix)]
pub fn group_spawned_child(pid: u32) {
    unsafe {
        libc::setpgid(pid as libc::pid_t, pid as libc::pid_t);
    }
}

/// Parent half for a pipeline stage after the first (rubash#2836 slice
/// 4): the same jobs.c:2455 repeat, into the job's group instead of the
/// child's own pid — the leader's group must already exist when the
/// later stage's spawn returns, so a ^Z arriving between spawns finds
/// the whole job in one group.
#[cfg(unix)]
pub fn group_spawned_child_into(pid: u32, pgrp: u32) {
    unsafe {
        libc::setpgid(pid as libc::pid_t, pgrp as libc::pid_t);
    }
}

/// rubash#867: the armed child's race check compares getppid() against the
/// EXPECTED parent pid, never the constant 1. Driven here through the real
/// role statics and the real pre_exec hook; the spawned processes are this
/// test's own children. Mutates process-global state — the guard restores
/// it, and the linux-only lib lane runs under nextest (process-per-test) in
/// CI and --test-threads=1 locally, so no sibling test observes the window.
#[cfg(all(test, target_os = "linux"))]
mod pdeathsig_expected_parent_tests {
    use super::{
        child_pre_exec_reset, BACKGROUND_WRAPPER_EXPECTED_PARENT, BACKGROUND_WRAPPER_ROLE,
    };
    use std::os::unix::process::CommandExt;
    use std::process::Command;
    use std::sync::atomic::Ordering;

    struct RoleGuard;
    impl Drop for RoleGuard {
        fn drop(&mut self) {
            BACKGROUND_WRAPPER_ROLE.store(false, Ordering::Release);
            BACKGROUND_WRAPPER_EXPECTED_PARENT.store(0, Ordering::Release);
        }
    }

    fn spawn_armed(expected_parent: u32) -> std::process::ExitStatus {
        BACKGROUND_WRAPPER_ROLE.store(true, Ordering::Release);
        BACKGROUND_WRAPPER_EXPECTED_PARENT.store(expected_parent, Ordering::Release);
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "echo ARMED-ALIVE"]);
        unsafe {
            cmd.pre_exec(child_pre_exec_reset);
        }
        cmd.status().expect("spawn armed child")
    }

    #[test]
    fn healthy_child_of_expected_parent_survives_arming() {
        let _guard = RoleGuard;
        let status = spawn_armed(std::process::id());
        // A healthy child of a namespace-PID-1 parent lands here too: this
        // assert is exactly the constant-1 comparison's false positive,
        // which must never fire.
        assert!(
            status.success(),
            "healthy armed child was killed: {status:?}"
        );
    }

    #[test]
    fn child_whose_parent_diverges_from_expected_self_kills() {
        let _guard = RoleGuard;
        // Deliberately wrong expectation: the observed ppid (this test's
        // pid) diverges, so the race check must fire — proving the check
        // reads the expected pid rather than `== 1` (on this host the old
        // check's `getppid() == 1` was false for the same child).
        let wrong = std::process::id().wrapping_add(0x4000_0000);
        let status = spawn_armed(wrong);
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(status.signal(), Some(libc::SIGKILL), "status: {status:?}");
    }
}
