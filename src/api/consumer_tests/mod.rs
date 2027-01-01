//! PLAN row 6 exit gate: a consumer test at niubash's scale,
//! driven end-to-end through the Tier-A-shaped surface.
//!
//! Act 1 is the host act (§5.3's census made flesh): a host drives
//! a session line by line and touches state ONLY through
//! [`StateViews`] between runs — variables, arrays, options, last
//! status, positional parameters, cwd, aliases, functions — and the
//! shell it drives observes every write, because the views write
//! through the engine's own machinery.
//!
//! Act 2 is the debugger act: a session stops a real debuggee at
//! two breakpoints, and the inspection snapshot the consult
//! captured is checked item by item against what the debuggee
//! itself prints at the same stop (`declare -p`, `caller`) — the
//! alignment table of the row-6 gate, enforced as a test.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::views::{InspectionSnapshot, VariableValue};
use crate::debugger::driver::{SessionDriver, StopLoop, StopLoopOutcome};
use crate::debugger::inspect::{render_caller, render_where, VariablePartition};
use crate::debugger::session::{DebugSession, StepArming};
use crate::executor::Executor;

mod providers_and_errors;
mod run_and_diagnostics;
mod token_view;
mod views_and_completion;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-150-views-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn run(executor: &mut Executor, line: &str) -> i32 {
    crate::script_driver::run_source(executor, line, false)
}

fn read(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).expect("output file written by the script")
}

/// The native spelling of a path the shell printed (its `pwd`
/// output): on Windows the shell namespace spells a drive path
/// `/c/...`; everywhere else the printed spelling is already the
/// native one. Only the drive-letter class is translated — the
/// temp dirs these tests use always live on one.
fn shell_spelling_to_native(text: &str) -> PathBuf {
    if cfg!(windows) {
        if let Some(rest) = text.strip_prefix('/') {
            let mut chars = rest.chars();
            if let (Some(drive), Some('/')) = (chars.next(), chars.next()) {
                if drive.is_ascii_alphabetic() {
                    return PathBuf::from(format!("{drive}:/{}", chars.as_str()));
                }
            }
        }
    }
    PathBuf::from(text)
}

#[test]
fn act1_host_drives_session_through_state_views_only() {
    let dir = temp_dir("act1");
    let dir_text = dir.to_string_lossy().into_owned();
    let mut executor = Executor::new();

    // Host-side setup, through the views only.
    {
        let mut views = executor.state_views();
        views.variables().set("OUT", &dir_text);
        views.variables().set("GREETING", "hello world");
        views.variables().set_exported("GREETING", true);
        assert!(
            views
                .environment()
                .contains(&("GREETING".to_string(), "hello world".to_string())),
            "the exported variable is in the child environment view"
        );
        views.set_positional(vec!["one".to_string(), "two".to_string()]);
    }
    assert_eq!(
        run(
            &mut executor,
            "printf '%s' \"$GREETING\" > \"$OUT/greeting.txt\""
        ),
        0
    );
    assert_eq!(read(&dir, "greeting.txt"), "hello world");
    assert_eq!(
        run(&mut executor, "printf '%s' \"$# $1 $2\" > \"$OUT/pos.txt\""),
        0
    );
    assert_eq!(read(&dir, "pos.txt"), "2 one two");
    // Set $? last, immediately before the read: every run in between
    // would (correctly) replace it with its own status.
    executor.state_views().set_last_status(7);
    assert_eq!(
        run(&mut executor, "printf '%s' \"$?\" > \"$OUT/status.txt\""),
        0
    );
    assert_eq!(
        read(&dir, "status.txt"),
        "7",
        "the host-set $? is the shell's $?"
    );

    // Options: both families answer, unknown names refuse honestly.
    {
        let mut views = executor.state_views();
        let mut options = views.options();
        assert!(options.set("extglob", true));
        assert_eq!(options.get("extglob"), Some(true));
        assert_eq!(options.get("no_such_option_xyz"), None);
        assert!(!options.set("no_such_option_xyz", true));
        assert!(!options.list().is_empty());
    }
    assert_eq!(
        run(
            &mut executor,
            "shopt -q extglob; printf '%s' \"$?\" > \"$OUT/opt.txt\""
        ),
        0
    );
    assert_eq!(
        read(&dir, "opt.txt"),
        "0",
        "the view-set option is the shell's option"
    );

    // Arrays through the typed-cell view; declarations byte-match
    // the shell's own `declare -p`.
    {
        let mut views = executor.state_views();
        let mut variables = views.variables();
        assert!(variables.set_array("ARR", &[(0, "a".to_string()), (2, "cee".to_string())],));
        assert!(
            !variables.set_array("NEG", &[(-1, "x".to_string())]),
            "a negative index refuses"
        );
        assert!(variables.set_assoc(
            "MAP",
            &[
                ("k2".to_string(), "v2".to_string()),
                ("k1".to_string(), "v1".to_string()),
            ],
        ));
        let arr = variables.get("ARR").expect("ARR captured");
        assert_eq!(
            arr.value,
            VariableValue::Indexed(vec![(0, "a".to_string()), (2, "cee".to_string())]),
            "a sparse array snapshots sparse"
        );
        assert_eq!(
            arr.declaration.as_deref(),
            Some("declare -a ARR=([0]=\"a\" [2]=\"cee\")")
        );
        let map = variables.get("MAP").expect("MAP captured");
        assert_eq!(
            map.value,
            VariableValue::Associative(vec![
                ("k1".to_string(), "v1".to_string()),
                ("k2".to_string(), "v2".to_string()),
            ]),
            "associative entries snapshot sorted by key"
        );
    }
    assert_eq!(
        run(
            &mut executor,
            "printf '%s' \"${ARR[2]} ${#ARR[@]} ${MAP[k1]}\" > \"$OUT/arr.txt\""
        ),
        0
    );
    assert_eq!(read(&dir, "arr.txt"), "cee 2 v1");
    assert_eq!(
        run(&mut executor, "declare -p MAP > \"$OUT/mapdecl.txt\""),
        0
    );
    {
        let mut views = executor.state_views();
        let map = views.variables().get("MAP").expect("MAP still captured");
        assert_eq!(
            map.declaration.as_deref(),
            Some(read(&dir, "mapdecl.txt").trim_end()),
            "snapshot declaration and declare -p are the same bytes"
        );
    }

    // cwd through the cd machinery: PWD and the session field move
    // together; a failed move changes nothing.
    let subdir = dir.join("sub");
    std::fs::create_dir_all(&subdir).expect("subdir");
    let subdir_canon = std::fs::canonicalize(&subdir).expect("canonical subdir");
    // The session field carries the getcwd form of the canonical path:
    // canonicalize's extended-length `\\?\` prefix is a Rust/Win32
    // artifact GNU's getcwd never reports (unixwin/niubash#659), so
    // the field comparisons use the de-verbatimized form; the raw
    // canonical value remains the filesystem-identity yardstick for
    // the printed-pwd comparison below.
    let subdir_field_form = crate::executor::path::strip_verbatim_prefix(&subdir_canon);
    {
        let mut views = executor.state_views();
        assert!(views.set_cwd(&subdir));
        assert_eq!(views.cwd(), subdir_field_form.as_path());
        assert!(!views.set_cwd(PathBuf::from("/nonexistent-150-views").as_path()));
        assert_eq!(
            views.cwd(),
            subdir_field_form.as_path(),
            "a failed cd leaves the cwd"
        );
    }
    assert_eq!(run(&mut executor, "pwd > \"$OUT/pwd.txt\""), 0);
    // `pwd` prints the shell spelling of the directory (the shell
    // namespace on Windows, the logical path through symlinks on
    // macOS); the view-set cwd is the native path in getcwd form.
    // The two spellings differ as strings (on Windows by the `/c/`
    // namespace and 8.3 short names; on macOS by `/private`), so
    // compare filesystem identity instead:
    // canonicalize the printed spelling and require the same
    // directory the view set.
    let pwd_text = read(&dir, "pwd.txt").trim_end().to_string();
    let pwd_canon = std::fs::canonicalize(shell_spelling_to_native(&pwd_text))
        .expect("the shell's pwd names a real directory");
    assert_eq!(
        pwd_canon, subdir_canon,
        "the shell's pwd is the view-set cwd"
    );

    // Aliases and functions through the views.
    {
        let mut views = executor.state_views();
        views.define_alias("ll", "ls -l");
        assert!(views
            .aliases()
            .contains(&("ll".to_string(), "ls -l".to_string())));
        assert!(views.undefine_alias("ll"));
        assert!(!views.undefine_alias("ll"));
    }
    assert_eq!(run(&mut executor, "myfn() { return 3; }"), 0);
    {
        let mut views = executor.state_views();
        assert!(views.has_function("myfn"));
        assert!(views.functions().contains(&"myfn".to_string()));
        assert!(views.undefine_function("myfn"));
        assert!(!views.has_function("myfn"));
    }

    // Unset through the unset builtin's own leaf sequence.
    {
        let mut views = executor.state_views();
        assert!(views.variables().unset("GREETING"));
        assert!(
            !views.variables().unset("GREETING"),
            "a second unset reports not-bound"
        );
        assert!(
            !views.variables().unset("BASH_SOURCE"),
            "the att_nounset stack arrays refuse unbinding"
        );
    }
    assert_eq!(
        run(
            &mut executor,
            "printf '%s' \"${GREETING-unset}\" > \"$OUT/unset.txt\""
        ),
        0
    );
    assert_eq!(read(&dir, "unset.txt"), "unset");

    // Dynamic state reads: PIPESTATUS after a pipeline, $? after a
    // failure — the same getters the expander uses.
    assert_eq!(run(&mut executor, "true | false"), 1);
    {
        let mut views = executor.state_views();
        let pipe = views
            .variables()
            .get("PIPESTATUS")
            .expect("PIPESTATUS captured");
        assert!(pipe.dynamic);
        assert_eq!(
            pipe.value,
            VariableValue::Indexed(vec![(0, "0".to_string()), (1, "1".to_string())])
        );
        let inspection = views.inspection();
        assert_eq!(inspection.dynamic.last_status, 1);
        assert_eq!(inspection.dynamic.pipestatus, vec![(0, 0), (1, 1)]);
    }
}

