//! Protocol fixtures for the DAP frontend (PLAN row 10):
//! scripted DAP conversations over an in-memory duplex —
//! deterministic, no editor, no sleeps. The client is
//! lock-step: it sends one request and reads until the owed
//! response or expected event arrives, so a conversation can
//! only proceed in the order the fixture writes it.
//!
//! The §8 golden DAP scenarios of the finalized design are
//! pinned here item by item; each test names its item.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::sync::mpsc;
use std::time::Duration;

use super::dap::{run_dap_server, DapLaunchPreset};
use super::json::Json;

mod watch_and_advanced;

// ---------------------------------------------------------------------
// In-memory duplex + scripted client
// ---------------------------------------------------------------------

struct PipeReader {
    rx: mpsc::Receiver<Vec<u8>>,
    buf: Vec<u8>,
    pos: usize,
    /// When set, a stalled conversation panics instead of
    /// hanging the test binary.
    timeout: Option<Duration>,
}

impl Read for PipeReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.pos >= self.buf.len() {
            let chunk = match self.timeout {
                Some(limit) => match self.rx.recv_timeout(limit) {
                    Ok(chunk) => chunk,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::TimedOut,
                            format!("no bytes within {limit:?}"),
                        ));
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(0),
                },
                None => match self.rx.recv() {
                    Ok(chunk) => chunk,
                    Err(_) => return Ok(0),
                },
            };
            self.buf = chunk;
            self.pos = 0;
        }
        let n = (self.buf.len() - self.pos).min(out.len());
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

struct PipeWriter {
    tx: mpsc::Sender<Vec<u8>>,
}

impl Write for PipeWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.tx
            .send(data.to_vec())
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "pipe closed"))?;
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn duplex() -> ((PipeReader, PipeWriter), (PipeReader, PipeWriter)) {
    let (tx_a, rx_a) = mpsc::channel::<Vec<u8>>();
    let (tx_b, rx_b) = mpsc::channel::<Vec<u8>>();
    (
        (
            PipeReader {
                rx: rx_b,
                buf: Vec::new(),
                pos: 0,
                timeout: Some(Duration::from_secs(120)),
            },
            PipeWriter { tx: tx_a },
        ),
        (
            PipeReader {
                rx: rx_a,
                buf: Vec::new(),
                pos: 0,
                timeout: None,
            },
            PipeWriter { tx: tx_b },
        ),
    )
}

/// One scripted DAP client: sends requests, and reads the
/// conversation in fixture order.
struct Client {
    reader: PipeReader,
    writer: PipeWriter,
    seq: i64,
    bytes: Vec<u8>,
    backlog: VecDeque<Json>,
    /// Every message received, in order (the transcript the
    /// assertions reason about).
    log: Vec<Json>,
}

impl Client {
    fn send_request(&mut self, command: &str, arguments: Json) -> i64 {
        self.seq += 1;
        let message = Json::obj(vec![
            ("seq", Json::Int(self.seq)),
            ("type", Json::from("request")),
            ("command", Json::from(command)),
            ("arguments", arguments),
        ]);
        let body = message.stringify();
        let frame = format!("Content-Length: {}\r\n\r\n{}", body.len(), body);
        self.writer
            .write_all(frame.as_bytes())
            .expect("client write");
        self.seq
    }

    /// Read exactly one more framed message off the wire.
    fn pump_one(&mut self) -> Json {
        loop {
            if let Some(message) = self.try_parse_frame() {
                self.log.push(message.clone());
                return message;
            }
            let mut chunk = [0u8; 16384];
            let n = self.reader.read(&mut chunk).unwrap_or_else(|error| {
                panic!(
                    "DAP conversation stalled ({error}); transcript so far: {:?}",
                    self.log
                )
            });
            assert!(
                n > 0,
                "DAP stream closed while a message was owed; transcript: {:?}",
                self.log
            );
            self.bytes.extend_from_slice(&chunk[..n]);
        }
    }

