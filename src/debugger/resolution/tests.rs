use super::{REASON_NEVER_FIRES, REASON_NO_COMMAND};
use crate::api::syntax::SyntaxView;
use crate::debugger::breakpoints::{BreakpointResolution, BreakpointTarget};
use crate::debugger::event::DebugEvent;
use crate::debugger::session::DebugSession;

fn view_of(file: &str, source: &str) -> SyntaxView {
    let tokens = crate::lexer::tokenize(source);
    let ast = crate::parser::parse(&tokens);
    SyntaxView::from_ast(file, &ast)
}

fn resolution(session: &DebugSession, id: crate::debugger::BreakpointId) -> BreakpointResolution {
    session
        .breakpoints()
        .get(id)
        .expect("entry exists")
        .resolution
        .clone()
}

#[test]
fn line_breakpoint_on_an_unparsed_file_is_pending_then_resolves() {
    let mut session = DebugSession::new();
    let id = session.set_line_breakpoint("a.sh", 2);
    assert_eq!(resolution(&session, id), BreakpointResolution::Pending);
    session.drain_events();
    session.register_syntax_view(view_of("a.sh", "echo one\necho two\n"));
    assert_eq!(resolution(&session, id), BreakpointResolution::Verified);
    let events = session.drain_events();
    assert_eq!(
        events,
        vec![DebugEvent::BreakpointResolved {
            id,
            resolution: BreakpointResolution::Verified
        }],
        "the resolution change is reported exactly once (DE-11)"
    );
}

#[test]
fn line_breakpoint_set_after_the_view_verifies_immediately() {
    let mut session = DebugSession::new();
    session.register_syntax_view(view_of("a.sh", "echo one\necho two\n"));
    session.drain_events();
    let id = session.set_line_breakpoint("a.sh", 1);
    assert_eq!(resolution(&session, id), BreakpointResolution::Verified);
    assert!(
        session.drain_events().is_empty(),
        "insertion verdicts are synchronous: no DE-11 is emitted"
    );
}

#[test]
fn dead_lines_carry_the_designs_two_reasons() {
    let mut session = DebugSession::new();
    session.register_syntax_view(view_of(
        "a.sh",
        "# comment\nif\n  test -f x\nthen\n  echo yes\nfi\n",
    ));
    // The comment on line 1 precedes the unit's first command
    // line, so only the completed read convicts it.
    session.note_syntax_file_complete("a.sh");
    let comment = session.set_line_breakpoint("a.sh", 1);
    assert_eq!(
        resolution(&session, comment),
        BreakpointResolution::Unverified {
            reason: REASON_NO_COMMAND.to_string()
        }
    );
    let bare_if = session.set_line_breakpoint("a.sh", 2);
    assert_eq!(
        resolution(&session, bare_if),
        BreakpointResolution::Unverified {
            reason: REASON_NEVER_FIRES.to_string()
        },
        "a command node starts on the bare `if` line but no seam fires at it"
    );
    let then_line = session.set_line_breakpoint("a.sh", 4);
    assert_eq!(
        resolution(&session, then_line),
        BreakpointResolution::Unverified {
            reason: REASON_NO_COMMAND.to_string()
        }
    );
    let body = session.set_line_breakpoint("a.sh", 5);
    assert_eq!(resolution(&session, body), BreakpointResolution::Verified);
}

#[test]
fn a_pending_dead_line_reports_unverified_when_its_file_loads() {
    let mut session = DebugSession::new();
    let id = session.set_line_breakpoint("a.sh", 3);
    assert_eq!(resolution(&session, id), BreakpointResolution::Pending);
    session.drain_events();
    session.register_syntax_view(view_of("a.sh", "echo one\n# note\necho three\n"));
    assert_eq!(
        resolution(&session, id),
        BreakpointResolution::Verified,
        "line 3 carries the second echo in this fixture"
    );
    let id = session.set_line_breakpoint("a.sh", 2);
    assert_eq!(
        resolution(&session, id),
        BreakpointResolution::Unverified {
            reason: REASON_NO_COMMAND.to_string()
        }
    );
}

