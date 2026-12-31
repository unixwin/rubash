use std::path::PathBuf;

use super::super::super::syntax::{self, SyntaxView};

/// How one AST execution through the contract's executor faces
/// ([`Session::execute_ast`](super::super::Session::execute_ast) / [`Session::poll_pending_traps`](super::super::Session::poll_pending_traps),
/// rubash#4249 Phase 1) ended. The contract-shaped classification
/// of the executor's error enum, so a host routes on this value
/// and never names the engine's error type: one variant per
/// error class a host routes distinctly, everything else
/// collapsed into [`AstRunOutcome::Failed`] with the message
/// rendered exactly as the engine displays it.
///
/// The unwind variants mirror [`Flow`]'s stop classes for the
/// same reason the run routes carry them: an `exit` jump, a
/// top-level `return`, a fatal word-expansion error, a fatal
/// function-definition error, the rubash#1639 SIGINT DISCARD
/// verdict, and rubash#2810's cooperative cancellation (which
/// is deliberately NOT a signal outcome here either — no trap
/// fires and no 128+N status is synthesized).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum AstRunOutcome {
    /// The program ran to its end; `$?` is the session's last
    /// status ([`Session::set_last_status`](super::super::Session::set_last_status) already holds it).
    Completed,
    /// A top-level unwind with this status: an `exit` jump, the
    /// errexit break, or an untrapped termsig death (128 +
    /// signal). The status is settled (the engine recorded it);
    /// the host mirrors it into its own `$?` view if it keeps
    /// one.
    ExitCode(i32),
    /// A top-level `return` unwound the program with this
    /// status.
    Return(i32),
    /// A fatal word-expansion error aborted the program with
    /// this status.
    ExpansionFailure(i32),
    /// A fatal function-definition error unwound the program
    /// with this status.
    FatalFunctionError(i32),
    /// The rubash#1639 DISCARD verdict: an untrapped SIGINT
    /// killed the foreground job and the input was discarded.
    /// The host settles `$?` at 130 and prompts again; no
    /// diagnostic, no session jump.
    SigintUnwind,
    /// rubash#2810: the program ended on the session's
    /// cooperative cancellation token. Not a signal: no trap
    /// fired, no 128+N status was synthesized. The host ends
    /// the current input quietly and calls
    /// [`CancelToken::reset`](crate::api::CancelToken::reset) before the next run.
    Cancelled,
    /// The command was not found; the host prints the
    /// diagnostic (GNU's `command not found` face is the
    /// host's to render).
    CommandNotFound(String),
    /// Any other engine error, rendered as the engine displays
    /// it. `broken_pipe` marks a write to a closed pipe (the
    /// std kind, Windows ERROR_NO_DATA 232, or an engine
    /// message carrying either spelling), which hosts keep
    /// quiet.
    Failed { message: String, broken_pipe: bool },
}

impl AstRunOutcome {
    /// The classification the executor faces build: one arm per
    /// error class a host routes distinctly, everything else
    /// collapsed into [`AstRunOutcome::Failed`] with the
    /// message rendered exactly as the engine's `Display`
    /// renders it for the drivers.
    pub(in super::super) fn classify(
        result: Result<(), crate::executor::ExecuteError>,
    ) -> AstRunOutcome {
        match result {
            Ok(()) => AstRunOutcome::Completed,
            Err(crate::executor::ExecuteError::ExitCode(code)) => AstRunOutcome::ExitCode(code),
            Err(crate::executor::ExecuteError::Return(code)) => AstRunOutcome::Return(code),
            Err(crate::executor::ExecuteError::ExpansionFailure(code)) => {
                AstRunOutcome::ExpansionFailure(code)
            }
            Err(crate::executor::ExecuteError::FatalFunctionError(code)) => {
                AstRunOutcome::FatalFunctionError(code)
            }
            Err(crate::executor::ExecuteError::SigintUnwind) => AstRunOutcome::SigintUnwind,
            Err(crate::executor::ExecuteError::HostCancelled) => AstRunOutcome::Cancelled,
            Err(crate::executor::ExecuteError::CommandNotFound(command)) => {
                AstRunOutcome::CommandNotFound(command)
            }
            Err(error) => AstRunOutcome::Failed {
                broken_pipe: is_broken_pipe(&error),
                message: error.to_string(),
            },
        }
    }
}

