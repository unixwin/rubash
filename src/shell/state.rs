//! Shell semantic state — the single isolation boundary for subshells.
//!
//! GNU reference: `execute_cmd.c:1576 execute_in_subshell` runs `( list )`
//! and `subst.c:7143 command_substitute` runs `$( )` in forked children, so
//! every mutable shell datum — variables, aliases, functions, positional
//! parameters, local scopes, completion specs, the history list, job
//! bookkeeping — is isolated by the fork copy and discarded on child exit.
//! Rubash executes flat subshells and command substitutions in-process, so
//! the same boundary is expressed as `ShellState::clone`: cloning produces
//! the child's state, and assigning the parent's saved clone back restores
//! it. New semantic shell state MUST be added here — never as an Executor
//! field — so isolation stays automatic instead of depending on
//! hand-maintained save/restore lists that drift (the alias/function leak
//! that motivated this structure came from exactly such a list).
//!
//! rubash#2245: the clone is copy-on-write per store. GNU's fork copies
//! the tables through the kernel's copy-on-write pages, so a child pays
//! only for what it writes; the heavy stores here reproduce that profile
//! — the typed variable store is layered (`VariableStore`: shared base +
//! private write layer), the mirror table's sub-maps and the function,
//! alias, completion, positional and local-scope stores are `CowStore`
//! handles that the clone shares and the first write through a shared
//! handle copies. Value semantics are unchanged: no write through one
//! state is ever visible through a clone of it. Only stores whose every
//! mutation needs `&mut` may become `CowStore` (see `cow.rs`); the
//! `Cell`/`RefCell` latches keep their field-by-field clone below.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use crate::builtins::alias::Alias;
use crate::builtins::complete::CompletionRegistry;
use crate::executor::{FunctionBody, FunctionDefInfo, FunctionDefinitionLocation, RandomGen};
use crate::history::SessionHistory;
use crate::parser::CommandNode;
use crate::shell::Variable;

use super::cow::CowStore;
use super::var_table::{VarAttrs, VarTable};
use super::variables::VariableStore;

/// rubash#2058: call-stack state a fork-shaped respawn inherits from
/// its parent (docs/design/respawn-transport-census.md). GNU's fork
/// children (subst.c:6362 process_substitute, execute_cmd.c:1576
/// execute_in_subshell, coproc make_child) copy the parent's
/// FUNCNAME / BASH_SOURCE / BASH_LINENO / BASH_ARGV / BASH_ARGC stacks
/// verbatim (variables.c); a respawned `rubash -c` child re-imports
/// only its process environment, so the four spawn sites stamp the
/// parent's effective views and `Executor::new` installs them here.
/// The dynamic views compose the child's own frames above these.
///
/// The three stack views are captured as the parent's EFFECTIVE views
/// (post main-frame rendering), so composition is plain concatenation.
/// The BASH_ARGV bottom frame is NOT here: when materialized it seeds
/// `bash_arg_bottom` at birth like any installed frame; the
/// unmaterialized state is represented by `argv_bottom` staying out of
/// that cell plus `in_function` gating read-time synthesis
/// (variables.c:1656 get_bashargcv initializes only at
/// variable_context == 0).
#[derive(Clone, Debug, Default)]
pub(crate) struct InheritedForkFrames {
    /// Effective FUNCNAME view at spawn (may end in "main").
    pub(crate) function_names: Vec<String>,
    /// Effective BASH_SOURCE view at spawn.
    pub(crate) sources: Vec<String>,
    /// Effective BASH_LINENO view at spawn (may end in "0").
    pub(crate) linenos: Vec<String>,
    /// BASH_ARGV frames above the bottom frame, innermost first.
    pub(crate) argv_frames: Vec<String>,
    /// BASH_ARGC frame counts, matching `argv_frames`.
    pub(crate) argc_frames: Vec<String>,
    /// The parent executed with variable_context > 0 at spawn time:
    /// an unmaterialized BASH_ARGV stays unmaterialized in the child.
    pub(crate) in_function: bool,
    /// The parent ran a script file (shell.c open_shell_script's main
    /// frame existed): the child's FUNCNAME view gains "main" beneath
    /// its own frames, and its BASH_SOURCE raw stack holds only real
    /// frames (no $0 bottom entry is installed on the respawn path).
    pub(crate) has_main_frame: bool,
}

/// The projection of GNU's `this_shell_builtin` / `last_shell_builtin`
/// pair (builtins/common.c:69-70) that the interactive exit path reads:
/// execute_cmd.c:4810-4813 (`run_builtin`) rolls `last = this; this =
/// builtin` at every builtin dispatch, a function call rolls with
/// `this = NULL`, and a disk (external) command never rolls. Only the
/// classes builtins/exit.def `exit_or_logout` distinguishes are named —
/// its `exit_immediate_okay` set is {exit, logout, jobs} — every other
/// builtin and every function call is `Other` (rubash#2397).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BuiltinDispatchClass {
    None,
    Exit,
    Logout,
    Jobs,
    Other,
}

/// The materialized contents of the getter-backed dynamic variable
/// cells (rubash#2973; see the `dynamic_cells` field on ShellState).
#[derive(Debug, Clone, Default)]
pub struct DynamicCellState {
    /// Last value a by-name read (or an assignment) stored into the
    /// cell, keyed by variable name. Absent = never materialized:
    /// listings render the bare name.
    pub(crate) values: HashMap<String, String>,
    /// Names whose cell has earned att_integer. GNU's integer
    /// dynamics carry the attribute from initialization
    /// (variables.c:1858-1875), but SECONDS earns it lazily: only a
    /// getter fire (variables.c:1294-1295, via set_int_value) marks
    /// it, so an unread SECONDS lists without `-i`.
    pub(crate) integer_earned: std::collections::HashSet<String>,
    /// Whether the GROUPS cell has ever been regenerated by a read
    /// (variables.c regen_pgroups path): before that the cell is an
    /// empty array and listings render `GROUPS=()`.
    pub(crate) groups_materialized: bool,
}

/// rubash#3198: the inode anchor for the session cwd (see the
/// `cwd_anchor` field on ShellState). `path` records which cwd value
/// the handle was opened for; the handle is only spent when the cwd
/// field still equals it but no longer resolves by name. On non-Unix
/// targets there is no fchdir, so the anchor carries the path only
/// and the spawn stamp falls back to leaving the child unstamped
/// (inherit) instead of failing the spawn on a deleted directory.
#[derive(Debug, Clone)]
pub(crate) struct CwdAnchor {
    // Unix-only consumer: external_inner compares the anchor path with cwd.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) path: PathBuf,
    #[cfg(unix)]
    pub(crate) dir: std::sync::Arc<std::fs::File>,
}

