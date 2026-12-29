//! Background-job wrapper nonce handshake and signal-relay guard.

/// rubash#866: the reserved `__RUBASH_*` namespace key that used to carry
/// the forgeable constant "1" into the wrapper's environment. It now carries
/// an unguessable spawn-time nonce (see `new_background_wrapper_nonce`) and
/// is only ever honored in combination with the matching argv flag
/// (`BACKGROUND_WRAPPER_FLAG`) at handshake time; a user
/// `export __RUBASH_BACKGROUND_WRAPPER=<anything>` arms nothing and is
/// scrubbed from the process environment at startup.
pub const BACKGROUND_WRAPPER_ENV_KEY: &str = "__RUBASH_BACKGROUND_WRAPPER";

/// rubash#3932: the background payload's form, transported to the wrapper
/// respawn child so its async arm knows which GNU face governs the unit's
/// tail (`simple`: the forked async child's unconditional CMD_NO_FORK,
/// execute_cmd.c:4553; `subshell`: an absorbed `( list )` body whose mark
/// consults should_optimize_fork — redirects block, traps gate at spawn,
/// execute_cmd.c:1799-1806; `compound`: a group/for/if/... body that GNU
/// never marks, execute_cmd.c:1756 requiring cm_simple — the child keeps
/// the live level). Handshake-gated like the role nonce: a user-forged
/// value arms nothing.
pub const BACKGROUND_WRAPPER_PAYLOAD_FACE_KEY: &str = "__RUBASH_BG_PAYLOAD_FACE";

/// rubash#866: the internal argv flag carrying the handshake nonce. Like the
/// other `--internal-*` faces it is consumed by the host CLI's startup
/// consume call before any option parser ever sees it; the wrapper role arms
/// only when the flag's nonce and the environment nonce agree (both
/// constructed by the wrapper spawn site in compound_exec), so guessing or
/// exporting the environment name alone is not enough.
///
/// The flag is niu-CLI-specific: a host that never calls
/// `consume_background_wrapper_handshake` (an embedder's own launcher, or a
/// foreign bash on PATH) would reject it as an invalid option and kill the
/// background command. The wrapper spawn site therefore attaches it only
/// when `background_wrapper_flag_consumer_present()` is set — rubash#873
/// CI: the niubash launcher respawned its host CLI with the flag and
/// the launcher's GNU-aligned parser replied
/// `bash: --internal-bg-wrapper=<nonce>: invalid option` + usage, killing
/// every wrapper respawn.
pub const BACKGROUND_WRAPPER_FLAG: &str = "--internal-bg-wrapper=";

/// rubash#873: marks that THIS process's command-line face understands the
/// background-wrapper handshake — set unconditionally at the top of
/// `consume_background_wrapper_handshake`, which rubash's own main() calls
/// at every startup through the Tier B face
/// `script_driver::consume_background_wrapper_handshake` (embedders adopt
/// the same one call through that face). The wrapper spawn
/// site consults it before splicing `BACKGROUND_WRAPPER_FLAG` into a
/// respawned child's argv: a host that never consumes must never RECEIVE
/// the flag, or the child's option parser rejects it and the background
/// command dies (the niubash launcher CI failure). The env nonce channel
/// stays unconditionally: for a non-consuming child it is an inert reserved
/// key (a consumer scrub it at startup; a non-consumer never reads it), and
/// a single channel can never arm — that is the rubash#866 contract.
static BACKGROUND_WRAPPER_FLAG_CONSUMER: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// rubash#873: whether this process's CLI consumes the background-wrapper
/// handshake (see `BACKGROUND_WRAPPER_FLAG_CONSUMER`). Gates the argv side
/// of the handshake at the wrapper spawn site.
pub fn background_wrapper_flag_consumer_present() -> bool {
    BACKGROUND_WRAPPER_FLAG_CONSUMER.load(std::sync::atomic::Ordering::Acquire)
}

