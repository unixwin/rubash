//! Layer 1–2 of the Session API (API design §5.1–§5.2): the
//! [`Session`] object and its builder, the run path with its
//! outcome value, and the session-level queries (parse,
//! completeness, prompt, completion, startup sourcing, close).
//!
//! Everything here is a façade over seams the engine already
//! has — the script drivers, the executor's accessor surface,
//! the §5.3 state views. No execution semantics live in this
//! module: a state write goes through the machinery every other
//! write uses, and a run is driven by the same driver entries
//! the shipped hosts drive.

use std::cell::RefCell;
use std::collections::HashMap;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

use super::bind::{BindKindView, BindView};
use super::cancel::CancelToken;
#[cfg(windows)]
use super::capabilities::ElevationHandler;
use super::capabilities::{
    Candidate, CompletionOutcome, CompletionProvider, DiagnosticSink, ExternalCommandHandler,
    RcPolicy, SpecialCompspecKind, StartupClass, StartupContext,
};
use super::completion_attempt::CompletionAttempt;
use super::completion_view::{full_env_sorted, CompletionView};
use super::diagnostic::{Diagnostic, DiagnosticKind, ParseFailure, SessionError};
use super::events::{CommandEvent, SessionEvents};
use super::finish::Finish;
use super::interrupt::InterruptHandle;
use super::program::Program;
use super::syntax::{SyntaxView, TokenView};
use super::views::{OptionsView, StateViews, VariablesView};
use crate::executor::{BindXRunOutcome, Executor};
use crate::history::{SessionHistory, SharedHistoryProvider};
use crate::invocation::ShellInvocation;
use crate::script_driver;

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
    /// [`Session::take_classification`]'s drain.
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

/// What [`Session::close_with_report`] reports (the close
/// boundary as a value, rubash#2039): the exit path's final
/// status plus the session state at the close boundary, read
/// **after** the exit path (EXIT trap, logout rules, the finish
/// machinery's stream-end duties) completed.
///
/// A host whose contract reads session state after close takes
/// it from this value instead of snapshotting before
/// [`Session::close`] — a pre-close snapshot cannot see the
/// EXIT trap's own effects, which is the structural premise the
/// niu cwd funnel of rubash#668 tripped over. `#[non_exhaustive]`
/// so the reported state set can grow within a minor version,
/// exactly as [`RunOutcome`]'s can.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CloseReport {
    /// The final status — the same value [`Session::close`]
    /// returns: the close-time status as the exit path resolved
    /// it. GNU trap.c:1027 `run_exit_trap()` saves the entry
    /// status into `trap_saved_exit_value` (trap.c:1036) and
    /// returns it (trap.c:1052, 1094) — a bare `exit` inside the
    /// EXIT trap keeps the saved value.
    pub status: i32,
    /// The session's working directory at the close boundary,
    /// read after the exit path ran: the same value the §5.3
    /// [`Session::cwd`] face reports, at the one point a
    /// pre-close read cannot reach (the EXIT trap's own `cd` is
    /// the session's last cwd write).
    pub cwd: PathBuf,
}

/// The result of [`Session::parse`]: the tier-B syntax view of
/// the unit (Q4: owned view types, never the internal `Ast`),
/// plus whether the source is incomplete as fed.
#[derive(Debug, Clone)]
pub struct ParsedUnit {
    syntax: SyntaxView,
    needs_more_input: bool,
}

impl ParsedUnit {
    /// The owned syntax view of the parsed unit.
    pub fn syntax(&self) -> &SyntaxView {
        &self.syntax
    }

    /// The dead-line judgment for one line of the unit's file.
    pub fn classify_line(&self, line: u32) -> super::syntax::LineClass {
        self.syntax.classify_line(line)
    }

