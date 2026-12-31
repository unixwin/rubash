# C34 · Rubash `printf` optimization dossier

**Start with time-zone lookup for batched dates.** In the batched `%(…)T` profile, loading zone data accounted for 64.86% of CPU samples. Rubash reopened the same UTC file for every epoch. The profiles also point to argument expansion, output routing and array storage ahead of rewriting numeric conversion or format parsing.

## Same-machine timings

**UNCALIBRATED vs system GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu), `/usr/bin/bash`.** This label applies to the entire table and ranking. The largest ratios were **2.422× for `lines`** and **2.420× for `index8`**. Rubash took longer in all nine paired rounds of each. Treat them as tied in practice given the scatter. The ordering among the array cases is also uncertain.

Each time is the **median ± median absolute deviation**, in milliseconds per script over nine fresh processes per shell. R/B divides the two unrounded medians. Higher means slower Rubash. Rows are ordered by R/B, followed by two controls. Calls count loop iterations, excluding final output checks.

| Case | Format and operands or control | Calls | Rubash ms | Bash ms | R/B |
|---|---|---:|---:|---:|---:|
| `lines` | `'%s\n' "$@"` × 256 | 2,048 | 799.523 ± 58.078 | 330.061 ± 13.263 | 2.422× |
| `index8` | `-v 'a[7]' '%d' "$i"`, 8 cells | 40,000 | 583.937 ± 80.183 | 241.321 ± 29.358 | 2.420× |
| `index256` | Same index, 256 cells | 40,000 | 624.598 ± 23.157 | 282.044 ± 36.990 | 2.215× |
| `assoc` | `-v 'a[key]' '%d' "$i"`, 2 keys | 40,000 | 529.341 ± 43.497 | 251.437 ± 22.073 | 2.105× |
| `dates` | `%(…)T` × 64 epochs, `TZ=UTC` | 1,024 | 519.188 ± 31.673 | 283.405 ± 36.355 | 1.832× |
| `scalar` | `-v out '%d' "$i"` | 40,000 | 308.654 ± 26.345 | 199.698 ± 8.757 | 1.546× |
| `date` | `%(…)T` × 1 epoch, `TZ=UTC` | 40,000 | 515.083 ± 54.945 | 351.282 ± 14.959 | 1.466× |
| `reuse` | `'%s,' "$@"` × 256 | 2,048 | 309.534 ± 9.704 | 246.296 ± 23.065 | 1.257× |
| `negzero` | `'%010d' -123456` | 40,000 | 210.350 ± 36.320 | 167.867 ± 7.834 | 1.253× |
| `zero` | `'%010d' 123456` | 40,000 | 187.127 ± 9.068 | 155.445 ± 3.217 | 1.204× |
| `width` | `'%12.4s' 123456` | 40,000 | 184.842 ± 3.849 | 156.767 ± 5.369 | 1.179× |
| `decimal` | `'%d' 123456` | 40,000 | 202.836 ± 29.377 | 173.258 ± 14.825 | 1.171× |
| `negative` | `'%d' -123456` | 40,000 | 180.661 ± 8.851 | 158.599 ± 6.926 | 1.139× |
| `quote` | `'%q' 'a b*$'` | 40,000 | 197.211 ± 15.654 | 173.225 ± 10.367 | 1.138× |
| `hex` | `'%x' 123456` | 40,000 | 188.020 ± 5.510 | 172.473 ± 14.117 | 1.090× |
| `string` | `'%s' 123456` | 40,000 | 188.294 ± 13.309 | 186.567 ± 27.962 | 1.009× |
| `stars` | `'%*.*s' 12 4 123456` | 40,000 | 193.141 ± 18.763 | 205.473 ± 27.918 | 0.940× |
| `dates-empty` | Same 64 epochs, `TZ=` | 1,024 | 115.537 ± 4.349 | 245.777 ± 4.115 | 0.470× |
| `noop` | `:` with `'%s' 123456` (control) | 40,000 | 95.549 ± 3.752 | 130.757 ± 5.386 | 0.731× |
| `argv` | `:` with `'%s,' "$@"` (control) | 2,048 | 249.076 ± 16.924 | 156.219 ± 10.789 | 1.594× |

