//! Executor Module - Bash Command Executor
//!
//! Executes parsed AST commands.

pub(crate) mod arithmetic;
pub(crate) mod glob;
pub(crate) mod path;
pub(crate) mod runtime_parse_cache;
pub(crate) mod strmatch;
pub(crate) mod types;
pub(crate) mod wait_status;
use arithmetic::{
    arithmetic_division_by_zero_token, eval_conditional_arith_value,
    eval_conditional_arith_value_categorized_with_writes,
    eval_conditional_arith_value_categorized_with_writes_and_state,
    eval_conditional_arith_value_with_writes,
};
pub(crate) use runtime_parse_cache::{DebugTrapCacheKey, RuntimeParseCache, RuntimeParseCacheKey};
pub(crate) use types::*;

mod arrays;
use arrays::*;
mod alias_arithmetic_for;
mod alias_case;
mod alias_loop_match;
mod alias_loops;
mod alias_reparse;
mod alias_select;
mod alias_set_builtins;
mod arithmetic_aliases;
mod array_assignment_exec;
mod assignment_dispatch;
mod assignment_expansion;
mod bind_builtins;
// rubash#4249 Phase 1: the `bind -x` read-back rides the Session
// contract face (`api::Session::run_bind_x_command`), so its value
// type is nameable from the api module — hosts consume it as
// `rubash::api::BindXRunOutcome`.
pub use bind_builtins::BindXRunOutcome;
mod builtin_direct_command;
mod builtin_redirects;
mod command_dispatch;
mod command_dispatch_late;
mod command_dispatch_primary;
mod command_execute;
mod command_input_scope;
mod command_no_alias;
mod command_no_alias_late;
mod command_prepare;
mod command_static;
mod command_substitution;
mod command_substitution_pipelines;
mod command_substitution_values;
mod command_words;
#[allow(dead_code)] // Refs #4206: clean after #4224 merges
mod compound_exec;
pub(crate) use compound_exec::test_rubash_binary_from_current_exe;
pub(crate) use compound_exec::test_rubash_binary_from_env;
mod copy_source;
mod history_exec;
mod inherited_stdin;
pub(crate) mod substitution_metadata;

/// Decode raw input bytes (script source read from stdin, command output,
/// embedded data) into rubash shell text. Invalid UTF-8 bytes are preserved
/// as raw-byte marker code points so lexer/executor paths round-trip them
/// byte-exactly instead of Latin-1 widening them with `byte as char`.
/// Embedders feeding bytes from `Read` sources should use this rather than
/// `String::from_utf8_lossy`, which would corrupt non-UTF-8 input.
pub fn bytes_to_shell_text(bytes: &[u8]) -> String {
    substitution_metadata::bytes_to_shell_text(bytes)
}

/// Unbuffered read of up to `count` bytes from the process's real stdin
/// handle (GNU input.c/zread semantics: no BufReader prefetch, so a child
/// sharing the descriptor continues at the exact kernel offset the shell
/// consumed). Returns an empty vec at EOF.
pub fn read_process_stdin_bytes(count: usize) -> std::io::Result<Vec<u8>> {
    crate::fd::read_some(crate::fd::process_std_handle(0), count)
}

use command_words::raw_word_has_unquoted_parameter_expansion;
use compound_exec::*;
mod declare_local;
mod dev_fd_operands;
mod dynamic_arrays;
mod exec_profile;
pub(in crate::executor) mod proc_operands;
pub(in crate::executor) use dynamic_arrays::dense_view_element;
pub(in crate::executor) use dynamic_arrays::env_derived_dynamic_parameter_value;
pub(crate) mod embedded_mutations;
mod embedded_parameters;
mod expand_braced_indices;
mod expand_braced_ops;
mod expand_braced_patterns;
mod expand_braced_replacement;
mod expand_braced_special;
mod expand_word;
mod export_builtin;
mod external_backend;
pub(crate) use external_backend::ExternalCommandBackend;
mod external_file_builtins;
mod external_finish;
mod external_inner;
mod external_redirects;
mod external_setup;
pub(crate) mod fd_table;
pub(crate) mod fork_functions;
mod fork_variables;
pub(crate) mod function_body;
mod function_calls;
mod function_locals;
mod getopts_enable;
pub mod identity;
mod init;
mod spawn_cwd;

pub(crate) use init::spawner_stamp_value;
pub use init::{
    respawn_provenance_validated_from_process_env, FD_DELIVERY_AT_STAMPED_KEY, RESPAWNED_CHILD,
    RESPAWN_PROOF_FD_KEY, RESPAWN_PROOF_KEY, RESPAWN_SPAWNER_PID_KEY,
};
pub mod profiler;
// rubash#331: the binary crate renders its self-produced path values
// (BASH, argv[0]-derived $0) through the same POSIX-form display the
// executor uses for $PWD.
pub use path::bash_invocation_name;
pub use path::shell_pwd_display_path;
mod element_bind;
mod job_builtins;
mod job_control_wait;
mod limit_builtins;
mod lookup_paths;
pub(crate) mod loop_plan;
mod loop_select;
mod mapfile_builtin;
mod mapfile_helpers;
pub(crate) mod markers;
mod option_builtins;
mod parameter_core;
mod parameter_errors;
mod parameter_patterns;
mod parameter_transforms;
mod parameter_words;
mod printf_path_builtins;
mod prompt_command;
mod prompt_expansion;
mod public_accessors;
mod pwd_loop_builtins;
mod read_builtin;
mod read_io;
mod read_redirected_fd;
mod readonly_functions;
mod shell_options;
mod stdin_position;
#[cfg(windows)]
mod sudo_builtin;
// Windows-only stand-in (see the module header): unix builds never see it,
// so no cross-target dead-code surface.
#[cfg(windows)]
mod tput_emulation;

pub(crate) use shell_options::{write_stderr_bytes, write_stdout_bytes, GlobalStdout};

/// Writer that sends output through the Win32 `WriteFile` stdout path,
/// matching the executor's `write_default_stdout` sink. Used by builtins
/// that need the same immediate, unbuffered write semantics as the main
/// output path when invoked without redirection.
pub(crate) struct WriteFileStdout;
impl std::io::Write for WriteFileStdout {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        write_stdout_bytes(buf).map(|()| buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Writer that sends output through the Win32 `WriteFile` stderr path,
/// matching the executor's `write_default_stderr` sink. Used by builtins
/// that need the same immediate, unbuffered write semantics as the main
/// diagnostic path when invoked without redirection.
pub(crate) struct WriteFileStderr;
impl std::io::Write for WriteFileStderr {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        write_stderr_bytes(buf).map(|()| buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

mod shift_echo_builtins;
mod source_type_state;
mod state_views;
pub(crate) mod subscript_expansion;
pub(in crate::executor) use subscript_expansion::{
    is_plain_literal_subscript, IndexedSubscript, OperandSubscriptMode, SubscriptSource,
};
mod temporary_assignments;
pub(crate) mod timed_input;
mod trap_exec;
mod trap_stack_builtins;
mod type_builtin;
mod type_describe;
mod type_functions;
mod unset_arrays;
mod variable_state;
mod windows_drive;

mod alias_helpers;
pub(crate) mod assignment_helpers;
mod ast_exec;
mod builtin_names;
// Stage-2 project ④ Phase 0 (立柱): the one declaration table (D1),
// the single option machine (D2), the diagnostic handle (D3) and the
// differential-matrix generator (D5). Pure additive posts: no existing
// call site is re-routed in this phase.
pub(crate) mod builtin_diag;
#[cfg(test)]
pub(crate) mod builtin_matrix;
pub(crate) mod builtin_opt;
pub(crate) mod builtin_table;
#[allow(dead_code)]
// rubash#2036: consumers landed through S4 (introspection, dispatch,
// pipeline and comsub projections); a few registration-only fields
// are read by the module's consistency pins rather than hot paths.
pub(crate) mod command_registry;
mod command_subst_helpers;
mod command_text;
pub(crate) mod env_helpers;
mod execution_misc;
mod function_env;
pub(crate) mod local_helpers;
mod parameter_case;
mod parameter_decode;
mod parameter_ops;
mod parameter_replace;
mod parse_helpers;
mod pipeline_exec;
mod pipeline_stages;
mod print_comsub;

pub(crate) mod read_helpers;
mod read_split;
mod redirect_inherit;
mod redirection;
mod select_exec;
// rubash#4205: the session-owned process-environment view (the former
// process-env mirror); see the module docs.
pub(crate) mod session_env;
mod support_names;

use crate::shell::state::ShellState;
use alias_helpers::*;
use assignment_helpers::*;
// Shared with builtins::declare for `declare -p` assoc rendering.
// assoc_value_at is also shared with the locale funnel's scalar
// projection of a stored binding (rubash#3065).
pub(crate) use assignment_helpers::{
    assoc_nbuckets, assoc_value_at, bash_assoc_order, bash_hash_string,
};
// Shared with builtins::declare for `declare -p` $'...' value rendering
// (strtrans.c ansic_shouldquote/ansic_quote over the raw byte stream).
pub(crate) use arrays::{ansic_quote, ansic_shouldquote};
// rubash#616 (1a): typed-cell writers shared with builtins::declare and
// builtins::printf, including the drop helper the declare sparse-cell fix
// needs to preserve the refuse-to-shadow-mirror rule.
pub(crate) use arrays::{
    array_value_at, drop_typed_indexed_array, indexed_array_entries_cached, indexed_array_segment,
    replace_typed_indexed_array, sync_typed_assoc_storage, sync_typed_indexed_storage,
};
use builtin_names::*;
use command_subst_helpers::*;
use command_text::*;
pub(crate) use embedded_mutations::COMPOUND_EXPANSION_WS_TAG;
use env_helpers::*;
pub(crate) use execution_misc::RandomGen;
// Shared with builtins::exec: the `exec` builtin face reports a failed
// spawn through the same shell_execve classification as the executor's
// own spawn faces (rubash#3148).
use execution_misc::*;
pub(crate) use external_inner::spawn_error_diagnostic;
pub(crate) use external_inner::ChildCwdStamp;
pub(crate) use external_inner::ChildFdSetup;
// rubash#4471: the CreateProcessW lpCurrentDirectory boundary every
// external cwd stamp goes through (deep-cwd junction alias on Windows).
pub(crate) use spawn_cwd::spawn_cwd_for_command;
// Shared with builtins::exec (rubash#3401 face 3): the simulated-exec
// waits route through the executor's draining wait; the function lives
// in external_inner, so it is re-exported here like spawn_error_diagnostic.
pub(crate) use external_inner::wait_fg_child_draining;
use external_setup::{
    command_needs_process_substitution_materialization, ProcessSubstitutionFiles,
};
use fd_table::{
    FdReadEndpoint, FdTable, FdWriteEndpoint, FileFd, MaterializedRead, PipeChannelEnd,
};
use function_env::*;
use local_helpers::*;
use parameter_case::*;
use parameter_decode::*;
use parameter_ops::*;
use parameter_replace::*;
use parse_helpers::*;
use read_helpers::*;
pub(crate) use read_split::*;
use redirect_inherit::*;
use session_env::{push_session_env, SessionEnv, SessionEnvOverlay};
use substitution_metadata::*;
use support_names::*;

pub(crate) mod conditional;
use conditional::{
    case_pattern_matches, case_pattern_matches_nocase, case_pattern_matches_nocase_with_word_chars,
    case_pattern_matches_with_word_chars, simple_grep_pattern_matches,
};

use crate::builtins::alias::Alias;
use crate::expand::tilde::tilde as tilde_expand;
use crate::lexer::TokenKind;
use crate::parser::{
    AndOrListCommand, ArithmeticCommand, ArithmeticExpressionMetadata, ArithmeticForCommand, Ast,
    BackgroundCommand, CaseClause, CaseCommand, CaseTerminator, CommandBodyKind, CommandNode,
    ConditionalCommand, ForCommand, FunctionBodyKind, FunctionCommand, IfCommand, InvertedCommand,
    LoopCommand, PipelineCommand, Redirect, SelectCommand, SubshellCommand, TimeCommand,
    WordMetadata,
};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::PathBuf;

pub struct HostExternalCommandOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub status: i32,
}

// nested aggregate named by its use sites; an alias would only restate it
#[allow(clippy::type_complexity)]
#[derive(Clone)]
struct HostExternalCommandHandler(
    std::rc::Rc<
        dyn Fn(
            &[String],
            &HashMap<String, String>,
            &std::path::Path,
            Option<&[u8]>,
        ) -> Option<HostExternalCommandOutput>,
    >,
);

impl std::fmt::Debug for HostExternalCommandHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HostExternalCommandHandler(..)")
    }
}

#[cfg(windows)]
pub use crate::builtins::sudo::SudoMode;

#[cfg(windows)]
#[derive(Debug, Clone)]
pub struct ElevationRequest {
    pub command: Vec<String>,
    pub resolved_program: Option<PathBuf>,
    pub environment: HashMap<String, String>,
    pub current_dir: PathBuf,
    pub preserve_environment: bool,
    pub mode: SudoMode,
}

#[cfg(windows)]
pub struct ElevationOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub status: i32,
}

#[cfg(windows)]
struct ElevationHandler(Box<dyn FnMut(ElevationRequest) -> Result<ElevationOutput, String>>);

#[cfg(windows)]
impl std::fmt::Debug for ElevationHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ElevationHandler(..)")
    }
}
use std::process::{Command, Stdio};
use std::rc::Rc;
#[cfg(unix)]
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use self::path::{
    adopt_orphan_console, apply_required_windows_child_environment,
    external_command_for_named_program_with_exec_name, find_shell, find_user_command,
    find_user_command_without_hash, shell_path_to_process, shell_path_to_windows, standard_path,
    suppress_orphan_console,
};

// version.c:90 show_shell_version(): the --version banner prints the same
// configure-time MACHTYPE triple the executor binds to $MACHTYPE; the bin
// crate reuses it (main.rs --version, builtins/help.rs help listing).
pub use self::support_names::bash_version_value;
pub use self::support_names::machtype_value;

// Identity persona (rubash#154): persona-aware OSTYPE/MACHTYPE/uname
// values behind the RUBASH_IDENTITY switch; main.rs --identity, the
// --help disclosure and the uname/arch builtins consume these via
// `crate::executor::identity`.

// NOTE: The executor's shared constants (env-var markers, fd-table key
// prefixes, etc.) live in `types.rs` and are re-exported via
// `pub(crate) use types::*;` above. Do not redeclare them here.

// G-01: the process-state lock. Once held for whole execute_ast
// runs; now taken only at process-global touch points through
// local_helpers::acquire_process_state — the kernel trap-disposition
// reconcile and its session snapshot/restore. (rubash#4205 retired the
// environment touch points: the env mirror writes, the birth snapshot,
// the Drop restore and the fresh-shell env swap now live in each
// executor's own session_env overlay, which needs no process lock.)
#[cfg(unix)]
static EXECUTION_LOCK: Mutex<()> = Mutex::new(());

thread_local! {
    // Run-nesting marker for execute_ast / call_function_owned: at
    // depth 0 the caller is a fresh reader-level run and the
    // evalerror latches reset. (Historically this tracked the
    // EXECUTION_LOCK hold; the lock no longer spans runs.)
    static EXECUTION_LOCK_DEPTH: Cell<usize> = const { Cell::new(0) };
}

enum NamerefResolution {
    Target(String),
    Circular,
    /// GNU variables.c:2022 find_variable_nameref: the chain exceeded
    /// NAMEREF_MAX (8) levels without resolving — reported as
    /// "maximum nameref depth (8) exceeded", not "circular".
    MaxDepth,
    /// GNU variables.c:2023-2026 find_variable_nameref: a marked nameref
    /// whose cell is missing, empty, or not a resolvable name resolves to
    /// nothing — the variable reads as unset for value lookups, while
    /// name-resolution contexts (assignment, unset) keep the variable
    /// itself (find_variable_nameref_for_assignment returns the nameref).
    Unresolved,
    NotNameref,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TypeDescribeMode {
    Verbose,
    Reusable,
    TypeOnly,
    PathOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoopControlKind {
    Break,
    Continue,
}

/// rubash#2969: one loop driver's verdict after consuming a pending
/// DEBUG-trap loop-control flag (see ShellState::loop_breaking). Mirrors
/// the three shapes of GNU's post-body flag checks (execute_cmd.c:
/// 3108-3118 for, 3840-3850 while/until): nothing pending, the consumed
/// level ends this loop (a break, or a continue whose remaining levels
/// target an outer loop — the flag stays standing for that driver), or
/// a continue consumed at its target level so the driver advances.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoopControlFlow {
    None,
    BreakLoop,
    NextIteration,
}

pub(crate) type FunctionBody = Rc<function_body::FunctionAst>;

/// Print/roundtrip metadata for a defined function that the body AST alone
/// does not carry. GNU keeps the whole FUNCTION_DEF command for
/// `declare -f`/`type NAME` rendering (print_cmd.c named_function_string /
/// print_function_def): the body kind decides whether the stored body is
/// wrapped in `( )` (cm_subshell body), and redirections attached to the
/// function definition itself (`f () { ... } 1>&2`) print after the closing
/// brace and travel in the exportstr so subshell children re-import them.
#[derive(Clone, Debug, Default)]
pub(crate) struct FunctionDefInfo {
    pub body_kind: Option<crate::parser::FunctionBodyKind>,
    pub def_redirects: Vec<crate::parser::Redirect>,
}

#[derive(Clone, Debug)]
pub(crate) struct FunctionDefinitionLocation {
    line: usize,
    source: String,
    /// GNU reports the body group's line for DEBUG fires inside a traced
    /// function (trap.tests `func2[43] debug`: `func2()` on 42, `{` on 43),
    /// so the plain-call path needs this in addition to the definition line.
    body_open_line: Option<usize>,
}

impl LoopControlKind {
    fn name(self) -> &'static str {
        match self {
            LoopControlKind::Break => "break",
            LoopControlKind::Continue => "continue",
        }
    }
}

/// Execution error
#[derive(Debug)]
pub enum ExecuteError {
    CommandNotFound(String),
    /// A direct host-side function dispatch requested a function that is not
    /// defined in the executor.
    FunctionNotFound(String),
    IoError(std::io::Error),
    ExitCode(i32),
    /// A word-expansion failure that aborts only the current command
    /// list: function frames absorb it as an early return carrying this
    /// status, `( )` frames end just the subshell, and a top-level list
    /// ends the noninteractive run (GNU probes f3/f4, 2026-08-24).
    ExpansionFailure(i32),
    /// A fatal function-definition error (GNU execute_cmd.c
    /// execute_intern_function with posixly_correct: last_command_exit_value
    /// = EX_BADUSAGE and jump_to_top_level(ERREXIT)). Under POSIX mode an
    /// invalid function name aborts the current subshell (parent continues)
    /// or, at script top level, ends the noninteractive run.
    FatalFunctionError(i32),
    Break(usize),
    Continue(usize),
    Return(i32),
    UnknownBuiltin(String),
    /// `exit N` called from a lastpipe stage (shopt -s lastpipe) runs in
    /// the current shell, so it must exit the current shell — not just set
    /// the pipeline's exit status.  This variant propagates through
    /// `execute_simple_pipeline` / `execute_pipeline_command` without being
    /// caught by the pipeline-status match in `execute_ast_inner`, and the
    /// top-level caller converts it back to `ExitCode(N)`.  GNU reference:
    /// execute_cmd.c:2758 `execute_command_internal(cmd, ...)` runs the
    /// lastpipe stage in the current shell; `exit` longjmps to top level.
    LastpipeExit(i32),
    /// niubash#345: a shell-side pipeline producer wrote to the next stage's
    /// OS pipe after the downstream consumer closed its read end. This is the
    /// in-process analogue of SIGPIPE (execute_cmd.c:2695/redir.c): the
    /// producing stage terminates with the synthesized status 141. The stage
    /// helpers (`execute_compound_pipeline_stage`,
    /// `execute_builtin_pipeline_stage`, `execute_function_pipeline_stage`)
    /// convert it to that status; it never escapes a pipeline element.
    BrokenPipe,
    /// rubash#1639: an untrapped SIGINT killed the foreground job of an
    /// interactive reader session — GNU jobs.c waitchld's
    /// job-control/foreground/SIGINT block does ADDINTERRUPT and the
    /// executing list throws to the top-level reader
    /// (throw_to_top_level), discarding the rest of the current
    /// command line in every frame with $? recorded as 130. (For the
    /// in-process virtual child — the builtin sleep — the killing
    /// delivery is the shell's own kernel-caused SIGINT receipt.)
    /// The wait
    /// sites only MARK the event (Executor::fg_sigint_unwind); the list
    /// executor converts it to this error at the next command boundary
    /// so frames cannot absorb it as a plain 130 status. Frames must
    /// propagate it untouched (like LastpipeExit); drivers treat it as
    /// the end of the current input unit with exit_code already 130.
    SigintUnwind,
    /// rubash#2810: the session's cooperative cancellation token was
    /// observed set at an engine safe point (the list walker's
    /// statement boundary, the canonical-counter fast loop's trap
    /// tick, or an engine-owned blocking wait — the `sleep`
    /// emulation's slices, the `read` acquisition's polls, `select`'s
    /// query). This is NOT a signal: no trap fires, no status is
    /// synthesized from it, and frames propagate it untouched like
    /// SigintUnwind. Drivers end the current unit on it and record
    /// the fact (`Executor::unit_cancelled`) so the run reports a
    /// distinct cancellation classification — never a spoofed
    /// 128+SIGINT.
    HostCancelled,
}