#[derive(Debug)]
pub struct ShellState {
    /// variables.c shell_variables — typed store carrying attributes,
    /// arrays, and assoc maps.
    pub(crate) variables: VariableStore,
    /// variables.c shell_variables flat mirror — env/option carrier map,
    /// plus the structured attribute map (variables.h:124-133 att_* port;
    /// see `var_table`). Kept in sync with `variables` at mutation sites
    /// during the ongoing typed-store migration.
    pub(crate) env_vars: VarTable,
    /// The session's current working directory, in physical (native)
    /// form. GNU keeps the cwd in the process (builtins/cd.def cd_builtin
    /// -> chdir), so a forked child inherits a COPY of it — ShellState
    /// Clone is this port's fork boundary, and this field rides the
    /// clone. The PROCESS cwd is not session state (multi-session
    /// stop-bleed G-02): `cd`/`pushd`/`popd` move only this field, every
    /// spawn passes it as `Command::current_dir`, and engine-internal
    /// relative path resolution anchors here. `$PWD` in `env_vars` is
    /// the logical display twin maintained by the cd family; this field
    /// is the physical truth the filesystem sees.
    ///
    /// rubash#3268 (e): the EMPTY path is a first-class value of this
    /// field — the honest "unknown". It is installed only at birth,
    /// when the process was started inside an already-deleted
    /// directory and the birth getcwd failed: GNU has no string for
    /// that state at all (its only state is the process inode), so no
    /// string may be invented — the previous "/" fallback made the
    /// whole session live in the root directory. The birth anchor
    /// (below) is opened on "." at the same moment and names this
    /// empty value, so every two-state consumer takes the anchor
    /// route for the session's whole abnormal life; the first
    /// successful cd replaces field and anchor and the state ends.
    /// An empty field never resolves and never equals a real
    /// directory — code that would join or display it must treat it
    /// as "no known directory", not as a path.
    pub(crate) cwd: std::path::PathBuf,
    /// rubash#3198: an open directory handle anchoring `cwd`, kept so a
    /// spawn can still land a child in the session cwd after the
    /// directory has been UNLINKED. GNU's cwd lives in the process
    /// (builtins/cd.def cd_builtin -> chdir), so a deleted cwd stays a
    /// valid cwd for forked children (execute_cmd.c execute_disk_command
    /// forks and the child inherits it; no path is ever re-resolved).
    /// Under G-02 this port's process cwd never moves, so the path
    /// string was the only carrier — and `Command::current_dir(path)`
    /// re-resolves it at spawn time, failing ENOENT once the directory
    /// is gone and refusing EVERY external spawn with 127. The anchor
    /// is the inode-level twin of the field: refreshed whenever the
    /// cwd is (re)entered while its path still resolves, and consumed
    /// by the spawn stamp (executor::external_inner::stamp_spawn_cwd)
    /// via fchdir when the path no longer resolves. A RefCell because
    /// spawn faces include &self routes (the comsub shortcut spawner);
    /// the anchor is a cache of an OS resource, not session semantics —
    /// a stale anchor is only ever used when its recorded path still
    /// equals the cwd field, and the field remains the truth.
    ///
    /// Normally lazy (opened by the first consumer that finds the
    /// path resolvable). rubash#3268 (e): the ONE eager case is a
    /// birth inside an already-deleted directory — the birth capture
    /// in Executor::new opens "." (which succeeds on a deleted
    /// directory, exactly as it does on a live one) and installs the
    /// anchor naming the empty "unknown" field (or a validated
    /// respawn's adopted field), because no later moment can recover
    /// that inode once the path is gone.
    pub(crate) cwd_anchor: RefCell<Option<CwdAnchor>>,
    /// GNU's `the_current_working_directory` (builtins/common.c:589):
    /// the shell's LOGICAL cwd, a value of its own, distinct from both
    /// the physical `cwd` field above (the getcwd truth) and the $PWD
    /// variable in `env_vars` (a bind target a user assignment can
    /// desynchronize). GNU keeps exactly one such string: `cd` in
    /// logical mode sets it from sh_canonpath's textual canonicalization
    /// (builtins/cd.def change_to_directory), `pwd -L` prints it
    /// verbatim (cd.def pwd_builtin), and startup adopts an inherited
    /// $PWD into it when the value names the current directory
    /// (variables.c:907 set_pwd). rubash used to re-derive this value
    /// from $PWD on every read, which lost it whenever the variable was
    /// reassigned, unset, non-canonical, or pointed at a directory the
    /// physical field no longer named (rubash#2796/#2797/#2799). The
    /// cd family and the startup funnel maintain this field; other
    /// movers (pushd/popd) do not, so readers must confirm it still
    /// names `cwd` before trusting it and fall back to the derived
    /// value when it does not. `None` until a session funnel seeds it,
    /// and `None` again after a failed physical resolution poisons it
    /// (rubash#3349: GNU builtins/cd.def:183-191 resetpwd frees
    /// the_current_working_directory, leaving it NULL, so the next
    /// logical face re-derives through the getcwd gate instead of
    /// printing the stale value). Like `cwd`, it rides the Clone fork
    /// boundary.
    pub(crate) logical_cwd: Option<String>,
    /// rubash#618/#616: element writes append one storage segment in O(1)
    /// instead of re-rendering every key, so the storage string accumulates
    /// duplicate segments until the next canonical render folds them. This is
    /// how many appends each array is still allowed before that render runs;
    /// it is seeded from the array's own entry count, so a compaction costs
    /// O(entries) once per O(entries) appends (amortized O(1) per write) and
    /// the string never exceeds twice its canonical length, keeping read-side
    /// parses as cheap as before. A scheduling hint only: a stale budget moves
    /// the compaction, never the resulting value.
    pub(crate) array_compact_budget: CowStore<HashMap<String, u32>>,
    /// rubash#2130: the session's invocation shape as typed state —
    /// GNU keeps exactly this in process-local globals
    /// (shell.c:497-503 `login_shell`, shell.c:540-549
    /// `interactive_shell`), never in the environment. The
    /// `__RUBASH_INTERACTIVE` / `__RUBASH_LOGIN_SHELL` entries in
    /// `env_vars` are a write-through projection of these fields
    /// (every host funnel that writes the entry also writes the
    /// field — `Executor::set_env` / `remove_env` /
    /// `mark_login_shell` / whole-table restore), kept for the
    /// faces that render the carrier; engine DECISIONS read these
    /// fields, so an in-session script assignment to the carrier
    /// can no longer flip the session's shape (the forgery surface
    /// #2130 closes; the cross-process half was #2259, the
    /// inheritance half #2129). Like `cwd` above, the fields ride
    /// the ShellState Clone fork boundary: a forked child has its
    /// parent's shape.
    pub(crate) invocation_interactive: bool,
    pub(crate) invocation_login: bool,
    /// rubash#2961: GNU's `forced_interactive` (flags.c:174) — the
    /// state `which_set_flags` renders the `i` letter of `$-` from.
    /// Startup seeds it from the invocation shape (shell.c) exactly
    /// like `invocation_interactive`, so it is seeded at that
    /// field's same write-through funnels; afterwards only
    /// change_flag moves it, which the set builtin reaches solely
    /// for an `i` hidden in an inline `-o` operand (`set -ovi` —
    /// a standalone ±i is refused by the pre-scan). It decides
    /// NOTHING but the rendered letter: engine decisions keep
    /// reading `invocation_interactive`, so `set -ovi` in a script
    /// does not make the session interactive, matching GNU (only
    /// `$-` changes). Like the invocation fields it rides the
    /// Clone fork boundary: a subshell renders the letter too.
    pub(crate) forced_interactive: bool,
    /// lib/readline/histexpand.c:94 `history_comment_char`, as armed by
    /// variables.c:6168-6177 sv_histtimefmt: the first bind that leaves
    /// HISTTIMEFORMAT existing sets it to '#' and NOTHING ever resets
    /// it — unsetting HISTTIMEFORMAT only clears
    /// history_write_timestamps. This latch is that process-global's
    /// port: once true it stays true for the session (rubash#3535).
    /// It rides the Clone fork boundary like the invocation fields:
    /// a forked child inherits the parent's comment char.
    pub(crate) history_comment_char_armed: bool,
    /// alias.c aliases. Copy-on-write across the fork copy (rubash#2245).
    pub(crate) aliases: CowStore<HashMap<String, Alias>>,
    /// Monotonic counter bumped whenever `aliases` is mutated, used to
    /// key/invalidate the runtime parse cache (`eval` / `trap` / `source`).
    pub(crate) alias_generation: u64,
    /// Non-counting newline byte offsets for pre-expanded `$(...)` /
    /// `${ ... }` comsub bodies (rubash#3838): the pre-pass expands
    /// comsub bodies at parse time, so runtime `tokenize_comsub_body`
    /// needs to know which `\n`s were introduced by alias expansion.
    pub(crate) comsub_alias_newlines: CowStore<HashMap<String, Vec<usize>>>,
    /// variables.c shell_functions. This and the three definition maps
    /// below are copy-on-write across the fork copy (rubash#2245): a
    /// child that defines or unsets no function shares the parent's.
    pub(crate) functions: CowStore<HashMap<String, FunctionBody>>,
    /// Redirect words parsed at function definition time, applied at call.
    pub(crate) function_definition_redirects: CowStore<HashMap<String, CommandNode>>,
    /// Definition-shape metadata (body kind, def redirects).
    pub(crate) function_def_infos: CowStore<HashMap<String, FunctionDefInfo>>,
    /// Definition source locations for DEBUG trap reporting.
    pub(crate) function_definition_locations: CowStore<HashMap<String, FunctionDefinitionLocation>>,
    /// variables.c positional_params ($1..$#, $*, $@). Copy-on-write
    /// across the fork copy (rubash#2245).
    pub(crate) positional_params: CowStore<Vec<String>>,
    /// Offset-window base for `shift` (variables.c `loptend` port): `$1`
    /// is `positional_params[positional_offset]`, `$#` is
    /// `len - offset`. `shift n` bumps the offset instead of
    /// clone+drain; `set --` replaces the storage and resets it to 0.
    /// Invariant: `offset <= len` (empty window is `offset == len`).
    pub(crate) positional_offset: usize,
    /// execute_cmd.c/jobs.c pipeline status vector ($PIPESTATUS).
    /// The PIPESTATUS array object as sparse (index, status) entries
    /// in ascending index order with unique indices — the live ARRAY
    /// of variables.c:6291 set_pipestatus_array, whose writer
    /// preserves existing indices (update in place / insert at
    /// position) and only rebuilds densely when the element count
    /// shrinks past the status count. Only meaningful while
    /// `pipestatus_shape` is `LiveArray`; reads of element 0 (the
    /// scalar `$PIPESTATUS`, arithmetic contexts) resolve by INDEX,
    /// never by position in this list (rubash#1364 R3).
    pub(crate) pipestatus: Vec<(i64, i32)>,
    /// variables.c:6291 set_pipestatus_array PIPESTATUS cell shape
    /// (rubash#1363/#1364): the status writer stores straight into the
    /// ARRAY object and never consults att_readonly — it is a no-op
    /// unless the PIPESTATUS cell currently holds an array object.
    /// A valueless declaration (`readonly`/`declare`/`export` naming
    /// PIPESTATUS before any command materialized it) creates an
    /// att_invisible cell with NO array object (array_insert(NULL)
    /// fails silently), and a scalar assignment creates a scalar cell;
    /// both shapes freeze the vector until an array-shaped bind
    /// (compound/element assignment, or `declare -a` over a scalar)
    /// installs an array object.
    pub(crate) pipestatus_shape: PipestatusShape,
    /// variables.c FUNCNAME stack.
    pub(crate) function_name_stack: Vec<String>,
    /// execute_cmd.c `this_command_name` — the simple-command name
    /// currently in force for `builtin_error_prolog`. GNU installs it
    /// after word expansion (execute_cmd.c:4800) and clears it when the
    /// simple command returns (execute_cmd.c:4952); the Rc lets the
    /// command-completion guard clear the same cell without borrowing
    /// the executor. ShellState clones deep-copy the value because a GNU
    /// fork copy owns an independent cell.
    pub(crate) this_command_name: Rc<RefCell<Option<String>>>,
    /// The value `this_command_name` held while the current simple
    /// command's words were expanded. GNU's expand_declaration_argument
    /// (subst.c:12949) runs make_internal_declare during word expansion —
    /// before execute_simple_command installs the command word at
    /// execute_cmd.c:4800 — so its diagnostics read the pre-install label.
    /// rubash defers that preprocessing into the builtin body, so the
    /// expansion-time label is captured here at the install point.
    pub(crate) expansion_command_name: Rc<RefCell<Option<String>>>,
    /// variables.c BASH_ARGC/BASH_ARGV stacks.
    pub(crate) bash_argc_stack: Vec<String>,
    pub(crate) bash_argv_stack: Vec<String>,
    /// The BASH_ARGV bottom frame (the shell's own positional parameters,
    /// reversed into display order) installed by init_bash_argv the first
    /// time the arg arrays materialize (rubash#1051). A RefCell because
    /// GNU's materialization can happen inside the variables.c getter
    /// (get_bashargcv) during a read, where the executor is shared.
    /// None while the arrays have never been initialized.
    pub(crate) bash_arg_bottom: std::cell::RefCell<Option<Vec<String>>>,
    /// rubash#3909: GNU variables.c `bash_argv_initialized` — the third
    /// state of the BASH_ARGV/BASH_ARGC bottom frame. `bash_arg_bottom`
    /// alone cannot tell "never initialized" (None, a top-level read
    /// must synthesize from the live window) from "initialized with no
    /// frame" (None, a top-level read must show ()). The flag is set
    /// exactly where GNU sets it: by `init_bash_argv`
    /// (variables.c:5640-5650, which sets it even when the push is a
    /// no-op because the arrays do not exist yet), by the startup
    /// bind (shell.c:1504-1529 `bind_args` sets it when it pushes a
    /// frame), and by the startup extdebug arming sites (which run
    /// before any binding, mirroring run_shopt_alist shell.c:576). It
    /// is never cleared — not by `shopt -u extdebug`, not by a
    /// rebind — exactly like GNU's. A Cell because the flag is read
    /// from shared-executor paths (the getter, function entry) and
    /// ShellState is already !Sync.
    pub(crate) bash_argv_initialized: std::cell::Cell<bool>,
    /// rubash#2973: the materialized CELL contents of the getter-
    /// backed dynamic variables (variables.c INIT_DYNAMIC_VAR). GNU
    /// dynamics are real shell_variable cells: a by-name read fires
    /// the getter, which stores the computed value INTO the cell, and
    /// enumeration (declare/typeset/set listings) renders the CELL —
    /// a never-read dynamic lists as a bare name, a read one lists
    /// with its (possibly stale) cached value. rubash computes these
    /// values on demand outside the variable table, so this cache is
    /// the cell: the read path records every materialization here,
    /// listing paths render from here instead of re-firing getters.
    /// A RefCell for the same reason as bash_arg_bottom (reads happen
    /// under a shared executor), and Clone rides it across the fork
    /// boundary like any cell.
    pub(crate) dynamic_cells: std::cell::RefCell<DynamicCellState>,
    /// variables.c BASH_LINENO/BASH_SOURCE stacks.
    pub(crate) bash_lineno_stack: Vec<String>,
    pub(crate) bash_source_stack: Vec<String>,
    /// rubash#3125: the `$0` seed value installed into
    /// `bash_source_stack` by `set_env(__RUBASH_SCRIPT_NAME)`, if
    /// any. The seed is a local device — GNU's `bash_source_a`
    /// (variables.c:5721 `push_source`) holds only real frames, so
    /// the BASH_SOURCE views must pop the bottom entry ONLY when it
    /// really is the seed. An interactive session never installs one
    /// (`None`), so its bottom entry is a real sourced-file frame
    /// and must survive. The seed, when present, is always the
    /// bottom entry: seeding replaces the whole stack with one
    /// element, real frames only ever enter at index 0
    /// (`push_bash_source`, function entry) and leave from index 0.
    pub(crate) bash_source_seed: Option<String>,
    /// rubash#2482: frames an ExitCode/LastpipeExit unwind deliberately
    /// left on the three call stacks above. GNU's fatal unwinds
    /// (errexit via execute_cmd.c's exit_immediately_on_error, the
    /// word-expansion DISCARD jump — subst.c:4296/13104
    /// exp_jump_to_top_level, sig.c:490 jump_to_top_level) longjmp
    /// straight past execute_function's frame pop, so the EXIT trap
    /// action executes with the dying call stack still installed
    /// (FUNCNAME/BASH_LINENO/BASH_SOURCE name the failed function;
    /// bats' tracing ring and its $BASH_SOURCE exclusion both read
    /// that stack). The function epilogue therefore skips its pops
    /// for exactly those unwinds and counts the leaked frames here;
    /// the EXIT trap funnel drops them once the action has run, and
    /// fork-boundary restores roll the count back with the stacks
    /// (it rides Clone like the stacks themselves).
    pub(crate) exit_unwind_leaked_frames: Cell<usize>,
    /// rubash#2058: the fork-inherited call-stack frames a respawned
    /// child was born with (see InheritedForkFrames). None for ordinary
    /// shells; the dynamic views read the child's own frames above
    /// these, exactly like GNU's fork copying the parent's stacks.
    pub(crate) inherited_fork_frames: Option<InheritedForkFrames>,
    /// rubash#2202: per-function source-line spans a respawned child
    /// was born with (the __RUBASH_FORK_FN_SPANS stamp; see
    /// parser::CommandLineSpan). When the definition of a named
    /// function executes in the child, the re-parsed body's node
    /// lines are re-seeded from the recorded span and the entry is
    /// consumed — a later redefinition keeps its own lines. Empty
    /// for ordinary shells.
    pub(crate) respawn_function_line_spans:
        std::collections::HashMap<String, Vec<crate::parser::CommandLineSpan>>,
    /// rubash#2332: source-line spans of the transported TEXT body a
    /// respawned child was born with (the __RUBASH_FORK_ROOT_SPANS
    /// stamp; see docs/design/respawn-root-line-spans.md). The child's
    /// main source IS that body (an async `( list ) &` / coproc
    /// compound body re-rendered as `-c` text), so the -c driver's
    /// reader units re-seed their node lines from this vector —
    /// GNU's fork child executes the parent's parsed tree, whose
    /// nodes keep their parse lines (make_cmd.c:196), and needs no
    /// transport. None for ordinary shells; consumed progressively
    /// (respawn_root_span_cursor) and dropped once fully applied or
    /// found misaligned.
    pub(crate) respawn_root_line_spans: Option<Vec<crate::parser::CommandLineSpan>>,
    /// rubash#2332: prelude function-definition commands at the head
    /// of the child's `-c` source still to skip before the root spans
    /// start applying (the async respawn renders
    /// background_function_prelude ahead of the body; coproc children
    /// have no prelude, so 0).
    pub(crate) respawn_root_span_skip: usize,
    /// rubash#2332: entries of respawn_root_line_spans consumed so
    /// far by the -c driver's reader units.
    pub(crate) respawn_root_span_cursor: usize,
    /// variables.c variable_context — local scope stacks. Copy-on-write
    /// across the fork copy (rubash#2245): a substitution inside a
    /// function shares the frames until it pushes or edits one.
    pub(crate) local_var_scopes: CowStore<Vec<HashMap<String, Option<String>>>>,
    pub(crate) local_attr_scopes: CowStore<Vec<HashMap<String, VarAttrs>>>,
    pub(crate) local_typed_scopes: CowStore<Vec<HashMap<String, Option<Variable>>>>,
    /// alias.c expansion recursion guard stack.
    pub(crate) expanding_aliases: Vec<String>,
    /// execute_cmd.c loop_level — break/continue scope boundary.
    pub(crate) loop_depth: usize,
    /// Loop depth inherited across a fork boundary (command substitution
    /// body, simple pipeline/async element): GNU's fork copies loop_level
    /// into the child, whose parse_and_execute is not wrapped by
    /// execute_in_subshell, so break/continue there are meaningful and
    /// silently end the child's own command list (builtins/break.def
    /// check_loop_level sees loop_level > 0). Compound elements and `( )`
    /// subshells DO pass execute_in_subshell, which resets loop_level to 0
    /// (execute_cmd.c:1642, Posix interp 842), so those boundaries leave
    /// this at 0 (rubash#1064, rubash#1065).
    pub(crate) inherited_loop_depth: usize,
    /// rubash#2851: loop depth banked across subshell boundaries for
    /// the SIGTSTP stop-unwind. GNU jobs.c:4341-4343 sets `breaking =
    /// loop_level` in the WAITING shell — the loop owner's level, read
    /// across the fork — but execute_in_subshell resets the child's own
    /// loop_level to 0 (execute_cmd.c:1641-1642), so a wait inside a
    /// subshell sees depth 0. Each subshell entry accumulates `live
    /// loop_depth + 1` here (the +1 is the boundary itself: the forked
    /// child's own frame, which the unwind must cross); the stop arms
    /// read `subshell_saved_loop_depth + live loop_depth` as the count,
    /// and each subshell boundary consumes one level on close.
    /// Function/trap entries never touch this: they reset only the live
    /// depth, so a stop inside a function body's subshell still carries
    /// the enclosing loops (the parent's wait verdict), while a stop
    /// inside a plain function body reads 0 + 0 and the loop continues
    /// (execute_cmd.c:5359). NOT compat-gated: the parent's wait verdict
    /// needs the depth at any compat level — the compat gate governs
    /// only break/continue INSIDE the child (inherited_loop_depth).
    /// The boundary save/restore (clone at entry, wholesale restore at
    /// close) reverts this to the enclosing frame's value, so a closed
    /// boundary never leaks budget outward.
    pub(crate) subshell_saved_loop_depth: usize,
    /// rubash#2969: GNU's pending loop-control flags (builtins/break.def:55
    /// `int breaking`, :58 `int continuing`). A break/continue executed
    /// inside a DEBUG trap action does NOT unwind in GNU — the builtin
    /// only ASSIGNS the flag (break.def:88 `breaking = newbreak`, :133
    /// `continuing = newcont`); the command-entry gate
    /// (execute_cmd.c:635-636) skips every command entered while a flag
    /// stands, and the loop drivers consume one level after each body
    /// (execute_cmd.c:3108-3118). These live in ShellState beside
    /// loop_depth so the flat `( )` region boundary (clone at entry,
    /// wholesale restore at close) gives them fork semantics for free:
    /// a flag set inside a region dies at the restore, exactly like the
    /// forked child's copy. Outside a DEBUG trap action both stay 0 and
    /// break/continue unwind through ExecuteError as before.
    pub(crate) loop_breaking: usize,
    pub(crate) loop_continuing: usize,
    /// rubash#817 read-unit identity for the executor-level alias same-read
    /// guard (arithmetic_aliases.rs alias_defined_on_current_line). GNU
    /// expands an alias use only when the definition was consumed by an
    /// earlier read of the SAME input stream (parse.y read-time expansion);
    /// `read_generation` is the stream identity of the commands executing
    /// now, and `read_generation_ceiling` is the monotonic high-water every
    /// nested read unit draws a fresh value from, so sibling units never
    /// share an identity. enter_read_unit/exit_read_unit push/pop at the
    /// evalfile.c:253-257 push_stream boundaries (builtins/source/
    /// execution.rs for `source`, executor/trap_exec.rs execute_eval_source
    /// for `eval`). Cloned across the fork boundary like every C global —
    /// a subshell body is the same read unit as its parent.
    pub(crate) read_generation: usize,
    pub(crate) read_generation_ceiling: usize,
    /// shell.c:183 `current_command_number` (init 1): the reader_loop
    /// increments it per command list read, before execution (eval.c:178).
    /// `\#` in prompt expansion reads it (parse.y:6568-6574; in a script
    /// `${var@P}` sees decoding_prompt == ps0_prompt == NULL, so the
    /// ps0/ps1/ps2 compensation does NOT apply and the raw counter shows).
    /// Copied across the fork boundary like every C global.
    pub(crate) command_number: usize,
    /// variables.c funcnest / function call depth.
    pub(crate) function_depth: usize,
    /// variables.c dollar_vars_changed bookkeeping for `set` scope.
    pub(crate) dollar_vars_changed_by_set: bool,
    /// builtins/common.c:70 `this_shell_builtin` reduced to the one bit
    /// the #2126 conversion reads: whether the most recent simple-
    /// command dispatch in the current flow was `eval`, `source` or
    /// `.`. GNU assigns the global on every simple-command dispatch
    /// (execute_cmd.c:4813; NULL for function and disk-command
    /// dispatches) and never restores it when a command or frame
    /// completes, so a later evalstring parse error is adjudicated
    /// against the dispatch that most recently ran — the eval/source
    /// that opened the string arms it, any other dispatch disarms it.
    /// Forked contexts run in clones of this state (the comsub
    /// executor clones ShellState wholesale; flat-subshell regions
    /// save/restore it), which reproduces GNU's per-process isolation;
    /// pipeline stages additionally snapshot/restore this bit around
    /// the stage (execute_pipeline_stage).
    pub(crate) last_dispatch_was_eval_or_source: bool,
    /// GNU builtins/common.c:69-70 `this_shell_builtin` /
    /// `last_shell_builtin`, rolled at builtin dispatch
    /// (execute_cmd.c:4810-4813) and read only by the interactive
    /// exit/logout job check (builtins/exit.def `exit_or_logout`,
    /// rubash#2397). Forked contexts clone the state wholesale, like
    /// the eval/source tracker above.
    pub(crate) this_builtin_class: BuiltinDispatchClass,
    pub(crate) last_builtin_class: BuiltinDispatchClass,
    /// lib/sh/random.c RANDOM/SRANDOM generator state.
    pub(crate) random_state: RandomGen,
    /// execute_cmd.c subshell_level.
    pub(crate) subshell_depth: Cell<usize>,
    /// The login_shell reset GNU performs at a REAL subshell boundary:
    /// execute_cmd.c:1636-1637 (execute_in_subshell) and
    /// execute_cmd.c:5474-5475 (execute_subshell_builtin_or_function)
    /// both run `login_shell = interactive = 0` ("Subshells are neither
    /// login nor interactive"), so the effective login state a builtin
    /// sees is `invocation_login && !subshell_login_cleared`. The
    /// command-substitution fork is NOT such a boundary: subst.c:7143
    /// command_substitute's child setup (subst.c:7258 make_child
    /// FORK_COMSUB; subst.c:7303-7350) sets `interactive = 0` and ORs
    /// SUBSHELL_COMSUB into subshell_environment but never touches
    /// login_shell, so `$(logout)` in a login shell still logs out —
    /// it silently exits the substitution child (rubash#2438).
    /// subshell_depth cannot carry this distinction: it is GNU's
    /// subshell_level (BASH_SUBSHELL), which the comsub child ALSO
    /// increments. Set at the `( )` region entries (ast_exec flat
    /// region, compound_exec scoped subshell, and the comsub body's
    /// textually stripped `( )` group); like subshell_source_text it is
    /// written only after the entry clone_for_child_save, so the
    /// wholesale boundary restore reverts it, and fork copies inherit
    /// it through Clone exactly as a forked child inherits
    /// login_shell == 0.
    pub(crate) subshell_login_cleared: Cell<bool>,
    /// jobs.c:223 `job_control` — the live job-control VARIABLE, as
    /// distinct from the monitor option flag. The flag and the
    /// variable move together only while the flag is being written
    /// (flags.c:257 routes `set -m`/`set +m` through set_job_control)
    /// and at shell startup (shell.c:647 set_job_control
    /// (interactive_shell); shell.c:1858 for a `-m` invocation). A
    /// fork boundary erases ONLY the variable (jobs.c:5356-5366
    /// without_job_control, called from execute_in_subshell and
    /// execute_subshell_builtin_or_function) while the flag letter
    /// rides into the child's `$-` untouched — empirical GNU 5.3.20:
    /// `set -m; (echo $-)` prints `hmBc` while `fg`/`suspend` in the
    /// same subshell report "no job control". The command-
    /// substitution fork does NOT erase it (subst.c:7143
    /// command_substitute never touches job_control), so a cloned
    /// state simply inherits the value there. Writers: the `set`
    /// builtin's monitor writes (replayed in the executor's set
    /// dispatch), `Executor::set_shell_option` (the startup/API
    /// funnel), and the boundary resets at the execute_in_subshell
    /// entries (rubash#2487).
    pub(crate) job_control: Cell<bool>,
    /// print_cmd.c make_command_string of the innermost enclosing
    /// `( )` subshell, rendered at subshell entry (executor
    /// execute_subshell_command_with_redirects / the ast_exec region
    /// open). GNU's waitchld death notice names the WHOLE job command
    /// (jobs.c:4625), so an `exec`ed command dying by signal inside
    /// the parens is reported against this text, not its own
    /// last-member text (rubash#1493). Set only after the entry
    /// clone_for_child_save, so the wholesale boundary restore
    /// reverts it to the parent's value like every other field here.
    pub(crate) subshell_source_text: Option<String>,
    /// The reader unit currently executing: its verbatim source text
    /// and the line offset the driver parsed it under (absolute line =
    /// offset + string-relative line). GNU's parser holds the current
    /// input in shell_input_line while it reads, so a syntax error
    /// inside a command-substitution body — parsed by GNU inside the
    /// enclosing reader — echoes the ENCLOSING line verbatim
    /// (parse.y:6814 print_offending_line); rubash parses the body at
    /// expansion time, when only the body fragment survives on the
    /// error node, so the driver parks the unit text here for the
    /// unit's extent (run_source_impl_inner's guard) and the comsub
    /// body reporter reads the physical line back out of it
    /// (rubash#2783). Fork copies inherit it through Clone exactly as
    /// a forked child inherits the parent's input stream position.
    pub(crate) reader_unit_source: std::cell::RefCell<Option<(std::rc::Rc<str>, usize)>>,
    /// execute_cmd.c subshell_environment & SUBSHELL_COMSUB — set while a
    /// `$( )`/backtick body runs (shared-executor and cloned-executor
    /// paths). jobs.c:3837-3843 start_job refuses fg/bg inside it.
    pub(crate) in_command_substitution: Cell<bool>,
    /// print_cmd.c:445 indirection_level_string / shell.c:186
    /// indirection_level: how many parse_and_execute-style command lists
    /// are stacked ABOVE the shell's base reader (eval.c:63-70). The xtrace
    /// prefix repeats PS4's first character once per level, so a trap
    /// action (trap.c:496 parse_and_execute) traces as `++...` under
    /// `set -x`. rubash's base is 0 (indistinguishable from GNU's 1: both
    /// render the PS4 unchanged); each nested trap action adds one.
    pub(crate) xtrace_indirection_level: Cell<usize>,
    /// print_cmd.c:445 indirection_level_string suspends xtrace while it
    /// expands PS4 (`change_flag ('x', FLAG_OFF)` around
    /// decode_prompt_string, restored afterwards). While suspended,
    /// `xtrace_enabled()` reads false so command substitutions inside PS4
    /// run untraced (rubash#1040), and `shell_option_flags()` omits `x`
    /// so `$-` expanded in PS4 context has no `x` (rubash#1042) — both
    /// match the C flag flip. A depth counter (not the env var itself)
    /// so an inner `set -x` cannot re-enable tracing mid-expansion and
    /// recurse unboundedly (a `PS4='$(set -x; ...)'` body hangs GNU 5.3
    /// the same way; the gate terminates instead).
    pub(crate) xtrace_suspended: Cell<usize>,
    /// execute_cmd.c:199 stdin_redir — the global recording whether the
    /// currently executing control structure redirected fd 0
    /// (execute_cmd.c:828 sets it from stdin_redirects, redir.c:1435).
    /// eval.c:181 clears it before each top-level reader command. An
    /// async `cmd &` consults it (execute_cmd.c:2837): with job control
    /// off or inside a subshell, a cleared flag sends the child's stdin to
    /// /dev/null; a set flag inherits the redirected stream instead.
    pub(crate) stdin_redir: Cell<bool>,
    /// rubash#3605: one-shot `pipe_in != NO_PIPE` marker for a pipeline
    /// element's own compound dispatch. GNU's element grandchild
    /// (execute_cmd.c:4570 `stdin_redir |= pipe_in != NO_PIPE`, and the
    /// execute_in_subshell re-dispatch at :1731-1739/:1759-1764 that
    /// consumes `command->redirects` before the inner
    /// execute_command_internal sees them) decides stdin_redir at two
    /// sites that need this bit: the `( )` assign at :1733
    /// (`stdin_redirects(own) || pipe_in`) and the :826 control-structure
    /// assign, which GNU skips for pipe-connected elements because the
    /// redirects are already NULL there. Set on the compound stage
    /// clone; consumed (replace(false)) at the element's own compound
    /// dispatch so nested `( )`/control structures never see it — a
    /// nested `( )` assigns `own redirects || NO_PIPE` and clears the
    /// inherited flag, exactly like GNU (`{ ( cat & wait ); } <file`
    /// feeds the async cat /dev/null, not the file).
    pub(crate) element_pipe_stdin: Cell<bool>,
    /// jobs.c bookkeeping — the job registry (jobs.c `jobs` array /
    /// `job_table`): bash-observable job identity, pipeline pids, states,
    /// and notification bits. Process handles are Executor resources and
    /// never cloned. GNU jobs.c last_made_pid ($!).
    pub(crate) job_table: crate::jobs::table::JobTable,
    pub(crate) last_background_pid: Option<u32>,
    /// GNU jobs.c `last_procsub_child`: the pid of the most recently
    /// spawned process-substitution child (real consumer/producer or
    /// fork placeholder). A bare `wait` settles it — and only it —
    /// when it is also `last_background_pid` (jobs.c
    /// wait_for_background_pids tail; rubash#2560).
    pub(crate) last_procsub_pid: Option<u32>,
    /// pids of coproc processes → bound array variable name (coproc.c
    /// coproc_setvars keeps c_name so coproc_unsetvars can unbind even on
    /// bind failure).
    pub(crate) coproc_names: HashMap<u32, String>,
    /// pcomplete.c completion spec registry. Copy-on-write across the
    /// fork copy (rubash#2245): with bash-completion loaded it holds
    /// hundreds of specs, and a prompt's `$( )` never writes them.
    pub(crate) completion_specs: CowStore<CompletionRegistry>,
    /// pcomplete.c:180 `pcomp_curcs` port: the compspec COPY governing the
    /// live completion attempt, set for the duration of the governing
    /// spec's dynamic actions (pcomplete.c:1520-1531
    /// gen_progcomp_completions saves/restores around nesting) so the bare
    /// `compopt` form can operate on it (complete.def:862-886
    /// compopt_builtin). `None` outside a completion function run.
    ///
    /// The handle is SHARED across state clones, like `bind_registry`
    /// below: in GNU these are process globals, and rubash runs `compgen`
    /// in-process, so a completion function that reaches `compgen` through
    /// a command substitution executes on a fork-copy executor whose
    /// `compopt` mutation must still land on the attempt's live copy and
    /// fold back into candidate generation (rubash#2611; the copy is
    /// installed and restored value-wise by the attempt owner, so sharing
    /// the cell does not leak it across attempts).
    pub(crate) pcomp_curcs: Rc<RefCell<Option<crate::builtins::complete::Compspec>>>,
    /// pcomplete.c:181 `pcomp_curcmd` port: the command name whose compspec
    /// `pcomp_curcs` governs (printed by the bare `compopt` report form,
    /// complete.def:872 print_compopts (pcomp_curcmd, ...)). Shares the
    /// `pcomp_curcs` handle.
    pub(crate) pcomp_curcmd: Rc<RefCell<Option<String>>>,
    /// Readline's RL_STATE_COMPLETING port: the depth of the host
    /// completion attempts currently in flight
    /// (`Executor::complete_line`, including nested `compgen`
    /// runs, exactly as rl_complete_internal keeps the bit set while
    /// programmable completion runs the -F/-C generators). A depth,
    /// not a bit: nested attempts (an inner attempt driven through
    /// one `Session::begin_completion_attempt` guard while an outer
    /// attempt is in flight) must not clear the window for the
    /// outer attempt when they return. The bare `compopt` form is
    /// accepted only while this is nonzero AND
    /// [`Self::pcomp_curcs`] is set (complete.def:865).
    pub(crate) line_completion_depth: u32,
    /// readline binding registry (`bind` builtin's data plane):
    /// function/macro bindings and the `bind -x` command map
    /// (bashline.c:4771 init_unix_command_map). Unlike session_history,
    /// the Rc is SHARED across clones: readline keymaps are process-global
    /// C globals in GNU, so a `bind` inside a subshell must reach the
    /// parent's world (there is no fork to isolate it).
    pub(crate) bind_registry: crate::shell::bind_registry::SharedBindRegistry,
    /// bashhist.c per-session history list. Cloned deeply (not the Rc) so a
    /// subshell's `history` mutations cannot reach the parent — GNU gets
    /// the same isolation from the fork copy.
    pub(crate) session_history: Option<Rc<RefCell<SessionHistory>>>,
    /// histexpand.c process statics (search_string, search_match, subst_lhs,
    /// subst_rhs) that persist across history expansions within one shell —
    /// GNU keeps them as globals for the process lifetime. Carried here so
    /// the interactive pre_process_line path
    /// (script_driver::pre_process_interactive_line) keeps them across
    /// calls even when a host provider owns the list.
    pub(crate) interactive_hist_engine: crate::history_expand::HistEngineState,
    /// Arithmetic expansion error flags (subshell boundary).
    /// GNU expr.c raises FORCE_EOF on unbound variable under `set -u`;
    /// these flags isolate errors in command substitutions from the outer shell.
    /// TODO: Move to ShellState::clone() for automatic isolation (requires &mut self API change)
    pub(crate) arithmetic_expansion_error: Cell<bool>,
    pub(crate) arithmetic_nonfatal_error: Cell<bool>,
    pub(crate) arithmetic_fatal_error: Cell<bool>,
    pub(crate) arithmetic_nounset_error: Cell<bool>,
    /// rubash#1238: the readonly diagnostic for a failed arithmetic bind
    /// was already printed by the evaluation-order drain's Readonly arm;
    /// the command-layer reporters must not follow it with a synthesized
    /// syntax error (GNU prints exactly one line for `((ro++))`).
    pub(crate) arithmetic_readonly_error: Cell<bool>,
    /// Latch for a nounset fatal raised while expanding a `[[ =~ ]]`
    /// operand (rubash#1177): the diagnostic prints at detection inside
    /// conditional evaluation (which returns only an i32 status), and
    /// execute_conditional_command_with_redirects converts the latch to
    /// the FORCE_EOF exit, mirroring arithmetic_nounset_error's flow
    /// through execute_bare_arithmetic_command.
    pub(crate) conditional_nounset_error: Cell<bool>,
    pub(crate) arithmetic_last_error_category:
        Cell<Option<crate::executor::arithmetic::ArithmeticErrorCategory>>,
    /// Bad substitution flag (subshell boundary).
    /// GNU subst.c:10277 - a mid-expansion bad substitution kills the
    /// substitution's command list, never the enclosing word's command.
    /// TODO: Move to ShellState::clone() for automatic isolation (requires &mut self API change)
    pub(crate) parameter_bad_substitution: Cell<bool>,
    /// rubash#3969: class marker for the verdict currently held by
    /// `parameter_bad_substitution`. GNU returns two different sentinels
    /// for the two bad-substitution classes: the `${...}` class is
    /// &expand_wdesc_fatal under posixly_correct (subst.c:10277-10288),
    /// but expand_word_internal's `` ` `` case — the brace-product
    /// unclosed-backquote verdict — returns the plain
    /// &expand_wdesc_error in every mode (subst.c:11568-11593), so its
    /// exp_jump_to_top_level(DISCARD) is never promoted to FORCE_EOF
    /// (oracle: GNU-as-sh prints the diagnostic, continues the script,
    /// exits 0). `report_brace_product_backquote_failure` sets this
    /// marker when it raises the latch (first verdict wins, like GNU's
    /// first expansion failure of a word list); the posix-fatal
    /// consumers gate their FORCE_EOF arm on it, and every site that
    /// clears or restores the latch clears or restores the marker
    /// with it.
    pub(crate) bad_substitution_discard_only: Cell<bool>,
    /// One-shot print budget for the `bad substitution` diagnostic
    /// (rubash#3499). GNU subst.c:10277-10288 reports the FIRST
    /// expansion failure of a word list and abandons the rest, so a
    /// word (or element) expanded on several paths — the pipeline
    /// scan plus the dispatch arms, a speculative concurrent attempt
    /// plus the sequential re-expansion — must print the diagnostic
    /// exactly once per latch lifetime. The verdict latch above still
    /// sets at every site; only the print is deduplicated. This cell
    /// rides every boundary the verdict rides (clone, interior
    /// snapshot, comsub clears, the verdict consumers) so a spent
    /// budget can neither suppress a later command's diagnostic nor
    /// re-print inside one command's expansion.
    pub(crate) bad_substitution_reported: Cell<bool>,
    /// A redirect-target pathname expansion failed under failglob (GNU
    /// subst.c:12668 report_error + exp_jump_to_top_level(DISCARD) inside
    /// redirection_expand -> expand_words_no_vars). The diagnostic prints
    /// at detection (expand_word.rs expand_redirect_operand_fields); the
    /// first redirect-expansion site of the command (the simple-command
    /// redirect gate, the compound redirect appliers) consumes the flag
    /// and aborts the command list with status 1, like the argument-word
    /// failglob port.
    pub(crate) redirect_failglob_error: Cell<bool>,
    /// Non-consumed latch for the same event: the stage-subshell boundary
    /// (pipeline_stages.rs execute_compound_pipeline_stage) reads it to
    /// propagate the abort OUT of the stage instead of letting the parent
    /// routing phase re-expand and open the failed target (GNU performs one
    /// do_redirections in the forked child and the parent never applies the
    /// element's redirections at all).
    pub(crate) redirect_failglob_seen: Cell<bool>,
    /// variables.c this_command_name / BASH_COMMAND source — the command
    /// text the DEBUG trap reports. A command substitution evaluates it
    /// against the substitution's own source; the clone boundary restores
    /// the outer command automatically.
    pub(crate) debug_trap_command: RefCell<Option<String>>,
    /// print_cmd.c xtrace_fd — resolved descriptor xtrace writes to
    /// (-1 = stderr). variables.c sv_xtracefd resolves BASH_XTRACEFD on
    /// each assignment to it.
    pub(crate) xtrace_fd: Cell<i32>,
    /// The BASH_XTRACEFD value `xtrace_fd` was last resolved against, so
    /// xtrace writes can realign when the variable changed through a path
    /// that skipped the resolve hook (read/local/unset/direct store).
    pub(crate) xtrace_fd_source: RefCell<String>,
    /// subst.c:7143 command_substitute — a `<(cmd)` word names a
    /// pipe-like stream: every open shares one offset that drains on
    /// read (procsub.tests count_lines: repeated `wc -l < $1` ->
    /// 1,0,0,0,0). rubash writes the capture to a temp file so real
    /// external argv consumers get a path; in-shell opens of a
    /// registered path serve the remaining bytes and advance the shared
    /// offset. The `Rc` keeps the stream shared across `ShellState`
    /// clones, matching fork's shared open file description.
    pub(crate) procsub_streams: RefCell<HashMap<PathBuf, Rc<RefCell<ProcSubStream>>>>,
    /// rubash#1691: ad-hoc carrier temps written when a registered
    /// stream (or a text/fd endpoint) is served to a consumer that
    /// needs a real `File` — `open_input_redirect`'s consume branch and
    /// `open_fd_read_endpoint` write the remaining bytes to a FRESH
    /// temp, hand out the opened File, and park the path here; the
    /// per-command process-substitution finish removes the files.
    /// Before this list existed the paths were dropped at the write
    /// site and the carriers leaked in $TMPDIR for the shell's whole
    /// lifetime. A clone starts empty: a fork child may only drain
    /// carriers it wrote itself, never the parent's pending ones.
    pub(crate) procsub_adhoc_carriers: RefCell<Vec<PathBuf>>,
    /// rubash#1907: the PROCESS umask recorded at the fork-save point
    /// (`clone_for_child_save`). The `umask` builtin applies the mask
    /// to the process (builtins/umask.rs), and a flat `( )` region has
    /// no fork to discard the child's mask the way GNU's
    /// execute_in_subshell (execute_cmd.c:1576) does — so the save
    /// point snapshots the process mask into the saved state and
    /// `restore_flat_subshell` re-applies it when the region ends.
    /// Only the SAVED snapshot's copy is ever read; the live state's
    /// own copy is inert. None where there is no process umask
    /// (Windows) or when the state was never a fork snapshot.
    pub(crate) fork_saved_process_umask: Option<u32>,
    /// rubash#2636: the PROCESS rlimit set recorded at the same
    /// fork-save point as `fork_saved_process_umask`. The `ulimit`
    /// builtin drives the real setrlimit on unix
    /// (builtins/ulimit.rs plat::set), and a flat `( )` region has no
    /// fork to discard the child's limits the way GNU's
    /// execute_in_subshell (execute_cmd.c:1576) does — so the save
    /// point snapshots the process rlimits into the saved state and
    /// `restore_flat_subshell` re-applies them when the region ends.
    /// Only the SAVED snapshot's copy is ever read; the live state's
    /// own copy is inert. None where there are no process rlimits
    /// (Windows: the emulated table rides the env save/restore).
    pub(crate) fork_saved_process_rlimits: Option<Vec<(char, u64, u64)>>,
    /// Target platform semantic axis (rubash#2829); defaults to `Platform::host()`.
    pub(crate) platform: crate::platform::Platform,
}

