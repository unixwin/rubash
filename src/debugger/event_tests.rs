use super::{
    DebugEvent, ExceptionKind, ExceptionSite, FrameReturn, OutputStream, ReturnRoute, SeamKind,
    SourceLocation, StopInfo, StopReason, SynthesizedFrameKind, WatchChange,
};
use crate::debugger::breakpoints::{BreakpointResolution, BreakpointTable};

fn stop_at(seam: SeamKind) -> DebugEvent {
    DebugEvent::Stopped(StopInfo {
        reason: StopReason::Step,
        location: Some(SourceLocation::new("a.sh", 3)),
        seam: Some(seam),
        frame_depth: 0,
        command_text: Some("echo hi".to_string()),
    })
}

#[test]
fn entry_stop_info_has_no_seam_facts_yet() {
    let info = StopInfo::entry();
    assert_eq!(info.reason, StopReason::Entry);
    assert_eq!(info.location, None);
    assert_eq!(info.seam, None);
    assert_eq!(info.command_text, None);
}

#[test]
fn stopped_catalogue_id_distinguishes_entry_seams() {
    assert_eq!(stop_at(SeamKind::SimpleCommand).catalogue_id(), "DE-02");
    assert_eq!(stop_at(SeamKind::FunctionEntry).catalogue_id(), "DE-03");
}

#[test]
fn every_catalogue_variant_maps_to_its_id() {
    let mut table = BreakpointTable::new();
    let id = table.insert_line("a.sh", 1);
    let cases: Vec<(DebugEvent, &str)> = vec![
        (DebugEvent::SessionStarted, "DE-01"),
        (
            DebugEvent::FrameReturned(FrameReturn {
                function: Some("f".to_string()),
                frame_depth: 1,
                status: 0,
                route: ReturnRoute::EntrySkipped,
            }),
            "DE-04",
        ),
        (
            DebugEvent::WatchChanged(WatchChange {
                id,
                expression: "x".to_string(),
                old_value: Some("1".to_string()),
                new_value: Some("2".to_string()),
            }),
            "DE-05",
        ),
        (
            DebugEvent::ExceptionSite(ExceptionSite {
                kind: ExceptionKind::ParseError,
                status: 2,
                location: None,
            }),
            "DE-06",
        ),
        (DebugEvent::AsyncStopServiced, "DE-07"),
        (DebugEvent::DebuggeeDied { signal: 9 }, "DE-08"),
        (DebugEvent::SessionExited { status: 3 }, "DE-09"),
        (
            DebugEvent::OutputProduced {
                stream: OutputStream::Stderr,
                text: "boom".to_string(),
            },
            "DE-10",
        ),
        (
            DebugEvent::BreakpointResolved {
                id,
                resolution: BreakpointResolution::Pending,
            },
            "DE-11",
        ),
        (
            DebugEvent::SynthesizedFrameEntered {
                kind: SynthesizedFrameKind::CommandSubstitution,
                depth: 2,
            },
            "DE-12",
        ),
        (
            DebugEvent::SynthesizedFrameExited {
                kind: SynthesizedFrameKind::Subshell,
                depth: 1,
            },
            "DE-12",
        ),
    ];
    for (event, expected) in cases {
        assert_eq!(event.catalogue_id(), expected, "event: {event:?}");
    }
}

#[test]
fn source_location_equality_is_by_identity_and_line() {
    assert_eq!(
        SourceLocation::new("lib.sh", 20),
        SourceLocation::new("lib.sh", 20)
    );
    assert_ne!(
        SourceLocation::new("lib.sh", 20),
        SourceLocation::new("lib.sh", 21)
    );
    assert_ne!(
        SourceLocation::new("lib.sh", 20),
        SourceLocation::new("other.sh", 20)
    );
}
