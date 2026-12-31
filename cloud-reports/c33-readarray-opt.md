# C33 · Optimizing readarray and mapfile without callbacks

**Optimize how rubash stores lines that end in a newline (LF).** In the four release profiles for the worst ratios and longest reads, quoting array elements accounted for 51–59% of rubash CPU samples. Locale lookup alone accounted for 39–44% of samples, mostly inside that quoting work. On the same 10,000-line file, rubash took 28.923 ms with LF retained and 10.078 ms with `-t`. Stripping changes the result, so the optimization goal is to keep the LF and reduce the work needed to represent it.

Tested [rubash 1.5.10 at 305f14c0d](https://github.com/unixwin/rubash/commit/305f14c0d43e6380fdd6825da6b3515f0367f0a2). All workloads omit `-C`. No product code changed.

## Same-machine results

**UNCALIBRATED · GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)** at `/usr/bin/bash` is the system comparator throughout this section. The comparison is specific to this VM and carries no compatibility verdict. The rubash binary's emulated version banner is separate from the system version. [Both banners, binary hashes and individual timings](c33-readarray-opt/times.json) are recorded.

Each cell shows **median wall milliseconds (25th–75th percentile)** over 20 timed invocations per shell. Ratio = rubash median / system Bash median, before rounding. `lfN` contains N newline-terminated records. The other files contain 10,000 records. Every row in this table returned status 0 and produced the expected records.

| Case | Command | Kept | rubash ms | System Bash ms | Ratio |
|---|---|---:|---:|---:|---:|
| `plain1` | `readarray a < lf1000` | 1,000 | 4.0075 (2.73–5.47) | 0.1975 (0.18–0.51) | 20.29× |
| `plain10` | `readarray a < lf10000` | 10,000 | 28.9230 (23.40–37.37) | 3.4790 (2.18–5.34) | 8.31× |
| `plain40` | `readarray a < lf40000` | 40,000 | 134.1445 (102.41–175.11) | 14.7520 (10.91–20.23) | 9.09× |
| `n1` | `readarray -n 1000 a < lf40000` | 1,000 | 3.4720 (2.33–5.83) | 0.1940 (0.17–0.30) | 17.90× |
| `n10` | `readarray -n 10000 a < lf40000` | 10,000 | 35.1090 (21.93–44.18) | 4.6120 (2.94–7.27) | 7.61× |
| `n40` | `readarray -n 40000 a < lf40000` | 40,000 | 129.3320 (100.86–197.27) | 17.1255 (15.31–23.52) | 7.55× |
| `n0` | `readarray -n 0 a < lf10000` | 10,000 | 28.4300 (24.02–34.48) | 3.9595 (2.50–4.91) | 7.18× |
| `colon` | `readarray -d : a < colon` | 10,000 | 11.8225 (8.96–14.61) | 4.9835 (2.19–9.45) | 2.37× |
| `nul` | `readarray -d '' a < nul` | 10,000 | 13.3965 (8.94–18.53) | 3.2330 (2.26–6.59) | 4.14× |
| `skip` | `readarray -s 30000 a < lf40000` | 10,000 | 41.8145 (36.96–49.82) | 9.0905 (7.57–13.35) | 4.60× |
| `strip` | `readarray -t a < lf10000` | 10,000 | 10.0780 (8.47–15.63) | 4.2140 (3.19–7.14) | 2.39× |
| `skipStrip` | `readarray -s 30000 -t a < lf40000` | 10,000 | 20.4245 (18.56–23.18) | 8.3625 (7.41–9.74) | 2.44× |
| `map` | `mapfile a < lf10000` | 10,000 | 34.5745 (27.04–39.20) | 5.4130 (3.54–7.23) | 6.39× |
| `proc` | `mapfile a < <(/usr/bin/cat lf10000)` | 10,000 | 32.4625 (27.72–44.76) | 98.7355 (72.95–122.92) | 0.33× |
| `replace` | `readarray a < lf10000` (pre-filled) | 10,000 | 28.8475 (23.05–35.22) | 1.8755 (1.14–2.71) | 15.38× |
| `origin` | `readarray -O 0 a < lf10000` | 10,000 | 31.8230 (27.04–39.26) | 5.2815 (3.33–7.85) | 6.03× |
| `overwrite` | `readarray -O 0 a < lf10000` (pre-filled) | 10,000 | 30.4545 (26.44–41.16) | 2.5205 (1.40–3.58) | 12.08× |
| `tail` | `readarray a < tail` | 10,000 | 30.9565 (25.42–33.06) | 3.8005 (1.89–6.28) | 8.15× |

