# C104 · Bash 5.4-devel optional loadable builtins

**Keep the existing loader and leave the default builtin set unchanged.** Revisit
`jobid` and `asort -I` when Bash 5.4 ships. The other probes offer too little
additional functionality to justify packaging new modules now. Rubash owns shell
semantics. Niubash would need packaging and integration tests for any modules it
chooses to distribute.

| Item | Exists today? | Relevance | Cost | Recommendation |
| --- | --- | --- | --- | --- |
| F13 · `jobid` | Partial · job data and `jobs` | Scripts tracking background work | Medium | Defer until 5.4 releases |
| F14 · `rev` | Partial · external WinuxCmd `rev -0` and native `mapfile` | Record processing into arrays | Medium | Skip |
| F15 · `loadassoc` | Partial · `declare -A` and compound assignment | Key/value imports | Small | Skip |
| F16 · `fltexpr` leading dot | No evaluator · `printf` handles decimal input | Floating-point expressions | Large | Skip |
| F17 · `fltexpr` logical operators | Partial · integer arithmetic only | Floating-point predicates | Large alone, small after F16 | Skip |
| F18 · `asort -I` | No `asort` · upstream key sort **UNRUN** | Possible ordered key export | Medium, provisional | Defer until 5.4 releases |

## What the two shells support

This is a source assessment of Rubash `305f14c0d` and Niubash `9432a81c`.
Observations of GNU Bash 5.3.20 and 5.4-devel come from the supplied T73 ledger
(fresh shell per script, `LC_ALL=C`). I did not rerun the probes. The vendored
GNU source in `third_party/bash/` is 5.3.20 at `9c465866`.

**Rubash implements dynamic loading.** In the engine,
`src/executor/getopts_enable.rs:721` (`execute_enable`) calls
`src/builtins/enable.rs:32` (`execute_with_io_in_dir`). It handles `-f`,
`BASH_LOADABLES_PATH` and `-d`. In `src/builtins/dynamic.rs`, `load_builtin`
(310) looks up `NAME_struct` and registers it process-wide. `unload_builtin`
(439) removes it. The platform loaders use Unix `dlopen` or Windows
`LoadLibraryA` (650–715). `src/executor/command_dispatch/helpers/dispatch_and_tempenv.rs:68`
(`execute_dynamic_builtin_command`) invokes loaded entries before static dispatch.
`tests/compat_builtins/enable_dynamic_loading.rs` covers the lifecycle with a
Unix fixture.

**Niubash embeds that engine.** In Niubash, `Cargo.toml:102–107` selects the
sibling Rubash checkout. `crates/niubash-runtime/src/shell.rs` builds a
`Session` (844) and runs scripts through it (`execute_script_inner`, 5155).
I compared the Rubash revision in `scripts/release/rubash-pin.json`
(`ae6bab4b`) with the assessed checkout. The enable handler in
`src/builtins/enable.rs`, dynamic loader, dispatch helper above and both
tables below are identical. Niubash's `build.rs:195` (`export_readline_abi`)
publishes Readline symbols. `scripts/readline-plugin-probes/run.sh:350` exercises
`enable -f` with `rl_probe`. Niubash's separate plugin system sources a
generated shell script (`shell.rs:2839`, `load_generated_plugin_loader`).

**None of the five names is a shipped shell builtin.** I checked Rubash's
`src/executor/builtin_table.rs:436` (`BUILTIN_TABLE`),
`src/executor/command_registry.rs:560` (`COMMAND_REGISTRY`) and
`src/executor/builtin_names.rs:52` (`is_shell_builtin_name`). I searched
`src/`, `crates/`, `assets/`, `scripts/`, `.github/`, `build.rs` and
`Cargo.toml` in both repositories, plus Niubash's `installer/`, for the
five command names, handlers, module exports and packaging. The external
`rev` integration is detailed below. Rubash's `docs/bash-implementation-inventory.md:131,141`
classifies GNU's `asort.c` and `fltexpr.c` as skipped examples.

