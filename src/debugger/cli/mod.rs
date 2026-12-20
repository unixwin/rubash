//! The interactive `--debug` frontend (PLAN row 11; debugger
//! design sections 2, 6.1, 7.6, 9.3, 10 M1, 13; PLAN section 3).
//!
//! A pure view over the session core, exactly like the DAP
//! adapter: it translates terminal command lines into session
//! operations and renders the session's own snapshots (the row-6
//! views, through `super::inspect`) back. It owns no stop logic,
//! no breakpoint state, and no second rendering of anything.
//!
//! The command stream is an engine-level injectable (design
//! section 14, Q5 ruling (a)): the binary supplies the
//! controlling terminal's stream, a host embedding this crate
//! may supply its own, and the test harness supplies a scripted
//! stream whose session is recorded as a golden transcript. The
//! debuggee's stdio is never the command stream (section 9.5):
//! the debuggee keeps the process's real stdin/stdout/stderr,
//! and everything this frontend prints goes to its own output
//! sink — stderr in the binary — so a piped stdout stays
//! parseable.
//!
//! `quit` (and EOF on the command stream) ends the session
//! through the debuggee's exit path, exactly as an un-debugged
//! run ends (section 9.3); `kill` terminates the session
//! without the exit path and reports the debuggee as killed —
//! the same `die` + resume discipline the DAP adapter's
//! `terminate` uses, so the two frontends' lifecycle semantics
//! are one implementation, not two.

use std::io::{BufRead, BufReader, Write};

use super::breakpoints::{BreakpointKind, BreakpointResolution, BreakpointTarget};
use super::driver::{SessionDriver, StopLoop, StopLoopOutcome};
use super::evaluation::{EvaluationRequest, EvaluationResult, PowerMode};
use super::event::{DebugEvent, ExceptionKind, StopInfo, StopReason};
use super::inspect::{
    render_dynamic_state, render_info_args, render_variables, render_where, VariablePartition,
};
use super::session::{DebugSession, StepArming, EXCEPTION_FILTER_IDS};
use crate::executor::Executor;

/// The launch preset for a `--debug` run: the program operand
/// and its arguments, as the binary's leading scan split them.
#[derive(Debug, Clone, Default)]
pub struct DebugCliPreset {
    /// The script to debug (required; the frontend refuses
    /// without one, per design section 2's batch rule).
    pub program: Option<String>,
    /// Arguments passed to the program as positional parameters.
    pub args: Vec<String>,
    /// A startup file the host asks to have sourced into the
    /// session before the program runs (niubash#692): the
    /// niubash host maps the invocation's explicit `--rcfile`
    /// here (already gated by `--norc` on the host side). The
    /// rubash binary's own leading scan passes `None` — its
    /// option model has no rcfile channel on this route.
    /// Sourcing happens as the run input's first unit, in the
    /// same session, so the file's functions and traps are live
    /// for the debuggee and an `exit` inside it ends the run
    /// with its status before the program starts — the
    /// startup-file discipline every other route applies.
    pub startup_file: Option<String>,
}

/// The word this run presents in its prompt and diagnostics,
/// derived from the executable the host launched. `niu` (the
/// niubash host) gets `(niu-dbg)` / `niu: …`; the engine's own
/// binary keeps `rubash`, and the `bash`/`sh` GNU faces keep
/// their invocation name.
fn host_name() -> String {
    let stem = std::env::current_exe().ok().and_then(|path| {
        path.file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
    });
    host_name_from(stem.as_deref())
}

/// The pure half of [`host_name`], pinned by the unit tests: a
/// login marker (`-niu`) is stripped, unknown stems fall back to
/// the engine word so test binaries and embedders are stable.
pub(crate) fn host_name_from(stem: Option<&str>) -> String {
    let Some(stem) = stem else {
        return "rubash".to_string();
    };
    let stem = stem.strip_prefix('-').unwrap_or(stem).to_ascii_lowercase();
    match stem.as_str() {
        "niu" | "niubash" | "rubash" | "bash" | "sh" => stem,
        _ => "rubash".to_string(),
    }
}

/// Run a `--debug` session on the controlling terminal.
///
/// The command stream is the terminal device (`/dev/tty`, resp.
/// the Windows console input device); when no terminal device
/// opens and stdin is not itself a terminal, the session refuses
/// to start and says why (design section 2) — batch driving is
/// the `source`-file form, not a piped debugger.
pub fn run_debug_cli(preset: DebugCliPreset) -> i32 {
    let name = host_name();
    let Some(input) = terminal_command_stream() else {
        eprintln!(
            "{name}: --debug: no controlling terminal for the debugger \
             command stream (batch driving is source-file based)"
        );
        return 2;
    };
    run_debug_cli_with_stream_as(preset, input, Box::new(std::io::stderr()), &name)
}

