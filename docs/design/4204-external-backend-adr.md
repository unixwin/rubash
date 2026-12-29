# ADR: External Command Backend & WinuxCmd Boundary (`rubash#4204`)

- **Status:** Accepted — FFI-form section revised per `#1488` (UNVERIFIED-BY-CAPTAIN)
- **Date:** 2026-12-19 (revised 2026-12-29)
- **Tracking:** `unixwin/rubash#4204`, related: `unixwin/rubash#2620`, `unixwin/rubash#2792`, `unixwin/WinuxCmd#1488`, `unixwin/niubash#727`
- **Depends on:** Independent of `#4204` Slice 1 (`PR #4687`, `docs/design/4204-dispatch-collapse.md`)

> **Superseded notice (FFI form):** The earlier `winuxcore.dll` runtime dynamic-load / claim prototype (`feat/ffi-prototype` / PR `#1426`, ABI v2, and the `WinuxCmd#1487` "reviving FFI" framing) is **superseded** and MUST NOT be used as a design target. The single-outlet `ExternalCommandBackend` / `ExternalCommandProvider` convergence decision below remains in force, and its WinuxCmd integration target is the canonical `#1488` form documented in §4.

## Context

`rubash` serves a subset of external commands (`cp`, `rm`, `rmdir`, `mkdir`, `touch`, `chmod`, `cat`, `sed`, `mkfifo`, `tty`, plus `tput`, `/bin/pwd`, `/bin/printf`) via an in-process Rust emulation layer (`src/executor/external_file_builtins/`), alongside fast paths inside `pipeline_exec/stage_exec/mod.rs` and `command_substitution*/`.

Without a single enforced external-command boundary, integrating `winux-cmds` alongside rubash's legacy fast paths would create four competing execution planes:

1. Built-in `external_file_builtins` emulation
2. Inline `pipeline_exec/stage_exec/mod.rs` / `command_substitution*/` external fast paths
3. Host-injected `winux-cmds` provider (Rust `Ctx`/`Io` direct link)
4. OS process spawn

## Decision

### 1. Single Outlet at `execute_external`

External-command acceleration — whether built-in Rust emulation or a host-injected `winux-cmds` provider — **may only intercept at the single `execute_external` outlet** (`src/executor/external_inner/mod.rs:792`, `Executor::try_execute_via_external_backend`), after builtin/function dispatch declines and after redirection, FD binding, job-control stand-down, and `PATH`/`hash` resolution rules are settled per GNU Bash semantics.

### 2. Neutral `ExternalCommandProvider` Trait Seam

`src/executor/external_backend.rs` defines the backend-neutral `ExternalCommandProvider` trait:

- `EmulatedInProcessBackend` — delegates to `handle_external_file_builtins(cmd)` with its existing `PATH` stand-down (`src/executor/external_file_builtins/mod.rs:31`) and job-control stand-down (`src/executor/external_file_builtins/mod.rs:53-58`).
- `SpawnOnlyBackend` — declines unconditionally (`Ok(false)`) and falls through to OS process spawn.
- Any `winux-cmds` provider implements `ExternalCommandProvider` behind this same seam via `dispatch_via_provider`.

### 3. Strict Mutual Exclusion (Replace, Never Stack)

**Invariant:** Exactly one `ExternalCommandProvider` is active per `Executor`. Built-in in-process emulation (`EmulatedInProcess`) and a host-injected `winux-cmds` provider are **strictly mutually exclusive** — a host selects one or the other (or `ExternalSpawnOnly`) and never stacks both on the same command.

- Default without a host-injected `winux-cmds` provider: existing host-toggle behavior is preserved (`EmulatedInProcess` when enabled, `ExternalSpawnOnly` when disabled).
- Unix default/long-term target: real OS spawn when emulation is disabled or stands down for job control.

### 4. Canonical WinuxCmd Integration Form (`#1488`, supersedes `winuxcore.dll` / `#1487`)

The integration target behind `ExternalCommandProvider` is the finalized `#1488` architecture (not a runtime-loaded `winuxcore.dll`):

- **Rust / `niu` host (primary interface):** Rust directly links the `winux-cmds` crate and invokes applets through the **`Ctx`/`Io` Rust API**; all commands live in `winux-cmds` and register in its unified dispatch table with no per-command FFI glue.
- **C++ `winuxcmd.exe` host (thin C ABI shell):** CMake builds the Rust workspace into a **`staticlib`** linked into `winuxcmd.exe`, exposed through the shared `winuxcmd-ffi` crate's single C ABI (`winuxcmd_run` / `winuxcmd_run_stream` v2). The C ABI exists solely as a thin shell for the C++ executable host — Rust hosts (`niu` / `rubash`) never round-trip through it.
- **Path-translation boundary (standing invariant):** Path translation occurs **only** in the external OS spawn transport layer. All in-process applets (both `external_file_builtins` and `winux-cmds` via `Ctx`/`Io`) consume **raw operands**.

### 5. Remaining Inline Pipeline Fast-Path Guards (Follow-Up Slice)

Three remaining inline external-command fast-path guards in `src/executor/pipeline_exec/stage_exec/mod.rs` still check `self.emulated_external_backend_active()` directly:

- `src/executor/pipeline_exec/stage_exec/mod.rs:911`
- `src/executor/pipeline_exec/stage_exec/mod.rs:1160`
- `src/executor/pipeline_exec/stage_exec/mod.rs:1463`

Retiring those inline external arms (keeping IO buffering only, no duplicated semantics) belongs to the subsequent `#4204` convergence slice so that `cat`/`sed` and sibling external commands drop to ≤ 1 entry layer.

### 6. `dynamic.rs` (`enable -f` / `enable -d`) Global Registry Contract

`src/builtins/dynamic.rs` (lines 36–38) documents that its `REGISTRY` is intentionally **process-global**, mirroring GNU Bash's `shell_builtins` table (`builtins.h:65`), because `dlopen` handles are process resources in both implementations. It is **not** part of `ShellState` and does not violate per-`Executor` isolation of `ExternalCommandBackend`.

## Consequences

- `src/executor/external_backend.rs` provides a concrete, testable trait seam without breaking existing `ExternalCommandBackend` callers or duplicating work in `PR #4687`.
- Future `#4204` slices can migrate `external_file_builtins/` internals out of `impl Executor`, plug in a `winux-cmds` (`Ctx`/`Io`) provider behind `ExternalCommandProvider`, and retire the remaining inline pipeline/comsub external guards incrementally.