    fn try_parse_frame(&mut self) -> Option<Json> {
        let header_end = find_bytes(&self.bytes, b"\r\n\r\n")?;
        let header = String::from_utf8_lossy(&self.bytes[..header_end]).into_owned();
        let mut length: Option<usize> = None;
        for line in header.lines() {
            if let Some((name, value)) = line.split_once(':') {
                if name.trim().eq_ignore_ascii_case("Content-Length") {
                    length = value.trim().parse::<usize>().ok();
                }
            }
        }
        let length = length.expect("frame without Content-Length");
        if self.bytes.len() < header_end + 4 + length {
            return None;
        }
        let body = self.bytes[header_end + 4..header_end + 4 + length].to_vec();
        self.bytes.drain(..header_end + 4 + length);
        Json::parse(&String::from_utf8(body).expect("frame body is UTF-8")).ok()
    }

    /// Read until the response to `seq` arrives; anything else
    /// is backlogged for the fixture's next expectation.
    fn take_response(&mut self, seq: i64) -> Json {
        loop {
            if let Some(at) = self.backlog.iter().position(|m| is_response_for(m, seq)) {
                return self.backlog.remove(at).expect("position checked");
            }
            let message = self.pump_one();
            if is_response_for(&message, seq) {
                return message;
            }
            self.backlog.push_back(message);
        }
    }

    /// Read until the named event arrives; returns its body.
    fn take_event(&mut self, name: &str) -> Json {
        loop {
            if let Some(at) = self.backlog.iter().position(|m| is_event(m, name)) {
                let message = self.backlog.remove(at).expect("position checked");
                return message.get("body").cloned().unwrap_or(Json::Null);
            }
            let message = self.pump_one();
            if is_event(&message, name) {
                return message.get("body").cloned().unwrap_or(Json::Null);
            }
            self.backlog.push_back(message);
        }
    }

    /// Send a request and return its response.
    fn command(&mut self, command: &str, arguments: Json) -> Json {
        let seq = self.send_request(command, arguments);
        self.take_response(seq)
    }

    /// Send a request and return its response body, asserting
    /// success.
    fn ok(&mut self, command: &str, arguments: Json) -> Json {
        let response = self.command(command, arguments);
        assert_eq!(
            response.get("success").and_then(Json::as_bool),
            Some(true),
            "{command} response: {response}"
        );
        response.get("body").cloned().unwrap_or(Json::Null)
    }

    /// Read until `terminated`, collecting every `output`
    /// event as `(category, text)` and the `exited` code.
    /// Backlogged messages are consumed in arrival order —
    /// output events legitimately precede the stops a fixture
    /// already stepped past.
    fn collect_outputs_until_terminated(&mut self) -> (Vec<(String, String)>, i64) {
        let mut outputs = Vec::new();
        let mut exit_code: Option<i64> = None;
        loop {
            let message = match self.backlog.pop_front() {
                Some(message) => message,
                None => self.pump_one(),
            };
            if is_event(&message, "output") {
                let body = message.get("body").expect("output body");
                outputs.push((
                    body.get("category")
                        .and_then(Json::as_str)
                        .unwrap_or("")
                        .to_string(),
                    body.get("output")
                        .and_then(Json::as_str)
                        .unwrap_or("")
                        .to_string(),
                ));
            } else if is_event(&message, "exited") {
                exit_code = message
                    .get("body")
                    .and_then(|body| body.get("exitCode"))
                    .and_then(Json::as_i64);
            } else if is_event(&message, "terminated") {
                break;
            }
        }
        (outputs, exit_code.expect("exited precedes terminated"))
    }
}

fn is_response_for(message: &Json, seq: i64) -> bool {
    message.get("type").and_then(Json::as_str) == Some("response")
        && message.get("request_seq").and_then(Json::as_i64) == Some(seq)
}

