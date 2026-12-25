use super::*;

// ---------------------------------------------------------------------------
// niubash#822 (Bug L): the winsize bind writes BOTH storages
// ---------------------------------------------------------------------------

/// The shell's own `$name` expansion, captured through a real run — the
/// value script text observes, not a host-side view. This is the probe
/// shape the Linux session used (A4/A8): `$COLUMNS` as the shell prints
/// it.
fn issue822_expansion(session: &mut Session, dir: &Path, name: &str) -> String {
    session
        .run(
            &format!("printf '%s' \"${name}\" > \"$OUT/val.txt\""),
            &RunOptions::new(),
        )
        .expect("expansion run");
    read(dir, "val.txt")
}

#[test]
fn issue822_winsize_bind_updates_imported_columns_record() {
    // GNU pin (WSL /usr/local/bin/bash 5.3.x, pty 30x100, parent exports
    // COLUMNS=200): A1 `$COLUMNS` = 100, A2 child env COLUMNS=100 — the
    // interactive bind OVERRIDES the imported value in every view, and an
    // exported COLUMNS stays exported with the new value (A3
    // `declare -x COLUMNS="100"`).
    let dir = temp_dir("issue822-import");
    let dir_text = dir.to_string_lossy().into_owned();
    let mut session = Session::builder()
        .env("OUT", &dir_text)
        .build()
        .expect("session builds");
    {
        let executor = session.executor_mut();
        // Probe A4's storage shape: the parent process exported
        // COLUMNS=200/LINES=55, and Executor::new imported them as
        // EXPORTED scalar records (init.rs:949 ->
        // VariableStore::from_environment, variables.rs:496-515 binds
        // every valid identifier with exported=true) next to the env
        // mirror. set_env alone cannot create that record
        // (public_accessors.rs:887 updates existing records only), so
        // rebuild the imported pair explicitly.
        executor.set_env("COLUMNS", "200");
        executor.set_env("LINES", "55");
        let mut columns = crate::shell::Variable::scalar("200");
        columns.exported = true;
        executor
            .shell_state
            .variables
            .set("COLUMNS", columns)
            .expect("COLUMNS record binds");
        let mut lines = crate::shell::Variable::scalar("55");
        lines.exported = true;
        executor
            .shell_state
            .variables
            .set("LINES", lines)
            .expect("LINES record binds");
    }
    assert_eq!(issue822_expansion(&mut session, &dir, "COLUMNS"), "200");

    // Session::notify_terminal_size: the host's resize report
    // (columns=100, rows=30) — the landing the niubash host uses.
    session.notify_terminal_size(100, 30);

    assert_eq!(
        issue822_expansion(&mut session, &dir, "COLUMNS"),
        "100",
        "$COLUMNS expansion must track the bind (GNU A1), not stay at the imported 200"
    );
    assert_eq!(
        issue822_expansion(&mut session, &dir, "LINES"),
        "30",
        "$LINES expansion must track the bind too"
    );
    assert_eq!(
        session.executor_mut().get_env("COLUMNS"),
        Some("100"),
        "the env mirror (get_env / child-env composition) tracks as before"
    );
    // GNU A3/pin C: an exported COLUMNS stays exported across the rebind
    // (variables.c:3207 replaces only the value cell; the attribute word
    // is untouched).
    assert!(
        session
            .variables()
            .attributes("COLUMNS")
            .expect("COLUMNS still bound")
            .exported,
        "an exported COLUMNS stays exported across the winsize rebind"
    );
    // Resizing the other way keeps both views in lockstep (GNU A4/A5).
    session.notify_terminal_size(120, 40);
    assert_eq!(issue822_expansion(&mut session, &dir, "COLUMNS"), "120");
    assert_eq!(issue822_expansion(&mut session, &dir, "LINES"), "40");
}

#[test]
fn issue822_winsize_bind_updates_user_assigned_record() {
    // GNU pin (WSL, pty 30x100): `COLUMNS=55` holds (B1), a resize to
    // 40x120 rebinds (B2: 120), a resize back to 24x80 rebinds both
    // dimensions (B3: cols=80 lines=24).
    let dir = temp_dir("issue822-assign");
    let dir_text = dir.to_string_lossy().into_owned();
    let mut session = Session::builder()
        .env("OUT", &dir_text)
        .build()
        .expect("session builds");
    // The assignment machinery itself creates the record (probe A8's
    // shape) — no store surgery in this test.
    session
        .run("COLUMNS=55", &RunOptions::new())
        .expect("assignment run");
    assert_eq!(issue822_expansion(&mut session, &dir, "COLUMNS"), "55");

    session.notify_terminal_size(120, 40);
    assert_eq!(
        issue822_expansion(&mut session, &dir, "COLUMNS"),
        "120",
        "a user-assigned COLUMNS must track the resize (GNU B2)"
    );
    session.notify_terminal_size(80, 24);
    assert_eq!(issue822_expansion(&mut session, &dir, "COLUMNS"), "80");
    assert_eq!(issue822_expansion(&mut session, &dir, "LINES"), "24");
    assert_eq!(session.executor_mut().get_env("COLUMNS"), Some("80"));
}