/// The shape of the PIPESTATUS variable cell (variables.c:6291
/// set_pipestatus_array's `array_p (v)` / `array_cell (v)` gate):
/// `LiveArray` cells hold a real ARRAY object the status writer
/// updates in place; `Scalar` cells hold a plain scalar value the
/// writer leaves alone; `Valueless` cells (att_invisible, from a
/// valueless `declare`/`readonly`/`export` operand) have neither a
/// value nor an array object, so the writer's inserts fail and the
/// variable reads as unset. `ValuelessArray` is the same frozen
/// cell created with att_array (`declare -a PIPESTATUS` before
/// materialization): still no ARRAY object for the writer, but
/// `declare -p` renders the `-a` flag. `Absent` is no cell at
/// all — the next status write materializes a fresh array
/// (make_new_array_variable).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PipestatusShape {
    Absent,
    LiveArray,
    Scalar,
    Valueless,
    ValuelessArray,
}

impl PipestatusShape {
    pub(crate) fn snapshot_name(self) -> &'static str {
        match self {
            PipestatusShape::Absent => "Absent",
            PipestatusShape::LiveArray => "LiveArray",
            PipestatusShape::Scalar => "Scalar",
            PipestatusShape::Valueless => "Valueless",
            PipestatusShape::ValuelessArray => "ValuelessArray",
        }
    }

    pub(crate) fn from_snapshot_name(name: &str) -> Option<Self> {
        match name {
            "Absent" => Some(PipestatusShape::Absent),
            "LiveArray" => Some(PipestatusShape::LiveArray),
            "Scalar" => Some(PipestatusShape::Scalar),
            "Valueless" => Some(PipestatusShape::Valueless),
            "ValuelessArray" => Some(PipestatusShape::ValuelessArray),
            _ => None,
        }
    }
}

