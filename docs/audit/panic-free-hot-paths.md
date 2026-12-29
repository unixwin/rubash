# Panic-Free Hot-Path Audit & Review Checklist (rubash#4206)

Baseline commit: `f91a8f2b` (`main`, 2026-12-19).

Because `rubash` is embedded as a library via `rubash::api::Session`, a panic on any API or execution hot path terminates the host process. This audit records the current non-test panic surface across `src/` and defines the review checklist for future PRs.

## 1. Current Baseline Summary

| Surface | Status | Details |
| --- | --- | --- |
| `src/lib.rs` crate-level `#![allow(...)]` | **Clean (0)** | All 6 legacy crate-level allow attributes (including `clashing_extern_declarations`) have been removed. |
| Handwritten Win32 `extern "system" { ... }` blocks | **Clean (0)** | Only `src/executor/path/command_spawn.rs:641` declares a function-pointer type alias (`AllocConsoleWithOptionsFn`) for runtime `GetProcAddress` lookup. |
| `src/api/` production files (`bind`, `cancel`, `capabilities`, `completion_attempt`, `completion_view`, `diagnostic`, `events`, `finish`, `mod`, `session`, `signal`, `syntax`, `views`) | **Clean (0)** | Zero non-test `.unwrap()`, `.expect()`, `panic!()`, `unreachable!()`, or `todo!()` calls. |
| Remaining non-test `.unwrap()` / `.expect()` across `src/` | **3 sites** | All 3 are in `src/lexer/mod.rs` (lines 2513, 2601, 2964; deferred to avoid conflicting with open split PR `#4767`). |
| Remaining non-test `panic!()` across `src/` | **1 site** | `src/executor/trap_stack_builtins.rs:592` (`BUILTIN_TABLE` static row lookup for `pushd`/`popd`/`dirs`). |
| Remaining non-test `unreachable!()` across `src/` | **42 sites** | Exhaustive getopt-spec match arms (14), option-validation guard (1), and table/parser/state invariant guards (27). |

### Eliminated in this audit
- `src/executor/spawn_cwd.rs:104`: replaced `ALIAS_LOCK.lock().expect(...)` with `.unwrap_or_else(|e| e.into_inner())` so a poisoned mutex cannot panic a host process.
- `src/executor/read_split.rs:18`: replaced `write!(rendered, ...).expect(...)` with `let _ = write!(rendered, ...);`.
- `src/lexer/heredoc_scan/dequote.rs:75`: replaced `chars.next().unwrap()` after `chars.peek()` with `let Some(open) = chars.next() else { break; };`.

## 2. Remaining Production Panic-Site Inventory

### `.unwrap()` / `.expect()` (3 sites — deferred for `#4767`)
- `src/lexer/mod.rs:2513` — `line[index..].chars().next().expect("index is a boundary")`
- `src/lexer/mod.rs:2601` — `line[index..].chars().next().expect("index is a boundary")`
- `src/lexer/mod.rs:2964` — `facts.header_close_paren.unwrap()`

### `panic!()` (1 site)
- `src/executor/trap_stack_builtins.rs:592` — `.unwrap_or_else(|| panic!("{name} row in BUILTIN_TABLE"))` (static table invariant; candidate for compile-time lookup once `#4204` settles).

### `unreachable!()` (42 sites)
- **Builtin getopt spec exhaustiveness (14 sites)**: `src/builtins/{command,disown,enable,fg_bg,hash,jobs,shopt,suspend,times,umask}.rs` (10), `src/executor/{builtin_direct_command,job_builtins/mod,support_names,type_builtin}.rs` (4).
- **Option-validation guard (1 site)**: `src/builtins/echo.rs:44` (`_ => unreachable!("validated by is_echo_option")`).
- **Table / parser / state invariants (27 sites)**: `src/builtins/test.rs:1122`, `src/builtins/umask.rs:302`, `src/executor/alias_helpers.rs:78`, `src/executor/bind_builtins.rs:642`, `src/executor/command_input_scope/heredoc.rs:211`, `src/executor/dynamic_arrays.rs:695`, `src/executor/expand_braced_patterns.rs:440`, `src/executor/external_file_builtins/{cp_node,cp_rm,mod}.rs` (6 sites), `src/executor/external_inner.rs` (2 sites), `src/executor/external_redirects.rs:1106`, `src/executor/job_builtins/mod.rs:4706`, `src/executor/parameter_words/mod.rs:1276`, `src/executor/pipeline_stages.rs:2033`, `src/executor/shell_options/output_io.rs:682`, `src/executor/strmatch.rs:331`, `src/lexer/quotes.rs:520`, `src/shell/variables.rs` (5 sites).

## 3. PR Review Checklist for `src/api/` and Execution Hot Paths

1. **No `.unwrap()` or `.expect()` in non-test code**: propagate `Result`/`Option` or use safe fallbacks (`let Some(...) = ... else`, `unwrap_or_default`, `let _ = write!(...)` for `String`).
2. **Mutex poison safety**: recover with `.unwrap_or_else(|e| e.into_inner())` instead of `.lock().unwrap()`/`.expect()`.
3. **Byte-slice indexing**: never slice `&str` by unchecked byte offsets on shell input; use `.get(...)` or char-boundary iterators (enforced alongside `scripts/check-utf8-boundary-hygiene.sh`).
4. **No `todo!()` / `unimplemented!()` in production paths**: return a typed `ExecuteError` / `ApiError` or non-zero exit status instead.
5. **Narrow `unreachable!()` only**: permitted only where a local static invariant (e.g., fixed getopt spec string in the same function) makes the branch provably dead, and must carry a reason string naming that invariant.