#[test]
fn issue822_winsize_bind_creates_no_record() {
    // Regression guard for the no-record case (fresh shells looked fine
    // before the fix): with no record, expansion falls through to the
    // mirror and tracks; the bind itself must not create a record — the
    // dual-write mirrors set_env, which updates existing scalar records
    // only — and must not export the name (GNU's fresh bind is a
    // non-exported shell variable).
    let ambient_columns = std::env::var_os("COLUMNS");
    let ambient_lines = std::env::var_os("LINES");
    std::env::remove_var("COLUMNS");
    std::env::remove_var("LINES");
    let dir = temp_dir("issue822-fresh");
    let dir_text = dir.to_string_lossy().into_owned();
    let mut session = Session::builder()
        .env("OUT", &dir_text)
        .build()
        .expect("session builds");
    assert!(
        session
            .executor_mut()
            .shell_state
            .variables
            .get("COLUMNS")
            .is_none(),
        "a scrubbed process env must not seed a COLUMNS record"
    );
    session.notify_terminal_size(100, 30);
    assert_eq!(
        issue822_expansion(&mut session, &dir, "COLUMNS"),
        "100",
        "the mirror fallthrough keeps tracking"
    );
    assert!(
        session
            .executor_mut()
            .shell_state
            .variables
            .get("COLUMNS")
            .is_none(),
        "the bind writes existing records only, like set_env"
    );
    assert!(
        !session
            .environment()
            .iter()
            .any(|(name, _)| name == "COLUMNS"),
        "the bind must not export COLUMNS to children"
    );
    // Restore the runner's ambient environment (tests.rs issue2178
    // pattern).
    if let Some(value) = ambient_columns {
        std::env::set_var("COLUMNS", value);
    }
    if let Some(value) = ambient_lines {
        std::env::set_var("LINES", value);
    }
}

// ---- unixwin/niubash#863 GAP-1: run classification on the contract ----
//
// The grouped driver's stop bool conflates a real exit jump with
// the errexit break, and Flow folds the errexit break into
// Completed — so a REPL host could not reproduce the driver's
// stop rule from Session::run's outcome and kept the direct
// driver call. RunOutcome::classification now carries the
// driver's own decomposition. These pins drive the same outcome
// classes niubash's issue863_reader_batch_* pins lock from the
// host side; together they define the 1:1 mapping the reader
// batch migrates against: end the session iff
// classification.unwind.is_some(), with outcome.status.
//
// GNU anchors: EXITPROG/ERREXIT are caught at parse_and_execute's
// setjmp and re-raised to the reader's top level
// (evalstring.c:396-403, :618-619); a parse error alone is a
// DISCARD (evalstring.c:585-601); the `!` inversion exemption is
// execute_cmd.c:652-656 (CMD_IGNORE_RETURN).

use crate::api::session::{Flow, RunUnwind};

pub(super) fn issue863_gap1_interactive_session() -> Session {
    Session::builder()
        .invocation_shape(InvocationShape::interactive())
        .build()
        .expect("session builds")
}

pub(super) fn issue863_gap1_interactive_options() -> RunOptions {
    let mut options = RunOptions::new();
    options.interactive = true;
    options
}

#[test]
fn issue863_gap1_errexit_break_is_classified_apart_from_flow() {
    let mut session = issue863_gap1_interactive_session();
    let options = issue863_gap1_interactive_options();
    session.run("set -e", &options).expect("run");
    let outcome = session
        .run("false; echo unreachable", &options)
        .expect("run");
    assert_eq!(outcome.status, 1);
    // Q6 arm B contract: the errexit break no longer folds
    // into Completed — Flow carries it as its own arm.
    assert_eq!(outcome.flow, Flow::ErrexitBreak(1));
    let class = outcome.classification;
    assert_eq!(class.unwind, Some(RunUnwind::ErrexitBreak));
    assert!(class.errexit_break);
    assert!(!class.exit_jump);
    assert!(!class.parse_error);
}

#[test]
fn issue863_gap1_exit_jump_under_errexit_keeps_kind_and_status() {
    let mut session = issue863_gap1_interactive_session();
    let options = issue863_gap1_interactive_options();
    session.run("set -e", &options).expect("run");
    let outcome = session.run("true; exit 3", &options).expect("run");
    // The jump's own status (rubash#2535), not a trap-restored $?.
    assert_eq!(outcome.status, 3);
    // Q6 arm B contract: the jump outranks the errexit verdict
    // in Flow too (arm A's fold resolved this shape to
    // Completed, hiding a real exit from Flow-reading hosts)…
    assert_eq!(outcome.flow, Flow::ExitRequested(3));
    // …while the classification names the stop the driver
    // adjudicated: the jump counted, so the stop is the jump —
    // with the errexit verdict also standing, as computed.
    let class = outcome.classification;
    assert_eq!(class.unwind, Some(RunUnwind::ExitJump));
    assert!(class.exit_jump);
    assert!(class.errexit_break);
    assert!(!class.parse_error);
}

