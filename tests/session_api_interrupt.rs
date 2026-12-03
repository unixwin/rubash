//! The §6.4 signal face of the Session API, in its own
//! integration-test binary on purpose: signal delivery is a
//! process-level queue, and a queued signal must never be
//! serviced by a neighbouring test binary's executor. One
//! process, two sessions, one interrupt.
//!
//! The adjudication this cell pins is the engine's own (and
//! GNU's): the delivery queue dispatches **trapped** signals at
//! command boundaries; an untrapped fatal signal is adjudicated
//! by kernel disposition, so a queued untrapped SIGINT in a
//! non-interactive session is dropped as stale by the boundary
//! poll — its kernel form ends the process itself, which no
//! in-process outcome can represent (and an in-process test
//! must not try). Interactive sessions are the other routed
//! case (the rubash#1662 pin installs the SIGINT handler
//! there); that face is covered by the host PTY suites, not
//! here.
//!
//! The shape: a run is in progress on one session's thread
//! (sessions are one-per-thread, design Q5) with an INT trap
//! installed; a peer session's `interrupt()` — the call a
//! host's console path makes — queues SIGINT through the
//! process delivery queue; the runner's boundary poll dispatches
//! the trap action mid-run, and the run then completes
//! normally (a trap that does not exit lets execution resume,
//! exactly as under GNU).

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use rubash::api::{Flow, InterruptHandle, RunOptions, RunUnwind, Session};

/// The delivery queue is one per process, and the tests of this binary
/// run on parallel threads of one process: a boundary in one test
/// could service another test's delivery. Every test that delivers or
/// polls holds this lock for its whole body.
static DELIVERY_QUEUE: Mutex<()> = Mutex::new(());

fn exclusive_queue() -> MutexGuard<'static, ()> {
    DELIVERY_QUEUE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[test]
