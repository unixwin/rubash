# C32 · Parameter expansion in rubash

**Start with literal substring offsets.** In the separate 60,000-iteration control run, adding one space to `${var:40:8}` raised the rubash median from 221.89 ms to 408.43 ms for the same eight output bytes. The spaced form took longer in every round. The spaced positive form and the negative slice both miss the parser's simple decimal path.

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)** — same machine, `/usr/bin/bash`. In the main 60,000-iteration run the largest rubash/Bash ratios were prompt expansion (`@P`, 2.07×) and a negative slice (1.86×). In absolute rubash time the indexed-array pair renderers were slowest (`@k`, 512.85 ms and `@K`, 503.89 ms). I profiled all four, plus key enumeration, escape decoding and a plain copy. These are performance observations on this Linux VM. They do not certify GNU Bash compatibility.

## Median wall times for 60,000 iterations

Each row uses nine fresh processes per shell after warm-up. Times include the whole script. Ratios divide unrounded medians, so values above 1 mean rubash took longer. Script names match the [case files](c32-param-opt/cases/) without `.sh`. [Individual samples and final values](c32-param-opt/timings-60k.json) are available in nanoseconds and text.

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

| Script | Expansion | rubash ms | Bash ms | rubash / Bash |
|---|---|---:|---:|---:|
| `prompt` | `${var@P}` | 422.25 | 204.34 | 2.07× |
| `negative` | `${var: -13:8}` | 382.35 | 205.08 | 1.86× |
| `keys` | `${!name[@]}` | 478.16 | 262.53 | 1.82× |
| `pairs-quoted` | `${name[@]@K}` | 503.89 | 291.69 | 1.73× |
| `escapes` | `${var@E}` | 303.42 | 177.99 | 1.70× |
| `pairs-split` | `${name[@]@k}` | 512.85 | 352.47 | 1.46× |
| `attrs` | `${var@a}` | 160.79 | 153.36 | 1.05× |
| `glob-all` | `${var//foo??/X}` | 250.60 | 278.70 | 0.90× |
| `assign` | `${var@A}` | 174.57 | 198.60 | 0.88× |
| `plain` | `${var}` | 136.65 | 158.77 | 0.86× |
| `glob` | `${var/foo??/X}` | 214.33 | 254.64 | 0.84× |
| `suffix-long` | `${var%%:*}` | 166.75 | 202.12 | 0.82× |
| `quote` | `${var@Q}` | 160.31 | 195.96 | 0.82× |
| `class-all` | `${var//[0-9]/X}` | 372.44 | 470.09 | 0.79× |
| `length` | `${#var}` | 112.45 | 148.03 | 0.76× |
| `slice` | `${var:40:8}` | 143.75 | 196.29 | 0.73× |
| `suffix` | `${var%:*}` | 146.06 | 205.11 | 0.71× |
| `at-upper` | `${var@U}` | 162.96 | 232.67 | 0.70× |
| `lower` | `${var,,}` | 172.04 | 248.22 | 0.69× |
| `replace` | `${var/foo/X}` | 155.85 | 226.08 | 0.69× |
| `at-lower` | `${var@L}` | 161.28 | 234.82 | 0.69× |
| `prefix` | `${var#*:}` | 148.88 | 220.24 | 0.68× |
| `replace-all` | `${var//foo/X}` | 165.28 | 246.93 | 0.67× |
| `upper-first` | `${var^}` | 145.49 | 219.51 | 0.66× |
| `lower-first` | `${var,}` | 143.37 | 220.12 | 0.65× |
| `upper` | `${var^^}` | 153.81 | 240.29 | 0.64× |
| `at-cap` | `${var@u}` | 157.93 | 254.06 | 0.62× |
| `prefix-long` | `${var##*:}` | 144.34 | 257.43 | 0.56× |

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)** — the six highest-ratio cases each took longer in rubash in all nine paired rounds. The same six headed the shorter run in a different order. For example, `@E` ranked second there. Treat the group as more reliable than its precise order. At 60,000 iterations the median absolute deviation divided by the median was 11.1% for rubash and 5.9% for Bash on `prompt`, and 8.3% and 11.9% on `negative`. Across all rows the median of that variability measure fell from 7.6% to 5.8% for rubash and from 7.0% to 5.3% for Bash when tripling the loop count. I use the longer run for ranking and leave the runs separate.