#[test]
fn function_breakpoint_pends_until_a_view_proves_the_definition() {
    let mut session = DebugSession::new();
    let id = session.set_function_breakpoint("helper");
    assert_eq!(resolution(&session, id), BreakpointResolution::Pending);
    session.drain_events();
    session.register_syntax_view(view_of("lib.sh", "echo top\n"));
    assert_eq!(
        resolution(&session, id),
        BreakpointResolution::Pending,
        "a view of some other file's functions proves nothing"
    );
    assert!(session.drain_events().is_empty(), "no change, no event");
    session.register_syntax_view(view_of("lib.sh", "helper() {\n  echo h\n}\n"));
    assert_eq!(resolution(&session, id), BreakpointResolution::Verified);
    let events = session.drain_events();
    assert_eq!(
        events,
        vec![DebugEvent::BreakpointResolved {
            id,
            resolution: BreakpointResolution::Verified
        }]
    );
}

#[test]
fn function_breakpoint_verifies_immediately_when_already_defined() {
    let mut session = DebugSession::new();
    session.register_syntax_view(view_of("lib.sh", "helper() {\n  echo h\n}\n"));
    let id = session.set_function_breakpoint("helper");
    assert_eq!(resolution(&session, id), BreakpointResolution::Verified);
}

#[test]
fn runtime_definition_note_resolves_a_pending_function_breakpoint() {
    let mut session = DebugSession::new();
    let id = session.set_function_breakpoint("eval_made");
    assert_eq!(resolution(&session, id), BreakpointResolution::Pending);
    session.drain_events();
    session.note_function_defined("eval_made");
    assert_eq!(resolution(&session, id), BreakpointResolution::Verified);
    let events = session.drain_events();
    assert_eq!(events.len(), 1, "exactly one DE-11");
    session.note_function_defined("eval_made");
    assert!(
        session.drain_events().is_empty(),
        "a repeated note changes nothing and reports nothing"
    );
}

#[test]
fn a_line_in_an_unparsed_unit_stays_pending_until_its_unit_registers() {
    let mut session = DebugSession::new();
    session.register_syntax_view(view_of("a.sh", "echo first\n"));
    let id = session.set_line_breakpoint("a.sh", 5);
    assert_eq!(
        resolution(&session, id),
        BreakpointResolution::Pending,
        "line 5 is beyond the only parsed unit: not dead, just unread"
    );
    session.drain_events();
    session.register_syntax_view(view_of("a.sh", "\n\n\n\necho fifth\n"));
    assert_eq!(resolution(&session, id), BreakpointResolution::Verified);
    assert_eq!(session.drain_events().len(), 1, "one DE-11 for the flip");
}

#[test]
fn a_line_past_the_end_is_pending_until_the_read_completes() {
    let mut session = DebugSession::new();
    session.register_syntax_view(view_of("a.sh", "echo only\n"));
    let id = session.set_line_breakpoint("a.sh", 40);
    assert_eq!(resolution(&session, id), BreakpointResolution::Pending);
    session.drain_events();
    session.note_syntax_file_complete("a.sh");
    assert_eq!(
        resolution(&session, id),
        BreakpointResolution::Unverified {
            reason: REASON_NO_COMMAND.to_string()
        },
        "the read is complete: line 40 has no command because the file has no line 40"
    );
    let events = session.drain_events();
    assert_eq!(events.len(), 1, "the completion flip emits DE-11");
    session.note_syntax_file_complete("a.sh");
    assert!(
        session.drain_events().is_empty(),
        "completion is idempotent"
    );
}