/// Scope-snapshot key under which the PIPESTATUS shape note and
/// status vector ride through the two binding save/restore
/// mechanisms that restore the variable CELL but historically not
/// its shape (rubash#1525): the tempenv previous-list of
/// apply/restore_temporary_assignments and the frame local scopes
/// popped by restore_function_locals. GNU keeps shape and value in
/// the one SHELL_VAR object (variables.c pop_var_context /
/// dispose_temporary_env reinstall the saved object whole), so the
/// pair encoded by `encode_pipestatus_state` travels with the cell
/// snapshot and is reinstalled with it.
/// rubash#2588: the key value was misspelled `__RUBASH_PIPESSTATUS_STATE`
/// (PIPESSTATUS for PIPESTATUS). Internally consistent through this
/// const, but the `__RUBASH_*` prefix mirrors the key into child
/// environments and `set`/`env` dumps, making the typo user-visible.
pub(crate) const PIPESTATUS_STATE_SNAPSHOT_KEY: &str = "__RUBASH_PIPESTATUS_STATE";

/// Encode a (shape, status vector) pair for a scope snapshot:
/// `Shape|i0:v0,i1:v1,...` over the sparse (index, status) vector
/// (the vector segment is empty for no vector). Indices ride along
/// because the live vector is sparse (rubash#1364 R3): a snapshot
/// that densified it would resurrect unset elements on restore.
pub(crate) fn encode_pipestatus_state(shape: PipestatusShape, vector: &[(i64, i32)]) -> String {
    let mut out = shape.snapshot_name().to_string();
    out.push('|');
    for (position, (index, status)) in vector.iter().enumerate() {
        if position > 0 {
            out.push(',');
        }
        out.push_str(&index.to_string());
        out.push(':');
        out.push_str(&status.to_string());
    }
    out
}