/// Run a `--debug` session over an injected command stream —
/// the Q5 (a) injection point. Hosts (and the transcript
/// harness) supply the stream; production supplies the terminal
/// through [`run_debug_cli`].
pub fn run_debug_cli_with_stream(
    preset: DebugCliPreset,
    input: Box<dyn BufRead>,
    output: Box<dyn Write>,
) -> i32 {
    let name = host_name();
    run_debug_cli_with_stream_as(preset, input, output, &name)
}

/// The injected-stream form with the host word named. Kept
/// crate-visible: the binary derives it from its executable
/// (`niu`), and the transcript harness pins it explicitly.
pub(crate) fn run_debug_cli_with_stream_as(
    preset: DebugCliPreset,
    input: Box<dyn BufRead>,
    output: Box<dyn Write>,
    name: &str,
) -> i32 {
    let name = name.to_string();
    let Some(program) = preset.program.clone() else {
        let mut output = output;
        let _ = writeln!(output, "{name}: --debug: a script operand is required");
        return 2;
    };
    // The program's canonical identity: the one key the session
    // core registers and queries under (row 11 convergence).
    let identity = super::file_identity(&program);
    if !std::path::Path::new(&identity).is_file() {
        let mut output = output;
        let _ = writeln!(output, "{name}: --debug: cannot open program '{program}'");
        return 2;
    }

    let mut session = DebugSession::new();
    // Pre-register the program's syntax view, parsed from the
    // file itself, so breakpoints set at the entry stop resolve
    // immediately (the DAP adapter's launch discipline).
    if let Ok(text) = crate::script_driver::read_script_bytes(std::path::Path::new(&identity)) {
        let tokens = crate::lexer::tokenize(&text);
        let ast = crate::parser::parse(&tokens);
        session.register_syntax_view(crate::api::syntax::SyntaxView::from_ast(&identity, &ast));
    }

    let stop_loop = CliStopLoop::new(input, output, identity.clone(), name);
    let driver = SessionDriver::new(session, Box::new(stop_loop));
    let mut executor = Executor::new();
    executor.install_debug_session(driver);

    // The run input: source the program with its arguments as
    // positionals — one process, one session (design 6.3), the
    // same input the DAP run builds. A host-supplied startup
    // file (niubash#692) is sourced as the input's first unit,
    // ahead of the program line; with none, the input is
    // byte-identical to the pre-#692 form.
    let mut input = String::new();
    if let Some(startup_file) = &preset.startup_file {
        input.push_str(". ");
        input.push_str(&super::dap::shell_single_quote(startup_file));
        input.push('\n');
    }
    input.push_str(". ");
    input.push_str(&super::dap::shell_single_quote(&identity));
    for arg in &preset.args {
        input.push(' ');
        input.push_str(&super::dap::shell_single_quote(arg));
    }
    input.push('\n');
    let status = crate::script_driver::run_source(&mut executor, &input, false);

    // The session's own ending wins over the driver's raw status
    // (a `quit` unwinds with the session's exit status; a `kill`
    // with 128 + signal) — the DAP epilogue's rule.
    let mut final_status = status;
    if let Some(driver) = executor.debug_driver_mut() {
        for event in driver.session_mut().drain_events() {
            match event {
                DebugEvent::SessionExited { status } => final_status = status,
                DebugEvent::DebuggeeDied { signal } => final_status = 128 + signal,
                _ => {}
            }
        }
    }
    final_status
}

/// The controlling terminal as a command stream, when one can be
/// opened; stdin when stdin itself is a terminal; else None.
fn terminal_command_stream() -> Option<Box<dyn BufRead>> {
    #[cfg(unix)]
    {
        if let Ok(file) = std::fs::File::open("/dev/tty") {
            return Some(Box::new(BufReader::new(file)));
        }
    }
    #[cfg(windows)]
    {
        if let Ok(file) = std::fs::File::open("CONIN$") {
            return Some(Box::new(BufReader::new(file)));
        }
    }
    if std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        return Some(Box::new(BufReader::new(std::io::stdin())));
    }
    None
}

/// What an evaluation the loop asked for was for, so its outcome
/// renders in the right shape when the serve re-enters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingEval {
    /// `print`: render the produced value.
    Print,
    /// `eval` / `set …`: the side effect is the point; failures
    /// and rejections render, success is quiet (plus any output
    /// the evaluation itself produced, which the engine wrote to
    /// the debuggee's real streams already).
    Quiet,
}