/// rubash#866: in-process wrapper role. Decided ONCE per process at startup
/// by `consume_background_wrapper_handshake` (nonce handshake) and consulted
/// by `child_pre_exec_reset` between fork and exec — never by reading the
/// ambient environment, which a user script can forge. Atomic because the
/// reader runs in the post-fork child (async-signal-safe: no locks, no
/// allocation — the old `std::env::var` probe allocated).
#[cfg(unix)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) static BACKGROUND_WRAPPER_ROLE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// rubash#867: the parent pid an armed child must still see from getppid().
/// Captured at handshake time (this process's own pid: the wrapper is the
/// parent of every child it spawns) instead of comparing against the
/// constant 1 — inside a PID namespace a healthy child of the namespace's
/// PID 1 legitimately observes getppid() == 1 before any fork race, and the
/// old constant comparison made it SIGKILL itself at spawn.
#[cfg(unix)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) static BACKGROUND_WRAPPER_EXPECTED_PARENT: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(0);

/// rubash#866: per-process counter folded into the nonce so two wrappers
/// spawned within the same clock tick never share a handshake value.
static WRAPPER_NONCE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// rubash#866: 128 bits of spawn-time handshake material as 32 hex chars.
/// Entropy: wall-clock nanoseconds, pid, a process-local counter and an
/// ASLR-derived stack address, run through SplitMix64. No dependency on a
/// RNG crate; a user script cannot observe or predict the value another
/// process drew at its spawn instant, which is the whole point — the
/// forgeable constant "1" let `export __RUBASH_BACKGROUND_WRAPPER=1` impose
/// PDEATHSIG semantics on children that never went through the wrapper
/// spawn path.
pub fn new_background_wrapper_nonce() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let counter = WRAPPER_NONCE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let anchor = &counter as *const u64 as u64;
    let mut z = nanos
        ^ (std::process::id() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ counter.wrapping_mul(0xBF58_476D_1CE4_E5B9)
        ^ anchor.rotate_left(17);
    // SplitMix64 finalizer (Steele et al.), two draws for 128 bits.
    let draw = |z: &mut u64| {
        *z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut v = *z;
        v = (v ^ (v >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        v = (v ^ (v >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        v ^ (v >> 31)
    };
    let hi = draw(&mut z);
    let lo = draw(&mut z);
    format!("{hi:016x}{lo:016x}")
}

/// rubash#866: consume the background-wrapper spawn handshake — called from
/// main() before any parser or executor touches argv (same consume-on-read
/// face as NIU_INVOKED_AS and `--internal-yes|head|wc`). The wrapper role
/// arms only when the argv flag nonce and the environment nonce AGREE (both
/// were constructed by our own spawn site); afterwards the environment key
/// is scrubbed unconditionally so a user-forged value can neither arm
/// anything nor leak into grandchildren. On mismatch (hand forgery, stale
/// spawn, tampering) the process simply runs without the wrapper role.
///
/// The call itself (regardless of whether a handshake is present) marks the
/// process as a flag consumer — see `BACKGROUND_WRAPPER_FLAG_CONSUMER`.
/// Hosts that adopt this call opt into receiving the argv channel on their
/// own wrapper respawns; hosts that never call it get env-only respawns and
/// the flag never reaches their CLI.
pub(crate) fn consume_background_wrapper_handshake(args: &mut Vec<String>) {
    BACKGROUND_WRAPPER_FLAG_CONSUMER.store(true, std::sync::atomic::Ordering::Release);
    let nonce = match args
        .get(1)
        .and_then(|arg| arg.strip_prefix(BACKGROUND_WRAPPER_FLAG))
    {
        Some(nonce) => nonce.to_owned(),
        None => {
            // No flag: a plain (user-invoked) rubash. Still scrub a forged
            // ambient value — nothing may read it anymore.
            crate::executor::session_env::scrub_process_env_at_startup(BACKGROUND_WRAPPER_ENV_KEY);
            return;
        }
    };
    args.remove(1);
    if std::env::var(BACKGROUND_WRAPPER_ENV_KEY).as_deref() != Ok(nonce.as_str()) {
        crate::executor::session_env::scrub_process_env_at_startup(BACKGROUND_WRAPPER_ENV_KEY);
        return;
    }
    crate::executor::session_env::scrub_process_env_at_startup(BACKGROUND_WRAPPER_ENV_KEY);
    #[cfg(unix)]
    {
        BACKGROUND_WRAPPER_ROLE.store(true, std::sync::atomic::Ordering::Release);
        BACKGROUND_WRAPPER_EXPECTED_PARENT
            .store(std::process::id(), std::sync::atomic::Ordering::Release);
        // rubash#2626: a wrapper-role process proxies individually
        // addressed signals to its foreground pipeline (see
        // WRAPPER_RELAY_SIGNALS). The relay installs lazily at the
        // first relay-target publication (WrapperRelayTargetGuard),
        // NOT here: an install at role-arming time interposed the
        // relay handler for the whole of the body's early life —
        // before the executor exists and before the trap table's
        // reset reconcile — so a `kill -USR1 $BASHPID` in the body's
        // first commands landed on the recording handler instead of
        // the (reset-listed) default disposition and the death was
        // deferred past subsequent commands by the relay thread's
        // asynchronous re-raise. A wrapper that never supervises a
        // foreground command never needs the relay at all.
    }
}

/// Test/inspection accessor for the in-process wrapper role.
#[cfg(unix)]
pub fn background_wrapper_role_armed() -> bool {
    BACKGROUND_WRAPPER_ROLE.load(std::sync::atomic::Ordering::Acquire)
}

/// rubash#3932: non-unix builds never interpose the wrapper role, so the
/// -c tail exec-replacement face is never suppressed there.
#[cfg(not(unix))]
pub fn background_wrapper_role_armed() -> bool {
    false
}

/// ------------------------------------------------------------------
/// rubash#2626: the background-wrapper signal relay (unix).
///
/// GNU runs a background pipeline's stages as the shell's direct
/// children and `$!` names the LAST stage (execute_cmd.c
/// execute_pipeline; verified against bash 5.3.20: `sleep 51 |
/// sleep 52 &` then `kill -TERM $!` leaves `sleep 51` running).
/// rubash's async spawn interposes a wrapper process (the
/// `--internal-bg-wrapper` respawn above) that forks the stages, so
/// `$!` names the wrapper — and a plain-pid signal addressed to `$!`
/// used to land on the wrapper alone: the wrapper died and the
/// stages were taken down with it by the rubash#737 PDEATHSIG arm,
/// the exact opposite of the GNU fate (the addressed stage dies,
/// its siblings run on).
///
/// The relay makes the wrapper transparent for individually
/// addressed signals while it supervises a foreground pipeline:
/// the executor publishes the pipeline's last stage pid as the
/// relay target for the duration of its wait (see
/// `WrapperRelayTargetGuard`), and a delivery to the wrapper is
/// forwarded to that pid instead of acting on the wrapper. The
/// wrapper then outlives the addressed stage and keeps supervising
/// the survivors, exiting when the whole pipeline has finished —
/// the parent shell's job therefore persists and reports exactly
/// as GNU's does.
///
/// Mechanics (rewritten for the self-signal death-position race):
/// the relay installs lazily, at the FIRST relay-target publication
/// (WrapperRelayTargetGuard::publish) — never at role-arming time.
/// The pre-existing disposition of each relay signal is saved at
/// that install, and a minimal handler is put in place which
/// performs the delivery decision SYNCHRONOUSLY, inside the signal
/// handler itself:
///   * the installed disposition is no longer the relay handler
///     (a trap reconcile replaced it, a reset restored the default,
///     or the handler was reached through the engine trampoline's
///     chain): return immediately — the live owner disposes of the
///     delivery. This in-handler check also caps the re-raise
///     recursion below at depth one.
///   * a relay target is published: forward the signal to it and
///     return, as if the delivery had been addressed to that stage;
///   * otherwise restore the saved disposition and re-raise — still
///     inside the handler. Because the signal is auto-blocked for
///     the handler's duration, the re-raised copy pends until the
///     handler returns and is then delivered under the restored
///     disposition at the handler's own frame: an untrapped delivery
///     kills the wrapper BY the signal at the exact instruction the
///     original delivery interrupted (an entry-ignored one is
///     swallowed the same way). Death never drifts past subsequent
///     commands — the asynchronous relay-thread re-raise this
///     replaces could wake after the body had run on into the next
///     commands, which is what made `kill -USR1 $BASHPID` in an
///     async body's first commands print output it must never reach.
///     A trap installed by the wrapper's own body therefore keeps
///     priority over the proxy (the reconcile replaces the relay
///     handler), and signals the relay cannot catch (SIGKILL/SIGSTOP)
///     keep the standing rubash#737 contract — PDEATHSIG still arms
///     for wrapper-spawned children, so an uncatchable wrapper death
///     behaves exactly as it did before this relay existed.
///
/// The set is the asynchronous, externally addressable kill
/// family. Deliberately excluded: SIGKILL/SIGSTOP (uncatchable),
/// SIGCONT (resume semantics are the kernel's, not a proxy's),
/// SIGCHLD (the engine's own reaping notices), SIGPIPE (the
/// wrapper's own output writes depend on its process-wide
/// disposition), SIGTRAP and the synchronous fault family
/// (SIGILL/SIGBUS/SIGFPE/SIGSEGV — the fatal set's territory),
/// SIGWINCH (terminal-size tracking).
#[cfg(unix)]
const WRAPPER_RELAY_SIGNALS: &[libc::c_int] = &[
    libc::SIGHUP,
    libc::SIGINT,
    libc::SIGQUIT,
    libc::SIGABRT,
    libc::SIGUSR1,
    libc::SIGUSR2,
    libc::SIGALRM,
    libc::SIGTERM,
    libc::SIGXCPU,
    libc::SIGXFSZ,
    libc::SIGVTALRM,
    libc::SIGPROF,
    #[cfg(target_os = "linux")]
    libc::SIGSTKFLT,
];

/// The currently proxied pid (the last stage of the foreground
/// pipeline the wrapper is waiting on); 0 = no target published.
#[cfg(unix)]
static WRAPPER_RELAY_TARGET: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Saved pre-relay dispositions, indexed by signal number (every
/// relay signal is < 32). Written once by the install, before the
/// relay thread spawns; that spawn's happens-before edge covers
/// the relay thread's reads (the FATAL_PREV_HANDLER model).
#[cfg(unix)]
static WRAPPER_RELAY_PREV: [std::sync::atomic::AtomicU64; 32] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 32];
#[cfg(unix)]
static WRAPPER_RELAY_PREV_FLAGS: [std::sync::atomic::AtomicU64; 32] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 32];

/// RAII publication of the relay target: the executor's pipeline
/// wait holds one of these for exactly the span in which the
/// wrapper supervises that pipeline. Inert outside wrapper-role
/// processes (and off unix). The FIRST publication in a wrapper
/// process installs the relay itself — see the mechanics comment
/// on WRAPPER_RELAY_SIGNALS for why the install must not happen
/// at role-arming time.
pub struct WrapperRelayTargetGuard {
    #[cfg(unix)]
    pid: u32,
}

impl WrapperRelayTargetGuard {
    pub fn publish(pid: u32) -> Self {
        #[cfg(unix)]
        {
            if pid != 0 && background_wrapper_role_armed() {
                // The install must precede the target store: a
                // publication whose relay is not yet installed
                // cannot forward, so the store is the last step.
                wrapper_relay_install_once();
                WRAPPER_RELAY_TARGET.store(pid, std::sync::atomic::Ordering::Release);
                return Self { pid };
            }
            Self { pid: 0 }
        }
        #[cfg(not(unix))]
        {
            let _ = pid;
            Self {}
        }
    }
}

impl Drop for WrapperRelayTargetGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if self.pid != 0 {
            // Clear only our own publication; a nested wait that
            // published a different target keeps its span.
            let _ = WRAPPER_RELAY_TARGET.compare_exchange(
                self.pid,
                0,
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Relaxed,
            );
        }
    }
}

/// The relay handler: async-signal-safe by construction — every
/// operation is a sigaction query/restore, a kill(2), or a
/// raise(2)/atomic load, all of them on POSIX's async-signal-safe
/// list (or pure CPU). The whole delivery decision happens here,
/// synchronously, so the death position of an untrapped delivery
/// never drifts past the interrupted frame:
///   * disposition moved away from us (trap reconcile, reset, or
///     the engine trampoline chained INTO this handler): do nothing,
///     the live owner disposes of the delivery;
///   * a relay target is published: forward and return, mimicking
///     GNU's un-interposed last stage;
///   * otherwise restore the saved disposition and re-raise. The
///     signal is auto-blocked for the handler's duration (no
///     SA_NODEFER), so the re-raised copy pends until the handler
///     returns and is then delivered under the RESTORED disposition
///     at this frame — death lands exactly where the original
///     delivery interrupted, never after later commands. The
///     in-handler disposition check caps recursion when the saved
///     disposition is the engine trampoline (chains back into us):
///     the inner entry sees a foreign owner and returns, so the
///     trap effect records exactly once.
#[cfg(unix)]
extern "C" fn wrapper_relay_handler(sig: libc::c_int) {
    use std::sync::atomic::Ordering;
    if sig < 0 || sig as usize >= 32 {
        return;
    }
    let mut current: libc::sigaction = unsafe { std::mem::zeroed() };
    unsafe { libc::sigaction(sig, std::ptr::null(), &mut current) };
    if current.sa_sigaction != wrapper_relay_handler as *const () as usize {
        return;
    }
    let target = WRAPPER_RELAY_TARGET.load(Ordering::Acquire);
    if target != 0 {
        unsafe { libc::kill(target as libc::pid_t, sig) };
        return;
    }
    // No pipeline to proxy for: the delivery must reproduce the
    // saved disposition exactly — restore it and re-raise here.
    // If the restore fails there is no safe recursion boundary
    // left; swallowing is the lesser evil (SIGKILL-style signals
    // are not in the relay set, so this cannot strand death).
    let prev = WRAPPER_RELAY_PREV[sig as usize].load(Ordering::Relaxed) as usize;
    let prev_flags = WRAPPER_RELAY_PREV_FLAGS[sig as usize].load(Ordering::Relaxed) as i32;
    let action = libc::sigaction {
        sa_sigaction: prev,
        sa_flags: prev_flags,
        sa_mask: unsafe { std::mem::zeroed() },
        #[cfg(any(target_os = "linux", target_os = "android"))]
        sa_restorer: None,
    };
    if unsafe { libc::sigaction(sig, &action, std::ptr::null_mut()) } == 0 {
        unsafe { libc::raise(sig) };
    }
    // If the restored disposition swallowed the delivery (SIG_IGN,
    // or a handler that returned), the relay handler is gone for
    // this signal and the relay has disengaged for it — the same
    // end state a plain disposition flip would have produced.
}

#[cfg(unix)]
fn wrapper_relay_install() {
    use std::sync::atomic::Ordering;
    for &sig in WRAPPER_RELAY_SIGNALS {
        let mut current: libc::sigaction = unsafe { std::mem::zeroed() };
        unsafe { libc::sigaction(sig, std::ptr::null_mut(), &mut current) };
        // Never interpose on a signal that already has a NON-DEFAULT
        // catcher installed: the engine trampoline records and
        // adjudicates its own deliveries, and chaining back into the
        // relay would double-record. The relay's pass-through needs
        // no handler at all for those — the existing owner already
        // disposes of every delivery synchronously.
        if current.sa_sigaction != libc::SIG_DFL && current.sa_sigaction != libc::SIG_IGN {
            continue;
        }
        WRAPPER_RELAY_PREV[sig as usize].store(current.sa_sigaction as u64, Ordering::Relaxed);
        WRAPPER_RELAY_PREV_FLAGS[sig as usize]
            .store(current.sa_flags as i64 as u64, Ordering::Relaxed);
        let action = libc::sigaction {
            sa_sigaction: wrapper_relay_handler as *const () as usize,
            // SA_RESTART: the wrapper's own blocking waits (its
            // pipeline reap loop) must resume after a delivery the
            // relay forwards.
            sa_flags: libc::SA_RESTART,
            sa_mask: unsafe { std::mem::zeroed() },
            #[cfg(any(target_os = "linux", target_os = "android"))]
            sa_restorer: None,
        };
        unsafe { libc::sigaction(sig, &action, std::ptr::null_mut()) };
    }
}

/// Once-only install, called lazily from the first relay-target
/// publication (never at role-arming time — see
/// consume_background_wrapper_handshake). Never in the lib's own
/// unit-test process (cfg!(test)): arming a role there is a
/// bookkeeping exercise, and a test process must not grow live
/// handlers.
#[cfg(unix)]
fn wrapper_relay_install_once() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    if cfg!(test) {
        return;
    }
    ONCE.call_once(wrapper_relay_install);
}

