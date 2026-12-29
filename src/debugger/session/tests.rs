use super::{DebugSession, SessionError, SessionState, StepArming, Termination};
use crate::debugger::event::{
    DebugEvent, ExceptionKind, ExceptionSite, SourceLocation, StopInfo, StopReason,
};

fn seam_stop() -> StopInfo {
    StopInfo {
        reason: StopReason::Step,
        location: Some(SourceLocation::new("a.sh", 4)),
        seam: None,
        frame_depth: 0,
        command_text: Some("echo next".to_string()),
    }
}

#[test]
fn a_new_session_is_stopped_at_the_entry_stop() {
    let session = DebugSession::new();
    assert_eq!(session.state(), SessionState::Stopped);
    assert!(session.is_stopped());
    let stop = session.last_stop().expect("entry stop recorded");
    assert_eq!(stop.reason, StopReason::Entry);
    assert_eq!(session.termination(), None);
}

#[test]
fn a_new_session_queues_started_then_the_entry_stop() {
    let mut session = DebugSession::new();
    let events = session.drain_events();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0], DebugEvent::SessionStarted);
    assert_eq!(events[0].catalogue_id(), "DE-01");
    match &events[1] {
        DebugEvent::Stopped(info) => assert_eq!(info.reason, StopReason::Entry),
        other => panic!("second event must be the entry stop, got {other:?}"),
    }
    assert_eq!(session.pending_event_count(), 0);
    assert!(session.drain_events().is_empty(), "draining is final");
}

#[test]
fn resume_from_the_entry_stop_starts_the_debuggee() {
    let mut session = DebugSession::new();
    assert_eq!(session.resume(StepArming::StepInto), Ok(()));
    assert!(session.is_running());
    assert_eq!(session.arming(), StepArming::StepInto);
}

#[test]
fn resume_while_running_is_rejected() {
    let mut session = DebugSession::new();
    session.resume(StepArming::Continue).expect("first resume");
    assert_eq!(
        session.resume(StepArming::Continue),
        Err(SessionError::NotStopped)
    );
}

#[test]
fn stop_parks_the_session_and_records_the_stop() {
    let mut session = DebugSession::new();
    session
        .resume(StepArming::StepOver { max_depth: 2 })
        .unwrap();
    let info = seam_stop();
    assert_eq!(session.stop(info.clone()), Ok(()));
    assert!(session.is_stopped());
    assert_eq!(session.last_stop(), Some(&info));
    assert_eq!(
        session.arming(),
        StepArming::Continue,
        "the arming is consumed by the stop it produced"
    );
    let events = session.drain_events();
    assert_eq!(events.last(), Some(&DebugEvent::Stopped(info)));
}

#[test]
fn stop_while_stopped_is_rejected() {
    let mut session = DebugSession::new();
    assert_eq!(session.stop(seam_stop()), Err(SessionError::NotRunning));
}

#[test]
fn exit_from_running_terminates_with_the_status() {
    let mut session = DebugSession::new();
    session.resume(StepArming::Continue).unwrap();
    assert_eq!(session.exit(3), Ok(()));
    assert!(session.is_terminated());
    assert_eq!(
        session.termination(),
        Some(Termination::Exited { status: 3 })
    );
    let events = session.drain_events();
    assert_eq!(
        events.last(),
        Some(&DebugEvent::SessionExited { status: 3 })
    );
}

#[test]
fn exit_from_the_entry_stop_is_legal() {
    let mut session = DebugSession::new();
    assert_eq!(session.exit(0), Ok(()));
    assert!(session.is_terminated());
}

#[test]
fn death_by_signal_reports_128_plus_signal() {
    let mut session = DebugSession::new();
    session.resume(StepArming::Continue).unwrap();
    assert_eq!(session.die(11), Ok(()));
    assert_eq!(
        session.termination(),
        Some(Termination::Killed { signal: 11 })
    );
    assert_eq!(
        session.termination().expect("termination").status(),
        128 + 11
    );
    let events = session.drain_events();
    assert_eq!(
        events.last(),
        Some(&DebugEvent::DebuggeeDied { signal: 11 })
    );
}

#[test]
fn terminated_sessions_reject_every_transition() {
    let mut session = DebugSession::new();
    session.exit(0).unwrap();
    assert_eq!(
        session.resume(StepArming::Continue),
        Err(SessionError::AlreadyTerminated)
    );
    assert_eq!(
        session.stop(seam_stop()),
        Err(SessionError::AlreadyTerminated)
    );
    assert_eq!(session.exit(1), Err(SessionError::AlreadyTerminated));
    assert_eq!(session.die(9), Err(SessionError::AlreadyTerminated));
}

