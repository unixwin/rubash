# C35 • Declaration and variable attribute costs in rubash

**First experiment — defer `PIPESTATUS` formatting until export has a line to replace.** The output substitution routine appeared in 12.27% of CPU samples even though neither half of the export cycle printed anything. For recursive locals, investigate saving each name once across the three maps used to restore the outer binding. Adding four local names cost about 123 additional allocations per frame in this workload.

## Same-machine wall times

**UNCALIBRATED comparison with GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)** at `/usr/bin/bash`, Debian package `5.2.37-2+b10`. This is a local performance reference only. The other executable is rubash 1.5.10, build `305f14c0d (release)`. Its own compatibility banner says 5.3.20(1)-release.

Each cell with a time gives the **median ± median absolute deviation in milliseconds** for 27 fresh processes per shell. R/B divides the two unrounded medians. The last column counts paired rounds in which rubash took longer. The ten workloads are sorted by decreasing R/B, followed by two controls.

| Script | Work in one process | rubash ms | GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) ms · UNCALIBRATED | R/B | R slower |
|---|---|---:|---:|---:|---:|
| [local](c35-declare-opt/local.sh) | 800 descents × 12 frames × 4 names in one `local` per frame | 305.991 ± 36.125 | 118.075 ± 18.686 | 2.59× | 27/27 |
| [export](c35-declare-opt/export.sh) | 30,000 pairs of `export item` and `export -n item` | 249.663 ± 27.077 | 108.499 ± 12.001 | 2.30× | 27/27 |
| [typeset](c35-declare-opt/typeset.sh) | 30,000 assignments of `typeset item=$i` | 179.695 ± 18.741 | 80.076 ± 14.533 | 2.24× | 25/27 |
| [nameref](c35-declare-opt/nameref.sh) | 16,000 binds with `-n`, writes through the reference and clears with `+n` | 179.471 ± 28.511 | 91.010 ± 13.922 | 1.97× | 26/27 |
| [upper](c35-declare-opt/upper.sh) | 16,000 pairs of `declare -u item=MiXeD` and `declare +u item` | 126.647 ± 12.612 | 68.394 ± 6.731 | 1.85× | 27/27 |
| [lower](c35-declare-opt/lower.sh) | 16,000 pairs of `declare -l item=MiXeD` and `declare +l item` | 130.531 ± 11.711 | 72.641 ± 11.147 | 1.80× | 27/27 |
| [integer](c35-declare-opt/integer.sh) | 16,000 pairs of `declare -i item=40+2` and `declare +i item` | 127.152 ± 9.790 | 70.857 ± 6.904 | 1.79× | 26/27 |
| [indexed](c35-declare-opt/indexed.sh) | 12,000 × `declare -a`, eight values, last from `$i` | 221.963 ± 23.548 | 162.381 ± 11.933 | 1.37× | 27/27 |
| [assoc](c35-declare-opt/assoc.sh) | 12,000 × `declare -A`, eight keyed values, last from `$i` | 291.217 ± 33.743 | 303.950 ± 44.010 | 0.96× | 15/27 |
| [dump](c35-declare-opt/dump.sh) | 32 full `declare -p` listings with 2,048 seeded exports | 50.786 ± 5.986 | 667.224 ± 64.090 | 0.08× | 0/27 |
| [recurse-control](c35-declare-opt/recurse-control.sh) | Same 9,600 function calls with the `local` line removed | 112.955 ± 12.111 | 57.181 ± 10.246 | 1.98× | 26/27 |
| [loop-control](c35-declare-opt/loop-control.sh) | 30,000 iterations with `:` | 78.155 ± 11.966 | 52.834 ± 8.819 | 1.48× | 24/27 |

**Reading the UNCALIBRATED results for GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu).** Recursive locals (2.59×) and export cycling (2.30×) have both the largest ratios and the largest positive gaps in median wall time. Rubash took longer in all 27 pairs for each. The ordering of nearby ratios is less certain. Export and typeset are close, and the associative array median ratio falls below one even though rubash took longer in 15 pairs. I would treat the associative result as inconclusive.