<details>
<summary>Initial run at 20,000 iterations per process, nine measured runs per shell</summary>

[Raw samples](c32-param-opt/timings.json)

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

| Script | Expansion | rubash ms | Bash ms | rubash / Bash |
|---|---|---:|---:|---:|
| `prompt` | `${var@P}` | 135.74 | 69.70 | 1.95× |
| `escapes` | `${var@E}` | 110.43 | 59.32 | 1.86× |
| `keys` | `${!name[@]}` | 148.16 | 80.61 | 1.84× |
| `pairs-quoted` | `${name[@]@K}` | 188.56 | 102.78 | 1.83× |
| `pairs-split` | `${name[@]@k}` | 202.60 | 119.41 | 1.70× |
| `negative` | `${var: -13:8}` | 128.81 | 82.86 | 1.55× |
| `attrs` | `${var@a}` | 63.96 | 58.25 | 1.10× |
| `quote` | `${var@Q}` | 58.20 | 58.88 | 0.99× |
| `glob` | `${var/foo??/X}` | 77.43 | 78.51 | 0.99× |
| `glob-all` | `${var//foo??/X}` | 84.85 | 89.01 | 0.95× |
| `plain` | `${var}` | 53.81 | 56.54 | 0.95× |
| `length` | `${#var}` | 47.43 | 51.05 | 0.93× |
| `assign` | `${var@A}` | 65.02 | 71.51 | 0.91× |
| `at-cap` | `${var@u}` | 64.15 | 73.13 | 0.88× |
| `class-all` | `${var//[0-9]/X}` | 131.08 | 164.15 | 0.80× |
| `suffix-long` | `${var%%:*}` | 55.36 | 69.80 | 0.79× |
| `slice` | `${var:40:8}` | 53.54 | 68.68 | 0.78× |
| `lower` | `${var,,}` | 70.40 | 90.73 | 0.78× |
| `suffix` | `${var%:*}` | 54.30 | 70.54 | 0.77× |
| `replace` | `${var/foo/X}` | 59.38 | 77.81 | 0.76× |
| `at-upper` | `${var@U}` | 59.46 | 79.97 | 0.74× |
| `prefix` | `${var#*:}` | 56.84 | 77.22 | 0.74× |
| `upper` | `${var^^}` | 62.77 | 86.02 | 0.73× |
| `upper-first` | `${var^}` | 57.38 | 80.27 | 0.71× |
| `prefix-long` | `${var##*:}` | 59.93 | 86.76 | 0.69× |
| `at-lower` | `${var@L}` | 57.07 | 82.92 | 0.69× |
| `lower-first` | `${var,}` | 53.41 | 78.91 | 0.68× |
| `replace-all` | `${var//foo/X}` | 58.35 | 97.88 | 0.60× |

</details>

## Matched-output checks

This [separate run](c32-param-opt/controls.json) interleaved four original scripts and [three controls](c32-param-opt/controls/) at 60,000 iterations, again with nine measurements per shell. Each group produced identical final bytes. Compare rows within this run. Absolute timings varied between runs even for unchanged scripts.

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

| Script | Expansion | rubash ms | Bash ms | rubash / Bash |
|---|---|---:|---:|---:|
| `negative` | `${var: -13:8}` | 480.34 | 227.70 | 2.11× |
| `escapes` | `${var@E}` | 455.64 | 251.36 | 1.81× |
| `padded` | `${var: 40:8}` | 408.43 | 225.50 | 1.81× |
| `prompt` | `${var@P}` | 466.40 | 277.51 | 1.68× |
| `prompt-literal` | `${var@P}` | 214.80 | 191.56 | 1.12× |
| `escapes-literal` | `${var@E}` | 243.50 | 241.94 | 1.01× |
| `slice` | `${var:40:8}` | 221.89 | 251.06 | 0.88× |

* **Slicing.** In rubash both `padded` and `negative` took longer than `slice` in nine of nine rounds. The negative form took longer than the padded positive form in only five. This points to the path selected by whitespace. The extra cost of the negative sign alone is less clear.
* **Decoding.** The literal controls move decoding into setup and supply the final bytes as input. In rubash the active prompt took 2.17× the literal prompt time and active escapes took 1.87× the literal escape time. Both differences had the same direction in every round. Input length, admission to the simple path and the work requested by the input all change. These ratios cannot predict a speedup.

## Where rubash spends time