fn is_event(message: &Json, name: &str) -> bool {
    message.get("type").and_then(Json::as_str) == Some("event")
        && message.get("event").and_then(Json::as_str) == Some(name)
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

// ---------------------------------------------------------------------
// Session scaffolding
// ---------------------------------------------------------------------

/// Serializes the gate-arming fixtures in this binary (the
/// gate is process-global; the same span the wiring fixtures
/// hold).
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

/// Write a fixture program; returns its path as a string.
fn program_file(name: &str, script: &str) -> String {
    let dir = std::env::temp_dir().join(format!("rubash-150-dap-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join(format!("{name}.sh"));
    std::fs::write(&path, script).expect("write program");
    path.to_string_lossy().into_owned()
}

/// Start a server on one end of a duplex; the client end and
/// the server's join handle (its exit code) come back.
fn start_server(preset: DapLaunchPreset) -> (Client, std::thread::JoinHandle<i32>) {
    let ((client_reader, client_writer), (server_reader, server_writer)) = duplex();
    let handle = std::thread::spawn(move || run_dap_server(server_reader, server_writer, preset));
    (
        Client {
            reader: client_reader,
            writer: client_writer,
            seq: 0,
            bytes: Vec::new(),
            backlog: VecDeque::new(),
            log: Vec::new(),
        },
        handle,
    )
}

/// The initialize + launch + initialized handshake every
/// scenario starts with. `extra` merges into the launch
/// arguments (e.g. `stopOnEntry`).
fn handshake(client: &mut Client, program: &str, extra: Vec<(&str, Json)>) {
    let mut launch_args = vec![("program", Json::from(program))];
    launch_args.extend(extra);
    client.ok("initialize", Json::obj(vec![]));
    client.ok("launch", Json::obj(launch_args));
    client.take_event("initialized");
}

/// The canonical spelling of a fixture path — the identity
/// the server (and therefore the engine) reports for it.
/// Temp-path assertions compare canonical-to-canonical:
/// on macOS the temp dir is a symlink (`/var` → `/private/var`)
/// and the raw spelling never matches the reported one.
fn canonical_string(path: &str) -> String {
    let resolved = std::fs::canonicalize(path).expect("fixture path canonicalizes");
    let text = resolved.to_string_lossy().into_owned();
    text.strip_prefix(r"\\?\")
        .map(str::to_string)
        .unwrap_or(text)
}

/// Field shortcuts for assertions.
fn s<'a>(json: &'a Json, key: &str) -> &'a str {
    json.get(key)
        .and_then(Json::as_str)
        .unwrap_or_else(|| panic!("{key} is not a string in {json}"))
}
fn i(json: &Json, key: &str) -> i64 {
    json.get(key)
        .and_then(Json::as_i64)
        .unwrap_or_else(|| panic!("{key} is not an integer in {json}"))
}
fn b(json: &Json, key: &str) -> bool {
    json.get(key)
        .and_then(Json::as_bool)
        .unwrap_or_else(|| panic!("{key} is not a boolean in {json}"))
}

// ---------------------------------------------------------------------
// §8 golden DAP scenarios
// ---------------------------------------------------------------------

/// §8 (1): the initialize handshake answers with the
/// capabilities the adapter actually has — each claimed flag
/// is backed by a fixture in this file, and the never-claims
/// (data breakpoints et al.) are absent.
#[test]
fn dap_initialize_capabilities_are_exactly_the_landed_features() {
    let _span = GateTestSpan::new();
    let (mut client, server) = start_server(DapLaunchPreset::default());
    let response = client.command("initialize", Json::obj(vec![]));
    assert_eq!(response.get("success").and_then(Json::as_bool), Some(true));
    let caps = response.get("body").expect("capabilities body");
    for claimed in [
        "supportsConfigurationDoneRequest",
        "supportsFunctionBreakpoints",
        "supportsConditionalBreakpoints",
        "supportsSetVariable",
        "supportsEvaluateForHovers",
        "supportsTerminateRequest",
        "supportTerminateDebuggee",
        // WP-15 (row 11): the filters and exceptionInfo landed
        // at the operation-set layer in this change, so the
        // claim lands in the same change (section 13's rule).
        "supportsExceptionInfoRequest",
    ] {
        assert_eq!(
            caps.get(claimed).and_then(Json::as_bool),
            Some(true),
            "capability {claimed}"
        );
    }
    for unclaimed in [
        "supportsDataBreakpoints",
        "supportsStepBack",
        "supportsRestartRequest",
        "supportsLoadedSourcesRequest",
    ] {
        assert!(caps.get(unclaimed).is_none(), "must not claim {unclaimed}");
    }
    // The offered filters are exactly the design's three ids.
    let filters = caps
        .get("exceptionBreakpointFilters")
        .and_then(Json::as_array)
        .expect("exceptionBreakpointFilters claimed with WP-15");
    let filter_ids: Vec<&str> = filters
        .iter()
        .filter_map(|filter| filter.get("filter").and_then(Json::as_str))
        .collect();
    assert_eq!(filter_ids, vec!["err-trap", "set -e", "parse-error"]);
    // A disconnect before any launch ends the conversation.
    client.ok("disconnect", Json::obj(vec![]));
    assert_eq!(server.join().expect("server thread"), 0);
}

/// WP-15 (row 11): the exception filters are stored by the
/// session at the operation-set layer — known ids accepted,
/// unknown ids rejected as a batch — and `exceptionInfo` at a
/// stop that carries no exception answers with the honest
/// error. (At an exception stop it names the site — the
/// row-12 pins at the end of this file.)
#[test]
fn dap_exception_filters_and_exception_info() {
    let _span = GateTestSpan::new();
    let program = program_file("exceptions", "X=1\necho done\n");
    let (mut client, server) = start_server(DapLaunchPreset::default());
    handshake(&mut client, &program, vec![]);
    client.ok(
        "setExceptionBreakpoints",
        Json::obj(vec![(
            "filters",
            Json::Array(vec![Json::from("err-trap"), Json::from("parse-error")]),
        )]),
    );
    let rejected = client.command(
        "setExceptionBreakpoints",
        Json::obj(vec![("filters", Json::Array(vec![Json::from("bogus")]))]),
    );
    assert_eq!(
        rejected.get("success").and_then(Json::as_bool),
        Some(false),
        "an unknown filter id is an error, never silently dropped: {rejected:?}"
    );
    client.ok("configurationDone", Json::obj(vec![]));
    let stopped = client.take_event("stopped");
    assert_eq!(s(&stopped, "reason"), "entry");
    let info = client.command("exceptionInfo", Json::obj(vec![("threadId", Json::Int(1))]));
    assert_eq!(
        info.get("success").and_then(Json::as_bool),
        Some(false),
        "no exception at the entry stop: {info:?}"
    );
    client.ok("continue", Json::obj(vec![]));
    let (_, exit_code) = client.collect_outputs_until_terminated();
    assert_eq!(exit_code, 0);
    client.ok("disconnect", Json::obj(vec![]));
    assert_eq!(server.join().expect("server thread"), 0);
}

/// §8 (2): launch → configurationDone → terminated, with the
/// default entry stop in between.
#[test]
fn dap_launch_lifecycle_with_entry_stop() {
    let _span = GateTestSpan::new();
    let program = program_file("lifecycle", "X=1\necho \"ran $X\"\n");
    let (mut client, server) = start_server(DapLaunchPreset::default());
    handshake(&mut client, &program, vec![]);
    client.ok("configurationDone", Json::obj(vec![]));
    let stopped = client.take_event("stopped");
    assert_eq!(s(&stopped, "reason"), "entry");
    assert_eq!(i(&stopped, "threadId"), 1);
    client.ok("continue", Json::obj(vec![]));
    let (outputs, exit_code) = client.collect_outputs_until_terminated();
    assert_eq!(exit_code, 0);
    assert_eq!(outputs, vec![("stdout".to_string(), "ran 1\n".to_string())]);
    client.ok("disconnect", Json::obj(vec![]));
    assert_eq!(server.join().expect("server thread"), 0);
}

/// §8 (3): setBreakpoints — a live line verifies, a dead line
/// (a comment inside a fully-parsed file) reports
/// `verified: false` with the design's reason.
#[test]
fn dap_breakpoints_hit_and_dead_line_verdicts() {
    let _span = GateTestSpan::new();
    let program = program_file("verdicts", "A=1\n# a comment\nB=2\necho \"B=$B\"\n");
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
                Json::Array(vec![
                    Json::obj(vec![("line", Json::Int(2))]),
                    Json::obj(vec![("line", Json::Int(3))]),
                ]),
            ),
        ]),
    );
    let entries = body
        .get("breakpoints")
        .and_then(Json::as_array)
        .expect("entries");
    assert_eq!(entries.len(), 2);
    assert!(!b(&entries[0], "verified"));
    assert_eq!(s(&entries[0], "message"), "no command on this line");
    assert!(b(&entries[1], "verified"));
    let hit_id = i(&entries[1], "id");
    client.ok("configurationDone", Json::obj(vec![]));
    let stopped = client.take_event("stopped");
    assert_eq!(s(&stopped, "reason"), "breakpoint");
    let hits = stopped
        .get("hitBreakpointIds")
        .and_then(Json::as_array)
        .expect("hit ids");
    assert_eq!(hits, &[Json::Int(hit_id)]);
    // The stack at the hit reports line 3 of the program.
    let trace = client.ok("stackTrace", Json::obj(vec![]));
    let frames = trace
        .get("stackFrames")
        .and_then(Json::as_array)
        .expect("frames");
    assert!(!frames.is_empty());
    assert_eq!(i(&frames[0], "line"), 3);
    assert_eq!(
        frames[0]
            .get("source")
            .and_then(|src| src.get("path"))
            .and_then(Json::as_str),
        Some(canonical_string(&program).as_str())
    );
    client.ok("continue", Json::obj(vec![]));
    let (outputs, exit_code) = client.collect_outputs_until_terminated();
    assert_eq!(exit_code, 0);
    assert_eq!(outputs, vec![("stdout".to_string(), "B=2\n".to_string())]);
    client.ok("disconnect", Json::obj(vec![]));
    assert_eq!(server.join().expect("server thread"), 0);
}