/// The CLI stop loop: presentation state only (the selected
/// frame, the list size, the pending evaluation's purpose) —
/// every fact about the debuggee lives in the session.
struct CliStopLoop {
    input: Box<dyn BufRead>,
    out: Box<dyn Write>,
    /// The program's canonical identity (the entry stop carries
    /// no location; `break` with no file means this file).
    program: String,
    /// The host product word shown in the prompt (`<name>-dbg`).
    shell_name: String,
    /// The selected frame index into the stop's snapshot.
    frame: usize,
    /// `list` window size (`show`/`set listsize`).
    listsize: usize,
    /// Set when the previous serve asked for an evaluation: the
    /// re-entered serve renders its outcome before reading more
    /// commands.
    pending_eval: Option<PendingEval>,
    /// Source text cache for `list`, by file identity.
    sources: std::collections::HashMap<String, Vec<String>>,
    /// Queued command lines from `source` files (design 9.5/10):
    /// the batch driver. Lines run before the terminal stream
    /// resumes, and a nested `source` queues ahead of its
    /// sourcer's remaining lines. The queue survives across
    /// serves, so a sourced file may span several stops.
    sourced: std::collections::VecDeque<String>,
}

impl CliStopLoop {
    fn new(
        input: Box<dyn BufRead>,
        out: Box<dyn Write>,
        program: String,
        shell_name: String,
    ) -> Self {
        Self {
            input,
            out,
            program,
            shell_name,
            frame: 0,
            listsize: 10,
            pending_eval: None,
            sources: std::collections::HashMap::new(),
            sourced: std::collections::VecDeque::new(),
        }
    }

    fn line(&mut self, text: &str) {
        let _ = writeln!(self.out, "{text}");
        let _ = self.out.flush();
    }

    /// The current stop's file (engine spelling) and line, if the
    /// stop carries a location.
    fn stop_location(session: &DebugSession) -> Option<(String, u32)> {
        session
            .last_stop()
            .and_then(|stop| stop.location.as_ref())
            .map(|loc| (loc.file.clone(), loc.line))
    }

    /// Render the stop banner: reason, location, the frozen
    /// command text, and the source line when it can be read.
    fn banner(&mut self, session: &DebugSession) {
        let stop = session.last_stop().cloned().unwrap_or_else(StopInfo::entry);
        let reason = match &stop.reason {
            StopReason::Entry => "entry".to_string(),
            StopReason::Breakpoint(id) => format!("breakpoint {}", id.number()),
            StopReason::FunctionBreakpoint(id) => {
                format!("function breakpoint {}", id.number())
            }
            StopReason::Step => "step".to_string(),
            StopReason::Watchpoint(id) => format!("watchpoint {}", id.number()),
            StopReason::Pause => "pause".to_string(),
            StopReason::Exception(kind) => {
                let kind = match kind {
                    ExceptionKind::ErrTrap => "ERR trap",
                    ExceptionKind::Errexit => "errexit",
                    ExceptionKind::ParseError => "parse error",
                };
                format!("exception ({kind})")
            }
        };
        match &stop.location {
            Some(loc) => {
                let mut text = format!("Stopped ({reason}) at {}:{}", loc.file, loc.line);
                if let Some(command) = &stop.command_text {
                    text.push_str(": ");
                    text.push_str(command);
                }
                self.line(&text);
                if let Some(source) = self.source_line(&loc.file, loc.line) {
                    self.line(&format!("{} => {}", loc.line, source.trim_end()));
                }
            }
            None => {
                self.line(&format!("Stopped ({reason}) — {}", self.program));
            }
        }
    }

    fn source_line(&mut self, file: &str, line: u32) -> Option<String> {
        let lines = self.source_lines(file)?;
        lines.get(line.saturating_sub(1) as usize).cloned()
    }

    fn source_lines(&mut self, file: &str) -> Option<&Vec<String>> {
        if !self.sources.contains_key(file) {
            let text = std::fs::read_to_string(file).ok()?;
            let lines: Vec<String> = text.lines().map(str::to_string).collect();
            self.sources.insert(file.to_string(), lines);
        }
        self.sources.get(file)
    }

    /// Drain and render the session's queued events (watch
    /// banners, resolution changes, exception sites) in the
    /// shapes the DAP adapter's console uses — one vocabulary
    /// for both frontends.
    fn drain_events(&mut self, session: &mut DebugSession) {
        for event in session.drain_events() {
            match event {
                DebugEvent::WatchChanged(change) => {
                    let render = |value: &Option<String>| match value {
                        Some(text) => format!("'{text}'"),
                        None => "unset".to_string(),
                    };
                    self.line(&format!(
                        "watch: {} {} → {}",
                        change.expression,
                        render(&change.old_value),
                        render(&change.new_value)
                    ));
                }
                DebugEvent::BreakpointResolved { id, resolution } => {
                    let text = match &resolution {
                        BreakpointResolution::Verified => "verified".to_string(),
                        BreakpointResolution::Pending => "pending".to_string(),
                        BreakpointResolution::Unverified { reason } => {
                            format!("unverified ({reason})")
                        }
                    };
                    self.line(&format!("breakpoint {}: {text}", id.number()));
                }
                DebugEvent::ExceptionSite(site) => {
                    let kind = match site.kind {
                        ExceptionKind::ErrTrap => "ERR trap",
                        ExceptionKind::Errexit => "errexit",
                        ExceptionKind::ParseError => "parse error",
                    };
                    let location = site
                        .location
                        .map(|loc| format!(" at {}:{}", loc.file, loc.line))
                        .unwrap_or_default();
                    self.line(&format!(
                        "exception site: {kind} (status {}){location}",
                        site.status
                    ));
                }
                _ => {}
            }
        }
    }

