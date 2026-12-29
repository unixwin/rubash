# #4204 — Builtin & Command-Dispatch Collapse Design (1.6.0)

Design for unixwin/rubash#4204 ("收口 8.4 万行内建多层分发体系，并确立面向
WinuxCmd FFI（#1487）的单一外部命令后端边界"). This document is the standing
map + slice sequence; each slice PR updates the numbers and ticks its row in
the sequence table.

Numbers below are measured on `main` @ `36f041b16` (2026-12-16), `wc -l` over
`.rs` files. The issue's snapshot (84,029) predates the three merged slices
(#4220, #4223, #4388); the equivalent stack today is **78,690 lines**
(dispatch/registry 6,961 + `executor/*builtin*.rs` 21,773 + `src/builtins/`
49,956), plus a 23,342-line external-command layer that the boundary decision
also governs.

## 1. Current-state map

### L0 — Claim ledger (S1)

| File | Lines | Contents |
|---|---|---|
| `src/executor/command_registry.rs` | 2,979 | `COMMAND_REGISTRY` (lines 543–1132, ~200 `CommandRow`s), `Entry` (16 kinds), `ClaimClass` (9), `StandDown` (6 resolvable × 3 unresolvable combos), `FunctionShadow`, `EnableN`, `Introspection`, `CfgGate`, `HashRecord`, `SlashForm`, plus S3/S4 projections (below) and the `registry_consistency` tests (below) |

Registry facts pinned by tests that still matter for later slices:
`cat` carries 7 `ImplRef` entries (`ExternalFile`, `PipelineStage`,
`ComsubWord`, `ComsubTimed`, `ComsubHeredoc`, `ExternalShortcut`,
`DisplayBridge`) + the real-spawn fallback — the issue's "7 层入口" example,
and the motivating case for the external boundary (§3).

### L1 — Builtin declaration table (S2, Stage-2 ④)

| File | Lines | Contents |
|---|---|---|
| `src/executor/builtin_table.rs` | 944 | 61 `BUILTIN_TABLE` rows (GNU `shell_builtins` shape: `HandlerSlot` + GNU flag bits + opt specs + doc keys); `#[cfg(test)]` projections onto the S3/S4 slot enums used by the pins |

Status: Phase 0–4 landed (table + pins + `#4388` made it the only
builtin-name list). Phase 5/6 (retire the legacy name lists and duplicate
switches) is the remaining Stage-2 work — that is slices S-B/S-C below.

### L2 — Simple-command dispatch funnel (S3)

Inbound edge: `command_dispatch.rs::execute_prepared_command` (1,353-line
file; assignment binding, `%` jobspec, restricted gate, dispatch notes,
`enable -n` disable check, `enable -f` dynamic builtins, help gate) is the
only caller of the two table-driven faces.

| Face file | Lines | Table (in `command_registry.rs`) | Enum | Entries |
|---|---|---|---|---|
| `command_dispatch_primary.rs` | 493 | `PRIMARY_DISPATCH` | `PrimarySlot` (34 variants) | 38 names |
| `command_dispatch_late.rs` | 525 | `LATE_DISPATCH` | `LateSlot` (33 variants) | 34 names |
| `command_no_alias.rs` | 291 | `CMD_PRIMARY_DISPATCH` | `CmdPrimarySlot` (41 variants) | 43 names |
| `command_no_alias_late.rs` | 86 | `CMD_LATE_DISPATCH` | `CmdLateSlot` (23 variants) | 23 names |
| `builtin_direct_command.rs` | 290 | *(none — literal `match name`)* | — | ~40 names re-dispatched by `builtin NAME` |

Relationships:
- `CMD_LATE_DISPATCH` ⊂ `LATE_DISPATCH` (23 of 34 names, strict subset); the
  per-name bodies of `command_no_alias_late.rs` are byte-identical to the
  funnel's for 20 arms; the 3 deltas are mechanical (`test`/`[` funnel arms
  add an `is_disabled` check the `command` face already did upfront; `jobs`
  carries the rubash#2397 inner roll note inline instead of in the pre-gate).
- `CMD_PRIMARY_DISPATCH` overlaps `PRIMARY_DISPATCH` heavily but is not a
  subset: the funnel's *late* names `let/mapfile/read/readarray/shift/ulimit/
  umask/unset` are promoted into the `command` primary face, and `source`
  uses a different body (`execute_source_from_command_builtin`).
- `builtin_direct_command.rs` is the only face with **no table**: ~40 name
  literals duplicate funnel bodies verbatim modulo the rebuilt `cmd` node.
- Slot→body duplication today: **5 hand-written switches** (the issue's
  "5 套手写分发开关"), two of them table-driven twice over (enum + table +
  match per face).

### L3 — Pipeline & command-substitution private faces (S4)

Tables in `command_registry.rs` (lines 1584–1855), bodies in:

| Body file | Lines | Slots |
|---|---|---|
| `pipeline_exec.rs` | 11,611 | `PipelineSlot` (12 variants: true/:, false, echo, printf, trap + external `head/cat/sed/grep/wc/tr/tput`), `TimedProducerSlot`, `TimedConsumerSlot`, `TimedFollowup` |
| `command_substitution_values.rs` | 2,855 | `ComsubWordSlot` (13), `ComsubFrontSlot` (tty/tput) |
| `command_substitution_pipelines.rs` | 1,200 | `ComsubTimedSlot` (6), `ComsubHeredocSlot` (cat/sort) + sort/cat/sed/grep/head/wc/tr stage replicas |
| `command_substitution/{mod,body_scan,layout}.rs` | 4,636 | word-level comsub scanner (private replica arms for the same names) |

The builtin-semantics replicas here (`echo`/`printf`/`pwd`/`trap` re-implemented
per face; `sort/cat/sed/grep/head/wc/tr` external fast paths) are the issue's
"管线/comsub 私有语义复刻臂" and the other half of the external-command
overlap with WinuxCmd FFI.

### L4 — Wrapper layers

21 `src/executor/*builtin*.rs` files (21,773 lines): per-builtin executor
wrappers (`read_builtin` 3,085, `builtin_redirects` 1,391, `builtin_opt`
1,132, `bind_builtins` 1,168, `builtin_diag` 814, `limit_builtins` 756,
`mapfile_builtin` 705, `trap_stack_builtins` 690, `builtin_matrix` 568,
`pwd_loop_builtins` 550, `export_builtin` 388, `shift_echo_builtins` 367,
`type_builtin` 299, `builtin_direct_command` 290, `builtin_names` 226,
`alias_set_builtins` 430, `option_builtins` 178, `assignment_dispatch` 163,
`sudo_builtin` 88, `builtin_table` 944). Plus 96 `src/builtins/*.rs` impl
files (49,956 lines) behind them.

### L5 — External-command layer (the FFI boundary's south side)

| File | Lines | Role |
|---|---|---|
| `external_backend.rs` | 123 | `ExternalCommandBackend` seam (`EmulatedInProcess` / `ExternalSpawnOnly`) — **already merged** (#4220) |
| `external_file_builtins.rs` | 6,765 | in-process emulation: WinuxCmd FFI `tier1 × 10` (`cp/rm/rmdir/mkdir/touch/chmod/cat/sed/mkfifo/tty`) + `tput` + `/bin/pwd` + `/bin/printf` |
| `external_inner.rs` | 7,930 | shortcut arms (`handle_external_shortcuts`), spawn path |
| `external_setup.rs` (+ dir) | 4,285 | fd/job-control handoff — the "GNU 结算完毕" point |
| `external_redirects.rs` / `external_finish.rs` | 1,937 / 1,891 | redirect binding + teardown |
| `tput_emulation.rs` | 411 | tput backend |

### L6 — Consistency tests (`registry_consistency`, command_registry.rs 1856–2979)

~1,123 lines; still `include_str!`-scans 14 source files as plain text (the
issue's acceptance criterion #1 lists this for removal). After #4388 the S3
table pins are data-driven (`dispatch_tables_match_registry`); the remaining
source scans are the S4/external faces (`external_layer_dispatch_matches_registry`
scans `external_file_builtins.rs` match literals, pipeline/comsub scans, etc.).

## 2. Target boundary (the 1.6.0 ruling, restated)

1. **Real builtins (61): single funnel.** Every static builtin dispatches once
   through `BUILTIN_TABLE` + the S3 funnel with one body per name. The
   re-dispatch faces (`command`, `builtin`) and pipeline/comsub arms consume
   the *same* bodies; no face carries a private semantic replica. The
   `include_str!` text-scan tests retire once every pin they carry is a data
   pin or a typed projection.
2. **External commands (27): single outlet.** Redirect/FD/job-control/PATH
   settlement completes, then exactly one interception point: the
   `ExternalCommandBackend` seam behind `execute_external`. In-process
   emulation and any future WinuxCmd FFI provider are **mutually exclusive
   variants of that seam** — the FFI provider replaces the emulation backend,
   never stacks with it. Codified in an ADR (External Command Backend &
   WinuxCmd FFI Boundary) at the slice that extracts the trait.

## 3. Slice sequence (each independently mergeable, tests green)

| # | Slice | Collapses | Risk |
|---|---|---|---|
| 1 | **Retire the `CmdLateSlot` shim** (this PR): `CMD_LATE_DISPATCH` reuses `LateSlot`; `command_no_alias_late.rs` delegates to the funnel's shared per-name bodies (`execute_shared_late_slot`). Switch count 5 → 4. | 1 enum (23 variants), 23 duplicated bodies | minimal (byte-identical bodies, subset table) |
| 2 | **Table-drive the `builtin` face**: `builtin_direct_command.rs`'s literal `match name` becomes a `HandlerSlot` projection of `BUILTIN_TABLE`; per-name bodies reuse the funnel's shared helpers from slice 1. Switch count 4 → 3. | ~40 duplicated bodies | low (bodies already identical modulo rebuilt `cmd`) |
| 3 | **Merge the `command` primary face onto shared bodies**: extract `execute_shared_primary_slot`; `command_no_alias.rs` keeps only its genuine deltas (upfront disable check, source variant, sudo pre-check, Exit/Logout inner rolls). Switch count 3 → 2. | 41-arm duplicate | medium (2 real body deltas) |
| 4 | **Fold primary+late into one funnel switch** driven by `BUILTIN_TABLE` (Stage-2 ④ Phase 5): single enum over all 61 names, primary/late become table columns; delete `PRIMARY_DISPATCH`/`LATE_DISPATCH`/`CMD_PRIMARY_DISPATCH`/`CMD_LATE_DISPATCH` name lists (the name→slot fact lives once in `BUILTIN_TABLE`). | 2 funnels → 1 | medium |
| 5 | **Retire the `include_str!` scans** (`registry_consistency`): every remaining source-scan pin becomes a data pin (face body tables) or a typed projection; delete the 14 `include_str!` consts. Acceptance criterion #1 done. | ~600 lines of scan tests | medium (test-only) |
| 6 | **De-replica pipeline/comsub builtin arms**: keep IO buffering, route semantics through the shared bodies (Phase: "取消管线/comsub 对真内建的私有语义复刻臂"). | S4 builtin replicas | high (perf contract + IO shapes) |
| 7 | **Extract `ExternalCommandBackend` as a trait + ADR**: `external_file_builtins.rs` out of `impl Executor` into a backend module behind the seam; ADR documents the mutual-exclusion contract with the future WinuxCmd FFI provider (strictly replace, never stack). Acceptance criteria #2/#3 begin. | impl-Executor coupling | high (fd/job-control surfaces) |
| 8 | **Single-outlet sweep**: retire the scattered pipeline/comsub external interception arms (`head/cat/sed/grep/wc/tr/sort/mktemp/basename/dirname`) onto the `execute_external` outlet; `cat`-style 7-entry rows collapse to ≤1 entry. Acceptance criterion #3 done. | external fast paths | high (perf leads; needs per-arm perf re-measure) |

Dependency order: 1 → 2 → 3 are strictly additive dedup (each shrinks the
next slice's surface). 4 needs 1–3. 5 needs 4 (its pins read the final table
shape). 6 and 7 are independent of each other; 8 needs 7.

## 4. Slice 1 (this PR) — precise spec

Problem: `command_no_alias_late.rs` re-declares a 23-variant enum, a 23-row
table, and a 23-arm switch whose bodies duplicate `command_dispatch_late.rs`
verbatim except for three mechanical deltas.

Change, behavior-preserving:
1. `command_registry.rs`: delete `CmdLateSlot`; `CMD_LATE_DISPATCH` becomes
   `&[(&str, LateSlot)]` (same 23 rows, registry `Entry::CmdLate` rows and the
   data pin in `dispatch_tables_match_registry` unchanged);
   `cmd_late_dispatch_slot` returns `Option<LateSlot>`.
2. `command_dispatch_late.rs`: extract the 23 shared arms into
   `execute_shared_late_slot(cmd, word, slot)` (funnel-shaped bodies,
   including the `test`/`[` `is_disabled` checks and the hidden
   `uname/arch/stty` identity-tool arms). The funnel keeps its ten
   late-only arms (`let`, `umask`, `ulimit`, `unset`, `read`, `mapfile`,
   `shift`, `time`, `[[`, `((`), the function-guard arm in its exact
   position between ordinary and hidden slots (rubash#154), and the
   pre-match note gate unchanged.
3. `command_no_alias_late.rs`: matches on `LateSlot` and delegates every
   claimed name to `execute_shared_late_slot`; keeps only the rubash#2397
   `jobs` inner-roll note inline (the funnel does that note in its pre-gate).
   Safety of sharing the `test`/`[` funnel bodies: the `command` face already
   routed a disabled word to `execute_external` in `command_no_alias.rs`
   before the late fallback, so the shared body's `is_disabled` re-check is a
   no-op there.
4. `builtin_table.rs`: `cmd_late_slot()`/`cmd_late_projection()` retype to
   `LateSlot` (test-only projections; the pins compare `(name, slot)` pairs
   and pass unchanged).

Non-goals (deliberately deferred): no behavior change, no arm deletion in the
funnel, no `is_disabled` dedup (the funnel's per-arm re-checks are vestigial
given `execute_prepared_command`'s upfront check — separate slice with its own
pin), no table-shape change (binary-search perf contract intact: same tables,
same lookups, one extra indirect call per `command`-prefixed late dispatch).

Measured delta (this PR): `command_no_alias_late.rs` 86 → 33 lines (the
23-arm replica switch becomes a 3-arm delegation + one note), `CmdLateSlot`
(23 variants) deleted from `command_registry.rs` (2,979 → 2,959),
`CMD_LATE_DISPATCH` retyped to `LateSlot`, `command_dispatch_late.rs`
525 → 586 (the shared body function now owns the 23 bodies once;
`builtin_table.rs` test projections retype). Hand-written dispatch switches:
5 → 4. One consistency pin re-pinned to the new topology
(`fastpath_hash_record_route_is_pinned`: the `command` face contributes zero
`record_fastpath_command_resolution` callers of its own — it re-dispatches
through the shared bodies).

Local gate results: `cargo fmt --check` ok; `scripts/check-rustfmt.py` ok;
`cargo build --locked` ok; `cargo test --lib --locked` 1,579 passed / 0
failed; `--test compat_builtins` 90/0; `--test executor_tests` and
`--test regression` show failure sets byte-identical to pristine `main`
(pre-existing environment sensitivities: `/tmp` mapping, `command -p` PATH
layout, WSL-in-PATH snapshot diffs, win_face fixture path) — zero behavior
deltas attributable to this change; targeted pins issue1369 (`command time`
→ 127), issue3339 (34/34), issue3414 (11/11) green.

## 5. Gates

Per PR: `cargo fmt --check`, `scripts/check-rustfmt.py`, `cargo build
--locked`, `cargo test --lib --locked` (covers `registry_consistency` and
`builtin_table` pins), plus the executor/comsub/pipeline test binaries for
slices that touch them and the Bash-upstream local gate before slices 4/6/8.
