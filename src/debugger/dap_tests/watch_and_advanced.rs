use super::*;

// ---------------------------------------------------------------------
// Watch, write-back, terminate, pause (brief items 3-4)
// ---------------------------------------------------------------------

/// Watch over DAP (row-10 deliverable 3's protocol face): an
/// `evaluate` in the watch context registers the expression in
/// the session's watch table; the §5.4 stop-and-diff then
/// tracks it — a step over the changing line stops with reason
/// `data breakpoint` and the banner arrives as a console
/// output event before the stopped event.
#[test]
fn dap_watch_registration_step_diff_and_banner() {
    let _span = GateTestSpan::new();
    let program = program_file("watch", "V=one\nW=1\nV=two\necho \"V=$V\"\n");
    let (mut client, server) = start_server(DapLaunchPreset::default());
    handshake(
        &mut client,
        &program,
        vec![("stopOnEntry", Json::Bool(false))],
    );
    client.ok(
        "setBreakpoints",
        Json::obj(vec![
            (
                "source",
                Json::obj(vec![("path", Json::from(program.clone()))]),
            ),
            (
                "breakpoints",
                Json::Array(vec![Json::obj(vec![("line", Json::Int(2))])]),
            ),
        ]),
    );
    client.ok("configurationDone", Json::obj(vec![]));
    client.take_event("stopped");

    // Register the watch at the line-2 stop; it evaluates to
    // the current value, and the baseline is this stop.
    let body = client.ok(
        "evaluate",
        Json::obj(vec![
            ("expression", Json::from("V")),
            ("context", Json::from("watch")),
        ]),
    );
    assert_eq!(s(&body, "result"), "one");

    // A step that does not touch V: a plain step stop, no
    // banner (the transcript holds no console output).
    client.ok("next", Json::obj(vec![]));
    let stopped = client.take_event("stopped");
    assert_eq!(s(&stopped, "reason"), "step");
    assert!(
        !client.log.iter().any(|m| is_event(m, "output")
            && m.get("body")
                .and_then(|body| body.get("category"))
                .and_then(Json::as_str)
                == Some("console")),
        "no banner for an unchanged watch"
    );

    // The step over `V=two` fires the diff: console banner
    // first, then the stopped event with the watch reason.
    client.ok("next", Json::obj(vec![]));
    let banner = client.take_event("output");
    assert_eq!(s(&banner, "category"), "console");
    assert_eq!(s(&banner, "output"), "watch: V 'one' → 'two'\n");
    let stopped = client.take_event("stopped");
    assert_eq!(s(&stopped, "reason"), "data breakpoint");

    client.ok("continue", Json::obj(vec![]));
    let (outputs, exit_code) = client.collect_outputs_until_terminated();
    assert_eq!(exit_code, 0);
    assert_eq!(outputs, vec![("stdout".to_string(), "V=two\n".to_string())]);
    client.ok("disconnect", Json::obj(vec![]));
    assert_eq!(server.join().expect("server thread"), 0);
}

/// Carrier-carrying values on the watch / hover faces
/// (rubash#3074): the snapshot holds V's value in storage form
/// (a `U+E400` carrier pair for the U+E314 char, a `U+E000`
/// pair for the ESC byte), but every rendered face decodes at
/// the render boundary — the watch registration's result, the
/// hover answer for the bare name, and the step-diff banner
/// all carry the decoded value. The program pins
/// `LC_ALL=C.UTF-8` on its first line: under a non-UTF-8 locale the
/// `$'\u...'` escape stays literal by design (GNU u32tocesc fallback,
/// rubash#353/#1837), which is an environment property of the runner,
/// not this face's behaviour.
#[test]
fn dap_watch_and_hover_render_decoded_carrier_values() {
    let _span = GateTestSpan::new();
    let program = program_file(
        "watchdecode",
        "LC_ALL=C.UTF-8\nV=$'\\uE314'\nW=1\nV=$'A\\033B'\necho done\n",
    );
    let (mut client, server) = start_server(DapLaunchPreset::default());
    handshake(
        &mut client,
        &program,
        vec![("stopOnEntry", Json::Bool(false))],
    );
    client.ok(
        "setBreakpoints",
        Json::obj(vec![
            (
                "source",
                Json::obj(vec![("path", Json::from(program.clone()))]),
            ),
            (
                "breakpoints",
                Json::Array(vec![Json::obj(vec![("line", Json::Int(3))])]),
            ),
        ]),
    );
    client.ok("configurationDone", Json::obj(vec![]));
    client.take_event("stopped");

    // The watch registration evaluates to the decoded value.
    let body = client.ok(
        "evaluate",
        Json::obj(vec![
            ("expression", Json::from("V")),
            ("context", Json::from("watch")),
        ]),
    );
    assert_eq!(s(&body, "result"), "\u{E314}");

    // A hover over the bare name answers the same decoded value.
    let body = client.ok(
        "evaluate",
        Json::obj(vec![
            ("expression", Json::from("V")),
            ("context", Json::from("hover")),
        ]),
    );
    assert_eq!(s(&body, "result"), "\u{E314}");

    // A step that does not touch V: no banner.
    client.ok("next", Json::obj(vec![]));
    let stopped = client.take_event("stopped");
    assert_eq!(s(&stopped, "reason"), "step");

    // The step over the ESC-carrying assignment fires the diff;
    // the banner quotes both values decoded.
    client.ok("next", Json::obj(vec![]));
    let banner = client.take_event("output");
    assert_eq!(s(&banner, "category"), "console");
    assert_eq!(s(&banner, "output"), "watch: V '\u{E314}' → 'A\u{1B}B'\n");
    let stopped = client.take_event("stopped");
    assert_eq!(s(&stopped, "reason"), "data breakpoint");

    client.ok("continue", Json::obj(vec![]));
    let (_, exit_code) = client.collect_outputs_until_terminated();
    assert_eq!(exit_code, 0);
    client.ok("disconnect", Json::obj(vec![]));
    assert_eq!(server.join().expect("server thread"), 0);
}