/// §8 (3), second half: a breakpoint in a file the program
/// sources starts Pending (the file is unparsed at
/// configuration time), flips to Verified through a
/// `breakpoint` changed event when the file is parsed during
/// the run (DE-11), and then hits.
#[test]
fn dap_breakpoint_in_sourced_file_pending_then_verified() {
    let _span = GateTestSpan::new();
    let lib = program_file("sourced_lib", "LIBVAR=from-lib\necho \"lib ran\"\n");
    // Identity contract (row-7 design 5.1): a file's debugger
    // identity is the spelling the engine itself reports — for a
    // sourced file, the spelling the script's `.` used. The
    // adapter canonicalizes the client's path, so the two meet
    // exactly when the script sources the file under that same
    // (canonical) spelling, as here. A script sourcing through a
    // divergent spelling (a symlinked directory, an 8.3 short
    // name) registers the divergent identity and the canonical
    // entry stays pending — canonical keying inside the session
    // core, shared by both frontends, is the mechanism-level home
    // for that convergence (row 11/12 residual, REPORT-noted).
    let program = program_file(
        "sourced_main",
        &format!(". \"{}\"\necho after\n", canonical_string(&lib)),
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
            ("source", Json::obj(vec![("path", Json::from(lib.clone()))])),
            (
                "breakpoints",
                Json::Array(vec![Json::obj(vec![("line", Json::Int(2))])]),
            ),
        ]),
    );
    let entries = body
        .get("breakpoints")
        .and_then(Json::as_array)
        .expect("entries");
    assert!(!b(&entries[0], "verified"));
    assert!(
        s(&entries[0], "message").starts_with("pending"),
        "pending message: {}",
        s(&entries[0], "message")
    );
    client.ok("configurationDone", Json::obj(vec![]));
    // The resolution flip is reported before the stop.
    let changed = client.take_event("breakpoint");
    assert_eq!(s(&changed, "reason"), "changed");
    let entry = changed.get("breakpoint").expect("breakpoint object");
    assert!(b(entry, "verified"));
    let stopped = client.take_event("stopped");
    assert_eq!(s(&stopped, "reason"), "breakpoint");
    let trace = client.ok("stackTrace", Json::obj(vec![]));
    let frames = trace
        .get("stackFrames")
        .and_then(Json::as_array)
        .expect("frames");
    assert_eq!(i(&frames[0], "line"), 2);
    assert_eq!(
        frames[0]
            .get("source")
            .and_then(|src| src.get("path"))
            .and_then(Json::as_str),
        Some(canonical_string(&lib).as_str())
    );
    client.ok("continue", Json::obj(vec![]));
    let (outputs, exit_code) = client.collect_outputs_until_terminated();
    assert_eq!(exit_code, 0);
    // Both lines were written during the final free run, so
    // they arrive in one drain chunk (the adapter drains per
    // stop and at the epilogue; chunking is drain granularity).
    assert_eq!(
        outputs,
        vec![("stdout".to_string(), "lib ran\nafter\n".to_string())]
    );
    client.ok("disconnect", Json::obj(vec![]));
    assert_eq!(server.join().expect("server thread"), 0);
}