pub(crate) fn decode_pipestatus_state(text: &str) -> Option<(PipestatusShape, Vec<(i64, i32)>)> {
    let (name, vector_text) = text.split_once('|')?;
    let shape = PipestatusShape::from_snapshot_name(name)?;
    let mut vector = Vec::new();
    if !vector_text.is_empty() {
        for part in vector_text.split(',') {
            let (index, status) = part.split_once(':')?;
            vector.push((index.parse::<i64>().ok()?, status.parse::<i32>().ok()?));
        }
    }
    Some((shape, vector))
}

/// Buffered contents of one materialized `<(cmd)` output — see
/// `ShellState::procsub_streams`.
#[derive(Debug)]
pub(crate) struct ProcSubStream {
    pub(crate) data: Vec<u8>,
    pub(crate) offset: usize,
    /// rubash#1141: production schedule of the substitution body, so
    /// in-shell consumers of the stream observe GNU's pipe arrival
    /// times for read/select deadlines (see executor::timed_input).
    pub(crate) timing: Option<crate::executor::timed_input::SharedTimedInput>,
}

/// Typed snapshot of the interior-mutable slice of ShellState.
///
/// Word expansion holds `&Executor`, so an in-place command substitution
/// can only mutate state behind `Cell`/`RefCell` — plain fields are frozen
/// under `&self`. The subshell boundary for a shared-executor `$( )`
/// therefore only needs to save/restore this slice; every NEW interior-
/// mutable field added to ShellState MUST join this snapshot (the fork
/// path via `command_substitution_executor` covers it automatically
/// through `Clone`, but this path does not).
///
/// Deliberate exemption: `procsub_streams` is NOT snapshotted. GNU fork
/// shares the parent's open file descriptions, so a `<(cmd)` stream's
/// read offset stays shared across the `$( )` boundary — draining in the
/// child must drain the parent's stream too. A stream registered inside
/// the child leaves a dead map entry in the parent after restore, which
/// is harmless: its temp path is unique and already deleted.
#[derive(Debug)]
pub(crate) struct InteriorSnapshot {
    subshell_depth: usize,
    subshell_login_cleared: bool,
    in_command_substitution: bool,
    stdin_redir: bool,
    xtrace_suspended: usize,
    arithmetic_expansion_error: bool,
    arithmetic_nonfatal_error: bool,
    arithmetic_fatal_error: bool,
    arithmetic_nounset_error: bool,
    arithmetic_readonly_error: bool,
    conditional_nounset_error: bool,
    arithmetic_last_error_category: Option<crate::executor::arithmetic::ArithmeticErrorCategory>,
    parameter_bad_substitution: bool,
    bad_substitution_discard_only: bool,
    bad_substitution_reported: bool,
    redirect_failglob_error: bool,
    redirect_failglob_seen: bool,
    this_command_name: Option<String>,
    expansion_command_name: Option<String>,
    debug_trap_command: Option<String>,
    xtrace_fd: i32,
    xtrace_fd_source: String,
    /// rubash#1907: the PROCESS umask at the command-substitution
    /// boundary. The body runs in this same process, so a `umask`
    /// inside `$( )` re-masks the process itself; GNU's substitution
    /// child (subst.c:7143 command_substitute) discards it at exit.
    /// Snapshotted/restored with the interior state so the leak
    /// cannot reach the parent (the `( )` boundary's twin fix rides
    /// `fork_saved_process_umask` on the full-state snapshot).
    process_umask: Option<u32>,
    /// rubash#2636: the PROCESS rlimit set at the command-
    /// substitution boundary — a `ulimit` inside `$( )` re-limits
    /// this same process (builtins/ulimit.def set_limit ->
    /// setrlimit), while GNU's substitution child discards its
    /// limits at exit. Twin of `process_umask` above; the `( )`
    /// boundary's version rides `fork_saved_process_rlimits`.
    process_rlimits: Option<Vec<(char, u64, u64)>>,
}

