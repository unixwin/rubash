# Session ↔ process-environment boundary: inventory, adjudication, and the InvocationShape construction face

Status: successor section to the 1.5.0 Session API design
(`docs/design/1.5.0-session-api.md`, FINAL 2026-10-25). That document
is frozen; nothing here edits it. This section closes the two
post-freeze contract items that share one boundary — rubash#2084
(a Session rewrites its host process's environment and signal
dispositions; descendants inherit) and rubash#2130 (the startup
shape lives in user-visible environment carriers) — plus the
inventory half of the family #2001 belongs to. #2078's process-level
parse-cache adjudication is already landed and is not re-opened.

GNU ground rule used throughout: the state this document moves is
state GNU keeps in process-local C globals, never in the
environment — `interactive_shell` / `login_shell` (shell.c:497-503,
540-549), the terminating-signal dispositions (sig.c:226-229,
315-316, 333), the current line for diagnostics (variables.c /
error.c). A rubash process that IS the shell (the CLI form) may
hold that state wherever it likes; an embedded `api::Session` must
not leave it behind in a host that is not a shell.

---

## 1. #2084 — inventory of process-global write points

Scope: every write a `Session`'s lifetime can make to state that
outlives the session's own stores — the process environment block,
kernel signal dispositions, the process umask, the process cwd —
plus the process-global statics the engine maintains. "Session
lifetime" runs from `SessionBuilder::build()` to the drop of the
session's `Executor` (the API's close boundary is `Session::close`,
which drops the executor).

Adjudication rule (owner-directed, conservative): a write a spawned
child can observe as contamination is presumed
**must-scope-or-restore** unless the CLI form provably needs it
process-global. CLI necessity never excuses the embedded form: the
CLI executor is the process-exit form (`Executor::new_process_exit`)
and already skips the drop-time restores, so scoping the library
form costs the CLI nothing.