**Cost assumes a native Rubash implementation of each behavior.** The literal
T73 scripts also require a loadable file. Adding a static builtin alone would
leave their `enable -f` step unsatisfied. Supporting unmodified GNU objects
could be a **large shared project**. `dynamic.rs:201` (`call_captured`) passes
a C word list and returns status and output, with output capture gated to Unix.
It supplies no direct session handle. Rubash exports `strmatch`
(`src/executor/strmatch.rs:49`, `build.rs:36–47`), but I found no corresponding
C exports for GNU job or variable access in Rubash or Niubash's
`scripts/readline-abi-exports.txt`. For example, GNU's
`examples/loadables/asort.c:197,229,234` calls `internal_getopt`,
`find_variable` and `builtin_find_indexed_array`. Its sibling
`fltexpr.c:558` calls `builtin_bind_variable`.
Binary compatibility would require checking those dependencies and testing
module builds, loading, I/O and state changes on each target.

## F13 · `jobid` (`b805bbec`)

**Behavior.** `jobid` can list all jobs (`-a`) and select job numbers (`-j`),
PIDs (`-p`) or process groups (`-g`). The 5.3 load step exited 1 with diagnostics
suppressed. In 5.4, `-aj` listed the single job as `%1`, `-p` matched `$!`
and `-g` printed digits. Pipeline PID selection and the exact group ID remain
unverified.

**Current support and relevance.** Rubash's `crates/jobs/src/table/mod.rs`
stores `JobEntry.id`, `pids` and `pgrp` (54–63) and resolves job specs
(`JobTable::resolve_jobspec`, 315). `src/builtins/jobs.rs:43` parses `jobs`
options. In `src/executor/job_builtins/mod.rs`, `render_background_jobs`
(3160) handles `jobs -p` and `resolve_background_pgrp` (360) supports `jobs -x`.
Scripts managing parallel workers would gain a direct way to request job
identifiers without parsing a status listing. Neither shell provides that
combined interface.

**Medium · Defer until 5.4 releases.** A new query command can read the existing
table. Verify current versus all jobs, multiple pipelines, stopped and completed
jobs, visibility inside command substitution and group semantics with job
control on and off, including Windows. The single-job result leaves the most
important selection rules open.

## F14 · `rev` (`33022368`, `669b32f6`)

**Behavior.** The 5.3 load step exited 1. In 5.4, `rev` reversed characters
within each record, turning `abc` into `cba`. With NUL delimiters (`-0`)
and an indexed destination (`-a a`), the records `ab` and `cd` became
elements `ba` and `dc` in input order.

**Current support and relevance.** Niubash lists external WinuxCmd `rev`
in `assets/winuxcmd/activate-winuxcmd.sh:119` and
`crates/niubash-runtime/src/shell_winuxcmd_paths.rs:304` (`WINUXCMD_PATH_COMMANDS`).
Its `crates/niubash-runtime/tests/fixtures/winuxcmd-help-corpus/rev.help`
documents line and NUL modes. An external process cannot directly assign the
caller's array. Rubash's `src/executor/mapfile_builtin.rs` (`execute_mapfile`,
244–259 and 624–649) reads NUL-delimited records with `-d ''` and stores an
indexed array. It preserves each record's character order.

**Medium · Skip.** A new builtin would combine input handling, reversal and
array assignment. Tests need empty and unterminated records, multibyte locales,
redirected input and invalid destinations. Text-processing scripts can already
combine external reversal with `mapfile` where WinuxCmd is available. The added
convenience of `-a` is limited, and a default builtin would shadow the utility.

## F15 · `loadassoc` (`2f7eb80c`)

**Behavior.** The 5.3 load step exited 1. In 5.4, `loadassoc` took alternating
key/value arguments and set `k` to `v` in the default associative array
`ASSOC`. `-A m` selected another array and `-a` kept `m[i]=j` while adding
`m[w]=z`. The probe printed `v j z`.