    /// The definition site of a function the unit defines.
    pub fn function_site(&self, name: &str) -> Option<&super::syntax::FunctionSite> {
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
/// [`Session::prepare_line`] (§8: the tier-A form of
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

/// A shell session: the unit a host embeds (API design §5.1).
///
/// Threading contract (Q5, decided 2026-10-25): a `Session` is
/// **single-threaded by construction** — it is `!Send` and
/// `!Sync`, and the API says so in the types instead of letting
/// hosts discover it. Hosts that need sessions on several
/// threads create one session per thread. Multiple sessions
/// per process are supported and independent, except for
/// documented process-global resources (the signal mailbox),
/// where the engine's existing arbitration applies: the first
/// session to enable kernel signal delivery owns it.
///
/// Process-global effects are opt-in (§3.3): a library session
/// is built on the engine's library-role executor; the
/// process-exit role is the builder's explicit flag.
///
/// Closing: [`Session::close`] runs the exit path (EXIT trap,
/// logout rules, the finish machinery's stream-end duties) and
/// returns the final status; [`Session::close_with_report`] is
/// the same close reporting the close-boundary state as a
/// value, for host contracts that would otherwise have to read
/// state after close (rubash#2039). Dropping a session without
/// `close` is defined: no EXIT trap runs and no session
/// finalization happens; the executor's own drop-time
/// bookkeeping (signal-mailbox unregister, and the journaled
/// restore of the session's own process-environment writes —
/// the engine's rubash#182 / G-03 semantics) is unchanged
/// engine behavior, not a session effect.
///
/// State faces (rubash#2376: one division of labor, not two
/// surfaces): the §5.3 views ([`Session::views`],
/// [`Session::variables`], [`Session::options`]) are the read/write
/// machinery for session state. The direct state faces on `Session`
/// (`cwd`, `positional`, `aliases`, `functions`, `has_function`,
/// `environment`, `environment_full`, `variable_value`,
/// `last_status`) are `&self` reads of the same engine stores, for
/// host code that holds only a shared borrow, and their few setters
/// (`set_cwd`, `set_positional`, `set_last_status`) delegate to the
/// engine's own writers. Neither door keeps state of its own, so the
/// two cannot disagree; new state needs land as views, and the
/// direct faces are not extended beyond `&self` reads.
///
/// One error channel (rubash#2376): every face that executes shell
/// code — [`Session::run`], [`Session::run_program`],
/// [`Session::poll_pending_traps`], the startup and stdin routes —
/// reports how execution ended as a [`RunOutcome`] (flow,
/// classification, diagnostics); [`SessionError`] is reserved for
/// failures of the session operation itself. No face hands a host
/// the engine's internal error variants to re-classify.
pub struct Session {
    executor: Executor,
    events: Option<Box<dyn SessionEvents>>,
    diagnostic_sink: Option<Box<dyn DiagnosticSink>>,
    completion_provider: Option<Box<dyn CompletionProvider>>,
    rc_policy: Option<Box<dyn RcPolicy>>,
    rc_override: Option<String>,
    argv0: Option<String>,
    interactive: bool,
    /// The invocation shape this session was built with
    /// (rubash#2130). The executor's typed invocation state is the
    /// live copy engine decisions read; this is the as-built
    /// record the host reads back.
    shape: InvocationShape,
    /// The invocation applied post-build through
    /// [`Session::apply_invocation_before_startup`]
    /// (niubash#863 GAP-12), retained so
    /// [`Session::finish_invocation_startup`] can run the second
    /// phase without the host holding a clone: the two-phase
    /// split (restrictions must not be live while startup files
    /// source, GNU shell.c:679-744) is a Session lifecycle, not
    /// host state. `None` until a successful apply.
    applied_invocation: Option<ShellInvocation>,
    /// Q5 made literal: whatever the executor's own auto traits
    /// do, a `Session` never becomes `Send`/`Sync` by accident.
    _single_thread: PhantomData<Rc<()>>,
}

impl Session {
    /// Start building a session (§5.1).
    pub fn builder() -> SessionBuilder {
        SessionBuilder::default()
    }

    // ----------------------------------------------------------
    // Execution (§5.2)
    // ----------------------------------------------------------

    /// Run source text and report the outcome as a value.
    ///
    /// The run is driven by the engine's sanctioned driver
    /// entries, routed the way the shipped hosts route: an
    /// unclosed/heredoc batch takes the line-offset source
    /// route; an interactive run, or one whose text uses
    /// history or live aliases, takes the grouped history
    /// driver; anything else takes the line-offset source
    /// route. Parse→transform→execute is **not** part of this
    /// contract: `run` takes source text (the design's §5.2
    /// shape), and a host that must rewrite between parse and
    /// execute has no tier-A seam — the recorded API gap of
    /// the consumption audit (§3.2), unchanged by this
    /// publication.
    pub fn run(&mut self, source: &str, options: &RunOptions) -> Result<RunOutcome, SessionError> {
        let source_name = options.source_name.clone().or_else(|| self.argv0.clone());
        let event = CommandEvent {
            text: source.to_string(),
            source_name: source_name.clone(),
            line_offset: options.line_offset,
        };
        let observed = self.begin_observed_run(&event);

        // GAP-2: the run's parse diagnostics are captured as
        // values from here on; both routes below drain the
        // capture into the outcome (and the diagnostic sink).
        self.executor.arm_run_diagnostics();
        let posix = self.posix_mode();
        let unclosed = crate::lexer::has_unclosed_input_syntax_posix(source, posix)
            || script_driver::heredoc_delimiter_unclosed_quote(source).is_some();
        // rubash#3605 class B (Session::run): the live flag is the
        // whole admission — the same answer run_command_string_with_init
        // computes as `alias_live_at_start` (main.rs). GNU's reader is
        // incremental (evalstring.c parse_and_execute) and the alias
        // gate is consulted on every token (parse.y:5759), so
        // expand_aliases-on at reader start — a non-interactive posix
        // shell (shell.c:1853 init_noninteractive: expand_aliases =
        // posixly_correct) or `-O expand_aliases` — needs the grouped
        // driver even with an EMPTY alias table: `alias for=echo` on
        // line 1 must sit in the table when `al for` is read on line 2.
        // Requiring a non-empty table sent that shape to the
        // whole-source route, whose word-level alias fallback expands
        // reserved words without parse.y:5751-5769's posix ordering —
        // `niu -o posix -c 'alias for=echo\nal for f in v\ndo ...'`
        // printed `f in v` + a syntax error where GNU runs the loop.
        let alias_live = self.executor.alias_expansion_enabled();
        let (status, flow, mut classification, diagnostics) = if !unclosed
            && (options.interactive
                || script_driver::script_uses_history(source)
                || script_driver::script_uses_aliases(source, alias_live)
                // rubash#2773: a submission that may toggle `set -v`
                // mid-read needs the grouped reader's per-line read
                // point (flags.c:284; parse.y:2712) — the whole-source
                // route below can only sample the entry state.
                || script_driver::script_may_toggle_verbose(source))
        {
            let (status, _unwound, facts) =
                script_driver::run_script_with_history_at_line_offset_classified(
                    &mut self.executor,
                    source,
                    options.line_offset,
                    None,
                );
            // Q6 arm B: the flow is a pure map of the driver's
            // adjudicated stop — no Session-layer re-derivation
            // (arm A re-read the errexit predicate here, with a
            // documented boundary bug: a real nonzero `exit`
            // under armed errexit resolved to the errexit arm
            // and folded to Completed). The driver's stop bool
            // (`_unwound`) is the same fact as `facts.stop` and
            // is no longer consulted separately.
            let flow = match facts.stop {
                Some(script_driver::GroupedRunStop::ExitJump) => Flow::ExitRequested(status),
                Some(script_driver::GroupedRunStop::ErrexitBreak) => Flow::ErrexitBreak(status),
                // rubash#2810: cooperative cancellation reports its
                // own flow — not folded into Completed, and not an
                // unwind class (the token is not a script-visible
                // event, so `unwind` stays None for it).
                Some(script_driver::GroupedRunStop::Cancelled) => Flow::Cancelled,
                None => Flow::Completed,
            };
            let classification = RunClassification {
                parse_error: facts.parse_error,
                signal_discard: facts.signal_discard,
                expansion_error_discard: facts.expansion_error_discard,
                exit_jump: facts.exit_jump,
                exit_jump_raw: facts.exit_jump_raw,
                errexit_break: facts.errexit_stop,
                last_inverted: facts.last_inverted,
                unwind: match facts.stop {
                    Some(script_driver::GroupedRunStop::ExitJump) => Some(RunUnwind::ExitJump),
                    Some(script_driver::GroupedRunStop::ErrexitBreak) => {
                        Some(RunUnwind::ErrexitBreak)
                    }
                    Some(script_driver::GroupedRunStop::Cancelled) | None => None,
                },
                cancelled: facts.cancelled,
            };
            let diagnostics = self.drain_run_diagnostics(source_name.as_deref());
            (status, flow, classification, diagnostics)
        } else {
            // rubash#2860: the driver's last parameter is its
            // DIAGNOSTIC TEXT — the input the parse's offending-line
            // echo reads (GNU parse.y:6814 print_offending_line,
            // called from report_syntax_error at parse.y:6833,
            // echoes the verbatim line of the shell's INPUT, never
            // the input's name). This call used to pass the source
            // NAME there, so a run whose options (or the session's
            // argv0 seed) named its source echoed the name itself
            // for a one-line input (`` `bash' `` for `echo a;;`) and
            // a space-joined token reconstruction for a later line —
            // while unnamed runs fell back to the input text and
            // echoed verbatim. The name keeps its own jobs (the
            // diagnostic values' source_name, the event record);
            // the parse receives the input text explicitly.
            //
            // rubash#2773: this route likewise reads the whole
            // submission as one unit before anything in it executes
            // (the parse_and_execute model), so its lines are echoed
            // at this read boundary when verbose is on (flags.c:284
            // echo_input_at_read = verbose_flag; parse.y:2712 prints
            // shell_input_line as read). The grouped route above gets
            // the same answer from its per-line read point.
            script_driver::echo_verbose_input_lines(&self.executor, source);
            let status = script_driver::run_source_with_line_offset(
                &mut self.executor,
                source,
                options.interactive,
                options.line_offset,
                None,
                Some(source),
            );
            let outcome = self.outcome_after_driver(status, source_name.as_deref());
            (
                outcome.status,
                outcome.flow,
                outcome.classification,
                outcome.diagnostics,
            )
        };
        // A signal DISCARD the run ended on is the run's own
        // bookkeeping (its status already reflects it); consume
        // it so it cannot leak into the next run's accounting —
        // and record it on the outcome's classification (GAP-1),
        // the value hosts used to take from the executor by hand.
        // Q6 arm B: the routes now surface the discard through
        // the classification itself; combine with (never
        // overwrite by) any mark the Session layer still owns.
        classification.signal_discard =
            classification.signal_discard || self.executor.take_signal_discard_pending();
        self.finish_observed_run(&event, observed, status, flow);
        Ok(RunOutcome {
            status,
            flow,
            diagnostics,
            classification,
        })
    }

    /// Run a parsed [`Program`] and report the outcome as a value
    /// (rubash#2376: the parsed-unit route on the contract's one error
    /// channel).
    ///
    /// The program's tree is executed as one reader unit — GNU's
    /// reader executes each parsed unit the same way
    /// (eval.c:61 `reader_loop` → eval.c:183 `execute_command`) — and the
    /// unit's result is settled by the source driver's own catch
    /// (`script_driver::settle_unit_result`), so the outcome carries
    /// the same verdicts a [`Session::run`] reports: an `exit` or
    /// errexit unwind as [`Flow::ExitRequested`] /
    /// [`Flow::ErrexitBreak`], an interactive untrapped SIGINT as a
    /// [`RunClassification::signal_discard`] with the session alive, a
    /// cooperative cancel as [`Flow::Cancelled`], and parse
    /// diagnostics from reached error nodes as values. The host never
    /// matches the engine's error variants; the `Err` arm is reserved
    /// for session-level failure, exactly as for [`Session::run`].
    ///
    /// What this route deliberately does not do: it never re-reads
    /// the program as text, so the reader-level text facets of
    /// [`Session::run`] — history expansion, the alias-aware grouped
    /// reader, verbose echo — do not apply (a parsed unit is past the
    /// point where GNU applies them). `options.source_name`, when set,
    /// overrides the program's own source name for the run's
    /// diagnostics; `options.interactive` shapes the settle exactly as
    /// it shapes [`Session::run`]'s line route. The settled status is
    /// `$?` afterwards. The session's event observer sees the run as
    /// one command whose text is [`Program::source_text`] (empty for a
    /// tier-C tree).
    pub fn run_program(
        &mut self,
        program: &Program,
        options: &RunOptions,
    ) -> Result<RunOutcome, SessionError> {
        let source_name = options
            .source_name
            .clone()
            .or_else(|| program.source_name().map(str::to_string))
            .or_else(|| self.argv0.clone());
        let event = CommandEvent {
            text: program.source_text().unwrap_or_default().to_string(),
            source_name: source_name.clone(),
            line_offset: options.line_offset,
        };
        let observed = self.begin_observed_run(&event);
        self.executor.arm_run_diagnostics();
        let status = script_driver::run_parsed_unit(
            &mut self.executor,
            program.ast(),
            program.source_text(),
            options.line_offset,
            options.interactive,
        );
        self.executor.set_last_exit_code(status);
        let mut outcome = self.outcome_after_driver(status, source_name.as_deref());
        // The end-of-unit consumption `run` performs: a signal
        // DISCARD the unit ended on is this unit's bookkeeping and
        // must not leak into the next unit's accounting (taken
        // unconditionally, then folded).
        let pending_discard = self.executor.take_signal_discard_pending();
        outcome.classification.signal_discard =
            outcome.classification.signal_discard || pending_discard;
        self.finish_observed_run(&event, observed, outcome.status, outcome.flow);
        Ok(outcome)
    }

    /// The interactive-shaped sugar of §5.2: history-expand one
    /// accepted line and, unless the expansion discards it, run
    /// it as an interactive submission.
    pub fn run_line(&mut self, line: &str) -> Result<RunOutcome, SessionError> {
        match self.prepare_line(line) {
            PreparedLine::Discard => Ok(RunOutcome {
                status: self.executor.last_exit_code(),
                flow: Flow::Completed,
                diagnostics: Vec::new(),
                // A history-expansion discard: nothing ran, so
                // no run classification was adjudicated.
                classification: RunClassification::default(),
            }),
            PreparedLine::Execute(text) => self.run(
                &text,
                &RunOptions {
                    source_name: None,
                    line_offset: 0,
                    interactive: true,
                },
            ),
        }
    }

    /// Drive the session from the process's standard input
    /// (the non-interactive stdin driver both binaries use).
    pub fn run_stdin(&mut self) -> Result<RunOutcome, SessionError> {
        self.executor.arm_run_diagnostics();
        let status = script_driver::run_stdin_script(&mut self.executor);
        let source_name = self.argv0.clone();
        Ok(self.outcome_after_driver(status, source_name.as_deref()))
    }

    /// Drive the session interactively from a piped standard
    /// input (the `run_interactive_stdin` route, with its
    /// interactive-history preparation). Marks the session
    /// interactive for [`Session::close`]'s finish duties.
    pub fn run_interactive_stdin(&mut self) -> Result<RunOutcome, SessionError> {
        script_driver::prepare_interactive_history(&mut self.executor);
        self.interactive = true;
        self.executor.arm_run_diagnostics();
        let status = script_driver::run_interactive_stdin(&mut self.executor);
        let source_name = self.argv0.clone();
        Ok(self.outcome_after_driver(status, source_name.as_deref()))
    }

    /// History-expand one interactive line before execution
    /// (§8's tier-A form of `pre_process_interactive_line`).
    pub fn prepare_line(&mut self, line: &str) -> PreparedLine {
        match script_driver::pre_process_interactive_line(&mut self.executor, line) {
            script_driver::InteractiveExpansion::Execute(text) => PreparedLine::Execute(text),
            script_driver::InteractiveExpansion::Discard => PreparedLine::Discard,
        }
    }

    /// Whether `source`, as fed, needs more input before it
    /// can run (§6.5: the `stdin_source_needs_more*` family as
    /// a session query, in the session's posix mode).
    pub fn needs_more_input(&self, source: &str) -> bool {
        script_driver::stdin_source_needs_more_posix(source, self.posix_mode())
    }

    /// The token view of `text` (GAP-9): the lexer projected
    /// onto caller-fed text — absolute byte spans, kinds,
    /// dequoted values, folded command positions and roles, and
    /// synthesized comment spans — for line-editor consumers
    /// (highlighting, completion). Recorded difference from the
    /// GAP-3/4 views: the input is the caller's text, not session
    /// state; tokenization derives in the session's posix mode,
    /// exactly as [`Session::parse`] derives. A plain `&self`
    /// read: no completion attempt is opened for it.
    pub fn token_view(&self, text: &str) -> TokenView {
        TokenView::project(text, self.posix_mode())
    }

    /// Parse source without executing it (§5.2): the returned
    /// unit is the tier-B syntax surface (Q4), not the internal
    /// `Ast`. A source carrying a syntax error fails with the
    /// first error as a [`Diagnostic`] value, which is also
    /// delivered to the session's diagnostic sink.
    pub fn parse(
        &mut self,
        source: &str,
        source_name: Option<&str>,
    ) -> Result<ParsedUnit, ParseFailure> {
        let ast = self.parse_checked(source, source_name)?;
        Ok(ParsedUnit {
            syntax: SyntaxView::from_ast(source_name.unwrap_or(""), &ast),
            needs_more_input: script_driver::stdin_source_needs_more(source),
        })
    }

    /// Parse source into a runnable [`Program`] (rubash#2376): the
    /// same parse as [`Session::parse`] — the session's posix mode,
    /// the first syntax error failing the parse as a [`Diagnostic`]
    /// value that also reaches the diagnostic sink — keeping the
    /// parsed unit so [`Session::run_program`] can execute it without
    /// re-reading the text. The program's read face is the same
    /// tier-B [`SyntaxView`] ([`Program::syntax`]).
    ///
    /// A source with a syntax error does not produce a program, even
    /// when commands before the error are complete: executing the
    /// complete prefix of a broken input is the reader's behavior
    /// (GNU parse_and_execute runs each unit it reads before the
    /// failing one), and [`Session::run`] is the face that reads.
    pub fn parse_program(
        &mut self,
        source: &str,
        source_name: Option<&str>,
    ) -> Result<Program, ParseFailure> {
        let ast = self.parse_checked(source, source_name)?;
        Ok(Program::parsed(ast, source_name, source))
    }

    /// Read-only word expansion (§5.2's expansion helper, in
    /// the shape the engine's own read-only entry has — the
    /// same entry `$BASH_ENV` expansion uses): the expanded
    /// text of one word against live session state. Expansions
    /// whose semantics mutate state are not this entry's
    /// contract; run them.
    pub fn expand_word(&self, word: &str) -> String {
        self.executor.expand_word(word)
    }

    /// The expansion tail of GNU `shell-expand-line` (bashline.c:2982)
    /// after the host's history/alias legs: expand the line's words,
    /// field-split unquoted results on IFS, and rejoin with single
    /// spaces (`expand_word` + `string_list`). No filename globbing —
    /// GNU does not glob word/string expansion. The quoted form of a
    /// variable keeps its spacing; the unquoted form splits.
    pub fn expand_shell_words(&self, line: &str) -> String {
        self.executor.expand_shell_words(line)
    }

    /// Expand a prompt template and deliver the result through
    /// the event observer's prompt channel (§5.4: prompts are
    /// produced here and rendered by the host, never
    /// interleaved into the output stream).
    pub fn expand_prompt(&mut self, template: &str) -> String {
        let prompt = self.executor.expand_prompt_string_mut(template);
        if let Some(events) = self.events.as_mut() {
            events.prompt_ready(&prompt);
        }
        prompt
    }

    /// Run the session's `PROMPT_COMMAND` through the engine's
    /// prompt-command semantics; the command's status when one
    /// ran.
    pub fn run_prompt_command(&mut self) -> Option<i32> {
        self.executor.execute_prompt_command()
    }

    /// Drain the executor's classification pendings as one
    /// value (unixwin/niubash#863 GAP-1), for the session
    /// operations that return no [`RunOutcome`] — above all
    /// [`Session::run_prompt_command`], whose text runner
    /// re-arms the exit jump (rubash#433) for the reader to
    /// honor, and which hosts used to poll through the
    /// executor's `take_exit_jump_pending` by hand.
    ///
    /// This is the raw flag set exactly as the executor holds
    /// it — the same takes, lifted onto the contract; nothing
    /// is adjudicated here. `errexit_break` and `unwind` are
    /// driver verdicts and are only populated on
    /// [`RunOutcome::classification`]; a drain reports them
    /// unset.
    pub fn take_classification(&mut self) -> RunClassification {
        // Q6 arm B: the drained jump read gets the same
        // correction as the outcome routes (an errexit unwind
        // is not a jump). This drain stays a raw fact read —
        // it adjudicates no unwind (the caller's own context
        // owns the tail it drains), as in arm A.
        let exit_jump_raw = self.executor.take_exit_jump_pending();
        let errexit_unwind = self.executor.take_errexit_unwind_armed();
        RunClassification {
            parse_error: self.executor.take_parse_error(),
            signal_discard: self.executor.take_signal_discard_pending(),
            expansion_error_discard: self.executor.take_unit_expansion_error_discard(),
            exit_jump: exit_jump_raw && !errexit_unwind,
            exit_jump_raw,
            errexit_break: false,
            last_inverted: self.executor.last_command_inverted(),
            unwind: None,
            cancelled: self.executor.take_unit_cancelled(),
        }
    }

    // ----------------------------------------------------------
    // Key bindings (niubash#863 GAP-3)
    // ----------------------------------------------------------

    /// The key-binding registry as one owned snapshot
    /// (unixwin/niubash#863 GAP-3): the registry's generation,
    /// editing mode and readline variable table, plus every
    /// registered entry with its canonical bytes (the engine's
    /// own keyseq translation), written form, kind, resolved
    /// keymap and GNU dump line.
    ///
    /// This is the tier-A form of the reads hosts used to make
    /// through the tier-C executor seam (`bind_registry_snapshot`
    /// / `bind_registry_generation` / `bind_editing_mode` /
    /// `bind_readline_variable`) and then re-decode by hand. A
    /// pure read: the view is captured from the registry itself
    /// and taking it mutates nothing — the generation it reports
    /// is the generation it leaves behind.
    pub fn bind_view(&self) -> BindView {
        let registry = self.executor.bind_registry();
        let view = BindView::capture(&registry.borrow());
        view
    }

    /// Register one key binding through the contract
    /// (unixwin/niubash#863 GAP-13): the tier-A form of the write
    /// hosts used to make by constructing the engine's internal
    /// `BindEntry` and calling the tier-C
    /// `Executor::register_bind_entry` seam. The engine converts the
    /// view kind to its internal kind and constructs the entry
    /// itself, so the host never names `shell::bind_registry` on
    /// this path; the registration lands in the same
    /// `BindRegistry::register` sink the `bind` builtin writes
    /// through — one pool, two doors.
    ///
    /// Semantics, verbatim from the sink
    /// (src/shell/bind_registry.rs): a `None` keymap resolves to
    /// the registry's current keymap at registration time (a stored
    /// entry always names one concrete map); registering a sequence
    /// clears its `bind -r` tombstone in that keymap; a sequence
    /// already present is replaced in place; every call bumps the
    /// generation by one, including a same-value re-register. This
    /// is an unbounded runtime verb, not a startup phase: the host
    /// drains its plugin macros through it on every REPL
    /// iteration, interleaved with the user's own `bind` commands.
    pub fn register_binding(&mut self, keyseq: &str, kind: BindKindView, keymap: Option<&str>) {
        let kind = match kind {
            BindKindView::Execute { command } => {
                crate::shell::bind_registry::BindKind::Execute { command }
            }
            BindKindView::Function { name } => {
                crate::shell::bind_registry::BindKind::Function { name }
            }
            BindKindView::Macro { text } => crate::shell::bind_registry::BindKind::Macro { text },
            BindKindView::Keymap { name } => crate::shell::bind_registry::BindKind::Keymap { name },
        };
        self.executor
            .register_bind_entry(crate::shell::bind_registry::BindEntry {
                keyseq: keyseq.to_string(),
                kind,
                keymap: keymap.map(str::to_string),
            });
    }

    /// Trigger the once-per-process inputrc read
    /// (unixwin/niubash#863 GAP-13): the tier-A form of
    /// `Executor::initialize_readline` (bashline.c:451). The engine
    /// reads `$INPUTRC`, else `~/.inputrc`, once per process,
    /// applying the file's variables and bindings into the
    /// registry; the call is idempotent by the engine's flag — a
    /// second call is a no-op and does not re-read the file
    /// (re-reading is the separate `bind -f` route) — and a
    /// missing or unreadable file is silent.
    ///
    /// Call ordering is the CALLER's duty, and this face does not
    /// enforce it: the inputrc read must land after the rc files
    /// (rc `bind` commands run first, the inputrc overrides them —
    /// bashline.c:451's order) and before the host's first registry
    /// snapshot, which is what makes the file's variables and
    /// bindings visible to the mirrored keymaps.
    pub fn initialize_readline(&mut self) {
        self.executor.initialize_readline();
    }

    /// Whether `name` is one of the eight keymap names GNU accepts
    /// (unixwin/niubash#863 GAP-13; bind.def:37-40). A plain
    /// membership test against `KEYMAP_NAMES`: the `[keymap]` rule
    /// parser validates a name before any entry exists, so no
    /// registry capture is needed to answer it — and no alias
    /// folding is done here (folding belongs to the register path
    /// inside the engine).
    pub fn is_known_keymap(&self, name: &str) -> bool {
        crate::shell::bind_registry::KEYMAP_NAMES.contains(&name)
    }

    /// Run a `bind -x` command on behalf of the host's line editor
    /// (rubash#4249 Phase 1: the tier-A form of the tier-C
    /// `Executor::run_bind_x_command`, named for the GNU function it
    /// ports — bashline.c:4593 `bash_execute_unix_command`).
    ///
    /// The protocol is GNU's, unchanged: `READLINE_LINE` is bound to
    /// `line` and `READLINE_POINT` / `READLINE_MARK` to the
    /// CHARACTER offsets `point` / `mark`, all exported for the
    /// command's duration (bashline.c:4653-4673); the command runs
    /// through the parse-and-execute path without entering history
    /// (bashline.c:4683, SEVAL_NOHIST); the variables are read back —
    /// the line when it differs, the offsets clamped to the new
    /// line's length (bashline.c:2808, 4559) — and unbound again
    /// (bashline.c:4573). The returned [`BindXRunOutcome`] carries the
    /// read-back values, the command's status, and the engine's
    /// `interrupted` verdict (an untrapped SIGINT discarded the
    /// command — the host discards the edit and settles `$?` per its
    /// own contract).
    pub fn execute_unix_command(
        &mut self,
        command: &str,
        line: &str,
        point: usize,
        mark: usize,
    ) -> BindXRunOutcome {
        self.executor.run_bind_x_command(command, line, point, mark)
    }

    // ----------------------------------------------------------
    // Completion (§6.2)
    // ----------------------------------------------------------

    /// Candidates for `line` with the cursor at byte `cursor`:
    /// the engine's programmable completion, with the injected
    /// [`CompletionProvider`]'s candidates merged after (a text
    /// the engine already produced is not duplicated).
    pub fn complete(&mut self, line: &str, cursor: usize) -> Vec<Candidate> {
        self.complete_detailed(line, cursor).candidates
    }

    /// [`Session::complete`] with the attempt's insertion/display
    /// policy (rubash#2573): the governing compspec's `-o` policy
    /// options (nospace / noquote / filenames / fullquote / nosort,
    /// including `compopt` mutations the completion function made)
    /// reach the host as a [`CompletionPolicy`] — the
    /// pcomp_set_readline_variables faces — instead of being dropped
    /// at the engine boundary. Provider candidates merge exactly as
    /// in `complete`; the policy describes the ENGINE's attempt (the
    /// provider has no compspec), so a host applying it to provider
    /// candidates too is making its own choice.
    /// Each candidate carries the engine-side kind its generator
    /// knew (niubash#863 GAP-11): dedup-by-text keeps the
    /// ENGINE's candidate — and its mark — over a provider's
    /// same-text one, and a provider candidate keeps whatever
    /// kind the provider set (the engine never re-marks it).
    pub fn complete_detailed(&mut self, line: &str, cursor: usize) -> CompletionOutcome {
        let (mut candidates, policy) = self.executor.complete_line_detailed(line, cursor);
        if let Some(provider) = self.completion_provider.as_mut() {
            for candidate in provider.candidates(line, cursor) {
                if !candidates.iter().any(|known| known.text == candidate.text) {
                    candidates.push(candidate);
                }
            }
        }
        CompletionOutcome { candidates, policy }
    }

    /// Whether a compspec is registered for `command`.
    ///
    /// For positions the command name cannot name — the `-E` empty
    /// line (no command) and the `-I` initial word (the command
    /// being completed) — see [`Session::has_compspec_at`], which
    /// asks the engine about the position itself.
    pub fn has_compspec(&self, command: &str) -> bool {
        self.executor.has_compspec(command)
    }

    /// Whether the special compspec of one class is registered —
    /// the selective form of [`Session::has_compspec`]
    /// (rubash#2738): the name form ORs the command's own
    /// registration and all three special slots (`-D` / `-E` /
    /// `-I`) together, so a host routing gate cannot open for
    /// exactly the class that governs a position. This answers for
    /// a single slot ([`SpecialCompspecKind`]), a pure registration
    /// query like the name form; whether a spec governs a concrete
    /// `(line, cursor)` is [`Session::has_compspec_at`]'s answer.
    pub fn has_special_compspec(&self, kind: SpecialCompspecKind) -> bool {
        self.executor.has_special_compspec(kind)
    }

    /// Whether a compspec governs completion at `(line, cursor)` —
    /// the position-aware form of [`Session::has_compspec`]
    /// (rubash#2856, B5-11): the engine answers with the same split
    /// the generation path uses (`split_for_completion` +
    /// `resolve_compspec`), so the host's routing gate and the
    /// engine's candidates cannot disagree. True exactly when a
    /// compspec resolves for the position — the `-E`/`-D` empty-line
    /// arm, the `-I` initial-word arm, or the command's own spec
    /// (else `-D`) on an argument word. With `progcomp` off no
    /// compspec governs, matching the generation path.
    pub fn has_compspec_at(&self, line: &str, cursor: usize) -> bool {
        self.executor.has_compspec_at(line, cursor)
    }

    /// The number of background jobs the host prompt segment reports
    /// (rubash#2859, GAP queue): table entries with `background == true`
    /// and state in {Running, Stopped} after the `cleanup_dead_jobs`
    /// liveness pass — exactly the set bare `jobs` lists (GNU
    /// builtins/jobs.def:83 `list_all_jobs`, jobs.c:2254-2257). A
    /// ^Z-stopped foreground job counts (the stop path flips it to
    /// `background = true`); process-substitution children are not
    /// table entries and never count; a completed job never counts.
    /// `&mut self` because the read runs the cleanup pass, mirroring
    /// the listing path. `JobCandidate` stays engine-internal (Q-D).
    pub fn background_job_count(&mut self) -> usize {
        self.executor.background_job_count()
    }

    /// Open one completion attempt as an explicit object
    /// (unixwin/niubash#863 GAP-7): the contract replacement
    /// for the host's thread-local shell lend. The host opens
    /// a guard per attempt from the `&mut Session` it holds,
    /// drives the attempt's execution faces through the guard,
    /// and reads live state through the guard's [`Session`]
    /// lend for the attempt's duration. Nested attempts are
    /// repeated calls on the same guard; a second guard
    /// cannot exist while this one lives, so the aliasing
    /// hazard the thread-local's reentrancy flag papered over
    /// is a compile error instead of a dark face at runtime.
    pub fn begin_completion_attempt(&mut self) -> CompletionAttempt<'_> {
        CompletionAttempt::new(self)
    }

    /// Open one session finish as an explicit object
    /// (unixwin/niubash#863 GAP-8): the contract replacement
    /// for the host's hand-composed finish funnels and its
    /// tier-C trap-step seam reads. The host opens a guard per
    /// finish from the `&mut Session` it holds, with the
    /// route's pending status as a value (the value
    /// [`Session::close`] used to make the host inject through
    /// [`Session::set_last_status`] first), and drives the
    /// finish's coarse steps through the guard — the EXIT trap
    /// step, the post-trap cwd read, the stream-end duties
    /// with the history step gated per route — interleaving
    /// its own duties between them. The session is NOT
    /// consumed: routes that cannot consume it (the
    /// interactive REPL, whose session lives in a shared cell)
    /// finish through the same guard the consuming
    /// [`Session::close`] / [`Session::close_with_report`] are
    /// re-based on. Steps are once-only and the guard reports
    /// the finish boundary as values on its outcome.
    pub fn begin_finish(&mut self, status: i32) -> Finish<'_> {
        Finish::new(crate::script_driver::FinishPass::new(
            &mut self.executor,
            status,
            self.interactive,
        ))
    }