impl ShellState {
    pub(crate) fn record_comsub_alias_newlines(&mut self, records: Vec<(String, Vec<usize>)>) {
        for (body, marks) in records {
            if !marks.is_empty() {
                self.comsub_alias_newlines.insert(body, marks);
            }
        }
    }
    /// Live positional window (`shift`-visible `$1..$#`): the storage tail
    /// starting at `positional_offset`. GNU keeps the whole `list` and
    /// moves `loptend` (bash variables.c); every reader must go through
    /// this instead of the raw field so a shifted prefix stays invisible.
    pub(crate) fn positional_window(&self) -> &[String] {
        self.positional_params
            .get(self.positional_offset..)
            .unwrap_or(&[])
    }

    /// `$#` — the live window length, not the backing storage length.
    pub(crate) fn positional_len(&self) -> usize {
        self.positional_params
            .len()
            .saturating_sub(self.positional_offset)
    }

    /// Owned copy of the live window (what `$@` clones).
    pub(crate) fn positional_window_cloned(&self) -> Vec<String> {
        self.positional_window().to_vec()
    }

    /// subst.c:7143 command_substitute / execute_cmd.c:1576
    /// execute_in_subshell: a `$( )` body runs in a forked child, so none
    /// of its state mutations may reach the parent. Shared-executor fast
    /// paths can only touch interior-mutable fields, so saving this slice
    /// reproduces the fork boundary for exactly what they can write.
    pub(crate) fn snapshot_interior(&self) -> InteriorSnapshot {
        InteriorSnapshot {
            subshell_depth: self.subshell_depth.get(),
            subshell_login_cleared: self.subshell_login_cleared.get(),
            in_command_substitution: self.in_command_substitution.get(),
            stdin_redir: self.stdin_redir.get(),
            xtrace_suspended: self.xtrace_suspended.get(),
            arithmetic_expansion_error: self.arithmetic_expansion_error.get(),
            arithmetic_nonfatal_error: self.arithmetic_nonfatal_error.get(),
            arithmetic_fatal_error: self.arithmetic_fatal_error.get(),
            arithmetic_nounset_error: self.arithmetic_nounset_error.get(),
            arithmetic_readonly_error: self.arithmetic_readonly_error.get(),
            conditional_nounset_error: self.conditional_nounset_error.get(),
            arithmetic_last_error_category: self.arithmetic_last_error_category.get(),
            parameter_bad_substitution: self.parameter_bad_substitution.get(),
            bad_substitution_discard_only: self.bad_substitution_discard_only.get(),
            bad_substitution_reported: self.bad_substitution_reported.get(),
            redirect_failglob_error: self.redirect_failglob_error.get(),
            redirect_failglob_seen: self.redirect_failglob_seen.get(),
            this_command_name: self.this_command_name.borrow().clone(),
            expansion_command_name: self.expansion_command_name.borrow().clone(),
            debug_trap_command: self.debug_trap_command.borrow().clone(),
            xtrace_fd: self.xtrace_fd.get(),
            xtrace_fd_source: self.xtrace_fd_source.borrow().clone(),
            process_umask: crate::builtins::umask::snapshot_process_umask(),
            process_rlimits: crate::builtins::ulimit::snapshot_process_rlimits(),
        }
    }

