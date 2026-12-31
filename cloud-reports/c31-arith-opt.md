# C31 · Arithmetic expansion and compound arithmetic commands

**Start with arithmetic indices in braced array reads, then indexed compound writes.** In the main run, the computed read cost Rubash 568.065 ms and the `a[k]` update cost 376.010 ms. A follow-up paired run showed why the read is worth investigating. Wrapping the same index in `$((…))` reduced the Rubash median from 557.266 to 199.449 ms without changing the calculation or the array.

## Same-machine timings

**UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) · `/usr/bin/bash`**

Among the 16 main cases, the two largest ratios were **3.231×** for `subscript` and **2.181×** for `name-update`. These also had the largest absolute gaps. The three indexed updates form a cluster. Their dispersion makes the exact order less persuasive than the common cost of writing an element.

Each time is the median wall time of nine fresh processes running 40,000 logical iterations apiece. Parentheses give the median absolute deviation (MAD) in ms. Ratio is median Rubash time divided by median Bash time. Δ is the former minus the latter, calculated before rounding. Positive means Rubash took longer. [All timings in ns and checked outputs](c31-arith-opt/timings.json).

| Script | Loop body or test | Rubash ms (MAD) | Bash ms (MAD) | Ratio | Δ ms |
|---|---|---:|---:|---:|---:|
| [subscript](c31-arith-opt/subscript.sh) | `value=${a[(i * 5 + 3) & 7]}` | 568.065 (43.3) | 175.834 (10.4) | 3.231× | +392.231 |
| [name-update](c31-arith-opt/name-update.sh) | `(( a[k] += i + 1 ))` | 376.010 (29.0) | 172.434 (8.9) | 2.181× | +203.575 |
| [literal-update](c31-arith-opt/literal-update.sh) | `(( a[3] += i + 1 ))` | 362.126 (44.3) | 175.441 (16.5) | 2.064× | +186.685 |
| [update](c31-arith-opt/update.sh) | `(( a[i & 7] += i + 1 ))` | 333.255 (17.4) | 180.205 (11.9) | 1.849× | +153.050 |
| [counter-expr](c31-arith-opt/counter-expr.sh) | `while (( i < n + 0 )) … (( i++ ))` | 145.130 (10.1) | 89.382 (8.7) | 1.624× | +55.749 |
| [flat](c31-arith-opt/flat.sh) | `sum=$(( sum + i ))` | 160.137 (26.4) | 148.976 (11.5) | 1.075× | +11.161 |
| [decimal](c31-arith-opt/decimal.sh) | `(( sum += 45 + 175 + 4031 ))` | 125.730 (6.2) | 121.012 (2.5) | 1.039× | +4.718 |
| [scalar](c31-arith-opt/scalar.sh) | `(( sum += i ))` | 130.246 (12.2) | 126.598 (9.6) | 1.029× | +3.648 |
| [radix](c31-arith-opt/radix.sh) | `(( sum += 2#101101 + 16#af + 64#@_ ))` | 129.456 (9.4) | 129.432 (8.6) | 1.000× | +0.024 |
| [increment](c31-arith-opt/increment.sh) | `(( sum += 3 * ++left + right++ ))` | 168.002 (5.9) | 173.561 (5.7) | 0.968× | -5.558 |
| [comma](c31-arith-opt/comma.sh) | `(( x=i+1, y=x*3, sum+=y ))` | 158.139 (23.8) | 188.088 (7.4) | 0.841× | -29.949 |
| [dot](c31-arith-opt/dot.sh) | `(( sum += a[i & 7] * b[i & 7] ))` | 158.930 (12.0) | 196.409 (6.4) | 0.809× | -37.479 |
| [fixed](c31-arith-opt/fixed.sh) | `value=${a[3]}` | 119.697 (9.6) | 153.294 (12.3) | 0.781× | -33.597 |
| [let](c31-arith-opt/let.sh) | `let 'x=i+1' 'y=x*3' 'sum+=y'` | 197.411 (12.2) | 259.476 (7.6) | 0.761× | -62.065 |
| [ternary](c31-arith-opt/ternary.sh) | `sum=$(( sum + (i & 1 ? (i & 2 ? i+3 : i+1) : (i & 2 ? i+2 : i)) ))` | 164.886 (13.4) | 252.519 (11.5) | 0.653× | -87.633 |
| [counter](c31-arith-opt/counter.sh) | `while (( i < n )) … (( i++ ))` | 7.722 (1.2) | 85.570 (5.2) | 0.090× | -77.848 |

