use super::*;

/// A stop loop that, at the first breakpoint stop matching
/// `at_line`, asks for one explicit evaluation of `text`, and
/// answers Continue everywhere else. Records every stop line.
struct EvalOnceLoop {
    file: String,
    bp_lines: Vec<u32>,
    at_line: u32,
    text: String,
    fired: Rc<RefCell<bool>>,
    stops: Rc<RefCell<Vec<StopRecord>>>,
    events: Rc<RefCell<Vec<DebugEvent>>>,
}

impl StopLoop for EvalOnceLoop {
    fn serve(&mut self, session: &mut DebugSession) -> StopLoopOutcome {
        let info = session
            .last_stop()
            .cloned()
            .expect("a stop-loop serve implies a stop");
        let record = StopRecord {
            reason: info.reason,
            seam: info.seam,
            command_text: info.command_text.clone(),
        };
        self.stops.borrow_mut().push(record);
        self.events.borrow_mut().extend(session.drain_events());
        if info.reason == StopReason::Entry {
            for line in &self.bp_lines {
                session
                    .breakpoints_mut()
                    .insert_line(self.file.clone(), *line);
            }
            return StopLoopOutcome::Resume(StepArming::Continue);
        }
        if matches!(info.reason, StopReason::Breakpoint(_))
            && info.location.as_ref().map(|loc| loc.line) == Some(self.at_line)
            && !*self.fired.borrow()
        {
            *self.fired.borrow_mut() = true;
            return StopLoopOutcome::Evaluate(EvaluationRequest {
                mode: PowerMode::Explicit,
                text: self.text.clone(),
                frame: None,
            });
        }
        StopLoopOutcome::Resume(StepArming::Continue)
    }
}

struct EvalRun {
    executor: Executor,
    stops: Rc<RefCell<Vec<StopRecord>>>,
    events: Rc<RefCell<Vec<DebugEvent>>>,
    status: i32,
}

fn run_eval_once(
    name: &str,
    script: &str,
    bp_lines: Vec<u32>,
    at_line: u32,
    text: &str,
) -> EvalRun {
    let (input, path) = sourced_script(name, script);
    let stops = Rc::new(RefCell::new(Vec::new()));
    let events = Rc::new(RefCell::new(Vec::new()));
    let driver = SessionDriver::new(
        DebugSession::new(),
        Box::new(EvalOnceLoop {
            file: path,
            bp_lines,
            at_line,
            text: text.to_string(),
            fired: Rc::new(RefCell::new(false)),
            stops: stops.clone(),
            events: events.clone(),
        }),
    );
    let mut executor = Executor::new();
    executor.install_debug_session(driver);
    let status = crate::script_driver::run_source(&mut executor, &input, false);
    // Events emitted after the last served stop (a frame return
    // reported during an unwind, the exit note) are still queued
    // on the session; collect them so the run's event record is
    // complete.
    if let Some(driver) = executor.debug_driver_mut() {
        events
            .borrow_mut()
            .extend(driver.session_mut().drain_events());
    }
    EvalRun {
        executor,
        stops,
        events,
        status,
    }
}

/// Breakpoint stops are counted on the session's event stream:
/// exactly one `Stopped` event is emitted per stop transition,
/// while a stop-loop serve happens once more after each
/// evaluation (the same stop, served again) — serve records
/// would double-count an evaluated stop.
fn bp_stop_count(run: &EvalRun) -> usize {
    run.events
        .borrow()
        .iter()
        .filter(|event| {
            matches!(
                event,
                DebugEvent::Stopped(info) if matches!(info.reason, StopReason::Breakpoint(_))
            )
        })
        .count()
}

const LOOP_SCRIPT: &str = "ACC=\n\
                           for i in 1 2 3; do\n\
                             ACC=${ACC}$i\n\
                             MARK=hit$i\n\
                           done\n\
                           TAIL=after\n\
                           ACC=${ACC}Z\n";

/// `break` typed at a stop inside a loop body: the loop
/// breaks (the pending command is preempted, as the command
/// typed in the script would preempt it), execution continues
/// after the loop, and the session is alive — the breakpoint
/// after the loop still stops. The typed text is `break 1`:
/// a bare single word is a print-shaped request under the
/// WP-7 routing (it expands, it does not execute), so the
/// executable spelling carries its count, as in the script.
#[test]
fn s4_eval_break_unwinds_the_loop_and_the_session_lives() {
    let _span = GateTestSpan::new();
    let run = run_eval_once("evalbreak", LOOP_SCRIPT, vec![4, 7], 4, "break 1");
    assert_eq!(run.status, 0);
    assert_eq!(env_of(&run.executor, "ACC").as_deref(), Some("1Z"));
    assert_eq!(
        env_of(&run.executor, "MARK"),
        None,
        "the pending command at the stop was preempted"
    );
    assert_eq!(env_of(&run.executor, "TAIL").as_deref(), Some("after"));
    assert_eq!(
        bp_stop_count(&run),
        2,
        "the line-4 stop, then the line-7 stop after the loop: {:?}",
        run.stops.borrow()
    );
}