**Which cases warranted profiling?** The highest ratios were `plain1` and `n1`. The largest absolute rubash medians and gaps were `plain40` and `n40`. All four were profiled. Treat that order as descriptive. On the pinned virtual CPU, [the two /proc/stat snapshots](c33-readarray-opt/cpu2.stat) showed 5,466 steal ticks out of 7,781 elapsed ticks (70.2%) across the run. Time when the VM was descheduled is included. The interquartile ranges overlap substantially within each pair. Neither the apparent reversal at 40,000 lines nor the difference between the identical file reads via `mapfile` and `readarray` establishes a speed advantage.

**Controls excluded from ranking — UNCALIBRATED · GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)**

| Command | Outcome in both shells | rubash median ms | System Bash median ms | Ratio |
|---|---|---:|---:|---:|
| `:` | Timer bracket, status 0 | 0.0485 | 0.0310 | 1.56× |
| `readarray -N 1000 a < lf40000` | Invalid option, status 2, zero elements | 0.4930 | 0.1215 | 4.06× |

The uppercase probe timed rejection and diagnostic output on all 20 runs per shell. Both emitted `readarray: -N: invalid option`. There is no successful `-N` limit to time here. In [`Executor::execute_mapfile`](../src/executor/mapfile_builtin.rs#L261), lowercase `-n` parses a count. Uppercase `-N` reaches the [unknown option arm](../src/executor/mapfile_builtin.rs#L427) and [`mapfile_invalid_option`](../src/executor/mapfile_helpers/mod.rs#L154). The vendored [`mapfile_builtin` option string in `builtins/mapfile.def:241`](https://github.com/caomengxuan666/bash-source-mirror/blob/9c465866b7d849378369ef700cbe2965aa9691e3/builtins/mapfile.def#L241) also lacks `N`.

**Process substitution — UNCALIBRATED · GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu).** The `proc` row has the lowest ratio. [Whole-process strace counts](c33-readarray-opt/io.tsv) including descendants showed 160,012 system Bash `read` calls versus 14 for rubash on the 160,000-byte stream. The corresponding regular-file counts were 49 and 12. This is consistent with byte-at-a-time pipe consumption on the system side. The rubash `map` and `proc` timing ranges overlap. This result gives little reason to optimize process creation first.

## Where rubash spends CPU time

[GNU gprofng 2.44 excerpts and coverage](c33-readarray-opt/profiles.txt) from the timing binary. Entries are **inclusive percentages of all samples** in each run unless marked self. Caller and callee shares overlap. A dash means the positive-count reader is bypassed.

| Function or metric | `plain1` | `n1` | `plain40` | `n40` |
|---|---:|---:|---:|---:|
| Sampled CPU seconds reported by gprofng | 2.198 | 2.711 | 2.387 | 2.030 |
| `Executor::execute_mapfile` | 78.64% | 77.60% | 89.43% | 91.26% |
| `store_indexed_array` | 61.54% | 58.29% | 73.35% | 71.81% |
| `format_indexed_array_storage` | 60.23% | 56.93% | 70.59% | 69.35% |
| `quote_array_value` | 54.65% | 51.34% | 58.65% | 57.61% |
| `locale_name` | 40.45% | 38.69% | 44.15% | 43.32% |
| `MapfileRecordSource::next_record` | — | 9.75% | — | 9.43% |
| `BTreeMap<i64, String>::insert` | 4.67% | 4.19% | 5.81% | 6.24% |
| Rust Unix `getenv` closure, self | 10.29% | 9.60% | 11.82% | 11.00% |
| `malloc`, self | 8.12% | 7.94% | 8.15% | 9.09% |
| `free`, self | 4.76% | 4.67% | 5.30% | 4.76% |