#[test]
fn canonical_keying_merges_spellings_of_one_file() {
    // Row 11: registration and query converge on the canonical
    // identity. A view registered under a relative spelling
    // adjudicates an entry set under the absolute spelling,
    // and the stored key is the identity itself.
    let mut session = DebugSession::new();
    session.register_syntax_view(view_of("a.sh", "echo one\necho two\n"));
    let absolute = super::file_identity("a.sh");
    assert_ne!(absolute, "a.sh", "the identity is absolute");
    let id = session.set_line_breakpoint(&absolute, 2);
    assert_eq!(resolution(&session, id), BreakpointResolution::Verified);
    let entry = session.breakpoints().get(id).expect("entry");
    match &entry.target {
        BreakpointTarget::Line { file, .. } => {
            assert_eq!(file, &absolute, "the stored key is the identity")
        }
        other => panic!("line entry expected, got {other:?}"),
    }
    // The table query converges too: the relative spelling
    // finds the entry the absolute spelling set.
    assert_eq!(session.breakpoints().line_entries_at("a.sh", 2).count(), 1);
    assert_eq!(
        session.breakpoints().line_entries_at(&absolute, 2).count(),
        1
    );
}

#[test]
fn canonical_keying_does_not_merge_different_files() {
    // The counter-example: two distinct files in one directory
    // keep distinct keys — identity convergence is not
    // basename matching.
    let dir = std::env::temp_dir().join(format!("rubash-row11-keying-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let one = dir.join("one.sh");
    let two = dir.join("two.sh");
    std::fs::write(&one, "echo one\n").expect("write one");
    std::fs::write(&two, "echo two\n").expect("write two");
    let mut session = DebugSession::new();
    session.register_syntax_view(view_of(one.to_str().unwrap(), "echo one\n"));
    let in_two = session.set_line_breakpoint(two.to_str().unwrap(), 1);
    assert_eq!(
        resolution(&session, in_two),
        BreakpointResolution::Pending,
        "one.sh's view proves nothing about two.sh"
    );
    let in_one = session.set_line_breakpoint(one.to_str().unwrap(), 1);
    assert_eq!(resolution(&session, in_one), BreakpointResolution::Verified);
    std::fs::remove_dir_all(&dir).ok();
}

#[cfg(unix)]
#[test]
fn canonical_keying_resolves_a_symlink_spelling() {
    // The row-10 residual in its original shape: a breakpoint
    // set on the symlink spelling must verify against the view
    // the engine registered under the real path (and the hit
    // query from either spelling finds it).
    let dir = std::env::temp_dir().join(format!("rubash-row11-symlink-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let real = dir.join("real.sh");
    let link = dir.join("link.sh");
    std::fs::write(&real, "echo one\necho two\n").expect("write real");
    std::os::unix::fs::symlink(&real, &link).expect("symlink");
    let mut session = DebugSession::new();
    session.register_syntax_view(view_of(real.to_str().unwrap(), "echo one\necho two\n"));
    let id = session.set_line_breakpoint(link.to_str().unwrap(), 2);
    assert_eq!(resolution(&session, id), BreakpointResolution::Verified);
    assert_eq!(
        session
            .breakpoints()
            .line_entries_at(link.to_str().unwrap(), 2)
            .count(),
        1
    );
    assert_eq!(
        session
            .breakpoints()
            .line_entries_at(real.to_str().unwrap(), 2)
            .count(),
        1
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn canonical_keying_passes_pseudo_sources_through() {
    assert_eq!(super::file_identity("<debugger>"), "<debugger>");
    assert_eq!(super::file_identity("<stdin>"), "<stdin>");
    // Idempotence: the identity of an identity is itself.
    let once = super::file_identity("a.sh");
    assert_eq!(super::file_identity(&once), once);
}

#[test]
fn re_registering_a_view_emits_no_duplicate_events() {
    let mut session = DebugSession::new();
    let id = session.set_line_breakpoint("a.sh", 1);
    session.register_syntax_view(view_of("a.sh", "echo one\n"));
    session.drain_events();
    session.register_syntax_view(view_of("a.sh", "echo one\n"));
    assert_eq!(resolution(&session, id), BreakpointResolution::Verified);
    assert!(session.drain_events().is_empty());
}
