use std::path::PathBuf;

use super::super::diagnostic::Diagnostic;
use super::super::syntax::{self, SyntaxView};

/// How a run ended, as a value the host acts on (§5.2): an
/// embedding host decides whether an exit request closes the
/// session, the pane, or nothing. This replaces the exit-jump
/// flags hosts used to have to poll.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Flow {
    /// The run completed; the session continues.
    Completed,
    /// The run asked the shell to exit with this status (the
    /// `exit` builtin's jump, or a fatal function error's). The
    /// status is the same value [`RunOutcome::status`] carries.
    ExitRequested(i32),
    /// A top-level `return` unwound the run with this status.
    /// The engine's drivers fold a top-level return into the
    /// run's status, so `run()` does not produce this variant in
    /// this publication step; it is part of the contract's shape
    /// for the sourced-unit paths.
    Return(i32),
    /// Q6 arm B: the run ended in an errexit break — GNU's
    /// ERREXIT unwind (evalstring.c:387-393), kept apart from
    /// both [`Flow::Completed`] (arm A folds the break there,
    /// which is what forces hosts to re-derive it) and
    /// [`Flow::ExitRequested`] (no `exit` was requested). A host
    /// that adjudicates stops from `flow` alone now sees the
    /// break; the status is the same value
    /// [`RunOutcome::status`] carries.
    ErrexitBreak(i32),
    /// rubash#2810: the run ended on the host's cooperative
    /// cancellation token — an engine safe point observed
    /// [`crate::api::CancelToken::cancel`]. Deliberately NOT a
    /// signal outcome: no 128+N status is synthesized for it
    /// (the status is the last completed command's, whatever
    /// the run had reached), no `trap` fires for it, and the
    /// session stays alive for the next run after the host
    /// calls [`crate::api::CancelToken::reset`].
    Cancelled,
}

/// The options a single run carries (§5.2). Construct through
/// [`RunOptions::default`] and set the fields — the struct is
/// `#[non_exhaustive]` so the option set can grow within a
/// minor version.
///
/// There is deliberately no `capture` field in this step:
/// §5.4's output-sink takeover has no engine seam short of new
/// instrumentation, and an option the engine cannot honor
/// would be a fake contract. Runs inherit the session's
/// streams, as every shipped host's runs do today.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RunOptions {
    /// Diagnostic prefix / $0-ish identity of this source (the
    /// document the host is feeding from). Defaults to the
    /// session's builder `argv0` when unset.
    pub source_name: Option<String>,
    /// The document line the source's first line is (REPL hosts
    /// submit line-by-line from a larger document).
    pub line_offset: usize,
    /// Interactive-shaped run: history recording, alias gates,
    /// job notices behave as they do for an interactive reader.
    pub interactive: bool,
}

impl RunOptions {
    /// All defaults: no source name, offset 0, non-interactive.
    pub fn new() -> RunOptions {
        RunOptions::default()
    }
}

/// Where a session's process shape came from (rubash#2130): a
/// fresh invocation, or an engine respawn — this process/session
/// is a fork-shaped child (process substitution, coproc, async
/// wrapper) continuing a parent session's post-startup state.
/// GNU's forked children never run the startup chain
/// (execute_cmd.c:1576 `execute_in_subshell`); a respawn-shaped
/// session declares that here, as a construction fact, instead of
/// the transport layer guessing from inherited environment marks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum RespawnSource {
    /// A fresh invocation: the startup chain is this session's
    /// own to run.
    #[default]
    Fresh,
    /// An engine respawn continuing a parent session: the startup
    /// chain must not run (the parent already ran it, and this
    /// session inherits the post-startup state).
    EngineChild,
}

/// The session's invocation shape, declared at construction time
/// (rubash#2130). GNU decides startup behavior from the invocation
/// itself — shell.c:540-549 derives `interactive_shell` from the
/// process's own argv/tty shape and shell.c:497-503 sets
/// `login_shell` only from `-l`/`--login` or the argv[0] `-` mark —
/// and keeps both in process-local globals, never in the
/// environment. The shape is therefore a construction parameter
/// of the session, not a set of environment seeds: the builder
/// applies it to the executor's typed invocation state after the
/// environment seeds, so the structured declaration is
/// authoritative for the fields it names. The
/// `__RUBASH_INTERACTIVE` / `__RUBASH_LOGIN_SHELL` env-table
/// entries continue to exist as the state's write-through
/// projection for the faces that render them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct InvocationShape {
    /// Interactive shell (the `-i` / no-operand-tty shape).
    pub interactive: bool,
    /// Login shell (the `-l` / argv[0] `-` shape).
    pub login: bool,
    /// Whether this session is an engine respawn.
    pub respawn: RespawnSource,
}