**Shared cost.** [`src/executor/mapfile_builtin.rs:624–651`](../src/executor/mapfile_builtin.rs#L624) shows how `execute_mapfile` clones the values into a typed array and calls [`store_indexed_array`](../src/executor/arrays/storage.rs#L416) for the string representation. In [`src/executor/arrays/storage.rs:385–414`](../src/executor/arrays/storage.rs#L385), `format_indexed_array_storage` emits each indexed segment and copies the rendered string into a parse-cache key.

**Why LF matters.** At [`push_indexed_segment` line 1014](../src/executor/arrays/storage.rs#L1014), a retained LF fails the [plain-value test](../src/executor/arrays/storage.rs#L1353). [`quote_array_value`](../src/executor/arrays/storage.rs#L1259) calls [`ansic_shouldquote`](../src/executor/arrays/storage.rs#L1417) and then [`ansic_quote_impl`](../src/executor/arrays/storage.rs#L1462). Both decode bytes and call `is_utf8`. In [`src/locale/mod.rs:340–363`](../src/locale/mod.rs#L340), `locale_name` resolves four variables even with `LC_ALL=C`. The sampled stacks descend through [`read_effective_locale_var`](../src/locale/mod.rs#L250), [`active_session_env_var`](../src/executor/session_env/mod.rs#L483) and [`SessionEnvOverlay::var`](../src/executor/session_env/mod.rs#L181) into environment lookups.

**Different input costs.** For `plain1`, [`mapfile_input_for_command`](../src/executor/mapfile_helpers/mod.rs#L196) reads the redirected file through [`read_shell_input_file`](../src/executor/substitution_metadata/mod.rs#L401). [`split_mapfile_input_sliced`](../src/executor/arrays/mapfile.rs#L47) scans for special bytes and copies each segment.

For `n1`, [the bounded loop](../src/executor/mapfile_builtin.rs#L585) uses [`mapfile_record_source`](../src/executor/mapfile_helpers/mod.rs#L898) and [`MapfileRecordSource::next_record`](../src/executor/mapfile_helpers/record_source/mod.rs#L299). [File-only traces](c33-readarray-opt/file-reads.tsv) confirm two 8,192-byte reads and a seek back to byte 16,000. The 40,000-record bounded run made 79 positive reads versus one for the plain run. Both transferred 640,000 bytes. The common storage cost dominates in both profiles.

**Profile limits.** To accumulate samples, the [probe driver](c33-readarray-opt/probes.py) repeated each small command 2,000 times and each large one 60 times. Two additional controls, `strip` and `skipStrip`, ran 600 times each. Profiles include `unset a`, loop control and a count check, with a warm process and cache. The wall timer covers one invocation in a fresh process. gprofng requested a 997 µs period and warned that blocking SIGPROF was ignored and the timer period changed to zero. Every second of every run contained samples. A separate release trace showed the main thread's timer disabled and a worker timer delivering SIGPROF. Sampling may still be biased, so treat these percentages as approximate indicators of where CPU time goes.

## Ranked optimization targets

These experiments are ranked by sampled cost, breadth of impact and evidence from matched controls. The [allocation counts](c33-readarray-opt/alloc.tsv) are five-run medians from the separate `alloc-counter` release. They cover the whole process, including startup and any prefill, with no clocks or result dump. `alloc_count` excludes reallocations. The [syscall counts](c33-readarray-opt/io.tsv) come from one separate strace 6.13 run per case and shell. No projected gain is included in the measurements.

1. **Resolve locale once when rendering an array.** The two ANSI-C quoting functions both reach `locale_name` in the call trees. It takes 38.69–44.15% inclusive across the four profiles. Pass a render-local UTF-8 decision to both walks, or compute it lazily on the first non-ASCII byte. This removes repeated overlay hashing, environment reads and string construction. Keep the decision local so later commands see locale assignments. Check C and UTF-8 locales, including high bytes and literal marker characters.

2. **Write quoted records directly to the destination string.** The 10,000-line plain read allocated 113,716 times versus 23,731 with `-t` and 23,743 keeping a printable colon. The latter two avoid the full quoter for these payloads. [`restore_bare_sentinels`](../src/executor/markers.rs#L1561) and [`dequote_ctlesc_pairs`](../src/executor/arrays/storage.rs#L1241) copy even unchanged text. Both ANSI-C walks build [raw byte vectors](../src/executor/substitution_metadata/mod.rs#L411). Borrow unchanged data, decode once and emit escapes into the existing buffer. A first narrow experiment could reuse the plain-value predicate for the prefix before one final LF and emit the equivalent ANSI-C representation. Keep the full path for other data. This overlaps target 1. Verify byte-for-byte array expansion and `declare -p`.

3. **Bulk-build the dense typed array and avoid duplicate ownership.** With `-t`, `BTreeMap<i64, String>::insert` alone rose to 17.81% inclusive and `malloc` to 15.05% self. [`VariableStore::replace_indexed_array` lines 319–349](../src/shell/variables.rs#L319) inserts each cloned value individually. [`format_indexed_array_values`](../src/executor/arrays/storage.rs#L402) collects the original values into a second map. Try sorted bulk construction, then evaluate sharing the immutable entries with the render cache. Keep the structured count and rendered value synchronized. [Explicit origins](../src/executor/mapfile_builtin.rs#L653) clone prior entries and preserve untouched keys. The pre-filled `overwrite` and `replace` runs allocated 146,885 and 136,854 times respectively, but their wall ranges overlap. Retain sparse and partial-overwrite behavior.

4. **Advance a cursor for positive `-n` limits.** The bounded reader accounted for 9.75% in `n1` and 9.43% in `n40`. The latter allocated 491,555 times versus 451,443 for `plain40`. In [`record_source/puller.rs:80–122`](../src/executor/mapfile_helpers/record_source/puller.rs#L80), `fill` reads chunks and `MapfileRecordPuller::next_record` drains each prefix into a fresh vector, moving the remaining bytes. Then [`finish_mapfile_record`](../src/executor/mapfile_helpers/record_source/puller_callback.rs#L161) builds shell text. Scan borrowed slices and compact at refill. Preserve [`sync_offset`](../src/executor/mapfile_helpers/record_source/puller.rs#L178), unterminated records and the unread suffix on shared descriptors. Verify with a second reader.

5. **Skip unwanted records before allocating them.** `skip` versus `plain10` and `skipStrip` versus `strip` each added 30,033 allocations for 30,000 discarded lines. [`execute_mapfile` lines 608–619](../src/executor/mapfile_builtin.rs#L608) drains after splitting. [`split_mapfile_input`](../src/executor/arrays/mapfile.rs#L3) currently passes zero skip into a helper that already skips before copying ordinary ASCII segments. Pass the requested skip through, applying it exactly once. In the raw-byte branch, count skipped boundaries before conversion. Scanning the prefix remains necessary.

6. **Borrow NUL-delimited slices.** `nul` and `strip` produced the same 10,000 payloads with 33,738 and 23,731 allocations. [`split_mapfile_input_sliced` lines 93–127](../src/executor/arrays/mapfile.rs#L93) copies each segment to a vector before [`bytes_to_shell_text`](../src/executor/substitution_metadata/decode.rs#L114). Pass the slice directly, including the final partial segment. Preserve NUL delimiter removal, embedded-NUL truncation for other delimiters and raw-byte conversion. The time ranges overlap, so the allocation difference is the stronger evidence.

## Reproduce the run

Run these commands at the checkout root with Cargo on `PATH`, Python 3.12, taskset, strace and GNU gprofng available. The first build is the timing and sampling binary. The second uses rubash's existing allocation counter, in a different target directory. The harness writes fixtures, shell scripts and fresh measurements under `target/c33-readarray-opt/`.

```sh
CARGO_PROFILE_RELEASE_DEBUG=line-tables-only cargo build --release --locked --bin rubash
CARGO_TARGET_DIR=target/c33-alloc cargo build --release --locked --features alloc-counter --bin rubash
d=cloud-reports/c33-readarray-opt
grep '^cpu2 ' /proc/stat
taskset -c 2 python3 -B "$d/bench.py"
grep '^cpu2 ' /proc/stat
python3 -B "$d/bench.py" --show "$d/times.json"
taskset -c 2 python3 -B "$d/probes.py" --counts
taskset -c 2 python3 -B "$d/probes.py" --loops 2000 plain1 n1
taskset -c 2 python3 -B "$d/probes.py" --loops 60 plain40 n40
taskset -c 2 python3 -B "$d/probes.py" --loops 600 strip skipStrip
python3 -B "$d/probes.py" --excerpt plain1 n1 plain40 n40 strip skipStrip
```

Use an allowed CPU in place of 2 if needed. The first Python command measures the current checkout. The second prints the committed medians and ratios from [the individual observations](c33-readarray-opt/times.json). Use `bench.py --prepare` to inspect the expanded scripts without running the benchmark.

## Measurement details

* Source [305f14c0d](https://github.com/unixwin/rubash/commit/305f14c0d43e6380fdd6825da6b3515f0367f0a2), rubash 1.5.10. Cargo release defaults with line tables added for sampling, optimization level 3, LTO, one codegen unit, rustc 1.101.0 (4fe83d837). Debian 13.7, Linux 6.18.64 x86-64, virtualized Intel Xeon Platinum 8573C. The driver, shells and producer share CPU 2. No CPU reservation or cache flush.
* Each payload is `row-` followed by an 11-digit, zero-padded index starting at zero. With a one-byte delimiter, each record occupies 16 bytes. The regular files are generated before launch. The tail case removes only the final LF. The process substitution includes producer startup, piping and consumption of the same file. Pre-sized cases first populate and count 10,000 distinct `old-` values via `readarray -t` outside the timer.
* [The harness](c33-readarray-opt/bench.py) runs the same [script template](c33-readarray-opt/timed.sh.in) in a fresh process per observation with only `LC_ALL=C`, `PATH=/usr/bin:/bin` and a local `HOME`. Two warm-up rounds precede 20 recorded rounds. Case order is shuffled with seed 33 and the shell going first alternates by round. Median means the average of the two central observations. Percentiles use linear interpolation over the ordered samples with endpoints at 0% and 100%. All recorded samples are retained.
* The interval between two in-shell `EPOCHREALTIME` expansions includes command dispatch, redirection, reading, binding and clock overhead. It excludes shell startup, fixture creation, prefill, output checks and teardown. Values are subtracted as decimal seconds and saved in microseconds. Times are wall time on a shared VM. The `:` control uses the identical bracket and is never subtracted.
* The first warm-up dumps every element with NUL framing for a byte check against the generated records. The second warm-up and each measured run check the count and first and last elements after the timer. The driver checks command and process status, rejects unexpected stderr and enforces a 30-second process timeout.
