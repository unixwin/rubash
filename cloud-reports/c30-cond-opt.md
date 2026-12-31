# C30 · Where rubash spends time in `[[ … ]]`

**Start with path lookup on Unix.** In these loops each relative `-ef`, `-ot` or `-nt` performed six `statx` calls. Four of them came from checking the two operands and the working directory during path lookup, before the final two metadata reads. The lookup calls alone appeared in about 30% of samples for all three operators. For in-memory expressions, the next target is the work done for every argument before a chain short-circuits.

## Same-machine timings · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)

Each time is **median wall milliseconds (median absolute deviation)** across nine processes per shell, each doing 40,000 evaluations. **R/B** divides the rubash median by the system median. **Paired** is the median of the nine within-round ratios. A ratio above one means rubash took longer. Each body is inside `[[ ]]` except the single-bracket builtin and the assignment following the regex match. The ellipsis stands for `${trip:=taken}`.

| Case | Loop body | rubash ms | System ms | R/B | Paired |
|---|---|---:|---:|---:|---:|
| same | `$old -ef $link` | 827.00 (189.9) | 149.59 (35.4) | 5.53× | 4.06× |
| older | `$old -ot $new` | 941.90 (93.0) | 224.80 (19.6) | 4.19× | 4.23× |
| or-first | `-z $empty \|\| -z $x \|\| -z $x \|\| -z …` | 341.24 (40.1) | 85.06 (9.0) | 4.01× | 3.87× |
| newer | `$new -nt $old` | 981.00 (178.8) | 258.86 (51.9) | 3.79× | 4.20× |
| and-first | `-n $empty && -n $x && -n $x && -n …` | 270.51 (40.6) | 71.67 (13.3) | 3.77× | 3.77× |
| or-third | `-z $x \|\| -z $x \|\| -z $empty \|\| -z …` | 370.26 (73.2) | 100.34 (8.7) | 3.69× | 3.14× |
| negated | `! -z $x` | 227.72 (38.3) | 67.25 (10.9) | 3.39× | 2.92× |
| mixed | `-n $x && -z $empty \|\| -z $x` | 392.65 (72.8) | 118.62 (29.0) | 3.31× | 3.31× |
| and-third | `-n $x && -n $x && -n $empty && -n …` | 513.55 (42.6) | 160.96 (32.8) | 3.19× | 3.08× |
| quoted | `$x == "$rhs"` | 459.99 (90.7) | 148.53 (21.9) | 3.10× | 3.21× |
| absolute | `$abs_new -nt $abs_old` | 652.55 (83.4) | 301.25 (62.4) | 2.17× | 2.39× |
| glob | `$x == al*-[0-9]??` | 161.96 (16.6) | 78.76 (9.9) | 2.06× | 2.11× |
| empty | `-z $empty` | 151.76 (29.8) | 74.21 (8.6) | 2.05× | 2.23× |
| equal | `$x == $rhs` | 214.57 (43.6) | 113.75 (12.0) | 1.89× | 1.51× |
| bracket | `[ -n "$x" -a -z "$empty" -o -z "$x" ]` | 484.47 (110.9) | 287.57 (64.0) | 1.68× | 1.41× |
| nonempty | `-n $x` | 105.12 (8.2) | 62.42 (6.2) | 1.68× | 1.61× |
| rematch | `$x =~ $re` then `capture=${BASH_REMATCH[2]}` | 693.42 (115.5) | 1,687.47 (130.1) | 0.41× | 0.45× |
| regex | `$x =~ $re` | 553.42 (134.6) | 1,516.25 (305.0) | 0.36× | 0.39× |

The largest R/B ratios belong to **same** and **older**. The largest increases in elapsed time for rubash are **newer** (+722.14 ms) and **older** (+717.09 ms). The paired ranking puts `-ot` and `-nt` ahead of `-ef`. The file tests stand out as a group. Run-to-run variation makes the exact ordering less reliable. [All 324 measured wall times](c30-cond-opt/times.json) are in nanoseconds.

## File-test profiles

