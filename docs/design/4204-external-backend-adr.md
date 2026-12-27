# ADR: External Command Backend & WinuxCmd FFI Boundary (`rubash#4204`)

- **Status:** Accepted (foundation slice — UNVERIFIED-BY-CAPTAIN)
- **Date:** 2026-12-19
- **Tracking:** `unixwin/rubash#4204`, related: `unixwin/rubash#2620`, `unixwin/rubash#2792`, `unixwin/WinuxCmd#1487`, `unixwin/niubash#727`
- **Depends on:** Independent of `#4204` Slice 1 (`PR #4687`, `docs/design/4204-dispatch-collapse.md`)

## Context

`rubash` serves a subset of external commands (`cp`, `rm`, `rmdir`, `mkdir`, `touch`, `chmod`, `cat`, `sed`, `mkfifo`, `tty`, plus `tput`, `/bin/pwd`, `/bin/printf`) via an in-process Rust emulation layer (`src/executor/external_file_builtins/`), alongside fast paths inside `pipeline_exec/stage_exec/mod.rs` and `command_substitution*/`.

That tier-1 command set overlaps 1:1 with the planned WinuxCmd FFI surface (`winuxcore.dll`, `WinuxCmd#1487` / `REVIVAL-DOSSIER.md`: `tier1 × 10 = {cp, rm, rmdir, mkdir, touch, chmod, cat, sed, mkfifo, tty}` and `conditional × 8 = {tee, sort, uniq, split, stdbuf, dd, expr, xxd}`). Without a single enforced boundary, reviving WinuxCmd FFI would create four competing execution planes:

1. Built-in `external_file_builtins` emulation
2. Inline `pipeline_exec/stage_exec/mod.rs` / `command_substitution*/` external fast paths
3. Host-injected WinuxCmd FFI provider (`winuxcore.dll`)
4. OS process spawn

## Decision

### 1. Single Outlet at `execute_external`

External-command acceleration — whether built-in Rust emulation or a future host-injected WinuxCmd FFI provider — **may only intercept at the single `execute_external` outlet** (`src/executor/external_inner/mod.rs:792`, `Executor::try_execute_via_external_backend`), after builtin/function dispatch declines and after redirection, FD binding, job-control stand-down, and `PATH`/`hash` resolution rules are settled per GNU Bash semantics.

### 2. Neutral `ExternalCommandProvider` Trait Seam

`src/executor/external_backend.rs` defines the backend-neutral `ExternalCommandProvider` trait:

- `EmulatedInProcessBackend` — delegates to `handle_external_file_builtins(cmd)` with its existing `PATH` stand-down (`src/executor/external_file_builtins/mod.rs:31`) and job-control stand-down (`src/executor/external_file_builtins/mod.rs:53-58`).
- `SpawnOnlyBackend` — declines unconditionally (`Ok(false)`) and falls through to OS process spawn.
- Any future WinuxCmd FFI provider implements `ExternalCommandProvider` behind this same seam via `dispatch_via_provider`.

### 3. Strict Mutual Exclusion (Replace, Never Stack)

**Invariant:** Exactly one `ExternalCommandProvider` is active per `Executor`. Built-in in-process emulation (`EmulatedInProcess`) and a future WinuxCmd FFI provider (`WinuxCmd#1487`) are **strictly mutually exclusive** — a host selects one or the other (or `ExternalSpawnOnly`) and never stacks both on the same command.

- Default without WinuxCmd FFI: existing host-toggle behavior is preserved (`EmulatedInProcess` when enabled, `ExternalSpawnOnly` when disabled).
- Unix default/long-term target: real OS spawn when emulation is disabled or stands down for job control.

### 4. WinuxCmd FFI Revival Gates (8 Prerequisites)

No WinuxCmd FFI provider implementation may be wired into `rubash` until the upstream `WinuxCmd#1487` revival gates are satisfied:

1. All 7 upstream `WinuxCmd/DOCS/ffi-1487/REVIVAL-DOSSIER.md` prerequisites (currently 0/7 satisfied as recorded in `rubash#4204`).
2. Resolution of the 8th gate: `niubash` commit `25f1966` removed 5,150 lines of FFI routing, and ABI v3 `broken→141` ownership remains undecided.

### 5. Remaining Inline Pipeline Fast-Path Guards (Follow-Up Slice)

Three remaining inline external-command fast-path guards in `src/executor/pipeline_exec/stage_exec/mod.rs` still check `self.emulated_external_backend_active()` directly:

- `src/executor/pipeline_exec/stage_exec/mod.rs:943`
- `src/executor/pipeline_exec/stage_exec/mod.rs:1192`
- `src/executor/pipeline_exec/stage_exec/mod.rs:1495`

Retiring those inline external arms (keeping IO buffering only, no duplicated semantics) belongs to the subsequent `#4204` convergence slice so that `cat`/`sed` and sibling external commands drop to ≤ 1 entry layer.

### 6. `dynamic.rs` (`enable -f` / `enable -d`) Global Registry Contract

`src/builtins/dynamic.rs` (lines 36–38) documents that its `REGISTRY` is intentionally **process-global**, mirroring GNU Bash's `shell_builtins` table (`builtins.h:65`), because `dlopen` handles are process resources in both implementations. It is **not** part of `ShellState` and does not violate per-`Executor` isolation of `ExternalCommandBackend`.

## Consequences

- `src/executor/external_backend.rs` provides a concrete, testable trait seam without breaking existing `ExternalCommandBackend` callers or duplicating work in `PR #4687`.
- Future `#4204` slices can migrate `external_file_builtins/` internals out of `impl Executor` and retire the three `pipeline_exec/stage_exec/mod.rs` inline guards incrementally.
