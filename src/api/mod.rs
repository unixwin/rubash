//! The 1.5.0 Session API — the engine's published contract.
//!
//! This module is Tier A of the API design
//! (`docs/design/1.5.0-session-api.md`, rubash#595), published
//! in-tree for 1.5.0: the public Session contract the design
//! froze — one explicit single-threaded [`Session`] object per
//! shell — plus the tier-B syntax views of design Q4. The
//! workspace split (PLAN row 4, post-1.5.0) moves this module
//! wholesale to the split core crate; its shape does not change
//! when it moves. The API ledger (`docs/api-ledger.md`) governs
//! the consumed surface around it: what niubash consumes is
//! frozen there, and this contract is an addition to that
//! surface, not a replacement for it — the `Executor` and driver
//! items niubash consumes today keep working as recorded.
//!
//! What a host gets here:
//!
//! - [`Session`] / [`SessionBuilder`] — build a session
//!   (configuration plus capability injection), then drive it:
//!   `run`, `run_line`, `run_stdin`, `run_interactive_stdin`,
//!   `parse`, `prepare_line`, `complete`, `expand_prompt`,
//!   `call_function` / `call_function_with_env`,
//!   `interrupt` / `inject_signal`,
//!   `source_startup_files`, and the `close` finish contract.
//! - The signal faces of rubash#4249 Phase 1: the `Send + Sync`
//!   [`InterruptHandle`] (`Session::interrupt_handle`) a host's
//!   console/Ctrl+C thread holds, and
//!   `Session::poll_pending_traps` — the idle-boundary dispatch
//!   (GNU `check_signals_and_traps`) with its verdict as a
//!   [`RunOutcome`] — plus `Session::terminating_signal`.
//! - The parsed-program route of rubash#2376: [`Program`]
//!   (`Session::parse_program` / `Session::run_program`), so a
//!   parsed unit runs on the same [`RunOutcome`] error channel as
//!   source text; the program's tree is reachable only through its
//!   explicitly tier-C accessors.
//! - The niubash#1121 escape-hatch lifts: [`builtin_command_names`],
//!   the [`bind`] module's offline toolkit (inputrc parser, function
//!   tables, spec parsers, plain formatters),
//!   `Session::execute_unix_command` (`bind -x`, returning
//!   [`BindXRunOutcome`]), `Session::find_path_file` and
//!   `Session::read_bash_input_line`.
//! - [`RunOutcome`] / [`Flow`] — how a run ended, as values the
//!   host acts on (`exit` is a flow, not a process exit).
//! - The §5.3 state views ([`StateViews`], [`VariablesView`],
//!   [`OptionsView`]) — the session's live state, read and
//!   written through the engine's own machinery.
//! - [`BindView`] — the key-binding registry as one owned
//!   snapshot (niubash#863 GAP-3): generation, editing mode,
//!   the readline variable table, and every entry with its
//!   canonical bytes, written form, kind, resolved keymap and
//!   GNU dump line, captured from the registry itself.
//! - [`CompletionView`] — the completer's live state as one
//!   owned snapshot (niubash#863 GAP-4): the session cwd, the
//!   whole variable table in the executor snapshot's own
//!   rendering (attribute pseudo-entries included) with a
//!   content fingerprint, the function names, and the open
//!   fd numbers, read through `&self`; plus
//!   `Session::has_function`, the `&self` function probe
//!   (GAP-4b).
//! - The path-resolution faces on [`Session`]
//!   (niubash#863 GAP-5): `resolve_shell_path` through
//!   `&self`, and the associated
//!   `resolve_shell_path_from_env` /
//!   `resolve_shell_path_process_entries_from_env` /
//!   `shell_pwd_display_path` — the engine's one resolver in
//!   contract form, each delegating to the same
//!   `executor::path` function the tier-C forms wrap.
//! - The capability traits a host implements:
//!   [`HistoryProvider`] (the design's unchanged trait),
//!   [`ExternalCommandHandler`], [`CompletionProvider`],
//!   [`DiagnosticSink`], [`RcPolicy`], and on Windows
//!   `ElevationHandler`; plus the observer trait
//!   [`SessionEvents`].
//! - Diagnostics as values: [`Diagnostic`], [`ParseFailure`],
//!   [`SessionError`].
//! - One recorded exception to the rule above: the tier-C
//!   [`Session::executor`] / [`Session::executor_mut`] seam,
//!   which hands a host the session's executor for the faces
//!   the contract does not cover (the API ledger names them).
//!   It is not part of the tier-A stability promise.
//! - Tier-B syntax: [`SyntaxView`] and friends, produced by
//!   `Session::parse` — owned view types only. The internal
//!   `Ast` is not part of Tier A (design Q4) and is not
//!   re-exported from here.
//!
//! Threading (design Q5): a [`Session`] is explicitly
//! single-threaded — neither `Send` nor `Sync`, by
//! construction. One thread owns one session; concurrency is
//! multiple sessions on multiple threads. Sessions coexist in
//! one process: executor state is session-scoped and the
//! engine's remaining process-global surfaces are internally
//! serialized, so hosts create sessions through the builder
//! and never share one across threads.
//!
//! One rule governs the whole module, from the debugger design
//! §7: **inspection is a rendering of state the engine already
//! maintains; there is no shadow bookkeeping.** A snapshot is
//! captured from the engine's own stores and views at the
//! moment it is taken, and its declaration text is produced by
//! the same printer `declare -p` uses, so the API and the shell
//! can never disagree about what a variable looks like.