    /// GNU `pathexp.c:442 shell_glob_filename` over one pattern, for the
    /// readline glob-completion entry point (`bashline.c:4053`
    /// `glob_complete_word` → `bash_glob_completion_internal`). The
    /// executor's pathname expansion supplies the matches, so every glob
    /// option and `GLOBIGNORE` behaves exactly as it does for a command
    /// word. No match (including `failglob`) is an empty list.
    pub fn glob_filename(&self, pattern: &str) -> Vec<String> {
        self.executor.glob_filename(pattern)
    }

    /// One capture of everything a completer reads
    /// (unixwin/niubash#863 GAP-4): the session cwd, the whole
    /// variable table in the executor snapshot's own rendering
    /// — attribute pseudo-entries included — with a content
    /// fingerprint, the function names, and the open fd
    /// numbers, as a [`CompletionView`].
    ///
    /// This is the tier-A form of the reads hosts used to make
    /// through the tier-C executor seam (`env_vars_snapshot` /
    /// `functions_snapshot` / `open_fds` / `session_cwd`) and
    /// then mirror into a snapshot struct of their own,
    /// re-synchronized after every line. A pure read through
    /// `&self`: the view is captured from the executor's own
    /// snapshot functions and taking it mutates nothing.
    pub fn completion_view(&self) -> CompletionView {
        CompletionView::capture(&self.executor)
    }