/// A write that failed because the reader went away: the std
/// kind, Windows ERROR_NO_DATA (232), or an engine message
/// carrying either spelling (an `io::Error` whose os code was
/// folded into a wrapped rendering keeps the 232 in its text).
fn is_broken_pipe(error: &crate::executor::ExecuteError) -> bool {
    match error {
        crate::executor::ExecuteError::BrokenPipe => true,
        crate::executor::ExecuteError::IoError(error) => {
            error.kind() == std::io::ErrorKind::BrokenPipe || error.raw_os_error() == Some(232)
        }
        _ => {
            let message = error.to_string();
            message.contains("os error 232") || message.contains("管道正在被关闭")
        }
    }
}

/// What [`Session::close_with_report`](super::super::Session::close_with_report) reports (the close
/// boundary as a value, rubash#2039): the exit path's final
/// status plus the session state at the close boundary, read
/// **after** the exit path (EXIT trap, logout rules, the finish
/// machinery's stream-end duties) completed.
///
/// A host whose contract reads session state after close takes
/// it from this value instead of snapshotting before
/// [`Session::close`](super::super::Session::close) — a pre-close snapshot cannot see the
/// EXIT trap's own effects, which is the structural premise the
/// niu cwd funnel of rubash#668 tripped over. `#[non_exhaustive]`
/// so the reported state set can grow within a minor version,
/// exactly as [`RunOutcome`]'s can.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CloseReport {
    /// The final status — the same value [`Session::close`](super::super::Session::close)
    /// returns: the close-time status as the exit path resolved
    /// it. GNU trap.c:1027 `run_exit_trap()` saves the entry
    /// status into `trap_saved_exit_value` (trap.c:1036) and
    /// returns it (trap.c:1052, 1094) — a bare `exit` inside the
    /// EXIT trap keeps the saved value.
    pub status: i32,
    /// The session's working directory at the close boundary,
    /// read after the exit path ran: the same value the §5.3
    /// [`Session::cwd`](super::super::Session::cwd) face reports, at the one point a
    /// pre-close read cannot reach (the EXIT trap's own `cd` is
    /// the session's last cwd write).
    pub cwd: PathBuf,
}

/// The result of [`Session::parse`](super::super::Session::parse): the tier-B syntax view of
/// the unit (Q4: owned view types, never the internal `Ast`),
/// plus whether the source is incomplete as fed.
#[derive(Debug, Clone)]
pub struct ParsedUnit {
    pub(in super::super) syntax: SyntaxView,
    pub(in super::super) needs_more_input: bool,
}

impl ParsedUnit {
    /// The owned syntax view of the parsed unit.
    pub fn syntax(&self) -> &SyntaxView {
        &self.syntax
    }

    /// The dead-line judgment for one line of the unit's file.
    pub fn classify_line(&self, line: u32) -> syntax::LineClass {
        self.syntax.classify_line(line)
    }

    /// The definition site of a function the unit defines.
    pub fn function_site(&self, name: &str) -> Option<&syntax::FunctionSite> {
        self.syntax.function_site(name)
    }

    /// Whether the source, as fed, is incomplete (an unclosed
    /// quote, compound, or heredoc) — the host should feed more
    /// before running it.
    pub fn needs_more_input(&self) -> bool {
        self.needs_more_input
    }
}

/// One accepted interactive line, after
/// [`Session::prepare_line`](super::super::Session::prepare_line) (§8: the tier-A form of
/// `pre_process_interactive_line`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PreparedLine {
    /// Execute this text: the history expansion when expansion
    /// modified the line, otherwise the input verbatim.
    Execute(String),
    /// Do not execute the line (expansion error, or the `:p`
    /// print-only modifier). The diagnostic or the printed
    /// expansion has already gone to the error stream and the
    /// history list was fixed the way GNU records it.
    Discard,
}