#[test]
fn async_stop_is_consumed_exactly_once() {
    let mut session = DebugSession::new();
    assert!(!session.async_stop_requested());
    assert!(!session.take_async_stop());
    session.request_async_stop();
    assert!(session.async_stop_requested());
    assert!(session.take_async_stop());
    assert!(!session.async_stop_requested());
    assert!(!session.take_async_stop(), "the request was consumed");
}

#[test]
fn can_stop_at_seam_names_the_inert_shapes() {
    // A stopped session cannot stop: the predicate is about
    // the running debuggee's next seam.
    let mut session = DebugSession::new();
    assert!(!session.can_stop_at_seam());
    session.breakpoints_mut().insert_line("a.sh", 9);
    assert!(
        !session.can_stop_at_seam(),
        "armed entries do not matter while stopped"
    );

    // Running under Continue with an enabled line entry: armed.
    session.resume(StepArming::Continue).unwrap();
    assert!(session.can_stop_at_seam());

    // The same entry disabled: inert again.
    let id = session.breakpoints().iter().next().expect("entry").id;
    session.breakpoints_mut().set_enabled(id, false);
    assert!(!session.can_stop_at_seam(), "disabled entries are inert");

    // A watch entry alone never stops at a seam.
    session.breakpoints_mut().clear();
    session.breakpoints_mut().insert_watch("ACC");
    assert!(!session.can_stop_at_seam(), "watch-only is inert");

    // An enabled function entry is a seam stop.
    session.breakpoints_mut().clear();
    session.breakpoints_mut().insert_function("f");
    assert!(session.can_stop_at_seam());

    // Any stepping arming is a stop rule by itself.
    session.breakpoints_mut().clear();
    session.stop(seam_stop()).unwrap();
    session
        .resume(StepArming::StepOver { max_depth: 0 })
        .unwrap();
    assert!(session.can_stop_at_seam(), "a stepping arming is armed");

    // Terminated: never.
    session.exit(0).unwrap();
    assert!(!session.can_stop_at_seam());
}

#[test]
fn the_breakpoint_table_is_reachable_through_the_session() {
    let mut session = DebugSession::new();
    let id = session.breakpoints_mut().insert_line("a.sh", 9);
    assert_eq!(session.breakpoints().len(), 1);
    assert_eq!(session.breakpoints().get(id).expect("entry").hit_count, 0);
}

#[test]
fn exception_filters_round_trip_in_canonical_order() {
    let mut session = DebugSession::new();
    assert!(session.exception_filters().is_empty());
    session
        .set_exception_filters(vec!["parse-error".to_string(), "err-trap".to_string()])
        .expect("known ids");
    assert_eq!(session.exception_filters(), vec!["err-trap", "parse-error"]);
    assert!(session.exception_filter_covers(crate::debugger::event::ExceptionKind::ErrTrap));
    assert!(!session.exception_filter_covers(crate::debugger::event::ExceptionKind::Errexit));
    // Replacement is wholesale, not additive.
    session
        .set_exception_filters(Vec::<String>::new())
        .expect("empty selection");
    assert!(session.exception_filters().is_empty());
}

#[test]
fn exception_filters_reject_unknown_ids_as_a_batch() {
    let mut session = DebugSession::new();
    session
        .set_exception_filters(vec!["err-trap".to_string()])
        .unwrap();
    let rejected = session
        .set_exception_filters(vec!["set -e".to_string(), "bogus".to_string()])
        .expect_err("an unknown id rejects the batch");
    assert_eq!(rejected, vec!["bogus".to_string()]);
    assert_eq!(
        session.exception_filters(),
        vec!["err-trap"],
        "a rejected batch leaves the previous selection untouched"
    );
}

#[test]
fn error_display_is_human_text() {
    assert_eq!(
        SessionError::AlreadyTerminated.to_string(),
        "session has terminated"
    );
}

/// PLAN row 12: the site a producer records for an exception
/// stop is the site `exceptionInfo` answers with at that
/// stop — and the next, non-exception stop clears it, so no
/// stale site can ever be reported.
#[test]
fn an_exception_site_is_recorded_for_its_stop_and_cleared_by_the_next() {
    let mut session = DebugSession::new();
    assert_eq!(session.last_exception_site(), None);
    session.resume(StepArming::Continue).unwrap();
    let site = ExceptionSite {
        kind: ExceptionKind::Errexit,
        status: 1,
        location: Some(SourceLocation::new("a.sh", 3)),
    };
    session.note_exception_site(site.clone());
    session
        .stop(StopInfo {
            reason: StopReason::Exception(ExceptionKind::Errexit),
            location: site.location.clone(),
            seam: None,
            frame_depth: 0,
            command_text: None,
        })
        .unwrap();
    assert_eq!(session.last_exception_site(), Some(&site));
    session.resume(StepArming::Continue).unwrap();
    session.stop(seam_stop()).unwrap();
    assert_eq!(session.last_exception_site(), None);
}