    // ----------------------------------------------------------
    // Path resolution (§5.2; niubash#863 GAP-5)
    // ----------------------------------------------------------

    /// Resolve a shell-visible path in this session's
    /// namespace (niubash#863 GAP-5): the tier-A form of the
    /// read hosts used to make through the tier-C seam
    /// (`executor().resolve_shell_path(...)`) — the
    /// completer's `/tmp` answer, the GAP-4 view's deliberate
    /// omission, is this face's first consumer. A pure read
    /// through `&self`: the resolution is the executor's own,
    /// fed the session's environment, and the ruled path
    /// contract does not move (bare `/` is the payload root;
    /// the drive spellings are as the engine resolves them).
    pub fn resolve_shell_path(&self, path: &str) -> PathBuf {
        self.executor.resolve_shell_path(path)
    }

    /// Resolve a shell-visible path against an explicit
    /// environment map (niubash#863 GAP-5): the associated
    /// form, for host layers that hold an environment
    /// snapshot but do not own the session (process-plugin
    /// working-directory setup is the recorded case). The
    /// same-source twin of
    /// `Executor::resolve_shell_path_from_env`: both
    /// delegate to the one resolver in `executor::path`, so
    /// the contract and the tier-C form cannot disagree
    /// about a spelling.
    pub fn resolve_shell_path_from_env(path: &str, env_vars: &HashMap<String, String>) -> PathBuf {
        Executor::resolve_shell_path_from_env(path, env_vars)
    }

    /// Resolve one shell PATH entry into the native
    /// directories a child process should receive
    /// (niubash#863 GAP-5): the associated form of
    /// `Executor::resolve_shell_path_process_entries_from_env`,
    /// delegating to the same `executor::path` function —
    /// logical command directories resolve to their real
    /// backing directory below the configured shell root.
    pub fn resolve_shell_path_process_entries_from_env(
        path: &str,
        env_vars: &HashMap<String, String>,
    ) -> Vec<PathBuf> {
        Executor::resolve_shell_path_process_entries_from_env(path, env_vars)
    }

    /// The display-domain form of a path (niubash#863
    /// GAP-5): the spelling `$PWD`, script identities and
    /// dirname compositions share, as one owned String. The
    /// tier-A form of the module function hosts used to call
    /// directly at `rubash::executor::shell_pwd_display_path`;
    /// a pure function of the spelling, no session state.
    pub fn shell_pwd_display_path(path: &str) -> String {
        crate::executor::shell_pwd_display_path(path)
    }

    /// Search `$PATH` for a script operand the way the shell's own
    /// invocation does (rubash#4249 Phase 1: the tier-A form of the
    /// tier-C `Executor::find_script_on_path`, named for the GNU
    /// function it ports). GNU shell.c:1587-1601 (`open_shell_script`):
    /// a script filename that is not found as given and carries no
    /// path separator is searched in `$PATH` with `find_path_file`
    /// (findcmd.c:258) before the shell gives up. The search reads
    /// this session's `PATH`; the result is the anchored path to open,
    /// or `None` when no `PATH` element holds the name.
    pub fn find_path_file(&self, name: &str) -> Option<PathBuf> {
        self.executor.find_script_on_path(name)
    }

    // ----------------------------------------------------------
    // Functions (§5.2 / §5.3)
    // ----------------------------------------------------------