#[test]
fn issue863_gap1_parse_error_discards_without_errexit() {
    let mut session = issue863_gap1_interactive_session();
    let options = issue863_gap1_interactive_options();
    let outcome = session.run("echo ok; echo )bad", &options).expect("run");
    assert_eq!(outcome.status, 2);
    assert_eq!(outcome.flow, Flow::Completed);
    let class = outcome.classification;
    assert!(class.parse_error);
    assert!(!class.errexit_break);
    // The DISCARD class: no unwind ends the session. (The raw
    // exit_jump is deliberately unasserted — the parse-abort
    // arm may stand it; the adjudicated form is `unwind`.)
    assert_eq!(class.unwind, None);
}

#[test]
fn issue863_gap1_parse_error_under_errexit_is_an_errexit_break() {
    let mut session = issue863_gap1_interactive_session();
    let options = issue863_gap1_interactive_options();
    session.run("set -e", &options).expect("run");
    let outcome = session.run("echo ok; echo )bad", &options).expect("run");
    assert_eq!(outcome.status, 2);
    // Q6 arm B contract: Flow carries the break, as on the
    // plain errexit shape.
    assert_eq!(outcome.flow, Flow::ErrexitBreak(2));
    let class = outcome.classification;
    assert!(class.parse_error);
    assert!(class.errexit_break);
    // GNU: the errexit break propagates even on a failed parse
    // status — the session ends, at the parse status.
    assert_eq!(class.unwind, Some(RunUnwind::ErrexitBreak));
}

#[test]
fn issue863_gap1_inverted_last_command_is_errexit_exempt() {
    let mut session = issue863_gap1_interactive_session();
    let options = issue863_gap1_interactive_options();
    session.run("set -e", &options).expect("run");
    let outcome = session.run("echo ok; ! true", &options).expect("run");
    assert_eq!(outcome.status, 1);
    assert_eq!(outcome.flow, Flow::Completed);
    let class = outcome.classification;
    // execute_cmd.c:652-656: the inverted command's failing
    // status is exempt — no errexit verdict, no unwind, and
    // the inversion itself is on the record for hosts whose
    // stop rule reads it (the stdin feeder's shape).
    assert!(class.last_inverted);
    assert!(!class.errexit_break);
    assert_eq!(class.unwind, None);
}

#[test]
fn issue863_gap1_plain_exit_jump_and_ordinary_runs() {
    let mut session = issue863_gap1_interactive_session();
    let options = issue863_gap1_interactive_options();
    let outcome = session.run("true; exit 3", &options).expect("run");
    assert_eq!(outcome.status, 3);
    assert_eq!(outcome.flow, Flow::ExitRequested(3));
    let class = outcome.classification;
    assert_eq!(class.unwind, Some(RunUnwind::ExitJump));
    assert!(class.exit_jump);
    assert!(!class.errexit_break);
    assert!(!class.parse_error);

    // run_line composes the same run: same classification.
    let mut session = issue863_gap1_interactive_session();
    let outcome = session.run_line("exit 4").expect("run_line");
    assert_eq!(outcome.status, 4);
    assert_eq!(outcome.flow, Flow::ExitRequested(4));
    assert_eq!(outcome.classification.unwind, Some(RunUnwind::ExitJump));

    // Ordinary runs classify clear, pass or fail.
    let mut session = issue863_gap1_interactive_session();
    let outcome = session.run("false", &options).expect("run");
    assert_eq!(outcome.status, 1);
    assert_eq!(outcome.flow, Flow::Completed);
    let class = outcome.classification;
    assert!(!class.parse_error);
    assert!(!class.signal_discard);
    assert!(!class.exit_jump);
    assert!(!class.errexit_break);
    assert!(!class.last_inverted);
    assert_eq!(class.unwind, None);
    let outcome = session.run("true", &options).expect("run");
    assert_eq!(outcome.status, 0);
    assert_eq!(outcome.classification.unwind, None);
}