/// Holds the gate test lock and guarantees the gate is disarmed
/// when the test ends (the gate is process-global).
struct GateTestSpan {
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl GateTestSpan {
    fn new() -> Self {
        let lock = crate::debugger::gate::GATE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Self { _lock: lock }
    }
}

impl Drop for GateTestSpan {
    fn drop(&mut self) {
        crate::debugger::SESSION_ACTIVE.disarm();
    }
}

type StopHandler = Box<dyn FnMut(&mut DebugSession) -> StopLoopOutcome>;

struct InspectLoop {
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    stops: Rc<RefCell<Vec<(Option<u32>, InspectionSnapshot)>>>,
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    command_texts: Rc<RefCell<Vec<(Option<u32>, Option<String>)>>>,
    handler: StopHandler,
}

impl StopLoop for InspectLoop {
    fn serve(&mut self, session: &mut DebugSession) -> StopLoopOutcome {
        if let Some(inspection) = session.inspection().cloned() {
            let line = session
                .last_stop()
                .and_then(|stop| stop.location.as_ref().map(|loc| loc.line));
            self.stops.borrow_mut().push((line, inspection));
            let command_text = session
                .last_stop()
                .and_then(|stop| stop.command_text.clone());
            self.command_texts.borrow_mut().push((line, command_text));
        }
        (self.handler)(session)
    }
}

/// Debug dump of every recorded stop (line, frame count, dynamic
/// state) for diagnosing stop attribution in this test.
fn dump_stops(stops: &[(Option<u32>, InspectionSnapshot)]) -> String {
    stops
        .iter()
        .map(|(line, snap)| {
            format!(
                "line={line:?} frames={:?} bash_command={:?} pipestatus={:?}",
                snap.frames
                    .iter()
                    .map(|frame| frame.function.as_str())
                    .collect::<Vec<_>>(),
                snap.dynamic.bash_command,
                snap.dynamic.pipestatus
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Parse a `declare -p` output file into (name, line) pairs: the
/// name is the token after the flags word.
fn declaration_lines(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let rest = line.strip_prefix("declare ")?;
            let (_flags, tail) = rest.split_once(' ')?;
            let name: String = tail
                .chars()
                .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
                .collect();
            Some((name, line.to_string()))
        })
        .collect()
}

#[test]
fn act2_inspection_snapshot_matches_debuggee_own_output() {
    let _span = GateTestSpan::new();
    let dir = temp_dir("act2");
    let dir_text = dir.to_string_lossy().into_owned();
    // Line numbers are load-bearing (breakpoints and caller lines
    // name them); the vector index + 1 is the line number.
    let lines = [
        "shopt -s extdebug",
        "SCALAR=\"hello world\"",
        "declare -i NUM=42",
        "readonly RO=locked",
        "export EXP=shipped",
        "ARR=([0]=\"a\" [2]=\"cee\")",
        "declare -A MAP=([k1]=\"v1\" [k2]=\"v2\")",
        "declare UNSETV",
        "REF=SCALAR",
        "declare -n NR=SCALAR",
        "false | true | false",
        "declare -p PIPESTATUS > \"$OUT/pipe.txt\"",
        "inner() {",
        "  declare -p SCALAR NUM RO EXP ARR MAP UNSETV NR L LUNSET FUNCNAME PIPESTATUS > \"$OUT/decl.txt\"",
        "  caller 0 > \"$OUT/caller0.txt\"",
        "  caller 1 > \"$OUT/caller1.txt\"",
        "}",
        "outer() {",
        "  local L=\"local val\"",
        "  local LUNSET",
        "  inner p1 p2",
        "}",
        "outer",
    ];
    let script = lines.join("\n") + "\n";
    let script_path = dir.join("probe.sh");
    std::fs::write(&script_path, &script).expect("write script");
    let script_path_text = script_path.to_string_lossy().into_owned();

    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    let stops: Rc<RefCell<Vec<(Option<u32>, InspectionSnapshot)>>> =
        Rc::new(RefCell::new(Vec::new()));
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    let command_texts: Rc<RefCell<Vec<(Option<u32>, Option<String>)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let file_for_bp = script_path_text.clone();
    let driver = SessionDriver::new(
        DebugSession::new(),
        Box::new(InspectLoop {
            stops: stops.clone(),
            command_texts: command_texts.clone(),
            handler: Box::new(move |session: &mut DebugSession| {
                if session.last_stop().map(|stop| stop.reason)
                    == Some(crate::debugger::event::StopReason::Entry)
                {
                    session
                        .breakpoints_mut()
                        .insert_line(file_for_bp.clone(), 12);
                    session
                        .breakpoints_mut()
                        .insert_line(file_for_bp.clone(), 14);
                }
                StopLoopOutcome::Resume(StepArming::Continue)
            }),
        }),
    );
    let mut executor = Executor::new();
    executor.set_env("OUT", &dir_text);
    executor.install_debug_session(driver);
    // The path is interpolated into shell source, so quote it: an
    // unquoted native Windows spelling cannot survive the lexer
    // (a backslash in a bare word is an escape and eats the path
    // separators, so the source fails before anything runs).
    let status = run(&mut executor, &format!(". \"{script_path_text}\""));
    assert_eq!(status, 0);

    let stops = stops.borrow();
    let at = |line: u32| {
        stops
            .iter()
            .find(|(stop_line, _)| *stop_line == Some(line))
            .map(|(_, inspection)| inspection)
            .unwrap_or_else(|| panic!("a stop was recorded at line {line}\n{}", dump_stops(&stops)))
    };

    // The stop right after the pipeline: PIPESTATUS in the snapshot
    // is the pipeline's, and its declaration is byte-identical to
    // the `declare -p PIPESTATUS` the debuggee prints at that stop.
    let pipe_stop = at(12);
    assert_eq!(
        pipe_stop.dynamic.pipestatus,
        vec![(0, 1), (1, 0), (2, 1)],
        "PIPESTATUS at the stop is the pipeline's statuses"
    );
    let pipe_decl = pipe_stop
        .variable("PIPESTATUS")
        .and_then(|var| var.declaration.clone())
        .expect("PIPESTATUS declaration captured");
    assert_eq!(
        pipe_decl,
        read(&dir, "pipe.txt").trim_end(),
        "snapshot PIPESTATUS declaration == declare -p PIPESTATUS at the same stop"
    );
    // $BASH_COMMAND at a funnel stop is the about-to-run command
    // (design 7.3; the section 4.2 ordering refreshes the
    // engine's cell before the consult — WP-7 closed the
    // one-command lag this fixture originally recorded, under
    // which the read was the pipeline's last stage, `false`).
    // The snapshot's dynamic read equals the stop's own frozen
    // command text — line 12's command rendered the way
    // print_cmd.c:1150 print_redirection prints it (the redirectee
    // word keeps its source quotes — rubash#3539), the command
    // this stop precedes.
    let stop_text = command_texts
        .borrow()
        .iter()
        .find(|(stop_line, _)| *stop_line == Some(12))
        .and_then(|(_, text)| text.clone())
        .expect("the line-12 stop recorded its command text");
    assert_eq!(stop_text, "declare -p PIPESTATUS > \"$OUT/pipe.txt\"");
    assert_eq!(
        pipe_stop.dynamic.bash_command.as_deref(),
        Some(stop_text.as_str()),
        "BASH_COMMAND at the stop is the about-to-run command\n{}",
        dump_stops(&stops)
    );

    // The stop inside `inner`: the full battery aligns with the
    // debuggee's own declare -p, printed at the same stop.
    let inner_stop = at(14);
    let declared = declaration_lines(&read(&dir, "decl.txt"));
    assert_eq!(
        declared.len(),
        12,
        "the battery printed twelve declarations"
    );
    for (name, line) in &declared {
        let snapshot = inner_stop
            .variable(name)
            .unwrap_or_else(|| panic!("{name} captured at the inner stop"));
        assert_eq!(
            snapshot.declaration.as_deref(),
            Some(line.as_str()),
            "snapshot declaration for {name} == the debuggee's declare -p line"
        );
    }
    let var = |name: &str| {
        inner_stop
            .variable(name)
            .expect("battery variable captured")
    };
    assert_eq!(var("SCALAR").value.as_scalar(), Some("hello world"));
    assert!(
        var("NUM").attrs.integer,
        "declare -i is in the snapshot attrs"
    );
    assert!(var("RO").attrs.readonly);
    assert!(var("EXP").attrs.exported);
    assert!(var("NR").attrs.nameref);
    assert_eq!(var("NR").value.as_scalar(), Some("SCALAR"));
    assert_eq!(var("UNSETV").value, VariableValue::Unset);
    assert_eq!(var("L").value.as_scalar(), Some("local val"));
    assert_eq!(
        var("L").scope_depth,
        Some(1),
        "outer's local is one scope out from inner"
    );
    assert_eq!(var("LUNSET").value, VariableValue::Unset);
    assert_eq!(var("LUNSET").scope_depth, Some(1));
    assert_eq!(
        var("ARR").value,
        VariableValue::Indexed(vec![(0, "a".to_string()), (2, "cee".to_string())])
    );
    assert_eq!(
        var("MAP").value,
        VariableValue::Associative(vec![
            ("k1".to_string(), "v1".to_string()),
            ("k2".to_string(), "v2".to_string()),
        ])
    );

    // Frames: the zip the snapshot renders is the stack `caller`
    // reads — the WP-6 rendering of the snapshot equals the
    // debuggee's own caller output at the same stop.
    // The frame stack below `outer` is the harness's own shape
    // (the driver input sources the probe file, so a `source`
    // frame — and the driver's bottom frame — sit under it, the
    // same shape GNU shows for nested sourcing). The battery pins
    // the two function frames and lets the caller comparisons
    // below validate the rest of the zip against the debuggee.
    assert!(
        inner_stop.frames.len() >= 3,
        "inner, outer, and the sourcing frame(s) below"
    );
    assert_eq!(inner_stop.frames[0].function, "inner");
    assert_eq!(inner_stop.frames[1].function, "outer");
    assert_eq!(
        inner_stop.frames[0].args,
        vec!["p1".to_string(), "p2".to_string()],
        "frame args in call order (extdebug materialized)"
    );
    assert_eq!(
        render_caller(&inner_stop.frames, 0).as_deref(),
        Some(read(&dir, "caller0.txt").trim_end()),
        "render_caller(0) == caller 0 at the same stop"
    );
    assert_eq!(
        render_caller(&inner_stop.frames, 1).as_deref(),
        Some(read(&dir, "caller1.txt").trim_end()),
        "render_caller(1) == caller 1 at the same stop"
    );
    let where_text = render_where(inner_stop);
    assert!(
        where_text.contains("#0 inner"),
        "where renders the innermost frame first"
    );
    assert!(where_text.contains("#1 outer"));
    let locals = crate::debugger::inspect::render_variables(inner_stop, VariablePartition::Locals);
    assert!(
        locals.contains("L=\"local val\""),
        "the locals partition renders the local"
    );
    assert!(
        !locals.contains("SCALAR"),
        "the locals partition excludes globals"
    );

    // Nameref resolution through the view reads the final value.
    let mut views = executor.state_views();
    assert_eq!(
        views.variables().resolved_value("NR").as_deref(),
        Some("hello world"),
        "NR (nameref to SCALAR) resolves to the scalar's value"
    );
}

// ---- rubash#2084 / rubash#2130: Session <-> environment boundary ----
//
// #2130: the invocation shape is declared construction data
// (InvocationShape on the builder); engine decision points read the
// typed executor state, and the __RUBASH_* carriers survive only as
// projections for observable faces. #2084: a root Session's era of
// process-global writes (signal policy, umask, env mirror) is
// restored when the last root executor drops.

use super::capabilities::StartupClass;
use super::session::{InvocationShape, RespawnSource, RunOptions, Session};

#[test]
fn issue2130_invocation_shape_reaches_executor_state() {
    let session = Session::builder()
        .invocation_shape(InvocationShape::login_interactive())
        .build()
        .expect("session builds");
    let shape = session.invocation_shape();
    assert!(shape.interactive && shape.login);
    assert_eq!(shape.respawn, RespawnSource::Fresh);
    assert!(session.executor().invocation_interactive());
    assert!(session.executor().invocation_login());

    // The legacy per-flag builder methods declare the same shape.
    let session = Session::builder()
        .login_shell(true)
        .interactive(true)
        .build()
        .expect("session builds");
    let shape = session.invocation_shape();
    assert!(shape.interactive && shape.login);
    assert!(session.executor().invocation_interactive());
    assert!(session.executor().invocation_login());
}

#[test]
fn issue2130_forged_carrier_assignment_does_not_flip_decisions() {
    let mut session = Session::builder().build().expect("session builds");
    assert!(!session.executor().invocation_interactive());
    assert!(!session.executor().invocation_login());
    // A script assignment to a carrier name is a variable write, not
    // a shape declaration: the typed decision state must not move.
    session
        .run(
            "__RUBASH_INTERACTIVE=1\n__RUBASH_LOGIN_SHELL=1",
            &RunOptions::new(),
        )
        .expect("run");
    assert!(!session.executor().invocation_interactive());
    assert!(!session.executor().invocation_login());
    // The host funnel, by contrast, is a legitimate shape write: it
    // moves the typed state (and keeps the carrier projection in
    // step), and removing the carrier clears both.
    session.executor_mut().set_env("__RUBASH_INTERACTIVE", "1");
    assert!(session.executor().invocation_interactive());
    session.executor_mut().remove_env("__RUBASH_INTERACTIVE");
    assert!(!session.executor().invocation_interactive());
}

#[test]
fn issue2130_engine_child_shape_skips_startup_files() {
    let dir = temp_dir("issue2130-respawn");
    let env_file = dir.join("env.sh");
    let marker = dir.join("sourced.txt");
    std::fs::write(&env_file, format!("printf x > '{}'", marker.display())).expect("env file");
    let mut fresh = Session::builder()
        .env("BASH_ENV", env_file.to_string_lossy().into_owned())
        .build()
        .expect("session builds");
    fresh
        .source_startup_files(StartupClass::EnvFile)
        .expect("startup chain runs");
    assert!(
        marker.exists(),
        "control: a fresh session sources $BASH_ENV"
    );
    std::fs::remove_file(&marker).expect("marker cleanup");

    let mut shape = InvocationShape::new();
    shape.respawn = RespawnSource::EngineChild;
    let mut child = Session::builder()
        .env("BASH_ENV", env_file.to_string_lossy().into_owned())
        .invocation_shape(shape)
        .build()
        .expect("session builds");
    child
        .source_startup_files(StartupClass::EnvFile)
        .expect("startup chain is a no-op, not an error");
    assert!(
        !marker.exists(),
        "an engine-child session runs no startup chain (execute_cmd.c:1576)"
    );
}

/// The #2084 end-to-end pin. Process-global state (signal
/// dispositions, umask, the env mirror) is only deterministic when
/// no sibling test's session era overlaps, so the scenario runs in a
/// re-executed child test process; the parent asserts its exit.
#[test]
fn issue2084_session_end_restores_host_process_state() {
    if std::env::var_os("ISSUE2084_CHILD_SCENARIO").is_none() {
        let exe = std::env::current_exe().expect("test exe");
        let status = std::process::Command::new(exe)
            .args([
                "--exact",
                "api::consumer_tests::issue2084_session_end_restores_host_process_state",
                "--nocapture",
            ])
            .env("ISSUE2084_CHILD_SCENARIO", "1")
            .status()
            .expect("child test process spawns");
        assert!(status.success(), "child scenario failed: {status}");
        return;
    }
    issue2084_child_scenario();
}

/// rubash#4205: a respawned child that layers its state entries over a
/// base block (the coproc route) starts from the session's environment
/// view, not from the host's process block — a variable the session
/// unset must not revive in the child. The process block used to be the
/// mirror (the unset removed the name from it); it is never written any
/// more, so the base is applied explicitly (apply_session_env_base).
/// Re-executed child test process: the inherited variable is planted in
/// the child's own environment, deterministically.
#[test]
fn issue4205_coproc_respawn_does_not_revive_an_unset_inherited_variable() {
    if std::env::var_os("ISSUE4205_COPROC_CHILD").is_none() {
        let exe = std::env::current_exe().expect("test exe");
        let status = std::process::Command::new(exe)
            .args([
                "--exact",
                "api::consumer_tests::issue4205_coproc_respawn_does_not_revive_an_unset_inherited_variable",
                "--nocapture",
            ])
            .env("ISSUE4205_COPROC_CHILD", "1")
            .env("ISSUE4205_INHERITED", "host")
            .status()
            .expect("child test process spawns");
        assert!(status.success(), "child scenario failed: {status}");
        return;
    }
    let dir = temp_dir("issue4205-coproc");
    let dir_text = dir.to_string_lossy().into_owned();
    let mut session = Session::builder()
        .env("OUT", &dir_text)
        .build()
        .expect("session builds");
    session
        .run(
            "unset ISSUE4205_INHERITED\n\
             coproc { printf '%s\\n' \"${ISSUE4205_INHERITED-unset}\" > \"$OUT/coproc.txt\"; }\n\
             wait",
            &RunOptions::new(),
        )
        .expect("run");
    assert_eq!(
        read(&dir, "coproc.txt"),
        "unset\n",
        "the coproc child must not inherit a variable its session unset"
    );
    assert_eq!(
        std::env::var("ISSUE4205_INHERITED").as_deref(),
        Ok("host"),
        "the session's unset never touches the host's process env"
    );
}

#[cfg(unix)]
fn issue2084_disposition(sig: i32) -> usize {
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    // SAFETY: querying this process's own disposition.
    unsafe {
        libc::sigaction(sig, std::ptr::null(), &mut action);
    }
    action.sa_sigaction
}

fn issue2084_child_scenario() {
    // Environment. rubash#4205: a session never writes the host's
    // process environment at all — not ordinary exports (#916:
    // children receive them through the explicit spawn env), and no
    // longer the special-name set either (PATH/PWD/OLDPWD/HOME, every
    // __RUBASH_* bookkeeping name, the locale family), which used to
    // mirror into the process env while the session lived and be
    // unwound at drop (G-03). Those writes now land in the session's
    // own environment view. PATH is the #2084 evidence shape (a
    // session rewrote the host's PATH/PWD/OLDPWD).
    std::env::set_var("__RUBASH_ISSUE2084_HOSTVAR", "before");
    let host_path = std::env::var("PATH").unwrap_or_default();
    {
        let mut session = Session::builder().build().expect("session builds");
        session
            .run(
                "export ISSUE2084_SESSION_ONLY=1\nexport PATH=/issue2084-session-path",
                &RunOptions::new(),
            )
            .expect("run");
        assert!(
            std::env::var_os("ISSUE2084_SESSION_ONLY").is_none(),
            "an ordinary export never reaches the host env"
        );
        assert_eq!(
            std::env::var("PATH").unwrap(),
            host_path,
            "a special-name (PATH) write never reaches the host env"
        );
        assert_eq!(
            session.executor_mut().session_env_var("PATH").as_deref(),
            Some("/issue2084-session-path"),
            "the session's own environment view carries its PATH write"
        );
        // The host funnel records mirrored names in the same view,
        // and stays out of the process env for every name.
        session
            .executor_mut()
            .set_env("__RUBASH_ISSUE2084_HOSTVAR", "session");
        assert_eq!(
            std::env::var("__RUBASH_ISSUE2084_HOSTVAR").unwrap(),
            "before"
        );
        assert_eq!(
            session
                .executor_mut()
                .session_env_var("__RUBASH_ISSUE2084_HOSTVAR")
                .as_deref(),
            Some("session")
        );
        session.executor_mut().set_env("ISSUE2084_PLAIN", "x");
        assert!(
            std::env::var_os("ISSUE2084_PLAIN").is_none(),
            "the funnel does not mirror ordinary names either"
        );
    }
    assert_eq!(
        std::env::var("PATH").unwrap(),
        host_path,
        "the host's PATH is untouched after drop"
    );
    assert_eq!(
        std::env::var("__RUBASH_ISSUE2084_HOSTVAR").unwrap(),
        "before",
        "the host's variable is untouched after drop"
    );
    assert!(
        std::env::var_os("__RUBASH_CURRENT_LINE").is_none(),
        "engine bookkeeping never persists in the host env"
    );
    std::env::remove_var("__RUBASH_ISSUE2084_HOSTVAR");

    #[cfg(unix)]
    {
        // Signal dispositions: an interactive session era applies
        // the shell policy (SIGQUIT ignored, sig.c:333); at the last
        // root drop the host's exact pre-session handlers return.
        let quit_before = issue2084_disposition(libc::SIGQUIT);
        let pipe_before = issue2084_disposition(libc::SIGPIPE);
        let int_before = issue2084_disposition(libc::SIGINT);
        {
            let mut session = Session::builder()
                .invocation_shape(InvocationShape::interactive())
                .build()
                .expect("session builds");
            session.run("true", &RunOptions::new()).expect("run");
            assert_eq!(
                issue2084_disposition(libc::SIGQUIT),
                libc::SIG_IGN,
                "during the session the SIGQUIT policy holds"
            );
        }
        assert_eq!(
            issue2084_disposition(libc::SIGQUIT),
            quit_before,
            "SIGQUIT disposition restored at session end"
        );
        assert_eq!(
            issue2084_disposition(libc::SIGPIPE),
            pipe_before,
            "SIGPIPE disposition restored at session end"
        );
        assert_eq!(
            issue2084_disposition(libc::SIGINT),
            int_before,
            "SIGINT disposition restored at session end"
        );

        // umask: a session-set mask returns to the birth value when
        // the session ends and nothing else overwrote it.
        let birth = crate::builtins::umask::snapshot_process_umask().expect("umask readable");
        {
            let mut session = Session::builder().build().expect("session builds");
            session.run("umask 077", &RunOptions::new()).expect("run");
            assert_eq!(
                crate::builtins::umask::snapshot_process_umask(),
                Some(0o077),
                "during the session its umask holds"
            );
        }
        assert_eq!(
            crate::builtins::umask::snapshot_process_umask(),
            Some(birth),
            "process umask restored at session end"
        );
    }
}

// ---------------------------------------------------------------------------
// niubash#863 GAP-12: post-build invocation faces
// ---------------------------------------------------------------------------
//
// The apply face GAP-7 deferred, paired with its read face: a parsed
// ShellInvocation is applied to a live session (the Session retains
// it), the live shape is read back from the executor's typed state —
// never from the exported carriers — and the restore-grade removal
// face is the Session home of Executor::remove_env. The journal is
// pinned only as the removal face's implementation semantics: a
// removal is journaled, and the session's Drop restores the birth
// value; no journal read/drain face exists by design.

use crate::invocation::ShellInvocation;

/// Parse helper: the host's argv-shaped invocation.
fn gap12_parse(args: &[&str]) -> ShellInvocation {
    ShellInvocation::parse(&args.iter().map(|a| (*a).to_string()).collect::<Vec<_>>())
        .expect("invocation parses")
}

#[test]
fn issue863_gap12_apply_interactive_login_arms_typed_state() {
    // Q-A + Q-B: the apply face arms the typed interactive flag the
    // apply body alone never writes (the hop-2 asymmetry), and the
    // live read reports it — declared and live agree here only
    // because the session was built plain.
    let mut session = Session::builder().build().expect("session builds");
    assert!(!session.applied_invocation_shape().interactive);
    assert!(!session.applied_invocation_shape().login);
    session
        .apply_invocation_before_startup(&gap12_parse(&["-i", "-l"]))
        .expect("apply succeeds");
    let live = session.applied_invocation_shape();
    assert!(live.interactive && live.login);
    assert_eq!(live.respawn, RespawnSource::Fresh);
    assert!(session.executor().invocation_interactive());
    assert!(session.executor().invocation_login());
    // The declared shape is untouched by the apply: declared-vs-live
    // is an explicit pinned distinction, not a silent merge.
    let declared = session.invocation_shape();
    assert!(!declared.interactive && !declared.login);
    // The carrier projections track the typed state in step.
    assert_eq!(
        session.variable_value("__RUBASH_INTERACTIVE"),
        Some("1".to_string())
    );
    assert_eq!(
        session.variable_value("__RUBASH_LOGIN_SHELL"),
        Some("1".to_string())
    );
}

#[test]
fn issue2948_interactive_apply_establishes_monitor() {
    // rubash#2948 face C: applying an interactive invocation is where
    // a library one-shot form (a host's `-i -c` / `-i script` route)
    // must run GNU's job-control establishment (shell.c:1969 ->
    // jobs.c:4869: `m` is the establishment result). Before the fix
    // no establishment ran on this path at all: the monitor carrier
    // stayed absent, so a one-shot host on a real terminal never got
    // `m` (GNU `himBH`) and one without a terminal could not be told
    // apart. The pin is the environment-independent invariant: after
    // an interactive apply the carrier is WRITTEN (a decision was
    // made by the engine funnel) and the option state equals it.
    // Which value the decision takes is harness-shaped (a terminal
    // the process can claim) and is pinned exactly, per harness, by
    // tests/issue2948_monitor_flag_regressions.rs.
    let mut session = Session::builder().build().expect("session builds");
    assert_eq!(session.variable_value("__RUBASH_SETOPT_monitor"), None);
    session
        .apply_invocation_before_startup(&gap12_parse(&["-i"]))
        .expect("apply succeeds");
    let carrier = session.variable_value("__RUBASH_SETOPT_monitor");
    assert!(
        carrier.is_some(),
        "interactive apply must run monitor establishment (carrier written)"
    );
    assert_eq!(
        session.views().options().get("monitor"),
        Some(carrier.as_deref() == Some("1")),
        "the option state is the establishment decision"
    );

    // An explicit -m in the invocation is decided by the same
    // establishment (GNU: `-i -m` without a terminal still drops
    // `m`), so it too ends with the funnel's decision, not the raw
    // flag: carrier present, option state equal to it.
    let mut flagged = Session::builder().build().expect("session builds");
    flagged
        .apply_invocation_before_startup(&gap12_parse(&["-i", "-m"]))
        .expect("apply succeeds");
    let carrier = flagged.variable_value("__RUBASH_SETOPT_monitor");
    assert!(carrier.is_some());
    assert_eq!(
        flagged.views().options().get("monitor"),
        Some(carrier.as_deref() == Some("1"))
    );

    // A non-interactive apply runs no establishment: no carrier is
    // written and monitor stays at its default.
    let mut plain = Session::builder().build().expect("session builds");
    plain
        .apply_invocation_before_startup(&gap12_parse(&["-l"]))
        .expect("apply succeeds");
    assert_eq!(plain.variable_value("__RUBASH_SETOPT_monitor"), None);
    assert_eq!(plain.views().options().get("monitor"), Some(false));
}

#[test]
fn issue863_gap12_restricted_is_two_phase() {
    // Q-A: restrictions must not be live while startup files source
    // (GNU shell.c:679-744), so apply alone arms nothing and the
    // retained invocation's second phase activates them.
    let mut session = Session::builder().build().expect("session builds");
    session
        .apply_invocation_before_startup(&gap12_parse(&["-r"]))
        .expect("apply succeeds");
    assert_eq!(
        session.views().options().get("restricted"),
        Some(false),
        "restrictions must not be live before finish_invocation_startup"
    );
    session.finish_invocation_startup();
    assert_eq!(
        session.views().options().get("restricted"),
        Some(true),
        "finish activates the retained restriction"
    );
    // Idempotent: a second finish re-applies the same restriction.
    session.finish_invocation_startup();
    assert_eq!(session.views().options().get("restricted"), Some(true));
}

#[test]
fn restricted_extglob_resync_preserves_startup_bashopts() {
    // shell.c:580,682 and builtins/shopt.def:917: the startup snapshot
    // predates the live restricted_shell shopt. niu restores the lexer
    // gate after tokenizing a whole script, before executing any of it.
    let saved_gate = crate::lexer::parse_extended_glob();
    for (flag, enabled) in [("+O", false), ("-O", true)] {
        let mut session = Session::builder().build().expect("session builds");
        session
            .apply_invocation_before_startup(&gap12_parse(&["-r", flag, "extglob"]))
            .expect("apply succeeds");
        session.finish_invocation_startup();
        assert_eq!(session.options().get("restricted_shell"), Some(true));
        let initial = session.variable_value("BASHOPTS").unwrap();
        assert!(!initial.split(':').any(|s| s == "restricted_shell"));

        crate::lexer::set_parse_extended_glob(!enabled);
        assert!(session.options().set("extglob", enabled));
        assert_eq!(crate::lexer::parse_extended_glob(), enabled);
        assert_eq!(session.variable_value("BASHOPTS").unwrap(), initial);
    }
    crate::lexer::set_parse_extended_glob(saved_gate);
}

#[test]
fn restricted_explicit_shopt_refreshes_bashopts_even_when_unchanged() {
    // builtins/shopt.def:460-485 toggle_shopts does publish a new
    // snapshot, even for a redundant operand.
    let mut session = Session::builder().build().expect("session builds");
    session
        .apply_invocation_before_startup(&gap12_parse(&["-r", "+O", "extglob"]))
        .expect("apply succeeds");
    session.finish_invocation_startup();
    let outcome = session.run("shopt -u extglob", &RunOptions::new()).unwrap();
    assert_eq!(outcome.status, 0);
    assert!(session
        .variable_value("BASHOPTS")
        .unwrap()
        .split(':')
        .any(|s| s == "restricted_shell"));
}

#[test]
fn issue863_gap12_finish_without_apply_is_noop() {
    // Finish with nothing retained is a no-op, not an error: a host
    // that never applied an invocation finishes a plain session.
    let mut session = Session::builder().build().expect("session builds");
    session.finish_invocation_startup();
    assert_eq!(session.views().options().get("restricted"), Some(false));
    assert!(!session.applied_invocation_shape().interactive);
    assert!(!session.applied_invocation_shape().login);
}

#[test]
fn issue863_gap12_failed_apply_retains_nothing() {
    // A failed apply retains nothing: the session is left as the
    // partial apply left it, and finish is a no-op until a
    // successful apply. The failure is an invalid shell-option name
    // in the parsed invocation (the apply body's own error).
    let mut invocation = gap12_parse(&["-i"]);
    invocation
        .shell_flags
        .push(("nosuchoption".to_string(), true));
    let mut session = Session::builder().build().expect("session builds");
    let err = session
        .apply_invocation_before_startup(&invocation)
        .expect_err("apply must fail on an invalid shell option");
    assert!(
        err.contains("nosuchoption"),
        "error names the bad option: {err}"
    );
    assert!(
        !session.applied_invocation_shape().interactive,
        "a failed apply leaves the live shape untouched"
    );
    session.finish_invocation_startup();
    assert_eq!(
        session.views().options().get("restricted"),
        Some(false),
        "finish after a failed apply is still a no-op"
    );
}

#[test]
fn issue863_gap12_remove_env_vs_unset_differential() {
    // Q-C: the two removal faces differ on every arm — the side-by-side
    // differential the Session face exists to carry. `remove_env` is
    // the restore-grade removal (env-table entry gone, typed cell
    // left as-is, no readonly guard, carrier clears the typed flag);
    // `VariablesView::unset` is the `unset` builtin's leaf (typed cell
    // dropped, readonly refused, carrier leaves a shape lie).

    // Arm 1 — a plain variable: unset drops the typed cell,
    // remove_env leaves it. The setup matters: a typed cell exists
    // only for a variable the shell itself bound — a script
    // assignment creates it, and the view's set then syncs it in
    // place (`set_env`'s sync is update-in-place only; a fresh name
    // set through the view has no typed cell at all).
    let mut session = Session::builder().build().expect("session builds");
    session
        .run("GAP12_DIFF=placeholder", &RunOptions::new())
        .expect("run");
    session.variables().set("GAP12_DIFF", "diff-value");
    assert_eq!(
        session.variable_value("GAP12_DIFF"),
        Some("diff-value".to_string())
    );
    assert_eq!(
        session.variables().resolved_value("GAP12_DIFF"),
        Some("diff-value".to_string())
    );
    assert!(
        session.variables().attributes("GAP12_DIFF").is_some(),
        "the setup holds a typed cell to preserve"
    );
    session.remove_env("GAP12_DIFF");
    assert_eq!(
        session.variable_value("GAP12_DIFF"),
        None,
        "remove_env clears the env-table entry"
    );
    assert_eq!(
        session.variables().resolved_value("GAP12_DIFF"),
        Some("diff-value".to_string()),
        "remove_env leaves the typed cell as-is"
    );
    assert!(
        session.variables().attributes("GAP12_DIFF").is_some(),
        "the typed cell itself survives the removal"
    );

    let mut session = Session::builder().build().expect("session builds");
    session
        .run("GAP12_DIFF=placeholder", &RunOptions::new())
        .expect("run");
    session.variables().set("GAP12_DIFF", "diff-value");
    assert!(
        session.variables().unset("GAP12_DIFF"),
        "unset accepts a plain variable"
    );
    assert_eq!(session.variable_value("GAP12_DIFF"), None);
    assert_eq!(
        session.variables().resolved_value("GAP12_DIFF"),
        None,
        "the unset leaf drops the typed cell"
    );
    assert!(
        session.variables().attributes("GAP12_DIFF").is_none(),
        "the typed cell is gone with the unset"
    );

    // Arm 2 — a readonly variable: unset refuses, remove_env removes.
    let mut session = Session::builder().build().expect("session builds");
    session
        .run("GAP12_RO=placeholder", &RunOptions::new())
        .expect("run");
    session.variables().set("GAP12_RO", "ro-value");
    session
        .run("readonly GAP12_RO", &RunOptions::new())
        .expect("run");
    assert!(
        !session.variables().unset("GAP12_RO"),
        "the unset leaf refuses a readonly name"
    );
    assert_eq!(
        session.variable_value("GAP12_RO"),
        Some("ro-value".to_string())
    );
    session.remove_env("GAP12_RO");
    assert_eq!(
        session.variable_value("GAP12_RO"),
        None,
        "remove_env has no readonly guard — it is restore-grade, not the builtin"
    );
    assert_eq!(
        session.variables().resolved_value("GAP12_RO"),
        Some("ro-value".to_string()),
        "the typed cell survives the removal"
    );

    // Arm 3 — a shape carrier: unset leaves a shape lie (carrier
    // gone, typed flag still set), remove_env clears both.
    let mut session = Session::builder().build().expect("session builds");
    session
        .apply_invocation_before_startup(&gap12_parse(&["-i"]))
        .expect("apply succeeds");
    assert!(session.applied_invocation_shape().interactive);
    assert!(
        session.variables().unset("__RUBASH_INTERACTIVE"),
        "the unset leaf accepts the carrier name"
    );
    assert_eq!(session.variable_value("__RUBASH_INTERACTIVE"), None);
    assert!(
        session.applied_invocation_shape().interactive,
        "unset leaves the typed flag set — the shape lie remove_env exists to avoid"
    );

    let mut session = Session::builder().build().expect("session builds");
    session
        .apply_invocation_before_startup(&gap12_parse(&["-i"]))
        .expect("apply succeeds");
    session.remove_env("__RUBASH_INTERACTIVE");
    assert_eq!(session.variable_value("__RUBASH_INTERACTIVE"), None);
    assert!(
        !session.applied_invocation_shape().interactive,
        "remove_env clears the typed flag with the carrier"
    );
}

#[test]
fn issue863_gap12_mark_login_shell_companion() {
    // Q-E: the login funnel as a Session face — the carrier and the
    // `login_shell` shopt are written together, so they can never
    // split. The companion of the apply face for routes whose parse
    // never reaches a ShellInvocation.
    let mut session = Session::builder().build().expect("session builds");
    assert_eq!(session.views().options().get("login_shell"), Some(false));
    assert!(!session.applied_invocation_shape().login);
    session.mark_login_shell();
    assert!(session.applied_invocation_shape().login);
    assert_eq!(
        session.variable_value("__RUBASH_LOGIN_SHELL"),
        Some("1".to_string())
    );
    assert_eq!(
        session.views().options().get("login_shell"),
        Some(true),
        "the funnel writes the shopt with the carrier"
    );
    // The removal face clears the typed flag with the carrier; the
    // shopt the marking wrote is not part of the removal (pure lift
    // of Executor::remove_env, verbatim).
    session.remove_env("__RUBASH_LOGIN_SHELL");
    assert_eq!(session.variable_value("__RUBASH_LOGIN_SHELL"), None);
    assert!(!session.applied_invocation_shape().login);
}

/// The Q-D removal pin. A removal lands in the session's own
/// environment view — rubash#4205: it no longer mirrors out of the
/// host's process environment (which the G-03 journal then had to
/// restore at Drop), so the host keeps its value throughout — pinned
/// as the removal face's implementation semantics, in a re-executed
/// child test process like the #2084 pin (process-global state is
/// only deterministic when no sibling test's session era overlaps).
#[test]
fn issue863_gap12_journal_drop_restores_birth() {
    if std::env::var_os("ISSUE863_GAP12_JOURNAL_CHILD").is_none() {
        let exe = std::env::current_exe().expect("test exe");
        let status = std::process::Command::new(exe)
            .args([
                "--exact",
                "api::consumer_tests::issue863_gap12_journal_drop_restores_birth",
                "--nocapture",
            ])
            .env("ISSUE863_GAP12_JOURNAL_CHILD", "1")
            .env("__RUBASH_GAP12_JOURNAL", "journal-birth")
            .status()
            .expect("child test process spawns");
        assert!(status.success(), "child scenario failed: {status}");
        return;
    }
    issue863_gap12_journal_child_scenario();
}

fn issue863_gap12_journal_child_scenario() {
    assert_eq!(
        std::env::var("__RUBASH_GAP12_JOURNAL").unwrap(),
        "journal-birth"
    );
    {
        let mut session = Session::builder().build().expect("session builds");
        assert_eq!(
            session.variable_value("__RUBASH_GAP12_JOURNAL"),
            Some("journal-birth".to_string())
        );
        session.remove_env("__RUBASH_GAP12_JOURNAL");
        assert_eq!(session.variable_value("__RUBASH_GAP12_JOURNAL"), None);
        assert_eq!(
            session
                .executor_mut()
                .session_env_var("__RUBASH_GAP12_JOURNAL"),
            None,
            "the removal masks the inherited value in the session's own view"
        );
        assert_eq!(
            std::env::var("__RUBASH_GAP12_JOURNAL").unwrap(),
            "journal-birth",
            "the removal never reaches the host's process env"
        );
    }
    assert_eq!(
        std::env::var("__RUBASH_GAP12_JOURNAL").unwrap(),
        "journal-birth",
        "nothing needs restoring at Drop: the host value never moved"
    );
    std::env::remove_var("__RUBASH_GAP12_JOURNAL");
}

/// The U-2 read-safety pin. A poisoned environment must never
/// classify the session: the live read consults typed state, never
/// the carriers, and the import strips the family (table and the
/// session's environment view) so a respawn builder seeded from that
/// view cannot re-import it either. rubash#4205: the strip is a
/// recorded removal in the view; the host's process env is untouched.
#[test]
fn issue863_gap12_poisoned_env_never_classifies() {
    if std::env::var_os("ISSUE863_GAP12_U2_CHILD").is_none() {
        let exe = std::env::current_exe().expect("test exe");
        let status = std::process::Command::new(exe)
            .args([
                "--exact",
                "api::consumer_tests::issue863_gap12_poisoned_env_never_classifies",
                "--nocapture",
            ])
            .env("ISSUE863_GAP12_U2_CHILD", "1")
            .env("__RUBASH_INTERACTIVE", "1")
            .env("__RUBASH_LOGIN_SHELL", "1")
            .status()
            .expect("child test process spawns");
        assert!(status.success(), "child scenario failed: {status}");
        return;
    }
    issue863_gap12_u2_child_scenario();
}

fn issue863_gap12_u2_child_scenario() {
    assert_eq!(std::env::var("__RUBASH_INTERACTIVE").unwrap(), "1");
    assert_eq!(std::env::var("__RUBASH_LOGIN_SHELL").unwrap(), "1");
    let mut session = Session::builder().build().expect("session builds");
    assert_eq!(
        session.variable_value("__RUBASH_INTERACTIVE"),
        None,
        "the import strips the poisoned interactive carrier"
    );
    assert_eq!(
        session.variable_value("__RUBASH_LOGIN_SHELL"),
        None,
        "the import strips the poisoned login carrier"
    );
    let live = session.applied_invocation_shape();
    assert!(
        !live.interactive && !live.login,
        "typed state is born unshaped despite the poisoned env"
    );
    assert_eq!(
        session
            .executor_mut()
            .session_env_var("__RUBASH_INTERACTIVE"),
        None,
        "the import scrubs the carrier from the session's environment view too"
    );
    assert_eq!(
        session
            .executor_mut()
            .session_env_var("__RUBASH_LOGIN_SHELL"),
        None
    );
    assert!(
        !session
            .executor_mut()
            .session_env_pairs()
            .iter()
            .any(|(name, _)| name == "__RUBASH_INTERACTIVE" || name == "__RUBASH_LOGIN_SHELL"),
        "a respawn builder seeded from the view cannot re-import the carriers"
    );
    assert_eq!(
        std::env::var("__RUBASH_INTERACTIVE").unwrap(),
        "1",
        "the scrub never writes the host's process env"
    );
    // The session still runs: the strip is silent, not an error.
    session.run("true", &RunOptions::new()).expect("run");
}

/// The U-3 interleaving pin. Two live sessions interleave writes to
/// one mirrored name; each session's environment view is its own
/// lineage — rubash#4205: neither write reaches the shared process
/// env, so one session can never observe (or roll back, or be rolled
/// back by) its sibling's write, and the host's value never moves.
#[test]
fn issue863_gap12_interleaved_sessions_keep_lineage() {
    if std::env::var_os("ISSUE863_GAP12_U3_CHILD").is_none() {
        let exe = std::env::current_exe().expect("test exe");
        let status = std::process::Command::new(exe)
            .args([
                "--exact",
                "api::consumer_tests::issue863_gap12_interleaved_sessions_keep_lineage",
                "--nocapture",
            ])
            .env("ISSUE863_GAP12_U3_CHILD", "1")
            .env("__RUBASH_GAP12_U3", "u3-birth")
            .status()
            .expect("child test process spawns");
        assert!(status.success(), "child scenario failed: {status}");
        return;
    }
    issue863_gap12_u3_child_scenario();
}

fn issue863_gap12_u3_child_scenario() {
    assert_eq!(std::env::var("__RUBASH_GAP12_U3").unwrap(), "u3-birth");
    let mut first = Session::builder().build().expect("first session builds");
    let mut second = Session::builder().build().expect("second session builds");
    first.remove_env("__RUBASH_GAP12_U3");
    assert_eq!(
        first.executor_mut().session_env_var("__RUBASH_GAP12_U3"),
        None,
        "the first session's removal lands in its own view"
    );
    second
        .run("export __RUBASH_GAP12_U3=u3-second", &RunOptions::new())
        .expect("run");
    assert_eq!(
        second
            .executor_mut()
            .session_env_var("__RUBASH_GAP12_U3")
            .as_deref(),
        Some("u3-second"),
        "the sibling's write lands in the sibling's own view"
    );
    assert_eq!(
        first.executor_mut().session_env_var("__RUBASH_GAP12_U3"),
        None,
        "a sibling's write never reaches this session's view"
    );
    assert_eq!(
        std::env::var("__RUBASH_GAP12_U3").unwrap(),
        "u3-birth",
        "neither session writes the shared process env"
    );
    drop(first);
    assert_eq!(
        second
            .executor_mut()
            .session_env_var("__RUBASH_GAP12_U3")
            .as_deref(),
        Some("u3-second"),
        "the dropped session cannot roll back its live sibling"
    );
    drop(second);
    assert_eq!(
        std::env::var("__RUBASH_GAP12_U3").unwrap(),
        "u3-birth",
        "the host's value never moved"
    );
    std::env::remove_var("__RUBASH_GAP12_U3");
}