    /// Call a session function by name with arguments; the
    /// function's exit status.
    pub fn call_function<I, S>(&mut self, name: &str, args: I) -> Result<i32, SessionError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.executor
            .call_function(name, args)
            .map_err(|error| SessionError::from_execute_error(&error))
    }

    /// Call a session function by name with arguments, with a
    /// set of temporary variable bindings applied for the
    /// call's duration (the env channel §8's mapping row covers
    /// for this pair of faces, rubash#2001).
    ///
    /// Each named variable is bound to the given value while
    /// the function runs and restored to its previous state
    /// when the call returns — its old value, or unset if it
    /// was unset — whatever the function itself did to it in
    /// the meantime; the function's other effects on session
    /// state persist, exactly as with [`Session::call_function`].
    /// A name bound to the empty string is set-but-empty for
    /// the call (`${name+x}` expands to `x`), distinct from a
    /// name the channel does not mention, which the call
    /// leaves untouched. This is the shape a host's
    /// completion / widget callbacks use to hand the function
    /// its input variables (niubash's compdef injection of
    /// `NIU_COMP_WORDS` / `NIU_COMP_CWORD`) on the contract
    /// surface itself, without the tier-C seam.
    pub fn call_function_with_env<I, S, E, K, V>(
        &mut self,
        name: &str,
        args: I,
        temporary_env: E,
    ) -> Result<i32, SessionError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
        E: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        self.executor
            .call_function_with_env(name, args, temporary_env)
            .map_err(|error| SessionError::from_execute_error(&error))
    }

    // ----------------------------------------------------------
    // Cancellation and signals (§6.4)
    // ----------------------------------------------------------

    /// Cooperative cancellation without signals (rubash#2810):
    /// the session's cancellation token, cloned for the host's
    /// write end. The token is the session's own (installed at
    /// build, or supplied through
    /// [`SessionBuilder::cancel_token`]); clones it returns are
    /// the same token, freely `Send`able — the engine polls it at
    /// execution safe points while a run executes on this
    /// session's thread.
    ///
    /// [`CancelToken::cancel`] ends the CURRENT run at the next
    /// safe point with [`Flow::Cancelled`] /
    /// [`RunClassification::cancelled`]; it is not a signal — no
    /// `trap` fires, no 128+N status is synthesized — and it is
    /// not [`Session::interrupt`], which queues a real SIGINT
    /// through the delivery machinery. The session keeps its
    /// state (variables, functions, cwd); after the run returns,
    /// call [`CancelToken::reset`] before the next run.
    pub fn cancellation_token(&self) -> CancelToken {
        self.executor
            .cancel_token()
            .expect("session executors always carry a cancellation token")
    }

    /// Queue SIGINT for this process through the engine's delivery
    /// machinery — the call a host's console/Ctrl+C path makes while
    /// a run executes. A host whose interrupt source runs on another
    /// thread (a console control handler, a UI thread) holds the
    /// `Send + Sync` [`Session::interrupt_handle`] instead; the
    /// delivery and its adjudication are the same.
    ///
    /// Adjudication is the engine's own, and it is GNU's: the
    /// boundary poll of a run in progress dispatches **trapped**
    /// signals to their actions; an interactive session routes
    /// SIGINT through its handler pin (rubash#1662), where an
    /// untrapped delivery unwinds the current input as a
    /// DISCARD and the run ends with status 130 while the
    /// session continues. An untrapped fatal signal in a
    /// non-interactive session is adjudicated by kernel
    /// disposition, never by this queue — a queued copy is
    /// dropped as stale, because its kernel form is what ends
    /// the process. The delivery queue is process-level, so the
    /// injecting call may sit on a peer session. A signal queued
    /// while no run is in progress waits for the next boundary:
    /// the next run's, or [`Session::poll_pending_traps`], which
    /// services it without running a command.
    pub fn interrupt(&mut self) {
        self.executor.interrupt();
    }

    /// Parity with an external signal: queue `sig` through the
    /// same delivery machinery as a `kill` to the shell's own
    /// pid, under the adjudication [`Session::interrupt`]
    /// documents — traps dispatch at command boundaries, and
    /// signal deaths that the queue does adjudicate surface in
    /// [`RunOutcome::status`] as 128 + signal.
    pub fn inject_signal(&mut self, sig: i32) {
        self.executor.inject_signal(sig);
    }

    /// The cross-thread signal-injection handle (rubash#4249 Phase 1,
    /// niubash#1121): a cloneable `Send + Sync` [`InterruptHandle`]
    /// whose `interrupt()` / `inject_signal()` deliver through the same
    /// process-level queue as [`Session::interrupt`] /
    /// [`Session::inject_signal`], callable from any thread while this
    /// session's thread runs or idles. Unlike [`CancelToken`], what the
    /// handle delivers is a signal: a trapped INT runs its trap, an
    /// interactive untrapped INT discards the current input with
    /// status 130. Deliveries are serviced on the session's thread —
    /// at the next boundary of a run in progress, or by
    /// [`Session::poll_pending_traps`] while the session is idle.
    pub fn interrupt_handle(&self) -> InterruptHandle {
        InterruptHandle::new()
    }

    /// Service every signal delivery pending for this session while no
    /// command runs, and report the verdict as a value (rubash#4249
    /// Phase 1; niubash#1121's replacement for the host-built empty
    /// `Ast` run through the tier-C seam). #4249 names the operation
    /// both `poll_pending_traps` and `dispatch_pending_signals`; it is
    /// one engine operation, published under the consumer's name.
    ///
    /// GNU: when a signal interrupts the interactive reader's read(2),
    /// readline's event hook runs `bash_event_hook` (bashline.c:4973),
    /// which ends in `check_signals_and_traps` (bashline.c:5018 →
    /// trap.c:679): `check_signals` (trap.c:670 — QUIT, the interrupt
    /// and terminating-signal verdicts) and `run_pending_traps`
    /// (trap.c:328 — the trapped actions). The engine performs both in
    /// one pass at a command boundary, and this face runs exactly one
    /// such boundary with nothing executing: no command runs, nothing
    /// is recorded in history, no DEBUG trap or event-observer command
    /// fires. The host calls it after a delivery it knows about (a
    /// prompt Ctrl+C it delivered through [`Session::interrupt_handle`],
    /// a hangup doorbell) or whenever it wants idle deliveries serviced
    /// promptly; with nothing pending it changes nothing and reports
    /// [`Flow::Completed`] with the current `$?`.
    ///
    /// The verdicts are the boundary's own, settled by the source
    /// driver's unit catch exactly as a run's are — no host
    /// re-derivation from engine error variants:
    ///
    /// - a trapped delivery runs its action (the action observes the
    ///   current `$?`, which is restored after it — `run_pending_traps`
    ///   saves it at trap.c:367 and restores it at trap.c:539),
    ///   [`Flow::Completed`];
    /// - an ignored delivery is dropped, [`Flow::Completed`];
    /// - an interactive session's untrapped SIGINT is the DISCARD
    ///   class: `$?` becomes 130, [`RunClassification::signal_discard`]
    ///   is set, and the session continues ([`Flow::Completed`]);
    /// - a trap action that runs `exit`, and an untrapped terminating
    ///   signal the engine adjudicates as the shell's death (rubash
    ///   #2233/#2346 — the death mark then rides to the finish funnel),
    ///   end in [`Flow::ExitRequested`] with the exit status; a trap
    ///   action whose own command trips `set -e` ends in
    ///   [`Flow::ErrexitBreak`] (a verdict the engine marked on the way
    ///   out — never one derived from `$?`, since no command of the
    ///   host's ran here);
    /// - a cooperative cancel still set on the session's
    ///   [`CancelToken`] reports [`Flow::Cancelled`].
    ///
    /// The settled status is `$?` afterwards. Status policy beyond the
    /// engine's verdict (a host that settles `$?` for a prompt
    /// interrupt) stays the host's, applied around this call.
    pub fn poll_pending_traps(&mut self) -> RunOutcome {
        self.executor.arm_run_diagnostics();
        let result = self.executor.dispatch_idle_signal_boundary();
        let status =
            script_driver::settle_unit_result(&mut self.executor, result, self.interactive);
        self.executor.set_last_exit_code(status);
        let outcome = self.outcome_after_idle_boundary(status);
        // No command ran, so the observer sees no before/after pair —
        // but an exit the boundary adjudicated is still an exit
        // request, reported exactly as a run reports one.
        if let (Flow::ExitRequested(status), Some(events)) = (outcome.flow, self.events.as_mut()) {
            events.exit_requested(status);
        }
        outcome
    }

    /// The signal the engine adjudicated as this shell's death and
    /// whose finish is still owed, if any (rubash#4249 Phase 1: the
    /// tier-A form of the tier-C `Executor::hangup_death_pending`,
    /// generalized to every terminating signal). GNU's
    /// `terminating_signal` (sig.c `termsig_handler`): an untrapped
    /// terminating signal caught by a shell that owes an EXIT trap,
    /// or an interactive shell's SIGHUP, is not a DISCARD — the
    /// session must run its finish (EXIT trap, then death by the
    /// signal) rather than prompt again (rubash#2233/#2346). A pure
    /// read: the finish funnel is the mark's sole consumer. The mark
    /// exists only where the engine adjudicates kernel signal deaths
    /// (Unix); elsewhere this is always `None`. A host's
    /// "hangup death pending" check is
    /// `terminating_signal() == Some(SIGHUP)`.
    pub fn terminating_signal(&self) -> Option<i32> {
        self.executor.termsig_death_pending()
    }

    // ----------------------------------------------------------
    // Streams and terminal (§5.4)
    // ----------------------------------------------------------

    /// Bind the process's standard input as this session's
    /// input source (the formal form of the executor's
    /// process-stdin inheritance; also settable at build time).
    pub fn inherit_process_stdin(&mut self) {
        self.executor.inherit_process_stdin();
    }

    /// Fetch the script reader's next command line when the session's
    /// fd 0 has been retargeted (rubash#4249 Phase 1: the tier-A form
    /// of the tier-C `Executor::script_fd0_line`, named for the GNU
    /// structure it serves). GNU input.c binds the script reader to fd
    /// 0 (`bash_input`), so a permanent `exec 0<file` (redir.c
    /// do_redirections under REDIR_PERSIST, via builtins/exec.def)
    /// moves the reader onto the new input — later commands come from
    /// the redirected file.
    ///
    /// Returns `None` while fd 0 still designates the process's real
    /// standard input (the host reads it itself, byte-wise, so no
    /// prefetch steals bytes from children that inherit fd 0);
    /// `Some(n)` after appending a buffered line of `n` bytes to
    /// `output`; and `Some(0)` at end of input — a closed or
    /// unreadable fd 0 included (`exec 0<&-` retires the stream).
    pub fn read_bash_input_line(&mut self, output: &mut String) -> Option<usize> {
        self.executor.script_fd0_line(output)
    }

    /// Tell the session the terminal size changed: `LINES` /
    /// `COLUMNS` rebind to the given dimensions.
    pub fn notify_terminal_size(&mut self, columns: i32, rows: i32) {
        script_driver::bind_terminal_size(&mut self.executor, rows, columns);
    }

    // ----------------------------------------------------------
    // State views (§5.3)
    // ----------------------------------------------------------

    /// All of the §5.3 state views over this session.
    pub fn views(&mut self) -> StateViews<'_> {
        self.executor.state_views()
    }

    /// The variables view: get / set / export / unset /
    /// attributes, with array access through typed cells.
    pub fn variables(&mut self) -> VariablesView<'_> {
        self.executor.variables_view()
    }

    /// The options view: `set -o` and `shopt` options by name,
    /// plus the flag-only shell options (`restricted`), with
    /// validity checked and reported.
    pub fn options(&mut self) -> OptionsView<'_> {
        self.executor.options_view()
    }

    /// What children will inherit: the exported scalar
    /// variables with their values, sorted by name.
    pub fn environment(&self) -> Vec<(String, String)> {
        self.executor.view_environment()
    }

    /// The whole variable table, not just the exported subset
    /// (niubash#863 GAP-6): every variable with its value, plus
    /// the attribute pseudo-entries the executor's snapshot
    /// materializes, presented sorted by name. The `&self`
    /// form of the full-table read hosts used to make through
    /// the tier-C seam (`executor().env_vars_snapshot()` —
    /// the process-PATH synchronization reads the table as
    /// conversion context, exported or not). One source with
    /// [`CompletionView`]'s `env` component — the shared
    /// rendering in `completion_view::full_env_sorted` over
    /// the executor's own snapshot — so this face, the
    /// completion capture and the snapshot itself can never
    /// disagree about the table.
    pub fn environment_full(&self) -> Vec<(String, String)> {
        full_env_sorted(&self.executor)
    }

    /// The stored value of one variable (niubash#863 GAP-6):
    /// the `&self` form of the raw table read hosts made
    /// through the tier-C seam (`executor().get_env(name)`),
    /// for the `&self` host methods (prompt, title and mode
    /// probes) that cannot take the `&mut` variables view.
    /// This is the table's stored string, deliberately NOT
    /// the `$name` expansion read: dynamic getters, nameref
    /// resolution and the typed-cell layer are
    /// [`VariablesView::resolved_value`]'s semantics, and the
    /// two reads differ exactly there (the GAP-6 consumer
    /// pins record both readings per shape).
    pub fn variable_value(&self, name: &str) -> Option<String> {
        self.executor.get_env(name).map(str::to_string)
    }

    /// The session's current working directory.
    /// The invocation shape this session was built with
    /// (rubash#2130), as declared through
    /// [`SessionBuilder::invocation_shape`] /
    /// [`SessionBuilder::login_shell`] /
    /// [`SessionBuilder::interactive`].
    pub fn invocation_shape(&self) -> InvocationShape {
        self.shape
    }

    /// The invocation shape as currently APPLIED to this session
    /// (niubash#863 GAP-12): the executor's typed invocation
    /// state — interactive/login as applied, including
    /// `enter_interactive` and mark corrections — read back as
    /// a value. This is the live read;
    /// [`Session::invocation_shape`] is the build-time
    /// declaration, and the two can disagree: a post-build apply
    /// (or a mark correction) moves the live facts without
    /// touching the declared record. The read consults the typed
    /// state only, never the exported `__RUBASH_*` carriers
    /// (rubash#2129: a respawned child must not adopt a parent's
    /// login shape from an inherited carrier). `respawn` is the
    /// construction fact carried from the declared shape — it is
    /// not an applied fact and never changes post-build.
    pub fn applied_invocation_shape(&self) -> InvocationShape {
        InvocationShape {
            interactive: self.executor.invocation_interactive(),
            login: self.executor.invocation_login(),
            respawn: self.shape.respawn,
        }
    }

    /// The retained invocation's explicit shopt flag for `name`,
    /// if any (niubash#863 GAP-12 follow-up, rubash#2848): the
    /// last `-O`/`+O` entry for that flag in the invocation
    /// applied through
    /// [`Session::apply_invocation_before_startup`], or `None`
    /// when the invocation said nothing about it — and `None`
    /// also when no invocation was applied. The host needs the
    /// explicit-vs-silent distinction the shape read cannot
    /// carry: `enter_interactive` arms `expand_aliases` for an
    /// interactive session unless the invocation explicitly
    /// turned it off (`+O expand_aliases -i` must win over the
    /// interactive default — GNU: silent + `-i` leaves it on,
    /// `+O expand_aliases -i` turns it off, `-O expand_aliases
    /// -i` turns it on). Last entry wins, matching the argv walk
    /// (shell.c:931-958); the option store cannot carry
    /// explicit-vs-silent in one bit, so the retained invocation
    /// is the only place this fact lives.
    pub fn applied_invocation_shopt_flag(&self, name: &str) -> Option<bool> {
        self.applied_invocation.as_ref().and_then(|invocation| {
            invocation
                .shopt_flags
                .iter()
                .rev()
                .find(|(candidate, _)| candidate == name)
                .map(|(_, enabled)| *enabled)
        })
    }

    /// Apply a parsed [`ShellInvocation`] to this live session,
    /// before startup files run (niubash#863 GAP-12): the tier-A
    /// form of the host's `apply_invocation_before_startup` —
    /// the apply face GAP-7 deferred, paired here with its read
    /// face [`Session::applied_invocation_shape`]. The body is
    /// `ShellInvocation::apply_to_executor_before_startup` plus
    /// the hop the host used to write by hand: when the
    /// invocation is interactive, the typed interactive flag is
    /// armed through `set_invocation_shape` — the apply body
    /// itself arms `expand_aliases` for interactive and
    /// `mark_login_shell` for login, but never the typed
    /// interactive flag, so without this step the applied shape
    /// would lie. Apply is the single writer
    /// of the applied shape.
    ///
    /// The invocation is retained by the Session, so
    /// [`Session::finish_invocation_startup`] can run the second
    /// phase without the host holding a clone (the host's
    /// `startup_invocation` field deletes once the host adopts
    /// the retained-invocation reads — `applied_invocation_shape`
    /// plus `applied_invocation_shopt_flag` (rubash#2848) — not
    /// by this face alone). A failed apply retains nothing: the
    /// session is left as the partial apply left it, and finish
    /// is a no-op until a successful apply.
    pub fn apply_invocation_before_startup(
        &mut self,
        invocation: &ShellInvocation,
    ) -> Result<(), String> {
        invocation.apply_to_executor_before_startup(&mut self.executor)?;
        if invocation.interactive {
            self.executor.set_invocation_shape(true, invocation.login);
        }
        self.applied_invocation = Some(invocation.clone());
        Ok(())
    }

    /// Activate the retained invocation's restrictions after
    /// startup files have run (niubash#863 GAP-12): the second
    /// phase of [`Session::apply_invocation_before_startup`].
    /// Restrictions must not be live while startup files source
    /// (GNU shell.c:679-744), so this call belongs after the
    /// host's startup chain. A no-op when no invocation was
    /// applied (nothing retained to activate), and idempotent:
    /// a second call re-applies the same restriction.
    pub fn finish_invocation_startup(&mut self) {
        if let Some(invocation) = &self.applied_invocation {
            invocation.finish_startup(&mut self.executor);
        }
    }

    /// Remove a name from the session's environment table with
    /// restore-grade semantics (niubash#863 GAP-12): a pure lift
    /// of `Executor::remove_env`. The env-table entry is removed,
    /// the typed invocation flags are cleared when the name is a
    /// shape carrier (`__RUBASH_INTERACTIVE` /
    /// `__RUBASH_LOGIN_SHELL`), the removal is journaled so the
    /// session's Drop restores the birth value, and the typed
    /// shell-variable cell is left as-is. This is NOT the
    /// `unset` builtin's leaf ([`VariablesView::unset`]): that
    /// leaf refuses readonly names, drops the typed cell, and
    /// neither clears shape flags nor journals — the side-by-side
    /// differential is pinned in the GAP-12 consumer pins.
    pub fn remove_env(&mut self, name: &str) {
        self.executor.remove_env(name);
    }

    /// Mark this session a login shell through the login funnel
    /// (niubash#863 GAP-12): a pure lift of
    /// `Executor::mark_login_shell` — the carrier and the
    /// `login_shell` shopt are written together, so they can
    /// never split. The companion of the apply face for routes
    /// whose parse never reaches a `ShellInvocation` (the legacy
    /// `-c -l` route): the route classification itself stays
    /// host knowledge; this face only does the marking.
    pub fn mark_login_shell(&mut self) {
        self.executor.mark_login_shell();
    }

    pub fn cwd(&self) -> &Path {
        self.executor.session_cwd()
    }

    /// Move the session's working directory through the `cd`
    /// machinery; false when the move failed, with the session
    /// left where it was.
    pub fn set_cwd(&mut self, path: &Path) -> bool {
        self.executor.state_views().set_cwd(path)
    }

    /// The session's positional parameters (`$@` as a list).
    pub fn positional(&self) -> Vec<String> {
        self.executor.positional_params()
    }

    /// Replace the positional parameters. Hosts pass RAW data:
    /// the engine entry-encodes each value into the storage domain
    /// at this boundary (rubash#3105), so callers must not
    /// pre-encode. (The shell's own `set --` path hands the shared
    /// setter cooked words and does not pass through here.)
    pub fn set_positional(&mut self, args: Vec<String>) {
        self.executor.set_positional_params(
            args.iter()
                .map(|value| crate::executor::substitution_metadata::entry_encode_value_text(value))
                .collect(),
        );
    }

    /// Alias snapshot: (name, value) pairs, sorted by name.
    pub fn aliases(&self) -> Vec<(String, String)> {
        let mut aliases: Vec<(String, String)> =
            self.executor.aliases_snapshot().into_iter().collect();
        aliases.sort();
        aliases
    }

    /// Function names currently defined, sorted.
    pub fn functions(&self) -> Vec<String> {
        self.executor.functions_snapshot()
    }

    /// Whether a shell function is currently defined, by name
    /// (unixwin/niubash#863 GAP-4b): the `&self` form of the
    /// probe hosts used to make through the tier-C seam
    /// (`executor().has_function(name)`), the only other
    /// contract form being `StateViews::has_function` behind
    /// `views()`'s `&mut self`. Same source either way: the
    /// executor's own function-table lookup.
    pub fn has_function(&self, name: &str) -> bool {
        self.executor.has_function(name)
    }

    /// `$?`, named plainly.
    pub fn last_status(&self) -> i32 {
        self.executor.last_exit_code()
    }

    /// Set `$?`.
    pub fn set_last_status(&mut self, status: i32) {
        self.executor.set_last_exit_code(status);
    }

    // ----------------------------------------------------------
    // Session history (the list, distinct from the provider)
    // ----------------------------------------------------------

    /// The session history list's entries, oldest first, when
    /// a list is installed.
    pub fn history_entries(&self) -> Option<Vec<String>> {
        self.executor
            .get_session_history()
            .map(|history| history.borrow().entries.clone())
    }

    /// Install the host's [`HistoryProvider`] after build
    /// (niubash#863 GAP-10): the tier-A form of the executor
    /// setter the interactive single-stream discipline used
    /// to reach through the tier-C seam. The provider becomes
    /// the session's history list — the history builtin and
    /// history expansion read it in preference to the
    /// engine's own list (the provider precedence in
    /// `execute_history`).
    ///
    /// The face mirrors the setter exactly: replace-always
    /// and unguarded — installing a second provider replaces
    /// the first, and command-substitution executors cloned
    /// before the call keep the handle they cloned with.
    /// Install-once discipline (a host installs at most once,
    /// at interactive entry, so script routes of the same
    /// construction stay provider-free) is the host's guard
    /// to keep, not a rule of this face. The build-time
    /// spelling is [`SessionBuilder::history_provider`].
    pub fn set_history_provider(&mut self, provider: SharedHistoryProvider) {
        self.executor.set_history_provider(provider);
    }

    /// Install a session history list holding `entries`
    /// (oldest first), replacing any list the session has.
    pub fn set_history_entries(&mut self, entries: Vec<String>) {
        let mut history = SessionHistory::new();
        history.timestamps = vec![String::new(); entries.len()];
        history.entries = entries;
        self.executor
            .set_session_history(Some(Rc::new(RefCell::new(history))));
    }

    // ----------------------------------------------------------
    // Startup files (the RcPolicy face, §5.5 / §6.6)
    // ----------------------------------------------------------

    /// Source one startup-file class, in order, with the
    /// engine's startup-file semantics: the file list comes
    /// from the injected [`RcPolicy`], or — without one — from
    /// the engine's own invocation lists (the login chain is
    /// empty on Windows, exactly as the shipped binary's is;
    /// the rc chain runs on every platform; the env file is
    /// `$BASH_ENV` resolved). A parse error aborts only its
    /// file; an `exit` in a file ends the chain and is
    /// reported as the outcome's [`Flow::ExitRequested`].
    pub fn source_startup_files(
        &mut self,
        class: StartupClass,
    ) -> Result<RunOutcome, SessionError> {
        // rubash#2130: a session constructed as an engine respawn
        // inherits its parent's post-startup state and runs no
        // startup chain — the API form of the CLI respawn door in
        // main.rs's run_startup_files (execute_cmd.c:1576: a
        // forked subshell never re-sources). The declared shape
        // decides, not an inherited environment mark.
        if self.shape.respawn == RespawnSource::EngineChild {
            return Ok(RunOutcome {
                status: self.executor.last_exit_code(),
                flow: Flow::Completed,
                diagnostics: Vec::new(),
                classification: RunClassification::default(),
            });
        }
        let files = self.startup_files_for(class);
        let mut status = self.executor.last_exit_code();
        // GAP-2: the chain's parse diagnostics accumulate as
        // values across the files, each stamped with its own
        // file's name at its per-file drain.
        self.executor.arm_run_diagnostics();
        let mut diagnostics: Vec<Diagnostic> = Vec::new();
        for file in &files {
            status = self.source_one_startup_file(&file.to_string_lossy())?;
            diagnostics.extend(self.drain_run_diagnostics(Some(&file.to_string_lossy())));
            // GAP-1: decompose the file's raw jump with the
            // executor's errexit-unwind record, exactly as the
            // run routes do — a startup file whose last command
            // fails under an errexit it armed itself ends the
            // chain in an errexit break, not an exit jump (the
            // raw read mislabeled that kind; Q6 arm B
            // approximation (iv), resolved). The armed record
            // is drained either way so it cannot leak into the
            // next file's accounting.
            let exit_jump_raw = self.executor.take_exit_jump_pending();
            let errexit_unwind = self.executor.take_errexit_unwind_armed();
            // rubash#2810: a file cancelled by the host ends the
            // chain in the cancelled flow, ahead of every script-side
            // unwind below (the host asked for the run to stop).
            if self.executor.take_unit_cancelled() {
                return Ok(RunOutcome {
                    status,
                    flow: Flow::Cancelled,
                    diagnostics,
                    classification: RunClassification {
                        last_inverted: self.executor.last_command_inverted(),
                        cancelled: true,
                        ..RunClassification::default()
                    },
                });
            }
            if exit_jump_raw && errexit_unwind {
                return Ok(RunOutcome {
                    status,
                    flow: Flow::ErrexitBreak(status),
                    diagnostics,
                    classification: RunClassification {
                        parse_error: false,
                        signal_discard: false,
                        expansion_error_discard: false,
                        exit_jump: false,
                        exit_jump_raw,
                        errexit_break: true,
                        last_inverted: self.executor.last_command_inverted(),
                        unwind: Some(RunUnwind::ErrexitBreak),
                        cancelled: false,
                    },
                });
            }
            if exit_jump_raw {
                return Ok(RunOutcome {
                    status,
                    flow: Flow::ExitRequested(status),
                    diagnostics,
                    // The chain's own adjudication, recorded as
                    // it is made: the file's jump stood and ends
                    // the chain (per-file parse errors were
                    // consumed as discards inside
                    // source_one_startup_file and are not this
                    // outcome's terminal class).
                    classification: RunClassification {
                        parse_error: false,
                        signal_discard: false,
                        expansion_error_discard: false,
                        exit_jump: true,
                        exit_jump_raw,
                        errexit_break: false,
                        last_inverted: self.executor.last_command_inverted(),
                        unwind: Some(RunUnwind::ExitJump),
                        cancelled: false,
                    },
                });
            }
        }
        Ok(RunOutcome {
            status,
            flow: Flow::Completed,
            diagnostics,
            classification: RunClassification::default(),
        })
    }

    // ----------------------------------------------------------
    // Close (§5.1)
    // ----------------------------------------------------------

    /// Close the session and report the close boundary as a
    /// value (rubash#2039): run the exit path — EXIT trap,
    /// logout rules, and the finish machinery's stream-end
    /// duties (session history write, end-of-stream job
    /// notification flush, persistent process-substitution
    /// close — the duties whose absence in a host was the
    /// consumption audit's data-loss finding) — then return the
    /// final status plus the close-boundary state as a
    /// [`CloseReport`], read after the exit path ran. Consumes
    /// the session, exactly as [`Session::close`] does. This is
    /// the face for host contracts that read session state
    /// after close: a pre-close snapshot cannot see the EXIT
    /// trap's own effects (the rubash#668 cwd funnel's
    /// structural premise).
    pub fn close_with_report(mut self) -> CloseReport {
        let status = self.executor.last_exit_code();
        // GAP-8 (niubash#863): the consuming close is the
        // finish guard's one-call pass with the history gate
        // at its default — the same implementation the
        // decomposed host routes drive step by step, so the
        // close boundary cannot drift from the contract face.
        let outcome = {
            let mut finish = self.begin_finish(status);
            finish.finish_all()
        };
        CloseReport {
            status: outcome.status,
            cwd: outcome.final_cwd,
        }
    }

    /// Close the session: run the exit path — EXIT trap,
    /// logout rules, and the finish machinery's stream-end
    /// duties (session history write, end-of-stream job
    /// notification flush, persistent process-substitution
    /// close — the duties whose absence in a host was the
    /// consumption audit's data-loss finding) — and return
    /// the final status. Consumes the session. Hosts that also
    /// need session state after close use
    /// [`Session::close_with_report`] (rubash#2039) instead of
    /// snapshotting before this call.
    pub fn close(self) -> i32 {
        self.close_with_report().status
    }

    // ----------------------------------------------------------
    // Tier-C internals access (NOT part of the tier-A contract)
    // ----------------------------------------------------------

    /// The session's executor, read-only: a **tier-C** seam,
    /// recorded in the API ledger (`docs/api-ledger.md`) and
    /// explicitly outside the tier-A contract's stability
    /// promise. It exists for the faces the contract does not
    /// cover, each recorded in the ledger with its reason: the
    /// tier-C bind registry behind the host's gated bind
    /// surface, and the parse→transform→execute routes of the
    /// consumption audit's §3.2 gap (the contract takes source
    /// text only). (The post-build history-provider install
    /// the interactive single-stream discipline requires was
    /// the third recorded reason; it is a contract face since
    /// GAP-10 — [`Session::set_history_provider`] is its
    /// install home, and the seam no longer carries it.)
    /// Hosts must prefer the contract faces (the run methods,
    /// the §5.3 views, the capability traits) wherever one
    /// exists; this seam is the recorded remainder, and its
    /// consumer set is expected to shrink, never grow, as the
    /// contract's coverage grows.
    pub fn executor(&self) -> &Executor {
        &self.executor
    }

    /// The mutable form of [`Session::executor`]: the same
    /// tier-C seam, for the recorded faces that must drive or
    /// configure the executor directly.
    pub fn executor_mut(&mut self) -> &mut Executor {
        &mut self.executor
    }

    // ----------------------------------------------------------
    // Internals
    // ----------------------------------------------------------

    fn posix_mode(&self) -> bool {
        self.executor.view_option_enabled("posix").unwrap_or(false)
    }

    /// The one parse [`Session::parse`] and [`Session::parse_program`]
    /// share: the session's posix mode, and the first syntax error as
    /// a [`ParseFailure`] (delivered to the diagnostic sink).
    fn parse_checked(
        &mut self,
        source: &str,
        source_name: Option<&str>,
    ) -> Result<crate::parser::Ast, ParseFailure> {
        let tokens = crate::lexer::tokenize_with_initial_posix(source, self.posix_mode());
        let ast = crate::parser::parse(&tokens);
        if let Some(node) = ast
            .commands
            .iter()
            .find_map(script_driver::first_parse_error_node)
        {
            let diagnostic = diagnostic_from_error_node(&node, source_name);
            if let Some(sink) = self.diagnostic_sink.as_mut() {
                sink.diagnostic(&diagnostic);
            }
            return Err(ParseFailure::Syntax(diagnostic));
        }
        Ok(ast)
    }

    /// The observer's captures before a run (cwd and exported
    /// environment, taken only when an observer is installed), then
    /// the `before_command` notification — shared by [`Session::run`]
    /// and [`Session::run_program`] so both routes report identically.
    fn begin_observed_run(&mut self, event: &CommandEvent) -> ObservedRun {
        let observing = self.events.is_some();
        let cwd_before = if observing {
            Some(self.executor.state_cwd_owned())
        } else {
            None
        };
        let env_before = if observing {
            Some(self.executor.view_environment())
        } else {
            None
        };
        if let Some(events) = self.events.as_mut() {
            events.before_command(event);
        }
        ObservedRun {
            cwd_before,
            env_before,
            started: Instant::now(),
        }
    }

    /// The observer's notifications after a run: `after_command`, the
    /// cwd and exported-environment diffs against the captures, and
    /// `exit_requested` for an exit flow.
    fn finish_observed_run(
        &mut self,
        event: &CommandEvent,
        observed: ObservedRun,
        status: i32,
        flow: Flow,
    ) {
        let elapsed = observed.started.elapsed();
        if let Some(events) = self.events.as_mut() {
            events.after_command(event, status, elapsed);
            if let Some(before) = observed.cwd_before {
                let now = self.executor.state_cwd_owned();
                if now != before {
                    events.cwd_changed(&now);
                }
            }
            if let Some(before) = observed.env_before {
                let now = self.executor.view_environment();
                let before_map: HashMap<&str, &str> = before
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.as_str()))
                    .collect();
                let now_map: HashMap<&str, &str> = now
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.as_str()))
                    .collect();
                for (name, value) in &now {
                    if before_map.get(name.as_str()) != Some(&value.as_str()) {
                        events.exported_variable_changed(name, Some(value));
                    }
                }
                for (name, _) in &before {
                    if !now_map.contains_key(name.as_str()) {
                        events.exported_variable_changed(name, None);
                    }
                }
            }
            if let Flow::ExitRequested(status) = flow {
                events.exit_requested(status);
            }
        }
    }

    /// The outcome of [`Session::poll_pending_traps`]: the unit
    /// bookkeeping the shared settle recorded, read exactly as
    /// [`Session::outcome_after_driver`] reads it, with one deliberate
    /// difference — no status-derived errexit verdict. GNU's `-e`
    /// decision is made per failed command inside
    /// execute_command_internal (execute_cmd.c:624); the idle boundary
    /// executes no command of the host's, so a nonzero `$?` sitting
    /// there (a prompt interrupt's 130, an exempt `! true`) is never a
    /// break. The only errexit break this boundary can report is one a
    /// trap action's own command marked on its way out.
    fn outcome_after_idle_boundary(&mut self, status: i32) -> RunOutcome {
        let parse_error = self.executor.take_parse_error();
        let exit_jump_raw = self.executor.take_exit_jump_pending();
        let errexit_unwind = self.executor.take_errexit_unwind_armed();
        let exit_jump = exit_jump_raw && !errexit_unwind;
        // Both takes run unconditionally (no short-circuit): each
        // record is this boundary's bookkeeping and must not outlive it.
        let unit_discard = self.executor.take_unit_signal_discard();
        let pending_discard = self.executor.take_signal_discard_pending();
        let signal_discard = unit_discard || pending_discard;
        let expansion_error_discard = self.executor.take_unit_expansion_error_discard();
        let cancelled = self.executor.take_unit_cancelled();
        let errexit_break = exit_jump_raw && errexit_unwind;
        let unwind = if exit_jump && !parse_error {
            Some(RunUnwind::ExitJump)
        } else if errexit_break {
            Some(RunUnwind::ErrexitBreak)
        } else {
            None
        };
        let flow = if cancelled {
            Flow::Cancelled
        } else {
            match unwind {
                Some(RunUnwind::ExitJump) => Flow::ExitRequested(status),
                Some(RunUnwind::ErrexitBreak) => Flow::ErrexitBreak(status),
                None => Flow::Completed,
            }
        };
        RunOutcome {
            status,
            flow,
            diagnostics: self.drain_run_diagnostics(None),
            classification: RunClassification {
                parse_error,
                signal_discard,
                expansion_error_discard,
                exit_jump,
                exit_jump_raw,
                errexit_break,
                last_inverted: self.executor.last_command_inverted(),
                unwind,
                cancelled,
            },
        }
    }

    /// The post-run flag accounting both shipped hosts poll by
    /// hand, folded into the outcome value: a parse-flagged
    /// run's pending jump is the reader discard, not an exit
    /// (the startup-file rule of rubash#1158, applied to every
    /// driver route); a real exit jump becomes
    /// [`Flow::ExitRequested`]. The outcome's classification
    /// (GAP-1) records the adjudicated reads — `exit_jump` is
    /// the corrected jump (Q6 arm B: an errexit unwind is not a
    /// jump), and `unwind` carries the adjudicated stop kind.
    /// Q6 arm B: this route now computes the same errexit
    /// verdict as the grouped driver through
    /// `script_driver::errexit_break_verdict` (arm A reported
    /// `errexit_break: false` here unconditionally — the
    /// line-route hole); the stdin feeder's own stop rule can
    /// now read the adjudicated fields instead of re-deriving.
    fn outcome_after_driver(&mut self, status: i32, source_name: Option<&str>) -> RunOutcome {
        let parse_error = self.executor.take_parse_error();
        // Q6 arm B: same fact reads and the same adjudication
        // order as the grouped driver — the raw jump corrected
        // by the executor's errexit-unwind mark, the discard
        // record surfaced as a field, and the shared errexit
        // verdict computed (arm A hardcoded `errexit_break:
        // false` on this route: the line-route errexit hole).
        // Precedence, identical to the grouped loop: a real
        // jump that counts (not riding a parse abort) outranks
        // the verdict; a parse abort discards the jump but an
        // armed verdict on the parse status still adjudicates
        // the break (GNU's interactive reader exits on a syntax
        // error under `set -e`); a signal discard does NOT
        // preempt the verdict (it abandons the line; the
        // verdict on the interrupted status decides the
        // session — Q6 pty evidence on GNU 5.3.20).
        let exit_jump_raw = self.executor.take_exit_jump_pending();
        let errexit_unwind = self.executor.take_errexit_unwind_armed();
        let exit_jump = exit_jump_raw && !errexit_unwind;
        let discarded = self.executor.take_unit_signal_discard();
        let expansion_discarded = self.executor.take_unit_expansion_error_discard();
        // rubash#2810: the same per-unit take as the grouped route —
        // a cancelled unit reports its own flow beside the script
        // unwind classes.
        let cancelled = self.executor.take_unit_cancelled();
        let errexit_break = script_driver::errexit_break_verdict(&self.executor, status);
        let unwind = if exit_jump && !parse_error {
            Some(RunUnwind::ExitJump)
        } else if errexit_break {
            Some(RunUnwind::ErrexitBreak)
        } else {
            None
        };
        let flow = if cancelled {
            Flow::Cancelled
        } else {
            match unwind {
                Some(RunUnwind::ExitJump) => Flow::ExitRequested(status),
                Some(RunUnwind::ErrexitBreak) => Flow::ErrexitBreak(status),
                None => Flow::Completed,
            }
        };
        RunOutcome {
            status,
            flow,
            diagnostics: self.drain_run_diagnostics(source_name),
            classification: RunClassification {
                parse_error,
                signal_discard: discarded,
                expansion_error_discard: expansion_discarded,
                exit_jump,
                exit_jump_raw,
                errexit_break,
                last_inverted: self.executor.last_command_inverted(),
                unwind,
                cancelled,
            },
        }
    }

    /// GAP-2: drain the executor's armed run-diagnostics
    /// capture into contract values — one [`Diagnostic`] per
    /// recorded parse diagnostic, stamped with the run's
    /// source name, each also delivered to the session's
    /// diagnostic sink (the delivery [`Session::parse`]
    /// already performs for its own production). An unarmed
    /// or silent run drains empty.
    fn drain_run_diagnostics(&mut self, source_name: Option<&str>) -> Vec<Diagnostic> {
        let records = self.executor.take_run_diagnostics();
        let mut diagnostics = Vec::with_capacity(records.len());
        for record in records {
            let diagnostic = Diagnostic {
                kind: DiagnosticKind::Parse,
                message: record.message,
                source_name: source_name.map(str::to_string),
                line: record.line,
                status: None,
            };
            if let Some(sink) = self.diagnostic_sink.as_mut() {
                sink.diagnostic(&diagnostic);
            }
            diagnostics.push(diagnostic);
        }
        diagnostics
    }

    fn startup_files_for(&mut self, class: StartupClass) -> Vec<PathBuf> {
        if let Some(policy) = self.rc_policy.as_mut() {
            let context = StartupContext {
                home: self.executor.get_env("HOME").map(str::to_string),
                rc_override: self.rc_override.clone(),
                bash_env: crate::invocation::bash_env_file(&self.executor),
            };
            return policy.startup_files(class, &context);
        }
        match class {
            StartupClass::LoginProfile => self.default_login_profile_files(),
            StartupClass::InteractiveRc => {
                let home = self.executor.get_env("HOME").unwrap_or_default();
                if home.is_empty() {
                    return Vec::new();
                }
                crate::invocation::nonlogin_interactive_files(
                    home,
                    self.rc_override.as_deref(),
                    |path| std::fs::metadata(self.executor.resolve_shell_path(path)).is_ok(),
                )
                .into_iter()
                .map(PathBuf::from)
                .collect()
            }
            StartupClass::EnvFile => crate::invocation::bash_env_file(&self.executor)
                .into_iter()
                .map(PathBuf::from)
                .collect(),
        }
    }

    /// The default login chain: the engine's
    /// `invocation::login_profile_files` list.
    #[cfg(not(windows))]
    fn default_login_profile_files(&self) -> Vec<PathBuf> {
        let home = self.executor.get_env("HOME").unwrap_or_default();
        if home.is_empty() {
            return Vec::new();
        }
        crate::invocation::login_profile_files(home, |path| {
            std::fs::metadata(self.executor.resolve_shell_path(path)).is_ok()
        })
        .into_iter()
        .map(PathBuf::from)
        .collect()
    }

    /// The login chain is a Unix requirement; on Windows there
    /// is no real login concept and the shipped binary's branch
    /// sources nothing (kept deliberately, rubash#1158).
    #[cfg(windows)]
    fn default_login_profile_files(&self) -> Vec<PathBuf> {
        Vec::new()
    }

    /// One startup file, with the binary's `run_init_file`
    /// semantics (src/main.rs): the sourced-file context is
    /// established for the run and restored afterwards; a
    /// parse error consumes the discard jump so a broken file
    /// cannot end startup, while a real `exit` stays pending
    /// for the caller to see.
    fn source_one_startup_file(&mut self, init_file: &str) -> Result<i32, SessionError> {
        let path = self.executor.resolve_shell_path(init_file);
        let contents =
            script_driver::read_script_bytes(&path).map_err(|error| SessionError::Execution {
                status: Some(1),
                message: format!("{init_file}: {}", crate::posix_errors::message(&error)),
            })?;
        self.executor.set_env("__RUBASH_INTERACTIVE_FLAG_OFF", "1");
        let old_in_source = self
            .executor
            .get_env("__RUBASH_IN_SOURCE")
            .map(str::to_string);
        let old_script_name = self
            .executor
            .get_env("__RUBASH_SCRIPT_NAME")
            .map(str::to_string);
        self.executor.set_env("__RUBASH_IN_SOURCE", "1");
        self.executor.set_env("__RUBASH_SCRIPT_NAME", init_file);
        let _ = self.executor.take_parse_error();
        let status = script_driver::run_source(&mut self.executor, &contents, false);
        if self.executor.take_parse_error() {
            self.executor.take_exit_jump_pending();
        }
        match old_in_source {
            Some(value) => self.executor.set_env("__RUBASH_IN_SOURCE", &value),
            None => self.executor.remove_env("__RUBASH_IN_SOURCE"),
        }
        match old_script_name {
            Some(value) => self.executor.set_env("__RUBASH_SCRIPT_NAME", &value),
            None => self.executor.remove_env("__RUBASH_SCRIPT_NAME"),
        }
        self.executor.remove_env("__RUBASH_INTERACTIVE_FLAG_OFF");
        Ok(status)
    }
}