[GNU gprofng 2.44 output](c32-param-opt/profiles.txt) includes both function rankings, clock coverage, collector warnings and heap traces for seven scripts. I profiled the timing binary separately with 1,000,000 iterations for clock sampling and 1,000 for heap tracing. Percentages below are shares of whole-process samples. **Inclusive** shares count descendants and overlap. **Self** shares count the sampled function alone. Optimized inlining and incomplete stacks limit attribution.

**Clock caveat.** The collector warned that it ignored blocking of SIGPROF and that the interval changed from 997 µs to zero. [Checking the packets](c32-param-opt/profiles.py) found a median interval of 4.000 ms in every CPU trace. For `prompt`, samples span 0.002–6.606 s of 6.608 s. For `negative`, they span 0.004–6.657 s of 6.670 s. I use approximate sample shares only. The collector's nominal CPU seconds undercount elapsed execution. Heap counts come from allocation events in separate clock-disabled runs, which also logged timer warnings. They include startup and allocator growth and measure neither live memory nor elapsed time.

### Prompt and negative slice

| Source and function | `prompt` | `negative` |
|---|---:|---:|
| Clock samples | 1,644 | 1,627 |
| [`src/executor/command_prepare/mod.rs:975`](../src/executor/command_prepare/mod.rs#L975) `execute_empty_words_command_inner`, inclusive | 39.05% | 44.19% |
| [`src/executor/assignment_expansion/mod.rs:461`](../src/executor/assignment_expansion/mod.rs#L461) `expand_assignment_value_with_raw`, inclusive | 25.67% | 30.12% |
| [`src/executor/assignment_expansion/mod.rs:820`](../src/executor/assignment_expansion/mod.rs#L820) `expand_assignment_value_inner`, inclusive (self) | 15.57% (2.01%) | 19.73% (2.46%) |
| [`src/executor/parameter_words/mod.rs:624`](../src/executor/parameter_words/mod.rs#L624) `expand_braced_parameter_fragment_in_word`, inclusive | 13.50% | 16.90% |
| [`src/executor/parameter_words/mod.rs:730`](../src/executor/parameter_words/mod.rs#L730) `expand_quoted_parameter_word_mut_routed_body`, inclusive (self) | 12.53% (1.58%) | 17.33% (1.72%) |
| libc `malloc` / `free`, self | 4.68% / 4.87% | 4.18% / 4.49% |
| Heap allocation events, whole process | 43,828 | 38,783 |

The largest self entry in each profile is an unresolved libc symbol (`<static>@0x161e67`, 16.42% and 16.59% respectively). It also accounts for 26.36% on `plain`. I leave it unattributed. The plain loop recorded 15,775 heap events and 22.20% inclusive in `execute_empty_words_command_inner`. Loop and assignment work is substantial even for a copy.

**Prompt.** [`expand_embedded_parameters_inner`](../src/executor/embedded_parameters/mod.rs#L272) accounts for 13.81% inclusive across its callers. [`expand_braced_transform_parameter`](../src/executor/expand_braced_patterns.rs#L149) accounts for 8.15%, [`apply_parameter_transform_value`](../src/executor/parameter_transforms/attrs_and_values.rs#L254) for 5.84%, and [`decode_prompt_string`](../src/executor/prompt_expansion.rs#L380) for 4.26% (1.09% self, 4,000 heap events). The transform decodes the newline and then [runs double-quoted expansion](../src/executor/parameter_transforms/attrs_and_values.rs#L290) on the decoded prompt, which contains `${tag}`. The 13.81% includes surrounding expansion work and cannot all be charged to the prompt's second pass.

**Negative slice.** [`parse_parameter_substring_mut`](../src/executor/parameter_core/substring.rs#L523) accounts for 9.22% inclusive and 4,000 heap events. It splits the operands at top-level colons, checks the value and takes the existing [signed literal shortcut](../src/executor/parameter_core.rs#L737) for these numbers. [`quoted_parameter_slice`](../src/executor/parameter_words/mod.rs#L238) accounts for 3.81% and 2,000 heap events. Earlier, [`decimal` and `substring`](../src/parser/braced_word.rs#L85) require unsigned digits. Of the three slice scripts, only the unpadded positive control can use the [direct ASCII slice](../src/executor/assignment_expansion/braced_typed.rs#L209). This matches the spacing experiment.

### Array and escape profiles

| Case | Samples | Heap events | Main rubash costs, inclusive unless marked |
|---|---:|---:|---|
| `pairs-quoted` (`@K`) | 2,229 | 82,130 | `parameter_key_value_transform` 19.74% and 49,000 events, diagnostic scan 12.97%, operator splitting 2.83% self |
| `pairs-split` (`@k`) | 2,289 | 62,126 | `parameter_key_value_transform` 15.73% and 29,000 events, diagnostic scan 13.11%, operator splitting 2.97% self |
| `keys` | 2,013 | 48,126 | Diagnostic scan 15.85%, `expand_braced_special_or_indirect_parameter` 12.22%, `array_indices` 3.92% and 9,000 events, operator splitting 2.73% self |
| `escapes` (`@E`) | 1,405 | 36,788 | `expand_assignment_value_with_raw` 30.53%, `expand_quoted_parameter_word_mut_routed_body` 13.59%, `decode_ansi_c_quoted` 4.41% and 4,000 events |

The array profiles share [`parameter_expansion_error_in_word_context_with_raw_and_defer`](../src/executor/parameter_errors/nested_prescan/word_context.rs#L57) for diagnostics and [`split_once_outside_subscript_impl`](../src/executor/expand_braced_ops/split.rs#L189) for operator splitting. The [indexed pair renderer](../src/executor/parameter_transforms/attrs_and_values.rs#L203) calls [`indexed_array_entries`](../src/executor/arrays/storage.rs#L61), which clones the cached map. Both pair traces attribute 9,000 allocations and 405,000 bytes to `BTreeMap::clone_subtree`. [`format_key_value_transform_part`](../src/executor/parameter_replace/transform_and_quote/mod.rs#L146) accounts for 29,000 allocations with quoting and 9,000 without it. [Key enumeration](../src/executor/expand_braced_special.rs#L272) already uses [`array_indices`](../src/executor/arrays/storage.rs#L110) over the shared cache, but it collects a vector of decimal strings before joining them.

## Ranked optimization targets

Ranked by how directly a measured cost maps to a specific change, then by the number of affected workloads and the risk of changing behavior. These are proposals. The product code is unchanged, so the expected mechanisms below remain untested.

1. **Admit simple spaced and negative scalar offsets to the typed parser.** The matching-output control and the 9.22% substring parser share point to avoidable work before slicing. Extend [`operator` and `substring`](../src/parser/braced_word.rs#L93) to represent a signed literal after whitespace and normalize it with checked indexing for plain ASCII scalars. This should avoid general word expansion and repeated operand scans. Keep `${var:-13}` as a default-value operator. Preserve out-of-range behavior and defer nondecimal arithmetic, side effects, arrays and multibyte text to the existing evaluator.
2. **Borrow indexed pairs and write them into one buffer.** The two slowest rubash workloads both pay for the tree clone and per-element formatting. In [`parameter_key_value_transform`](../src/executor/parameter_transforms/attrs_and_values.rs#L151), iterate [`indexed_array_entries_cached`](../src/executor/arrays/storage.rs#L81) by reference. Append indices, separators and escaped values directly to the result, avoiding the cloned map, temporary strings and final vector join. Keep sparse order, quoting and the separate multi-field behavior of `@k`. Verify the clone disappears from both traces.
3. **Reuse parsed transform information on the general assignment path.** For active `@P` and `@E`, [`typed_parameter`](../src/executor/assignment_expansion/braced_typed.rs#L98) declines the supplied values. [`try_execute_fast_plain_scalar_assignments`](../src/executor/command_prepare/mod.rs#L857) and [`expand_assignment_value_with_raw`](../src/executor/assignment_expansion/mod.rs#L473) both try `typed_rhs`. [`parse_braced_word`](../src/parser/braced_word.rs#L158) alone took 1.95% and 1.92% self respectively. Pass the parsed operator and span through the assignment and general expansion stages to avoid trying the same parse again and [reconstructing a braced word](../src/executor/parameter_words/mod.rs#L646). Recheck live values and options. Preserve [ANSI-C byte handling](../src/lexer/ansi.rs#L140), prompt expansion order and side effects. Caching a rendered prompt would be unsafe.
4. **Share the parsed array reference across diagnostics and expansion.** The diagnostic scan took 12.97–15.85% across the three array cases. Share immutable name, subscript and operator boundaries for the exact parsed list forms. This should reduce repeated splitting and rescanning. Keep nounset, nameref, subscript side effects and error timing in their current execution contexts. For joined indexed keys, stream the decimal indices to the destination with the existing separator rules to address the 9,000 events attributed to `array_indices`. Keep separate fields when the caller needs them.

For a follow-up, rerun the same paired scripts and profiles, checking the intended cost center, elapsed time and output together. Additional checks should cover dynamic prompts, locale-sensitive data and array expansion into separate arguments.

## What the stopwatch covers

* **Build.** From [`305f14c0d`](https://github.com/unixwin/rubash/commit/305f14c0d43e6380fdd6825da6b3515f0367f0a2) on `main`, rubash 1.5.10, rustc 1.101.0 (4fe83d837), Cargo 1.101.0. The release profile uses opt-level 3, LTO and one codegen unit. I enabled debug information for symbolization and used the same executable for timing and profiling. [Recorded runs](c32-param-opt/timings-60k.json) include the version banners, binary SHA-256 digests and checked output values.
* **Host.** Debian 13.7 x86-64, Linux 6.18.64, KVM, Intel Xeon Platinum 8573C. The runner and its children were pinned to logical CPU 3. The VM exposed five CPUs with a cgroup quota of four CPU-seconds per second. No frequency or host-load control.
* **Work.** Each [script](c32-param-opt/cases/) initializes its data once, then runs one `out="${…}"` assignment per arithmetic `for` iteration. It prints the loop counter and the final value once. The plain copy gives a sense of the common cost of running the loop and binding the result. No control time was subtracted.
* **Inputs.** The shared 53-byte ASCII scalar has five colons, three `foo` tokens followed by digit pairs and 12 digits total. The first-character lowercase case starts with a capital. All three slice forms return `0-tU:end`. Quoting and assignment rendering use an apostrophe and shell metacharacters. Escape decoding includes a tab, newline and hex escape. The prompt contains a newline escape and a variable reference. The attribute case reads an integer declaration. Keys and both pair renderings use the same eight-element sparse indexed array, including a value with a space. Scalar assignment joins the results, so these tests do not measure separate argv fields or associative-array ordering.
* **Timing.** Python 3.12.14 measures elapsed wall time with `perf_counter_ns()` around a fresh subprocess, including startup, script parsing, setup, the loop, final output and exit. The only supplied environment entries are `LC_ALL=C` and `PATH=/usr/bin:/bin`. All measured scripts exited successfully with empty stderr and matching counters and final values. The runner checks a single iteration, discards one full warm-up per shell and script, then measures nine rounds. It shuffles workload pairs with seed 32 and reverses the order within each pair every round. Each process has a 60-second timeout. Nonzero status, stderr, an incorrect counter or a differing final result aborts the run.

## Reproduce from the checkout root

Use the same product revision with the [benchmark directory](c32-param-opt/) present. A build on the report branch will stamp the newer documentation commit. Use a fresh output directory for each profiling run. The timing runner needs Python 3.11 or newer. `profiles.py` checks the packet layout from this Linux x86-64 gprofng 2.44 installation.

```sh
set -e
export PATH="$HOME/.cargo/bin:$PATH"
CARGO_PROFILE_RELEASE_DEBUG=1 cargo build --release --locked --bin rubash
target/release/rubash --version
/usr/bin/bash --version
d=cloud-reports/c32-param-opt
out=$(mktemp -d target/c32.XXXXXX)
taskset -c 3 python3 "$d/bench.py" --save "$out/timings.json"
taskset -c 3 python3 "$d/bench.py" --iterations 60000 --save "$out/timings-60k.json"
taskset -c 3 python3 "$d/bench.py" --iterations 60000 --controls --save "$out/controls.json"
for mode in cpu heap; do
    count=1000000
    if [ "$mode" = heap ]; then count=1000; fi
    for name in prompt negative escapes keys pairs-quoted pairs-split plain; do
        taskset -c 3 /usr/bin/bash "$d/profile.sh" "$name" "$count" "$out" "$mode"
    done
done
python3 "$d/profiles.py" "$out" > "$out/profiles.txt"
```

To regenerate a table from committed data without rerunning the workload, use `python3 cloud-reports/c32-param-opt/bench.py --read cloud-reports/c32-param-opt/timings-60k.json`. The other two JSON files use the same format.