All cases except the two `while` counters share `for (( i=0; i<n; i++ ))`. The measurements include loop control, startup, parsing and one final `printf`. The loop bodies run no external commands. The ternary uses the low two bits of `i` to exercise all four leaves. The `let` and comma cases perform the same three dependent assignments. The two fixed writes use the same slot (`k=3`), while `update` rotates through eight. The increment test weights the two returned values differently and prints both final counters and the sum.

### Control for the computed read

**UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) · `/usr/bin/bash`**

A [follow-up run](c31-arith-opt/index-probe.json) paired the original read with a 17th script, changing only the spelling of the subscript. It used the same iteration count and nine repetitions per shell. The ranking above excludes these samples.

| Script | Loop body or test | Rubash ms (MAD) | Bash ms (MAD) | Ratio | Δ ms |
|---|---|---:|---:|---:|---:|
| [subscript](c31-arith-opt/subscript.sh) | `value=${a[(i * 5 + 3) & 7]}` | 557.266 (16.7) | 170.097 (9.5) | 3.276× | +387.169 |
| [wrapped](c31-arith-opt/wrapped.sh) | `value=${a[$(((i * 5 + 3) & 7))]}` | 199.449 (8.0) | 230.437 (9.4) | 0.866× | -30.987 |

In Rubash the two medians differ by **357.817 ms**. Both scripts printed `40000 17`. Additional runs at lengths 1 through 16 checked every final slot against an independent calculation. The difference includes all changes in dispatch and expansion caused by the syntax. Any proposed patch needs its own before/after measurement.

## Where Rubash spends time

[Profile extracts, collector warnings and diagnostic runs](c31-arith-opt/profiles.txt) come from the timed release binary in separate processes. GNU gprofng 2.44 sampled each workload twice. Values below are percentages in collection order, first with a requested 1 ms interval, then 4 ms. **Self** counts the sampled instruction. **Inclusive** includes observed callees, so these shares overlap.

| Script | Iterations per profile | Clock samples | `for_body` / `for_test` / `for_update` in a separate 40,000-iteration run |
|---|---:|---:|---:|
| `subscript` | 1,000,000 / 800,000 | 3,724 / 2,766 | 550.0 / 20.1 / 47.7 ms |
| `name-update` | 1,500,000 / 1,200,000 | 3,455 / 2,721 | 329.7 / 19.4 / 34.1 ms |

**Sampling limits.** The collector reported that it ignored SIGPROF blocking and that the timer changed to zero. The first and last sample timestamps were within 8 ms of the start and exit in all four runs. Median spacing was about 4 ms at both requested rates. Some stacks stopped before reaching the caller. Use the percentages as approximate attribution, especially for inclusive rows. The timing tables use the uninstrumented wall clock exclusively. The last column in the profile summary uses [Rubash’s phase timers](../src/executor/exec_profile.rs) as a cross-check. The nested timers can double-count time in `total`.

### Computed read · `value=${a[(i * 5 + 3) & 7]}`