    /// Saved-state snapshot for an in-place forked-child boundary
    /// (execute_cmd.c:1576 execute_in_subshell): `Clone` deep-copies
    /// `session_history` so the child's list mutations are private, but
    /// the private copy belongs to the CHILD — the saved snapshot must
    /// keep the parent's live `Rc`. The script driver records into the
    /// same session object, so restoring the stale clone would split the
    /// history list: later records land on one object while `history`/`fc`
    /// read the other. Swap so `self` (the child view) holds the clone
    /// and the returned snapshot holds the original.
    pub(crate) fn clone_for_child_save(&mut self) -> Self {
        let mut saved = self.clone();
        std::mem::swap(&mut saved.session_history, &mut self.session_history);
        // rubash#1907: the fork boundary is also where the PROCESS
        // umask is snapshotted — the child region runs against this
        // same process, so only a snapshot taken NOW lets the restore
        // put the parent's mask back (see the field docs).
        saved.fork_saved_process_umask = crate::builtins::umask::snapshot_process_umask();
        // rubash#2636: the same fork boundary snapshots the PROCESS
        // rlimit set — a `ulimit` set inside the region re-limits
        // this process, and only a snapshot taken NOW lets the
        // restore put the parent's limits back (see the field docs).
        saved.fork_saved_process_rlimits = crate::builtins::ulimit::snapshot_process_rlimits();
        // rubash#3387: the fork boundary also snapshots the process's
        // raw rusage — the child face's `times` reads current minus
        // this baseline (GNU's forked child starts near zero;
        // builtins/times.def:65-84). Popped by restore_flat_subshell
        // (or the direct-assignment restore in external_finish.rs)
        // when the stack top is this boundary at the same depth;
        // `saved` carries the entry depth, which is the depth the
        // boundary was entered from.
        crate::executor::read_helpers::push_times_baseline(
            crate::executor::read_helpers::TimesBaselineKind::CloneBoundary,
            saved.subshell_depth.get(),
        );
        saved
    }

    /// Restore a snapshot taken by `snapshot_interior`.
    pub(crate) fn restore_interior(&self, snapshot: &InteriorSnapshot) {
        self.subshell_depth.set(snapshot.subshell_depth);
        self.subshell_login_cleared
            .set(snapshot.subshell_login_cleared);
        self.in_command_substitution
            .set(snapshot.in_command_substitution);
        self.stdin_redir.set(snapshot.stdin_redir);
        self.xtrace_suspended.set(snapshot.xtrace_suspended);
        self.arithmetic_expansion_error
            .set(snapshot.arithmetic_expansion_error);
        self.arithmetic_nonfatal_error
            .set(snapshot.arithmetic_nonfatal_error);
        self.arithmetic_fatal_error
            .set(snapshot.arithmetic_fatal_error);
        self.arithmetic_nounset_error
            .set(snapshot.arithmetic_nounset_error);
        self.arithmetic_readonly_error
            .set(snapshot.arithmetic_readonly_error);
        self.conditional_nounset_error
            .set(snapshot.conditional_nounset_error);
        self.arithmetic_last_error_category
            .set(snapshot.arithmetic_last_error_category);
        self.parameter_bad_substitution
            .set(snapshot.parameter_bad_substitution);
        self.bad_substitution_discard_only
            .set(snapshot.bad_substitution_discard_only);
        self.bad_substitution_reported
            .set(snapshot.bad_substitution_reported);
        self.redirect_failglob_error
            .set(snapshot.redirect_failglob_error);
        self.redirect_failglob_seen
            .set(snapshot.redirect_failglob_seen);
        *self.this_command_name.borrow_mut() = snapshot.this_command_name.clone();
        *self.expansion_command_name.borrow_mut() = snapshot.expansion_command_name.clone();
        *self.debug_trap_command.borrow_mut() = snapshot.debug_trap_command.clone();
        self.xtrace_fd.set(snapshot.xtrace_fd);
        *self.xtrace_fd_source.borrow_mut() = snapshot.xtrace_fd_source.clone();
        // rubash#1907: the substitution body ran against this same
        // PROCESS — re-apply the boundary's process umask (see the
        // InteriorSnapshot field docs).
        if let Some(mask) = snapshot.process_umask {
            crate::builtins::umask::apply_process_umask(mask);
        }
        // rubash#2636: the same for the boundary's process rlimits.
        if let Some(rlimits) = &snapshot.process_rlimits {
            crate::builtins::ulimit::apply_process_rlimits(rlimits);
        }
    }
}

impl ShellState {
    pub(crate) fn bump_alias_generation(&mut self) {
        self.alias_generation = self.alias_generation.wrapping_add(1);
    }
}