pub mod bind;
pub mod cancel;
pub mod capabilities;
pub mod completion_attempt;
pub mod completion_view;
pub mod diagnostic;
pub mod events;
pub mod finish;
pub mod interrupt;
pub mod program;
pub mod session;
pub mod syntax;
pub mod views;

pub use bind::{BindEntryView, BindKindView, BindRemovalView, BindView};
pub use cancel::CancelToken;
#[cfg(windows)]
pub use capabilities::ElevationHandler;
pub use capabilities::{
    Candidate, CandidateKind, CompletionOutcome, CompletionPolicy, CompletionProvider,
    DiagnosticSink, ExternalCommandHandler, RcPolicy, SpecialCompspecKind, StartupClass,
    StartupContext,
};
pub use completion_attempt::CompletionAttempt;
pub use completion_view::CompletionView;
pub use diagnostic::{Diagnostic, DiagnosticKind, ParseFailure, SessionError};
pub use events::{CommandEvent, JobInfo, SessionEvents};
pub use finish::{Finish, FinishDuties, FinishOutcome, SessionHistoryWrite};
pub use interrupt::InterruptHandle;
pub use program::Program;
pub use session::{
    CloseReport, Flow, InvocationShape, ParsedUnit, PreparedLine, RespawnSource, RunClassification,
    RunOptions, RunOutcome, RunUnwind, Session, SessionBuilder,
};
pub use syntax::{
    FunctionSite, LineClass, SyntaxView, TokenKindView, TokenRole, TokenSpan, TokenView,
};
pub use views::{OptionState, OptionsView, StateViews, VariableSnapshot, VariablesView};

pub use crate::executor::BindXRunOutcome;
pub use crate::executor::HostExternalCommandOutput;
pub use crate::history::{HistoryProvider, SharedHistoryProvider};

/// The engine's builtin command names, sorted (rubash#4249 Phase 1,
/// niubash#1121): the tier-A form of the tier-C
/// `Executor::builtin_command_names`. It is the engine's canonical
/// builtin-name table, so a host's completion and highlighting never
/// hardcode a copy that drifts when a builtin is added or removed.
/// Sorted by byte value, so a
/// membership test can binary-search it (the token view's
/// command-position classification does).
pub fn builtin_command_names() -> &'static [&'static str] {
    crate::executor::Executor::builtin_command_names()
}

#[cfg(test)]
mod consumer_tests;