/// rubash#866/#867: the wrapper handshake is unforgeable — the role arms
/// only when the argv nonce and the env nonce agree (both constructed by the
/// wrapper spawn site), both channels are consumed afterwards, and a forged
/// ambient value arms nothing and is scrubbed. These tests touch
/// process-global state (the role statics + the env key); a Drop guard
/// restores them so sibling tests in this binary are unaffected even on
/// assertion failure.
#[cfg(all(test, unix))]
mod background_wrapper_handshake_tests {
    use super::{
        background_wrapper_flag_consumer_present, background_wrapper_role_armed,
        consume_background_wrapper_handshake, new_background_wrapper_nonce,
        BACKGROUND_WRAPPER_ENV_KEY, BACKGROUND_WRAPPER_EXPECTED_PARENT, BACKGROUND_WRAPPER_FLAG,
        BACKGROUND_WRAPPER_ROLE,
    };
    use std::sync::atomic::Ordering;

    /// Serializes the env-key mutation across these tests (plain `cargo
    /// test` runs them as threads of one process; nextest isolates them).
    static HANDSHAKE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct RoleGuard;
    impl RoleGuard {
        fn new() -> Self {
            Self
        }
    }
    impl Drop for RoleGuard {
        fn drop(&mut self) {
            BACKGROUND_WRAPPER_ROLE.store(false, Ordering::Release);
            BACKGROUND_WRAPPER_EXPECTED_PARENT.store(0, Ordering::Release);
            std::env::remove_var(BACKGROUND_WRAPPER_ENV_KEY);
        }
    }