I [sampled the stacks](c30-cond-opt/profiles/) of the same release executable in separate invocations with 320,000 evaluations each. The columns show percentages of all sampled stacks for the case. Rows are **inclusive** unless marked leaf. A stack can contribute to several rows. The two `statx` subrows partition that leaf, subject to rounding. Unclassified external code accounted for 12.4% of leaf samples on `-ef` and 10.3% on `-ot`.

| Function or path | `-ef` · 3,801 | `-ot` · 3,152 | `-nt` · 3,749 |
|---|---:|---:|---:|
| [`execute_conditional_command`](../src/executor/conditional.rs#L84) | 79.5% | 80.3% | 80.3% |
| [`conditional_file_binary`](../src/executor/conditional.rs#L1555) | 72.5% | 74.5% | 73.2% |
| [`operand_identity`](../src/builtins/test.rs#L768) for `-ef`, [`modified`](../src/builtins/test.rs#L781) for times | 59.9% | 63.0% | 60.8% |
| [`test_path`](../src/builtins/test.rs#L576) | 39.5% | 38.9% | 38.0% |
| [`shell_path_to_windows_for_lookup`](../src/executor/path/shell_root_map/mod.rs#L590) | 35.8% | 35.4% | 34.7% |
| **`libc::statx` leaf** | **49.2%** | **52.1%** | **50.2%** |
| ↳ via lookup | 30.6% | 30.8% | 29.8% |
| ↳ outside lookup | 18.5% | 21.3% | 20.4% |
| [`expand_conditional_word_inner`](../src/executor/conditional.rs#L734) | 9.8% | 8.6% | 9.6% |

**What causes the extra calls.** `conditional_file_binary` expands both words, checks for descriptor aliases, builds an argument vector and invokes [`test::execute`](../src/builtins/test.rs#L38). [`eval_binary`](../src/builtins/test.rs#L630) dispatches `-ef` to [`same_file`](../src/builtins/test.rs#L1032), which obtains device and inode via [`file_identity`](../src/builtins/test.rs#L1090). Time comparisons use `modified`. Both routes call `test_path` for each regular file.

On this Linux build, `test_path` maps a relative operand and then maps `PWD` to anchor it. Each mapping calls [`executable_candidate`](../src/executor/path/windows_argv/exec_probe.rs#L346), whose `path.is_file()` probes even a directory. On Unix, success returns a copy of the mapped path and failure falls back to that same path. Each operand thus incurs a relative probe, a directory probe and the actual absolute-path read.

[Syscall counts](c30-cond-opt/profiles/file-calls.txt) confirm that explanation. Subtracting a 100-loop trace from a 200-loop trace adds 800 predicates. Each relative case added 1,600 relative, 1,600 directory and 1,600 absolute calls. With absolute operands, `-nt` added 3,200 absolute calls only. The absolute-path profile still saw [796 of 3,340 samples](c30-cond-opt/profiles/absolute.txt) in `statx` under lookup. The two path forms differ in length and expansion cost as well, so their timing difference cannot isolate syscall latency.

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)** made 1,600 `newfstatat` calls per 800 predicates on each of the same four fixtures, two calls per predicate.

## What gets allocated before a branch stops

A separate release build with the repository's [allocation counter](../src/alloc_counter.rs#L1) produced identical totals on two runs. The [saved counters](c30-cond-opt/profiles/allocations.json) contain one copy. For each script, subtract the process-wide `alloc_count` at 1,000 loops from the count at 2,000 and divide by 8,000 additional evaluations. This removes fixed startup costs but retains loop and dispatch work. Reallocations have a separate counter and are excluded here.

| rubash cases | Allocations per evaluation | Difference |
|---|---:|---|
| `empty` and `nonempty` | 5.625 | Standalone unary controls |
| `negated` | 25.625 | +20 over `nonempty` for the same truth value |
| `and-first` and `or-first` | 39.625 | +34 over the unary controls, even with only one term reached |
| `and-third` and `or-third` | 59.625 | +20 over the corresponding first-term stop |
| `equal` and `quoted` | 6.625 and 49.625 | +43 with the right operand quoted |

These differences measure the entire change in execution path. The extra 34 allocations, for instance, include losing the standalone fast path as well as preparing the longer expression.

## Ranked optimization targets

These are hypotheses for follow-up patches. The sample shares overlap, and no speedup has been measured.

1. **Skip executable probing in Unix file-test path resolution.** Target the four lookup probes per relative comparison identified above. Keep the path mapping and logical working directory, but omit the Unix `is_file` check that cannot change the mapped name. Preserve Windows extension selection, descriptor aliases, empty paths, symlinks and fresh metadata reads. Recheck `statx` counts on relative and absolute operands and test mutations between calls. Caching file metadata across evaluations could return stale answers.
2. **Borrow the conditional's raw arguments.** [`execute_conditional_command`](../src/executor/conditional.rs#L144) clones the argument and raw spelling for every nonempty metadata entry before testing a logical branch. [`conditional_arg_raw`](../src/executor/conditional.rs#L63) then searches that list and clones a matching spelling. Even [`or-first`](c30-cond-opt/profiles/or-first.txt), which stops on its first term, spent 11.7% of samples in [`ConditionalArgRawsGuard::drop`](../src/executor/conditional.rs#L54). Pass a borrowed view of the immutable metadata through recursive calls. Keep nested evaluations scoped and preserve quote provenance when the same cooked value occurs twice. Check allocation counts and guard teardown together.
3. **Reuse the plain-scalar resolver for reached leaves.** The [top-level fast path](../src/executor/conditional.rs#L249) recognizes standalone `-z` and `-n`. The [metadata recursion](../src/executor/conditional.rs#L937) instead falls through to [`execute_conditional`](../src/executor/conditional.rs#L353) and [`conditional_string_unary`](../src/executor/conditional.rs#L1390). Expansion occupied 11.5% of `or-first` stacks and 25.2% of [`or-third`](c30-cond-opt/profiles/or-third.txt) stacks. [`conditional_logical_index`](../src/executor/conditional/args.rs#L69) took 2.3% and 2.1%. Try [`cond_fast_plain_word`](../src/executor/conditional.rs#L172) after selecting each leaf, retaining the existing trace, error and process-substitution gates. Let special, unset and complex operands use the full evaluator. Never resolve skipped words. Recheck the marker, negation and error status.
4. **Specialize fully quoted scalar equality.** Quoting just the right side moved the rubash median from 214.57 to 459.99 ms. In [`quoted`](c30-cond-opt/profiles/quoted.txt), [`conditional_rhs_word_is_quoted`](../src/executor/conditional.rs#L1038) occupied 10.1%, [`quote_aware_glob_rhs`](../src/executor/conditional.rs#L1218) 18.8% and [`case_pattern_matches`](../src/executor/conditional/pattern.rs#L1) 11.8%. Retain the result of [`word_quotes_in_raw`](../src/parser/word_quote.rs#L3) on first use to recognize a single fully quoted scalar. For proven plain ASCII with case folding off, compare the expanded literal directly. Fall back for mixed quotes, escape carriers, locale-sensitive matching and trace output. Check literal `*` and `?` in the value.

**Regex priority.** [`rematch`](c30-cond-opt/profiles/rematch.txt) spent 8.5% of samples in [`store_bash_rematch`](../src/executor/conditional.rs#L1610), 5.0% in [`captures`](../src/executor/conditional/regex/mod.rs#L163) and 6.7% in [`compile_conditional_regex`](../src/executor/conditional.rs#L1794), including cache lookup. That method already caches by expanded pattern, byte mode and case flag. This repeated pattern gives little reason to prioritize another compilation cache. Unique patterns remain untested.

## How the cases work

[run.py](c30-cond-opt/run.py) inserts eight copies of each [body](c30-cond-opt/cases/) into [one arithmetic loop](c30-cond-opt/loop.sh.in). Both shells get the same generated file. Unrolling amortizes the loop test and increment. Each invocation includes process startup, parsing, the loop, a final `printf` and shutdown. No overhead was subtracted. The loop runs no external commands.

* `x` and `rhs` both hold `alpha-042`. The value has no glob metacharacters, so the unquoted equality and quoted equality cases have the same result. The glob exercises a star, bracket range and two single-character wildcards. The empty scalar is set to the empty string.
* `and-first` and `and-third` put a false `-n` in position one or three. `or-first` and `or-third` do the same with a true `-z`. The fourth term would assign to `trip` if expanded. The harness requires it to stay unset. `mixed` uses logical operators inside `[[ ]]`. The infix `-a` and `-o` case uses the separate `[` builtin. Its grammar lives in [test/parser.rs](../src/builtins/test/parser.rs#L235). See [parse.y](../third_party/bash/parse.y#L5038) for the `[[ ]]` connectors.
* Both regex cases match `^([a-z]+)-([0-9]+)$` via `$re`. Only `rematch` also assigns `${BASH_REMATCH[2]}` on every match. Its output must include `042`. This adds array expansion and assignment together.
* The harness creates two regular files with mtimes 60 seconds apart and a distinct hard link to the older one before timing. It verifies ordering and inode identity. All file predicates are true. Repeated paths exercise warm filesystem metadata.

Each case gets a short preflight with a failure guard on every predicate. The guard disappears for warm-up, timing and profiling. Each invocation must finish with exit code zero, empty stderr and the expected loop count, final body status, marker and capture. These checks validate these inputs only.

## Reproduction

Measured on Linux 6.18.64 x86-64, Intel Xeon Platinum 8573C, with CPU affinity set to logical CPU 3 on a shared VM. The rubash build used commit `305f14c0d43e6380fdd6825da6b3515f0367f0a2`, rustc 1.101.0 (4fe83d837), locked dependencies and Cargo's repository release settings (optimization level 3, LTO, one codegen unit). The measured `target/release/rubash` identifies itself as GNU bash 5.3.20(1)-release and prints `build: 305f14c0d (release)`. Its SHA-256 was `704c7bb05e00ef447075c8f8b524cdda85f6eecd037aa58a910e1b741a6c367c`. The reference was `/usr/bin/bash` (**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**). These timings apply only to this environment.

For timing, the runner invokes each shell with `--noprofile --norc`, null stdin, captured output and an environment containing only `LC_ALL=C`, `PATH=/usr/bin:/bin` and a fixture-directory `HOME`. It warms each case once per shell, shuffles case order each round with seed 30, runs each pair sequentially and alternates which shell goes first. Python 3.12.14 measures elapsed time with `perf_counter_ns`. All repetitions are retained. Compilation was paused during timing. The timing build used neither profiling nor allocation counters.

From the checkout root, run the following commands. The first summary reads the recorded results. The second summarizes a fresh run.

```sh
export PATH="$HOME/.cargo/bin:$PATH"
b=cloud-reports/c30-cond-opt
python3 -B "$b/run.py" --summary "$b/times.json"
cargo build --release --locked --bin rubash
taskset -c 3 python3 -B "$b/run.py" >target/c30-times.json
python3 -B "$b/run.py" --summary target/c30-times.json

taskset -c 3 python3 -B "$b/file_calls.py"
for c in same older newer absolute or-first or-third quoted rematch; do
    timeout 140 taskset -c 3 python3 -B "$b/sample.py" "$c" --loops 40000
done

cargo build --release --locked --bin rubash --features alloc-counter --target-dir target/c30-alloc
taskset -c 3 python3 -B "$b/run.py" --alloc >target/c30-allocations.json
```

[`sample.py`](c30-cond-opt/sample.py) attaches only to its own child's [`rubash-main` worker](../src/main.rs#L141) using Linux x86-64 `ptrace` and libunwind 1.8.1. It requests stops after randomized 0.5–1.5 ms sleeps and unwinds up to 128 frames. GNU binutils 2.44 resolves the executable and selected libc symbols. Inclusive counts deduplicate recursion per stack. Leaf counts use the interrupted instruction. Nearest counts attribute library work to the innermost recognized rubash function. The text files retain functions at or above 2% inclusive or 0.5% leaf/nearest. Inlining, scheduling and sampling overhead limit attribution. Interpret the percentages as stack frequencies. [`file_calls.py`](c30-cond-opt/file_calls.py) independently uses strace 6.13 with `-f -e trace=%%stat` and counts only fixture and directory paths.