#[test]
fn issue863_gap1_line_route_reports_its_own_classification() {
    // Non-interactive, no history/alias use: the line-offset
    // route. Its outcome mapping computes the same errexit
    // verdict as the grouped driver (the shared
    // `errexit_break_verdict`) and reports the route's own
    // adjudication — the same reads Flow is folded from.
    let mut session = Session::builder().build().expect("session builds");
    let outcome = session.run("exit 5", &RunOptions::new()).expect("run");
    assert_eq!(outcome.status, 5);
    assert_eq!(outcome.flow, Flow::ExitRequested(5));
    let class = outcome.classification;
    assert!(class.exit_jump);
    assert!(!class.parse_error);
    assert!(!class.errexit_break);
    assert_eq!(class.unwind, Some(RunUnwind::ExitJump));

    let mut session = Session::builder().build().expect("session builds");
    let outcome = session.run("echo )bad", &RunOptions::new()).expect("run");
    assert_eq!(outcome.status, 2);
    assert_eq!(outcome.flow, Flow::Completed);
    let class = outcome.classification;
    assert!(class.parse_error);
    // A parse-flagged run's jump is the reader discard: the
    // adjudicated unwind is none.
    assert_eq!(class.unwind, None);
}

#[test]
fn issue863_gap1_prompt_command_jump_drains_as_classification() {
    let mut session = issue863_gap1_interactive_session();
    // Control: no prompt command, nothing pending — the drain
    // is clear and adjudicates nothing.
    assert_eq!(session.run_prompt_command(), None);
    let class = session.take_classification();
    assert!(!class.exit_jump);
    assert!(!class.parse_error);
    assert!(!class.signal_discard);
    assert_eq!(class.unwind, None);

    // A PROMPT_COMMAND exit is re-armed by its runner
    // (rubash#433; evalstring.c:618-619's re-raise) — the
    // exact pending niu's shell.rs polls after
    // run_prompt_command, now drained as one value.
    let options = issue863_gap1_interactive_options();
    session
        .run("PROMPT_COMMAND='exit 7'", &options)
        .expect("run");
    assert_eq!(session.run_prompt_command(), Some(7));
    let class = session.take_classification();
    assert!(class.exit_jump);
    assert_eq!(class.unwind, None);
}

#[test]
fn issue863_gap1_arith_zero_under_errexit_is_an_errexit_break() {
    // Q6 corpus L2-28: an arithmetic command evaluating to 0
    // fails with status 1, and under `set -e` that failure is
    // an errexit break — GNU executes no further command and
    // the shell exits 1 (execute_cmd.c:624's exit_immediately
    // decision on the arithmetic command's result). The Q6
    // prototype mislabeled this cell ExitJump on both routes:
    // the arithmetic raise reached the jump bookkeeping
    // outside the marked raise sites. This pin is the
    // enumeration-completeness witness for the arithmetic
    // raise path.
    let mut session = issue863_gap1_interactive_session();
    let options = issue863_gap1_interactive_options();
    session.run("set -e", &options).expect("run");
    let outcome = session.run("(( 0 )); echo alive", &options).expect("run");
    assert_eq!(outcome.status, 1);
    assert_eq!(outcome.flow, Flow::ErrexitBreak(1));
    let class = outcome.classification;
    assert_eq!(class.unwind, Some(RunUnwind::ErrexitBreak));
    assert!(class.errexit_break);
    assert!(!class.exit_jump);
    assert!(!class.parse_error);

    // The line-offset route adjudicates the same cell the
    // same way (one verdict, every route).
    let mut session = Session::builder().build().expect("session builds");
    session.run("set -e", &RunOptions::new()).expect("run");
    let outcome = session
        .run("(( 0 )); echo alive", &RunOptions::new())
        .expect("run");
    assert_eq!(outcome.status, 1);
    assert_eq!(outcome.flow, Flow::ErrexitBreak(1));
    let class = outcome.classification;
    assert_eq!(class.unwind, Some(RunUnwind::ErrexitBreak));
    assert!(class.errexit_break);
    assert!(!class.exit_jump);
}

#[test]
fn issue863_gap1_conditional_failure_under_errexit_is_an_errexit_break() {
    // Q6 corpus L2-29: the `[[ ]]` sibling of the arithmetic
    // cell — a conditional command failing at statement
    // position under `set -e` is an errexit break (GNU
    // execute_cmd.c:624's decision on the cm_cond result).
    // Pinned alongside L2-28 as the enumeration witness for
    // the conditional raise class.
    let mut session = issue863_gap1_interactive_session();
    let options = issue863_gap1_interactive_options();
    session.run("set -e", &options).expect("run");
    let outcome = session
        .run("[[ 1 == 2 ]]; echo alive", &options)
        .expect("run");
    assert_eq!(outcome.status, 1);
    assert_eq!(outcome.flow, Flow::ErrexitBreak(1));
    let class = outcome.classification;
    assert_eq!(class.unwind, Some(RunUnwind::ErrexitBreak));
    assert!(class.errexit_break);
    assert!(!class.exit_jump);
}