/// §8 (4) + (5): next / stepIn / stepOut across a function,
/// and the stackTrace cross-checked against the debuggee's own
/// FUNCNAME / BASH_LINENO views through evaluate.
#[test]
fn dap_stepping_across_a_function_and_stack_crosscheck() {
    let _span = GateTestSpan::new();
    let program = program_file(
        "stepping",
        "greet() {\n  echo \"in greet\"\n}\nX=1\ngreet\nY=2\n",
    );
    let (mut client, server) = start_server(DapLaunchPreset::default());
    handshake(&mut client, &program, vec![]);
    client.ok("configurationDone", Json::obj(vec![]));
    let stopped = client.take_event("stopped");
    assert_eq!(s(&stopped, "reason"), "entry");

    // The stepping sequence follows the session core's seam
    // model (pinned by rows 7/9): the function definition is
    // itself a step stop (a compound command; its snapshot
    // carries no frame yet), then lines 4 and 5 stop in main.
    client.ok("next", Json::obj(vec![]));
    let stopped = client.take_event("stopped");
    assert_eq!(s(&stopped, "reason"), "step");
    client.ok("next", Json::obj(vec![]));
    client.take_event("stopped");
    assert_eq!(top_frame_line(&mut client), 4);
    client.ok("next", Json::obj(vec![]));
    client.take_event("stopped");
    assert_eq!(top_frame_line(&mut client), 5);

    // stepIn crosses to the function-entry seam.
    client.ok("stepIn", Json::obj(vec![]));
    let stopped = client.take_event("stopped");
    assert_eq!(s(&stopped, "reason"), "step");

    // §8 (5): the DAP stack and the engine's own dynamic views
    // agree at this stop — frame 0 is greet (the entry seam
    // reports the definition line), frame 1 is the caller at
    // the call line 5, $FUNCNAME is greet, and
    // ${BASH_LINENO[0]} is the call line frame 1 reports.
    let trace = client.ok("stackTrace", Json::obj(vec![]));
    let frames = trace
        .get("stackFrames")
        .and_then(Json::as_array)
        .expect("frames");
    assert!(frames.len() >= 2, "frames: {frames:?}");
    assert_eq!(s(&frames[0], "name"), "greet");
    assert_eq!(i(&frames[1], "line"), 5);
    let body = client.ok(
        "evaluate",
        Json::obj(vec![
            ("expression", Json::from("$FUNCNAME")),
            ("context", Json::from("repl")),
        ]),
    );
    assert_eq!(s(&body, "result"), "greet");
    let body = client.ok(
        "evaluate",
        Json::obj(vec![
            ("expression", Json::from("${BASH_LINENO[0]}")),
            ("context", Json::from("repl")),
        ]),
    );
    assert_eq!(s(&body, "result"), "5");

    // One next inside the body: frame 0 is greet at line 2.
    client.ok("next", Json::obj(vec![]));
    client.take_event("stopped");
    let trace = client.ok("stackTrace", Json::obj(vec![]));
    let frames = trace
        .get("stackFrames")
        .and_then(Json::as_array)
        .expect("frames");
    assert_eq!(s(&frames[0], "name"), "greet");
    assert_eq!(i(&frames[0], "line"), 2);

    // stepOut leaves the function; the following next stops
    // back in main at line 6.
    client.ok("stepOut", Json::obj(vec![]));
    let stopped = client.take_event("stopped");
    assert_eq!(s(&stopped, "reason"), "step");
    client.ok("next", Json::obj(vec![]));
    client.take_event("stopped");
    assert_eq!(top_frame_line(&mut client), 6);

    client.ok("continue", Json::obj(vec![]));
    let (outputs, exit_code) = client.collect_outputs_until_terminated();
    assert_eq!(exit_code, 0);
    assert_eq!(
        outputs,
        vec![("stdout".to_string(), "in greet\n".to_string())]
    );
    client.ok("disconnect", Json::obj(vec![]));
    assert_eq!(server.join().expect("server thread"), 0);
}