impl InvocationShape {
    /// The plain shape: non-interactive, non-login, fresh.
    pub fn new() -> InvocationShape {
        InvocationShape::default()
    }

    /// An interactive fresh session.
    pub fn interactive() -> InvocationShape {
        InvocationShape {
            interactive: true,
            ..InvocationShape::default()
        }
    }

    /// An interactive login session (the desktop-login shape).
    pub fn login_interactive() -> InvocationShape {
        InvocationShape {
            interactive: true,
            login: true,
            ..InvocationShape::default()
        }
    }
}

/// Which top-level unwind ended a run, as the engine's driver
/// adjudicated it (unixwin/niubash#863 GAP-1). GNU's
/// parse_and_execute catches both unwind classes at its own
/// setjmp and re-raises them into the reader's top level
/// (evalstring.c:396-403, :618-619); a host driving a live
/// shell must honor both, but they are not the same class —
/// [`Flow`] folds the errexit break into
/// [`Flow::Completed`], so this decomposition is the only
/// contract surface that separates them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RunUnwind {
    /// A real `exit` jump (or a fatal function error's)
    /// ended the run; [`RunOutcome::status`] is the jump's
    /// own status. A jump riding a parse error is a reader
    /// discard, not this class (evalstring.c:585-601).
    ExitJump,
    /// The errexit break ended the run: a command failed
    /// under `set -e` outside every exemption — including a
    /// failed parse status tripping the same predicate.
    /// [`RunOutcome::status`] is the failing status.
    ErrexitBreak,
}

/// How a run was classified by the engine's drivers, as
/// values (unixwin/niubash#863 GAP-1): the classification
/// hosts used to re-derive from the executor's pendings
/// (`take_parse_error`, `take_exit_jump_pending`,
/// `take_signal_discard_pending`, `last_command_inverted`)
/// after every run. Every field is a verdict the driver
/// itself computed for this run — the session layer reports
/// them, it does not recompute them.
///
/// `#[non_exhaustive]` so the reported set can grow within a
/// minor version, exactly as [`RunOutcome`]'s can.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct RunClassification {
    /// The run's terminal unit ended on a parse error. On
    /// its own this is GNU's DISCARD class — the failing unit
    /// is dropped and the session lives (evalstring.c:585-601)
    /// — unless the errexit verdict also fired (`unwind`).
    pub parse_error: bool,
    /// A signal DISCARD was the run's terminal class: an
    /// untrapped signal death whose status the run already
    /// carries, consumed by the session at the run's end so
    /// it cannot leak into the next run's accounting.
    /// Populated by `run`/`run_line`; the stdin routes leave
    /// the mark to their callers and report `false`.
    pub signal_discard: bool,
    /// An expansion-error DISCARD was the run's terminal
    /// class (rubash#2794): a FATAL-class word-expansion
    /// error — `${var:?}` (subst.c:10416-10418), nounset
    /// unbound (subst.c:11032-11034), arithmetic nounset
    /// (expr.c:1208-1216), bad @-transform (subst.c:8949) —
    /// that the executor adjudicated an interactive DISCARD
    /// at its raise point (the error branch, not the fatal
    /// FORCE_EOF branch): the unit was dropped with status
    /// 1 and the session lives, a fate indistinguishable
    /// from an ordinary status-1 completion without this
    /// face. Noted by the executor where the adjudication
    /// is made; the session layer reports it, it does not
    /// recompute it. The fact can stand alongside
    /// `errexit_break`: the discard dropped the line, the
    /// verdict on its status ended the session. The lesser
    /// expansion classes (bad substitution and kin) carry
    /// no interactive/fatal branch in GNU and never set it.
    pub expansion_error_discard: bool,
    /// A real `exit`/FatalFunctionError jump ended the run's
    /// terminal unit (Q6 arm B: corrected by the executor's
    /// errexit-unwind mark — an errexit break no longer reads
    /// as a jump; arm A reported the raw pending here, which
    /// made a pure errexit break indistinguishable from a
    /// real exit). It can stand alongside `parse_error`, in
    /// which case the jump was a reader discard and did not
    /// count — `unwind` carries the adjudicated form.
    pub exit_jump: bool,
    /// The exit-jump pending exactly as the terminal unit
    /// armed it, before the correction `exit_jump` applies
    /// (GAP-2): either unwind class arms it — a real `exit`
    /// and an errexit break alike (evalstring.c:396-403
    /// re-raises both through the jump machinery) — so a
    /// consumer whose own rule is stated over the pending
    /// itself (the reader-batch feeder's stop rule, a
    /// PROMPT_COMMAND tail read) takes the raw fact as a
    /// value instead of polling the executor's pending by
    /// hand. `exit_jump` remains the adjudicated read; this
    /// is the carrier both reads come from. Populated on
    /// every route that populates `exit_jump`, and by
    /// [`Session::take_classification`](super::Session::take_classification)'s drain.
    pub exit_jump_raw: bool,
    /// The errexit verdict for the terminal unit: nonzero
    /// status, errexit in effect, and the `!` inversion
    /// exemption (execute_cmd.c:652-656, CMD_IGNORE_RETURN)
    /// not applying — computed once by
    /// `script_driver::errexit_break_verdict` and populated
    /// on every route (Q6 arm B; arm A's line-offset route
    /// reported `false` unconditionally). A signal discard
    /// does not preempt the verdict: a discarded unit whose
    /// status trips the verdict reports `true` (the discard
    /// abandoned the line; the verdict ends the session).
    pub errexit_break: bool,
    /// The run's last command carried the `!` inversion
    /// (the input to the execute_cmd.c:652-656 exemption).
    pub last_inverted: bool,
    /// Which unwind ended the run, if one did — the grouped
    /// driver's own decomposition of its stop bool. The
    /// reader-batch host rule is: end the session iff
    /// `unwind.is_some()`, with [`RunOutcome::status`].
    pub unwind: Option<RunUnwind>,
    /// rubash#2810: the run's terminal unit ended in a
    /// cooperative cancellation — the host's
    /// [`crate::api::CancelToken`] tripped an engine safe
    /// point. A host classification beside (never inside) the
    /// signal/errexit/jump facts: it does not read as an
    /// `unwind`, produces no 128+N status, and fired no trap.
    pub cancelled: bool,
}