#[test]
fn issue863_gap1_eval_parse_error_under_errexit_is_an_errexit_break() {
    // GNU error.c:324-326: a parser_error printed while
    // errexit is live exit_shell(2)s on the spot — so an
    // `eval` whose string fails to parse, under `set -e`,
    // ends the session as an errexit-class exit at status 2,
    // not as an exit jump (and without live errexit the same
    // eval merely returns 2 and the session lives). The
    // eval raise sites carry the errexit mark like every
    // other errexit gate.
    let mut session = issue863_gap1_interactive_session();
    let options = issue863_gap1_interactive_options();
    session.run("set -e", &options).expect("run");
    let outcome = session
        .run("eval 'echo )bad'; echo alive", &options)
        .expect("run");
    assert_eq!(outcome.status, 2);
    assert_eq!(outcome.flow, Flow::ErrexitBreak(2));
    let class = outcome.classification;
    assert_eq!(class.unwind, Some(RunUnwind::ErrexitBreak));
    assert!(class.errexit_break);
    assert!(!class.exit_jump);
}

#[test]
fn issue863_gap1_startup_chain_decomposes_the_file_unwind() {
    // The startup chain reads the same decomposition as the
    // run routes: a startup file that arms errexit itself and
    // fails its last command ends the chain in an errexit
    // break; a file that exits ends it in an exit jump. (The
    // raw pending read mislabeled the first shape ExitJump —
    // Q6 arm B approximation (iv).)
    let dir = temp_dir("issue863-gap1-startup");
    let marker = dir.join("reached.txt");

    let env_file = dir.join("env-errexit.sh");
    std::fs::write(
        &env_file,
        format!("set -e\nfalse\nprintf x > '{}'", marker.display()),
    )
    .expect("env file");
    let mut session = Session::builder()
        .env("BASH_ENV", env_file.to_string_lossy().into_owned())
        .build()
        .expect("session builds");
    let outcome = session
        .source_startup_files(StartupClass::EnvFile)
        .expect("startup chain runs");
    assert_eq!(outcome.status, 1);
    assert_eq!(outcome.flow, Flow::ErrexitBreak(1));
    let class = outcome.classification;
    assert_eq!(class.unwind, Some(RunUnwind::ErrexitBreak));
    assert!(class.errexit_break);
    assert!(!class.exit_jump);
    assert!(
        !marker.exists(),
        "the errexit break ends the file (and the chain)"
    );

    let env_file = dir.join("env-exit.sh");
    std::fs::write(&env_file, "exit 7").expect("env file");
    let mut session = Session::builder()
        .env("BASH_ENV", env_file.to_string_lossy().into_owned())
        .build()
        .expect("session builds");
    let outcome = session
        .source_startup_files(StartupClass::EnvFile)
        .expect("startup chain runs");
    assert_eq!(outcome.status, 7);
    assert_eq!(outcome.flow, Flow::ExitRequested(7));
    let class = outcome.classification;
    assert_eq!(class.unwind, Some(RunUnwind::ExitJump));
    assert!(class.exit_jump);
    assert!(!class.errexit_break);
}

#[test]
fn issue863_gap1_line_route_parse_error_under_errexit_is_an_errexit_break() {
    // Q6 corpus L1-08, line-offset route: arm A's line route
    // was totally silent on this cell (classification
    // all-zero, Flow::Completed) while GNU exits 2 — the
    // hole that made HB fire on the line route. The shared
    // verdict closes it: a failed parse status under armed
    // errexit is an errexit break on this route too.
    let mut session = Session::builder().build().expect("session builds");
    session.run("set -e", &RunOptions::new()).expect("run");
    let outcome = session
        .run("echo ok; echo )bad", &RunOptions::new())
        .expect("run");
    assert_eq!(outcome.status, 2);
    assert_eq!(outcome.flow, Flow::ErrexitBreak(2));
    let class = outcome.classification;
    assert!(class.parse_error);
    assert!(class.errexit_break);
    assert_eq!(class.unwind, Some(RunUnwind::ErrexitBreak));
}

// ---------------------------------------------------------------------------
// niubash#863 GAP-2: run-route diagnostics as values + the raw
// exit-jump carrier.
//
// GAP-1 left two host routes on the direct driver call: the
// stdin feeder's unclosed-quote arm needs the run's parse
// diagnostics as values (RunOutcome::diagnostics was empty for
// run()), and the feeder + PROMPT_COMMAND tail reads poll the
// executor's raw exit-jump pending (either unwind class arms
// it; classification.exit_jump is the corrected read). The
// executor now records every parse diagnostic it renders
// during an armed run, the session drains the records into
// Diagnostic values (and the diagnostic sink), and
// classification.exit_jump_raw carries the pending as armed.
//
// GNU anchors: read-time EOF diagnostics (parse.y:5419-5437),
// yyerror's EOF path (parse.y:6890-6901), parser_error under
// errexit exit_shell(2)s (error.c:324-327), and a parse error
// alone is a DISCARD (evalstring.c:585-601).