/// The observer's before-run captures (see
/// `Session::begin_observed_run`): `None` captures when no observer is
/// installed, so an unobserved run pays for neither snapshot.
struct ObservedRun {
    cwd_before: Option<PathBuf>,
    env_before: Option<Vec<(String, String)>>,
    started: Instant,
}

/// Extract the §6.3 value from the parser's error node: the
/// message is the node's stored marker text (the plain marker
/// verbatim; the near-token and EOF-compound markers in the
/// same wording the text form's report renders from those
/// fields), the line the node's own stamp.
fn diagnostic_from_error_node(
    node: &crate::parser::CommandNode,
    source_name: Option<&str>,
) -> Diagnostic {
    let sep = crate::executor::markers::PARSE_ERROR_FIELD_SEP;
    let (message, line) = if let Some(message) = node.get_assignment("__RUBASH_PARSE_ERROR__") {
        (message.clone(), node.line)
    } else if let Some(spec) = node.get_assignment("__RUBASH_PARSE_ERROR_NEAR__") {
        let mut fields = spec.split(sep);
        let token = fields.next().unwrap_or_default();
        let line = fields
            .next()
            .and_then(|value| value.parse::<usize>().ok())
            .or(node.line);
        (
            format!("syntax error near unexpected token `{token}'"),
            line,
        )
    } else if node.get_assignment("__RUBASH_PARSE_ERROR_EOF__").is_some() {
        // Plain end-of-input error (dangling `|`/`&&`/`||`): GNU parse.y
        // yyerror "syntax error: unexpected end of file" at the line after
        // the node's line (deep-audit B6-F1).
        (
            "syntax error: unexpected end of file".to_string(),
            node.line.map(|line| line + 1).or(node.line),
        )
    } else if let Some(spec) = node.get_assignment("__RUBASH_PARSE_ERROR_EOF_COMPOUND__") {
        let mut fields = spec.split(sep);
        let name = fields.next().unwrap_or("(");
        let open_line = fields
            .next()
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(1);
        let eof_line = fields.next().and_then(|value| value.parse::<usize>().ok());
        (
            format!(
                "syntax error: unexpected end of file from `{name}' command on line {open_line}"
            ),
            eof_line.or(node.line),
        )
    } else {
        ("syntax error".to_string(), node.line)
    };
    Diagnostic {
        kind: DiagnosticKind::Parse,
        message,
        source_name: source_name.map(str::to_string),
        line,
        status: None,
    }
}