/// `continue` typed at the same stop: the iteration's rest is
/// skipped, the loop runs on, and later breakpoint stops land
/// normally.
#[test]
fn s4_eval_continue_skips_the_iteration_and_the_session_lives() {
    let _span = GateTestSpan::new();
    let run = run_eval_once("evalcont", LOOP_SCRIPT, vec![4, 7], 4, "continue 1");
    assert_eq!(run.status, 0);
    assert_eq!(env_of(&run.executor, "ACC").as_deref(), Some("123Z"));
    assert_eq!(env_of(&run.executor, "MARK").as_deref(), Some("hit3"));
    assert_eq!(
        bp_stop_count(&run),
        4,
        "line 4 on all three iterations, then line 7: {:?}",
        run.stops.borrow()
    );
}

/// `return 7` typed at a stop inside a function: the frame
/// returns with the typed status, its return is reported
/// (DE-04), and the caller's later breakpoint still stops.
#[test]
fn s4_eval_return_unwinds_the_frame_and_the_session_lives() {
    let _span = GateTestSpan::new();
    let script = "f() {\n\
                  INNER=before\n\
                  INNER=after\n\
                  }\n\
                  f\n\
                  RC=$?\n\
                  TAIL=end\n";
    let run = run_eval_once("evalret", script, vec![3, 7], 3, "return 7");
    assert_eq!(run.status, 0);
    assert_eq!(env_of(&run.executor, "INNER").as_deref(), Some("before"));
    assert_eq!(env_of(&run.executor, "RC").as_deref(), Some("7"));
    assert_eq!(env_of(&run.executor, "TAIL").as_deref(), Some("end"));
    assert_eq!(
        bp_stop_count(&run),
        2,
        "the line-3 stop, then the caller's line-7 stop: {:?}",
        run.stops.borrow()
    );
    // The frame's return was reported to the session (DE-04) —
    // pre-fix the note found a stopped session and the finish
    // face of the event stayed dark.
    let events = run.events.borrow();
    assert!(
        events.iter().any(|event| matches!(
            event,
            DebugEvent::FrameReturned(frame)
                if frame.function.as_deref() == Some("f") && frame.status == 7
        )),
        "a FrameReturned(f, 7) event reached the session: {events:?}"
    );
}

/// `exit 5` typed at a stop: the run ends with the typed
/// status and the session terminates through the usual
/// finish-side note (DE-09), gate disarmed.
#[test]
fn s4_eval_exit_ends_the_run_and_terminates_the_session() {
    let _span = GateTestSpan::new();
    let run = run_eval_once("evalexit", "X=1\nY=2\nZ=3\n", vec![2], 2, "exit 5");
    assert_eq!(run.status, 5);
    assert_eq!(
        env_of(&run.executor, "Z"),
        None,
        "the run ended at the stop"
    );
    // The typed `exit` walks the exit builtin's own dispatch,
    // whose finish-side note (DE-09) terminates the session
    // and disarms the gate during the run itself.
    let driver = run.executor.debug_driver().expect("driver installed");
    assert!(
        driver.session().is_terminated(),
        "the session terminated on the typed exit"
    );
    assert!(!crate::debugger::SESSION_ACTIVE.is_armed());
}

// ---------------------------------------------------------------------
// S5 KPI harness. Ignored: run explicitly, release mode.
// Numbers are archived in the row-9 REPORT with their caliber;
// nothing here asserts a timing bound.
// ---------------------------------------------------------------------

/// KPI: a 4500-line script under three session shapes —
/// plain (no session), inert session (attached, Continue, no
/// entries), and the stop-loop echo (StepInto: every line
/// stops and the loop immediately resumes — the request/
/// response ping-pong the DAP adapter of row 10 will ride
/// on; the adapter itself does not exist yet, so this is the
/// protocol-shaped surface that does).
#[test]
#[ignore = "KPI harness (row 9): run explicitly with --release --nocapture"]
fn s4_kpi_4500_line_script_three_shapes() {
    let _span = GateTestSpan::new();
    let mut script = String::from("ACC=0\n");
    for _ in 0..4498 {
        script.push_str("ACC=$((ACC+1))\n");
    }
    script.push_str("DONE=$ACC\n");

    let started = std::time::Instant::now();
    let (plain, plain_status) = run_plain(&script);
    let plain_elapsed = started.elapsed();
    assert_eq!(plain_status, 0);
    assert_eq!(env_of(&plain, "DONE").as_deref(), Some("4498"));

    let started = std::time::Instant::now();
    let (inert, inert_status) = run_wired(&script, StepArming::Continue);
    let inert_elapsed = started.elapsed();
    assert_eq!(inert_status, 0);
    assert_eq!(env_of(&inert.executor, "DONE").as_deref(), Some("4498"));
    assert_eq!(inert.stops.borrow().len(), 1);

    let started = std::time::Instant::now();
    let (echo, echo_status) = run_wired(&script, StepArming::StepInto);
    let echo_elapsed = started.elapsed();
    assert_eq!(echo_status, 0);
    assert_eq!(env_of(&echo.executor, "DONE").as_deref(), Some("4498"));
    let echo_stops = echo.stops.borrow().len();

    println!(
        "KPI 4500 lines: plain={plain_elapsed:?} inert={inert_elapsed:?} \
         step_echo={echo_elapsed:?} step_echo_stops={echo_stops}"
    );
}