use crate::api::capabilities::DiagnosticSink;
use crate::api::diagnostic::{Diagnostic, DiagnosticKind};

#[test]
fn issue863_gap2_unclosed_quote_reports_a_diagnostic_value() {
    let mut session = Session::builder().build().expect("session builds");
    let mut options = RunOptions::new();
    options.source_name = Some("gap2-pin".to_string());
    let outcome = session.run("echo 'abc", &options).expect("run");
    assert_eq!(outcome.status, 2);
    assert!(outcome.classification.parse_error);
    assert_eq!(outcome.diagnostics.len(), 1);
    let diagnostic = &outcome.diagnostics[0];
    assert_eq!(diagnostic.kind, DiagnosticKind::Parse);
    assert_eq!(
        diagnostic.message,
        "unexpected EOF while looking for matching `''"
    );
    assert_eq!(diagnostic.source_name.as_deref(), Some("gap2-pin"));
    assert_eq!(diagnostic.line, Some(1));
    assert_eq!(diagnostic.status, None);
}

#[test]
fn issue863_gap2_unclosed_comsub_reports_matching_paren() {
    let mut session = Session::builder().build().expect("session builds");
    let outcome = session.run("echo $(abc", &RunOptions::new()).expect("run");
    assert_eq!(outcome.status, 2);
    assert!(outcome.classification.parse_error);
    assert_eq!(outcome.diagnostics.len(), 1);
    assert_eq!(
        outcome.diagnostics[0].message,
        "unexpected EOF while looking for matching `)'"
    );
    // The comsub verdict class reports the EOF line, not the
    // opener's: GNU 5.3.20 on `echo $(abc` prints
    // "line 2: unexpected EOF while looking for matching `)'"
    // (captain-verified probe; the quote class below reports
    // its opener line instead).
    assert_eq!(outcome.diagnostics[0].line, Some(2));
}

#[test]
fn issue863_gap2_midstream_syntax_error_reports_near_value() {
    let mut session = Session::builder().build().expect("session builds");
    let outcome = session.run("echo ok\n)", &RunOptions::new()).expect("run");
    assert_eq!(outcome.status, 2);
    assert!(outcome.classification.parse_error);
    assert_eq!(outcome.diagnostics.len(), 1);
    assert_eq!(
        outcome.diagnostics[0].message,
        "syntax error near unexpected token `)'"
    );
    assert_eq!(outcome.diagnostics[0].line, Some(2));
}

#[test]
fn issue863_gap2_heredoc_delimiter_unclosed_quote_reports() {
    // The delimiter-word shape of issue160's text pin
    // (`cat << "q`): the quote opens inside the heredoc
    // delimiter word on the command line and never closes —
    // the WORD read fails before any heredoc is gathered
    // (parse.y:5419-5437). A quote in a heredoc BODY is
    // literal text and reports nothing (GNU-verified).
    let mut session = Session::builder().build().expect("session builds");
    let outcome = session.run("cat << \"q", &RunOptions::new()).expect("run");
    assert_eq!(outcome.status, 2);
    assert!(outcome.classification.parse_error);
    assert_eq!(outcome.diagnostics.len(), 1);
    assert_eq!(
        outcome.diagnostics[0].message,
        "unexpected EOF while looking for matching `\"'"
    );
    assert_eq!(outcome.diagnostics[0].line, Some(1));
}

#[test]
fn issue863_gap2_clean_runs_report_no_diagnostics() {
    // Line-offset route.
    let mut session = Session::builder().build().expect("session builds");
    let outcome = session.run("echo hi", &RunOptions::new()).expect("run");
    assert_eq!(outcome.status, 0);
    assert!(outcome.diagnostics.is_empty());
    // Grouped route.
    let mut session = issue863_gap1_interactive_session();
    let options = issue863_gap1_interactive_options();
    let outcome = session.run("echo hi", &options).expect("run");
    assert_eq!(outcome.status, 0);
    assert!(outcome.diagnostics.is_empty());
}

#[test]
fn issue863_gap2_grouped_route_reports_diagnostics() {
    // Interactive options route an ordinary source through the
    // grouped driver; its marker-node reports record the same
    // values the line route's do.
    let mut session = issue863_gap1_interactive_session();
    let options = issue863_gap1_interactive_options();
    let outcome = session.run("echo ok; echo )bad", &options).expect("run");
    assert_eq!(outcome.status, 2);
    assert!(outcome.classification.parse_error);
    assert_eq!(outcome.diagnostics.len(), 1);
    assert_eq!(
        outcome.diagnostics[0].message,
        "syntax error near unexpected token `)'"
    );
}