/// The session builder (§5.1): consuming setters and a fallible
/// `build()` — startup can fail (bad cwd, bad provider) and
/// hosts deserve a `Result`, not a half-initialized executor.
#[derive(Default)]
pub struct SessionBuilder {
    environment: Vec<(String, String)>,
    working_directory: Option<PathBuf>,
    argv0: Option<String>,
    history_provider: Option<SharedHistoryProvider>,
    external_command_handler: Option<Box<dyn ExternalCommandHandler>>,
    #[cfg(windows)]
    elevation_handler: Option<Box<dyn ElevationHandler>>,
    events: Option<Box<dyn SessionEvents>>,
    diagnostic_sink: Option<Box<dyn DiagnosticSink>>,
    completion_provider: Option<Box<dyn CompletionProvider>>,
    rc_policy: Option<Box<dyn RcPolicy>>,
    rc_override: Option<String>,
    process_exit_role: bool,
    login_shell: bool,
    interactive: bool,
    /// The declared invocation shape (rubash#2130); `login_shell`
    /// / `interactive` above write its fields, and `build()`
    /// applies it to the executor after the environment seeds.
    /// `shape_declared` records whether the host used the
    /// structured face at all — undeclared keeps the legacy
    /// per-flag behavior bit for bit.
    shape: InvocationShape,
    shape_declared: bool,
    inherit_process_stdin: bool,
    shell_root: Option<PathBuf>,
    winuxcmd_path: Option<PathBuf>,
    compatible_shell_path: Option<PathBuf>,
    disabled_builtins: Vec<String>,
    /// rubash#2810: a host-supplied cooperative cancellation
    /// token. `None` builds a fresh token the host can take from
    /// [`Session::cancellation_token`] after `build()`.
    cancel_token: Option<CancelToken>,
}