impl Clone for ShellState {
    fn clone(&self) -> Self {
        Self {
            variables: self.variables.clone(),
            env_vars: self.env_vars.clone(),
            cwd: self.cwd.clone(),
            cwd_anchor: RefCell::new(self.cwd_anchor.borrow().clone()),
            logical_cwd: self.logical_cwd.clone(),
            array_compact_budget: self.array_compact_budget.clone(),
            invocation_interactive: self.invocation_interactive,
            invocation_login: self.invocation_login,
            forced_interactive: self.forced_interactive,
            history_comment_char_armed: self.history_comment_char_armed,
            aliases: self.aliases.clone(),
            alias_generation: self.alias_generation,
            comsub_alias_newlines: self.comsub_alias_newlines.clone(),
            functions: self.functions.clone(),
            function_definition_redirects: self.function_definition_redirects.clone(),
            function_def_infos: self.function_def_infos.clone(),
            function_definition_locations: self.function_definition_locations.clone(),
            positional_params: self.positional_params.clone(),
            positional_offset: self.positional_offset,
            pipestatus: self.pipestatus.clone(),
            pipestatus_shape: self.pipestatus_shape,
            function_name_stack: self.function_name_stack.clone(),
            this_command_name: Rc::new(RefCell::new(self.this_command_name.borrow().clone())),
            expansion_command_name: Rc::new(RefCell::new(
                self.expansion_command_name.borrow().clone(),
            )),
            bash_argc_stack: self.bash_argc_stack.clone(),
            bash_argv_stack: self.bash_argv_stack.clone(),
            bash_arg_bottom: self.bash_arg_bottom.clone(),
            bash_argv_initialized: std::cell::Cell::new(self.bash_argv_initialized.get()),
            dynamic_cells: self.dynamic_cells.clone(),
            bash_lineno_stack: self.bash_lineno_stack.clone(),
            bash_source_stack: self.bash_source_stack.clone(),
            bash_source_seed: self.bash_source_seed.clone(),
            inherited_fork_frames: self.inherited_fork_frames.clone(),
            respawn_function_line_spans: self.respawn_function_line_spans.clone(),
            respawn_root_line_spans: self.respawn_root_line_spans.clone(),
            respawn_root_span_skip: self.respawn_root_span_skip,
            respawn_root_span_cursor: self.respawn_root_span_cursor,
            local_var_scopes: self.local_var_scopes.clone(),
            local_attr_scopes: self.local_attr_scopes.clone(),
            local_typed_scopes: self.local_typed_scopes.clone(),
            expanding_aliases: self.expanding_aliases.clone(),
            loop_depth: self.loop_depth,
            inherited_loop_depth: self.inherited_loop_depth,
            subshell_saved_loop_depth: self.subshell_saved_loop_depth,
            loop_breaking: self.loop_breaking,
            loop_continuing: self.loop_continuing,
            read_generation: self.read_generation,
            read_generation_ceiling: self.read_generation_ceiling,
            command_number: self.command_number,
            function_depth: self.function_depth,
            dollar_vars_changed_by_set: self.dollar_vars_changed_by_set,
            last_dispatch_was_eval_or_source: self.last_dispatch_was_eval_or_source,
            this_builtin_class: self.this_builtin_class,
            last_builtin_class: self.last_builtin_class,
            random_state: self.random_state.clone_state(),
            subshell_depth: Cell::new(self.subshell_depth.get()),
            exit_unwind_leaked_frames: Cell::new(self.exit_unwind_leaked_frames.get()),
            subshell_login_cleared: Cell::new(self.subshell_login_cleared.get()),
            job_control: Cell::new(self.job_control.get()),
            subshell_source_text: self.subshell_source_text.clone(),
            reader_unit_source: std::cell::RefCell::new(self.reader_unit_source.borrow().clone()),
            xtrace_indirection_level: Cell::new(self.xtrace_indirection_level.get()),
            xtrace_suspended: Cell::new(self.xtrace_suspended.get()),
            in_command_substitution: Cell::new(self.in_command_substitution.get()),
            stdin_redir: Cell::new(self.stdin_redir.get()),
            element_pipe_stdin: Cell::new(self.element_pipe_stdin.get()),
            job_table: self.job_table.clone(),
            last_background_pid: self.last_background_pid,
            last_procsub_pid: self.last_procsub_pid,
            coproc_names: self.coproc_names.clone(),
            completion_specs: self.completion_specs.clone(),
            // pcomplete.c:180-181: process globals — a fork mid-completion
            // keeps the governing compspec context.
            pcomp_curcs: self.pcomp_curcs.clone(),
            pcomp_curcmd: self.pcomp_curcmd.clone(),
            line_completion_depth: self.line_completion_depth,
            // Process-global (see field docs): the shared handle, not a copy.
            bind_registry: self.bind_registry.clone(),
            session_history: self
                .session_history
                .as_ref()
                .map(|s| Rc::new(RefCell::new(s.borrow().clone()))),
            interactive_hist_engine: self.interactive_hist_engine.clone(),
            arithmetic_expansion_error: Cell::new(self.arithmetic_expansion_error.get()),
            arithmetic_nonfatal_error: Cell::new(self.arithmetic_nonfatal_error.get()),
            arithmetic_fatal_error: Cell::new(self.arithmetic_fatal_error.get()),
            arithmetic_nounset_error: Cell::new(self.arithmetic_nounset_error.get()),
            arithmetic_readonly_error: Cell::new(self.arithmetic_readonly_error.get()),
            conditional_nounset_error: Cell::new(self.conditional_nounset_error.get()),
            arithmetic_last_error_category: Cell::new(self.arithmetic_last_error_category.get()),
            parameter_bad_substitution: Cell::new(self.parameter_bad_substitution.get()),
            bad_substitution_discard_only: Cell::new(self.bad_substitution_discard_only.get()),
            bad_substitution_reported: Cell::new(self.bad_substitution_reported.get()),
            redirect_failglob_error: Cell::new(self.redirect_failglob_error.get()),
            redirect_failglob_seen: Cell::new(self.redirect_failglob_seen.get()),
            xtrace_fd: Cell::new(self.xtrace_fd.get()),
            xtrace_fd_source: RefCell::new(self.xtrace_fd_source.borrow().clone()),
            debug_trap_command: RefCell::new(self.debug_trap_command.borrow().clone()),
            // GNU fork shares the parent's open file descriptions, so a
            // process-substitution stream's read offset stays shared
            // across the clone boundary.
            procsub_streams: RefCell::new(self.procsub_streams.borrow().clone()),
            // rubash#1691: see the field docs — a clone drains only
            // its own ad-hoc carriers.
            procsub_adhoc_carriers: RefCell::new(Vec::new()),
            fork_saved_process_umask: self.fork_saved_process_umask,
            fork_saved_process_rlimits: self.fork_saved_process_rlimits.clone(),
            platform: self.platform,
        }
    }
}

#[cfg(test)]
mod issue2245_fork_copy_sharing_tests {
    //! rubash#2245: `ShellState::clone` — the in-process fork copy behind
    //! `$( )`, pipeline elements and `( )` — shares the heavy stores
    //! instead of deep-copying them, and no write through the copy
    //! reaches the original (GNU's fork-copy contract, subst.c:7143).
    use crate::shell::cow::CowStore;

    fn populated_executor() -> crate::executor::Executor {
        let mut executor = crate::executor::Executor::new();
        let source = "v1=x1 v2=x2 v3=x3\narr=(a b c)\ndeclare -A assoc=([k]=v)\n\
                      declare -x exported=e\nf() { :; }\nalias ll='echo ll'\n\
                      set -- p1 p2 p3\n";
        let tokens = crate::lexer::tokenize(source);
        let ast = crate::parser::parse(&tokens);
        executor
            .execute_ast(&ast)
            .expect("populate the parent state");
        executor
    }

    #[test]
    fn issue2245_shell_state_clone_shares_every_heavy_store() {
        let executor = populated_executor();
        let parent = &executor.shell_state;
        let child = parent.clone();
        assert!(child.variables.shares_base_with(&parent.variables));
        assert!(child.env_vars.shares_storage_with(&parent.env_vars));
        assert!(CowStore::ptr_eq(&child.functions, &parent.functions));
        assert!(CowStore::ptr_eq(
            &child.function_def_infos,
            &parent.function_def_infos
        ));
        assert!(CowStore::ptr_eq(
            &child.function_definition_redirects,
            &parent.function_definition_redirects
        ));
        assert!(CowStore::ptr_eq(
            &child.function_definition_locations,
            &parent.function_definition_locations
        ));
        assert!(CowStore::ptr_eq(&child.aliases, &parent.aliases));
        assert!(CowStore::ptr_eq(
            &child.completion_specs,
            &parent.completion_specs
        ));
        assert!(CowStore::ptr_eq(
            &child.positional_params,
            &parent.positional_params
        ));
        assert!(CowStore::ptr_eq(
            &child.local_var_scopes,
            &parent.local_var_scopes
        ));
        assert!(CowStore::ptr_eq(
            &child.array_compact_budget,
            &parent.array_compact_budget
        ));
    }

    #[test]
    fn issue2245_writes_through_the_fork_copy_stay_private() {
        let executor = populated_executor();
        let parent = &executor.shell_state;
        let parent_vars: Vec<(String, crate::shell::Variable)> = parent
            .variables
            .iter()
            .map(|(name, variable)| (name.clone(), variable.clone()))
            .collect();
        let parent_env = parent.env_vars.values_map().clone();
        let parent_exported = parent.env_vars.attr_of("exported");

        let mut child = parent.clone();
        child.variables.set_scalar("v1", "child").unwrap();
        child.variables.set_indexed_element("arr", 5, "z").unwrap();
        child.variables.unset("v2").unwrap();
        child.env_vars.insert("v1".to_string(), "child".to_string());
        child.env_vars.remove("v3");
        child
            .env_vars
            .unmark_name(crate::executor::EXPORTED_VARS, "exported");
        crate::builtins::trap::reset_for_subshell_child(&mut child.env_vars);
        child.functions.remove("f");
        child.aliases.clear();
        child.positional_params.push("p4".to_string());
        child.local_var_scopes.push(Default::default());
        child
            .array_compact_budget
            .insert("arr".to_string(), 999_999);

        // The original state observes none of it.
        let after: Vec<(String, crate::shell::Variable)> = parent
            .variables
            .iter()
            .map(|(name, variable)| (name.clone(), variable.clone()))
            .collect();
        assert_eq!(after, parent_vars);
        assert_eq!(parent.env_vars.values_map(), &parent_env);
        assert_eq!(parent.env_vars.attr_of("exported"), parent_exported);
        assert!(parent.functions.contains_key("f"));
        assert!(parent.aliases.contains_key("ll"));
        assert_eq!(
            parent.positional_window_cloned(),
            vec!["p1".to_string(), "p2".to_string(), "p3".to_string()]
        );
        assert!(parent.local_var_scopes.is_empty());
        assert!(parent.array_compact_budget.get("arr") != Some(&999_999));

        // The copy observes its own writes over everything it inherited.
        assert!(child.variables.get("v2").is_none());
        assert!(child.variables.get("v3").is_some());
        assert_eq!(child.variables.indexed_element("arr", 5), Some("z"));
        assert_eq!(child.variables.indexed_element("arr", 1), Some("b"));
        assert_eq!(child.variables.associative_element("assoc", "k"), Some("v"));
        assert_eq!(child.env_vars.get("v1").map(String::as_str), Some("child"));
        assert!(child.env_vars.get("v3").is_none());
        assert!(!child.functions.contains_key("f"));
        assert!(child.aliases.is_empty());
        assert_eq!(child.positional_window().len(), 4);
        // Only the written stores detached; untouched ones still share.
        assert!(CowStore::ptr_eq(
            &child.function_def_infos,
            &parent.function_def_infos
        ));
        assert!(CowStore::ptr_eq(
            &child.completion_specs,
            &parent.completion_specs
        ));
    }
}

#[cfg(test)]
mod issue2588_key_spelling_tests {
    //! rubash#2588 leg (a): the snapshot key is user-visible through
    //! child environments and dumps, so its spelling is contractual.
    #[test]
    fn issue2588_pipestatus_snapshot_key_spelling() {
        assert_eq!(
            super::PIPESTATUS_STATE_SNAPSHOT_KEY,
            "__RUBASH_PIPESTATUS_STATE"
        );
    }
}