#[test]
fn issue863_gap2_parse_error_under_errexit_still_reports() {
    let mut session = Session::builder().build().expect("session builds");
    session.run("set -e", &RunOptions::new()).expect("run");
    let outcome = session
        .run("echo ok; echo )bad", &RunOptions::new())
        .expect("run");
    assert_eq!(outcome.status, 2);
    let class = outcome.classification;
    assert!(class.parse_error);
    assert!(class.errexit_break);
    assert_eq!(class.unwind, Some(RunUnwind::ErrexitBreak));
    assert_eq!(outcome.diagnostics.len(), 1);
    assert_eq!(outcome.diagnostics[0].kind, DiagnosticKind::Parse);
}

/// rubash#2860: one echo scenario, run inside the re-executed
/// child process of the two pins below (the issue2084 pattern —
/// the offending-line echo is part of the run's TEXT report on
/// fd 2, not of its diagnostic values, so only a child process's
/// captured stderr can pin it). Asserts the value surface here;
/// the parent asserts the rendered text.
///
/// The shapes pair a stray close with (a) a one-line input, (b) a
/// complete earlier line, (c) a complete command sharing the
/// offending line, (d) a subshell list. GNU's reader unit is the
/// line (parse.y:6814 print_offending_line echoes the offending
/// line verbatim; the unit voiding of rubash#1138): the earlier
/// line runs, the offending line's own commands never do.
fn issue2860_echo_scenario(session: &mut Session, options: &RunOptions) {
    let cases: [(&str, &str, usize); 4] = [
        ("echo a;;", "syntax error near unexpected token `;;'", 1),
        (
            "echo ok\necho )bad",
            "syntax error near unexpected token `)'",
            2,
        ),
        (
            "echo one\necho two; echo )bad",
            "syntax error near unexpected token `)'",
            2,
        ),
        (
            "(printf a; printf b);)",
            "syntax error near unexpected token `)'",
            1,
        ),
    ];
    for (source, message, line) in cases {
        let outcome = session.run(source, options).expect("run");
        assert_eq!(outcome.status, 2, "{source}");
        assert!(outcome.classification.parse_error, "{source}");
        assert_eq!(outcome.diagnostics.len(), 1, "{source}");
        assert_eq!(outcome.diagnostics[0].message, message, "{source}");
        assert_eq!(outcome.diagnostics[0].line, Some(line), "{source}");
    }
}

/// Parent half of the #2860 echo pins: re-execute `test_name`
/// in a child process gated by `gate`, then assert on the
/// child's captured streams — every offending line echoed
/// VERBATIM, the name never echoed as a line, no token
/// reconstruction, and the voided subshell list never ran.
fn issue2860_echo_parent(test_name: &str, gate: &str, name: &str) {
    let exe = std::env::current_exe().expect("test exe");
    let output = std::process::Command::new(exe)
        .args(["--exact", test_name, "--nocapture"])
        .env(gate, "1")
        .output()
        .expect("child test process spawns");
    assert!(
        output.status.success(),
        "child scenario failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    for verbatim in [
        "`echo a;;'",
        "`echo )bad'",
        "`echo two; echo )bad'",
        "`(printf a; printf b);)'",
    ] {
        assert!(stderr.contains(verbatim), "missing {verbatim} in: {stderr}");
    }
    assert!(
        !stderr.contains(&format!("`{name}'")),
        "the source name was echoed as the offending line: {stderr}"
    );
    for reconstruction in ["echo ) bad", "echo two ; echo"] {
        assert!(
            !stderr.contains(reconstruction),
            "token reconstruction leaked: {stderr}"
        );
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("ok"), "earlier line must run: {stdout}");
    assert!(stdout.contains("one"), "earlier line must run: {stdout}");
    assert!(
        !stdout.contains("ab"),
        "the voided subshell list must not run: {stdout}"
    );
}

#[test]
fn issue2860_named_source_echoes_the_input_line_not_the_name() {
    if std::env::var_os("ISSUE2860_NAMED_CHILD").is_none() {
        issue2860_echo_parent(
            "api::consumer_tests::run_and_diagnostics::issue2860_named_source_echoes_the_input_line_not_the_name",
            "ISSUE2860_NAMED_CHILD",
            "bash",
        );
        return;
    }
    let mut options = RunOptions::new();
    options.source_name = Some("bash".to_string());
    let mut session = Session::builder().build().expect("session builds");
    issue2860_echo_scenario(&mut session, &options);
}

#[test]
fn issue2860_argv0_seeded_session_echoes_the_input_line_not_the_name() {
    // The host shape: niubash seeds the builder's argv0 with the
    // script name, and `run` falls back to it for the source
    // name. The echo must still be the input's line.
    if std::env::var_os("ISSUE2860_ARGV0_CHILD").is_none() {
        issue2860_echo_parent(
            "api::consumer_tests::run_and_diagnostics::issue2860_argv0_seeded_session_echoes_the_input_line_not_the_name",
            "ISSUE2860_ARGV0_CHILD",
            "gap2860.sh",
        );
        return;
    }
    let mut session = Session::builder()
        .argv0("gap2860.sh")
        .build()
        .expect("session builds");
    issue2860_echo_scenario(&mut session, &RunOptions::new());
}

