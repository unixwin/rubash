//! The DAP frontend (debugger design section 13; PLAN row 10,
//! WP-12/13/14).
//!
//! `--debug` and `--dap` are two frontends of ONE debug session
//! (the form the user settled on 2026-10-25): this module is a
//! protocol adapter over the landed session core. It owns no
//! debugging semantics — no second state machine, no private
//! breakpoint or watch state. Stops, stepping, evaluation, and
//! write-back all go through the session core's own machinery
//! (the stepping predicates, the section 7.5 evaluation
//! checker, the row-6 state views); the adapter translates
//! between framed DAP messages and session operations, and
//! renders the session's snapshots into DAP shapes. Where a
//! rendering needs something the views do not offer, the gap
//! belongs to the session layer (WP-13 reuse discipline), not
//! to a workaround here.
//!
//! Layout, following the design's frontend shape:
//!
//! - transport: Content-Length framed JSON on two streams,
//!   with a reader thread that only frames and parses — plus
//!   one sanctioned side channel: a `pause` request that
//!   arrives while the debuggee runs free is applied to the
//!   session's asynchronous stop flag (the design's one
//!   cross-thread surface) instead of queueing behind a run
//!   that may never stop.
//! - protocol: the request set of section 13, answered against
//!   the session; capabilities are claimed only where the
//!   underlying feature has landed.
//! - rendering: session events (DE-01..DE-12) and inspection
//!   snapshots translated to DAP events and objects.
//!
//! The debuggee's stdio never touches the protocol streams:
//! the run binds the executor's fd 0 to an empty file and its
//! fd 1/2 to capture files (see
//! `Executor::debugger_bind_stdio`), and the adapter drains
//! the captures into `output` events.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};

mod io;
use io::{spawn_reader, Inbound, OutputCapture, ReaderBridge, Transport};
mod protocol_helpers;
mod stop_loop;
pub(crate) use protocol_helpers::shell_single_quote;
use protocol_helpers::{
    apply_exception_filters, apply_function_breakpoints, apply_source_breakpoints, capabilities,
    file_identity, path_string, source_name, translate_event, watch_banner,
};
use stop_loop::DapStopLoop;

use super::breakpoints::{BreakpointKind, BreakpointTarget};
use super::driver::{SessionDriver, StopLoop, StopLoopOutcome};
use super::evaluation::{EvaluationRequest, EvaluationResult, PowerMode};
use super::event::{DebugEvent, ExceptionKind, OutputStream, StopReason};
use super::json::Json;
use super::session::{DebugSession, StepArming};
use crate::api::views::{VariableSnapshot, VariableValue};
use crate::executor::Executor;

/// The one thread a DAP session ever reports (design section
/// 13: single thread plus synthesized frames, consensus D3).
const THREAD_ID: i64 = 1;

/// Signal the adapter terminates the debuggee with on
/// `terminate`, on a `disconnect` that asks for termination,
/// and when the client vanishes mid-stop: SIGTERM.
const TERMINATE_SIGNAL: i32 = 15;

// ---------------------------------------------------------------------
// Transport
// ---------------------------------------------------------------------

/// Everything the server thread shares between its own phases
/// and the stop loop (which runs nested inside the run, on the
/// same thread).
struct Shared<W: Write> {
    transport: Transport<W>,
    inbox: mpsc::Receiver<Inbound>,
    bridge: Arc<ReaderBridge>,
    capture: Option<OutputCapture>,
    thread_name: String,
    stop_on_entry: bool,
}

impl<W: Write> Shared<W> {
    /// Drain the debuggee captures into `output` events.
    fn drain_output(&mut self) {
        let chunks = match self.capture.as_mut() {
            Some(capture) => capture.drain(),
            None => Vec::new(),
        };
        for (stream, text) in chunks {
            self.transport.event(
                "output",
                Some(Json::obj(vec![
                    ("category", Json::from(output_category(stream))),
                    ("output", Json::from(text)),
                ])),
            );
        }
    }

    /// Send one console-category `output` event (the adapter's
    /// own announcements: the section 5.4 watch banner, an
    /// exception-site note).
    fn console(&mut self, text: String) {
        self.transport.event(
            "output",
            Some(Json::obj(vec![
                ("category", Json::from("console")),
                ("output", Json::from(text)),
            ])),
        );
    }