**The dump depends on the output path.** In a separate [output and syscall check](c35-declare-opt/dump-check.txt) using capture and strace 6.13, both shells emitted 65,536 seeded lines. Rubash emitted 67,136 total lines in 32 writes to inherited `/dev/null`. GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu), **UNCALIBRATED**, emitted 67,104 lines and made 67,104 writes. Rubash batches ordinary lines in [`emit_line` and `write_pending`](../src/builtins/declare/print.rs#L332). The write count supports batching as a contributor. The timing includes the whole listing and cannot isolate variable traversal or predict terminal output performance.

## Where the release spends CPU time

I selected the two highest median ratios among the ten workloads for detailed analysis. Additional profiles cover the recursion control, typeset, associative construction, lowercase conversion and namerefs. The [function profiles](c35-declare-opt/profiles.txt) use the exact timing executable. Percentages below are **inclusive** shares of sampled CPU time unless marked self. A single sample can appear in several rows. Optimized stacks can lose callers, especially in deep recursion, so caller and callee percentages need not nest.

### Recursive locals

Adding the four-name `local` command raised the rubash median by **193.035 ms** relative to the identical recursion without it, about **20.1 µs per frame**. This difference includes expanding the command, dispatching it, saving the outer bindings and unwinding. A separate [allocation count](c35-declare-opt/allocations.json) rose from 471,573 to 1,650,116 allocations, about 123 more per frame. Cumulative requested bytes rose by 62,905,965.

| Sampled rubash function and source | CPU share | What the script exercises |
|---|---:|---|
| [`execute_function_dispatch`](../src/executor/function_calls/dispatch.rs#L5) | 81.12% | Encloses recursive execution. The control also spends 87.66% here, so this total alone says little about the cost of `local`. |
| [`expand_command_words`](../src/executor/command_prepare/mod.rs#L2574) and [`expand_command_word_inner`](../src/executor/command_prepare/mod.rs#L3326) | 28.46%, 15.71% | The declaration mixes a positional parameter with three literals. Expansion also handles the recursive call. The control's `expand_command_words` share is 22.94%. |
| [`bind_plain_operand`](../src/executor/declare_local/plain_bind.rs#L681) | 13.36% | [`execute_local`](../src/executor/declare_local/local_builtin.rs#L4) tries the plain binder first. [`open_plain_local`](../src/executor/declare_local/plain_bind.rs#L803) saves the old value, attributes and typed cell under separately owned keys. The binder writes a mirror and a typed value. |
| [`restore_function_locals`](../src/executor/function_locals.rs#L366) | 7.90% | Popping a frame looks up saved attributes, clones restored text, then removes and reinstalls typed cells in a second loop through [`VariableStore::remove` and `set`](../src/shell/variables.rs#L201). |

### Export and unexport

The 30,000 cycles toggle one existing scalar without changing its value or launching a child. The allocation build recorded **2,281,677 allocations** and **180,176 reallocations** for this process, including loop setup and teardown.

| Sampled rubash function and source | CPU share | What the script exercises |
|---|---:|---|
| [`execute_export`](../src/executor/export_builtin.rs#L72) | 41.00% | [`try_execute_export_plain_scalar`](../src/executor/export_builtin.rs#L10) requires an assignment. Both bare-name forms take the general path. |
| [`dynamic_declaration_view`](../src/executor/dynamic_arrays/views_and_stack.rs#L12) and [`substitute_pipestatus_print_line`](../src/executor/public_accessors/pipestatus/views.rs#L13) | 15.38%, 12.27% | [The caller](../src/executor/export_builtin.rs#L297) invokes the substitution unconditionally. It builds the view before examining the buffer. The [live array arm](../src/executor/dynamic_arrays/views_and_stack.rs#L192) checks flags, formats elements and joins strings. |
| [`route_declare_dirstack_operands`](../src/executor/declare_local/mod.rs#L1111) and [`rewrite_declare_operand_subscripts`](../src/executor/declare_local/mod.rs#L341) | 5.45%, 2.14% | The general path copies operands, including ordinary names. [Integer assignment evaluation](../src/executor/dynamic_arrays/assoc_and_declare/sync_and_declare/declare_args.rs#L181) also clones non-assignments. |
| [`expand_for_word_values_impl`](../src/executor/command_words.rs#L412) and [`set_current_line`](../src/executor/public_accessors/source_and_line.rs#L49) | 14.91%, 6.19% | Loop list construction and command line tracking are material overhead outside the export flag update. |

The largest **self** time entries in both profiles were unnamed libc regions. At offsets `0x161e67` and `0x9fc63` they accounted for 15.30% and 7.18% in local, 13.36% and 11.68% in export. The profiler could not resolve them to individual functions. Named `malloc` and `free` contributed another 4.89% and 4.42% self in local, 5.65% and 5.57% in export. Those are process-wide costs.

## Ranked optimization targets

I ranked these experiments by the measured cost they could address, how directly the source explains that cost, and how narrowly a change could be tested. The mechanisms are hypotheses. No product changes or projected speedups are included.

1. **Defer `PIPESTATUS` rendering on export.** The 12.27% substitution and 15.38% view shares overlap. Move view construction after the existing test for a replaceable line in [`substitute_pipestatus_print_line`](../src/executor/public_accessors/pipestatus/views.rs#L13). An empty buffer should cost only the check. Recount allocations on export and verify `export -p` with live, sparse, scalar and unset `PIPESTATUS`.
2. **Save local bindings once per name.** The 13.36% bind and 7.90% restore shares, plus the extra allocations relative to the recursion control, point to frame setup and teardown. Prototype a single saved record per name holding the prior optional value, attributes and typed cell. Move owned data back on pop where possible. Measure allocations per frame and recheck nested shadowing, inherited locals, exports and special-variable restoration.
3. **Keep unchanged operands borrowed through the export path.** The DIRSTACK and subscript routines take 5.45% and 2.14% of the export profile. Return borrowed slices until an actual rewrite occurs. Use the existing [DIRSTACK operand test](../src/executor/declare_local/mod.rs#L2191) before constructing a replacement list, as [`execute_declare`](../src/executor/declare_local/mod.rs#L1378) does. Preserve ordered errors, nameref resolution and dynamic getter effects.
4. **Reduce repeated expansion of declaration words.** The typeset profile puts 20.61% in `expand_command_words` and 5.33% in [`try_plain_bind`](../src/executor/declare_local/plain_bind.rs#L449). Local also spends 28.46% in expansion. Reuse parser-proven literal portions when building the [expansion node](../src/executor/command_prepare/mod.rs#L2509), evaluating the variable portion anew. Preserve raw words, quoting, assignment context and the general expansion path. Compare with the loop control because [for-list expansion](../src/executor/command_words.rs#L412) alone takes 18.52% in typeset.
5. **Parse attribute changes once when clearing flags.** [`BindFlags::parse`](../src/executor/declare_local/plain_bind.rs#L36) accepts minus flags. The [ordinary name check](../src/executor/declare_local/plain_bind.rs#L99) rejects `+l` or `+n`, so [`execute_declare_command`](../src/executor/declare_local/mod.rs#L2135) continues onto the general path. In lower and nameref respectively, that dispatcher accounts for 29.07% and 20.57%, including 7.73% and 8.00% in [`execute_with_io_named_in_context`](../src/builtins/declare.rs#L252). [`nameref_resolution_ref`](../src/executor/variable_state/mod.rs#L196) itself accounts for 2.13% in nameref. Reuse one parsed option/operand description through [attribute application](../src/builtins/declare/attrs.rs#L39) and [typed synchronization](../src/builtins/declare/typed_sync.rs#L102). Test clearing the reference itself separately from modifying its target. The profiles cover complete cycles and cannot assign the entire cost to clearing.
6. **Share parsed array elements across expansion passes.** The associative case made 2,617,720 allocations. [`expand_compound_positional_at_assignment_impl`](../src/executor/assignment_expansion/compound/mod.rs#L47) and [`expand_tilde_in_compound_assignment`](../src/executor/assignment_expansion/mod.rs#L685) take 21.22% and 18.80% inclusive. Each walks compound text, even on this fixture with no positional list or tilde. Investigate reusing quote-aware element boundaries while preserving key/value rules and expansion order. Check indexed and associative constructions independently.

## Measurement protocol

- Built the product at `305f14c0d43e6380fdd6825da6b3515f0367f0a2` with `cargo build --release --locked --bin rubash`. The workspace release profile uses optimization level 3, LTO and one codegen unit. The compiler was rustc 1.101.0 (4fe83d837, LLVM 23.1.8). Timing used default features.
- This Cloud guest ran Debian 13.7 on Linux 6.18.64 x86-64, reporting an Intel Xeon Platinum 8573C. The Python 3.12.14 parent pinned itself to logical CPU 3 and both shells inherited that affinity. The guest had a four-CPU quota across CPUs 0–4. Affinity does not exclude other guest or host activity.
- [run.py](c35-declare-opt/run.py) starts each noninteractive shell directly on the same script file with stdin at `/dev/null`. The environment consists of `HOME=/nonexistent`, `PATH=/usr/bin:/bin` and `LC_ALL=C`, plus the numbered variables only for the dump. Each shell still supplies its own internal variables. The benchmark bodies use builtins with no external commands.
- Each script/shell pair gets one untimed check per batch. For the dump it verifies 32 copies of each of 2,048 distinct exported name/value lines. Timed dumps inherit stdout at `/dev/null` so the loop pays to format and write without a per-dump redirect or a pipe reader. Other stdout is captured and checked, including the unexported final declaration in `export.sh`. Scripts use `set -e` and final state checks. The driver rejects diagnostics, nonzero exits and timeouts (60 seconds per child).
- After nine rounds showed considerable spread, I added 18 more, continuing the original order. The 27 serial rounds rotate the first case and alternate the first shell within each pair. Python's `perf_counter_ns()` wraps the whole subprocess call, including launch, environment import, parsing, brace expansion, loop, checks and exit. No startup or control time is subtracted. All 648 timed processes passed the checks. All measured samples are retained. See [samples.json](c35-declare-opt/samples.json) for the raw nanoseconds, binary banners and SHA-256 digests.

### Profiling limits and cross-checks

GNU gprofng 2.44 sampled 32 separate launches per profiled workload at a requested 4 ms interval on CPU 3. Profiling and counting ran separately from wall timing. [profile_release.py](c35-declare-opt/profile_release.py) records the packet count and checks the timestamp span of each experiment. The kernel denied the user CPU-clock perf event. gprofng warned that blocking SIGPROF was ignored and reported a timer change from 4,000 µs to zero. Optimized stacks also show missing callers. Treat these shares as directional.

| Profile | Clock samples | Sum of first-to-last sample spans / experiment time | Inclusive shares in launches 1–16 and 17–32 |
|---|---:|---:|---|
| Local | 3,622 | 15.663 / 16.017 s | Word expansion 28.38% and 28.55%, plain bind 13.10% and 13.61%, restore 7.72% and 8.06% |
| Export | 2,568 | 11.370 / 11.665 s | Export 41.32% and 40.72%, dynamic view 15.73% and 15.06%, substitution 12.39% and 12.16% |

The spans and split profiles show sustained sampling with similar leading costs across halves. They cannot rule out sampling bias. [allocations.py](c35-declare-opt/allocations.py) ran each script once on a second release build with the repository's [allocation counter](../src/alloc_counter.rs) and `RUBASH_ALLOC_STATS=stderr`. Counts include startup and script overhead. The counter tracks reallocations separately and includes their new sizes in cumulative bytes.

## Reproduce from the checkout root

The commands use this guest's logical CPU 3 and assume Cargo is on PATH. Choose another allowed CPU if needed. Use fresh experiment directories for each profile run. To verify the archived table without rebuilding, run the first two lines.

```sh
d=cloud-reports/c35-declare-opt
python3 -B "$d/run.py" --summary "$d/samples.json"

cargo build --release --locked --bin rubash
python3 -B "$d/run.py" --cpu 3 --runs 9 > target/c35-first-nine.json
python3 -B "$d/run.py" --cpu 3 --runs 27 --resume target/c35-first-nine.json > target/c35-all.json
python3 -B "$d/check_dump.py"

python3 -B "$d/profile_release.py" --cpu 3 --runs 32 --output target/c35-run-main export local assoc typeset
python3 -B "$d/profile_release.py" --cpu 3 --runs 32 --output target/c35-run-extra recurse-control nameref lower
# In Bash, inspect each half of the local profile. Repeat with export.
gprofng display text -sort i.%totalcpu -limit 100 -functions target/c35-run-main/local-{0..15}.er
gprofng display text -sort i.%totalcpu -limit 100 -functions target/c35-run-main/local-{16..31}.er

cargo build --release --locked --bin rubash --features alloc-counter --target-dir target/c35-alloc
taskset -c 3 python3 -B "$d/allocations.py"
```