#[test]
fn issue863_gap2_exit_jump_raw_discriminates_the_unwind_classes() {
    // A real exit arms the pending and stands as a jump on
    // every read.
    let mut session = Session::builder().build().expect("session builds");
    let outcome = session.run("exit 3", &RunOptions::new()).expect("run");
    assert!(outcome.classification.exit_jump_raw);
    assert!(outcome.classification.exit_jump);

    // The discriminating cell: an errexit break arms the raw
    // pending (evalstring.c:396-403 re-raises both classes)
    // while the corrected read says no jump stood.
    let mut session = Session::builder().build().expect("session builds");
    session.run("set -e", &RunOptions::new()).expect("run");
    let outcome = session.run("false", &RunOptions::new()).expect("run");
    let class = outcome.classification;
    assert!(class.exit_jump_raw);
    assert!(!class.exit_jump);
    assert_eq!(class.unwind, Some(RunUnwind::ErrexitBreak));

    // The grouped route reports the same pair.
    let mut session = issue863_gap1_interactive_session();
    let options = issue863_gap1_interactive_options();
    session.run("set -e", &options).expect("run");
    let outcome = session
        .run("false; echo unreachable", &options)
        .expect("run");
    let class = outcome.classification;
    assert!(class.exit_jump_raw);
    assert!(!class.exit_jump);
    assert_eq!(class.unwind, Some(RunUnwind::ErrexitBreak));

    // An ordinary run arms nothing.
    let mut session = Session::builder().build().expect("session builds");
    let outcome = session.run("true", &RunOptions::new()).expect("run");
    assert!(!outcome.classification.exit_jump_raw);
    assert!(!outcome.classification.exit_jump);
}

#[test]
fn issue863_gap2_prompt_command_errexit_break_drains_raw() {
    // The PROMPT_COMMAND tail read niu performs after
    // run_prompt_command: a failing prompt command under
    // `set -e` arms the raw pending, and the PC runner's
    // re-arm (rubash#433 — the jump is re-armed for the
    // reader to honor) makes the corrected read stand too:
    // on this route the raw and corrected reads agree, and
    // both now arrive as one drained value instead of a
    // hand-polled pending.
    let mut session = issue863_gap1_interactive_session();
    let options = issue863_gap1_interactive_options();
    session.run("set -e", &options).expect("run");
    session.run("PROMPT_COMMAND=false", &options).expect("run");
    assert_eq!(session.run_prompt_command(), Some(1));
    let class = session.take_classification();
    assert!(class.exit_jump_raw);
    assert!(class.exit_jump);
    assert_eq!(class.unwind, None);
}

#[derive(Clone, Default)]
struct Issue863Gap2Sink(Rc<RefCell<Vec<Diagnostic>>>);

impl DiagnosticSink for Issue863Gap2Sink {
    fn diagnostic(&mut self, diagnostic: &Diagnostic) {
        self.0.borrow_mut().push(diagnostic.clone());
    }
}

#[test]
fn issue863_gap2_sink_receives_the_run_diagnostics() {
    let sink = Issue863Gap2Sink::default();
    let mut session = Session::builder()
        .diagnostic_sink(Box::new(sink.clone()))
        .build()
        .expect("session builds");
    let mut options = RunOptions::new();
    options.source_name = Some("sink-pin".to_string());
    let outcome = session.run("echo 'abc", &options).expect("run");
    assert_eq!(outcome.diagnostics.len(), 1);
    let delivered = sink.0.borrow();
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0], outcome.diagnostics[0]);
    assert_eq!(delivered[0].source_name.as_deref(), Some("sink-pin"));
}

#[test]
fn issue863_gap2_driver_route_produces_the_same_values() {
    // The equivalence basis for the host migration: the values
    // Session::run returns for an unclosed source are the
    // records the driver route itself produces on an armed
    // executor — same status, same message, same line.
    let source = "echo 'abc";
    let mut executor = Executor::new();
    executor.arm_run_diagnostics();
    let status = crate::script_driver::run_source_with_line_offset(
        &mut executor,
        source,
        false,
        0,
        None,
        Some("gap2-pin"),
    );
    let records = executor.take_run_diagnostics();
    assert_eq!(records.len(), 1);

    let mut session = Session::builder().build().expect("session builds");
    let mut options = RunOptions::new();
    options.source_name = Some("gap2-pin".to_string());
    let outcome = session.run(source, &options).expect("run");
    assert_eq!(outcome.status, status);
    assert_eq!(outcome.diagnostics.len(), 1);
    assert_eq!(outcome.diagnostics[0].message, records[0].message);
    assert_eq!(outcome.diagnostics[0].line, records[0].line);
}