/// Write-back over DAP (§7.6 through the session core): a
/// setVariable at a stop changes the debuggee's variable
/// through the real assignment path — the script itself prints
/// the new value after continue — and a readonly write is
/// refused with the path's own error.
#[test]
fn dap_set_variable_writeback_and_readonly_refusal() {
    let _span = GateTestSpan::new();
    let program = program_file(
        "writeback",
        "MSG=hello\ndeclare -r LOCKED=yes\necho \"MSG=$MSG\"\n",
    );
    let (mut client, server) = start_server(DapLaunchPreset::default());
    handshake(
        &mut client,
        &program,
        vec![("stopOnEntry", Json::Bool(false))],
    );
    client.ok(
        "setBreakpoints",
        Json::obj(vec![
            (
                "source",
                Json::obj(vec![("path", Json::from(program.clone()))]),
            ),
            (
                "breakpoints",
                Json::Array(vec![Json::obj(vec![("line", Json::Int(3))])]),
            ),
        ]),
    );
    client.ok("configurationDone", Json::obj(vec![]));
    client.take_event("stopped");
    let trace = client.ok("stackTrace", Json::obj(vec![]));
    let frames = trace
        .get("stackFrames")
        .and_then(Json::as_array)
        .expect("frames");
    let scopes = client.ok(
        "scopes",
        Json::obj(vec![("frameId", Json::Int(i(&frames[0], "id")))]),
    );
    let scope_list = scopes
        .get("scopes")
        .and_then(Json::as_array)
        .expect("scopes");
    let globals_ref = scope_list
        .iter()
        .find(|scope| s(scope, "name") == "Globals")
        .map(|scope| i(scope, "variablesReference"))
        .expect("globals scope");

    let body = client.ok(
        "setVariable",
        Json::obj(vec![
            ("variablesReference", Json::Int(globals_ref)),
            ("name", Json::from("MSG")),
            ("value", Json::from("goodbye")),
        ]),
    );
    assert_eq!(s(&body, "value"), "goodbye");

    // The readonly refusal is the real path's own answer.
    let response = client.command(
        "setVariable",
        Json::obj(vec![
            ("variablesReference", Json::Int(globals_ref)),
            ("name", Json::from("LOCKED")),
            ("value", Json::from("nope")),
        ]),
    );
    assert_eq!(response.get("success").and_then(Json::as_bool), Some(false));

    client.ok("continue", Json::obj(vec![]));
    let (outputs, exit_code) = client.collect_outputs_until_terminated();
    assert_eq!(exit_code, 0);
    // The refused write-back also left the real path's own
    // diagnostic on the debuggee's stderr (drained when the
    // evaluation was answered, ahead of the final output):
    // the write travels the real assignment path, diagnostics
    // included — that is what "no debugger-private write
    // path" means on the wire.
    assert_eq!(
        outputs,
        vec![
            (
                "stderr".to_string(),
                format!(
                    "{}: line 1: LOCKED: readonly variable\n",
                    canonical_string(&program)
                )
            ),
            ("stdout".to_string(), "MSG=goodbye\n".to_string()),
        ]
    );
    client.ok("disconnect", Json::obj(vec![]));
    assert_eq!(server.join().expect("server thread"), 0);
}