    /// Receive the next client request; `None` when the client
    /// is gone (EOF or a broken stream — the two are the same
    /// to the session: nobody is listening anymore).
    fn next_request(&mut self) -> Option<(i64, String, Json)> {
        match self.inbox.recv() {
            Ok(Inbound::Request(seq, command, arguments)) => Some((seq, command, arguments)),
            _ => None,
        }
    }
}

/// The DAP category for one of the session's output streams.
fn output_category(stream: OutputStream) -> &'static str {
    match stream {
        OutputStream::Stdout => "stdout",
        OutputStream::Stderr => "stderr",
        OutputStream::Console => "console",
    }
}

// ---------------------------------------------------------------------
// Server
// ---------------------------------------------------------------------

/// What the command line hands the adapter when the editor
/// launches it in the flag form (`rubash --debug --dap
/// script.sh args...`): the program and its arguments, already
/// chosen. Either may be absent — the pure server form takes
/// both from the client's `launch` request instead.
#[derive(Debug, Clone, Default)]
pub struct DapLaunchPreset {
    /// The program path, when the flag form named one.
    pub program: Option<String>,
    /// The program's arguments (`$1` and onward).
    pub args: Vec<String>,
}

/// Run the DAP frontend on the process's stdio. This is the
/// entry `main` dispatches to for `--dap`; the return value is
/// the process exit code — the debuggee's final status when a
/// debuggee ran, 0 for a session that never launched one.
pub fn run_dap_stdio(preset: DapLaunchPreset) -> i32 {
    run_dap_server(std::io::stdin(), std::io::stdout(), preset)
}

/// Run one DAP server session over the given streams: the
/// whole conversation, from `initialize` to the debuggee's
/// termination and the client's `disconnect` (or EOF).
pub fn run_dap_server<R: Read + Send + 'static, W: Write + 'static>(
    reader: R,
    writer: W,
    preset: DapLaunchPreset,
) -> i32 {
    let bridge = ReaderBridge::new();
    let inbox = spawn_reader(reader, bridge.clone());
    let shared = Rc::new(RefCell::new(Shared {
        transport: Transport::new(writer),
        inbox,
        bridge,
        capture: None,
        thread_name: "main".to_string(),
        stop_on_entry: true,
    }));
    let mut server = Server {
        shared: shared.clone(),
        preset,
        program_identity: None,
        program_args: Vec::new(),
        no_debug: false,
        launch_env: Vec::new(),
        launch_cwd: None,
        session: None,
        launched: false,
    };
    server.converse()
}

/// The server-side conversation state. Phases: initialize →
/// launch → configuration → run → epilogue, per section 13.
struct Server<W: Write> {
    shared: Rc<RefCell<Shared<W>>>,
    preset: DapLaunchPreset,
    /// The program's canonical identity: the spelling the
    /// engine's source stack will report for it, used for the
    /// syntax view, the run input, and breakpoint matching.
    program_identity: Option<String>,
    program_args: Vec<String>,
    no_debug: bool,
    launch_env: Vec<(String, String)>,
    launch_cwd: Option<String>,
    /// The session under configuration; created at launch and
    /// moved into the driver when the run starts.
    session: Option<DebugSession>,
    launched: bool,
}