**Current support and relevance.** Scripts importing pairs already have
`declare -A` with compound assignment and `+=`. Rubash's
`src/builtins/declare/assign/mod.rs` (`assign_declare_names`, 826–827 and 921)
passes existing or empty storage to `src/builtins/declare/storage/assoc.rs:92`
(`append_assoc_value`), which handles alternating keys and values. The missing
convenience is a command accepting argument pairs with a default destination.

**Small · Skip.** A native command would parse options and bind already-expanded
arguments using existing array operations. Check duplicate and empty keys, odd
argument counts, literal special characters, readonly targets and local scope.
The existing assignment forms cover the demonstrated state changes.

## F16 · `fltexpr` leading decimal point (`fbd078be`)

**Behavior.** Both GNU versions loaded the module. For `fltexpr -p '.5'`,
5.3 reported an expected operand and exited 1. Version 5.4 printed `0.5` and
exited 0. In `third_party/bash/examples/loadables/fltexpr.c`, 5.3's `readtok`
(1439, 1588) requires a digit before calling `fltexpr_strtod`.

**Current support and relevance.** Rubash's `src/builtins/printf/number_scan.rs`
(`scan_float_subject`, 165 and 274–292) accepts digits after a leading decimal
point for formatting. `src/executor/arithmetic/mod.rs:1159`
(`eval_arithmetic_command_value`) evaluates integers. Users calculating
fractional quantities would need a floating-point expression evaluator.
Neither shell supplies `fltexpr`.

**Large · Skip.** The scanner change alone is small. A native module needs
expression evaluation, variables, formatting, diagnostics and truth-based
status (GNU `fltexpr_builtin`, 1681–1724). Test a bare dot, signed fractions,
exponents, locale and zero results. One literal does not justify that evaluator
or a change to core integer arithmetic.

## F17 · `fltexpr` logical AND and OR (`bcac47f0`)

**Behavior.** For `fltexpr -p '1&&1||0'`, 5.3 reported an invalid operator and
exited 1. Version 5.4 printed `1` and exited 0. The 5.3 `fltexpr.c` already
has `explor` and `expland` (858, 886), but `readtok` (1598–1652) lacks the
two-character recognition for these operators.

**Current support and relevance.** Rubash already handles the example's
integer logic in `src/executor/arithmetic/expression.rs:126–159`
(`parse_logical_or_with`, `parse_logical_and_with`) and short-circuits in
`src/executor/arithmetic/backend_impl.rs:128–152` (`eval_logical_or`,
`eval_logical_and`). The additional use case is combining conditions on
fractional values inside a single expression.

**Large alone, small after F16 · Skip.** The demonstrated logic is already
available for integers. If demand warrants a floating-point evaluator, include
both operators in that work and test precedence, fractional truth, zero,
skipped side effects and malformed operators. The single result cannot
establish short-circuit behavior in 5.4.

## F18 · `asort -I` (`81ddb647`) — key sorting UNRUN

**Behavior.** Uppercase `-I` is a proposed key sort. GNU 5.3 loaded `asort`
and rejected the option with status 2. The 5.4 load itself returned 1 with
stderr suppressed. The conditional block never ran. No output order, target
contents or sort status was observed. In `third_party/bash/examples/loadables/asort.c`,
5.3's `asort_builtin` (186–205) accepts `inr`. Lowercase `-i` writes indices
or keys ordered by **value** (`compare`, 43 and `sort_index`, 63–131).

**Current support and relevance.** Rubash enumerates keys for `${!a[@]}` via
`src/executor/expand_braced_special.rs:265` and `assoc_keys` in
`src/executor/assignment_helpers.rs:633`, using Bash hash slots. The `sort`
entry in `src/executor/command_registry.rs:1082–1095` is an external text
command with a limited command-substitution optimization. Neither provides
an array key sort. Ordered exports could help scripts producing deterministic
reports. The failed probe has no default-shell impact.

**Medium, provisional · Defer until 5.4 releases.** A native implementation
would need a new array command, ordering rules and destination writes. First
recheck a working upstream module with several keys whose order conflicts
with value order and inspect both arrays. The original single key cannot
distinguish the two sorts. Confirm locale, option combinations and destination
errors before committing to semantics or cost.