impl SessionBuilder {
    /// Seed a variable (the designed form of the census's
    /// post-hoc `set_env` calls: builder initialization
    /// instead). Later seeds of the same name replace earlier
    /// ones, in order.
    pub fn env(mut self, name: impl Into<String>, value: impl Into<String>) -> SessionBuilder {
        self.environment.push((name.into(), value.into()));
        self
    }

    /// Seed a whole environment at once.
    pub fn environment<I, K, V>(mut self, vars: I) -> SessionBuilder
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        self.environment
            .extend(vars.into_iter().map(|(k, v)| (k.into(), v.into())));
        self
    }

    /// The session's initial working directory, entered
    /// through the `cd` machinery at build time; a directory
    /// the machinery cannot enter fails the build.
    pub fn working_directory(mut self, path: impl Into<PathBuf>) -> SessionBuilder {
        self.working_directory = Some(path.into());
        self
    }

    /// The session's `$0` / diagnostic-prefix identity.
    pub fn argv0(mut self, name: impl Into<String>) -> SessionBuilder {
        self.argv0 = Some(name.into());
        self
    }

    /// The history capability (the existing trait, unchanged).
    pub fn history_provider(mut self, provider: SharedHistoryProvider) -> SessionBuilder {
        self.history_provider = Some(provider);
        self
    }

    /// The external-command capability (§5.5).
    pub fn external_command_handler(
        mut self,
        handler: Box<dyn ExternalCommandHandler>,
    ) -> SessionBuilder {
        self.external_command_handler = Some(handler);
        self
    }

    /// The elevation capability (Windows; §5.5).
    #[cfg(windows)]
    pub fn elevation_handler(mut self, handler: Box<dyn ElevationHandler>) -> SessionBuilder {
        self.elevation_handler = Some(handler);
        self
    }

    /// The event observer (§5.6).
    pub fn events(mut self, observer: Box<dyn SessionEvents>) -> SessionBuilder {
        self.events = Some(observer);
        self
    }

    /// The diagnostic sink (§6.3).
    pub fn diagnostic_sink(mut self, sink: Box<dyn DiagnosticSink>) -> SessionBuilder {
        self.diagnostic_sink = Some(sink);
        self
    }

    /// The completion capability (§5.5).
    pub fn completion_provider(mut self, provider: Box<dyn CompletionProvider>) -> SessionBuilder {
        self.completion_provider = Some(provider);
        self
    }

    /// The rc policy (§5.5): the host decides startup
    /// sourcing. Without one, the engine's own invocation
    /// lists decide.
    pub fn rc_policy(mut self, policy: Box<dyn RcPolicy>) -> SessionBuilder {
        self.rc_policy = Some(policy);
        self
    }

    /// The `--rcfile` replacement for the personal-rc slot,
    /// consulted by the default startup lists.
    pub fn rc_file(mut self, path: impl Into<String>) -> SessionBuilder {
        self.rc_override = Some(path.into());
        self
    }

    /// The process-exit role (§5.1, §3.3): this session is
    /// the process's outermost shell — its executor takes the
    /// process-exit form (no birth environment snapshot, the
    /// drop-time restore and mailbox-marker removal skipped
    /// because the process dies with it). Default off:
    /// library sessions are inert to the process.
    pub fn process_exit_role(mut self, role: bool) -> SessionBuilder {
        self.process_exit_role = role;
        self
    }

    /// Mark the session a login shell at build time (the
    /// builder-time form of the session-configuration family).
    ///
    /// Deprecation path (rubash#2376): superseded by
    /// [`SessionBuilder::invocation_shape`], which declares the whole
    /// shape as one construction fact. This per-flag writer stays for
    /// source compatibility through the frozen 1.5.x surface — it
    /// writes the same declared shape, so the two faces agree — and
    /// is not `#[deprecated]` there because consumers build with
    /// `-D warnings` and the API ledger forbids breaking them within
    /// the minor. New hosts use `invocation_shape`; this writer
    /// leaves at the next breaking contract revision.
    pub fn login_shell(mut self, login: bool) -> SessionBuilder {
        self.login_shell = login;
        self.shape.login = login;
        self.shape_declared = true;
        self
    }

    /// The session is an interactive shell: the flag
    /// [`Session::close`] passes to the finish machinery.
    ///
    /// Deprecation path (rubash#2376): superseded by
    /// [`SessionBuilder::invocation_shape`], on the same terms as
    /// [`SessionBuilder::login_shell`] — kept, undeprecated, through
    /// 1.5.x as a writer of the declared shape; new hosts declare the
    /// shape instead.
    pub fn interactive(mut self, interactive: bool) -> SessionBuilder {
        self.interactive = interactive;
        self.shape.interactive = interactive;
        self.shape_declared = true;
        self
    }

    /// Declare the session's invocation shape as one structured
    /// construction parameter (rubash#2130): interactivity, login
    /// shape, and respawn source as construction facts, applied
    /// to the executor's typed invocation state at `build()` —
    /// after the environment seeds, so the declaration, not a
    /// stray seed of the `__RUBASH_INTERACTIVE` /
    /// `__RUBASH_LOGIN_SHELL` carriers, is authoritative. This
    /// supersedes the per-flag [`SessionBuilder::login_shell`] /
    /// [`SessionBuilder::interactive`] methods (it also sets
    /// them, so `close` semantics and
    /// [`Session::invocation_shape`] read back the same shape);
    /// hosts should use one face or the other, not mix them.
    pub fn invocation_shape(mut self, shape: InvocationShape) -> SessionBuilder {
        self.shape = shape;
        self.shape_declared = true;
        self.login_shell = shape.login;
        self.interactive = shape.interactive;
        self
    }

    /// Bind the process's standard input as the session's
    /// input source at build time (§5.4's stream binding, in
    /// the form of the executor's existing inheritance face).
    pub fn inherit_process_stdin(mut self, inherit: bool) -> SessionBuilder {
        self.inherit_process_stdin = inherit;
        self
    }

    /// Session configuration, builder-time (the API ledger's
    /// session-configuration family): the shell root the
    /// session's path resolution anchors to.
    pub fn shell_root(mut self, root: impl Into<PathBuf>) -> SessionBuilder {
        self.shell_root = Some(root.into());
        self
    }

    /// Session configuration: the WinuxCmd bundle path.
    pub fn winuxcmd_path(mut self, path: impl Into<PathBuf>) -> SessionBuilder {
        self.winuxcmd_path = Some(path.into());
        self
    }

    /// Session configuration: the compatible shell path.
    pub fn compatible_shell_path(mut self, path: impl Into<PathBuf>) -> SessionBuilder {
        self.compatible_shell_path = Some(path.into());
        self
    }

    /// Session configuration: a builtin the session disables
    /// (e.g. a host that routes `sudo` itself).
    pub fn disable_builtin(mut self, name: impl Into<String>) -> SessionBuilder {
        self.disabled_builtins.push(name.into());
        self
    }

    /// rubash#2810: install the host's cooperative cancellation
    /// token on the session at build time — the form for hosts
    /// that create the token before (or independently of) the
    /// session. Without it the session builds a fresh token,
    /// reachable through [`Session::cancellation_token`]; either
    /// way [`CancelToken`] documents the poll contract.
    pub fn cancel_token(mut self, token: CancelToken) -> SessionBuilder {
        self.cancel_token = Some(token);
        self
    }

    /// Build the session. Fails when a builder input is one
    /// the engine refuses (today: a working directory the
    /// `cd` machinery cannot enter).
    pub fn build(self) -> Result<Session, SessionError> {
        let mut executor = if self.process_exit_role {
            Executor::new_process_exit()
        } else {
            Executor::new()
        };
        if let Some(argv0) = &self.argv0 {
            executor.set_env("__RUBASH_SCRIPT_NAME", argv0);
        }
        for (name, value) in &self.environment {
            // rubash#3207: host seeds are RAW data — entry-encode each
            // value at this boundary (the #3105 contract), so carrier
            // bytes ride the storage domain instead of being stripped
            // as live protocol at finalization. `__RUBASH_SCRIPT_NAME`
            // above stays verbatim (argv0 is internal transport, and
            // the per-name rule passes `__RUBASH_*` through anyway).
            let encoded =
                crate::executor::env_helpers::entry_encode_imported_env_value(name, value);
            executor.set_env(name, &encoded);
        }
        if let Some(root) = &self.shell_root {
            executor.set_shell_root(root);
        }
        if let Some(path) = &self.winuxcmd_path {
            executor.set_winuxcmd_path(path);
        }
        if let Some(path) = &self.compatible_shell_path {
            executor.set_compatible_shell_path(path);
        }
        for name in &self.disabled_builtins {
            executor.set_builtin_disabled(name, true);
        }
        // rubash#2810: the session always carries a cancellation
        // token — the host's when one was supplied, a fresh one
        // otherwise (reachable via Session::cancellation_token).
        executor.set_cancel_token(Some(self.cancel_token.unwrap_or_default()));
        if self.login_shell {
            executor.mark_login_shell();
        }
        if self.shape_declared {
            // rubash#2130: the structured declaration is applied
            // last — it is authoritative for the executor's typed
            // invocation state and its projection carriers.
            executor.set_invocation_shape(self.shape.interactive, self.shape.login);
        }
        if let Some(provider) = self.history_provider {
            executor.set_history_provider(provider);
        }
        if let Some(handler) = self.external_command_handler {
            let handler = RefCell::new(handler);
            executor.set_host_external_command_handler(move |argv, env| {
                handler.borrow_mut().handle_command(argv, env)
            });
        }
        #[cfg(windows)]
        if let Some(handler) = self.elevation_handler {
            let handler = RefCell::new(handler);
            executor.set_elevation_handler(move |request| handler.borrow_mut().elevate(request));
        }
        if self.inherit_process_stdin {
            executor.inherit_process_stdin();
        }
        if let Some(dir) = &self.working_directory {
            if !executor.state_views().set_cwd(dir) {
                return Err(SessionError::build(format!(
                    "cannot enter working directory {}",
                    dir.display()
                )));
            }
        }
        Ok(Session {
            executor,
            events: self.events,
            diagnostic_sink: self.diagnostic_sink,
            completion_provider: self.completion_provider,
            rc_policy: self.rc_policy,
            rc_override: self.rc_override,
            argv0: self.argv0,
            interactive: self.interactive,
            shape: self.shape,
            applied_invocation: None,
            _single_thread: PhantomData,
        })
    }
}