impl std::fmt::Display for ExecuteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExecuteError::CommandNotFound(cmd) => write!(f, "rubash: {}: command not found", cmd),
            ExecuteError::FunctionNotFound(name) => {
                write!(f, "rubash: {}: function not found", name)
            }
            ExecuteError::IoError(e) => write!(f, "rubash: {}", crate::posix_errors::message(e)),
            ExecuteError::ExitCode(code) => write!(f, "exit code: {}", code),
            ExecuteError::ExpansionFailure(code) => write!(f, "exit code: {}", code),
            ExecuteError::FatalFunctionError(code) => write!(f, "exit code: {}", code),
            ExecuteError::Break(level) => write!(f, "break {}", level),
            ExecuteError::Continue(level) => write!(f, "continue {}", level),
            ExecuteError::Return(status) => write!(f, "return {}", status),
            ExecuteError::UnknownBuiltin(name) => {
                write!(f, "rubash: {}: builtin command not found", name)
            }
            ExecuteError::LastpipeExit(code) => write!(f, "exit code: {}", code),
            ExecuteError::BrokenPipe => write!(f, "broken pipe"),
            ExecuteError::SigintUnwind => write!(f, "interrupt: discarding current command line"),
            ExecuteError::HostCancelled => write!(f, "run cancelled by host"),
        }
    }
}

impl std::error::Error for ExecuteError {}

impl From<std::io::Error> for ExecuteError {
    fn from(e: std::io::Error) -> Self {
        ExecuteError::IoError(e)
    }
}

/// The ten declare-family SHELL_VAR attributes (GNU variables.h:124-133
/// att_* port). Defined in `shell::var_table` beside the structured
/// storage; re-exported here for the executor call sites that captured it
/// under `use super::*`.
pub(crate) use crate::shell::var_table::VarAttrs;

type TempenvSavedBinding = (Option<String>, Option<crate::shell::Variable>, VarAttrs);

#[derive(Debug, Default, Clone)]
struct TempenvFrameSnapshot {
    scope_depth: usize,
    saved: HashMap<String, TempenvSavedBinding>,
    unset_names: HashSet<String>,
}

#[derive(Debug, Clone, Copy)]
enum SavedGlobalDeclareTarget {
    LocalScope(usize),
    TempenvGlobal,
}

#[derive(Debug)]
struct SavedGlobalDeclareLocal {
    name: String,
    target: SavedGlobalDeclareTarget,
    local_value: Option<String>,
    local_attrs: VarAttrs,
    local_typed: Option<crate::shell::Variable>,
}

type TempenvGlobalUnderlayEntry = (
    usize,
    Option<String>,
    Option<crate::shell::Variable>,
    VarAttrs,
);

/// One parse diagnostic a run produced, in raw carrier form
/// (unixwin/niubash#863 GAP-2): the GNU-worded message exactly
/// as the text form renders it after its prefix, and the
/// 1-based line the text form prefixes it with, when the
/// production site reports one. The Session contract maps
/// these onto `api::Diagnostic` at its drain (stamping the
/// run's source name there); the executor itself knows no
/// source identity for a fed string. Recorded only while the
/// diagnostics capture is armed — see
/// [`Executor::run_diagnostics`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunDiagnostic {
    pub(crate) message: String,
    pub(crate) line: Option<usize>,
}

/// rubash#2897: the process-side child state an in-place `( )` region
/// sets aside at its fork boundary. GNU's subshell child is a real
/// fork: execute_in_subshell calls without_job_control (jobs.c:5356),
/// whose delete_all_jobs(0) gives the child an EMPTY job list, and the
/// parent's children are not the child's to reap — a `wait` inside
/// `( )` answers "not a child of this shell" for every parent pid and
/// a bare `wait` there is a no-op. Rubash runs the region in place on
/// the parent's executor, so the parent's child handles and pending
/// reap bookkeeping are swapped out for the body's duration (the body
/// starts with an empty map, like the clone executors get) and
/// restored by restore_flat_subshell; handles the body leaves behind
/// are dropped with the region, except the ones belonging to jobs the
/// restore carries across as stopped (rubash#2836). `depth` is the
/// subshell_depth OUTSIDE the region (the saved state's depth), which
/// is how the restore recognizes its own boundary among the other
/// restore_flat_subshell callers.
#[derive(Debug)]
pub(in crate::executor) struct SubshellProcessSave {
    pub(in crate::executor) depth: usize,
    pub(in crate::executor) background_children: HashMap<u32, crate::fd::SpawnedChild>,
    pub(in crate::executor) pending_job_completions:
        Vec<(u32, i32, Option<i32>, std::time::Instant)>,
    pub(in crate::executor) pending_coproc_retirements: Vec<u32>,
    pub(in crate::executor) procsub_stream_children: HashMap<u32, bool>,
    pub(in crate::executor) forked_procsub_children: std::collections::HashSet<u32>,
}

/// rubash#3071: one apply_temporary_assignments frame's record of the
/// values it actually bound, keyed by the exact assignment word (name
/// as written, cooked value text) that produced each bind, plus the
/// env name the value was bound under. The command's word list rides
/// along as the frame's identity: compose_external_environment may use
/// a record only for the very command whose apply created the frame
/// (its spawns run under that frame), never for a different command
/// that merely executes while the frame is live (a pipeline element
/// composed by the spawner inside a tempenv'd function call — its RHS
/// must expand against the live table, not replay the call's binds).
#[derive(Debug, Default)]
pub(in crate::executor) struct TempenvBoundFrame {
    pub(in crate::executor) words: Vec<String>,
    pub(in crate::executor) records: Vec<(String, String, String, String)>,
}

/// rubash#4190: the element half of a comsub occurrence's identity.
/// Command words are indexed within their command; redirect words are
/// anchored by the physical position of their target token (rubash#4197),
/// which distinguishes two textually identical redirect words without
/// depending on the word's expansion text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::executor) enum ComsubElementSlot {
    CommandWord(u32),
    RedirectWord { line: usize, column: usize },
}

/// rubash#4190: the driver half of a comsub occurrence's identity —
/// stamped by an element's expansion driver around that element's
/// expansion (see the `comsub_site_frame` field). `generation` binds
/// the stamp to one command dispatch: a frame inherited by a cloned
/// child executor (whose dispatches run under later generations) is
/// stale by construction and ignored.
#[derive(Debug, Clone, Copy)]
pub(in crate::executor) struct ComsubSiteFrame {
    pub(in crate::executor) generation: u64,
    /// Element slot within the dispatch.
    pub(in crate::executor) slot: ComsubElementSlot,
    /// The element's physical start line in the enclosing input.
    pub(in crate::executor) line: usize,
}

/// rubash#4190: the dispatch-site half of a comsub occurrence's
/// identity — set immediately before a funnel call (see the
/// `comsub_site_mark` field).
#[derive(Debug, Clone, Copy)]
pub(in crate::executor) struct ComsubSiteMark {
    /// The substitution's enumeration ordinal within its element's
    /// text (0-based, text order over `$(`/backquote spans).
    pub(in crate::executor) ordinal: u32,
    /// Newlines in the element text before this substitution's span.
    pub(in crate::executor) line_offset: usize,
}

/// rubash#4190: a resolved per-occurrence identity for the comsub
/// heredoc plan — frame and mark composed by the funnel that took the
/// mark. `header_line` is the physical line of the occurrence's `<<`
/// (element line + in-element offset), the seed GNU's parse-time
/// gather would have used (make_cmd.c:627's `lineno`).
#[derive(Debug, Clone, Copy)]
pub(in crate::executor) struct ComsubSite {
    pub(in crate::executor) slot: ComsubElementSlot,
    pub(in crate::executor) ordinal: u32,
    pub(in crate::executor) header_line: usize,
}

/// rubash#4325: what an earlier redirect walk of the current command
/// established about one `cmd.redirects` entry, recorded in
/// `Executor::redirect_probe_verdicts` so the command's later walks
/// do not re-run the probe battery for an entry whose verdict is
/// already known (GNU runs ONE do_redirections pass per command —
/// redir.c:237).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RedirectProbeVerdict {
    /// The probe really opened a plain filesystem target (the #3828
    /// File verdict): a later walk treats the position exactly like
    /// its own opened_positions record — the entry's one open stands
    /// and the mirror skips its re-open.
    Opened,
    /// The probe validated a special class whose mirror re-open is a
    /// discarded stand-in with no side effect to repeat (the null /
    /// zero / random / full devices and the synthetic /proc write
    /// classes): the mirror applier may skip its create for the
    /// entry too.
    ProbedInert,
    /// The probe validated the entry, but a later mirror/probe open
    /// may still carry the entry's real effect (a FIFO's rendezvous
    /// open, a net target's connect, an fd-alias re-open, an input
    /// entry's positional probe): only the setup walks skip; the
    /// mirror keeps its own open, except for a plain filesystem input
    /// (`input_open_already_probed`).
    ProbedOther,
}