/// The brief's closing beat: terminate at a stop ends the
/// debuggee with the signal status (128 + SIGTERM), reported
/// through exited + terminated, and the server exits with it.
#[test]
fn dap_terminate_at_a_stop_reports_signal_status() {
    let _span = GateTestSpan::new();
    let program = program_file("terminate", "A=1\nB=2\necho unreachable\n");
    let (mut client, server) = start_server(DapLaunchPreset::default());
    handshake(
        &mut client,
        &program,
        vec![("stopOnEntry", Json::Bool(false))],
    );
    client.ok(
        "setBreakpoints",
        Json::obj(vec![
            (
                "source",
                Json::obj(vec![("path", Json::from(program.clone()))]),
            ),
            (
                "breakpoints",
                Json::Array(vec![Json::obj(vec![("line", Json::Int(2))])]),
            ),
        ]),
    );
    client.ok("configurationDone", Json::obj(vec![]));
    client.take_event("stopped");
    client.ok("terminate", Json::obj(vec![]));
    let (_, exit_code) = client.collect_outputs_until_terminated();
    assert_eq!(exit_code, 143);
    client.ok("disconnect", Json::obj(vec![]));
    assert_eq!(server.join().expect("server thread"), 143);
}

/// Pause during a free run: the reader thread applies the
/// request to the session's asynchronous stop flag and the
/// boundary poll parks the debuggee (DE-07). The script is a
/// pure-builtin loop long enough for the reader thread to be
/// scheduled and land the pause (thousands of iterations),
/// short enough for a debug test suite (seconds, not
/// minutes) — no external binary, no sleep.
#[test]
fn dap_pause_during_a_free_run() {
    let _span = GateTestSpan::new();
    let program = program_file(
        "pause",
        "I=0\nwhile [ $I -lt 6000 ]; do I=$((I + 1)); done\necho \"done $I\"\n",
    );
    let (mut client, server) = start_server(DapLaunchPreset::default());
    handshake(&mut client, &program, vec![]);
    client.ok("configurationDone", Json::obj(vec![]));
    client.take_event("stopped"); // entry
    client.ok("continue", Json::obj(vec![]));
    let pause_seq = client.send_request("pause", Json::obj(vec![]));
    // The pause response is owed at the stop that services it;
    // the stopped event follows it.
    let response = client.take_response(pause_seq);
    assert_eq!(response.get("success").and_then(Json::as_bool), Some(true));
    let stopped = client.take_event("stopped");
    assert_eq!(s(&stopped, "reason"), "pause");
    client.ok("continue", Json::obj(vec![]));
    let (outputs, exit_code) = client.collect_outputs_until_terminated();
    assert_eq!(exit_code, 0);
    assert_eq!(
        outputs,
        vec![("stdout".to_string(), "done 6000\n".to_string())]
    );
    client.ok("disconnect", Json::obj(vec![]));
    assert_eq!(server.join().expect("server thread"), 0);
}

// ---------------------------------------------------------------------
// Watch wiring pins (the §5.4 pre-pass in debugger_serve_stop)
// ---------------------------------------------------------------------

use std::cell::RefCell;
use std::rc::Rc;

use crate::debugger::driver::{SessionDriver, StopLoop, StopLoopOutcome};
use crate::debugger::event::{DebugEvent, StopReason, WatchChange};
use crate::debugger::session::{DebugSession, StepArming};
use crate::executor::Executor;

/// What the scripted loop does at the entry stop.
enum EntryAction {
    None,
    Watch(String),
    WatchExpression(String),
    WatchThenDisable(String),
}

/// A stop loop that records stop reasons and DE-05 payloads,
/// applies one entry action, and resumes under a fixed arming.
struct WatchProbeLoop {
    action: EntryAction,
    arming: StepArming,
    stops: Rc<RefCell<Vec<StopReason>>>,
    changes: Rc<RefCell<Vec<WatchChange>>>,
    served_entry: bool,
}

impl StopLoop for WatchProbeLoop {
    fn serve(&mut self, session: &mut DebugSession) -> StopLoopOutcome {
        for event in session.drain_events() {
            if let DebugEvent::WatchChanged(change) = event {
                self.changes.borrow_mut().push(change);
            }
        }
        if let Some(stop) = session.last_stop() {
            self.stops.borrow_mut().push(stop.reason);
        }
        if !self.served_entry {
            self.served_entry = true;
            match &self.action {
                EntryAction::None => {}
                EntryAction::Watch(name) => {
                    session.breakpoints_mut().insert_watch(name.clone());
                }
                EntryAction::WatchExpression(text) => {
                    session
                        .breakpoints_mut()
                        .insert_watch_expression(text.clone());
                }
                EntryAction::WatchThenDisable(name) => {
                    let id = session.breakpoints_mut().insert_watch(name.clone());
                    session.breakpoints_mut().set_enabled(id, false);
                }
            }
        }
        StopLoopOutcome::Resume(self.arming)
    }
}

struct WatchRun {
    status: i32,
    stops: Vec<StopReason>,
    changes: Vec<WatchChange>,
    executor: Executor,
}