fn queued_sigint_dispatches_the_trap_at_a_boundary() {
    let _queue = exclusive_queue();
    let dir = std::env::temp_dir().join(format!(
        "rubash-session-api-interrupt-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let started: PathBuf = dir.join("loop-started.txt");
    let trapfile: PathBuf = dir.join("trap-fired.txt");
    let marker: PathBuf = dir.join("loop-done.txt");
    let started_text = started.display().to_string();
    let trap_text = trapfile.display().to_string();
    let marker_text = marker.display().to_string();

    let runner = std::thread::spawn(move || {
        let mut session = Session::builder().build().expect("runner session builds");
        let outcome = session
            .run(
                &format!(
                    "trap 'echo trapped > \"{trap_text}\"' INT; \
                     : > \"{started_text}\"; \
                     for i in {{1..50000}}; do :; done; \
                     echo done > \"{marker_text}\""
                ),
                &RunOptions::default(),
            )
            .expect("the trapped run is an outcome, not an error");
        // The session continues after a dispatched trap.
        let after = session
            .run("echo still-alive", &RunOptions::default())
            .expect("the session is usable after the trap");
        (outcome.status, after.status)
    });

    // Wait until the run has provably started — the trap is the
    // script's first command, so the handshake file's existence
    // also proves the trap is installed — then interrupt from
    // the peer session.
    let mut waited = Duration::ZERO;
    while !started.exists() {
        assert!(
            waited < Duration::from_secs(60),
            "the runner's first commands never executed"
        );
        std::thread::sleep(Duration::from_millis(25));
        waited += Duration::from_millis(25);
    }
    let mut peer = Session::builder().build().expect("peer session builds");
    peer.interrupt();

    let (status, after_status) = runner.join().expect("runner thread");
    assert_eq!(
        status, 0,
        "a trap that does not exit lets the run complete (GNU)"
    );
    assert_eq!(
        std::fs::read_to_string(&trapfile).expect("the trap action ran"),
        "trapped\n",
        "the queued SIGINT dispatched the INT trap mid-run"
    );
    assert!(marker.exists(), "the run completed after the trap");
    assert_eq!(after_status, 0, "the session continues after the trap");
}

// ---------------------------------------------------------------------------
// rubash#4249 Phase 1: the cross-thread InterruptHandle and the idle
// boundary (`Session::poll_pending_traps`, GNU check_signals_and_traps
// as bash_event_hook runs it while the reader waits for input).
// ---------------------------------------------------------------------------

#[test]
fn interrupt_handle_is_a_cross_thread_value() {
    fn assert_send_sync_clone<T: Send + Sync + Clone + 'static>() {}
    assert_send_sync_clone::<InterruptHandle>();
}

#[test]
fn handle_delivery_from_another_thread_runs_the_trap_at_the_idle_poll() {
    let _queue = exclusive_queue();
    let mut session = Session::builder().build().expect("session builds");
    session
        .run("hit=0; trap 'hit=$((hit + 1))' INT", &RunOptions::default())
        .expect("the trap installs");
    session.set_last_status(7);

    // The delivery comes from a foreign thread — the console-handler
    // shape — and nothing runs on the session until the poll.
    let handle = session.interrupt_handle();
    std::thread::spawn(move || handle.interrupt())
        .join()
        .expect("the delivering thread");
    assert_eq!(
        session.variable_value("hit").as_deref(),
        Some("0"),
        "a delivery is serviced on the session's thread, never on the sender's"
    );

    let outcome = session.poll_pending_traps();
    assert_eq!(outcome.flow, Flow::Completed);
    assert_eq!(session.variable_value("hit").as_deref(), Some("1"));
    assert_eq!(
        outcome.status, 7,
        "the trap action observes $? and the boundary restores it (trap.c:367/539)"
    );
    assert_eq!(session.last_status(), 7);
    assert!(!outcome.classification.signal_discard);
    assert_eq!(outcome.classification.unwind, None);

    // Nothing is pending any more: a second poll changes nothing.
    let again = session.poll_pending_traps();
    assert_eq!(again.flow, Flow::Completed);
    assert_eq!(again.status, 7);
    assert_eq!(session.variable_value("hit").as_deref(), Some("1"));
}

#[test]
fn idle_poll_with_nothing_pending_is_a_no_op() {
    let _queue = exclusive_queue();
    let mut session = Session::builder().build().expect("session builds");
    session.set_last_status(5);
    let outcome = session.poll_pending_traps();
    assert_eq!(outcome.flow, Flow::Completed);
    assert_eq!(outcome.status, 5);
    assert_eq!(session.last_status(), 5);
    assert!(outcome.diagnostics.is_empty());
    let classification = outcome.classification;
    assert!(!classification.parse_error);
    assert!(!classification.signal_discard);
    assert!(!classification.exit_jump);
    assert!(!classification.errexit_break);
    assert!(!classification.cancelled);
    assert_eq!(classification.unwind, None);
}

#[test]
fn idle_poll_reports_a_trap_exit_as_an_exit_request() {
    let _queue = exclusive_queue();
    let mut session = Session::builder().build().expect("session builds");
    session
        .run("trap 'exit 3' INT", &RunOptions::default())
        .expect("the trap installs");
    session.interrupt_handle().interrupt();
    let outcome = session.poll_pending_traps();
    assert_eq!(outcome.flow, Flow::ExitRequested(3));
    assert_eq!(outcome.status, 3);
    assert!(outcome.classification.exit_jump);
    assert_eq!(outcome.classification.unwind, Some(RunUnwind::ExitJump));
    assert_eq!(session.last_status(), 3);
}

#[test]
fn idle_poll_does_not_turn_a_nonzero_status_into_an_errexit_break() {
    // GNU's -e decision is made per failed command; the idle boundary
    // runs none of the host's, so `$?` = 130 sitting there (a prompt
    // interrupt's) under `set -e` is not a break.
    let _queue = exclusive_queue();
    let mut session = Session::builder().build().expect("session builds");
    session
        .run("set -e", &RunOptions::default())
        .expect("errexit arms");
    session.set_last_status(130);
    let outcome = session.poll_pending_traps();
    assert_eq!(outcome.flow, Flow::Completed);
    assert_eq!(outcome.status, 130);
    assert!(!outcome.classification.errexit_break);
}

/// The mailbox platform's verdicts for an UNTRAPPED delivery: on
/// Windows the queued delivery is the signal's only form, so it is
/// adjudicated at the boundary — an interactive session's SIGINT is
/// the DISCARD class (rubash#1662: `$?` 130, the session lives). On
/// Unix the same queued copy is judged against the kernel disposition
/// the interactive pin installs, which the host PTY suites cover.
#[cfg(windows)]
#[test]
fn idle_poll_discards_an_untrapped_interactive_interrupt() {
    let _queue = exclusive_queue();
    let mut session = Session::builder()
        .invocation_shape(rubash::api::InvocationShape::interactive())
        .build()
        .expect("session builds");
    session.set_last_status(0);
    session.interrupt_handle().interrupt();
    let outcome = session.poll_pending_traps();
    assert_eq!(outcome.flow, Flow::Completed, "a DISCARD, not an exit");
    assert_eq!(outcome.status, 130);
    assert!(outcome.classification.signal_discard);
    assert_eq!(outcome.classification.unwind, None);
    assert_eq!(session.last_status(), 130);
    let next = session
        .run("true", &RunOptions::default())
        .expect("the session lives");
    assert_eq!(next.status, 0);
    assert!(
        !next.classification.signal_discard,
        "the discard did not leak"
    );
}

/// Windows, non-interactive: the untrapped queued SIGINT ends the
/// script shell at 128+2 (the niubash#698 boundary arm), which the
/// idle boundary reports as an exit request instead of a discard.
#[cfg(windows)]
#[test]
fn idle_poll_reports_an_untrapped_noninteractive_interrupt_as_an_exit() {
    let _queue = exclusive_queue();
    let mut session = Session::builder().build().expect("session builds");
    session.interrupt_handle().interrupt();
    let outcome = session.poll_pending_traps();
    assert_eq!(outcome.flow, Flow::ExitRequested(130));
    assert_eq!(outcome.status, 130);
    assert!(!outcome.classification.signal_discard);
}