/// Command executor
#[derive(Debug)]
pub struct Executor {
    /// All mutable shell semantics live here — the fork-copy boundary
    /// (execute_cmd.c:1576 execute_in_subshell / subst.c:7143
    /// command_substitute). Flat subshells and command substitutions clone
    /// it wholesale; fields below are process resources, host wiring, or
    /// per-command/expansion transients that must never be cloned.
    pub(crate) shell_state: ShellState,
    fd_table: FdTable,
    exit_code: i32,
    parse_error_occurred: bool,
    /// rubash#1662: set by the boundary signal dispatch when it aborts a
    /// unit for an untrapped signal in an interactive shell. GNU
    /// classifies that unwind as DISCARD (the reader prompts again with
    /// $? = 128+sig), not as a jump_to_top_level exit; run_source_impl
    /// consumes the mark instead of recording an exit jump.
    signal_discard_pending: bool,
    /// Q6 arm B (single-source classification prototype): set by the
    /// executor's errexit gates (via `errexit_exit`) when the unwind
    /// being raised is an errexit decision rather than a real `exit`
    /// jump; `run_source_impl` consumes it into
    /// `errexit_unwind_armed`. GNU raises the two through the same
    /// jump_to_top_level mechanism (evalstring.c:387-403) but the
    /// reader treats ERREXIT and EXITPROG as different unwinds
    /// (evalstring.c:618-619), so the driver layer needs the fact at
    /// the raise site, not a status re-derivation.
    errexit_unwind_pending: bool,
    /// Q6 arm B: `run_source_impl` records that the unit's ExitCode
    /// unwind was an errexit break. The jump bookkeeping still arms
    /// `exit_jump_pending` exactly as before for its long-standing
    /// consumers (startup-file handling in main.rs, source driver);
    /// the driver layer reads this mark to decompose the unwind kind.
    errexit_unwind_armed: bool,
    /// rubash#2652: the current unit's terminal status was produced
    /// while errexit was suppressed — a CMD_IGNORE_RETURN position
    /// (a non-last &&/|| operand, an if/while/until condition, a `!`
    /// pipeline, or a function/eval body invoked in such a position;
    /// GNU execute_cmd.c's CMD_IGNORE_RETURN propagation,
    /// execute_cmd.c:2703/2829/3803, and the
    /// execute_command_internal ignore_return checks). The
    /// driver-level errexit verdict is a status re-derivation (Q6
    /// arm B) and must not re-fire on such a status: GNU's -e
    /// decision is made per command inside
    /// execute_command_internal (execute_cmd.c:624) and the reader
    /// never re-adjudicates it. Set by
    /// `with_errexit_suppressed` when a suppressed execution
    /// leaves a nonzero status; cleared by `run_source_impl` at
    /// each outermost unit's entry so it never leaks across units.
    errexit_suppressed_terminal: Cell<bool>,
    /// Q6 arm B: `run_source_impl` records that the unit ended in a
    /// signal discard, so the grouped driver loop can surface the
    /// fact per group (the pending itself is consumed inside
    /// run_source_impl and never reached the classification).
    unit_signal_discard: bool,
    /// rubash#2810: `run_source_impl` records that the unit ended in a
    /// cooperative cancellation — the host's [`api::CancelToken`]
    /// tripped an engine safe point and unwound the unit with
    /// `ExecuteError::HostCancelled`. Taken per unit like
    /// `unit_signal_discard` so the run reports the distinct
    /// cancellation classification (api `Flow::Cancelled` /
    /// `RunClassification::cancelled`) instead of folding into a
    /// plain status or a spoofed signal verdict.
    unit_cancelled: bool,
    /// rubash#2794: the unit's terminal word-expansion error was
    /// adjudicated an interactive DISCARD — the FATAL class
    /// (`${var:?}`, nounset unbound, bad @-transform) took
    /// subst.c:10416-10418's error branch at its raise point
    /// instead of the fatal FORCE_EOF branch. The raise points
    /// note it where the adjudication is made
    /// (`note_unit_expansion_error_discard`); the driver layer
    /// takes it per unit like `unit_signal_discard`, so the run
    /// classification can carry the discard fact the fate alone
    /// (status 1, Completed) cannot express.
    unit_expansion_error_discard: bool,
    /// rubash#2233, generalized by rubash#2346: set by the signal
    /// dispatch when an untrapped terminating signal is delivered on a
    /// path GNU settles through termsig_handler (sig.c:590): the termsig
    /// path does not discard and does not exit with a plain status — it
    /// saves history, hangs up every job for an interactive SIGHUP
    /// (jobs.c:1783 hangup_all_jobs), runs the EXIT trap, and dies BY
    /// the signal (sig.c:649-667 kill_shell: restore SIG_DFL, re-raise).
    /// The dispatch cannot run that funnel mid-unwind, so it records
    /// the signal here and unwinds exit-class with 128+sig;
    /// script_driver::finish_shell consumes the mark, runs the funnel
    /// in GNU's order, and performs the signal death at the end.
    /// (Originally SIGHUP-only under #2233; the audit showed TERM, INT
    /// and USR1 took the plain-exit path instead — same funnel, so the
    /// mark now carries the signal number.)
    termsig_death_pending: Option<i32>,
    /// rubash#2352: the exit status the EXIT trap must observe when
    /// the termsig-death mark above is consumed — GNU trap.c:1036
    /// run_exit_trap: `trap_saved_exit_value = last_command_exit_value`,
    /// and nothing on the sig.c:590 termsig path overwrites that
    /// value with 128+sig before the trap runs. Captured at every
    /// site that sets the mark, from the pre-overwrite exit_code (at
    /// a boundary or blocked-wait drain that IS the last completed
    /// command's status; for an ancestor-lane delivery the dispatch
    /// replaces it with the entry's sender-status snapshot, the
    /// pre-carrier value GNU's preempted wait never overwrites).
    /// Taken alongside the mark by script_driver::finish_shell, its
    /// sole consumer; parked with the mark across contained-child
    /// spans (executor/external_finish.rs).
    termsig_death_trap_status: Option<i32>,
    /// rubash#3401 (face 1): the command-substitution conduit. A
    /// comsub clone shares this process, so the flat-layer guard in
    /// `observe_signals_while_blocked` never lets it drain the shared
    /// mailbox — and its own trap table is reset for the subshell
    /// child, so it could never adjudicate a termsig death against
    /// the parent's EXIT trap anyway. The clone therefore acts as a
    /// conduit, not a judge: while `comsub_drain_permit` is set (the
    /// body span) its blocked-wait drain notices a delivery whose
    /// parent-side verdict is death, records the raw signal in
    /// `comsub_termsig_pending`, and aborts the wait; the teardown
    /// hands the signal to the parent, which adjudicates it against
    /// its own table. `comsub_parent_exit_armed` snapshots the
    /// parent's EXIT-trap presence at clone build (propagated through
    /// nesting: a nested clone inherits the outer clone's snapshot,
    /// so a grandchild still knows the top shell is armed).
    comsub_drain_permit: Cell<bool>,
    comsub_parent_exit_armed: Cell<bool>,
    comsub_termsig_pending: Cell<Option<i32>>,
    comsub_untrapped_termsig_pending: Cell<Option<i32>>,
    /// GNU exit.def:52 (sourced_logout): ~/.bash_logout runs at most once
    /// per shell process (bash_logout, exit.def:156-166).
    bash_logout_sourced: bool,
    shell_pid: u32,
    /// rubash#1095: the subshell level this process's own pid answers for
    /// $BASHPID. GNU variables.c:1511 get_bashpid is getpid() — every fork
    /// level is a fresh pid. Rubash shares one pid across in-process
    /// subshells and fakes distinctness with pid + depth, but a spawned
    /// async wrapper (compound_exec.rs) already IS GNU's single
    /// async/subshell fork (execute_cmd.c:701): its pid is the level the
    /// spawn realized, so BASHPID = pid + depth.saturating_sub(origin)
    /// with origin = 0 for ordinary shells.
    bashpid_origin_depth: usize,
    owns_signal_mailbox: bool,
    /// rubash#2084: root executors (every `Executor::new` that is not
    /// the process-exit form) hold a share of the process signal
    /// policy from birth: the first share of an era snapshots the
    /// host's kernel dispositions, and the last share's Drop restores
    /// them. The process umask is restored conditionally alongside
    /// (see the Drop impl): `birth_process_umask` is the process
    /// value at this executor's birth, `session_set_umask` the last
    /// value this executor's `umask` builtin set, if any. Fork copies
    /// and process-exit executors hold no share and carry `None`s.
    owns_session_process_state: bool,
    birth_process_umask: Option<u32>,
    session_set_umask: Option<u32>,
    /// startup21: true when this Executor is the process's outermost one
    /// AND the process exits immediately after it drops (main.rs sets it
    /// for the run_main executor). The Drop-time process-environment
    /// restore (env diff plus one putenv per startup variable, ~0.45ms)
    /// models "an in-process child leaves its parent's process env
    /// untouched" (rubash#182, see the command_substitution.rs child
    /// executor) — at real process exit nothing can observe the process
    /// environment anymore, so the restore is skipped. Embedded/child
    /// executors keep the restore.
    /// Definition sites of functions received from the parent shell, placed
    /// when the `-c` source starts (fork_functions).
    pending_fork_definitions: fork_functions::PendingForkDefinitions,
    is_process_exit_executor: bool,
    background_children: HashMap<u32, crate::fd::SpawnedChild>,
    /// rubash#2897: stack of child-process state set aside by nested
    /// in-place `( )` regions (see SubshellProcessSave). Pushed at the
    /// region entries, popped by restore_flat_subshell when the saved
    /// state's depth matches the top entry's tag.
    subshell_process_saves: Vec<SubshellProcessSave>,
    /// rubash#2179: writer threads feeding output process-substitution
    /// consumers (external_setup::spawn_output_process_substitution_child).
    /// The feed is the shell's half of the substitution rendezvous: in
    /// GNU the producer's bytes enter the live pipe during the command
    /// itself (subst.c:6362 process_substitute forks the consumer at
    /// materialization), so at shell exit nothing remains to deliver.
    /// Rubash's deferred feed must therefore be COMPLETED, not
    /// abandoned, before this executor's process lifetime ends —
    /// drain_procsub_feeds joins these threads, and Drop plus the
    /// image-replacement paths call it. Finished handles are pruned at
    /// the next spawn so a long-lived shell does not accumulate them.
    procsub_feed_handles: Vec<std::thread::JoinHandle<()>>,
    /// Active redirect carriers only. GNU subst.c:6362 process_substitute
    /// exposes a pipe even while we stage bytes for a deferred consumer.
    output_procsub_carriers: std::collections::HashSet<PathBuf>,
    /// Child-facing pipes and their already-open output carriers for
    /// the next foreground spawn, alongside external_stdio_outcome.
    procsub_captures: Vec<(os_pipe::PipeReader, File)>,
    /// rubash#1952: pids spawned as streamed input process
    /// substitutions (real children in background_children), mapped
    /// to whether the boundary reap has spent its one bounded grace
    /// wait for the pid (see refresh_background_jobs_impl).
    procsub_stream_children: HashMap<u32, bool>,
    /// Process substitutions that GNU starts in a forked child, not in the
    /// shell: the redirections of an external command (execute_cmd.c:5771
    /// execute_disk_command) and everything in a pipeline element
    /// (execute_cmd.c:2620 execute_pipeline). `wait` does not see them.
    forked_procsub_children: std::collections::HashSet<u32>,
    /// Background-job completions the boundary reap has already
    /// observed (try_wait returned) but whose job-table visibility is
    /// deferred to the next GNU observation point — a foreground
    /// process wait, an explicit wait/fg, job control on a terminal,
    /// or the SIGCHLD-delivery aging below (jobs.c waitchld lag; see
    /// refresh_background_jobs in job_builtins.rs). Entries are
    /// (pid, flattened status, killing signal, first-seen instant):
    /// the instant the sweep first reaped the child, which the aging
    /// arm of apply_pending_job_completions measures (rubash#2769).
    pending_job_completions: Vec<(u32, i32, Option<i32>, std::time::Instant)>,
    /// rubash#2053/#2057: coproc pids whose completion has been
    /// applied (status recorded in completed_statuses) but whose
    /// retirement — coproc_unsetvars + endpoint close, GNU's
    /// coproc_reap via coproc_dispose — is deferred to a disposal
    /// point. GNU separates the reap from the disposal: waitchld
    /// records the status asynchronously (execute_cmd.c:2326
    /// coproc_setstatus), while coproc_reap runs from
    /// cleanup_dead_jobs, whose non-interactive callers are the
    /// notify_and_cleanup inside a foreground wait_for (jobs.c:3385),
    /// the wait/jobs builtins, and stream end — never a bare command
    /// boundary. Retiring at the boundary that merely RECORDED the
    /// completion unbinds <name>/<name>_PID before the next command
    /// expands, stealing a `wait $C_PID` operand (bare wait reports
    /// 0 instead of the recorded status) or a `{C[1]}` redirect
    /// operand (ambiguous redirect).
    pending_coproc_retirements: Vec<u32>,
    /// rubash#1528: deferred `time` reports for timed coproc commands.
    /// GNU times a coproc like any async job — the interval is the
    /// job's lifetime (spawn to completion) and the report prints when
    /// the completion is noticed (at `wait` or a later command
    /// boundary), not when the spawn returns. Entries are
    /// (pid, start stamp, posix_format), flushed by
    /// flush_timed_coproc_report when the job's completion is applied.
    pending_timed_coproc_reports: Vec<(u32, read_helpers::TimeCommandStart, bool)>,
    /// rubash#1528: the reap instant of a timed coproc, recorded when
    /// the boundary sweep's try_wait first observes the death (GNU
    /// waitchld stamps the job timeval at reap, not at notice). Keyed
    /// by pid, consumed by flush_timed_coproc_report.
    timed_coproc_death_instants: std::collections::HashMap<u32, std::time::Instant>,
    /// The (execute_generation, reader_command_line,
    /// foreground_wait_count) mark as of the previous
    /// refresh_background_jobs call; an observation point has occurred
    /// when the current mark differs in any component.
    reap_prev_mark: Cell<(u64, Option<usize>, u64)>,
    /// Bumped once per fresh reader-level execute_ast run.
    execute_generation: Cell<u64>,
    /// Count of foreground external processes this executor has
    /// blocked in wait() for (GNU wait_for reaps background children
    /// while it blocks, jobs.c:3064 — an observation point).
    foreground_wait_count: Cell<u64>,
    /// Count of wait_for-grade foreground blocks only: a real or
    /// emulated forked child's wait. GNU's coproc disposal points are
    /// the notify_and_cleanup inside wait_for (jobs.c:3385) and
    /// stop_pipeline after a forked command — a blocking builtin
    /// `read` is NOT one (rubash#2053), so it bumps
    /// foreground_wait_count (publishing the reap records its SIGCHLD
    /// window collected) but never this count. The retirement flush
    /// in refresh_background_jobs keys on this count, so a pipe read
    /// cannot retire a dead sibling coproc before the next command
    /// expands its name (the named-coproc fd race).
    disposal_wait_count: Cell<u64>,
    /// disposal_wait_count as of the previous refresh_background_jobs
    /// call; a disposal point has occurred when it moved.
    disposal_prev_mark: Cell<u64>,
    /// Coproc pids whose stdout pipe reached EOF during a blocking
    /// `read` in the current command list. At the next fresh-read line
    /// boundary (`parse.y:2533` `notify_and_cleanup` ->
    /// `cleanup_dead_jobs` -> `coproc_reap`), only those drained coprocs
    /// may retire: a line read that stopped at its delimiter can leave
    /// more producer bytes in the pipe, so it is only a reap-publication
    /// window, not evidence that disposal is safe (rubash#2053,
    /// rubash#3633 / rubash#4088).
    pipe_read_drained_coprocs: Vec<u32>,
    /// A pipe `read` reached EOF since the previous
    /// refresh_background_jobs call. Only then can a streamed procsub
    /// producer be closing its pipe on the way out; a read that stopped
    /// at its delimiter says nothing about the producer's exit.
    pipe_read_saw_eof: Cell<bool>,
    coproc_stderr_forwarders: HashMap<u32, std::thread::JoinHandle<Result<(), std::io::Error>>>,
    /// Assignment-RHS output process substitutions awaiting their
    /// finish, in materialization order (GNU forks left-to-right
    /// and the bodies' observable effects order the same way,
    /// rubash#1523). Keyed by the `/dev/fd/N` word form.
    assignment_output_process_substitutions: Vec<(String, String)>,
    /// rubash#1691: backing temp files of assignment-RHS INPUT process
    /// substitutions, in materialization order. The fd word's payload
    /// lives in the stream registry, but the on-disk carrier is only
    /// owned by this list — it is drained (files removed) at the same
    /// per-command finish as the output queue above, which is the
    /// lifetime GNU gives the substitution's fd (dead by the next
    /// command). Before this list existed the paths were discarded at
    /// the write site and the files leaked in $TMPDIR for the shell's
    /// whole lifetime.
    assignment_input_process_substitution_files: Vec<PathBuf>,
    /// rubash#1692: while a simple command's tempenv is being applied
    /// and its class (builtin/function vs disk command) is not yet
    /// known, locale-family binds are recorded in
    /// `deferred_locale_assignment_binds` instead of running GNU's
    /// setlocale attempt: GNU binds tempenv only for builtin/function
    /// commands (assign_in_env makes a child-env entry for disk
    /// commands, never a shell binding, so a bad tempenv locale warns
    /// only when the binding is restored afterwards). The dispatch
    /// flushes the deferred binds when the command turns out to bind,
    /// and drops them when it does not.
    defer_locale_assignment_warnings: Cell<bool>,
    deferred_locale_assignment_binds: Vec<String>,
    /// rubash#1525: set by execute_external so the simple-command
    /// funnel can tell which completion-write class a command fell
    /// into (GNU execute_cmd.c: the tempenv of a disk command is
    /// consumed into the child's environment, so the parent's
    /// set_pipestatus_from_exit write lands in the real cell;
    /// builtin/function/null commands write against the still-bound
    /// tempenv cell). Saved/restored around each dispatch so nested
    /// commands cannot leak their class into the enclosing one.
    external_dispatch_ran: Cell<bool>,
    /// rubash#2124: fds the simple-command dispatch bind
    /// (bind_simple_command_net_inputs) has bound to a connected
    /// /dev/tcp|udp stream for the command currently executing. The
    /// read builtin's own net serve consults this so a winning net
    /// input is connected exactly once — by the bind, not again by
    /// the serve. Entries are pushed by the bind and removed by its
    /// restore, so the set is empty outside a bound dispatch.
    dispatch_net_bound_fds: Vec<u32>,
    /// rubash#1525: set by the simple-command funnel when it has
    /// already performed this command's PIPESTATUS completion write
    /// against the still-bound tempenv cell; the ast_exec loop's
    /// post-command write consumes (and clears) it instead of
    /// writing a second time against the restored cell.
    pipestatus_write_absorbed: Cell<bool>,
    /// rubash#1525: the (shape, vector) snapshot apply_temporary_
    /// assignments recorded for the innermost PIPESTATUS tempenv
    /// binding, mirrored for promote_tempenv_locals: a promoted
    /// tempenv PIPESTATUS becomes a frame local whose frame-restore
    /// snapshot must hold the pre-tempenv shape, not the tempenv
    /// shape. Cleared by the restore that consumes the snapshot.
    tempenv_pipestatus_state: Option<String>,
    /// rubash#545 (cell 2): `/dev/fd/N` input-procsub word fds created by
    /// the command CURRENTLY executing. GNU closes a process substitution's
    /// fd (and reaps its process) when the creating command finishes
    /// (subst.c), so an array element or variable carrying the `/dev/fd/N`
    /// STRING holds a dead path afterwards. execute_materialized_command
    /// snapshots this vec's length at entry and closes the delta at the
    /// command's end.
    command_scoped_procsub_input_fds: Vec<u32>,
    /// rubash#545 (cell 3): `>(...)` operands realized for a `[[ ]]`
    /// command. The body runs at the command's end, reading the temp
    /// carrier (the same finish the simple-command path gives output
    /// process substitutions).
    conditional_output_procsubs: Vec<(std::path::PathBuf, String, Option<usize>)>,
    /// rubash#2131: the redirection list of the `[[ ]]` command
    /// currently evaluating, stashed by
    /// execute_conditional_command_with_redirects for the fd-alias
    /// sync's own-redirect overlay: `[[ ]]` binds only its fds 1/2
    /// (bind_conditional_stdio_redirects), so its fd-0 binding never
    /// reaches the fd table, and the evaluator runs through no
    /// CommandNode the sync could read the list from. Saved and
    /// restored around the evaluation like the fd 1/2 entries.
    current_conditional_redirects: Option<Vec<crate::parser::Redirect>>,
    pending_scalar_assignment: bool,
    suppress_errexit: usize,
    /// rubash#3605: GNU's `comsub_ignore_return` (execute_cmd.c:252)
    /// counter — raised while expanding the words of a
    /// CMD_IGNORE_RETURN-flagged simple command (execute_cmd.c:4616)
    /// and a flagged `[[ ]]`'s operand words (execute_cmd.c:4012,
    /// :4060, :4067), so a command substitution spawned inside an
    /// inverted/exempt expansion stamps CMD_IGNORE_RETURN on every
    /// command its parse_and_execute loop yields
    /// (builtins/evalstring.c:496) — `! x=$(set -e; false; echo hi)`
    /// prints hi. Rubash raises it wherever suppress_errexit covers
    /// word expansion; the comsub boundary consumes it instead of
    /// clearing the child's inherited suppression.
    comsub_ignore_return: usize,
    /// rubash#1563: depth of GNU's CMD_IGNORE_RETURN clearing frame for
    /// eval/source (execute_cmd.c:5004-5016): when the builtin is
    /// dispatched under CMD_IGNORE_RETURN outside a subshell environment,
    /// execute_builtin unwind-protects exit_immediately_on_error, sets it
    /// to 0 for the body's duration and raises builtin_ignoring_errexit
    /// (which flags.c:262 consults, so a `set -e` inside the body updates
    /// the option without re-arming the print-time exit). While this is
    /// nonzero, exit_immediately_on_error() reads false even with the
    /// errexit option on — the eval/source bodies in `eval '...' || true`
    /// therefore survive a DISCARD-class diagnostic GNU only prints.
    pub(crate) errexit_ignore_frame: usize,
    /// rubash#1563: the stack of live parse_and_execute frames (eval
    /// strings and sourced files), each entry the subshell_depth at
    /// which the frame was entered. GNU's parse_and_execute DISCARD
    /// catch (builtins/evalstring.c:423-450) folds the pre-set
    /// EX_BADUSAGE 2 to EXECUTION_FAILURE; the catch that receives a
    /// DISCARD is the innermost one whose environment is still current,
    /// and a `( )` region entered since the frame installs
    /// execute_in_subshell's preserving catch instead
    /// (execute_cmd.c:1821-1825) — the entry-depth snapshot models that
    /// barrier: inside such a region the current depth differs from the
    /// entry and the fold must not fire.
    pub(crate) parse_and_execute_frames: Vec<usize>,
    /// GNU execute_cmd.c:273 `executing_command_builtin`: set while a
    /// command runs as the argument of the `command` builtin
    /// (execute_cmd.c:4732-4736 wraps the CMD_COMMAND_BUILTIN re-dispatch,
    /// execute_cmd.c:5096 the `command` builtin itself). Read by the
    /// eval/source parse-error containment: evalstring.c:590 suppresses
    /// the posix ERREXIT for `command eval '...broken...'` — errors8.sub
    /// `command eval '( '` must not exit the shell.
    command_builtin_depth: usize,
    /// GNU builtins/builtin.def: the wrapped command runs under the
    /// `builtin` builtin's dispatch. A redirect-only `exec` reached
    /// through it is a one-shot redirection for that command only, not
    /// the persistent form plain `exec` performs (rubash#1412).
    /// execute_builtin_direct_command raises this around its `exec` and
    /// `command` arms; execute_exec snapshots and restores the fd state
    /// for its no-operand paths while it is non-zero.
    builtin_wrapper_depth: usize,
    /// rubash#3917: non-zero while a compound command's redirect
    /// bracket (with_command_input_redirects_scoped) is executing
    /// its body. GNU runs such a body with the compound's
    /// redirections applied and undoes them when the command
    /// finishes (RX_UNDOABLE); this executor restores the fd TABLE
    /// only, so a persistent `exec` inside the body must not place
    /// files onto kernel descriptors — the placement would outlive
    /// the bracket and corrupt the outer scope (PR #3930 review:
    /// the issue3403 census regressions). Consulted by the
    /// placement arming guard in execute_stdio_only_exec_redirect.
    compound_redirect_scope_depth: usize,
    /// rubash#3991: the undo-save slots the numbered-input binder
    /// just materialized into the fd table for the current compound
    /// list, keyed by the list's identity (redirects buffer
    /// address + length): (address, length, saves by entry index).
    /// A compound list is bound by two binder passes (numbered
    /// inputs, outputs) whose order varies by face — a function
    /// call binds its outputs through a separate wrapper from its
    /// inputs — and GNU's ONE walk claims each undo save exactly
    /// once, against the pre-list descriptor space. Whichever
    /// binder runs first claims the saves against the pre-list
    /// table, materializes them, and records them here; the
    /// sibling binder, recognizing the same list, claims nothing
    /// (a second claim would be computed against a table already
    /// holding the first binder's saves and land on a different
    /// slot). Both binder restores clear the field. None outside
    /// that bracket.
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    compound_binder_saves: Option<(usize, usize, Vec<(usize, u32, u32)>)>,
    /// rubash#3998 (rework): the fd slots the CURRENT exec walk
    /// (execute_stdio_only_exec_redirect) has materialized as undo
    /// saves into the fd table. A walk save is walk-local currency
    /// — the wrapper disposes it when the list stands — so it is
    /// not a genuine holder of the descriptor its endpoint aliases,
    /// and close_orphaned_process_fd's still-referenced scan must
    /// not let it defer the kernel close of an orphaned stdio
    /// descriptor (a save of fd 1 clones the symbolic Stdout
    /// endpoint, whose OS identity IS process descriptor 1). The
    /// registration-as-identity rule, twin of the procsub ledger
    /// check in close_persistent_output_fd. Armed empty by the
    /// exec wrapper and restored on exit, so it names exactly the
    /// live walk's saves; compound brackets' saves are scope
    /// restore state, not walk currency, and are never recorded
    /// here.
    exec_walk_save_slots: Vec<u32>,
    /// rubash#4044: depth of SCOPED exec-redirect walks currently
    /// running (execute_stdio_only_exec_redirect with
    /// place_persistent=false — `builtin exec`, an exec inside a
    /// compound redirect bracket, or a nested-context exec routed
    /// through execute_stdio_only_exec_redirect_scoped). A scoped
    /// walk restores only the fd TABLE on exit (the wrapper replays
    /// saved_fd_table), so a kernel close inside it is irreversible
    /// corruption of the outer scope's descriptors — the same
    /// table-only-restore invariant close_orphaned_process_fd's
    /// process-scope gate carries.
    exec_scoped_redirect_walk_depth: u32,
    /// GNU `command -p` (builtins/command.def CDESC_STDPATH): the
    /// standard path for the re-dispatched command's OWN lookup only.
    /// Set for the duration of the re-dispatch and consulted by the
    /// simple-command execution lookup; the shell's $PATH variable —
    /// and therefore child environments and nested builtins' PATH
    /// reads — is never mutated (rubash#1047).
    standard_path_scope: Option<String>,
    debug_trap_running: bool,
    /// rubash#2969: true only while the DEBUG trap ACTION's own AST
    /// executes (the execute_ast call in run_debug_trap). Distinct from
    /// debug_trap_running, which also covers debugger consults whose
    /// evaluations rely on the re-entrancy flag: a break/continue
    /// defers to the pending loop-control flags only when it is part
    /// of the action itself (GNU assigns `breaking`/`continuing` for
    /// the action's commands); debugger-typed evaluations and
    /// breakpoint conditions are a separate principal whose
    /// break/continue keeps the unwind channel (debugger design 5.3:
    /// a condition that unwinds is a failed condition; a typed
    /// `break 1` preempts the pending command like script text).
    debug_action_running: bool,
    /// GNU trap.c:1286 + builtins/fc.def:540: `fc` suppresses verbose
    /// echo for DEBUG trap actions while re-executing the edited list.
    pub(in crate::executor) suppress_debug_trap_verbose: std::cell::Cell<bool>,
    /// rubash#375: parse-once cache for the DEBUG trap action. GNU parses a
    /// trap action once at `trap` invocation (trap.c read_trap_action) and
    /// runs the cached parse per firing; re-tokenizing + re-parsing the same
    /// action text on every firing (measured 12.5µs x 6002 firings in the
    /// bats_debug_trap lane) is dead work. Key = the alias-spliced action
    /// text (the exact bytes tokenize sees) plus the ambient extglob gate
    /// and the alias-table state the splice ran under, value = the parsed
    /// AST. During a firing the AST is TAKEN out of the cell (the per-firing
    /// `command.line` stamp mutates it), executed, and put back — a stable
    /// action text pays zero clones and zero parses per firing. Any change
    /// to the spliced text (trap re-set, alias-table change feeding the
    /// splice) misses and re-parses. The trailing bool is the extglob gate
    /// the miss path's tokenize left behind, replayed on hits so a skipped
    /// re-lex leaves the same ambient state.
    debug_trap_action_cache:
        std::cell::RefCell<Option<(DebugTrapCacheKey, crate::parser::Ast, i64, bool)>>,
    /// rubash#2828: bounded content-keyed parse cache for runtime text
    /// re-parsed by `eval`, non-DEBUG `trap` actions, and `source` (the
    /// DEBUG action keeps the zero-clone single-slot above because it is
    /// the per-command hot path). The key carries the exact bytes the
    /// tokenize sees plus every parser-affecting input — line offset,
    /// posix/extglob gates, `expand_aliases`, and the alias-table
    /// generation — so an `alias`/`unalias`/BASH_ALIASES mutation between
    /// two identical texts can never serve a stale AST.
    runtime_parse_cache: std::cell::RefCell<RuntimeParseCache>,
    /// WP-3 (1.5.0 debugger design 4.4): the attached debug
    /// session's driver, consulted through the DEBUG-trap funnel
    /// (`run_debug_trap`). `None` on every executor but the
    /// session's owner — child executors (command substitution,
    /// pipeline stages) never inherit it, so no stop can fire
    /// inside a synthesized frame (DE-12's frame model is a later
    /// work package).
    debug_driver: Option<crate::debugger::SessionDriver>,
    /// WP-8 (debugger design 5.1): the file identity the next
    /// `run_source_impl` unit belongs to, when that unit is backed
    /// by a real file. Set by the two file-backed group drivers
    /// (the grouped script reader and the `source` builtin's
    /// incomplete-group arm) immediately before they hand a unit
    /// over; `run_source_impl` takes it at entry and registers the
    /// parsed unit's syntax view with the attached session under
    /// exactly this identity — the same string the engine puts on
    /// the BASH_SOURCE stack for the unit. Synthetic units (eval
    /// strings, -c text, trap actions) never set it, so they never
    /// register a view.
    pub(crate) debug_syntax_unit_file: Option<String>,
    return_trap_running: bool,
    signal_trap_running: bool,
    /// The last value written to the session environment's
    /// __RUBASH_CURRENT_LINE carrier (None = never written by this
    /// executor; rubash#4205 moved the carrier off the OS environment
    /// into `session_env`). The stamp path skips the write only when this
    /// equals the newly stamped value; direct map writers (ambient-line
    /// restores) never touch the session view, so the comparison must be
    /// against what WE wrote, not against the map value (rubash perf12:
    /// the map-value gate produced stale alias/declare line numbers after
    /// an ambient restore).
    line_session_env_value: std::cell::Cell<Option<usize>>,
    /// The last value written to the session environment's
    /// __RUBASH_CURRENT_FILE carrier (None = never written). Twin of
    /// `line_session_env_value` for the file half of the diagnostic frame
    /// stamp (rubash#3035): `stamp_current_file` skips the write when
    /// this equals the newly computed frame file, and skips the removal
    /// when it is already None.
    file_session_env_value: std::cell::RefCell<Option<String>>,
    /// #682 stamped-by-caller contract: the execute_ast command loop stamps
    /// `__RUBASH_CURRENT_LINE`/`__RUBASH_CMD_START_LINE` for the node it is
    /// about to dispatch (GNU stamps line_number once per command,
    /// execute_cmd.c SET_LINE_NUMBER); the funnel's own re-stamp recomputes
    /// the identical value from the same node and the same ambient line, so
    /// when this flag is set the funnel skips its copy. Only the ast_exec
    /// loop sets it — immediately before its funnel call, and only when no
    /// DEBUG fire / debugger seam ran this iteration (a trap action leaves
    /// its own lines behind, and the funnel's re-stamp is then GNU's
    /// post-trap SET_LINE_NUMBER and must run). Consumed on entry, so a
    /// nested execute_command always stamps normally.
    pre_stamped_line: std::cell::Cell<bool>,
    /// The background direct-spawn eligibility gate (#809) expands the async
    /// command's words in the PARENT as a probe; GNU expands the forked
    /// child's words inside the child, so the parent never observes a
    /// failglob verdict. While this flag is set, `report_failglob` stays
    /// silent — the wrapper fallback re-expands in the child and reports
    /// exactly once, and the gate restores the expansion latches so the
    /// parent-side discard never swallows the rest of the launch line
    /// (`set -- /no/such/*.zzz & echo BG_after` lost its echo, 753.11).
    /// Held behind an `Rc` so the RAII probe guard
    /// (`compound_exec::ExpansionProbeGuard`, rubash#2585) can hold a
    /// handle across the `&mut self` expansion call it brackets.
    expansion_probe_active: std::rc::Rc<std::cell::Cell<bool>>,
    /// GNU trap.c SIG_INPROGRESS: _run_trap_internal marks a trap
    /// in-progress before executing its action, and run_error_trap refuses
    /// to re-enter while it is set — an ERR trap action that itself fails
    /// must not recursively re-trigger the ERR trap (niubash #121). The
    /// err_trap_line stamp is gated on it too (SET_LINE_NUMBER skips the
    /// update while the trap runs, execute_cmd.c:295).
    error_trap_running: bool,
    /// The EXIT trap action's execution window (trap.c:1027
    /// run_exit_trap sets running_trap for the action's duration).
    /// Consulted by the DEBUG funnel for exactly one thing: while ANY
    /// trap action runs, BASH_COMMAND stays frozen at the last
    /// non-trap command (execute_cmd.c:4498 refreshes
    /// the_printed_command_except_trap only when running_trap == 0).
    /// It is NOT a DEBUG-firing gate: execute_cmd.c:4506 calls
    /// run_debug_trap unconditionally for simple commands, so
    /// commands inside the EXIT action DO take DEBUG firings —
    /// wearing the frozen command (rubash#2482 face a).
    exit_trap_running: bool,
    /// Depth of `parse_and_execute` units carrying SEVAL_NOHIST that
    /// reach the evaluator through execute_eval_source (the `eval`
    /// builtin and the other string-unit funnels). GNU
    /// builtins/evalstring.c:291-292 disables history remembering for
    /// such a unit's duration (bashhist.c:297-302
    /// bash_history_disable) and the parse_prologue unwind protect
    /// restores it afterwards, so a `history -s` inside the unit
    /// appends WITHOUT popping the last recorded line
    /// (builtins/history.def:435-439 push_history gates the pop on
    /// remember_on_history). Trap actions run under the same flag
    /// (trap.c:494/1069/1195) but are tracked by their own
    /// *_trap_running windows; history_exec consults both faces
    /// (rubash#2824).
    nohist_parse_depth: std::cell::Cell<u32>,
    /// rubash#2482 face b: the subshell_depth at which a pipeline
    /// stage's root `( )` element was dispatched (set by
    /// execute_compound_pipeline_stage on the stage clone, cleared
    /// when the element's execute_command returns). GNU dispatches a
    /// pipeline element from execute_pipeline — there is no wait_for
    /// frame for the element itself, so the execute_command tail's
    /// wait-side ERR adjudication (the :769 model) must not fire for
    /// the element's own completion; nested `( )` commands inside the
    /// body run at a greater subshell_depth and keep their fire.
    subshell_element_root_depth: std::cell::Cell<Option<usize>>,
    /// GNU execute_cmd.c:1799-1806 (execute_in_subshell): a user-subshell
    /// child whose whole body is a single simple or subshell command marks
    /// that body CMD_NO_FORK; execute_cmd.c:662-663 then dispatches a
    /// subshell body IN PLACE — no make_child, no wait_for, and therefore
    /// no :769 run_error_trap in that frame. The forkless engine runs every
    /// `( )` body in place already, so the frame boundary that GNU erased
    /// is exactly the enclosing subshell whose body is one subshell
    /// command: while this flag is set, a failing subshell command's
    /// aggregate ERR adjudication is suppressed (rubash#720 form 1,
    /// `( (false) )` fires 2 not 3).
    subshell_fork_collapse: std::cell::Cell<bool>,
    /// GNU trap.c:124 trap_saved_exit_value — the shell status snapshot
    /// _run_trap_internal (trap.c:367) takes before running a trap action.
    /// get_exitstat (builtins/common.c:519, POSIX interp 1602) resolves a
    /// bare `exit` inside a trap action to this value when the exit runs at
    /// the trap's own function/source nesting level (the level recorded at
    /// fire time, trap.c:383) and the immediate trap is not DEBUG —
    /// commands inside the action cannot change the bare-exit status.
    /// None outside trap actions. rubash#524.
    trap_saved_exit_value: Option<i32>,
    /// GNU trap.c:383 trap_return_context — the function + source nesting
    /// depth at the moment the current trap action was fired.
    trap_saved_exit_context: usize,
    /// GNU builtins/exec.def exec_builtin + execute_cmd.c:6126 shell_execve:
    /// a successful `exec command` replaces the shell image and never takes
    /// the exit path, so the EXIT trap does not run (shell.c:985 exit_shell
    /// -> run_exit_trap is bypassed entirely). trap.c:1440
    /// reset_or_restore_signal_handlers clears SIG_TRAPPED for the exit trap
    /// (keeping the string) before shell_execve, so a post-reset execve
    /// failure also exits without the trap — only the pre-reset search
    /// failure (command == 0 -> sh_notfound -> failed_exec) keeps it.
    /// Rubash cannot execve, so it spawns the replacement and unwinds with
    /// its status; this latch tells the exit-trap choke point to skip the
    /// action on that unwind (rubash#1012).
    exec_replaced: bool,
    /// rubash#1461: an in-process subshell layer was killed by a signal
    /// (a `kill` to that layer's fake BASHPID, intercepted in
    /// execute_kill): (subshell_depth of the dead layer, signal). The
    /// subshell boundary that owns the depth consumes it — it skips the
    /// layer's EXIT trap (a signal-killed GNU process runs none) and
    /// queues the parent-side death notice.
    subshell_signal_death: Option<(usize, i32)>,
    /// rubash#1639: a foreground wait adjudicated an untrapped SIGINT
    /// job death for an interactive reader session (the wait sites in
    /// trap_exec/external_inner set this; exit_code already holds
    /// 130). The list executor converts it to
    /// ExecuteError::SigintUnwind at the next command boundary,
    /// discarding the rest of the current command line in every frame
    /// (GNU wait_for's throw_to_top_level). Transient per-command
    /// state: set only by a wait, consumed by the boundary that
    /// immediately follows it.
    fg_sigint_unwind: bool,
    /// rubash#2810: the host's cooperative cancellation token — the
    /// engine's read end of `api::CancelToken`. `None` means no token
    /// was installed: every safe point's poll is then a single
    /// `Option` branch, the zero-cost "token unset" path. Command-
    /// substitution fork copies inherit the handle (their body is the
    /// same host run); process-fresh executors (respawn children)
    /// construct with `None` and never observe it.
    cancel_token: Option<crate::api::CancelToken>,
    /// rubash#2838: GNU jobs.c:4335-4343 set_job_status_and_cleanup —
    /// a foreground job stopped by SIGTSTP while `loop_level > 0`
    /// sets `breaking = loop_level` ("Suspending a job with SIGTSTP
    /// breaks all active loops"). A counter, not a bool: each
    /// enclosing loop driver consumes one level post-body (GNU
    /// execute_cmd.c:3108 for, :3277 arith-for, :3840 while/until,
    /// :3609 select) and the while/until test-side exit consumes one
    /// (:3819/:3827), so a stop inside N nested loops abandons all N.
    /// Only SIGTSTP sets it — SIGTTIN/SIGTTOU stops never do, and
    /// SIGINT is a separate arm (jobs.c:3316-3336). Set only by the
    /// job-control foreground wait; `loop_depth` is already 0 inside
    /// functions and subshells (GNU execute_cmd.c:5359/:1642), so the
    /// depth read at the wait is `subshell_saved_loop_depth + live
    /// loop_depth` — the loops banked at each subshell entry plus the
    /// live level (rubash#2851). The list walker
    /// treats a standing count like GNU execute_cmd.c:635
    /// execute_command_internal (no further command executes until a
    /// loop driver consumes it); loop drivers always consume it, so it
    /// never reaches the reader top.
    stopped_loop_breaking: usize,
    /// rubash#1175: true only on the executor that IS this OS process's
    /// shell (constructed by Executor::new for a real process root).
    /// Fork-copy clones (command_substitution_executor) construct with
    /// false: they share the process with the shell that must survive
    /// them, so their `exec` keeps the spawn-and-wait simulation. Even a
    /// rooted executor only replaces the image when the host binary
    /// opted in (builtins::exec::enable_process_replacement) and the
    /// live context passes the dispatcher's gates.
    owns_process_image: bool,
    /// rubash#3605: depth of in-process GNU-fork regions enclosing this
    /// dispatch — pipeline elements (pipeline_exec.rs), in-process
    /// `${THIS_SH}`/script children (external_finish.rs), and
    /// shared-executor command-substitution interiors
    /// (command_substitution.rs). While nonzero — or on a fork-copy
    /// executor (`!owns_process_image`) or a flat `( )` layer
    /// (`subshell_depth > 0`) — the ulimit builtin must not move the
    /// real rlimits: a child's hard-limit drop is irreversible without
    /// CAP_SYS_RESOURCE and would leak into the parent, where GNU's
    /// real child takes it to the grave. ulimit_virtualized() is the
    /// predicate; the virtualized set applies only the SOFT side to the
    /// kernel (always restorable) and records the effective pair in
    /// `__RUBASH_ULIMIT_*` env cells (builtins/ulimit.rs).
    pub(crate) emulated_child_depth: std::cell::Cell<u32>,
    /// GNU execute_cmd.c:330 sourcenest — active `.`/source frames.
    source_nest_depth: usize,
    /// Child-death notifications that arrived while the SIGCHLD trap action
    /// was already running (a re-entrant reap drops them otherwise; bash
    /// re-runs the trap once per pending notification — trap.tests expects
    /// three "caught a child death" lines for three reaped background jobs).
    sigchld_notifications_pending: std::cell::Cell<usize>,
    /// Children killed by a signal, awaiting the reader-boundary stderr
    /// notice (rubash#229). GNU jobs.c:4625-4652 notify_of_job_status runs
    /// from parse.y shell_getc's notify_and_cleanup when the reader pulls
    /// the next list (rubash#2928): non-INT/TERM/PIPE untrapped signal
    /// deaths print
    /// `name: line N: %5ld <desc padded to 27> <cmd>` (JLIST_NONINTERACTIVE),
    /// TERM (config-top.h DONT_REPORT_SIGTERM) and trapped-signal deaths of
    /// FOREGROUND jobs print the bare `<desc padded to 27><cmd>` shape
    /// (print_pipeline JLIST_STANDARD), everything else is silent.
    /// (pid, signal, command text, foreground).
    pending_signal_notices: std::cell::RefCell<Vec<(u32, i32, String, bool)>>,
    /// rubash#3637: pids a `wait` resolved through the already-completed
    /// arm of wait_for_background_pid. Their signal-death notices were
    /// queued at an earlier boundary, so execute_wait drains them for
    /// exactly these pids (GNU jobs.c:3385 wait_for's
    /// notify_and_cleanup(job) for the waited job); other jobs' notices
    /// keep the boundary route. Cleared at each wait's entry, read at
    /// its exit.
    wait_notice_pids: Vec<u32>,
    /// Depth of `with_traps_suspended` scopes currently active. GNU has no
    /// notion of host housekeeping commands: when an embedding host runs
    /// internal commands through execute_ast (startup/shutdown hooks,
    /// rc cleanup, plugin probes), they are not script commands and must
    /// not fire the user's DEBUG/RETURN/ERR traps — the script's own
    /// commands already reached EOF (engine sinking list S2).
    pub(crate) host_internal_depth: std::cell::Cell<usize>,
    debug_trap_function_line: Option<usize>,
    /// Expanded form of the offset/length expression from the last failed
    /// substring arithmetic evaluation. `report_substring_arithmetic_error`
    /// uses this so the error token reflects the post-expansion text (GNU
    /// evalexp runs after parameter/command substitution).
    arithmetic_last_error_expression: std::cell::RefCell<String>,
    /// Expanded+normalized expression text from the most recent
    /// `(( ... ))` evaluation — the exact string `evalexp` saw. GNU
    /// execute_arith_command (execute_cmd.c:3937) runs
    /// expand_arith_string before evalexp, so diagnostics echo the
    /// post-expansion text (`$A` shows its value, not the literal).
    arithmetic_last_eval_input: std::cell::RefCell<String>,
    /// GNU error.c builtin_error -> error_prolog: diagnostics raised while a
    /// builtin runs carry `this_command_name` (`declare: ...`, `getopts: ...`).
    /// Assignment paths deep inside apply_shell_assignment consult this so a
    /// failed `builtin name=value` names the builtin, while a bare
    /// `name=value` command prints no command segment.
    assignment_command_name: Option<String>,
    /// GNU getopts.def dogetopts: binding the option character into an
    /// integer-attributed OPTIND (name == "OPTIND") whose value is not
    /// arithmetic (`?`/`:`) raises an evalexp error that abandons the
    /// rest of the call — the trailing OPTARG bind/unbind never runs —
    /// while the script continues with status 1 (rubash#1270). The name
    /// bind latches the fatality here; execute_getopts reads and clears
    /// it at the affected call sites.
    getopts_optind_arith_fatal: bool,
    /// GNU parse.y builds `time` [`!`] pipeline — the timing and the
    /// inversion bind to the WHOLE pipeline (execute_cmd.c
    /// execute_pipeline under CMD_TIMED). Rubash's compound parse parks
    /// the TimeCommand on pipeline element 0 instead; while the pipeline
    /// executor runs that element it raises this flag so the stage
    /// executor defers both effects to pipeline scope (rubash#1263).
    defer_stage_time_report: bool,
    /// A deferred time report's (start, posix_format), stashed by the
    /// stage executor for the pipeline executor (rubash#1263).
    pending_stage_time_report: Option<(read_helpers::TimeCommandStart, bool)>,
    /// rubash#1277: while the list loop executes a `time` command it
    /// raises this flag so execute_time_ast_command queues its report
    /// instead of printing it. GNU's ERR trap for the timed command fires
    /// inside the inner execute_command (execute_cmd.c
    /// execute_time_command -> execute_command -> run_error_trap),
    /// BEFORE execute_time_command prints the timing block; the list
    /// loop flushes the queue after its own maybe_run_error_trap and
    /// before the errexit jump, reproducing that order.
    defer_list_time_report: bool,
    /// Queued (start, posix_format) reports under
    /// defer_list_time_report, in completion order (innermost first).
    pending_list_time_reports: Vec<(read_helpers::TimeCommandStart, bool)>,
    /// GNU subst.c: an assignment performed by `${var:=word}`/`${var=word}`
    /// that fails (invalid nameref target value, readonly, ...) is a word
    /// expansion error — expand_word_error -> exp_jump_to_top_level(DISCARD)
    /// abandons the rest of the command list. The := applier runs inside
    /// word expansion where it cannot return an error, so it latches here
    /// and execute_prepared_command raises ExpansionFailure(1).
    parameter_assignment_failure: Cell<bool>,
    /// rubash#1542: `$?` as it stood when the latched
    /// `parameter_assignment_failure` bind was attempted — GNU prints the
    /// readonly diagnostic from inside bind_variable (variables.c
    /// err_readonly -> error.c report_error), BEFORE subst.c
    /// parameter_brace_expand_rhs writes EX_BADUSAGE into
    /// last_command_exit_value, and report_error's errexit branch
    /// exit_shells with that earlier value (0 remapped to
    /// EXECUTION_FAILURE). Captured by the := applier before the bind
    /// attempts, consumed beside `parameter_assignment_failure`.
    parameter_assignment_failure_prev_status: Cell<Option<i32>>,
    /// rubash#1109: an extract_dollar_brace_string failure (subst.c:1954
    /// span rules) latched by the expansion walkers — DISCARD semantics
    /// in every mode, consumed beside the bad-substitution checks.
    no_closing_brace_failure: Cell<bool>,
    /// GNU subst.c:10272-10288 (parameter_brace_expand): a `${...}` whose
    /// parameter name ends on a character that starts no operator — a quote
    /// at name position (`${'x'%'t'}`, `${x'y'}`) — hits the `bad
    /// substitution` default. The error surfaces mid-expansion (nested
    /// `${}` inside a pattern/alternate word reaches it only when that word
    /// is actually evaluated), so the expander latches it here and the
    /// command boundary raises DISCARD — or FORCE_EOF for a noninteractive
    /// POSIX shell (subst.c:10288). Stored in ShellState so the command-
    /// substitution boundary isolates it via the typed clone.
    /// GNU variables.c:3536 assign_in_env: names bound through `name=value
    /// cmd` temporary-environment assignments are live at the command's
    /// variable context while it runs — a function-local `declare -n r`
    /// sees a tempenv `r` as an existing variable (validating its value as
    /// the new cell), not as a fresh empty local. Tracked as a stack of the
    /// bound names so nested commands restore correctly.
    tempenv_names: Vec<String>,
    /// Raised for the duration of apply_temporary_assignments' bind
    /// loop (rubash#2720): a tempenv bind creates a NEW plain cell in
    /// the command's temporary environment (GNU variables.c
    /// assign_in_env), never a bind of the global dynamic cell, so the
    /// dynamic assignment hooks in apply_shell_assignment_inner (the
    /// SECONDS offset, the RANDOM seed, the noassign swallows) must
    /// stand down while it is up — the name joins tempenv_names only
    /// after its bind lands, too late for the hooks to consult it.
    applying_temporary_assignments: bool,
    /// Frame marks pairing apply_temporary_assignments /
    /// restore_temporary_assignments so nested commands truncate the
    /// tempenv-name stack to the boundary recorded by the outer call.
    tempenv_marks: Vec<usize>,
    /// rubash#3071: bound-value records per tempenv frame, pushed and
    /// popped in lockstep with tempenv_marks. GNU variables.c:3536
    /// assign_in_env expands a prefix RHS exactly once and the child
    /// environment carries that literal result; rubash's spawn-time
    /// env composition (compose_external_environment) re-expanded the
    /// raw RHS against the post-bind table, so a self-referencing RHS
    /// (`v="p${v}q" printenv v`) expanded twice. The records let the
    /// composition reuse the value the apply already bound instead of
    /// expanding again; composition paths whose assignments were never
    /// applied on this executor (the concurrent pipeline spawner) find
    /// no frame for their command and keep expanding — once, against
    /// the unbound table, which is exactly their tempenv application.
    tempenv_bound_frames: Vec<TempenvBoundFrame>,
    /// GNU variables.c:2604-2620 make_local_variable (was_tmpvar): a
    /// `declare`/`typeset`/`local` operand whose name is bound by this
    /// command's own `name=value` prefix promotes the tempenv binding to a
    /// frame local in place — `z=y typeset z` leaves a live exported local
    /// z=y for the rest of the frame instead of an empty local that pops
    /// with the command. Names listed here skip the command-end tempenv
    /// restore in restore_temporary_assignments.
    tempenv_promoted_names: Vec<String>,
    /// Pre-tempenv snapshots (env value, typed cell, attribute set) for the
    /// names bound by the innermost apply_temporary_assignments mark. The
    /// declare/local promotion path consults it so a promoted local's
    /// saved-previous is the value before the prefix applied, not the
    /// tempenv value itself (which would otherwise leak back into the
    /// global scope at frame restore).
    tempenv_previous: HashMap<String, (Option<String>, Option<crate::shell::Variable>, VarAttrs)>,
    /// Per-frame pre-tempenv snapshots in lockstep with `tempenv_marks`, so
    /// `unset` inside a tempenv-prefixed call pops only the innermost tempenv
    /// shadow and exposes the underlying binding without corrupting outer
    /// locals or being clobbered at command exit (rubash#4681).
    tempenv_frame_snapshots: Vec<TempenvFrameSnapshot>,
    /// Outermost pre-tempenv global binding snapshot keyed by base name when a
    /// temporary assignment shadows a global variable (before any local scope
    /// shadows it). Stores `(owner_frame_depth, env_value, typed_value, attrs)`
    /// so `declare -g` inside a tempenv-prefixed call updates the underlying
    /// global binding instead of clobbering the visible tempenv cell, and the
    /// owning `restore_temporary_assignments` installs the updated global.
    tempenv_global_underlay: HashMap<String, TempenvGlobalUnderlayEntry>,
    /// GNU variables.c:4485-4525 (push_posix_temp_var): a posix special
    /// builtin's tempenv merged into a function context gets att_propagate
    /// when the bound cell is not a local, so the binding descends into the
    /// caller's context when the frame pops instead of dying with it. Names
    /// listed here skip function-call tempenv restores (like promoted
    /// names) until no live function tempenv covers them any more.
    tempenv_propagated_names: Vec<(String, VarAttrs)>,
    /// Base names bound by each active function call's own tempenv prefix —
    /// the function's variable context in GNU terms (variables.c
    /// push_context). Lets the posix merge path distinguish a function
    /// tempenv binding (propagates on frame pop) from a plain command
    /// tempenv binding (dies with its command scope).
    function_tempenv_names: Vec<Vec<String>>,
    /// GNU expr.c evalerror -> jump_to_top_level (DISCARD): an arithmetic
    /// evaluation failure — including a failed array-subscript evaluation —
    /// discards the rest of the command list that contained the failing
    /// command (`a[$x]=v; echo after` never prints `after`). Rubash models
    /// the discarded tail as the commands sharing the failing reader-level
    /// command's source line (`CommandNode::line`).
    pub(crate) evalerror_pending: Cell<bool>,
    /// rubash#639: a nounset (FORCE_EOF) subscript trap rides the same
    /// `evalerror_pending` abandon vehicle as DISCARD failures, but GNU
    /// exits 127 at the `-c` top level for FORCE_EOF (shell.c:1471) versus
    /// 1 for DISCARD (shell.c:1477). This marker carries the class from the
    /// trap site to the abandon point, which consumes it; every boundary
    /// that clears `evalerror_pending` clears this alongside, so a caught
    /// abort never poisons a later unrelated abandon with 127.
    pub(crate) nounset_force_eof: Cell<bool>,
    /// rubash#1130: a [[ ]] operand word hit a FATAL expansion error
    /// (nounset unbound) during cond_expand_word; the diagnostic and
    /// exit_code are already in place and
    /// execute_conditional_command_with_redirects converts the flag
    /// into the FORCE_EOF/DISCARD unwind, since the conditional
    /// evaluator itself only returns an i32 status.
    pub(crate) conditional_expansion_fatal: Cell<bool>,
    /// rubash#1201: the exit status expand_conditional_word computed for
    /// the fatal above. The wrapper must restore THIS status after
    /// execute_conditional_command overwrites exit_code with the
    /// conditional's own result: `[[ -z $UNSET ]]` under `set -u` evaluates
    /// -z of the empty substitution to 0, and GNU's FORCE_EOF unwind keeps
    /// the fatal status (1) instead of the predicate result.
    pub(crate) conditional_fatal_status: Cell<Option<i32>>,
    /// rubash#1422: a [[ ]] operand word hit a NON-fatal expansion
    /// error (substring expression < 0 / bad substitution, status 1)
    /// during cond_expand_word; the diagnostic and exit_code are
    /// already in place and execute_conditional_command_with_redirects
    /// converts the recorded status into the DISCARD unwind
    /// (ExpansionFailure), mirroring the simple-command handling of
    /// the same error class.
    pub(crate) conditional_expansion_error_status: Cell<Option<i32>>,
    /// rubash#1915: the process-substitution span targets the parser
    /// recorded for the operands of the `[[ ]]` command currently
    /// being evaluated, each paired with the exact operand text it was
    /// recorded for. `execute_conditional_command` installs the table
    /// (save/restore around the evaluation); the conditional nounset
    /// scan points mask exactly the spans recorded for the word under
    /// scan before judging it — GNU's parent word walk extracts a
    /// procsub span verbatim (subst.c:1311 extract_process_subst) and
    /// never expands its body (subst.c:6362 process_substitute owns
    /// it), the same structural criterion the simple-command pre-scan
    /// applies through `CommandNode::process_substitutions`. A
    /// look-alike span in a quoted sibling operand was never recorded
    /// for THAT word, so its `$` stays a live parent reference. Empty
    /// outside conditional evaluation.
    pub(crate) conditional_procsub_span_targets: Vec<(String, Vec<String>)>,
    /// rubash#637: marks a pending evalerror abort as bad-subscript class.
    /// The eval boundary absorbs exactly this class (eval returns failure,
    /// the caller continues — GNU evalstring.c:365,422-442 swallowing
    /// DISCARD) while arithmetic failures keep escaping. Armed alongside
    /// the abort at the bad-subscript sites; consumed at the abandon point
    /// and cleared at every pending-clearing boundary, same discipline as
    /// `nounset_force_eof`.
    pub(crate) evalerror_subscript_pending: Cell<bool>,
    /// rubash#753: marks a pending evalerror abort as the failglob /
    /// redirect-no-match word-expansion class. The eval and source
    /// boundaries absorb exactly this class (GNU evalstring.c:365,422-442
    /// and evalfile.c's parse_and_execute both install a local top_level
    /// catch: the discard ends only the eval'd string / sourced file and
    /// the CALLER's remaining commands run — probe `eval 'set -- nope*';
    /// echo K` prints K). Arithmetic and nounset subscript failures keep
    /// escaping those boundaries (rubash#637/#639), so the class needs its
    /// own marker beside `evalerror_subscript_pending`. Armed alongside
    /// `evalerror_pending` at every failglob site; consumed at the eval /
    /// source boundary and cleared at every pending-clearing boundary,
    /// same discipline as `evalerror_subscript_pending`.
    pub(crate) evalerror_failglob_pending: Cell<bool>,
    /// rubash#705: marks a pending evalerror abort as the `exit` too-many-
    /// arguments class (GNU builtins/common.c no_args, bash 5.3: prints the
    /// diagnostic, `set_exit_status (EX_BADUSAGE)` = 2, then
    /// `top_level_cleanup` + `jump_to_top_level (DISCARD)`). The status the
    /// discard leaves behind is 2 — not the plain DISCARD 1 — and the
    /// top_level_cleanup pops every parse_and_execute level, so the jump
    /// lands at the OUTERMOST reader: script/stdin continue with the next
    /// command ($?=2), while a `-c` string is abandoned entirely and
    /// shell.c:1477 run_one_command's DISCARD catch exits 1. Unlike the
    /// failglob/subscript classes this discard is NOT absorbed at the
    /// eval/source boundaries (their string streams were popped); the
    /// eval'd list just unwinds whole. Armed alongside `evalerror_pending`
    /// at the exit interception site; consumed at the reader abandon point
    /// and cleared at every pending-clearing boundary, same discipline as
    /// `evalerror_subscript_pending`.
    pub(crate) evalerror_exit_toomany_pending: Cell<bool>,
    /// rubash#1518: marks a pending evalerror abort as the ARITHMETIC
    /// evalerror class (GNU expr.c `evalerror` -> `jump_to_top_level
    /// (DISCARD)`). Unlike the bad-substitution / failglob classes —
    /// whose word-expansion errors a `set -e` shell treats as fatal
    /// (GNU 5.3.20 probes: `set -e; echo ${#:}; echo after` and the
    /// failglob twin both stop) — an arithmetic evalerror is a pure
    /// jump in every context: it bypasses the errexit epilogue exactly
    /// like it bypasses the ERR trap (probes: assignment, argument,
    /// subscript, offset, for-list, case-word and declare forms under
    /// `set -e` all discard the command and continue with rc 0). The
    /// reader's errexit promotion therefore skips this class. Armed at
    /// the conversion funnels that turn a recorded arithmetic failure
    /// into `ExpansionFailure` (abort_on_expansion_errors,
    /// expand_command_words, the assignment-word funnel); cleared at
    /// every pending-clearing boundary, same discipline as
    /// `evalerror_failglob_pending`.
    pub(crate) evalerror_arith_pending: Cell<bool>,
    /// rubash#637: the `evalerror_exec_depth` value at which the currently
    /// executing eval'd list runs (`None` outside `eval`). A nested abort
    /// unwinds silently everywhere EXCEPT the eval'd top list itself, where
    /// GNU's parse_and_execute loops per line — so a later line still runs
    /// and eval returns its status. Function/loop bodies inside eval run
    /// deeper and keep unwinding. Save/restored per eval nesting, exactly
    /// like `__RUBASH_EVAL_CONTEXT`.
    pub(crate) eval_list_depth: Cell<Option<usize>>,
    /// Source line of the reader-level command whose list tail is being
    /// discarded; set lazily when the reader-level loop first observes
    /// `evalerror_pending`.
    evalerror_line: Cell<Option<usize>>,
    /// rubash#439: a WORD/ASSIGNMENT expansion error aborted the current
    /// simple command (GNU subst.c expand_wdesc_error ->
    /// exp_jump_to_top_level(DISCARD)). GNU fires the ERR trap only for a
    /// simple command that EXECUTED and failed (execute_cmd.c run_error_trap
    /// callers sit below expansion); the DISCARD jump bypasses them, so the
    /// trap never fires for the expansion failure itself. Set by the word/
    /// assignment expansion error sites, reset at each execute_ast loop
    /// iteration, consulted by maybe_run_error_trap.
    pub(crate) command_expansion_failed: Cell<bool>,
    /// rubash#2117: the dispatch-level special_builtin_failed gate in
    /// execute_materialized_command fired this command's ERR trap and
    /// the trap body's own dispatches cleared the flag (GNU's order:
    /// run_error_trap at execute_cmd.c:993-1001 reads before the
    /// :1004-1017 check, and every simple command resets the flag at
    /// :4480), so the POSIX exit was rescued and the command completes
    /// normally. The mark tells maybe_run_error_trap the trap already
    /// fired for THIS command, so the list loop's own adjudication
    /// does not fire it a second time. Reset at each execute_ast loop
    /// iteration, like command_expansion_failed.
    pub(crate) err_trap_fired_at_dispatch: Cell<bool>,
    /// rubash#2212: the EXIT trap has run for this executor's exit.
    /// GNU runs it exactly once per shell exit (shell.c exit_shell ->
    /// trap.c run_exit_trap); rubash's exit funnel is entered from
    /// several paths (the `exit` builtin's dispatch, the script
    /// finish, subshell finishes), and take_exit_trap's take
    /// semantics alone do not stop a second entry from firing an
    /// action the first handler RE-REGISTERED while running (bats'
    /// exec-suite teardown does exactly that, and GNU never fires
    /// the new registration during the same exit). Set when an
    /// action actually runs; later funnel entries return the status
    /// without running anything.
    pub(crate) exit_trap_ran: Cell<bool>,
    /// rubash#1164: GNU samples `was_error_trap` (execute_cmd.c:914/851 —
    /// signal_is_trapped(ERROR_TRAP) && !signal_is_ignored) BEFORE a
    /// command executes and adjudicates that command's failure against the
    /// sample, reading the action string at fire time. A trap INSTALLED by
    /// the command itself (a function that sets an ERR trap in its body,
    /// then fails via its action's `return`) therefore does not re-fire
    /// for the enclosing call. The ast_exec list loop refreshes this per
    /// command; execute_ast_inner saves/restores it across nested lists.
    /// None means no enclosing command is being adjudicated (direct
    /// dispatch paths) — the runner then falls back to live presence.
    pub(crate) err_trap_armed_sample: Cell<Option<bool>>,
    /// Nesting depth of `execute_ast_inner`: a nested list (function body,
    /// loop body, sourced text, ...) unwinds silently while an evalerror
    /// abort is pending; only the reader-level loop skips to the next
    /// source line.
    evalerror_exec_depth: Cell<usize>,
    /// rubash#395: the failure status a `break 0`/`continue 0`/
    /// `break -1` carries out of the loop (GNU break.def:86-88: sh_erange,
    /// `breaking = loop_level`, return EXECUTION_FAILURE — the loop still
    /// unwinds, with status 1). The Break unwind resets exit_code at every
    /// loop boundary, so the builtin's failure rides this Cell to the
    /// innermost consumer arm.
    break_failure_status: Cell<Option<i32>>,
    /// Source line of the command currently executing at reader level —
    /// becomes the abort boundary when `evalerror_pending` is observed.
    reader_command_line: Cell<Option<usize>>,
    /// rubash#394: `>(...)`-text -> carrier path for the compound command
    /// currently in scope (materialize_compound_output_process_substitutions
    /// -> expand_redirect_target; cleared at the compound's finish). The
    /// compound fd-table walk runs on the ORIGINAL command node whose
    /// ordered-list entries still carry the verbatim `>(` text.
    procsub_carrier_memo: std::cell::RefCell<HashMap<String, String>>,
    /// shell.c:183 current_command_number support: source line of the last
    /// reader-level list that incremented the counter (eval.c:178). A
    /// semicolon-joined command sequence on one source line is ONE GNU
    /// list (read_command gathers the whole line), so the counter steps
    /// only when the top-level node's line changes.
    reader_last_list_line: Cell<Option<usize>>,
    /// True while a `bash -c` command string runs: shell.c
    /// run_one_command bypasses reader_loop, so current_command_number
    /// never increments (WSL GNU 5.3.0: `bash -c 'x="\#"; echo ${x@P}'`
    /// prints 1).
    command_string_mode: Cell<bool>,
    /// rubash#1497: armed by the -c driver for the command string's
    /// final reader unit (GNU builtins/evalstring.c:126
    /// should_suppress_fork requires startup_state == 2 — a command
    /// string, never a script file); run_source_impl consumes it and
    /// raises exec_replace_final_frame for that unit's execute_ast only.
    pub(crate) command_string_final_pending: Cell<bool>,
    /// rubash#1497: true while run_source_impl executes the final -c
    /// unit's AST; the depth-1 list walk stamps that unit's last plain
    /// command (see exec_replace_dispatch_stamp).
    pub(crate) exec_replace_final_frame: Cell<bool>,
    /// rubash#1497: nonzero stamp of the -c tail dispatch currently in
    /// flight on this executor. execute_ast_inner zeroes it for every
    /// nested list walk (function bodies, trap actions, sourced/eval
    /// units, compound bodies), so the spawn-site exec gate can only
    /// ever fire for the tail command's own dispatch.
    pub(crate) exec_replace_dispatch_stamp: Cell<u64>,
    /// rubash#2332: armed by main.rs around the `-c` root driver call
    /// of a respawned child carrying root-body line spans
    /// (ShellState::respawn_root_line_spans); while armed,
    /// run_source_impl re-seeds each root reader unit's node lines
    /// from the transport (see script_driver::run_source_impl).
    pub(crate) root_line_span_run_armed: Cell<bool>,
    /// rubash#2332: set for the duration of a run_source_impl call;
    /// the root-span re-seed fires only on the outermost reader unit,
    /// so nested source/eval/diagnostic-prefix runs inside a unit's
    /// execution never consume the root transport.
    pub(crate) source_run_active: Cell<bool>,
    /// rubash#1497: monotonic source for exec_replace_dispatch_stamp.
    pub(crate) exec_replace_stamp_counter: Cell<u64>,
    /// rubash#1497: one-shot pass letting an and_or_list's last element
    /// keep the enclosing dispatch stamp across its execute_ast wrapper
    /// (GNU execute_cmd.c:2886 execute_connection walks operands in the
    /// caller's frame; this port wraps each operand in execute_ast).
    pub(crate) exec_replace_stamp_hold: Cell<u32>,
    /// rubash#1497: SHLVL as the tail dispatch began — captured when the
    /// dispatch is stamped and refreshed when an and_or_list hands the
    /// stamp to its last operand. GNU execute_cmd.c:5813
    /// execute_disk_command reads the CURRENT SHLVL variable for
    /// adjust_shell_level; the command's own prefix temp assignments
    /// are applied to the child environment only and never enter that
    /// value. This port commits prefix assignments into env_vars on
    /// the way to the spawn (the fork path's child env depends on it),
    /// so the spawn-site read must use this pre-commit snapshot, not
    /// the live variable.
    pub(crate) exec_replace_shlvl_snapshot: Cell<Option<i64>>,
    /// rubash#3932: nonzero while a GNU nofork-face spawn is armed on this
    /// executor — the external spawn seam folds adjust_shell_level(-1)
    /// into the child environment while it stands (GNU execute_cmd.c
    /// 5813-5819: on the nofork path execute_disk_command decrements the
    /// level and rebuilds the export environment before execve). Armed by
    /// the user-subshell / command-substitution / process-substitution
    /// body dispatch (execute_cmd.c:1756 optimize_subshell_command,
    /// evalstring.c:532 should_suppress_fork in the forked child) and by
    /// the async faces (execute_cmd.c:4553 in the forked async child,
    /// :5562 for the wrapper respawn); consumed only as a spawn-time
    /// predicate, restored by the walk frame that armed it.
    pub(crate) nofork_spawn_dispatch_stamp: Cell<u64>,
    /// rubash#3932: monotonic source for nofork_spawn_dispatch_stamp.
    pub(crate) nofork_spawn_stamp_counter: Cell<u64>,
    /// rubash#3932: one-shot pass letting an and_or_list's last element
    /// keep the nofork spawn stamp across its execute_ast wrapper —
    /// mirrors exec_replace_stamp_hold (GNU execute_cmd.c:2886
    /// optimize_connection_fork marks the connection's second operand,
    /// which this port dispatches through its own execute_ast walk).
    pub(crate) nofork_spawn_stamp_hold: Cell<u32>,
    /// rubash#3932: set by the paren/comsub/procsub body dispatch right
    /// before its execute_ast call; execute_ast_inner consumes it for
    /// that one walk (pending one-shot) so the walk's loop arms the spawn
    /// stamp exactly at the body's last node — GNU marks the subshell
    /// body's qualifying command before it dispatches
    /// (execute_cmd.c:1799-1806), and an earlier body node's plain spawn
    /// must take the forked face (live level), never the marked face.
    pub(crate) nofork_spawn_body_candidate_pending: Cell<bool>,
    /// rubash#3932: the consumed candidate flag for the walk in flight
    /// (see nofork_spawn_body_candidate_pending).
    pub(crate) nofork_spawn_body_candidate: Cell<bool>,
    /// rubash#4446: one-shot pass from a body walk to the paren
    /// dispatch it is about to perform: the walk's tail node is a
    /// subshell carrying GNU's fork-suppression mark (sole body
    /// command or connection tail), so the layer it creates is
    /// transparent for spawn parentage (see ShellState::
    /// nofork_transparent_depths).
    pub(crate) nofork_spawn_tail_chain: Cell<bool>,
    /// rubash#4446: pending/walk pair mirroring the candidate flag's
    /// discipline, but set for EVERY paren/comsub/procsub body walk —
    /// the candidate flag is false when the body's tail is itself a
    /// subshell, which is exactly the walk that must mark the chain.
    pub(crate) nofork_spawn_body_walk_pending: Cell<bool>,
    /// rubash#4446: the consumed walk flag (see the pending flag).
    pub(crate) nofork_spawn_body_walk: Cell<bool>,
    /// rubash#3932: whether the armed face admits command redirects —
    /// false for the paren/comsub faces (should_optimize_fork's
    /// redirects==0 arm, evalstring.c:106-117 with subshell==0) and true
    /// for the procsub face (should_suppress_fork passes the PROCSUB
    /// bit, which relaxes the redirect check) and the async faces
    /// (execute_cmd.c:4553 sets CMD_NO_FORK unconditionally).
    pub(crate) nofork_spawn_face_allows_redirects: Cell<bool>,
    /// rubash#3932: true for the async faces — GNU's forked async child
    /// marks CMD_NO_FORK without consulting should_optimize_fork
    /// (execute_cmd.c:4553), so a parent-set EXIT/ERR trap must not
    /// block the seam adjustment (a parent `trap 'true' EXIT` with
    /// `printenv & wait` still exports live-1).
    pub(crate) nofork_spawn_face_unconditional: Cell<bool>,
    /// rubash#3932: the payload face a validated respawn transports for
    /// its `-c` body (Executor::new consumes BACKGROUND_WRAPPER_PAYLOAD_
    /// FACE_KEY under the internal-respawn provenance gate): 0 none,
    /// 1 simple (the forked async child's unconditional mark,
    /// execute_cmd.c:4553), 2 subshell body (the paren-face replay,
    /// execute_cmd.c:1799-1806, trap-gated + redirects block),
    /// 3 process-substitution body (should_suppress_fork with the
    /// PROCSUB bit, evalstring.c:106-117 — trap-gated, redirects ride),
    /// 4 async compound root carrying its own redirect list
    /// (rubash#4046: the list replays execute_in_subshell's RX_ACTIVE
    /// pass, execute_cmd.c:1761-1764 — a one-shot face consumed before
    /// the root's body executes, with no nofork arming at all).
    /// The -c arming consults it; a forged ambient key arms nothing
    /// (consumed only for a validated internal respawn, then stripped).
    pub(crate) respawn_payload_face: Cell<u8>,
    /// rubash#3932: true for the input-process-substitution face — the
    /// body runs IN-PROCESS on this executor (GNU forks a child whose
    /// trap table was reset, trap.c reset_or_restore_signal_handlers),
    /// so the seam gate evaluates against the reset-child shape
    /// (parent-set traps invisible) instead of the live table.
    pub(crate) nofork_spawn_face_child_trap_reset: Cell<bool>,
    /// rubash#353: locale in effect when each SOURCE LINE was first reached
    /// at reader level — the locale GNU's parser would decode that line's
    /// `$'...'` backslash-u escapes under (GNU reads a newline-terminated
    /// list at a time, parse.y ansiexpand at read_token_word time). Keyed
    /// by the line of the reader-level command that opens the line.
    line_lex_locales: std::cell::RefCell<HashMap<usize, String>>,
    /// rubash#353: the locale this execution unit (file/-c string) was
    /// upfront-lexed under; a word whose metadata `lex_locale` equals it
    /// came from that upfront lex (not from a later eval-time lex) and is
    /// eligible for the read-time re-derivation.
    unit_lex_locale: std::cell::RefCell<Option<String>>,
    /// rubash#2772: extquote state in effect when each SOURCE LINE was
    /// first reached at reader level — the state GNU's parser applies to
    /// that line's `$'...'` translation verdicts (parse.y:4053 translates
    /// a span inside a `${}` body only when `extended_quote` held at the
    /// moment the line was read, for word-region spans in double quotes).
    /// Same recording discipline as `line_lex_locales`; consumed by the
    /// word re-derivation in command_prepare.
    line_lex_extquotes: std::cell::RefCell<HashMap<usize, bool>>,
    /// GNU `line_number` ambient: at top level it advances to each
    /// command's parse-end line; inside a pre-parsed body it freezes at
    /// the enclosing command's established line (execute_cmd.c — only
    /// simple/for/select/case/arith/cond/subshell commands stamp their
    /// own `->line`; while/until/if/group inherit the ambient).
    ambient_line: Cell<Option<usize>>,
    /// GNU `line_number_for_err_trap` (execute_cmd.c:291): the line the
    /// ERR trap reports, stamped ONLY by the leaf kinds — simple :936,
    /// subshell :696, pipeline :2895, arith :3904, cond :4138, and the
    /// misc-compound frame's function-def/arithmetic/conditional entry
    /// :1141. A compound command's OWN redirect failure runs the trap
    /// with this stale value (execute_cmd.c:873), so `{ :; } </bad`
    /// reports the previous leaf's line and a failing compound inside a
    /// function reports the CALL line (rubash#3553).
    err_trap_line: Cell<Option<usize>>,
    /// True while an if/elif condition list is executing: word-expansion
    /// failures must pierce function frames so the enclosing compound
    /// command can abandon itself entirely (GNU probe f4).
    pub(crate) inside_compound_condition: Cell<bool>,
    /// Pending `!` inversion for the next evaluated `[[ ]]` leaf term —
    /// GNU parse.y XORs CMD_INVERT_RETURN onto the term node and
    /// xtrace_print_cond_term (print_cmd.c:956) prints it as `! ` inside
    /// the trace. Consumed when the leaf term traces.
    pub(crate) conditional_invert_pending: Cell<bool>,
    /// True while a scalar assignment RHS is expanding: GNU param_expand
    /// carries PF_ASSIGNRHS into `${!arr[@]}` so the unquoted `@` key list
    /// takes the dollar_at path (elements quoted, space-joined, never
    /// field-split) instead of the dollar_star IFS[0] join used for plain
    /// command words (subst.c string_list_pos_params). Fresh Executor
    /// instances (command substitution, subshells) start false, matching
    /// GNU dropping PF_ASSIGNRHS across a nested substitution boundary.
    pub(crate) inside_assignment_rhs: Cell<bool>,
    last_command_substitution_status: Cell<Option<i32>>,
    /// subst.c command_substitute: after wait_for (pid) the parent records
    /// the substitution child's status in last_command_exit_value, so `$?`
    /// in a word to the RIGHT of a substitution in the SAME command's word
    /// list observes it (`echo $(false) $?` prints 1). This overlay holds
    /// that status for the in-flight word expansion only; it is cleared at
    /// each command-node boundary (execute_ast_inner) so the next command
    /// reads its own committed status again. None means no substitution
    /// completed during this expansion — $? falls back to exit_code.
    word_expansion_comsub_exit: Cell<Option<i32>>,
    /// GNU subst.c:7143 command_substitute forks sharing fd 0, so input the
    /// substitution body consumed must advance the caller's FUNCTION_STDIN
    /// cursor. The substitution runs on `&self`; stash the child's final
    /// cursor plus a fingerprint of the shared buffer and apply it lazily at
    /// the next `&mut self` stdin consumer.
    comsub_stdin_writeback: RefCell<Option<stdin_position::StdinWriteback>>,
    /// GNU execute_cmd.c execute_pipeline gives the first pipeline element
    /// the shell's own fd 0: the shared open-file cursor advances only by
    /// what the element actually read. Stage helpers run on subshell clones
    /// or real child processes, so the measured consumption is reported back
    /// through this cell and folded into FUNCTION_STDIN_OFFSET by the
    /// pipeline driver (initial_pipeline_input must not eagerly drain).
    pipeline_stdin_consumed: Cell<Option<usize>>,
    /// The stage's stdin buffer, when the stage rewrote it: the offset in
    /// `pipeline_stdin_consumed` indexes this one.
    pipeline_stdin_rewritten: RefCell<Option<String>>,
    /// rubash#4924: set around stage-0 execution when the stage's stdin comes
    /// from an enclosing buffered channel (`FUNCTION_STDIN` or an fd-0 alias)
    /// so `execute_external_pipeline_stage_inner` hands the child a shared-offset
    /// measured file instead of a pipe that unconditionally claims full consumption.
    pipeline_stage_measure_stdin: Cell<bool>,
    /// Set by a sequential pipeline stage that wired the child's fd 1/fd 2
    /// DIRECTLY onto their ordered targets (both fds sharing one open file
    /// description — `>f 2>&1`, `>f |&`): the driver then skips
    /// route_pipeline_stage_streams for the stage, because the routing
    /// walk re-opens `>f` and would truncate the bytes the child already
    /// wrote live through the shared description (niubash#144).
    pipeline_stage_fds_pre_wired: Cell<bool>,
    /// rubash#2293: payloads a sequential pipeline stage's numbered
    /// output dups wrote into their own carrier pipes — a dup of fd 1
    /// or 2 whose source slot a later list entry rebinds (`3>&1
    /// 1>f.txt`) keeps the stage channel, which the child's single
    /// per-slot capture cannot represent (the routing walk places
    /// that capture whole at the source's FINAL target). The stage
    /// spawner drains the carriers and stashes the payloads here,
    /// keyed by the dup's target fd; route_pipeline_stage_streams
    /// takes the stash and places each payload at the target the
    /// ordered walk resolved for that fd at its own position.
    stage_dup_channel_payloads: std::cell::RefCell<Vec<(u32, String)>>,
    /// rubash#3324: ordered (fd, text) chunks a sequential pipeline
    /// stage's inline arm produced (trap/printf via OrderedOutputLog).
    /// The stage result is a (stdout_text, stderr_text) split, which
    /// cannot represent the production order across the two streams,
    /// so an arm that writes both streams records its chunks here and
    /// route_pipeline_stage_streams takes the log and interleaves
    /// them when both streams resolve to the same target (`2>&1`,
    /// `1>&2`, `>f 2>&1`). The dispatcher clears it at the start of
    /// every stage so a stale log can never leak into the next
    /// stage's routing; the route takes it exactly once.
    /// rubash#3453: the u32 is the rendering pass the chunk belongs to
    /// (printf.def:819's ferror abort is pass-granular; non-printf
    /// producers tag pass 0).
    pipeline_stage_ordered_chunks: std::cell::RefCell<Option<Vec<(u8, String, u32)>>>,
    /// rubash#1454: set by the sequential pipeline driver around the LAST
    /// stage's dispatch only. The stage spawner may then hand an external
    /// final member the shell's own stdout (Stdio::inherit) instead of a
    /// capture pipe when final_member_stdout_streams_to_host agrees —
    /// GNU execute_cmd.c:2620 leaves the rightmost element's fd 1 on the
    /// shell's stdout, so a pager there sees the terminal. Non-final
    /// stages never observe this flag: their fd 1 is the inter-member
    /// pipe whose payload the driver routes onward.
    pipeline_final_stage: Cell<bool>,
    /// rubash#1342: set on the throwaway subshell clone in
    /// execute_builtin_pipeline_stage, whose stage command the pipeline
    /// driver already traced (execute_pipeline_stage_inner prints every
    /// element's line once, execute_cmd.c:4649). The clone's re-dispatch
    /// through execute_command would print the same line a second time
    /// for every builtin routed there (set/export/declare/umask/...),
    /// while inline stage arms never re-dispatch and traced once. The
    /// dispatch trace site consumes the flag (replace(false)) so exactly
    /// one trace — the driver's — survives; nested commands inside the
    /// builtin (an eval body, say) trace normally.
    pipeline_stage_pre_traced: Cell<bool>,
    /// Set by `restricted_command_error` when a sequential pipeline stage is
    /// refused (#804): the driver then skips `route_pipeline_stage_streams`
    /// for the stage, because the routing walk would OPEN the refused
    /// redirect's target (`>& f`) and materialize the very file the
    /// restricted shell must never create — GNU refuses the member inside
    /// its subshell before do_redirections, so nothing opens.
    pipeline_stage_restricted_refused: Cell<bool>,
    /// rubash#3499: set by the stage wrapper's bad-substitution harvest:
    /// a bad substitution in the element's words DISCARDs the element
    /// (subst.c:10277-10288), and GNU runs expand_words before
    /// do_redirections, so the element's redirects never apply — the
    /// driver then skips `route_pipeline_stage_streams` for the stage,
    /// because the routing walk would OPEN the `>file` target and
    /// materialize the very file the discarded element must never
    /// create. Same shape as `pipeline_stage_restricted_refused` above.
    pipeline_stage_bad_substitution_discarded: Cell<bool>,
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    pipeline_stage_word_memo:
        RefCell<Option<HashMap<(usize, String, Option<String>), Vec<String>>>>,
    pipeline_stage_added_errexit_suppression: Cell<bool>,
    /// Tracks the (source, dispatch generation) of the last heredoc EOF
    /// warning emitted from command_substitution_heredoc_output_mut_typed,
    /// to avoid duplicate warnings when the same comsub occurrence is
    /// planned through multiple expansion paths of one command dispatch
    /// (expand_assignment_value_inner → expand_command_substitution_mut_typed
    /// and expand_embedded_parameters_mut → expand_command_substitution_mut).
    /// The generation stamp (preopened_generation) scopes the dedup to
    /// that single dispatch: GNU warns per heredoc occurrence per parse
    /// (make_cmd.c:627), so a record left by an earlier command must not
    /// suppress a later command's identical source (rubash#4140).
    last_heredoc_warning_source: RefCell<Option<(String, u64)>>,
    /// Decline-only memo for the heredoc comsub shortcut: the
    /// (IFS_GLUE-stripped) source whose most recent admission attempt
    /// declined. The mut dispatcher tries the typed heredoc entry
    /// first and, on decline, falls through to routes that retry the
    /// readback entry for the same source; the memo lets that retry
    /// skip a second tokenize/parse + admission pass. It can never
    /// admit anything — a hit only routes the body to the real
    /// executor — so a stale record costs at most the shortcut, never
    /// semantics. An unrelated heredoc attempt clears it.
    heredoc_admission_declined_source: RefCell<Option<String>>,
    /// Leading newlines in the comsub source (before trimming). Used to
    /// adjust heredoc warning line numbers: when `$(` is at end of line,
    /// the comsub body starts on the next line.
    comsub_leading_newlines: Cell<usize>,
    /// rubash#4190: per-occurrence identity for comsub heredoc warnings,
    /// in two halves (the `comsub_leading_newlines` Cell precedent — the
    /// funnels keep their signatures). The FRAME is stamped by an
    /// element's expansion driver (`expand_command_word` for command
    /// words) around that element's expansion: which dispatch, which
    /// element slot, the element's physical start line. The MARK is set
    /// by a comsub dispatch site (the embedded walkers' substitution
    /// arms, the fragment path, the whole-word fast paths) immediately
    /// before it calls a funnel: the occurrence's ordinal within the
    /// element text and the newlines preceding its span there. Both
    /// entry faces of one occurrence enumerate the same element text in
    /// the same order, so they mint the same (slot, ordinal); distinct
    /// occurrences in one dispatch differ in slot or ordinal — the
    /// quantity the old `(source text, generation)` dedup could not
    /// see (plan-call sequences of "one occurrence, two faces" and
    /// "two occurrences, one face each" are otherwise identical).
    /// `heredoc_comsub_plan` resolves frame+mark into a `ComsubSite`
    /// only when the frame's generation is the current dispatch's;
    /// anything unstamped keeps the legacy seed and dedup.
    comsub_site_frame: Cell<Option<ComsubSiteFrame>>,
    comsub_site_mark: Cell<Option<ComsubSiteMark>>,
    /// rubash#4190: identities that have already emitted the
    /// delimited-by-end-of-file warning in the current dispatch
    /// generation, keyed (slot, ordinal) — the per-occurrence
    /// replacement for the source-text dedup within a stamped frame.
    /// Cleared whenever the observed generation changes.
    heredoc_warning_sites: RefCell<std::collections::HashSet<(ComsubElementSlot, u32)>>,
    heredoc_warning_sites_generation: Cell<u64>,
    /// A current-shell (`${ ...; }` / `${| ...; }`) body that ran `exit N`
    /// aborts the enclosing (sub)shell with status N (GNU subst.c: the
    /// nofork body shares the shell's exit path). The walker records the
    /// status here; command_execute converts it into ExecuteError::ExitCode
    /// after word expansion so the enclosing context unwinds.
    current_shell_substitution_exit: Cell<Option<i32>>,
    last_command_substitution_parse_error: Cell<bool>,
    /// The latched comsub parse error's diagnostic has already been
    /// printed (by the body site that re-parsed it, in GNU's
    /// read-time shape — rubash#2751): the command_execute escalation
    /// must not add its own `syntax error in command substitution'
    /// line on top. GNU prints exactly one diagnostic for a `$(`-body
    /// syntax error, however deeply the substitution nests.
    last_command_substitution_error_reported: Cell<bool>,
    /// Sticky copy of the reported bit for the parent executor: a
    /// substitution child whose inner failure was already diagnosed
    /// sets this before its own checkpoint consumes the Cell, so the
    /// site that ran the child can propagate "already reported" up
    /// one level (rubash#2751 nesting face).
    comsub_error_reported_out: Cell<bool>,
    /// The comsub body whose parse error is currently latched was an
    /// old-style backtick substitution. GNU parses a backtick body at
    /// execution time inside the substituted child (subst.c string_locale ->
    /// parse_and_execute), so its syntax error kills only the child: the
    /// substitution yields empty, status 2 becomes the command's status,
    /// and the script continues (issue #515; `echo \`case x in\`` prints
    /// the `command substitution: line N:` diagnostic and rc 0). The
    /// `$(`-body fatal (read-time failure of the enclosing command) checks
    /// this flag before its escalation/abort sites.
    last_command_substitution_parse_error_backtick: Cell<bool>,
    /// A backtick body is being expanded RIGHT NOW — its inner
    /// parse/diagnostic layer must render as GNU's parse_and_execute
    /// child: `command substitution: line N:` prefix
    /// (error.c get_name_for_error with yy_input_name()=="command
    /// substitution") and a newline-terminated body reader.
    backtick_body_diagnostic: Cell<bool>,
    /// An arithmetic-fallback command-substitution body is being
    /// expanded RIGHT NOW — a `$((` span that failed GNU's
    /// chk_arithsub and fell back to a command substitution
    /// (subst.c:10841-10866 LPAREN arm -> comsub). Like a backtick
    /// body it is parsed in the substituted child at execution time
    /// (subst.c:7143 parse_and_execute), never read-parsed, so its
    /// parse error is contained: `command substitution: line N:`
    /// prefix, substitution empty, status 2, script continues
    /// (rubash#2677). Only the containment decision points consult
    /// this flag (see `comsub_body_parse_is_contained`); the
    /// backtick-only reader semantics (newline termination, the
    /// unclosed-input verdict) keep reading `backtick_body_diagnostic`.
    arith_fallback_comsub_body: Cell<bool>,
    /// GNU error.c:324-327 (parser_error): when exit_immediately_on_error
    /// is set at diagnostic time the shell prints only the FIRST line of a
    /// syntax-error report and immediately exit_shell(2)s — the offending
    /// -line echo (parse.y:6814 print_offending_line) never runs, and no
    /// enclosing eval/source containment applies (exit_shell is terminal).
    /// Errexit-active parse-error reports set this so the eval containment
    /// (execute_eval_source, rubash#306) propagates the ExitCode instead of
    /// swallowing it, and the two-line report collapses to one line.
    parser_error_errexited: Cell<bool>,
    /// GNU execute_cmd.c:626-652: `! CMD` sets CMD_INVERT_RETURN on the
    /// inner command, and with exit_immediately_on_error on it additionally
    /// gains CMD_IGNORE_RETURN (execute_cmd.c:652-656) — an inverted
    /// command's status never satisfies errexit. The grouped script drivers
    /// (run_script_with_history / the stdin loop) re-check
    /// `status != 0 && errexit` after each complete command and cannot see
    /// the node's flags, so the flat-command loop records here whether the
    /// last executed top-level command carried `!`; the drivers consult it
    /// before breaking (set-e1.sub `! true` under `set -o posix`).
    pub(crate) last_command_inverted: Cell<bool>,
    /// GNU execute_cmd.c:854-883: a compound command's OWN redirect failure
    /// abandons it with status 1 and returns BEFORE the :1204 invert step,
    /// so `! { :; } > bad` stays 1 (no flip) while `! true > bad` (simple
    /// command, flipped at :1204) is 0. Set at each compound's own
    /// do_redirections-failure adjudication (IoError from the apply stage
    /// only — never ExpansionFailure, never a body write error); simple
    /// commands never set it. The `!` flip sites (compound_exec
    /// execute_inverted_ast_command, ast_exec command dispatch) suppress
    /// the flip while it is set and leave it set: nested `! ! C` wrappers
    /// suppress in turn, and the innermost fork/call boundary that owns a
    /// flip of its own (subshell-region single-inverted-body at
    /// execute_cmd.c:1831, pipeline wait-side at :763) consumes it.
    /// Comsub / function / eval boundaries consume it without flipping
    /// (command_substitute has no :1831-equivalent); the flat-command loop
    /// clears it between top-level commands as a backstop. rubash#846.
    pub(crate) compound_redirect_failed: Cell<bool>,
    /// rubash#1025: expanded targets a compound command's prepare phase
    /// (the compound and brace prepare arms) already
    /// created through the noclobber O_EXCL open in
    /// create_redirect_output_prepared. The bind phase
    /// (open_compound_output_redirects) opens the SAME redirect again to
    /// bind the fd table; without this record its O_EXCL open fails on
    /// the file the prepare phase just created, so
    /// `set -C; { :; } > fresh` wrongly reports "cannot overwrite
    /// existing file" for a file that did not exist before the command.
    /// The bind phase consumes (removes) the record, a genuinely
    /// pre-existing file still fails in the prepare phase itself, and
    /// simple commands never consult the set.
    pub(crate) noclobber_prepared_targets: std::cell::RefCell<std::collections::HashSet<String>>,
    /// rubash#3828: redirect targets an earlier walk already opened,
    /// retained by redirect-list position so the bind walk adopts the
    /// entry's ONE open instead of re-opening the path. GNU
    /// do_redirections opens each redirect entry exactly once
    /// (redir.c do_redirection_internal -> redir_open); rubash splits
    /// that open across a validate/prepare walk and a bind walk, so
    /// the first walk's File is carried here keyed by
    /// `cmd.redirects` position. The tuple's String is the expanded
    /// target the producing walk saw — a consumer adopts only on an
    /// exact match, so a stale entry can never bind the wrong file.
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    pub(crate) pending_preopened_redirects: std::cell::RefCell<
        std::collections::HashMap<
            usize,
            (String, std::rc::Rc<crate::executor::fd_table::FileFd>, u64),
        >,
    >,
    /// rubash#3875: one-shot — this executor is a pipeline builtin
    /// stage's subshell and was handed the stage command's parked
    /// preopened handles (the parent executor's reject/stage gates
    /// already performed those entries' ONE open). The subshell's
    /// first reject gate keeps the parked entries instead of clearing
    /// them, so its probe and bind walks adopt the handles rather
    /// than re-opening a target the first open created without
    /// owner-write (umask masking 0200), which fails EACCES.
    pub(crate) preopened_pending_preserved_once: std::cell::Cell<bool>,
    /// rubash#3875: the pending channel's scoping generation. Every
    /// parked handle is stamped with the generation current when it
    /// was parked (see store_pending_preopened); the stamp advances
    /// once per command dispatch (execute_command) and once per
    /// pipeline element routing (route_pipeline_stage_streams), and
    /// the reject gate retires handles stamped by an older
    /// generation. A handle therefore lives only within the command
    /// (or pipeline element) whose walks parked it: that command's
    /// preparatory walks — compound prepare, pipeline admission
    /// probes, the output gates — all run inside one generation,
    /// while a previous command's leftovers can never be adopted by
    /// a later command whose redirect list happens to coincide in
    /// position and target text (the cross-command stale-handle
    /// binds: a shared offset and no fresh truncate).
    pub(crate) preopened_generation: std::cell::Cell<u64>,
    /// rubash#4325: the per-command snapshot of the RAW (pre-clamp)
    /// RLIMIT_NOFILE soft limit behind `Executor::open_files_limit`,
    /// stamped with the preopened generation that read it. The limit
    /// can only change when the `ulimit` builtin runs, and that
    /// builtin is itself a command whose own dispatch advances the
    /// generation — so within one generation the value cannot move,
    /// and the walks that consult the limit predicate per redirect
    /// entry (the #2635/#3195 list-position gates, the {var}
    /// allocator, the dup-alloc reporter) share ONE getrlimit instead
    /// of one per consultation. The fault-injection clamp still runs
    /// on every consultation (its trace counts queries), applied to
    /// the snapshot exactly as it was applied to a fresh read. A
    /// stamp mismatch (a later command, a pipeline routing) re-reads.
    pub(crate) open_files_limit_snapshot: std::cell::Cell<Option<(u64, Option<u32>)>>,
    /// rubash#4325: the per-command memo of
    /// `Executor::session_cwd_path_resolves` — (cwd path, cwd-anchor
    /// Arc identity, preopened generation, verdict). The anchor
    /// identity verdict costs two statx per call (the cwd path plus
    /// the anchor fd) and every anchored probe/create round of a
    /// relative redirect target re-asks it; within one command the
    /// answer cannot change (a `cd` is a separate command and moves
    /// the cwd key; an anchor replacement moves the Arc identity; an
    /// external rename mid-setup is the same exposure GNU's single
    /// pass has), so the walks share the first answer of the command.
    /// Per-command only — never a per-lifetime cache.
    /// The memo is consulted only inside the `#[cfg(unix)]` arm of
    /// `session_cwd_path_resolves` (the verdict is a statx identity
    /// comparison); the non-unix arm calls the uncached function
    /// directly, so on non-unix targets the field is initialized at
    /// both construction sites but never read. The targeted allow
    /// below records that cfg asymmetry instead of cfg-gating the
    /// field and its constructors.
    #[allow(dead_code)]
    pub(crate) cwd_anchor_verdict_memo:
        std::cell::RefCell<Option<(std::path::PathBuf, usize, u64, bool)>>,
    /// rubash#4325: redirect entries an earlier walk of THIS command
    /// already probed successfully, keyed by `cmd.redirects` position
    /// and stamped with the preopened generation (see
    /// RedirectProbeVerdict). The setup walk used to re-run the full
    /// probe battery — FIFO stat, anchor validation, a create-open
    /// whose File is discarded — in the pregate walk, again in the
    /// apply walk, and again in the mirror applier; a recorded verdict
    /// lets the later walks skip straight to the entry's limit gate,
    /// whose ordering against the probe (#3818: the probe's error
    /// surfaces first) is preserved because the recording walk ran
    /// probe-then-gate in list order and a failed walk aborts the
    /// dispatch before any later walk runs.
    pub(crate) redirect_probe_verdicts:
        std::cell::RefCell<std::collections::HashMap<usize, (String, u64, RedirectProbeVerdict)>>,
    /// The group's execute_ast ended by unwinding (`exit`, errexit, POSIX
    /// special-builtin failure, fatal expansion — GNU's
    /// jump_to_top_level(EXITPROG/ERREXIT/FORCE_EOF)). run_source converts
    /// the ExecuteError into a bare status; this flag lets the grouped
    /// drivers stop reading instead of treating it as an ordinary nonzero
    /// command status (builtins source5.sub: `. missing` under `set -o
    /// posix` exits the shell even without `set -e`).
    pub(crate) exit_jump_pending: Cell<bool>,
    /// GAP-2 (unixwin/niubash#863): the armed diagnostics capture.
    /// `None` — recording is off and every
    /// [`Executor::record_run_diagnostic`] call is a no-op (the
    /// direct-driver consumers, both binaries included, pay
    /// nothing and accumulate nothing). The Session contract arms
    /// it (`Some(empty)`) at a run's entry and drains it into the
    /// run outcome at the run's end, so a record exists only
    /// between one contract operation's arm and drain. A cloned
    /// child executor holds its own capture state: records a
    /// substitution child produces stay with the child, exactly
    /// the containment its text diagnostics have (issue #515).
    pub(crate) run_diagnostics: std::cell::RefCell<Option<Vec<RunDiagnostic>>>,
    /// Set by the dispatch-level errexit conversion sites when an
    /// Ok-completed command's failing status is converted into
    /// ExecuteError::ExitCode purely for errexit/POSIX-exit adjudication
    /// (execute_materialized_command's tail and its siblings in
    /// execute_command). GNU adjudicates errexit in execute_command's
    /// CALLER, so such a conversion is not a jump out of the command;
    /// execute_time_ast_command takes this mark to tell a converted
    /// status from a genuine unwind (exit builtin, FORCE_EOF), whose
    /// timing report GNU drops (rubash#1611). Cleared at every
    /// execute_time_ast_command entry and taken right after its inner
    /// dispatch, so a stale mark can never be consumed.
    pub(crate) errexit_status_converted: Cell<bool>,
    /// rubash#2117: set alongside errexit_status_converted by the ONE
    /// conversion site that is a POSIX special-builtin failure (the
    /// special_builtin_failed branch of execute_materialized_command's
    /// tail), so the ast_exec time branch can tell that death apart
    /// from a plain errexit conversion: its jump is gated on posix
    /// fatality (not on `set -e`) and on the flag surviving the time
    /// branch's own ERR-trap fire. Cleared at every
    /// execute_time_ast_command entry; taken by the time branch after
    /// its inner dispatch completes, so a stale mark is never consumed.
    pub(crate) posix_special_status_converted: Cell<bool>,
    /// rubash#2125: set by execute_exec when the `{var}` fd_var apply
    /// (apply_dynamic_fd_var_redirects) fails for an operand-bearing
    /// `exec`. GNU reaches that failure inside do_redirections, BEFORE
    /// exec_builtin's search/execve (exec.def:151+), so it is an
    /// ordinary redirection failure — status 1, shell continues —
    /// never exec.def's failed_exec exit, which covers only the
    /// search/execve failure. execute_exec_command consumes the mark
    /// to complete the command at status 1 WITHOUT routing through
    /// finish_exec_replacement. In POSIX mode the same failure takes
    /// the EX_REDIRFAIL jump instead (execute_cmd.c:4865-4875) and the
    /// mark is never set. One-shot: set and consumed within a single
    /// execute_exec_command call.
    pub(crate) exec_do_redirections_failed: Cell<bool>,
    /// Depth of enclosing execute_time_ast_command inner dispatches.
    /// While > 0, the dispatch-level errexit conversion sites convert
    /// WITHOUT firing the ERR trap: the timed command completes through
    /// execute_time_ast_command and the ast_exec time branch performs
    /// the single trap adjudication for it (the rubash#1277 design —
    /// the same treatment function and pipeline inners already get).
    /// Outside a timed dispatch the sites fire the trap themselves, as
    /// the plain list loop never adjudicates an Err completion
    /// (rubash#1611).
    pub(crate) timed_dispatch_depth: Cell<u32>,
    /// rubash#3325: set when a timed statement compound's OWN
    /// do_redirections failure was deferred to the time branch (the
    /// absorption arm / the marked-IoError passthrough under
    /// timed_dispatch_depth). Cleared by execute_time_ast_command before
    /// its inner dispatch; read after it to decide who owns the ERR
    /// adjudication (see timed_err_owned_by_body).
    pub(crate) timed_root_redirect_failure: Cell<bool>,
    /// rubash#3325: `Some(body_errexit)` when the timed command is a
    /// statement compound (brace/if/for/while/until/case/select) that
    /// completed without its own redirection failing — the ast_exec time
    /// branch then skips its final-status ERR adjudication and takes the
    /// errexit jump only when a body command's own errexit conversion
    /// (`body_errexit`, the errexit_status_converted mark) claimed it.
    /// GNU time_command (execute_cmd.c:1430) only calls
    /// execute_command_internal on the command; a statement compound
    /// never runs run_error_trap / the ERREXIT jump at its own level
    /// except for its do_redirections failure (execute_cmd.c:854-883), so
    /// its failing inner commands already adjudicated themselves.
    /// `None`: the time branch adjudicates the final status (simple,
    /// pipeline, subshell, `(( ))`, `[[ ]]`, function-call roots, and a
    /// compound root's own redirect failure).
    pub(crate) timed_err_owned_by_body: Cell<Option<bool>>,
    /// GNU execute_cmd.c:4887-4888 sets `special_builtin_failed = 1` when a
    /// POSIX special builtin returns an error status (> EX_SHERRBASE = 256).
    /// After the command (execute_cmd.c:1004-1017), if `posixly_correct &&
    /// interactive == 0 && special_builtin_failed`, the shell exits with the
    /// converted status. Rubash sets this flag in each special builtin that
    /// returns EX_USAGE/EX_UTILERROR/etc., and checks it in
    /// `execute_materialized_command` to exit the noninteractive POSIX shell.
    special_builtin_failed: Cell<bool>,
    /// Set by `route_builtin_buffered_output` when a builtin's buffered
    /// stdout/stderr could not be delivered because the target fd is
    /// closed — the executor-side analogue of GNU `sh_chkwrite`
    /// (builtins/common.c:320) turning the builtin's result into
    /// EXECUTION_FAILURE. Status-returning builtin wrappers read it via
    /// `take_builtin_write_failed` so the caller's
    /// `self.exit_code = self.execute_x(cmd)?` does not overwrite the
    /// write-failure status with the builtin's nominal zero.
    last_builtin_write_failed: Cell<bool>,
    /// Set by `fail_external_stdout_write` after an emulated external
    /// command (`cat`, `sed`, `tty`, `tput`) already wrote its bare
    /// stderr diagnostic and set `exit_code = 1`, so
    /// `execute_external_file_builtin` absorbs the unwinding `IoError`
    /// without letting `command_execute` prepend `self.error_prefix()`.
    external_write_diagnosed: Cell<bool>,
    /// How many LEADING words of the last alias expansion came from alias
    /// VALUES (parse.y push_string): only that prefix is alias-introduced
    /// syntax; every word after it is original input whose post-expansion
    /// content is DATA. execute_alias_expanded_syntax re-parses only when
    /// the prefix itself carries operators/assignments, and shell-quotes
    /// the tail words when rebuilding the source so their spaces/`=' cannot
    /// re-tokenize (modernish's `alias let='let --'` + `let "a = b"`
    /// became `let -- -- a = b` through the unquoted join + re-expansion).
    alias_introduced_words: Cell<usize>,
    /// GNU redir.c:298 redirection_expand expands each redirect word once,
    /// inside do_redirections' single left-to-right pass. Rubash resolves
    /// redirect targets in several passes (ambiguity precheck, fd-scope
    /// binding, post-hoc pipeline routing); this memo lets the passes share
    /// one expansion per Redirect node so `$((n+=1))`/`$(cmd)` in a target
    /// runs once per command execution. Cleared at each execute_command
    /// entry; keyed by node address, valid only within that command's
    /// execution span.
    redirect_target_memo: RefCell<HashMap<String, String>>,
    /// The field-count fact the ambiguity gate cannot recover from the
    /// carrier String: keys (same key as redirect_target_memo) whose
    /// expansion resolved through pathname expansion to EXACTLY ONE
    /// match. GNU subst.c:12645-12676 (glob_expand_word_list) returns
    /// one field per match, and glob matches are never word-split, so a
    /// single match is one field even when its name contains whitespace
    /// (rubash#1769: `> only*.txt` with one file `only one.txt` opens
    /// it, it is not AMBIGUOUS_REDIRECT). The carrier String joins
    /// multi-field results with ' ', which the textual gate cannot
    /// distinguish from one space-containing field — this set carries
    /// the count the gate needs. Cleared at each execute_command entry
    /// like redirect_target_memo; only the single-match arm sets it,
    /// every other arm (multi-match join, no-match literal, brace
    /// branches, failglob pattern) leaves the gate's existing behavior
    /// untouched, so an unquoted `$var` that word-splits stays ambiguous.
    redirect_target_single_glob_match: RefCell<HashSet<String>>,
    /// rubash#4300: the redirect nodes (same key as
    /// redirect_target_memo) whose target expansion failed with an
    /// arithmetic error — the diagnostic is already printed through
    /// the fd-2 dispatch at expansion time, so the ambiguity gates
    /// and the fd-var applier must not classify the failed word a
    /// second time (GNU redir.c stops after the expansion error).
    /// Recorded when the error is first observed and consulted by
    /// a later site for the SAME entry (the restricted diagnostic,
    /// the exec fd-var re-apply) after the first site consumed the
    /// latch. Cleared at each execute_command entry like
    /// redirect_target_memo.
    redirect_target_arith_error:
        RefCell<std::collections::HashMap<String, crate::executor::redirection::RedirectRejection>>,
    /// The transport fact the folded target string cannot carry: keys
    /// are folded redirect-target strings whose literal expansion
    /// carried raw-byte transport (a stored E000 pair or E400 escape).
    /// The byte spelling of a folded redirect target whose expansion
    /// carried raw-byte transport, computed at expansion time from
    /// the pre-fold text (transport_name_spelling_bytes): a folded
    /// byte char (e.g. U+009C for byte 0x9C) is indistinguishable from
    /// a genuine char of the same code point in the folded literal,
    /// so the spelling cannot be re-derived at open time
    /// (rubash#3218). Keyed by the folded literal; a later
    /// transport-carrying outcome for the same string in the same
    /// command span overwrites the record, but a no-transport outcome
    /// does NOT remove it (note_redirect_target_transport returns
    /// early) — so this map can hand one redirect another same-string
    /// redirect's verdict, and every consumer that holds the node must
    /// read `redirect_target_node_spellings` instead (rubash#3218 face
    /// 2, rubash#3372). Cleared at each
    /// execute_command entry like redirect_target_memo. Only the
    /// literal arms of expand_redirect_operand_fields record it;
    /// glob matches, procsub carriers and heredoc delimiters never
    /// do. (rubash#3104 p23, rubash#3218)
    redirect_target_transport_spellings: RefCell<HashMap<String, Vec<u8>>>,
    /// The same spelling keyed by redirect NODE (the
    /// redirect_target_memo key): the string-keyed record cannot
    /// serve two redirects in one command whose expansions fold to
    /// the SAME string with different transport verdicts — both
    /// expansions are recorded before either open runs — so the
    /// redirect walks, which hold the node, consult this map and get
    /// their own redirect's spelling. (rubash#3218)
    redirect_target_node_spellings: RefCell<HashMap<String, Vec<u8>>>,
    /// GNU subst.c:3565 do_assignment_internal expands an assignment RHS
    /// exactly once and subst.c:3576 hands the COMPUTED value to
    /// xtrace_print_assignment — the trace never re-runs the expansion.
    /// apply_permanent_assignments/apply_temporary_assignments record each
    /// computed value here so the command's xtrace rendering (and any other
    /// consumer needing the bound value) reuses it instead of executing a
    /// `v=$(cmd)` RHS a second time (`args=$(echo hi) echo x` under `set -x`
    /// must run `echo hi` once, rubash#254). Keyed by (name, raw value);
    /// cleared at each execute_command entry like redirect_target_memo.
    assignment_expansion_memo: RefCell<HashMap<(String, String), String>>,
    /// rubash#2062: memo for the alias-introduced select probe's
    /// first-word-bearing scan (alias_select.rs). The scan is a pure
    /// function of the command list, but the probe runs at every list
    /// index, so a long tail of wordless commands (plain assignments)
    /// was re-scanned at every index — Θ(N²) over an N-command list.
    /// The memo records (list address, list length, scan start, first
    /// word-bearing index); execute_ast_inner_walk saves and restores
    /// it around each list walk, so it can only ever describe the list
    /// currently executing.
    alias_select_scan_memo: RefCell<Option<(usize, usize, usize, usize)>>,
    /// GNU execute_cmd.c: external commands (and the forced fork of a
    /// wordless `{var}` command, execute_null_command:4203-4278) run
    /// do_redirections in the child — the `{var}` bind never reaches the
    /// parent environment. The generic fd_var application in
    /// execute_command records (resolved name, prior env_vars entry, prior
    /// typed-store entry, applier-bound descriptor) here so
    /// execute_external can undo the binding and release the descriptor
    /// after the child finishes. The descriptor element is the one the
    /// applier itself installed for the variable — None for a pure
    /// close record (`{var}<&-`), whose variable still names the
    /// CALLER's descriptor: undo must close the former, never the
    /// latter (rubash#2281).
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    fd_var_external_undo: Vec<(
        String,
        Option<String>,
        Option<crate::shell::variables::Variable>,
        Option<u32>,
    )>,
    /// rubash#2281: `{var}` close records deferred by the function
    /// fast path (see trap_exec::defer_fd_var_closes_for_function_call):
    /// (list position, descriptor) pairs the next execute_function on
    /// this executor applies once the call's own redirect binds are
    /// installed, so a bind-then-close list (`f 3<f {v}<&-`, v=3)
    /// observes GNU's single-walk order. Empty outside that window.
    fd_var_deferred_closes: Vec<(usize, u32)>,
    /// rubash#2272: descriptors a `{var}` redirection asks to close
    /// for the duration of one command — the targets of `{var}<&-` /
    /// `{var}>&-` and the sources of move-form dups (`{var}<&N-`).
    /// GNU applies a command's closes in the forked child (external
    /// commands) or scoped to the command (in-process faces), never
    /// as a permanent mutation of the parent's fd table: an
    /// `exec 9<file` binding survives `cmd {v}<&-` with v=9. The
    /// dynamic-fd applier therefore only RECORDS the closes here;
    /// apply_external_fd_delivery performs them in the table just
    /// before stamping what the child inherits, and
    /// undo_child_fd_var_redirects drops whatever no delivery
    /// consumed. (The exec face and the compound scope path keep
    /// their persistent closes — they do not record here.)
    ///
    /// rubash#2281: each record carries the position of its redirect
    /// entry in the owning command's `redirects` list. GNU's walk is
    /// ordered (redir.c:237), so a close takes effect AT its position:
    /// it revokes bindings earlier entries made (`cmd 3<file {v}<&-`,
    /// v=3 — the child sees 3 closed) and poisons dup sources for
    /// later entries (`cmd {v}<&- {w}<&9`, v=9 — the dup fails EBADF
    /// and the command does not run). Consumers (the redirect gate's
    /// overlay scan, the spawn delivery, the in-process application)
    /// apply the records positionally.
    fd_var_pending_closes: Vec<(usize, u32)>,
    /// rubash#2281: bumped by every apply_dynamic_fd_var_redirects
    /// run. A gate may fold fd_var_pending_closes into its scan only
    /// when the records carry the current generation (see
    /// fd_var_pending_close_generation): they then belong to the
    /// command the gate is validating, not to an enclosing command
    /// whose applier ran earlier.
    fd_var_close_generation: u64,
    /// rubash#2629: the binds the most recent successful
    /// apply_dynamic_fd_var_redirects run produced on this executor,
    /// recorded so a later helper walk over the SAME redirect list
    /// (the pipeline stream-routing bracket) can rebind them from
    /// the record instead of running the applier again — a second
    /// applier run re-expands every `{var}` target word, and a
    /// target with a side effect (`$((i+=1))` in the filename,
    /// `$(mktemp)`) then evaluates twice where GNU's single
    /// do_redirections pass (redir.c:237) evaluates it once. The
    /// record is replaced by every successful apply and cleared by
    /// every failed one; see FdVarApplySnapshot.
    fd_var_apply_snapshot: Option<trap_exec::FdVarApplySnapshot>,
    /// rubash#2281: the fd_var_close_generation value whose applier
    /// run recorded the current fd_var_pending_closes contents.
    fd_var_pending_close_generation: u64,
    /// rubash#2272: snapshots of the fd-table entries (and prior
    /// fd-closed markers) that apply_external_fd_delivery closed for
    /// a spawn from fd_var_pending_closes, so
    /// undo_child_fd_var_redirects can restore the parent's bindings
    /// once the command completes.
    fd_var_close_restore: Vec<(
        u32,
        Option<crate::executor::fd_table::FdEntry>,
        Option<String>,
    )>,
    /// rubash#1646: descriptors a `{var}` redirection opened under
    /// `shopt varredir_close` on a command-scoped application. GNU closes
    /// them when the owning command COMPLETES (redir.c undo_redirections
    /// at execute_cmd.c command end); closing at application time — the
    /// previous behavior — rejected the command's own `>&$var` writes
    /// with EBADF and silently dropped a `>(...)` consumer's whole
    /// stream. execute_dynamic_fd_var_redirect therefore only RECORDS
    /// the fd here; execute_command drains the records its command added
    /// (watermark discipline, so nested commands keep their own closes).
    deferred_varredir_closes: Vec<u32>,
    /// builtins/read.def read_timeout: absolute deadline for `read -t N`
    /// (and the TMOUT default). Set only while a `read` builtin call is
    /// active; consulted by the genuinely blocking endpoints (inherited
    /// process stdin, coproc pipes) — buffered endpoints never wait.
    pub(crate) read_deadline: Option<std::time::Instant>,
    /// A bounded read expired mid-line: GNU assigns the partial input and
    /// returns 128+SIGALRM=142 (read.def:539-562 `goto assign_vars`).
    pub(crate) read_timed_out: bool,
    /// rubash#1250: an untrapped SIGINT aborted a blocking `read` — the
    /// ForegroundBuiltinSigintGuard routed it to the pending-signal
    /// mailbox and the read loop's slice poll consumed it. GNU read.def:
    /// the interrupted read assigns NOTHING and returns 128+SIGINT.
    /// Reset by arm_read_deadline at every `read` entry.
    pub(crate) read_interrupted_signal: Option<i32>,
    /// True while a `read` input acquisition holds the foreground
    /// SIGINT guard (external_inner::ForegroundBuiltinSigintGuard), so
    /// the blocking read loops know their slice polls may consume an
    /// untrapped SIGINT from the mailbox.
    pub(crate) read_sigint_guard_armed: bool,
    /// GNU read.def:949 `retval = eof ? EXECUTION_FAILURE : SUCCESS`: the
    /// record read exhausted its input before the delimiter (`read -d ''`
    /// over a NUL-free stream, `read v` without a trailing newline). The
    /// partial record is still assigned; only the status becomes 1. Merged
    /// with the fd-table copy by `take_read_eof_no_delimiter`.
    pub(crate) read_eof_no_delimiter: bool,
    /// niubash#684: the armed inherited-stdin transport read fd 0 itself
    /// and hit a genuine EOF (zero-length read) with no record to serve.
    /// GNU builtin_read reads exactly ONE descriptor
    /// (builtins/read.def:294) and a zread EOF ends the builtin
    /// (read.def:767 `eof = 1`; :949 `retval = eof ? EXECUTION_FAILURE`)
    /// — EOF is a verdict, not a "try the next transport" signal. The
    /// read builtin's None cascade consults this flag so an EOF on the
    /// process stdin is never re-asked of a second blocking reader
    /// (which swallowed the EOF and consumed the NEXT input line as the
    /// record). Reset beside read_eof_no_delimiter at every acquisition;
    /// set only by read_inherited_process_stdin's EOF-with-nothing
    /// return, never by a timeout/interrupt break.
    pub(crate) read_process_stdin_eof: bool,
    /// rubash#3944: the `-d` option word's FIRST RAW BYTE (read.def:385
    /// `delim = (unsigned char)*list_optarg`). The delimiter char widened
    /// from a byte word (`-d $'\351'`, `-d $'\377'`) is indistinguishable
    /// from the same typed Latin-1 character, whose UTF-8 encoding starts
    /// with a DIFFERENT byte — the record scanners key on the word's byte,
    /// never on the char's encoding. `None` unless `-d` was given (a
    /// fresh `read` clears it beside the `delimiter` init).
    pub(crate) read_delim_word_byte: Option<u8>,
    /// rubash#2339: `read -e`/`-E` was given (builtins/read.def:321-328:
    /// both set `edit`; -E adds bash's completion flavor). Derived from
    /// the option words in execute_read beside the `silent` derivation
    /// and consulted by the editor hook in read_input_for_command_inner:
    /// the editor engages only when the read descriptor is a real
    /// terminal, mirroring read.def:489-497 (on a non-terminal, edit is
    /// cleared and the plain scanner runs).
    pub(crate) read_edit_armed: bool,
    /// The `-i` text for the armed editor (read.def:334 itext, inserted
    /// by edit_line's startup hook). Captured in execute_read BEFORE
    /// the legacy `initial_text = None` discipline, which the plain
    /// scanner paths must keep: without an editor the text never
    /// reaches the variable (rubash#270).
    pub(crate) read_edit_initial_text: Option<String>,
    /// The expanded `-p` prompt for the armed editor's repaints
    /// (edit_line receives the prompt, read.def:697; when editing, the
    /// prompt is the editor's to show — read.def:670 prints it directly
    /// only when edit == 0).
    pub(crate) read_edit_prompt: Option<String>,
    /// rubash#1141: production timing of the input currently staged on
    /// FUNCTION_STDIN (a pipeline stage's captured producer output), so
    /// `read`/`select` can judge an armed deadline against the stream's
    /// real arrival schedule instead of its materialization instant.
    /// Installed/restored by the sequential pipeline driver alongside
    /// the FUNCTION_STDIN pair; substitution clones inherit it (their
    /// reads draw on the same stream). See timed_input.rs.
    pub(crate) timed_stdin: Option<timed_input::SharedTimedInput>,
    stdout_capture: Option<Vec<u8>>,
    stderr_capture: Option<Vec<u8>>,
    /// niubash#345: while a shell-side pipeline producer (compound `while`/
    /// `for`/`until`, ...) streams its fd 1 into the NEXT stage's OS pipe
    /// instead of the in-memory capture. Set by
    /// `execute_shell_writer_pipeline` around the producing stage; inherited
    /// by the stage's subshell (command_substitution_executor). Default fd-1
    /// writes go to this raw handle; a broken pipe (the downstream consumer
    /// exited) terminates the producing stage with the SIGPIPE status (141)
    /// so an unbounded shell-side writer stops exactly like GNU's
    /// SIGPIPE-killed pipeline element, instead of buffering forever.
    pipeline_stdout_stream: Option<crate::fd::HANDLE>,
    /// rubash#761: while a shell-side pipeline CONSUMER (a builtin tail such
    /// as `true`/`:`/`read`/`echo`) reads the NEXT upstream external
    /// producer's stream from a real OS pipe instead of the in-memory
    /// FUNCTION_STDIN mirror. Set by
    /// `execute_external_prefix_streaming_tail` around the consuming stage;
    /// the stage's readers (`read`, ...) then pull fd 0 = this raw pipe
    /// handle, so an unbounded producer (`yes`, ...) is closed/terminated the
    /// moment the consumer stops reading, exactly like GNU's forked element
    /// whose read end closes when the rightmost command exits. Without it the
    /// sequential loop materialized the producer's whole stream and never
    /// reached the consumer (`yes | true` drained into RAM forever).
    /// Mirrors `pipeline_stdout_stream` for the consumer side.
    pipeline_stdin_stream: Option<crate::fd::HANDLE>,
    /// rubash#2483: while a concurrent pipeline driver (the shell-writer
    /// path, the streaming sandwich) runs a shell-side stage whose fd 2
    /// disposition is the ambient live stderr, the function/compound stage
    /// funnels leave the stage clone's stderr UNCAPTURED, so the body's
    /// diagnostics write the live descriptor as produced — GNU forks the
    /// element with the shell's own fd 2 (execute_cmd.c:2620
    /// execute_pipeline), so its writes land in real time alongside the
    /// other elements' streams. The default (captured) mode assembles the
    /// stage's stderr into its result and the driver emits it only when
    /// the stage completes, which reorders it against every stream the
    /// stage was supposed to interleave with. Set/restored by the driver
    /// around the stage call; never set for a stage whose own redirects
    /// claim fd 2, nor while an enclosing stderr capture is armed.
    pipeline_stage_stderr_live: bool,
    /// rubash#4445: set by the pipeline driver for a stage whose
    /// downstream stage never reads its stdin (`... | true`): the
    /// stage's output pipe is reader-less, so the stage funnels arm
    /// the capture's dead-pipe byte budget (shell_options) and the
    /// producer's writes fail with EPIPE once the pipe capacity is
    /// exhausted, as under GNU (BUG_PUTIOERR).
    pipeline_stage_dead_pipe: bool,
    /// rubash#2693: the just-finished stage's stdin feed ended on a
    /// broken pipe — the consumer closed the inter-member pipe early.
    /// In GNU the feed's bytes are the PREVIOUS element's own writes:
    /// a producer whose consumer goes away dies by SIGPIPE
    /// (execute_cmd.c:1670 reset_signal_handlers leaves it SIG_DFL)
    /// and reports 141, never the completed status the emulation
    /// recorded. The stage's writer thread sets the flag; the pipeline
    /// driver consumes it to rewrite the preceding status. Set only by
    /// a feed carrying an upstream stage's output (never a stage-0
    /// heredoc/FUNCTION_STDIN payload — the flag lands on
    /// `statuses[..]`, which stage 0's feed predates).
    pipeline_stage_feed_sigpipe: Cell<bool>,
    /// rubash#3091: the stage just executed was a member that died
    /// without running (command lookup miss, exec classification, or
    /// a failed spawn — GNU's forked child reporting shell_execve's
    /// verdict and exiting 126/127). Its inter-member pipe read end
    /// was closed before the upstream element wrote, so the stage
    /// loop's producer-SIGPIPE verdict applies the dead-reader
    /// branch: any produced payload dies on EPIPE unless the
    /// producer was an in-process simple builtin whose write beat
    /// the dead child's exit.
    pipeline_stage_spawn_dead: Cell<bool>,
    /// niubash#144: outcome of the external stdio plan from the last
    /// `apply_external_redirects` (ordered-walk shared handles), consumed
    /// by the immediately following `spawn_external_process`. `Some(..)`
    /// means the child already owns real handles for fd 1/2 and the legacy
    /// capture-replay routes MUST NOT touch the command again (an empty
    /// replay would re-open `>f` and truncate the child's live output);
    /// `CapturePipe` additionally carries the ONE shared pipe the plan
    /// bound the merged fds to (a command substitution's pipe, GNU
    /// subst.c:7143 command_substitute) for the post-exit drain into the
    /// active capture. `None` means the planner declined and the legacy
    /// split/capture routes own the command untouched.
    external_stdio_outcome: Option<external_redirects::ExternalStdioOutcome>,
    /// Set by the per-fd legacy branches of `apply_external_redirects` when
    /// they hand the child a `Stdio::piped()` stream for a shape the stdio
    /// planner declined — the parent must then drain that pipe (a full pipe
    /// deadlocks the child) and route the bytes to the resolved fd
    /// endpoint. Reset at the start of every `apply_external_redirects`.
    external_stdio_piped_fallback: bool,
    host_external_command_handler: Option<HostExternalCommandHandler>,
    /// rubash#2235: bindings of the command's OWN numbered input
    /// redirects (`3<file`, `3< <(...)`) that
    /// `apply_external_stdin_redirect` opened while resolving an
    /// fd-0 dup (`<&3`) against the command's ordered list — GNU's
    /// do_redirections (redir.c:237) walks ONE list in the child, so
    /// the dup and the binding share one open file description.
    /// Stashed here so the immediately following
    /// `spawn_external_process` stamps/pins the SAME description for
    /// the child's fd slot instead of opening the target a second
    /// time. Reset at the start of every `apply_external_redirects`.
    own_input_bindings:
        std::collections::HashMap<u32, std::rc::Rc<crate::executor::fd_table::FileFd>>,
    /// rubash#2238: a foreground external command that inherits the
    /// shell's stdin stream (the FUNCTION_STDIN mirror or a virtual
    /// fd-0 text endpoint) is handed a duplicate of one open file
    /// description holding the unread remainder, so the child's reads
    /// advance a position the parent can measure — GNU fd 0 is one
    /// kernel description whose offset every consumer shares
    /// (lib/sh/zread.c:99). The pending fold records that description
    /// between `apply_external_stdin_redirect` and the settle in
    /// `execute_external`, which moves the stream cursor by exactly
    /// the measured consumption instead of the old drain-to-EOF
    /// accounting. `None` outside that window.
    pending_stdin_fold: Option<external_setup::PendingStdinFold>,
    /// rubash#2590: consumption folds for own input bindings resolved
    /// during the in-flight external dispatch (plain or pipeline
    /// stage); settled when that dispatch's child exits — see
    /// `external_setup::OwnBindingFold`. Empty outside that window.
    pending_own_binding_folds: Vec<external_setup::OwnBindingFold>,
    #[cfg(windows)]
    elevation_handler: Option<ElevationHandler>,
    external_command_backend: ExternalCommandBackend,
    /// The thread-locale table this executor found at construction. Drop
    /// restores exactly this state, so same-thread fork copies neither erase
    /// nor leak into the enclosing executor's synchronized locale variables.
    saved_thread_locale: Option<crate::locale::LocaleVarTable>,
    /// rubash#4205: this lineage's view of its process environment (see
    /// `session_env`): the block it was born into plus its own writes,
    /// replacing the G-03 process-env mirror + write journal. Fork copies
    /// (`command_substitution_executor`) share the parent's handle, as
    /// they used to share the one process block. Nothing is restored at
    /// Drop: the process environment is never written.
    session_env: SessionEnv,
    /// Whether this executor's own children project the `__RUBASH_*`
    /// carriers its lineage wrote (`compose_child_environment`). True for
    /// a lineage root; false for a fork copy, whose spawns never projected
    /// them while the writes were attributed to the parent's G-03 journal
    /// (the fork copy's own journal stayed empty) — kept byte-identical.
    session_env_owner: bool,
    history_provider: Option<crate::history::SharedHistoryProvider>,
    /// The engine's dispatch-time stamp ledger for the provider list,
    /// parallel to it (niubash#646). GNU stamps every add_history at the
    /// add moment (readline/history.c hist_inittime); on the provider
    /// contract the host records the accepted line before the engine sees
    /// it, so the engine stamps when it first observes the entry — the
    /// interactive dispatch (`pre_process_interactive_line`) and the
    /// builtin's own provider mutations (`history -s` appends, `-d`
    /// removals, `-c`), reconciling by position each time. `Rc<RefCell>`
    /// so an Executor fork copy (command_substitute's clone) shares the
    /// ledger exactly like it shares the provider itself — a subshell's
    /// `history` listing must not fork the stamps off the parent's.
    /// Hosts that carry their own stamps report them through
    /// `HistoryProvider::entry_timestamps` (niubash#622) and take
    /// precedence when the channel is aligned and non-empty.
    provider_stamp_ledger: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod expw_perf_tests;

#[cfg(test)]
mod splits_gate;

#[cfg(test)]
mod markers_decoder_tests;
