# RFC 4249 — Embedding rubash and running commands in process

Draft for [rubash#4249](https://github.com/unixwin/rubash/issues/4249).
Inventory at `main` commit `5bace04ca`. Related work includes
[niubash#1121](https://github.com/unixwin/niubash/issues/1121),
[WinuxCmd#1900](https://github.com/unixwin/WinuxCmd/issues/1900) and the
[external backend decision](4204-external-backend-adr.md).

## Decision requested

Keep the existing, delegating host hook for ordinary shells. Add an opt-in
session policy that makes an injected command registry the only external
command provider. Give it bounded byte streams and the same filesystem as
the interpreter. A host such as niubox can then run a finite script against
a disposable workspace and decide separately whether to export changes.

Approve the no-spawn prototype independently of filesystem confinement.
A script as small as `printf x >file` can write through a shell redirection
without calling an external command. No-spawn alone cannot protect the host.

## What an embedder can use today

The [public exports](../../src/api/mod.rs) and
[Session implementation](../../src/api/session/mod.rs) have moved since the
issue's original audit. These are migration targets for niubash.

| Host task | Current API | Remaining work |
| --- | --- | --- |
| Configure a shell | `Session::builder`, `SessionBuilder::{environment, working_directory, invocation_shape, rc_policy, history_provider, cancel_token, build}` | Group confinement decisions at build time. |
| Read, parse and run | `prepare_line`, `parse`, `run` with `RunOptions`, `run_line`, `take_classification`, `options` | Move alias handling, history and line offsets, parse failure and signal-discard handling to these faces. Avoid a second alias expansion in the host. |
| Inspect and interact | `views`, `variables`, `token_view`, `complete_detailed`, `CompletionProvider`, `SessionEvents`, `DiagnosticSink`, `begin_finish`, `close_with_report` | Apply the same policy to prompt, completion and teardown execution as to scripts. |
| Drain traps between prompts | `poll_pending_traps() -> AstRunOutcome` | Consume control flow even on an idle tick. Remove synthetic empty ASTs. A trap itself may print. |
| Interrupt | `interrupt` and `inject_signal` need mutable access. [ConsoleSignalHandle](../../src/api/signal.rs) is Send + Sync and process-wide. | Use `console_signal_handle()` for console forwarding. Its Ctrl+C note is a no-op on Unix. It cannot target one session. `CancelToken` is cooperative cancellation without INT trap semantics. |
| Discover commands and edit bindings | `api::builtin_command_names()`, `bind_view`, `is_known_keymap`, [api::bind](../../src/api/bind.rs) | Replace private imports with `parse_inputrc_with_env`, `parse_positional_binding`, `parse_unix_command_spec`, `strip_set_keyword`, `format_invalid_keymap`, the macro and variable plain formatters, `READLINE_FUNCTIONS` and `DEFAULT_FUNCTION_BINDINGS`. |
| Retire executor access | `Session::{run_bind_x_command, hangup_death_pending, script_fd0_line, find_script_on_path}` | All four exist. Exercise them from an API-only consumer and check for remaining `executor_mut` calls. |

If a worker needs *targeted* SIGINT, add `Session::interrupt_handle(&self)
-> InterruptHandle` and `InterruptHandle::request(&self) -> bool`. Use a
weak reference to a per-session atomic pending bit with a closed state.
Coalesce repeated requests, return false after close, and wake sliced waits.
The owner thread consumes the bit at the normal signal checkpoints and calls
the same delivery logic as `interrupt()` (INT trap or ordinary interrupted
status 130). Never move the session across threads. Test two sessions with
one pending request and a handle retained past close.

### Where external dispatch still falls short

* [ExternalCommandHandler](../../src/api/capabilities.rs) already has
  `handle_command(argv, env)`, a default `handle_command_with_cwd`, and
  `handle_command_with_input` with `Option<&[u8]>`. Each returns
  `Option<HostExternalCommandOutput>`. A miss delegates. The
  [builder](../../src/api/session/builder.rs) wraps mutable access in a
  RefCell and the [substitution child](../../src/executor/command_substitution/mod.rs)
  clones the shared handler. The original lost-handler bug needs regression
  coverage across child constructors, not another callback wrapper.
* [Top-level dispatch](../../src/executor/external_inner/mod.rs) supplies
  `session_cwd()` independently of PWD but passes no input. The
  [stage adapter](../../src/executor/pipeline_stages/external_stage.rs)
  offers buffered input only when eligible. Absence can mean a live stream
  or an overriding redirect. Reading ahead would consume bytes needed on
  delegation. An empty slice means known EOF.
* The [pipeline planner](../../src/executor/pipeline_exec/mod.rs) still calls
  `verify_pipeline_pipes` ahead of the sequential loop. Individual handler
  checks cannot guarantee that all planners avoid OS pipes or spawn.
  [ExternalCommandProvider](../../src/executor/external_backend.rs) can
  decline into spawn. Selecting `SpawnOnlyBackend` would do the opposite
  of confinement.

## Proposed contract

The signatures below describe additions. Keep the legacy trait, its default
methods and normal shell behavior intact. `ExternalCommandHandle` names an
opaque, cloneable, session-thread capability. Only trusted host code can
construct it. A shared immutable registry can use interior mutability for
state. Hold no mutable registry borrow across shell expansion or callbacks.

```rust
use std::{collections::HashMap, io::{self, Read, Write, Seek}, path::Path, rc::Rc};

pub struct CommandRequest<'a> {
    pub argv: &'a [String],
    pub env: &'a HashMap<String, String>,
    pub cwd: &'a Path,
    pub stdin: &'a mut dyn Read,
    pub stdout: &'a mut dyn Write,
    pub stderr: &'a mut dyn Write,
    pub cancel: &'a CancelToken,
}

pub enum CommandResult { Exit(u8), Unknown, Denied }

pub trait InProcessCommands {
    fn run(&self, request: CommandRequest<'_>,
           fs: &dyn Vfs) -> io::Result<CommandResult>;
}

#[derive(Clone)]
pub struct ExternalCommandHandle(Rc<dyn InProcessCommands>);

impl ExternalCommandHandle {
    pub fn new(commands: Rc<dyn InProcessCommands>) -> Self { Self(commands) }
}

pub struct Limits {
    pub steps: u64,
    pub loop_iterations: u64,
    pub function_depth: u32,
    pub stage_bytes: u64,
    pub live_bytes: u64,
}

impl SessionBuilder {
    pub fn in_process(mut self, commands: ExternalCommandHandle,
                      limits: Limits) -> Self { /* store policy */ self }
    pub fn vfs(mut self, fs: Rc<dyn Vfs>) -> Self { /* store mount */ self }
}
```

The sketch omits storage. At `build()`, reject conflicting legacy handlers,
elevation, inherited process stdin, process-exit ownership and zero limits.
Without `in_process`, retain existing defaults. A VFS alone cannot constrain
spawn. Require an explicit mount for in-process sessions, including an
explicit host adapter for early trusted tests. A public confined constructor
must require a private mount and must stay unavailable until Phase 3 passes.
No dynamic downgrade on provider failure. Keep raw executor access out of
the confined facade. Clone the policy, mount, counters and cancellation
state into every child, including subshells, command substitutions and traps.

### L1 — One decision before any process operation

1. Preserve function and builtin precedence. Resolve external names only
   against the session registry and virtual PATH/hash entries. In the
   prototype accept registered bare names only. Reject path operands until
   virtual resolution can bind them to an approved entry. Invalidate cached
   entries on PATH or mount changes. Never probe host PATH on a miss.
2. Adapt the handle at the #4204 single provider outlet. Disable
   `external_file_builtins`, same-shell external shortcuts and inline
   external accelerators in this mode. A pipeline stage uses the same
   outlet. Compose prefix assignments once and pass the executing shell's
   cwd and session environment. Start with an empty environment plus host
   grants. WinuxCmd's Rust adapter maps these to Ctx and Io and borrows
   the same VFS. No DLL lookup or second provider.
3. Treat `Exit(n)` as a completed command, including nonzero n. Return 127
   for unknown or absent registry entries and 126 for denied operations.
   Report provider I/O errors as status 1 with a sanitized diagnostic.
   Never retry after partial output. Reject recursive provider entry with
   a controlled error. Shell expansion finishes before the call.
4. Require a private native execution permit at process creation,
   replacement and OS pipe helpers. Only ordinary sessions receive one.
   Audit `exec` with operands, background jobs, coprocesses, process
   substitution, external setup, trap execution, script fallback, path
   helpers and elevation. Reject unsupported forms before scheduling or
   opening resources. Permit redirect-only `exec` on virtual descriptors.
   Block host signal delivery, job control and dynamic loading (`enable -f`).

### L2 — Bounded sequential pipelines

Select the memory plan before pipe verification or speculative expansion.
Skip timed-read, concurrent external, shell-writer, streaming sandwich and
external-prefix/streaming-tail attempts. Reuse the sequential stage loop
with byte-preserving buffers. Reject any remaining plan requiring a native
pipe, temporary host file or inherited handle.

Bind upstream fd 0 first, then apply redirects in shell order. Pass the
winning reader for `<`, `<<<`, heredocs and duplicated descriptors.
Unbound input reads EOF. Preserve shared offsets on dup and report closed
descriptors as errors on use. Route both writers through the final fd
bindings, including `2>&1`. Retain per-stage statuses, `pipefail` and
negation for completed pipelines. Test a binary payload through two stages
and verify that `producer | consumer <<<override` reads the here-string.

Charge each AST dispatch and loop back-edge before work, including empty
loops. Bound function depth by the smaller of the policy and any positive
FUNCNEST. Also bound nested evaluation and substitution depth. Suggested
prototype defaults are 100,000 steps, 10,000 iterations, depth 64, 4 MiB
combined output per stage and 32 MiB live buffers per run. Charge before
allocation or write, including builtin captures, stderr, heredocs and
substitutions. Release live charges on drop. Meter VFS growth separately.
Check cancellation on dispatch, back-edges and chunked I/O.

Latch exhaustion across children, stop scheduling, release resources and
return a distinct run error carrying the limit kind. Neither `|| true` nor
a provider ignoring a failed write clears the latch. An unbounded
`yes | head -1` hits the output limit before the consumer starts. This
mode makes no streaming or SIGPIPE equivalence promise.

### L3 and L4 — A shared filesystem boundary

Align the following object-safe core with WinuxCmd#1900. Agree on shared
types or supply an adapter in niubox so rubash need not depend on a command
suite. Metadata and directory entries are constructible records with virtual
identity, type, mode, size, timestamps and native names. Open options cover
read, write, append, create and truncate.

```rust
pub trait VfsFile: Read + Write + Seek {}

pub trait Vfs {
    fn open(&self, path: &Path, opts: &VfsOpenOptions)
        -> io::Result<Box<dyn VfsFile>>;
    fn stat(&self, path: &Path) -> io::Result<VfsMetadata>;
    fn lstat(&self, path: &Path) -> io::Result<VfsMetadata>;
    fn read_dir(&self, path: &Path) -> io::Result<Vec<VfsDirEntry>>;
    fn create_dir(&self, path: &Path) -> io::Result<()>;
    fn remove_file(&self, path: &Path) -> io::Result<()>;
    fn remove_dir(&self, path: &Path) -> io::Result<()>;
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    fn create_exclusive(&self, path: &Path, opts: CreateExclusiveOptions)
        -> io::Result<Option<Box<dyn VfsFile>>> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
```

Exclusive creation must be atomic and refuse a final symlink. Optional
link, canonicalization, mode and time operations default to Unsupported.
No fallback to std::fs. Limit directory entries before building the vector.
Keep OS passthrough for ordinary sessions. The first confined backend uses
an immutable imported snapshot and a private memory overlay. Writes copy
up on demand, deletions mask lower entries, and dropping the session
discards changes. Export requires a separate host decision.

| Migration site | Required invariant |
| --- | --- |
| [Special paths](../../src/special_paths/mod.rs), redirections, builtin redirects and [FileFd](../../src/executor/fd_table/endpoints.rs) | Classify first. Resolve filesystem paths through Vfs. Store OS or shared virtual open descriptions and forbid the OS variant in confinement. |
| cd, pwd, pushd/popd and external cwd | Maintain logical and physical session paths under the virtual root. Never change process cwd. |
| Glob and completion | Enumerate through read_dir, including dotfile filtering and virtual type checks. |
| test, conditional expressions and file identity | Use stat/lstat and virtual device/inode pairs. Never ask host Path predicates. |
| source, script driver and startup | Read only from the mount and charge input bytes and nesting. |
| PATH, hash and command discovery | Use the same virtual executable checks for lookup, cached hits and invocation. |

## Threat model and release boundary

Assume hostile shell text, filenames, environment values and command input.
Protect host files, credentials, process state, sockets and other sessions.
Trust the interpreter, host, VFS and allowlisted Rust commands. A native
callback can call the OS directly or loop forever. Review its dependencies
and require cooperative cancellation. Use OS isolation for untrusted native
code, hard CPU or memory ceilings, or protection against interpreter bugs.
Shared process signals and timing remain observable risks.

| Threat | Control and negative test |
| --- | --- |
| Escape through nested execution | Run unknown commands in substitutions, functions, traps, pipelines and sourced files. Assert zero spawn, replacement, native pipe and elevation attempts with instrumented backends. |
| Path escape or aliasing | Resolve each component inside the mount, including both rename endpoints. Reject root ascent, drive changes, UNC/device paths, alternate streams and unsupported links or reparse points. Test sibling-prefix names and link cycles. Never authorize by string prefix. |
| Ambient descriptors and network | Allow only virtual fd aliases and emulated devices such as null. Reject inherited fd numbers, host procfs, TCP/UDP paths and real terminals. Verify that /proc/self/fd cannot reveal a host descriptor. |
| Startup or shutdown leaks | Disable host rc/profile loading via RcPolicy, BASH_ENV, history persistence and host temp files. Use memory-only HistoryProvider. Suppress Win32 proc_vfs probes. Seed a host-only sentinel and check environment, completion, diagnostics and exit traps. |
| Resource exhaustion | Test exact limits and one over, recursion after unsetting FUNCNEST, nested captures, large directory listings, infinite loops and cancellation during read. Bound parser input, expansion growth, descriptor count and overlay bytes before release. |

The issue's 630 filesystem references are a historical estimate. Recount
direct and indirect access on the implementation branch, including platform
code and Path convenience methods. Require a reviewed inventory of every
remaining native call and evidence it is unreachable from confined runs.
A grep count alone cannot establish that property.

## Implementation and acceptance gates

1. **Host migration.** Add API-only consumer tests for the inventory,
   update the [API ledger](../api-ledger.md) and migrate niubash callers.
   Check trap flow, alias and history offsets, offline bindings and console
   forwarding on Windows and Unix. Decide whether the targeted interrupt
   extension is needed independently of the console migration.
2. **No-spawn prototype (L1 + L2).** Land builder validation and child
   propagation first, then the provider outlet, planner and metered I/O.
   Run a trusted in-memory registry fixture with `unset PWD`, prefix
   assignments, substitutions, redirect precedence and byte-limit tests.
   Require one callback per invocation and zero native launches or pipes.
   Keep filesystem-dependent operations disabled or explicitly trusted.
3. **Filesystem isolation (L3 + L4).** Agree on the WinuxCmd trait and
   run common backend tests. Migrate the six rows above, then remove
   ambient startup, process and teardown access. Run a niubox fixture
   that writes, renames, globs, sources and deletes a virtual file across
   shell and WinuxCmd boundaries. Verify the lower snapshot and host
   sentinel remain unchanged after success, failure and cancellation.
   Gate public confinement on the negative tests and native-call review.

At every phase keep ordinary sessions on their existing path. Run the
legacy handler delegation tests and ordinary pipeline regression suite
separately. Any failed confinement gate keeps the new mode experimental.
Never recover from a failed confined build by launching a normal shell.

## Phase 1 host audit (rubash#4204)

At rubash `bc2778fed` and niubash `66dc7a09`, [ledger §6](../api-ledger.md)
covers the host inventory. The remaining bare `Executor::new()` in
niubash’s `read_invocation_script_operand` is used only for PATH lookup
in dump and pretty-print modes. It can use `Session::find_script_on_path`
through the existing builder. No new symbols are required.
The historical Executor counts in ledger §2.2 predate niubash#1302.
The runtime's `tests/api_seam_ratchet.rs` checks for direct executor
access, including `executor_mut`, in the runtime and binary.

| Host operation | Consumer contract |
| --- | --- |
| Submit a line | Call `prepare_line` once, skip a discard and pass the returned text to `run` with the document offset. The reader expands aliases. Use `run_line` for the combined operation at offset zero. |
| Inspect and execute | `parse` returns an owned syntax view. Read parse errors and signal discards from the run classification. The separate platform rewrite route still uses a tier-B AST with `execute_ast` and drains `take_classification`. |
| Wait at the prompt | Inspect `poll_pending_traps` even without input. A trap can print or exit. Drain `take_classification` on `ExitCode` to distinguish a signal discard from an explicit exit with the same status 130. |
| Edit and read scripts | Use `api::bind` offline, then the session binding view and `run_bind_x_command`. The session owns script PATH lookup, redirected fd 0 and the pending hangup mark. |
| Forward console events | The session handle and `ConsoleSignalHandle::new()` share process channels. Windows forwards Ctrl+C while Unix relies on kernel delivery. Stop and quit offers report acceptance by a foreground wait. |

**Interrupt decision.** niubash's console threads forward process events.
They have no requirement to address one worker session. Defer a targeted
`InterruptHandle` until a worker needs per-session INT trap delivery.
`CancelToken` provides cooperative cancellation without signal semantics.

The rubash consumer in `tests/compat_runtime_api/session_api.rs` imports
only the API from rubash. The platform AST tests live in `session_ast.rs`.
