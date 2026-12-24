use super::*;

// ---------------------------------------------------------------------
// rubash#1962: breakpoint-condition defects (RC audit phase 2,
// cell group ②). Line 2 of ISSUE1962_SCRIPT is inside the loop
// (three consults), line 4 is after it (one consult). The three
// confirmed cells get pins asserting the debugger-side report,
// the consult line in the quoted diagnostic, the debuggee's
// survival, and the session status; the three overturned cells
// get parity pins so the fix cannot regress them.

const ISSUE1962_SCRIPT: &str = "\
for i in 1 2 3; do
  echo \"iter $i\"
done
echo after-loop
";

#[test]
fn issue1962_condition_break_in_loop_reports_once_and_debuggee_survives() {
    let _span = GateTestSpan::new();
    let (dir, program) = program_file("condbreak", ISSUE1962_SCRIPT);
    let (status, transcript) = run_cli(&program, "break 2 if break\nbreak 4\ncontinue\ncontinue\n");
    assert_eq!(status, 0, "{transcript}");
    // The in-loop `break` unwinds inside the evaluation: a failed
    // condition (design 5.3) — reported exactly once for the
    // three consults, not folded silently and not per hit.
    assert_eq!(
        transcript
            .matches("breakpoint 1: condition 'break' failed at <PROG>:2, treated as false")
            .count(),
        1,
        "{transcript}"
    );
    // The debuggee was not disturbed: it reaches the line-4
    // breakpoint after the loop.
    assert!(
        transcript.contains("Stopped (breakpoint 2) at <PROG>:4"),
        "{transcript}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn issue1962_condition_numeric_error_reports_once_at_the_consult_line() {
    let _span = GateTestSpan::new();
    let (dir, program) = program_file("condnum", ISSUE1962_SCRIPT);
    let (status, transcript) = run_cli(&program, "break 2 if break 2x\ncontinue\n");
    assert_eq!(status, 0, "{transcript}");
    assert_eq!(
        transcript
            .matches("breakpoint 1: condition 'break 2x' failed at <PROG>:2, treated as false")
            .count(),
        1,
        "{transcript}"
    );
    // The engine diagnostic appears exactly once — inside the
    // report, quoted — and carries the consult line (the
    // debuggee's line 2), not the condition text's own line 1.
    assert_eq!(
        transcript.matches("numeric argument required").count(),
        1,
        "{transcript}"
    );
    assert!(
        transcript.contains("  <PROG>: line 2: break: 2x: numeric argument required"),
        "{transcript}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn issue1962_condition_too_many_arguments_cannot_kill_the_debuggee() {
    let _span = GateTestSpan::new();
    let (dir, program) = program_file("condtoomany", ISSUE1962_SCRIPT);
    let (status, transcript) = run_cli(
        &program,
        "break 2 if break 1 2\nbreak 4\ncontinue\ncontinue\n",
    );
    assert_eq!(status, 0, "{transcript}");
    assert_eq!(
        transcript
            .matches("breakpoint 1: condition 'break 1 2' failed at <PROG>:2, treated as false")
            .count(),
        1,
        "{transcript}"
    );
    assert!(
        transcript.contains("  <PROG>: line 2: break: too many arguments"),
        "{transcript}"
    );
    // The too-many-arguments DISCARD the condition armed died
    // with the evaluation: the debuggee lives to stop at line 4.
    assert!(
        transcript.contains("Stopped (breakpoint 2) at <PROG>:4"),
        "{transcript}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn issue1962_condition_break_outside_the_loop_commits_its_stop() {
    let _span = GateTestSpan::new();
    let (dir, program) = program_file("condoutside", ISSUE1962_SCRIPT);
    let (status, transcript) = run_cli(&program, "break 4 if break\ncontinue\ncontinue\n");
    assert_eq!(status, 0, "{transcript}");
    // An out-of-loop `break` is status 0 in GNU, so the verdict
    // is true and the stop commits — and a true verdict is not
    // reported as a failure.
    assert!(
        transcript.contains("Stopped (breakpoint 1) at <PROG>:4"),
        "{transcript}"
    );
    assert!(
        !transcript.contains("condition 'break' failed"),
        "{transcript}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn issue1962_condition_true_in_loop_stops_exactly_once() {
    let _span = GateTestSpan::new();
    let (dir, program) = program_file("condtruein", ISSUE1962_SCRIPT);
    let (status, transcript) = run_cli(&program, "break 2 if [[ $i == 2 ]]\ncontinue\ncontinue\n");
    assert_eq!(status, 0, "{transcript}");
    assert_eq!(
        transcript.matches("Stopped (breakpoint 1)").count(),
        1,
        "{transcript}"
    );
    assert!(!transcript.contains("failed"), "{transcript}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn issue1962_condition_true_outside_stops_exactly_once() {
    let _span = GateTestSpan::new();
    let (dir, program) = program_file("condtrueout", ISSUE1962_SCRIPT);
    let (status, transcript) = run_cli(&program, "break 4 if [[ $i == 3 ]]\ncontinue\ncontinue\n");
    assert_eq!(status, 0, "{transcript}");
    assert_eq!(
        transcript.matches("Stopped (breakpoint 1)").count(),
        1,
        "{transcript}"
    );
    assert!(!transcript.contains("failed"), "{transcript}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn issue1962_condition_command_substitution_runs_once_per_consult() {
    let _span = GateTestSpan::new();
    let (dir, program) = program_file("condcomsub", ISSUE1962_SCRIPT);
    let ticks = dir.join("ticks");
    // The path is embedded into shell text (the condition), so
    // it must carry the shell-facing spelling: a native Windows
    // path's backslashes are the lexer's escape character and
    // would be eaten by quote removal before the redirect ever
    // opens (the ticks then land in a separator-stripped namesake
    // file, one per consult — the count semantics are not what
    // fails on Windows, the spelling is). Same convention as the
    // other shell-text path embeddings in the test tree.
    let ticks = ticks.to_string_lossy().replace('\\', "/");
    // A false condition whose substitution appends one tick per
    // evaluation: three consults, exactly three ticks, no stop.
    let commands = format!("break 2 if [[ $(echo tick >> {ticks}; echo $i) == 99 ]]\ncontinue\n");
    let (status, transcript) = run_cli(&program, &commands);
    assert_eq!(status, 0, "{transcript}");
    assert!(!transcript.contains("Stopped (breakpoint"), "{transcript}");
    let recorded = std::fs::read_to_string(&ticks).expect("ticks recorded");
    assert_eq!(
        recorded.lines().count(),
        3,
        "one tick per consult: {recorded}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn issue1962_source_command_file_drives_the_session() {
    let _span = GateTestSpan::new();
    let (dir, program) = program_file("sourcecmds", ISSUE1962_SCRIPT);
    let cmds = dir.join("session.cmds");
    std::fs::write(&cmds, "break 4\ncontinue\n").expect("write command file");
    let commands = format!("source {}\ncontinue\n", cmds.to_string_lossy());
    let (status, transcript) = run_cli(&program, &commands);
    assert_eq!(status, 0, "{transcript}");
    assert!(
        transcript.contains("Stopped (breakpoint 1) at <PROG>:4"),
        "{transcript}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn issue1962_source_nested_file_preempts_the_sourcer() {
    let _span = GateTestSpan::new();
    let (dir, program) = program_file("sourcenested", ISSUE1962_SCRIPT);
    let inner = dir.join("inner.cmds");
    std::fs::write(&inner, "continue\n").expect("write inner file");
    let outer = dir.join("outer.cmds");
    std::fs::write(
        &outer,
        format!("source {}\nbreak 4\n", inner.to_string_lossy()),
    )
    .expect("write outer file");
    // The nested file's `continue` runs before the outer file's
    // remaining `break 4` line: the resume spends the serve with
    // no breakpoint set, so nothing ever stops.
    let commands = format!("source {}\n", outer.to_string_lossy());
    let (status, transcript) = run_cli(&program, &commands);
    assert_eq!(status, 0, "{transcript}");
    assert!(!transcript.contains("Stopped (breakpoint"), "{transcript}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn issue1962_source_missing_file_reports_and_the_session_lives() {
    let _span = GateTestSpan::new();
    let (dir, program) = program_file("sourcemissing", ISSUE1962_SCRIPT);
    let (status, transcript) = run_cli(
        &program,
        "source /nonexistent-1962/nope.cmds\nbreak 4\ncontinue\ncontinue\n",
    );
    assert_eq!(status, 0, "{transcript}");
    assert!(
        transcript.contains("source: cannot read '/nonexistent-1962/nope.cmds'"),
        "{transcript}"
    );
    assert!(
        transcript.contains("Stopped (breakpoint 1) at <PROG>:4"),
        "{transcript}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

// ---------------------------------------------------------------------
// niubash#692: the host-supplied startup file (the niubash
// host's `--rcfile` channel) is sourced into the session
// before the program — its definitions are live for the
// debuggee, a function-valued DEBUG trap it installs coexists
// with breakpoints (the niubash#681 shape, whose repro was
// written against this very loading face), and an `exit`
// inside it ends the run before the program starts.

#[test]
fn startup_file_definitions_are_live_for_the_debuggee() {
    let _span = GateTestSpan::new();
    let (dir, program) = program_file(
        "rcdefs",
        "\
rc_helper
echo \"after helper\"
",
    );
    let rc = sibling_file(
        &dir,
        "rcdefs-rc.sh",
        "\
RC_MARKER=loaded-from-rc
rc_helper() {
  HELPER_RAN=yes
  return 3
}
",
    );
    let (status, transcript) = run_cli_with_startup(
        &program,
        Some(&rc),
        "break 2\ncontinue\nprint RC_MARKER\nprint HELPER_RAN\ncontinue\n",
    );
    assert_eq!(status, 0, "the session runs to a clean exit: {transcript}");
    assert!(
        transcript.contains("Stopped (breakpoint 1) at <PROG>:2: echo \"after helper\""),
        "the program breakpoint must stop after the rc-defined call: {transcript}"
    );
    assert!(
        transcript.contains("RC_MARKER = loaded-from-rc"),
        "the rc's variable must be set in the session: {transcript}"
    );
    assert!(
        transcript.contains("HELPER_RAN = yes"),
        "the rc-defined function must have run: {transcript}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn startup_file_debug_trap_function_coexists_with_breakpoints() {
    let _span = GateTestSpan::new();
    let (dir, program) = program_file(
        "rctrap",
        "\
A=1
B=2
echo done
",
    );
    let rc = sibling_file(
        &dir,
        "rctrap-rc.sh",
        "\
rc_trap_handler() {
  TRAP_HITS=$(( ${TRAP_HITS:-0} + 1 ))
}
trap 'rc_trap_handler' DEBUG
",
    );
    let (status, transcript) = run_cli_with_startup(
        &program,
        Some(&rc),
        "break 2\ncontinue\nprint TRAP_HITS\ncontinue\n",
    );
    assert_eq!(status, 0, "the session runs to a clean exit: {transcript}");
    assert!(
        transcript.contains("Stopped (breakpoint 1) at <PROG>:2: B=2"),
        "a function-valued DEBUG trap from the rc must not kill the breakpoint \
         (niubash#681): {transcript}"
    );
    assert!(
        transcript.contains("TRAP_HITS = "),
        "the rc's DEBUG trap must be live during the program: {transcript}"
    );
    assert!(
        !transcript.contains("TRAP_HITS = 0"),
        "the rc's DEBUG trap must have fired before the line-2 stop: {transcript}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn startup_file_exit_ends_the_run_before_the_program() {
    let _span = GateTestSpan::new();
    let (dir, program) = program_file("rcexit", "echo never\n");
    let rc = sibling_file(&dir, "rcexit-rc.sh", "exit 7\n");
    let (status, transcript) = run_cli_with_startup(&program, Some(&rc), "continue\n");
    assert_eq!(
        status, 7,
        "an exit in the startup file ends the run with its status: {transcript}"
    );
    assert!(
        transcript.contains("Stopped (entry) — <PROG>"),
        "the entry stop still comes first: {transcript}"
    );
    assert!(
        !transcript.contains("<PROG>:1"),
        "the program must not start after the startup file exits: {transcript}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn startup_file_missing_does_not_abort_the_session() {
    let _span = GateTestSpan::new();
    let (dir, program) = program_file("rcmissing", "echo reached\n");
    let missing = sibling_file(&dir, "rcmissing-rc.sh", "exit 99\n");
    std::fs::remove_file(&missing).expect("remove the startup file");
    // The source builtin reports the missing file on the
    // debuggee's stderr (its own pinned diagnostic); the point
    // here is the session still runs the program — the failure
    // is visible, never a silent drop and never a refusal.
    let (status, transcript) =
        run_cli_with_startup(&program, Some(&missing), "break 1\ncontinue\ncontinue\n");
    assert_eq!(
        status, 0,
        "the program still runs to completion: {transcript}"
    );
    assert!(
        transcript.contains("Stopped (breakpoint 1) at <PROG>:1: echo reached"),
        "the program breakpoint must still stop: {transcript}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// The host product word is part of the frontend's presentation:
/// niubash passes `niu`, so the prompt and every refusal carry
/// `niu`, never the engine's `rubash` (owner report 2026-10-31:
/// "the REPL still says rubash").
#[test]
fn host_name_drives_the_prompt_and_diagnostics() {
    // The derivation: the niubash executable presents `niu`,
    // the engine's own binary `rubash`, the GNU faces their
    // invocation name; test binaries and unknown stems fall
    // back to the engine word so transcripts stay stable.
    assert_eq!(host_name_from(Some("niu")), "niu");
    assert_eq!(host_name_from(Some("-niu")), "niu");
    assert_eq!(host_name_from(Some("Niubash")), "niubash");
    assert_eq!(host_name_from(Some("rubash")), "rubash");
    assert_eq!(host_name_from(Some("bash")), "bash");
    assert_eq!(host_name_from(Some("-sh")), "sh");
    assert_eq!(host_name_from(None), "rubash");
    assert_eq!(host_name_from(Some("cargo-test-abcd")), "rubash");
    let _span = GateTestSpan::new();
    let (dir, program) = program_file("hostname", "echo hi\n");
    let out = SharedOut(Rc::new(RefCell::new(Vec::new())));
    let status = run_debug_cli_with_stream_as(
        DebugCliPreset {
            program: Some(program),
            ..Default::default()
        },
        Box::new(BufReader::new(Cursor::new(b"quit\n".to_vec()))),
        Box::new(out.clone()),
        "niu",
    );
    assert_eq!(status, 0);
    let transcript = String::from_utf8_lossy(&out.0.borrow()).into_owned();
    assert!(
        transcript.contains("(niu-dbg) "),
        "prompt must carry the host word: {transcript}"
    );
    assert!(
        !transcript.contains("rubash-dbg"),
        "the engine word must not leak into the host prompt: {transcript}"
    );

    let out = SharedOut(Rc::new(RefCell::new(Vec::new())));
    let status = run_debug_cli_with_stream_as(
        DebugCliPreset::default(),
        Box::new(BufReader::new(Cursor::new(Vec::new()))),
        Box::new(out.clone()),
        "niu",
    );
    assert_eq!(status, 2);
    let text = String::from_utf8_lossy(&out.0.borrow()).into_owned();
    assert!(
        text.contains("niu: --debug: a script operand is required"),
        "diagnostic must carry the host word: {text}"
    );
    std::fs::remove_dir_all(&dir).ok();
}