    fn args_with_flag(nonce: &str) -> Vec<String> {
        vec![
            "rubash".to_string(),
            format!("{BACKGROUND_WRAPPER_FLAG}{nonce}"),
            "-c".to_string(),
            "true".to_string(),
        ]
    }

    #[test]
    fn forged_env_value_arms_nothing_and_is_scrubbed() {
        let _lock = HANDSHAKE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _guard = RoleGuard::new();
        // The #866 attack: plain `export __RUBASH_BACKGROUND_WRAPPER=1` in
        // the environment of a rubash that never went through the wrapper
        // spawn path.
        std::env::set_var(BACKGROUND_WRAPPER_ENV_KEY, "1");
        let mut args = vec!["rubash".to_string(), "-c".to_string(), "true".to_string()];
        consume_background_wrapper_handshake(&mut args);
        assert!(!background_wrapper_role_armed());
        // The forged value must not survive to be inherited by children.
        assert!(std::env::var(BACKGROUND_WRAPPER_ENV_KEY).is_err());
        // argv untouched (no flag to strip).
        assert_eq!(
            args,
            vec!["rubash".to_string(), "-c".to_string(), "true".to_string()]
        );
    }

    #[test]
    fn argv_flag_without_matching_env_nonce_arms_nothing() {
        let _lock = HANDSHAKE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _guard = RoleGuard::new();
        std::env::remove_var(BACKGROUND_WRAPPER_ENV_KEY);
        let nonce = new_background_wrapper_nonce();
        let mut args = args_with_flag(&nonce);
        consume_background_wrapper_handshake(&mut args);
        assert!(!background_wrapper_role_armed());
        // The internal flag is still consumed: the GNU option parser must
        // never see it.
        assert_eq!(
            args,
            vec!["rubash".to_string(), "-c".to_string(), "true".to_string()]
        );
    }