/// The top frame's line at the current stop, via stackTrace.
fn top_frame_line(client: &mut Client) -> i64 {
    let trace = client.ok("stackTrace", Json::obj(vec![]));
    let frames = trace
        .get("stackFrames")
        .and_then(Json::as_array)
        .expect("frames");
    assert!(!frames.is_empty(), "a stop always has a frame");
    i(&frames[0], "line")
}

/// §8 (6): scopes and variables, including an indexed array's
/// children and an associative array's children, addressed
/// through variablesReference.
#[test]
fn dap_scopes_and_variables_including_array_children() {
    let _span = GateTestSpan::new();
    let program = program_file(
        "variables",
        "NAME=world\nARR=(alpha beta gamma)\ndeclare -A MAP=([k1]=v1 [k2]=v2)\necho end\n",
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
                Json::Array(vec![Json::obj(vec![("line", Json::Int(4))])]),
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
    let frame_id = i(&frames[0], "id");
    let scopes = client.ok("scopes", Json::obj(vec![("frameId", Json::Int(frame_id))]));
    let scope_list = scopes
        .get("scopes")
        .and_then(Json::as_array)
        .expect("scopes");
    let globals_ref = scope_list
        .iter()
        .find(|scope| s(scope, "name") == "Globals")
        .map(|scope| i(scope, "variablesReference"))
        .expect("globals scope");
    let globals = client.ok(
        "variables",
        Json::obj(vec![("variablesReference", Json::Int(globals_ref))]),
    );
    let vars = globals
        .get("variables")
        .and_then(Json::as_array)
        .expect("variables");
    let by_name = |name: &str| {
        vars.iter()
            .find(|var| s(var, "name") == name)
            .unwrap_or_else(|| panic!("variable {name} in {vars:?}"))
    };
    assert_eq!(s(by_name("NAME"), "value"), "world");
    let arr_ref = i(by_name("ARR"), "variablesReference");
    assert!(arr_ref != 0, "arrays carry a reference");
    let children = client.ok(
        "variables",
        Json::obj(vec![("variablesReference", Json::Int(arr_ref))]),
    );
    let elements = children
        .get("variables")
        .and_then(Json::as_array)
        .expect("elements");
    let pairs: Vec<(&str, &str)> = elements
        .iter()
        .map(|el| (s(el, "name"), s(el, "value")))
        .collect();
    assert_eq!(
        pairs,
        vec![("[0]", "alpha"), ("[1]", "beta"), ("[2]", "gamma")]
    );
    let map_ref = i(by_name("MAP"), "variablesReference");
    assert!(map_ref != 0);
    let children = client.ok(
        "variables",
        Json::obj(vec![("variablesReference", Json::Int(map_ref))]),
    );
    let elements = children
        .get("variables")
        .and_then(Json::as_array)
        .expect("elements");
    let mut pairs: Vec<(&str, &str)> = elements
        .iter()
        .map(|el| (s(el, "name"), s(el, "value")))
        .collect();
    pairs.sort();
    assert_eq!(pairs, vec![("k1", "v1"), ("k2", "v2")]);
    client.ok("continue", Json::obj(vec![]));
    let (_, exit_code) = client.collect_outputs_until_terminated();
    assert_eq!(exit_code, 0);
    client.ok("disconnect", Json::obj(vec![]));
    assert_eq!(server.join().expect("server thread"), 0);
}

/// §8 (7): evaluate — a safe form answers; the rejected
/// implicit forms (`${x:=y}`, `$(...)` in the hover context)
/// come back as DAP errors and provably never executed.
#[test]
fn dap_evaluate_safe_and_rejected_forms() {
    let _span = GateTestSpan::new();
    let dir = std::env::temp_dir().join(format!("rubash-150-dap-eval-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let marker = dir.join("pwned");
    let _ = std::fs::remove_file(&marker);
    let program = program_file("evaluate", "X=41\nY=2\necho $((X + Y))\n");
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

    // Safe forms, explicit (repl) and implicit (hover).
    let body = client.ok(
        "evaluate",
        Json::obj(vec![
            ("expression", Json::from("$X")),
            ("context", Json::from("repl")),
        ]),
    );
    assert_eq!(s(&body, "result"), "41");
    let body = client.ok(
        "evaluate",
        Json::obj(vec![
            ("expression", Json::from("$((X + 1))")),
            ("context", Json::from("hover")),
        ]),
    );
    assert_eq!(s(&body, "result"), "42");

    // An editor hovers the identifier itself (no `$`): the answer
    // is the variable's value, the same one `print`/watch show,
    // not the literal word "X".
    let body = client.ok(
        "evaluate",
        Json::obj(vec![
            ("expression", Json::from("X")),
            ("context", Json::from("hover")),
        ]),
    );
    assert_eq!(s(&body, "result"), "41");

    // Rejected implicit forms error over DAP...
    let response = client.command(
        "evaluate",
        Json::obj(vec![
            ("expression", Json::from("${X:=99}")),
            ("context", Json::from("hover")),
        ]),
    );
    assert_eq!(response.get("success").and_then(Json::as_bool), Some(false));
    assert!(
        s(&response, "message").contains("implicit evaluation skipped"),
        "message: {}",
        s(&response, "message")
    );
    let response = client.command(
        "evaluate",
        Json::obj(vec![
            (
                "expression",
                Json::from(format!("$(touch \"{}\")", marker.to_string_lossy())),
            ),
            ("context", Json::from("hover")),
        ]),
    );
    assert_eq!(response.get("success").and_then(Json::as_bool), Some(false));
    // ...and never executed: X is untouched, the marker absent.
    let body = client.ok(
        "evaluate",
        Json::obj(vec![
            ("expression", Json::from("$X")),
            ("context", Json::from("repl")),
        ]),
    );
    assert_eq!(s(&body, "result"), "41");
    assert!(!marker.exists(), "a rejected form must not execute");

    client.ok("continue", Json::obj(vec![]));
    let (outputs, exit_code) = client.collect_outputs_until_terminated();
    assert_eq!(exit_code, 0);
    assert_eq!(outputs, vec![("stdout".to_string(), "43\n".to_string())]);
    client.ok("disconnect", Json::obj(vec![]));
    assert_eq!(server.join().expect("server thread"), 0);
}

/// §8 (8): output categories — the debuggee's stdout and
/// stderr arrive as distinctly categorized output events,
/// drained before the stop they precede.
#[test]
fn dap_output_categories_stdout_stderr_before_the_stop() {
    let _span = GateTestSpan::new();
    let program = program_file("output", "echo out1\necho err1 >&2\necho out2\necho last\n");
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
                Json::Array(vec![Json::obj(vec![("line", Json::Int(4))])]),
            ),
        ]),
    );
    client.ok("configurationDone", Json::obj(vec![]));
    // The transcript order is the pin: both streams' events
    // precede the stopped event at line 4.
    let mut categories = Vec::new();
    loop {
        let message = client.pump_one();
        if is_event(&message, "output") {
            let body = message.get("body").expect("output body");
            categories.push((
                body.get("category")
                    .and_then(Json::as_str)
                    .unwrap_or("")
                    .to_string(),
                body.get("output")
                    .and_then(Json::as_str)
                    .unwrap_or("")
                    .to_string(),
            ));
        } else if is_event(&message, "stopped") {
            break;
        } else {
            panic!("unexpected message before the stop: {message}");
        }
    }
    assert_eq!(
        categories,
        vec![
            ("stdout".to_string(), "out1\nout2\n".to_string()),
            ("stderr".to_string(), "err1\n".to_string()),
        ]
    );
    client.ok("continue", Json::obj(vec![]));
    let (outputs, exit_code) = client.collect_outputs_until_terminated();
    assert_eq!(exit_code, 0);
    assert_eq!(outputs, vec![("stdout".to_string(), "last\n".to_string())]);
    client.ok("disconnect", Json::obj(vec![]));
    assert_eq!(server.join().expect("server thread"), 0);
}