    /// Render the outcome of the evaluation the previous serve
    /// asked for.
    fn render_evaluation(&mut self, session: &DebugSession, purpose: PendingEval) {
        let Some(outcome) = session.last_evaluation() else {
            self.line("evaluation produced no outcome");
            return;
        };
        match &outcome.result {
            EvaluationResult::Value(value) => {
                if purpose == PendingEval::Print {
                    self.line(&super::inspect::display_value(value));
                }
            }
            EvaluationResult::Status(status) => {
                if purpose == PendingEval::Print {
                    self.line(&format!("(status {status})"));
                }
            }
            EvaluationResult::Rejected(diag) | EvaluationResult::Failed(diag) => {
                let message = diag.message.clone();
                self.line(&message);
            }
        }
    }

    fn evaluate(&mut self, mode: PowerMode, text: String, purpose: PendingEval) -> StopLoopOutcome {
        self.pending_eval = Some(purpose);
        StopLoopOutcome::Evaluate(EvaluationRequest {
            mode,
            text,
            frame: Some(self.frame),
        })
    }

    /// End the session through the debuggee's exit path (design
    /// 9.3): the session records the exit with the debuggee's
    /// current status, and the resume the consult then attempts
    /// unwinds the run with exactly that status.
    fn quit(&mut self, session: &mut DebugSession) -> StopLoopOutcome {
        let status = session
            .inspection()
            .map(|snapshot| snapshot.dynamic.last_status)
            .unwrap_or(0);
        let _ = session.exit(status);
        StopLoopOutcome::Resume(StepArming::Continue)
    }

    /// Terminate without the exit path (design 9.3's `kill`):
    /// the same die + resume shape as the DAP `terminate`.
    fn kill(&mut self, session: &mut DebugSession) -> StopLoopOutcome {
        let _ = session.die(15);
        self.line("killed");
        StopLoopOutcome::Resume(StepArming::Continue)
    }
}

impl StopLoop for CliStopLoop {
    /// A mid-run announcement (design 5.3's condition failure
    /// report): the CLI's channel is its output stream, so the
    /// report lands at the consult that produced it, ahead of
    /// whatever the debuggee prints next.
    fn announce(&mut self, _session: &DebugSession, text: &str) {
        self.line(text);
    }

    fn serve(&mut self, session: &mut DebugSession) -> StopLoopOutcome {
        // Re-entry after an evaluation: the same stop, still
        // parked; render the outcome and keep reading commands.
        if let Some(purpose) = self.pending_eval.take() {
            self.render_evaluation(session, purpose);
            return self.command_loop(session);
        }
        self.frame = 0;
        self.drain_events(session);
        self.banner(session);
        self.command_loop(session)
    }
}

/// Split a command line into (head, rest) on the first run of
/// whitespace.
fn split_head(text: &str) -> (&str, &str) {
    let text = text.trim();
    match text.find(char::is_whitespace) {
        Some(index) => (&text[..index], text[index..].trim_start()),
        None => (text, ""),
    }
}

const HELP: &str = "\
commands (design section 10, M1):
  break [line | file:line | function] [if condition]   set a breakpoint
  tbreak …                                             one-shot breakpoint
  enable/disable/delete [id …]                         manage breakpoints
  clear [line | file:line]                             delete breakpoints at a location
  step (s) / step+ / step-                             step into / next in file / leave function
  next (n)                                             step over
  finish                                               run to the frame's return
  return [status]                                      force the frame to return
  continue (c)                                         resume
  quit (q) / kill                                      end the session (exit path / without)
  where (bt) / frame N / up / down                     the call stack
  list [line]                                          show source around a line
  print (p) <expr>                                     evaluate (implicit power)
  eval <command>                                       evaluate (explicit power)
  set args <words…> / set var <name> = <expr>          write back into the frame
  info breakpoints|locals|variables|args|functions|files|exceptions
  exceptions <filter> on|off                           exception filters (WP-15)
  show listsize / set listsize N
  tty                                                  report the command stream
  source <file>                                        run commands from a file
  help                                                 this text";

mod commands;