fn run_watch_probe(name: &str, script: &str, action: EntryAction, arming: StepArming) -> WatchRun {
    let dir = std::env::temp_dir().join(format!(
        "rubash-150-dap-watch-{name}-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join(format!("{name}.sh"));
    std::fs::write(&path, script).expect("write script");
    let path = path.to_string_lossy().into_owned();
    // The path is interpolated into shell source: quoted, per
    // the row-9/consumer lesson (a bare Windows path loses its
    // backslashes to the lexer).
    let input = format!(". \"{path}\"\n");
    let stops = Rc::new(RefCell::new(Vec::new()));
    let changes = Rc::new(RefCell::new(Vec::new()));
    let driver = SessionDriver::new(
        DebugSession::new(),
        Box::new(WatchProbeLoop {
            action,
            arming,
            stops: stops.clone(),
            changes: changes.clone(),
            served_entry: false,
        }),
    );
    let mut executor = Executor::new();
    executor.install_debug_session(driver);
    let status = crate::script_driver::run_source(&mut executor, &input, false);
    WatchRun {
        status,
        stops: stops.take(),
        changes: changes.take(),
        executor,
    }
}

/// Announcement model: a change that coincides with a
/// breakpoint stop is announced (DE-05) at that stop; the stop
/// keeps its own reason.
#[test]
fn watch_prepass_announces_change_at_a_breakpoint_stop() {
    let _span = GateTestSpan::new();
    let run = run_watch_probe_with_breakpoint();
    assert_eq!(run.status, 0);
    assert_eq!(run.stops.len(), 2);
    assert!(matches!(run.stops[1], StopReason::Breakpoint(_)));
    assert_eq!(run.changes.len(), 1);
    assert_eq!(run.changes[0].old_value, None);
    assert_eq!(run.changes[0].new_value.as_deref(), Some("1"));
    assert_eq!(run.changes[0].expression, "V");
}

fn run_watch_probe_with_breakpoint() -> WatchRun {
    let dir = std::env::temp_dir().join(format!(
        "rubash-150-dap-watch-announce2-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("announce2.sh");
    std::fs::write(&path, "V=1\nV=2\nV=3\n").expect("write script");
    let path = path.to_string_lossy().into_owned();
    let input = format!(". \"{path}\"\n");
    let stops = Rc::new(RefCell::new(Vec::new()));
    let changes = Rc::new(RefCell::new(Vec::new()));
    let mut session = DebugSession::new();
    session.set_line_breakpoint(path.clone(), 2);
    // The watch is registered before the run, so the entry
    // stop's pre-pass establishes its baseline (V unset); a
    // watch inserted during a serve only baselines at the
    // NEXT stop — that stop's pre-pass already ran.
    session.breakpoints_mut().insert_watch("V".to_string());
    let driver = SessionDriver::new(
        session,
        Box::new(WatchProbeLoop {
            action: EntryAction::None,
            arming: StepArming::Continue,
            stops: stops.clone(),
            changes: changes.clone(),
            served_entry: false,
        }),
    );
    let mut executor = Executor::new();
    executor.install_debug_session(driver);
    let status = crate::script_driver::run_source(&mut executor, &input, false);
    WatchRun {
        status,
        stops: stops.take(),
        changes: changes.take(),
        executor,
    }
}

/// Baseline + quiet: the first step stop after registration
/// diffs against the entry-stop baseline (unset → the value);
/// later stops where the value does not move stay silent.
#[test]
fn watch_prepass_baseline_then_quiet_when_unchanged() {
    let _span = GateTestSpan::new();
    let run = run_watch_probe(
        "baseline",
        "V=1\nW=2\nX=3\n",
        EntryAction::Watch("V".to_string()),
        StepArming::StepInto,
    );
    assert_eq!(run.status, 0);
    assert!(run.stops.len() >= 3, "stops: {:?}", run.stops);
    assert_eq!(run.changes.len(), 1);
    assert_eq!(run.changes[0].old_value, None);
    assert_eq!(run.changes[0].new_value.as_deref(), Some("1"));
}

/// An element write to a watched array is detected between
/// stops (the tracked-name freshness path and the rendered
/// comparison agree on the outcome).
#[test]
fn watch_prepass_detects_array_element_write() {
    let _span = GateTestSpan::new();
    let dir =
        std::env::temp_dir().join(format!("rubash-150-dap-watch-array-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("array.sh");
    std::fs::write(&path, "A=(x y)\nA[1]=z\necho done\n").expect("write script");
    let path = path.to_string_lossy().into_owned();
    let input = format!(". \"{path}\"\n");
    let stops = Rc::new(RefCell::new(Vec::new()));
    let changes = Rc::new(RefCell::new(Vec::new()));
    let mut session = DebugSession::new();
    session.set_line_breakpoint(path.clone(), 2);
    session.set_line_breakpoint(path.clone(), 3);
    // Registered before the run (see the announce pin): the
    // entry stop baselines A as unset.
    session.breakpoints_mut().insert_watch("A".to_string());
    let driver = SessionDriver::new(
        session,
        Box::new(WatchProbeLoop {
            action: EntryAction::None,
            arming: StepArming::Continue,
            stops: stops.clone(),
            changes: changes.clone(),
            served_entry: false,
        }),
    );
    let mut executor = Executor::new();
    executor.install_debug_session(driver);
    let status = crate::script_driver::run_source(&mut executor, &input, false);
    assert_eq!(status, 0);
    assert_eq!(stops.borrow().len(), 3);
    let changes = changes.borrow();
    assert_eq!(changes.len(), 2, "changes: {changes:?}");
    // The first change is the array's creation; the second is
    // the element write alone, and the rendering shows it.
    assert_eq!(changes[0].old_value, None);
    assert_eq!(changes[1].old_value.as_deref(), Some("([0]=x [1]=y)"));
    assert_eq!(changes[1].new_value.as_deref(), Some("([0]=x [1]=z)"));
}

/// A disabled watch is skipped by the pre-pass entirely.
#[test]
fn watch_prepass_skips_disabled_entries() {
    let _span = GateTestSpan::new();
    let run = run_watch_probe(
        "disabled",
        "V=1\nV=2\n",
        EntryAction::WatchThenDisable("V".to_string()),
        StepArming::StepInto,
    );
    assert_eq!(run.status, 0);
    assert!(run.changes.is_empty(), "changes: {:?}", run.changes);
}

/// A rejected watch expression is skipped and marked by its
/// absence (§7.5): it never diffs, never executes, and the run
/// is unaffected.
#[test]
fn watch_prepass_rejected_expression_never_diffs() {
    let _span = GateTestSpan::new();
    let run = run_watch_probe(
        "rejected",
        "V=1\nV=2\n",
        EntryAction::WatchExpression("$(echo boo)".to_string()),
        StepArming::StepInto,
    );
    assert_eq!(run.status, 0);
    assert!(run.changes.is_empty(), "changes: {:?}", run.changes);
    assert_eq!(run.executor.get_env("V"), Some("2"));
}

/// The design's documented limit (§5.4): a watch alone never
/// keeps the consult awake — with no other entries the run is
/// free after the entry stop, produces no further stops, and
/// reports no changes even though the variable moved.
#[test]
fn watch_only_table_stays_inert_between_stops() {
    let _span = GateTestSpan::new();
    let run = run_watch_probe(
        "inert",
        "V=1\nV=2\nDONE=yes\n",
        EntryAction::Watch("V".to_string()),
        StepArming::Continue,
    );
    assert_eq!(run.status, 0);
    assert_eq!(run.stops, vec![StopReason::Entry]);
    assert!(run.changes.is_empty());
    assert_eq!(run.executor.get_env("DONE"), Some("yes"));
}

// ---------------------------------------------------------------------
// KPI (row-9 residual): the step-echo loop through the real
// adapter. Ignored: run explicitly, release mode. Numbers are
// archived in the row-10 REPORT with their caliber; nothing
// here asserts a timing bound.
// ---------------------------------------------------------------------

#[test]
#[ignore = "KPI harness (row 10): run explicitly with --release --nocapture"]
fn dap_kpi_4500_line_step_echo() {
    let _span = GateTestSpan::new();
    let mut script = String::from("ACC=0\n");
    for _ in 0..4498 {
        script.push_str("ACC=$((ACC+1))\n");
    }
    script.push_str("DONE=$ACC\n");
    let program = program_file("kpi4500", &script);

    for round in 1..=2 {
        let (mut client, server) = start_server(DapLaunchPreset::default());
        handshake(&mut client, &program, vec![]);
        let started = std::time::Instant::now();
        client.ok("configurationDone", Json::obj(vec![]));
        // The conversation is a strict alternation — a stopped
        // event, answered by `next` — until the run ends and
        // exited/terminated close it. (On this flat script the
        // adapter's `next` arms StepOver, which stops at every
        // line exactly as row 9's StepInto echo did.)
        let mut stops = 0usize;
        let mut exit_code: Option<i64> = None;
        loop {
            let message = client.pump_one();
            if is_event(&message, "stopped") {
                stops += 1;
                client.send_request("next", Json::obj(vec![]));
            } else if is_event(&message, "exited") {
                exit_code = message
                    .get("body")
                    .and_then(|body| body.get("exitCode"))
                    .and_then(Json::as_i64);
            } else if is_event(&message, "terminated") {
                break;
            }
        }
        let elapsed = started.elapsed();
        assert_eq!(exit_code, Some(0));
        // Entry stop + the source command's own seam + one stop
        // per file line: 4502. Row 9's harness ran the script as
        // the top-level input (no source seam), hence its 4501;
        // the per-stop figures remain directly comparable.
        assert_eq!(stops, 4502, "entry + source seam + one stop per line");
        println!(
            "KPI dap step-echo round {round}: {elapsed:?} for 4502 stops ({:.3} ms/stop)",
            elapsed.as_secs_f64() * 1000.0 / 4502.0
        );
        client.ok("disconnect", Json::obj(vec![]));
        assert_eq!(server.join().expect("server thread"), 0);
    }
}

// ---------------------------------------------------------------------
// Capability backing fixtures (every claimed flag has one)
// ---------------------------------------------------------------------

/// supportsConditionalBreakpoints: a condition on a line
/// breakpoint is the engine's own full-power condition
/// evaluation (§5.3) — the stop lands only on the pass where
/// the condition holds.
#[test]
fn dap_conditional_breakpoint_stops_only_when_the_condition_holds() {
    let _span = GateTestSpan::new();
    let program = program_file(
        "conditional",
        "I=0\nwhile [ $I -lt 5 ]; do\n  I=$((I + 1))\ndone\necho \"I=$I\"\n",
    );
    let (mut client, server) = start_server(DapLaunchPreset::default());
    handshake(
        &mut client,
        &program,
        vec![("stopOnEntry", Json::Bool(false))],
    );
    let body = client.ok(
        "setBreakpoints",
        Json::obj(vec![
            (
                "source",
                Json::obj(vec![("path", Json::from(program.clone()))]),
            ),
            (
                "breakpoints",
                Json::Array(vec![Json::obj(vec![
                    ("line", Json::Int(3)),
                    ("condition", Json::from("[ $I -eq 2 ]")),
                ])]),
            ),
        ]),
    );
    let entries = body
        .get("breakpoints")
        .and_then(Json::as_array)
        .expect("entries");
    assert!(b(&entries[0], "verified"));
    client.ok("configurationDone", Json::obj(vec![]));
    let stopped = client.take_event("stopped");
    assert_eq!(s(&stopped, "reason"), "breakpoint");
    // The stop is the pass where I is exactly 2.
    let body = client.ok(
        "evaluate",
        Json::obj(vec![
            ("expression", Json::from("$I")),
            ("context", Json::from("repl")),
        ]),
    );
    assert_eq!(s(&body, "result"), "2");
    client.ok("continue", Json::obj(vec![]));
    let (outputs, exit_code) = client.collect_outputs_until_terminated();
    assert_eq!(exit_code, 0);
    assert_eq!(outputs, vec![("stdout".to_string(), "I=5\n".to_string())]);
    client.ok("disconnect", Json::obj(vec![]));
    assert_eq!(server.join().expect("server thread"), 0);
}

/// supportsFunctionBreakpoints: a function breakpoint on a
/// program-defined function verifies at configuration time
/// (the launch pre-registered view proves it) and stops at
/// the call with the function reason; an unknown name stays
/// pending and is not an error.
#[test]
fn dap_function_breakpoints_verify_and_hit() {
    let _span = GateTestSpan::new();
    let program = program_file(
        "funcbp",
        "greet() {\n  echo \"in greet\"\n}\ngreet\necho after\n",
    );
    let (mut client, server) = start_server(DapLaunchPreset::default());
    handshake(
        &mut client,
        &program,
        vec![("stopOnEntry", Json::Bool(false))],
    );
    let body = client.ok(
        "setFunctionBreakpoints",
        Json::obj(vec![(
            "breakpoints",
            Json::Array(vec![
                Json::obj(vec![("name", Json::from("greet"))]),
                Json::obj(vec![("name", Json::from("nosuch"))]),
            ]),
        )]),
    );
    let entries = body
        .get("breakpoints")
        .and_then(Json::as_array)
        .expect("entries");
    assert!(b(&entries[0], "verified"));
    assert!(!b(&entries[1], "verified"));
    assert!(s(&entries[1], "message").starts_with("pending"));
    client.ok("configurationDone", Json::obj(vec![]));
    let stopped = client.take_event("stopped");
    assert_eq!(s(&stopped, "reason"), "function breakpoint");
    // An unsupported request at a stop is a clean error, and
    // the session is undisturbed by it.
    let response = client.command("restart", Json::obj(vec![]));
    assert_eq!(response.get("success").and_then(Json::as_bool), Some(false));
    assert!(s(&response, "message").contains("unsupported request"));
    client.ok("continue", Json::obj(vec![]));
    let (outputs, exit_code) = client.collect_outputs_until_terminated();
    assert_eq!(exit_code, 0);
    assert_eq!(
        outputs,
        vec![("stdout".to_string(), "in greet\nafter\n".to_string())]
    );
    client.ok("disconnect", Json::obj(vec![]));
    assert_eq!(server.join().expect("server thread"), 0);
}

/// attach without a program is refused with the design's
/// reason (§13: background jobs are separate OS processes).
#[test]
fn dap_attach_without_a_program_is_refused_with_a_reason() {
    let _span = GateTestSpan::new();
    let (mut client, server) = start_server(DapLaunchPreset::default());
    client.ok("initialize", Json::obj(vec![]));
    let response = client.command("attach", Json::obj(vec![]));
    assert_eq!(response.get("success").and_then(Json::as_bool), Some(false));
    assert!(
        s(&response, "message").contains("launch-equivalent"),
        "message: {}",
        s(&response, "message")
    );
    client.ok("disconnect", Json::obj(vec![]));
    assert_eq!(server.join().expect("server thread"), 1);
}

/// A noDebug launch runs the program plainly through the
/// adapter: no stops, output events still flow, and the
/// termination pair closes the conversation.
#[test]
fn dap_no_debug_launch_runs_plainly() {
    let _span = GateTestSpan::new();
    let program = program_file("nodebug", "echo plain\n");
    let (mut client, server) = start_server(DapLaunchPreset::default());
    handshake(&mut client, &program, vec![("noDebug", Json::Bool(true))]);
    client.ok("configurationDone", Json::obj(vec![]));
    let (outputs, exit_code) = client.collect_outputs_until_terminated();
    assert_eq!(exit_code, 0);
    assert_eq!(outputs, vec![("stdout".to_string(), "plain\n".to_string())]);
    assert!(
        !client.log.iter().any(|m| is_event(m, "stopped")),
        "no stops in a noDebug run"
    );
    client.ok("disconnect", Json::obj(vec![]));
    assert_eq!(server.join().expect("server thread"), 0);
}

// ---------------------------------------------------------------------
// PLAN row 12: the DE-06 exception-site producers, DAP face.
// A selected filter parks the run with stopped reason
// "exception"; `exceptionInfo` names the recorded site; the
// pending engine action still runs after `continue`.
// ---------------------------------------------------------------------

#[test]
fn dap_err_trap_exception_stop_reports_and_parks() {
    let _span = GateTestSpan::new();
    let program = program_file("errsite", "trap 'echo TRAPPED' ERR\nfalse\necho after\n");
    let (mut client, server) = start_server(DapLaunchPreset::default());
    handshake(&mut client, &program, vec![]);
    client.ok(
        "setExceptionBreakpoints",
        Json::obj(vec![("filters", Json::Array(vec![Json::from("err-trap")]))]),
    );
    client.ok("configurationDone", Json::obj(vec![]));
    let stopped = client.take_event("stopped");
    assert_eq!(s(&stopped, "reason"), "entry");
    client.ok("continue", Json::obj(vec![]));
    let stopped = client.take_event("stopped");
    assert_eq!(s(&stopped, "reason"), "exception");
    // exceptionInfo names the site the session parked at.
    let info = client.ok("exceptionInfo", Json::obj(vec![("threadId", Json::Int(1))]));
    assert_eq!(
        info.get("exceptionId").and_then(Json::as_str),
        Some("err-trap")
    );
    let message = info
        .get("details")
        .and_then(|details| details.get("message"))
        .and_then(Json::as_str)
        .unwrap_or("");
    assert!(
        message.contains("ERR trap") && message.contains("status 1"),
        "exceptionInfo message: {message}"
    );
    client.ok("continue", Json::obj(vec![]));
    let (outputs, exit_code) = client.collect_outputs_until_terminated();
    assert_eq!(exit_code, 0);
    // The DE-06 console note arrived first; the trap action ran
    // after the resume; the script then completed. The capture
    // drain may merge adjacent stdout into one chunk, so the
    // assertions are chunk-robust: order by first chunk that
    // carries the text, and compare the joined stdout whole.
    let console_at = outputs
        .iter()
        .position(|(category, text)| {
            category == "console" && text.contains("exception site: ERR trap (status 1)")
        })
        .expect("the DE-06 console note is emitted");
    let trapped_at = outputs
        .iter()
        .position(|(category, text)| category == "stdout" && text.contains("TRAPPED"))
        .expect("the trap action ran after the resume");
    assert!(
        console_at < trapped_at,
        "the note precedes the trap action: {outputs:?}"
    );
    let joined_stdout: String = outputs
        .iter()
        .filter(|(category, _)| category == "stdout")
        .map(|(_, text)| text.as_str())
        .collect();
    assert_eq!(
        joined_stdout, "TRAPPED\nafter\n",
        "the trap action ran, then the script completed"
    );
    client.ok("disconnect", Json::obj(vec![]));
    assert_eq!(server.join().expect("server thread"), 0);
}

#[test]
fn dap_errexit_exception_stop_and_wrong_filter_passes_through() {
    let _span = GateTestSpan::new();
    let script = "set -e\nX=7\nfalse\necho unreachable\n";
    // The matching filter parks the run at the errexit site.
    let program = program_file("errexitsite", script);
    let (mut client, server) = start_server(DapLaunchPreset::default());
    handshake(&mut client, &program, vec![]);
    client.ok(
        "setExceptionBreakpoints",
        Json::obj(vec![("filters", Json::Array(vec![Json::from("set -e")]))]),
    );
    client.ok("configurationDone", Json::obj(vec![]));
    let stopped = client.take_event("stopped");
    assert_eq!(s(&stopped, "reason"), "entry");
    client.ok("continue", Json::obj(vec![]));
    let stopped = client.take_event("stopped");
    assert_eq!(s(&stopped, "reason"), "exception");
    let info = client.ok("exceptionInfo", Json::obj(vec![("threadId", Json::Int(1))]));
    assert_eq!(
        info.get("exceptionId").and_then(Json::as_str),
        Some("set -e")
    );
    client.ok("continue", Json::obj(vec![]));
    let (outputs, exit_code) = client.collect_outputs_until_terminated();
    assert_eq!(exit_code, 1, "the errexit exit still happens");
    assert!(
        outputs
            .iter()
            .all(|(_, text)| !text.contains("unreachable")),
        "the line after the failing command never runs: {outputs:?}"
    );
    // One death, one report: the frames the exit unwinds
    // through (the `.` that sourced this program, here) must
    // not re-report the site the origin frame already parked.
    let notes = outputs
        .iter()
        .filter(|(category, text)| {
            category == "console" && text.contains("exception site: errexit (status 1)")
        })
        .count();
    assert_eq!(notes, 1, "one exception note per death: {outputs:?}");
    client.ok("disconnect", Json::obj(vec![]));
    assert_eq!(server.join().expect("server thread"), 1);

    // A filter naming a different kind does not park this run:
    // it terminates straight through with the same status.
    let program = program_file("errexitother", script);
    let (mut client, server) = start_server(DapLaunchPreset::default());
    handshake(&mut client, &program, vec![]);
    client.ok(
        "setExceptionBreakpoints",
        Json::obj(vec![(
            "filters",
            Json::Array(vec![Json::from("parse-error")]),
        )]),
    );
    client.ok("configurationDone", Json::obj(vec![]));
    let stopped = client.take_event("stopped");
    assert_eq!(s(&stopped, "reason"), "entry");
    client.ok("continue", Json::obj(vec![]));
    let (_, exit_code) = client.collect_outputs_until_terminated();
    assert_eq!(exit_code, 1);
    client.ok("disconnect", Json::obj(vec![]));
    assert_eq!(server.join().expect("server thread"), 1);
}

#[test]
fn dap_parse_error_exception_stop() {
    let _span = GateTestSpan::new();
    let program = program_file("parsesite", "echo before\necho )\necho after\n");
    let (mut client, server) = start_server(DapLaunchPreset::default());
    handshake(&mut client, &program, vec![]);
    client.ok(
        "setExceptionBreakpoints",
        Json::obj(vec![(
            "filters",
            Json::Array(vec![Json::from("parse-error")]),
        )]),
    );
    client.ok("configurationDone", Json::obj(vec![]));
    let stopped = client.take_event("stopped");
    assert_eq!(s(&stopped, "reason"), "entry");
    client.ok("continue", Json::obj(vec![]));
    let stopped = client.take_event("stopped");
    assert_eq!(s(&stopped, "reason"), "exception");
    let info = client.ok("exceptionInfo", Json::obj(vec![("threadId", Json::Int(1))]));
    assert_eq!(
        info.get("exceptionId").and_then(Json::as_str),
        Some("parse-error")
    );
    client.ok("continue", Json::obj(vec![]));
    let (outputs, exit_code) = client.collect_outputs_until_terminated();
    assert_eq!(exit_code, 2, "the parse error still ends the run");
    assert!(
        outputs
            .iter()
            .any(|(category, text)| category == "stdout" && text.contains("before")),
        "the valid prefix ran: {outputs:?}"
    );
    assert!(
        outputs
            .iter()
            .any(|(category, text)| category == "stderr" && text.contains("syntax error")),
        "the diagnostic was emitted before the park: {outputs:?}"
    );
    assert!(
        outputs.iter().all(|(_, text)| !text.contains("after")),
        "the unit after the error never runs: {outputs:?}"
    );
    client.ok("disconnect", Json::obj(vec![]));
    assert_eq!(server.join().expect("server thread"), 2);
}