> **Superseded for the E rows by §4 (rubash#4205).** E1, E3, E4 and
> E5 below record the *documented-contract* rulings of this section's
> era, when the special-name set was still mirrored into the real
> process environment. rubash#4205 retired that mirror outright: no
> execution path writes the process environment any more, so the
> per-row "restore at drop" / "documented contract" dispositions are
> now moot. The rows are kept verbatim as history; §4 is the current
> contract and the call-site audit.

| # | Write point | Mechanism / site | CLI form | Embedded disposition |
|---|-------------|------------------|----------|----------------------|
| E1 | Exported/user variable mirror writes (`PATH`, `PWD`, `OLDPWD`, `HOME`, `TMPDIR` family, `LC_*`/`LANG`, every `__RUBASH_*` not in E2) | `Executor::set_env`/`remove_env` and the assignment gate mirror into the process env (`set_process_env`, executor/local_helpers.rs); G-03 journal records each lineage's writes | Necessary: children spawned without a composed env inherit the process block; the CLI process is the session | **Restore at drop (already implemented, G-03)**: journal-scoped conditional restore against the birth snapshot. Mid-session visibility to host-spawned children is the mirror's purpose and is documented contract, not contamination: a child the HOST spawns while a session runs is a child of a process whose shell state is live. |
| E2 | Invocation-classification keys (`__RUBASH_INTERACTIVE`, `__RUBASH_INTERACTIVE_FLAG_OFF`, `__RUBASH_IS_C`, `__RUBASH_LOGIN_SHELL`, `__RUBASH_DEBUGGER_MODE`, `__RUBASH_DEBUGGER_ATTEMPTED`) | rubash#2259: never mirrored, never projected into child env, stripped at Executor construction import (`INVOCATION_STATE_ENV_KEYS`) | n/a (never leaves the table) | **Scoped (already implemented, #2259)** at the process boundary. The in-table forgery surface is #2130 — see §2. |
| E3 | `__RUBASH_CURRENT_LINE` process-env entry | Written through `set_env` (source/execution.rs) so builtin diagnostic readers without executor access (`std::env::var` fallbacks in builtins) see the executing line; also composed into spawn envs explicitly | Necessary today for the diagnostic faces that read the process copy | **Journaled mirror (E1 family)**: written via the journaled funnel during runs, conditionally restored at drop. The process-env reader fallbacks are contract surface; moving 45 files of readers to executor state is not this item. Documented, no code change. |
| E4 | Locale category sync (`LC_ALL`, `LC_CTYPE`, `LC_COLLATE`, `LC_MESSAGES`, `LC_NUMERIC`, `LC_TIME`, `LANG`) | `locale::sync_process_locale` writes the table's categories into the process env under the process-state lock | Necessary: the C-library locale is process-wide; GNU's sv_locale watchers fire on assignment (variables.c:4283-4350) | **Documented contract (already adjudicated G-03)**: deliberately NOT journaled — locale is process-wide by C-library nature; per-session locale isolation is workspace-split (WP-3) territory. Recorded here so the exception is a ruling, not an oversight. |
| E5 | Terminal-size sync (`LINES`/`COLUMNS`) | script_driver winsize sync writes the process env **only when the name already exists there** | Necessary for the same conditional reason: it refreshes the host's own exported values | **Documented contract**: a conditional mirror — it never creates the names in a host that did not export them, so it cannot contaminate a host that did not opt in. No code change. |
| E6 | Respawn transport keys (`BACKGROUND_WRAPPER_ENV_KEY`, `ASYNC_CHILD_ENV_KEY` in builtins/kill.rs) | Set in the process env around wrapper spawns; the consumer removes them at claim time (`remove_var` on read) | Necessary: the transport IS the process env of the spawn | **Scoped by construction**: set/consume/remove are paired inside one spawn operation; nothing outlives it. No code change. (Their classification value is separately gated by provenance validation, #2134/#2136.) |
| E7 | `__RUBASH_CMD_FILE` (invocation.rs) | Host invocation machinery sets it before running a `-c`-file form and removes it after | CLI-host face | **Scoped by construction** (paired set/remove in the host path); not reachable from a library Session run. No code change. |
| S1 | SIGQUIT policy ignore (sig.c:333) | `kernel_signals::capture_entry_and_policy` sets SIGQUIT to SIG_IGN and records state, once per process | Necessary: every shell ignores SIGQUIT | **RESTORE AT SESSION END (fixed by this change)**: see §1.1. The S4 battery evidence is this row: a library session applied the policy to its host process and never gave it back, so a later host-spawned child inherited `trap -- '' SIGQUIT`. |
| S2 | SIGPIPE reset to SIG_DFL (rubash#1333) | Same capture step: the Rust runtime's SIG_IGN is reset so the shell dies by SIGPIPE like GNU's | Necessary for the shell process | **RESTORE AT SESSION END (fixed by this change)**: the pre-session disposition (in practice the runtime's SIG_IGN) is part of the §1.1 snapshot. In-process pipeline members keep their per-thread `SigpipeBlockGuard`; the process disposition is restored only when the last session leaves. |
| S3 | Fatal-quartet handlers (SIGSEGV/SIGBUS/SIGILL/SIGFPE) | `install_fatal_handlers` at the same capture step; genuine faults chain to the disposition saved at install time | Necessary: SENT deliveries to the set need shell semantics (rubash#1475/#1511) | **RESTORE AT SESSION END (fixed by this change)**: the saved-at-install chain target is the pre-session handler; restoring the §1.1 snapshot returns it verbatim. While any session lives, the handler's untrapped behavior is observably default (restore-DFL-and-re-raise for sent, chain for faults), so the install is near-transparent to the host. |
| S4 | Trap-table-driven dispositions (managed set) | Boundary reconcile (`reconcile_kernel_trap_dispositions` → `kernel_signals::reconcile`) installs Handler / SIG_IGN / Default per the session's trap table at every command boundary; interactive sessions additionally pin SIGINT/SIGHUP to the mailbox handler and SIGTERM to SIG_IGN (sig.c:315-316 family) | Necessary: this is how a shell process receives its traps | **RESTORE AT SESSION END (fixed by this change)**: whatever the last reconcile installed is undone from the §1.1 snapshot when the last root executor drops. While sessions live, dispositions are process-global by design (one kernel table per process); Q5's single-thread contract plus the process-state lock serialize reconciles. A still-live sibling's traps are never restored out from under it — the restore fires only at the zero crossing. |
| S5 | Signal mailbox registration | Unix: none (no artifact). Windows: a per-pid marker under the temp dir, unregistered at drop | Necessary for cross-process delivery | **Scoped (already implemented)**: drop unregisters (skipped for the process-exit form, whose stale markers self-heal by dead-pid checks). |
| S6 | Entry-disposition capture (`ENTRY_IGNORED`, entry snapshot) | Read-only capture at first capture call | n/a | **Process-birth contract state**: a fact about the process's birth, shared by every session in it; never written back. No action. |
| U1 | Process umask | The `umask` builtin calls `libc::umask` (builtins/umask.rs); the value is also carried as session state (`__RUBASH_UMASK`) and spawn composition reads the session value | Necessary: the CLI process's children inherit the process umask | **RESTORE AT SESSION END (fixed by this change)**: birth umask is snapshotted per root executor (the `snapshot_process_umask` probe exists); the executor journals its own last-set value at the builtin write point, and drop restores the birth value only when the current mask still equals that journaled value (the G-03 conditional shape, so a host or sibling write after the session's last set stands). |
| C1 | Process cwd | The cd machinery moves a **session cwd field** (G-02), never the process cwd; the only `set_current_dir` in the tree is a test restoring after itself | n/a | **Already session-scoped (G-02)**. Spawns receive the session cwd explicitly. No action. |
| G1 | Process-global statics: parse cache (#2078), `RESPAWNED_CHILD`, `STARTUP_FILES_DONE`, host `OWN_*` shape statics | Various; #2078 adjudicated the parse cache's keying; #2133/#2129 moved the host's run-once and shape facts to statics | Necessary in the CLI process (they ARE the process's facts) | **Documented contract**: these are facts about the single process, not about a session; an embedded host gets one process's worth. The API-side respawn fact becomes a construction parameter instead (§2) so a Session does not have to consult the process's static. |
| G2 | Executor birth import | A new Executor imports the process env as its initial table | Necessary: a shell starts from its environment | **Contract**: birth import is the designed seam (the builder's `environment` seeds layer over it). Ambient copies of the E2 keys are stripped at import (#2259/#2137). No action. |

### 1.1 The disposition snapshot/restore mechanism (S1–S4)

`kernel_signals` gains an ownership count for **root executors**
(`Executor::new` lineage roots — not fork copies, not the
process-exit form):

- The first root birth in the process snapshots the kernel
  disposition (`sigaction` struct) of every managed signal and the
  fatal quartet, **before** the entry-policy capture runs, and
  marks the policy applied.
- Root births while the count is non-zero only increment.
- The drop that returns the count to zero restores the snapshot
  verbatim (each saved `sigaction` reinstalled), resets the
  recorded disposition state to match the restored dispositions,
  and marks the policy unapplied — a later root birth re-runs the
  entry-policy capture (the `Once` keeps the entry FACTS:
  `ENTRY_IGNORED` and the fatal handlers' chain target are
  re-derived from the restored dispositions, which are the
  originals, so re-capture is consistent).
- The process-exit executor never counts: the CLI process keeps
  today's behavior bit for bit, including never restoring.

Interleaving discipline is the env journal's (G-03) at coarser
grain: restores happen only when no session remains, so a restore
can never strand a live sibling; sessions that overlap share the
process's one kernel table exactly as they do today.

## 2. #2130 — InvocationShape and the marker read-point census

### 2.1 The construction face

```rust
pub struct InvocationShape {
    pub interactive: bool,
    pub login: bool,
    pub respawn: RespawnSource,
}
pub enum RespawnSource { Fresh, EngineChild }
```

`SessionBuilder::invocation_shape(shape)` declares all three at
build time. The existing `login_shell(bool)` / `interactive(bool)`
builder methods remain and write the same fields. At build, the
declared shape is applied to the executor AFTER the environment
seeds, so the structured parameter — not a stray seed — is
authoritative for the fields it names. The executor gains typed
invocation state (`Executor::invocation_interactive()` /
`Executor::invocation_login()`); `Session` exposes the built shape
back (`Session::invocation_shape()`).

Until every read point migrates, the `__RUBASH_INTERACTIVE` /
`__RUBASH_LOGIN_SHELL` table entries remain as a **write-through
projection**: every funnel that writes the entry (`Executor::set_env`,
`remove_env`, `mark_login_shell`, whole-table restores) also updates
the typed state, and applying the typed state writes the entry, so
unmigrated readers observe the same value migrated ones do. What
changes is authority: engine decisions read the typed state, so an
in-session script assignment to the carrier — which writes the
variable store through the general assignment machinery, not the
funnels — can no longer flip the session's shape. That writability
was the forgery surface #2130 cites (and the inheritance half of it
was #2129, already closed at the host layer; the cross-process
half was #2259).

Respawn: hosts of the CLI form already record respawn as a
process fact (`RESPAWNED_CHILD`, folded at Executor birth from the
spawn stamps). For the API form the shape parameter carries it:
a session built with `RespawnSource::EngineChild` refuses the
startup chain the same way the respawned CLI child does
(`Session::source_startup_files` consults the declared shape, not
only the process static).

### 2.2 Census — `__RUBASH_INTERACTIVE` read points

Classification: **M** = migrated to typed state in this change;
**P** = stays on the table as projection (observable face — the
value rendered must be the carrier's, by definition of the face);
**H** = host face (main.rs / CLI drivers: the host that seeded the
shape reads its own seed back; the CLI form's behavior is frozen by
the hard gates, and the host's startup chain already adjudicates by
its OWN_* statics per #2129); **T** = test seed (setup, migrated to
the funnel where touched — expectations unchanged).

| Site | Class | Note |
|------|-------|------|
| executor/printf_path_builtins.rs (exit echo, bash_logout, logout gate) | M | Executor self-reads; the farewell echo and logout faces are shape decisions |
| script_driver.rs (stdin drivers, finish_shell faces, hangup faces) | M | Driver reads on the session's executor |
| executor/public_accessors.rs (11 presence reads) | M* | Each is an `is_interactive`-family predicate over the session's own table; migrated where the read is a decision. *Presence-vs-value: these sites used `contains_key`; the typed state is set exactly when a funnel writes the key with value `1`, and every production seed writes `1` — the `=0`-present case has no production writer (hosts write `1` or remove). Recorded here as the one semantic tightening: a hand-forged `__RUBASH_INTERACTIVE=0` entry no longer reads as "interactive" at decision points. It still renders in projections. |
| executor/command_execute.rs, command_dispatch.rs, command_prepare.rs, temporary_assignments.rs | M | Dispatch-time decisions over the executing executor's table snapshot — the snapshot is taken from the same executor the typed state lives on |
| executor/trap_exec.rs (5), executor/job_builtins.rs (2), executor/compound_exec.rs, executor/expand_word.rs (2), executor/prompt_expansion.rs, executor/bind_builtins.rs, executor/external_inner.rs, executor/pwd_loop_builtins.rs (2) | M | Executor self-reads (decisions: trap behavior, job notices, expansion gates, prompt faces) |
| executor/parameter_errors.rs (2) | M | Diagnostic-shape decisions inside executor methods |
| builtins/kill.rs `reconcile_kernel_trap_dispositions` | P (residual, explained) | As implemented, this stays on the carrier map: the function sits at the builtin ABI boundary — builtins receive the env map, not the executor, and its interactive verdict feeds the trap-listing reconciliation whose input IS the builtin-visible table. The decision points *around* it (trap_exec's five reads, script_driver's hangup faces) migrated to the typed state; this one map-level read remains because its contract is the map itself. Revisit if the builtin ABI grows an executor handle. |
| builtins/set.rs `builtin_error_prefix`, builtins/set/options.rs (posix walk) | P (residual, explained) | Same ABI-boundary reason: free functions over the env map handed to builtins. `builtin_error_prefix`'s presence semantics are preserved exactly (any carrier entry counts). The posix walk in options.rs iterates the *startup* map to classify the invocation the process was born with — a birth-fact read, not a session-state read, so the carrier is the correct source there. |
| builtins/set.rs `$-` / option rendering | P | `$-` and `set -o` render the option state; interactivity there is the shell-option face, which the option machinery already keeps — the carrier read is the projection of record for that face |
| src/main.rs (all reads) | H | Host reads its own seeds; startup chain adjudicates via OWN_* statics (#2129) |
| executor/tests.rs (7 seeds) | T | `set_env` write-through keeps them working verbatim |
| niubash (consumer) | — | Seeds via the builder and `set_env`; the write-through funnel keeps every seed authoritative. No niubash change. |

### 2.3 Census — `__RUBASH_LOGIN_SHELL`, `__RUBASH_INTERACTIVE_FLAG_OFF`, `__RUBASH_STARTUP_FILES_DONE`

| Marker | Sites | Verdict |
|--------|-------|---------|
| `__RUBASH_LOGIN_SHELL` | printf_path_builtins.rs ×3 (M, with §2.2); script_driver.rs ×4 startup/logout faces (M); public_accessors `mark_login_shell` (the funnel — now also sets typed state); main.rs reads (H); init.rs birth strip (stays: it is the import boundary) | Typed state + projection, same rule as INTERACTIVE |
| `__RUBASH_INTERACTIVE_FLAG_OFF` | api/session.rs run wrapper, prompt_command.rs, main.rs REPL wrappers (write); printf_path_builtins.rs (read, beside INTERACTIVE) | **Stays a carrier, named reason**: it is not construction shape but a run-scoped suppression toggle, written and cleared inside single runs (prompt-command execution, API `run()`), with no cross-run or cross-process meaning. Its read point migrates only in its INTERACTIVE half. Forgery impact of the toggle itself: a script that sets it suppresses its own session's farewell-echo face for that run — self-inflicted cosmetics, no classification power. |
| `__RUBASH_STARTUP_FILES_DONE` | main.rs only | **Already retired** (rubash#2133): the carrier is a process-local static now; the remaining mentions are the host's startup strip list. Census zero. |

### 2.4 Marker fate

- `__RUBASH_INTERACTIVE` / `__RUBASH_LOGIN_SHELL`: demoted to
  write-through projections. They remain visible to the faces that
  render them (option state, `$-`-adjacent faces, child-table
  composition inside the session) and disappear from the decision
  path as §2.2's M rows land. They were already invisible outside
  the process (#2259).
  Forgery surface, verified from the assignment machinery: a script
  assignment (`__RUBASH_INTERACTIVE=1`, including the temporary
  form) writes `env_vars` directly — the assignment executor and
  its restore path never pass through `Executor::set_env` — so a
  forged entry lands in the *projection* (a child composed from
  this table would inherit it; the §2.2 P-residual readers still
  see it) but never in the typed state, and every migrated decision
  point is immune. Pin: `issue2130_forged_carrier_assignment_does_not_flip_decisions`.
- `__RUBASH_INTERACTIVE_FLAG_OFF`: stays a carrier (§2.3).
- `__RUBASH_STARTUP_FILES_DONE`: retired (already).

## 3. Flagged for the collector's ruling (not adjudicated here)

1. **E4 locale** is recorded as documented contract per the G-03
   ruling on file; if the owner wants per-session locale isolation,
   that is a new ruling, not a fix.
2. Any §2.2 point found during migration whose map is **not** the
   executing executor's own table (a genuinely foreign snapshot)
   stays on the carrier with its reason added to the census —
   the census must reach zero *unexplained* residuals, and a
   foreign-snapshot read is an explained one.
3. New public symbols for the API ledger pairing (the ledger file
   itself is NOT edited here — it must stay byte-identical across
   the two repos): `rubash::api::InvocationShape`,
   `rubash::api::RespawnSource`,
   `method rubash::api::SessionBuilder::invocation_shape`,
   `method rubash::api::Session::invocation_shape`,
   `method rubash::executor::Executor::invocation_interactive`,
   `method rubash::executor::Executor::invocation_login`.

## 4. rubash#4205 — no process-environment writes in execution paths

### 4.1 Why the E-row rulings could not stand

The E1/E3/E5 rulings above accepted the mirror as "documented contract"
because a single session in a host process behaved. Two sessions on two
threads (the embed API's Q5 shape) did not: every mirror write was a
`setenv`/`unsetenv` against the one environ block, racing every libc
`getenv` reader on the other thread (undefined behavior on Unix, and an
`unsafe` contract violation under Rust 2024's `std::env::set_var`), and
the values themselves bled across sessions — a sibling's
`__RUBASH_CURRENT_LINE` in this session's `kill`/`alias`/`help`
diagnostics, a sibling's `unset PATH` in this session's lookup
fallbacks and children, a sibling's `${THIS_SH}` child rewriting the
whole block under the G-01 lock for the length of its run.

GNU never has this problem because it never edits its own environ while
it runs: assignments bind shell variables (variables.c bind_variable),
the child's block is assembled per spawn from the variable table
(variables.c:5065 maybe_make_export_env ->
variables.c:4850 make_env_array_from_var_list) and passed to execve as
an argument (execute_cmd.c:5931 `shell_execve (command, args,
export_env)`), and even library `getenv()` calls inside the shell are
answered from the variable table (lib/sh/getenv.c:40-67).

### 4.2 The replacement: an executor-owned session environment view

`src/executor/session_env.rs` (`SessionEnvOverlay`). Each lineage root
(`Executor::new_inner`) owns one: the block it was born into (the live
process environment, which nothing writes any more, or a private block
it was handed) plus its own writes (`name -> Some(value) | None`, the
former G-03 journal promoted to the storage itself).

* **Writes**: the old mirror funnel (`local_helpers::set_session_env`,
  `unset_session_env`, `remove_session_env`,
  `sync_shell_assignment_session_env`) records into the running
  lineage's view through a thread-local stack that execute_ast,
  call_function_owned, set_env/remove_env, restore_shell_env and
  construction push. The #916 special-name gate is unchanged, so the
  *set* of tracked names is byte-identical to the old mirror's. The
  per-command frame stamps (`__RUBASH_CURRENT_LINE` /
  `__RUBASH_CURRENT_FILE`) and the winsize bind write the executor's
  own view directly.
* **Reads**: every runtime fallback that used to consult the process
  environment reads the view instead — `Executor::session_env_var*`
  with an executor in hand (nounset checks, the bare-`$NAME` fallback,
  the env-command emulation), `session_env::active_session_env_var`
  without one (builtin diagnostic carriers via
  `builtins::prefix::session_carrier`, the arithmetic/path/tilde
  fallbacks, the locale fallback). The one C-library reader of
  environ on these paths — `setlocale(category, "")` in the unix
  sv_locale mirror (locale.c reset_locale_vars) — is fed from the view
  whenever the view differs from environ for the locale family
  (`locale::attempt_setlocale_from_session_view`, the
  lib/sh/getenv.c answer GNU gives the same call). Between runs the thread's view is
  the last lineage whose outermost span ended there (prompt rendering
  and line-editor reads see their session, as they saw its mirror
  before); a dropped lineage falls back to the live block.
* **Children**: `compose_child_environment` and the respawn env-map
  bases (`execute_background_ast_command`, the procsub/coproc respawn
  in external_setup) project the view, never `process_env_pairs()`,
  and every spawn applies it with `env_clear` + `Command::env` — GNU's
  export_env handoff. The respawn routes that used to layer their state
  entries over the *inherited* process block (the coproc respawn, both
  process-substitution forms, the detached rubash#4296 procsub-body
  re-exec) now start from `Executor::apply_session_env_base`
  (`env_clear` + the whole view): the inherited block was the mirror,
  so this is the same base — and without it a name the session had
  removed (an `unset` inherited variable, a consumed `__RUBASH_FD_*`
  stamp) would revive in the child. The `__RUBASH_*` projection gate
  (rubash#3049: only this lineage's own writes project) reads the
  view's write set.
* **Fork copies** (`command_substitution_executor`: `$( )`, `<( )`,
  pipeline elements, `${ }`) share the root's handle, exactly as they
  shared the single process block before, and keep the old "fork
  copies never project the lineage's `__RUBASH_*` writes" behaviour via
  `session_env_owner`. The **`${THIS_SH}` fresh-shell child** swaps the
  executor's view for a private block of the child's table for its run
  and swaps the parent's back afterwards — no process write, no lock.
  (Residual difference, deliberate: inside that child only the child's
  *own* `__RUBASH_*` writes project into its children; the old journal
  also projected the parent lineage's carrier names with the child's
  values. Only internal carriers are affected — GNU's environ has none.)
* **Drop** restores nothing: the process environment was never written.
  The G-03 birth snapshot, the conditional restore, its rubash#2178
  Windows spelling repair, and the process-env half of the G-01 lock
  are gone. (The lock itself remains, unix-only, for the kernel
  trap-disposition reconcile.)

### 4.3 Call-site audit (every `std::env::set_var` / `remove_var` in `src/`)

| Site (before) | Path | Disposition |
|---|---|---|
| `local_helpers::set_process_env` / `unset_process_env` / `mirror_env_remove` | runtime (the funnel, ~140 call sites) | **Retired**: renamed `set_session_env` / `unset_session_env` / `remove_session_env`; record into the session view only |
| `external_finish.rs` `${THIS_SH}` swap (remove_var of every name, set_var of the child table, restore after) | runtime | **Retired**: `replace_session_env(SessionEnvOverlay::over_block(child table))` + restore; G-01 lock no longer taken |
| `init.rs` respawn-state spill splice (`set_var` of each spilled entry, "without journaling") | runtime (Executor birth) | **Retired**: `SessionEnvOverlay::graft_inherited` — inherited, not a write, so the rubash#3049 projection gate still never re-projects it |
| `public_accessors.rs` `Drop` G-03 restore (`set_var`/`remove_var` per journaled key) | runtime | **Retired**: nothing to restore |
| `script_driver.rs` `bind_lines_columns` (conditional `LINES`/`COLUMNS` refresh) | runtime | **Retired**: `Executor::record_session_env`, still only for names the view already holds |
| `signals/delivery.rs` `consume_background_wrapper_handshake` (3 sites), `apply_async_child_entry_ignores` | startup (main.rs, before any Executor/thread) | **Kept, centralized**: `session_env::scrub_process_env_at_startup` — the one remaining library mutation, documented as startup-only |
| `invocation.rs` `materialize_command_file` (`__RUBASH_CMD_FILE`) | startup (main.rs) | **Kept, centralized**: same helper |
| `main.rs` undecodable-entry drop, `NIU_INVOKED_AS`, the startup-carrier strip | binary startup (single-threaded, pre-Session) | **Kept**: the binary's own `main`; annotated |
| `#[cfg(test)]` setup/teardown (`locale.rs`, `pwd.rs`, `identity.rs`, `invocation.rs`, `signals/delivery.rs`, `api/consumer_tests.rs`) | tests | **Kept**: test-side fixture setup, not execution paths |

The former rubash#2084/U-2/U-3/Q-D pins (`api/consumer_tests.rs`), the
G-03 block of `tests/compat_runtime_api/multi_session_isolation.rs` and the
`ms_stopbleed_regressions` class-2 pin now assert the new contract
directly: a session's writes and removals land in its own view, its
children see them, siblings never do, and the host's process
environment never moves — during the session or after its drop.

### 4.4 Signal resolution/delivery helpers (the `builtins/kill.rs` half)

rubash#4221 split the signal runtime out of `builtins/kill.rs` into
`src/signals/` but left the per-operand delivery decision (GNU
jobs.c:3961 kill_pid with rubash's ancestor/direct-child routing, the
trap pseudo-signal ESRCH-before-EINVAL adjudication, the mailbox and
OS delivery) and the pid-operand resolution (kill.def:192 valid_number
+ pid_t range) inside the builtin, so the executor's tracked-job kill
paths re-entered the whole builtin with synthesized argv
(`["-15", "1234"]`) three times per walk. Those now live in
`signals::delivery::kill_pid` (`KillPidVerdict`) and
`signals::table::parse_pid_operand`; the builtin's operand loop and its
`kill_single_operand` face (the byte-identical replacement for the
synthesized call) share them, and crate-internal callers address the
signal runtime as `crate::signals::*` directly. `builtins::kill` keeps
its glob re-export only as the historical public path.