| Cost center in `src/executor/` | Share, first / second | Work observed or identified in source |
|---|---:|---|
| [`execute_empty_words_command_inner`](../src/executor/command_prepare/mod.rs#L975) | 42.35% / 41.18% inclusive | Assignment-only command handling, including expansion and diagnostics |
| [`expand_assignment_value_with_raw`](../src/executor/assignment_expansion/mod.rs#L461) | 18.72% / 17.53% inclusive | Tries the restricted right-hand side (RHS) evaluators before general word expansion |
| [`eval_conditional_arith_value_categorized_with_writes_and_state`](../src/executor/arithmetic/mod.rs#L3324) → [`seed_arith_scratch_env`](../src/executor/arithmetic/mod.rs#L3201) | 16.49% / 16.88% inclusive, of which the seed function accounts for 13.24% / 13.12% of all samples | Builds a temporary variable table, probes shell options, copies reachable values and attributes, then compares for writes |
| [`parameter_expansion_error_scanned`](../src/executor/parameter_errors/mod.rs#L920) | 16.08% / 16.02% inclusive | Checks the word for expansion errors |
| [`split_once_outside_subscript_impl`](../src/executor/expand_braced_ops/split.rs#L189), [`skip_matched_pair_end`](../src/executor/arrays/storage.rs#L259), [`skip_diag_dollar_brace`](../src/executor/expand_word/mod.rs#L1745) | 3.54% / 3.69%, 2.66% / 3.00%, 2.07% / 1.66% self, respectively | Scans operators and matched delimiters |

The largest share of self time belonged to an unresolved libc range (13.08% / 12.83%). String-to-string hash table lookups accounted for 6.04% / 6.69% self. Multiple callers share these costs.

[`plain_rhs_operand`](../src/executor/assignment_expansion/fast_rhs.rs#L217) accepts an explicit `$((…))`, decimal or simple name as an index. The bare multiply, add and mask fail those tests. [`eval_indexed_subscript_deferred`](../src/executor/subscript_expansion/mod.rs#L550) also has narrower shortcuts before it captures possible writes. With `RUBASH_DEBUG_ARITH=1`, 100 iterations logged the bare index 100 times and the wrapped index zero times at [the general evaluation point](../src/executor/arithmetic/mod.rs#L5267). That trace fires before compiled-expression lookup, so it cannot count reparses.

### Indexed write · `(( a[k] += i + 1 ))`

| Cost center in `src/executor/` | Share, first / second | Work observed or identified in source |
|---|---:|---|
| [`eval_arithmetic_command_value_with_flags`](../src/executor/arithmetic/mod.rs#L1232) | 57.19% / 57.96% inclusive, 2.63% / 2.61% self | Handles both the loop header and the command. [`execute_arithmetic_command`](../src/executor/arithmetic_aliases.rs#L271) in the body accounts for 44.92% / 45.64% inclusive |
| [`eval_mutable_arith_result`](../src/executor/arithmetic/mod.rs#L5210) → [`parse_assignment_with`](../src/executor/arithmetic/expression.rs#L89) | 33.29% / 33.63% and 31.35% / 31.42% inclusive | The parser also performs evaluation and assignment. The latter function has only 0.69% / 1.03% self |
| [`eval_subscript_index`](../src/executor/arithmetic/value/mod.rs#L350) and [`lvalue_value`](../src/executor/arithmetic/value/mod.rs#L227) | 5.12% / 5.70% and 4.98% / 5.11% inclusive | Evaluate the index and fetch the old value before evaluating the RHS |
| [`assign_lvalue_precaptured`](../src/executor/arithmetic/value/assign.rs#L42) → [`arith_write_element`](../src/executor/arrays/arith_writes.rs#L166) | 11.43% / 11.32% and 8.91% / 9.08% inclusive | Update the rendered representation and log the element change |
| [`sync_arith_writes_to_shell_state`](../src/executor/arithmetic/mod.rs#L459) and [`indexed_array_entries`](../src/executor/arrays/storage.rs#L61) | 16.18% / 16.46% and 6.11% / 5.95% inclusive | Synchronize writes, including periodic compaction of overwritten entries |

The highest self times came from an unresolved libc range (9.15% / 11.28%), `malloc` (6.34% / 6.25%) and `free` (5.90% / 5.33%). The 100-iteration trace logged both the outer assignment and `k` 100 times each. [`expr_admissible_for_compile`](../src/executor/arithmetic/compiled.rs#L161) rejects brackets and [`compile_template`](../src/executor/arithmetic/compiled.rs#L905) rejects writes. The outer expression therefore returns to the parser at [`eval_mutable_arith_result`](../src/executor/arithmetic/mod.rs#L5270). The inner `k` can still use compiled evaluation.

## Ranked optimization targets

These are hypotheses for follow-up work. Priority reflects the measured costs, matched controls and how much behavior the implementation would have to preserve.

1. **Reuse the read-only evaluator for proven pure array indices.** The paired read experiment and the 13% scratch-table share make this the first candidate. Route a parsed, side-effect-free index through [`live_subscript`](../src/executor/arithmetic/pure.rs#L67) and [`pure_arith_value`](../src/executor/arithmetic/pure.rs#L143), then read the current typed element. Cache syntax only. Reject uncertain bindings, pending writes, noncanonical numbers, missing elements, dynamic names and any possible side effect before evaluation. This should avoid the temporary table and much of the general expansion path. Check `subscript`, `wrapped` and `fixed` together.

2. **Compile the restricted indexed compound assignment.** Even `a[3]` took 362.126 ms. The trace logged the literal index on every iteration, and the three write cases all cost substantially more than the 158.930 ms array dot product. Represent an indexed target in the existing expression compiler for plain indexed arrays with a proven decimal or pure index. Recheck attributes, evaluate the index once, capture the old value before the RHS as [`try_parse_assignment`](../src/executor/arithmetic/backend_impl.rs#L205) does, and keep the existing write log. This could eliminate repeated lvalue parsing and nested evaluator setup. Fall back before any mutation if a check fails. Test index side effects, errors, namerefs and negative indices separately.

3. **Reduce redundant array rendering and synchronization.** [`apply_logged`](../src/executor/arrays/arith_writes.rs#L345) periodically reads back a rendered string to fold overwrites. When the typed cell is authoritative, render from it directly. Also check whether `PIPESTATUS` needs refreshing before building a map. [`format_indexed_array_storage`](../src/executor/arrays/storage.rs#L385) had 5.85% / 5.51% inclusive, with [`set_pipestatus`](../src/executor/public_accessors/pipestatus.rs#L17) and [`reconcile_pipestatus_mirror`](../src/executor/arithmetic/mod.rs#L417) together accounting for 82.67% / 80.67% of **that function’s** caller attribution. Preserve sparse indices and the visibility of nested writes.

4. **Share operator scans when general expansion is required.** Diagnostic traversal accounted for roughly 16% inclusive in the read profile. The splitter alone accounted for 3.54% / 3.69% self. [`nested_operator_word_error`](../src/executor/parameter_errors/nested_prescan/mod.rs#L23) probes multiple operators on the same text. Try the existing [`TopLevelOpIndex::new`](../src/executor/expand_braced_ops/split.rs#L73) once per unchanged span. Keep raw and expanded text separate and preserve diagnostic order. Reprofile after target 1 because the opportunities overlap.

**Lower priority.** The Rubash radix and decimal medians differ by less than either MAD. The simple counter is a poor proxy for general evaluation. Rubash recorded 7 commands for `counter` and 80,005 for `counter-expr`. [`counter_parse_arith_compare`](../src/executor/compound_exec/control_flow/mod.rs#L274) excludes `+`, so adding zero disables [counter fast-forwarding](../src/executor/compound_exec/control_flow/arith_loop.rs#L579). Keep both controls when evaluating loop changes.

## Reproduction

The clean source was `305f14c0d43e6380fdd6825da6b3515f0367f0a2` on `main`, Rubash 1.5.10. The build reported `305f14c0d (release)`. It used Rust 1.101.0 (4fe83d837), Cargo 1.101.0, default features, `opt-level=3`, LTO and one codegen unit. This Debian 13 x86-64 VM reported Linux 6.18.64 and Intel Xeon Platinum 8573C. The JSON files include UTC start times and binary SHA-256 digests. The build stamp distinguishes Rubash from the system shell despite its GNU-style banner. These timings make no compatibility claim.

Run from the checkout root. The [Python harness](c31-arith-opt/bench.py) used Python 3.12.14, CPU 4, one excluded full warm-up per shell per case, shuffled case pairs (seed 31) and alternating shell order. It timed `subprocess.run` with `perf_counter_ns`, including process creation, output capture and exit. Each child received only `LC_ALL=C`, `PATH=/usr/bin:/bin` and `HOME=/nonexistent`. A 60-second timeout, nonzero status, stderr or output differing from the Python calculation aborts the run. These checks validate the measured outputs only. CPU affinity did not reserve the core. The harness kept every measured sample.

```sh
cargo build --locked --release --bin rubash
d=cloud-reports/c31-arith-opt
python3 "$d/bench.py" --show "$d/timings.json"
python3 "$d/bench.py" --iterations 40000 --reps 9 --cpu 4 --save target/c31.json
python3 "$d/bench.py" --iterations 40000 --reps 9 --cpu 4 --index-probe --save target/c31-index.json
```

For the profiles, use a fresh experiment directory on each run. The diagnostic variables were set in separate runs without gprofng.

```sh
for spec in subscript:1000000:1 subscript:800000:4 name-update:1500000:1 name-update:1200000:4
do
    name=${spec%%:*}
    rest=${spec#*:}
    n=${rest%:*}
    exp=target/c31-$name-$n.er
    env -i HOME=/nonexistent PATH=/usr/bin:/bin LC_ALL=C taskset -c 4 timeout 120s \
        gprofng collect app -p "${rest#*:}" -F off -a off -o "$exp" \
        "$PWD/target/release/rubash" "$PWD/$d/$name.sh" "$n"
    gprofng display text -header -functions -callers-callees "$exp"
done

for name in subscript wrapped fixed name-update literal-update update counter counter-expr
do
    env -i HOME=/nonexistent PATH=/usr/bin:/bin LC_ALL=C RUBASH_EXEC_PROFILE=1 \
        taskset -c 4 timeout 60s "$PWD/target/release/rubash" "$PWD/$d/$name.sh" 40000
    env -i HOME=/nonexistent PATH=/usr/bin:/bin LC_ALL=C RUBASH_DEBUG_ARITH=1 \
        taskset -c 4 timeout 30s "$PWD/target/release/rubash" "$PWD/$d/$name.sh" 100 2>&1 | sort | uniq -c
done
```