impl<W: Write + 'static> Server<W> {
    fn converse(&mut self) -> i32 {
        // Phase 1: initialize. Anything else first is a protocol
        // error; EOF first is a client that never started.
        let Some((seq, command, _)) = self.next() else {
            return 0;
        };
        if command != "initialize" {
            self.error(seq, &command, "the first request must be initialize");
            return self.drain_until_disconnect(0);
        }
        self.shared
            .borrow_mut()
            .transport
            .response(seq, "initialize", true, Some(capabilities()));

        // Phase 2: launch (or the launch-equivalent attach).
        let Some((seq, command, arguments)) = self.next() else {
            return 0;
        };
        match command.as_str() {
            "launch" => {
                if !self.accept_launch(seq, &arguments) {
                    return self.drain_until_disconnect(1);
                }
            }
            "attach" => {
                if arguments.get("program").is_some() {
                    if !self.accept_launch(seq, &arguments) {
                        return self.drain_until_disconnect(1);
                    }
                } else {
                    self.error(
                        seq,
                        "attach",
                        "attach is honored only in its launch-equivalent form \
                         (a `program` argument): background jobs are separate \
                         OS processes and cannot be attached (design section 13)",
                    );
                    return self.drain_until_disconnect(1);
                }
            }
            "disconnect" => {
                self.respond(seq, "disconnect", true, None);
                return 0;
            }
            _ => {
                self.error(seq, &command, "expected launch after initialize");
                return self.drain_until_disconnect(0);
            }
        }
        self.shared
            .borrow_mut()
            .transport
            .event("initialized", Some(Json::obj(vec![])));

        // Phase 3: configuration, until configurationDone.
        loop {
            let Some((seq, command, arguments)) = self.next() else {
                return 0;
            };
            match command.as_str() {
                "setBreakpoints" => {
                    let body = self.apply_source_breakpoints(&arguments);
                    self.respond(seq, "setBreakpoints", true, Some(body));
                }
                "setFunctionBreakpoints" => {
                    let body = self.apply_function_breakpoints(&arguments);
                    self.respond(seq, "setFunctionBreakpoints", true, Some(body));
                }
                "setExceptionBreakpoints" => match self.session.as_mut() {
                    Some(session) => match apply_exception_filters(session, &arguments) {
                        Ok(()) => {
                            self.respond(
                                seq,
                                "setExceptionBreakpoints",
                                true,
                                Some(Json::obj(vec![("breakpoints", Json::Array(vec![]))])),
                            );
                        }
                        Err(unknown) => {
                            self.error(
                                seq,
                                "setExceptionBreakpoints",
                                &format!("unknown exception filter(s): {}", unknown.join(", ")),
                            );
                        }
                    },
                    None => {
                        self.respond(
                            seq,
                            "setExceptionBreakpoints",
                            true,
                            Some(Json::obj(vec![("breakpoints", Json::Array(vec![]))])),
                        );
                    }
                },
                "threads" => self.answer_threads(seq),
                "configurationDone" => {
                    self.respond(seq, "configurationDone", true, None);
                    break;
                }
                "disconnect" => {
                    self.respond(seq, "disconnect", true, None);
                    return 0;
                }
                _ => {
                    self.error(
                        seq,
                        &command,
                        &format!("request '{command}' is not available before configurationDone"),
                    );
                }
            }
        }

        // Phase 4 + 5: run the debuggee, then the epilogue.
        self.run()
    }

    /// Validate and record a launch configuration, create the
    /// session, and pre-register the program's syntax view so
    /// configuration-phase breakpoints adjudicate immediately.
    /// False when the launch was refused (the error response is
    /// already sent).
    fn accept_launch(&mut self, seq: i64, arguments: &Json) -> bool {
        let program = arguments
            .get("program")
            .and_then(Json::as_str)
            .map(str::to_string)
            .or_else(|| self.preset.program.clone());
        let Some(program) = program else {
            self.error(seq, "launch", "launch requires a `program` argument");
            return false;
        };
        // Arguments: the request's win over the preset's.
        self.program_args = match arguments.get("args") {
            Some(Json::Array(items)) => items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect(),
            Some(Json::Str(text)) => vec![text.clone()],
            _ => self.preset.args.clone(),
        };
        self.no_debug = arguments
            .get("noDebug")
            .and_then(Json::as_bool)
            .unwrap_or(false);
        self.shared.borrow_mut().stop_on_entry = arguments
            .get("stopOnEntry")
            .and_then(Json::as_bool)
            .unwrap_or(true);
        if let Some(Json::Object(pairs)) = arguments.get("env") {
            self.launch_env = pairs
                .iter()
                .filter_map(|(name, value)| value.as_str().map(|v| (name.clone(), v.to_string())))
                .collect();
        }
        self.launch_cwd = arguments
            .get("cwd")
            .and_then(Json::as_str)
            .map(str::to_string);

        // Resolve the program against the launch cwd, then
        // canonicalize: the canonical spelling is the identity
        // the engine will report, on every platform.
        let candidate = {
            let path = std::path::Path::new(&program);
            if path.is_absolute() {
                path.to_path_buf()
            } else if let Some(cwd) = &self.launch_cwd {
                std::path::Path::new(cwd).join(path)
            } else {
                path.to_path_buf()
            }
        };
        let identity = match std::fs::canonicalize(&candidate) {
            Ok(path) => path_string(&path),
            Err(error) => {
                self.error(
                    seq,
                    "launch",
                    &format!("cannot open program '{program}': {error}"),
                );
                return false;
            }
        };
        self.program_identity = Some(identity.clone());
        self.shared.borrow_mut().thread_name = std::path::Path::new(&identity)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "main".to_string());

        let mut session = DebugSession::new();
        // Pre-register the program's syntax view, parsed from
        // the file itself, so configuration-phase breakpoints
        // resolve now instead of pending until the run. The
        // executor re-registers reader units during the run;
        // registration is idempotent and this whole-file view
        // only widens what is known.
        if let Ok(text) = crate::script_driver::read_script_bytes(std::path::Path::new(&identity)) {
            let tokens = crate::lexer::tokenize(&text);
            let ast = crate::parser::parse(&tokens);
            session.register_syntax_view(crate::api::syntax::SyntaxView::from_ast(&identity, &ast));
        }
        self.session = Some(session);
        self.launched = true;
        self.respond(seq, "launch", true, None);
        true
    }

    /// `setBreakpoints` against the session under
    /// configuration: replace the source's line entries and
    /// report each entry's adjudicated state, per DAP's
    /// replace-per-source rule.
    fn apply_source_breakpoints(&mut self, arguments: &Json) -> Json {
        let Some(session) = self.session.as_mut() else {
            return Json::obj(vec![("breakpoints", Json::Array(vec![]))]);
        };
        let given = arguments
            .get("source")
            .and_then(|source| source.get("path"))
            .and_then(Json::as_str)
            .unwrap_or("")
            .to_string();
        let identity = file_identity(&given);
        let specs = arguments
            .get("breakpoints")
            .and_then(Json::as_array)
            .map(|items| items.to_vec())
            .unwrap_or_default();
        let rendered = apply_source_breakpoints(session, &identity, &specs);
        Json::obj(vec![("breakpoints", Json::Array(rendered))])
    }

    /// `setFunctionBreakpoints`: replace all function entries.
    fn apply_function_breakpoints(&mut self, arguments: &Json) -> Json {
        let Some(session) = self.session.as_mut() else {
            return Json::obj(vec![("breakpoints", Json::Array(vec![]))]);
        };
        let specs = arguments
            .get("breakpoints")
            .and_then(Json::as_array)
            .map(|items| items.to_vec())
            .unwrap_or_default();
        let rendered = apply_function_breakpoints(session, &specs);
        Json::obj(vec![("breakpoints", Json::Array(rendered))])
    }

    /// Run the debuggee and serve the epilogue.
    fn run(&mut self) -> i32 {
        let Some(identity) = self.program_identity.clone() else {
            return 1;
        };
        let mut executor = Executor::new();
        for (name, value) in &self.launch_env {
            executor.set_env(name, value);
        }
        // Capture the debuggee's stdio before anything runs.
        let capture = OutputCapture::create();
        let bound = match &capture {
            Some(capture) => {
                let (stdin, stdout, stderr) = capture.paths();
                executor.debugger_bind_stdio(&stdin, &stdout, &stderr)
            }
            None => false,
        };
        self.shared.borrow_mut().capture = capture;
        if !bound {
            let mut shared = self.shared.borrow_mut();
            shared.console("dap: could not bind the debuggee's stdio captures\n".to_string());
            shared
                .transport
                .event("exited", Some(Json::obj(vec![("exitCode", Json::Int(1))])));
            shared
                .transport
                .event("terminated", Some(Json::obj(vec![])));
            return 1;
        }
        if let Some(cwd) = &self.launch_cwd {
            executor.view_set_cwd(std::path::Path::new(cwd));
        }

        // The run input: source the program with its arguments
        // as positionals. Sourcing keeps one process and one
        // session (design section 6.3); `$0` stays the shell's,
        // per GNU's own `.` semantics.
        let mut input = String::from(". ");
        input.push_str(&shell_single_quote(&identity));
        for arg in &self.program_args {
            input.push(' ');
            input.push_str(&shell_single_quote(arg));
        }
        input.push('\n');

        let (status, detached) = if self.no_debug {
            (
                crate::script_driver::run_source(&mut executor, &input, false),
                false,
            )
        } else {
            let session = self.session.take().unwrap_or_default();
            let stop_loop = DapStopLoop::new(self.shared.clone());
            *self
                .shared
                .borrow_mut()
                .bridge
                .session_flag
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(session.async_stop_flag());
            let driver = SessionDriver::new(session, Box::new(stop_loop));
            executor.install_debug_session(driver);
            (
                crate::script_driver::run_source(&mut executor, &input, false),
                executor.debug_driver().is_none(),
            )
        };
        self.shared
            .borrow_mut()
            .bridge
            .running
            .store(false, Ordering::Release);
        *self
            .shared
            .borrow_mut()
            .bridge
            .session_flag
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;

        // Epilogue: remaining debuggee output first, then the
        // session's last events, then exited/terminated.
        self.shared.borrow_mut().drain_output();
        let mut final_status = status;
        if !detached {
            if let Some(driver) = executor.debug_driver_mut() {
                let events = driver.session_mut().drain_events();
                let mut exited: Option<i32> = None;
                for event in events {
                    match event {
                        DebugEvent::SessionExited { status } => exited = Some(status),
                        DebugEvent::DebuggeeDied { signal } => exited = Some(128 + signal),
                        other => {
                            let mut shared = self.shared.borrow_mut();
                            translate_event(&mut shared, other, None);
                        }
                    }
                }
                if let Some(status) = exited {
                    final_status = status;
                }
            }
            let mut shared = self.shared.borrow_mut();
            // A pause the reader thread applied but the run
            // outlived: answer it as failed before terminating.
            let pending_pause = shared
                .bridge
                .pause_reply_seq
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            if let Some(seq) = pending_pause {
                shared.transport.error_response(
                    seq,
                    "pause",
                    "the debuggee terminated before the pause could be serviced",
                );
            }
            shared.transport.event(
                "exited",
                Some(Json::obj(vec![(
                    "exitCode",
                    Json::Int(i64::from(final_status)),
                )])),
            );
            shared
                .transport
                .event("terminated", Some(Json::obj(vec![])));
        }

        if detached {
            // The disconnect that detached was already answered
            // inside the stop loop; the protocol is over.
            return final_status;
        }

        // Post-termination conversation: only disconnect (or
        // EOF) ends the protocol; threads answers empty.
        loop {
            let Some((seq, command, _)) = self.next() else {
                return final_status;
            };
            match command.as_str() {
                "disconnect" => {
                    self.respond(seq, "disconnect", true, None);
                    return final_status;
                }
                "threads" => {
                    self.respond(
                        seq,
                        "threads",
                        true,
                        Some(Json::obj(vec![("threads", Json::Array(vec![]))])),
                    );
                }
                _ => {
                    self.error(seq, &command, "the debuggee has terminated");
                }
            }
        }
    }

    fn answer_threads(&mut self, seq: i64) {
        let name = self.shared.borrow().thread_name.clone();
        self.respond(
            seq,
            "threads",
            true,
            Some(Json::obj(vec![(
                "threads",
                Json::Array(vec![Json::obj(vec![
                    ("id", Json::Int(THREAD_ID)),
                    ("name", Json::from(name)),
                ])]),
            )])),
        );
    }

    /// Answer requests with errors until disconnect or EOF;
    /// used after a refused launch.
    fn drain_until_disconnect(&mut self, code: i32) -> i32 {
        loop {
            let Some((seq, command, _)) = self.next() else {
                return code;
            };
            if command == "disconnect" {
                self.respond(seq, "disconnect", true, None);
                return code;
            }
            self.error(seq, &command, "no debug session is active");
        }
    }

    fn next(&mut self) -> Option<(i64, String, Json)> {
        self.shared.borrow_mut().next_request()
    }

    fn respond(&mut self, seq: i64, command: &str, success: bool, body: Option<Json>) {
        self.shared
            .borrow_mut()
            .transport
            .response(seq, command, success, body);
    }

    fn error(&mut self, seq: i64, command: &str, message: &str) {
        self.shared
            .borrow_mut()
            .transport
            .error_response(seq, command, message);
    }
}