The `lines` and `reuse` loops repeat one conversion over `100000..100255` on every call, for 524,288 conversions per process. Date rows use `'%(%Y-%m-%dT%H:%M:%S)T'` with epoch 1700000000 or 64 consecutive seconds starting there. The latter make 65,536 conversions. Each `-v` loop overwrites one destination with its changing counter, starting at zero. Array construction happens once per process. The short loops include substantial interpreter overhead, so small differences between integer forms do not establish conversion costs.

## Where Rubash spends CPU time

The [profile extracts](c34-printf-opt/profiles.txt) come from ten additional full runs of each of five selected cases. Percentages below are shares of all sampled stacks **including callees**. Nested entries overlap. A **site** percentage instead assigns each stack to its innermost frame in `src/`, including time in library calls below it. CPU samples can identify work inside Rubash. They cannot apportion the wall-time gap between shells.

### `lines` · 2,135 stacks

| Cost center | Share | Source and interpretation |
|---|---:|---|
| Command expansion | 39.34% | [`expand_command_words_unflagged`](../src/executor/command_prepare/mod.rs#L2583) collects expanded words and clones metadata per result at lines 2861–2865. [`quoted_positional_at_word_values_with_raw`](../src/executor/command_substitution_values/mod.rs#L796) accounts for 26.32%, including 7.12% in [`positional_window_cloned`](../src/shell/state/snapshot_and_clone.rs#L237). |
| Builtin and output | 41.73% | [`execute_printf`](../src/executor/printf_path_builtins.rs#L4) includes 29.23% under [`write_buffered_builtin_output_chunks`](../src/executor/trap_stack_builtins.rs#L403), 24.82% under [`route_builtin_buffered_output_chunks`](../src/executor/redirection/buffered_output/mod.rs#L194) and 18.41% under [`write_real_stdout_uncaptured`](../src/executor/shell_options/capture_io/mod.rs#L45). The single largest site is the stdout lock and write at line 56 (16.02%). |
| Process substitution check | 9.74% | [`command_needs_process_substitution_materialization`](../src/executor/external_setup.rs#L397) checks each word against the metadata list. The inner search at line 406 alone is a 5.57% site. |
| Rendering within the builtin | 5.71% | [`render_program`](../src/builtins/printf.rs#L1086) repeats the compiled operations. [`with_compiled`](../src/builtins/printf/program.rs#L46) already caches short formats and calls the renderer inside the cache lookup, so its inclusive samples cannot be read as parse time. |

**Matched delimiter test.** Replacing the comma with a newline added 489.989 ms to the Rubash median. In [16-call traces](c34-printf-opt/traces.txt), both wrote 28,676 bytes. Excluding the final four-byte counter write, `lines` made 4,096 writes and `reuse` made 16. In the `reuse` profile (1,009 stacks), output routing through `write_buffered_builtin_output_chunks` represented only 4.16%, while command expansion represented 65.91%. The contrast includes escape handling and command preparation as well as writes. The process-substitution check alone changed from 1.98% of `reuse` samples to 9.74% of `lines` samples, so the full difference cannot be assigned to system calls.

### `index8` · 1,461 stacks

| Cost center | Share | Source and interpretation |
|---|---:|---|
| Builtin and element binding | 35.04% | [`execute_printf`](../src/executor/printf_path_builtins.rs#L40) includes [`try_printf_element`](../src/executor/element_bind.rs#L259) at 28.27% and [`store_plain_element`](../src/executor/element_bind.rs#L146) at 22.31%. Copying all argument strings to replace the subscript at line 47 of `printf_path_builtins.rs` is a 2.87% site. |
| Store internals | 9.45% and 4.65% | [`execute_array_element_assignment`](../src/executor/array_assignment_exec.rs#L305) splits a freshly constructed assignment. [`indexed_segment`](../src/executor/element_bind.rs#L42) separately quotes, serializes and reads back the new cell. Both sit inside the store. |
| Command expansion and arithmetic | 29.50% and 10.34% | [`expand_command_words`](../src/executor/command_prepare/mod.rs#L2574) prepares the command. [`eval_arithmetic_command_value_with_flags`](../src/executor/arithmetic/mod.rs#L1232) also appears across the run. The leading individual sites are [`VariableStore::get`](../src/shell/variables.rs#L190) (4.38%), [`VarTable::attr_of`](../src/shell/var_table/mod.rs#L1487) (3.56%) and [`raw_word_is_fully_single_quoted`](../src/executor/command_prepare/word_shape/quote_and_null.rs#L17) (3.49%). These are whole-script counts. |
| Conversion | 3.22% | [`render_element_value`](../src/builtins/printf.rs#L792) includes [`render`](../src/builtins/printf.rs#L1073) at 2.33%. |

**Matched destination test.** The Rubash median rose by 275.283 ms from `scalar` to `index8` with the same `'%d' "$i"`. This includes target expansion and assignment. Keeping index 7 and growing the array to 256 cells put 37.16% of 1,752 samples in `store_plain_element`, including 16.10% in [`find_segment`](../src/executor/element_bind.rs#L66). Its search checks for duplicate matches across the textual array representation. The 40.662 ms difference between array medians is smaller than the `index8` deviation. The case for addressing the scan rests on the profile.

## Ranked optimization targets

Priority reflects measured work that a specific change could avoid and confidence in the mechanism. All proposals are untested. The observed differences measure changes in workload. Realizing any speedup requires a separate implementation and retest.

1. **Reuse a parsed time zone within one `printf` invocation.** In `dates` (1,699 stacks), [`format_time_value`](../src/builtins/printf/time.rs#L58) resolves [`TimeZoneRule::from_env`](../src/builtins/printf/zone.rs#L47) on each conversion. [`load_tzif`](../src/builtins/printf/zone/tzif.rs#L77) took 64.86% inclusive, with 54.56% at the file read on line 94. [`strftime_subset`](../src/builtins/printf/strftime.rs#L3) took 8.71%. The 16-call traces counted 1,024 UTC opens with `TZ=UTC` and zero with `TZ=`. The latter produced identical bytes for this format and lowered the Rubash median by 403.651 ms. Lazily retain the parsed rule while `TZ` and `TZDIR` are unchanged. Resolve each epoch separately for DST and the special time operands. Recheck the key after possible variable writes such as `%n`. Limiting lifetime to one invocation avoids stale state across commands and would only benefit multi-date calls.
2. **Reduce per-line copying and locking while preserving flush behavior.** [`execute_with_io_and_store`](../src/builtins/printf.rs#L411) splits clean output into lines and blocks. [`OrderedChunkWriter::write`](../src/executor/trap_stack_builtins.rs#L151) copies each chunk (4.03% site in `lines`), then [the output path clones final bytes](../src/executor/trap_stack_builtins.rs#L490) (2.76% site). Carry ranges into one owned buffer and borrow them through routing. For a stable real stdout endpoint, try holding its lock across the chunk loop. Preserve line and block boundaries, merged diagnostics, captures and failure ordering. The trace demonstrates why reducing per-write work matters even with a null sink.
3. **Use one validated array edit for `-v`.** The 22.31% small-array store share and 37.16% large-array share justify addressing the store before integer formatting. Share a typed update primitive with ordinary element assignment to avoid constructing and splitting an assignment string at [`store_plain_element` lines 197–199](../src/executor/element_bind.rs#L197). Reuse the validated replacement range instead of appending then [folding the segment back](../src/executor/element_bind.rs#L215). Keep the typed cell and text mirror synchronized. Retain the checks for attributes, ambiguous storage and `%n` side effects, with no second render on fallback.
4. **Cut repeated work on expanded argument lists.** The `argv` control alone took 249.076 ms in Rubash. The two 256-argument profiles put 39.34% and 65.91% in expansion. In [`expand_quoted_positional_at_segments`](../src/executor/command_substitution_values/segments/body_and_expand.rs#L577), move already owned middle strings into the result instead of cloning them at line 623. Keep quoted empty arguments, affixes, IFS protection and glob semantics intact. For the nested metadata search in `external_setup.rs`, test the process-substitution syntax condition before looking for the matching `word_index`. Preserve sparse metadata indexing. Rerun `argv`, `reuse` and `lines` together to separate shared executor gains from formatting gains.

## Scope and reproduction

**UNCALIBRATED comparison with system GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)** throughout. This comparison is for local performance only. It makes no compatibility claim.

- Source [`305f14c0d`](https://github.com/unixwin/rubash/commit/305f14c0d43e6380fdd6825da6b3515f0367f0a2) from `main`. Rubash 1.5.10 built with rustc 1.101.0 (`4fe83d837`), default features and the repository's release settings (opt-level 3, LTO, one codegen unit). Debug information was enabled for source attribution. The same executable was used for timings and separate profiles. [Raw nanoseconds and SHA-256 hashes](c34-printf-opt/times.json) identify both executables and the script.
- Debian 13.7, Linux 6.18.64 x86-64, Intel Xeon Platinum 8573C under KVM. Parent and children pinned to logical CPU 3. Fresh noninteractive processes, same [script file](c34-printf-opt/workload.sh), only `PATH=/usr/bin:/bin`, `LC_ALL=C`, `TZ=UTC` in the environment except for `dates-empty` (`TZ=`). No external utilities or redirections inside the loops.
- One full-size warmup per shell and workload used captured stdout. All matched the bytes constructed independently by the [harness](c34-printf-opt/bench.py), including a loop-count marker. The store checks cover the final value and, for arrays, size and an untouched cell. Intermediate assignments were unobserved. All warmups and measured runs exited zero with empty stderr.
- Nine rounds with case order shuffled from seed 34. Each pair ran serially, with the order reversed each round per case. Python 3.12.14 timed each child from launch through exit using `perf_counter_ns`, with stdin and stdout on `/dev/null`. This includes startup, script parsing, loop, expansion, builtin dispatch, formatting, writes or stores, and the final checks. The two `:` loops show how expensive argument expansion can be. Their dispatch paths can differ from `printf`, so all reported timings include this overhead.

The [profile driver](c34-printf-opt/profile.py) preloaded a [Linux x86-64 sampler](c34-printf-opt/sample.c) only for separate Rubash runs. It requested a 1 ms `ITIMER_PROF` interval, unwound on `SIGPROF` with libunwind 1.8.1, then used GNU `addr2line` 2.44 with inline frames. The timer is subject to kernel granularity. Counts use the actual samples collected. No records were flagged as lost or truncated. Library frames outside the executable were grouped as external. Sampling can perturb execution, especially around system calls. [Syscall counts](c34-printf-opt/traces.txt) came from [separate short traces](c34-printf-opt/trace.sh) with `strace -f` 6.13.

Run these commands from the checkout root with Cargo on PATH. A rebuild on the report branch will carry a later Git stamp. Only report files changed since the measured revision.

```sh
D=cloud-reports/c34-printf-opt
CARGO_PROFILE_RELEASE_DEBUG=1 cargo build --release --locked --bin rubash
target/release/rubash --version
/usr/bin/bash --version
python3 -B "$D/bench.py" --summary "$D/times.json"    # read the recorded trial
taskset -c 3 python3 -B "$D/bench.py"                  # new trial in target/printf-times.json
taskset -c 3 bash "$D/trace.sh"                        # short, separate syscall counts
for shape in lines index8 index256 dates reuse
do
    taskset -c 3 python3 -B "$D/profile.py" "$shape" --runs 10 > "target/c34-$shape.txt"
done
```