    #[test]
    fn nonce_mismatch_between_channels_arms_nothing() {
        let _lock = HANDSHAKE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _guard = RoleGuard::new();
        std::env::set_var(BACKGROUND_WRAPPER_ENV_KEY, new_background_wrapper_nonce());
        let forged = new_background_wrapper_nonce();
        let mut args = args_with_flag(&forged);
        consume_background_wrapper_handshake(&mut args);
        assert!(!background_wrapper_role_armed());
        assert!(std::env::var(BACKGROUND_WRAPPER_ENV_KEY).is_err());
    }

    #[test]
    fn agreeing_channels_arm_role_capture_expected_parent_and_consume_both() {
        let _lock = HANDSHAKE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _guard = RoleGuard::new();
        let nonce = new_background_wrapper_nonce();
        std::env::set_var(BACKGROUND_WRAPPER_ENV_KEY, &nonce);
        let mut args = args_with_flag(&nonce);
        consume_background_wrapper_handshake(&mut args);
        assert!(background_wrapper_role_armed());
        // rubash#867: the armed children compare getppid() against THIS
        // process's pid, never the constant 1.
        assert_eq!(
            BACKGROUND_WRAPPER_EXPECTED_PARENT.load(Ordering::Acquire),
            std::process::id()
        );
        assert!(std::env::var(BACKGROUND_WRAPPER_ENV_KEY).is_err());
        assert_eq!(
            args,
            vec!["rubash".to_string(), "-c".to_string(), "true".to_string()]
        );
    }

    #[test]
    fn nonces_are_unique_and_well_formed() {
        let a = new_background_wrapper_nonce();
        let b = new_background_wrapper_nonce();
        assert_ne!(a, b, "successive spawn-time nonces must differ");
        assert_eq!(a.len(), 32);
        assert!(a
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    }

    /// rubash#873: any consume call — even the plain-invocation scrub —
    /// marks the process as an argv-flag consumer, which is what licenses
    /// the wrapper spawn site to splice `--internal-bg-wrapper=` into a
    /// respawned child. The inverse (no consume call → no flag) cannot be
    /// asserted in this shared test process (sibling tests above already
    /// flipped the bit; only nextest's process-per-test lane could); it is
    /// pinned end-to-end by the niubash launcher suite, whose host CLI
    /// never consumed and must never RECEIVE the flag (rubash#873 CI).
    #[test]
    fn consume_marks_the_process_as_a_flag_consumer() {
        let _lock = HANDSHAKE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut args = vec!["rubash".to_string(), "-c".to_string(), "true".to_string()];
        consume_background_wrapper_handshake(&mut args);
        assert!(background_wrapper_flag_consumer_present());
    }
}