/// What a run produced (§5.2).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RunOutcome {
    /// The run's final status, including 128 + signal for
    /// signal deaths.
    pub status: i32,
    pub flow: Flow,
    /// Value-form diagnostics the run produced. Parse
    /// diagnostics are produced on every run route (GAP-2):
    /// the same values are delivered to the session's
    /// diagnostic sink as they are collected. The remaining
    /// kinds stay within [`Diagnostic`]'s production
    /// boundary.
    pub diagnostics: Vec<Diagnostic>,
    /// The run's classification (GAP-1): the driver's own
    /// verdicts, including the exit-jump vs errexit-break
    /// decomposition [`Flow`] folds away.
    pub classification: RunClassification,
}

/// How one AST execution through the contract's executor faces
/// ([`Session::execute_ast`](super::Session::execute_ast) / [`Session::poll_pending_traps`](super::Session::poll_pending_traps),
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
    /// status ([`Session::set_last_status`](super::Session::set_last_status) already holds it).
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
    pub(super) fn classify(result: Result<(), crate::executor::ExecuteError>) -> AstRunOutcome {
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
        crate::executor::ExecuteError::IoError(error) => {
            error.kind() == std::io::ErrorKind::BrokenPipe || error.raw_os_error() == Some(232)
        }
        _ => {
            let message = error.to_string();
            message.contains("os error 232") || message.contains("管道正在被关闭")
        }
    }
}

/// What [`Session::close_with_report`](super::Session::close_with_report) reports (the close
/// boundary as a value, rubash#2039): the exit path's final
/// status plus the session state at the close boundary, read
/// **after** the exit path (EXIT trap, logout rules, the finish
/// machinery's stream-end duties) completed.
///
/// A host whose contract reads session state after close takes
/// it from this value instead of snapshotting before
/// [`Session::close`](super::Session::close) — a pre-close snapshot cannot see the
/// EXIT trap's own effects, which is the structural premise the
/// niu cwd funnel of rubash#668 tripped over. `#[non_exhaustive]`
/// so the reported state set can grow within a minor version,
/// exactly as [`RunOutcome`]'s can.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CloseReport {
    /// The final status — the same value [`Session::close`](super::Session::close)
    /// returns: the close-time status as the exit path resolved
    /// it. GNU trap.c:1027 `run_exit_trap()` saves the entry
    /// status into `trap_saved_exit_value` (trap.c:1036) and
    /// returns it (trap.c:1052, 1094) — a bare `exit` inside the
    /// EXIT trap keeps the saved value.
    pub status: i32,
    /// The session's working directory at the close boundary,
    /// read after the exit path ran: the same value the §5.3
    /// [`Session::cwd`](super::Session::cwd) face reports, at the one point a
    /// pre-close read cannot reach (the EXIT trap's own `cd` is
    /// the session's last cwd write).
    pub cwd: PathBuf,
}

/// The result of [`Session::parse`](super::Session::parse): the tier-B syntax view of
/// the unit (Q4: owned view types, never the internal `Ast`),
/// plus whether the source is incomplete as fed.
#[derive(Debug, Clone)]
pub struct ParsedUnit {
    pub(super) syntax: SyntaxView,
    pub(super) needs_more_input: bool,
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
/// [`Session::prepare_line`](super::Session::prepare_line) (§8: the tier-A form of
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
