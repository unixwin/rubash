# Independent verification of Rubash #5429

**PASS for the literal-descriptor optimization.** In 20,000 iterations, persistent `exec` fell from **811.956 to 557.620 ms** versus current main (31.3% less time). The scoped swap fell from **413.047 to 300.364 ms** (27.3% less). Head was faster in **all nine rounds** of both workloads against both current main and its own parent. Relative to that parent alone, elapsed time fell 24.7% and 29.8%, respectively. The reduction in allocation calls was specific to literal operations.

**Scope of the verdict.** All 51 native focused tests passed on head in both complete runs. No script or test failure was unique to the patch. The head lacks a subsequent main fix for mixed `exec` redirects with `<>`. Both the parent and head failed two tests introduced with that fix. I tested the three unmodified revisions separately. The exact speedups are specific to this VM.

## What I tested

I fetched the head with `git fetch origin pull/5429/head` and reviewed the [PR description](https://github.com/unixwin/rubash/pull/5429) and full merge-base diff before testing. The description names older builds. I used the refs returned by Git, confirmed with `git ls-remote`, and verified the release build stamp in each separate detached worktree.

| Label | Commit | Purpose |
|---|---|---|
| main | `305f14c0d43e6380fdd6825da6b3515f0367f0a2` | Current `origin/main` at verification |
| base | `ae6bab4bb7b390ee767cba1c9457f844d78c3b97` | Direct parent of the fetched head and merge base |
| head | `f989d07af86244955c9b4294974f8797a6f8b92c` | Fetched `refs/pull/5429/head` |

`git rev-list --left-right --count origin/main...f989d07af` returned 39 and 1. The two PR files are identical on main and base. The base-to-head comparison isolates the patch from the other 39 commits. The diff adds 25 lines each to `src/executor/expand_word/redirect_target.rs` and `tests/compat_redir/redir_fast_lanes.rs`. This is a performance change, so move-purity checks do not apply.

On main, `expand_redirect_target` at line 214 goes through the frame lookup, then `expand_redirect_target_inner` builds a memo key at line 302 and can reach word expansion even for fixed descriptors. On head, `literal_descriptor_operand` at line 7 gates an early return at line 237. It requires the raw and cooked targets to agree and rejects synthesized memo sources. It recognizes `&-` on close kinds and ASCII digits with an optional final `-` after `&` on duplication kinds. It leaves descriptor validation and ordering to the existing executor. The vendored `make_cmd.c:645 make_redirection` and `redir.c:790 do_redirection_internal` also distinguish descriptor operations from word translation.

### Measurement conditions

- Linux 6.18.64, x86-64 KVM, AMD EPYC 9V74, glibc 2.41, Python 3.12.14, rustc 1.101.0 (`4fe83d837`), Cargo 1.101.0. Default features, `cargo build --release --locked --bin rubash`, optimization level 3, LTO, one codegen unit.
- [bench.py](verify-pr5429/bench.py) pinned the Python process and its children to CPU 2. Only `PATH=/usr/bin:/bin`, a shared temporary `HOME` and `LC_ALL=C` were passed. Stdin was `/dev/null`. Every timed invocation and warmup had to exit 0 with empty stdout and stderr.
- One warmup launch per binary and case, then nine rounds rotating main, base and head. Each binary occupied the first slot in three rounds. No compiler, test jobs, profiler or allocation counter ran during these timings. Wall time from `perf_counter_ns` includes process launch, capture and exit. Medians are absolute milliseconds per process. Changes use unrounded medians, `100 × (head / baseline − 1)`. Negative means faster.
- Startup samples each contain 50 launches. Each loop sample starts one script file containing `for ((i=0;i<N;i++)); do`, the body and `done` on separate lines. Whole-loop times include startup and any specialized loop paths. The bare colon is a control. I did not subtract it.

## Release wall time

All [675 timed samples](verify-pr5429/samples.csv) include the raw nanoseconds and launch counts. The last two columns show the change in median elapsed time on head.

### 20,000 iterations

| Shape | Main ms | Base ms | Head ms | vs main | vs base |
|---|---:|---:|---:|---:|---:|
| exec `exec 3>&1 4>&2 3>&- 4>&-` | 811.956 | 740.916 | 557.620 | -31.3% | -24.7% |
| swap `: 3>&1 1>&2 2>&3 3>&-` | 413.047 | 427.784 | 300.364 | -27.3% | -29.8% |
| colon `:` | 4.052 | 4.404 | 4.759 | +17.5% | +8.1% |
| here-doc `: <<'EOF' / x / EOF` | 192.595 | 186.839 | 198.689 | +3.2% | +6.3% |
| here-string `: <<<'x'` | 160.110 | 164.021 | 157.373 | -1.7% | -4.1% |
| null `: >/dev/null` | 248.931 | 254.331 | 230.727 | -7.3% | -9.3% |
| input `exec 5<&0 6<&5 5<&- 6<&-` | 946.596 | 833.563 | 667.631 | -29.5% | -19.9% |
| move-out `exec 5>&1 6>&5- 6>&-` | 489.886 | 490.914 | 358.350 | -26.9% | -27.0% |
| move-in `: 5<&0 6<&5- 6<&-` | 316.839 | 331.546 | 243.530 | -23.1% | -26.5% |
| dup `: 2>&1` | 224.568 | 209.890 | 214.404 | -4.5% | +2.2% |
| word `: 2>&"$fd"` | 279.955 | 307.564 | 265.817 | -5.1% | -13.6% |

Slashes in the here-doc row indicate line breaks. The word case sets `fd=1` once before entering the loop.

### 2,000 iterations

| Shape | Main ms | Base ms | Head ms | vs main | vs base |
|---|---:|---:|---:|---:|---:|
| exec | 78.369 | 68.598 | 66.682 | -14.9% | -2.8% |
| swap | 39.198 | 43.827 | 26.720 | -31.8% | -39.0% |
| colon | 5.269 | 3.990 | 4.051 | -23.1% | +1.5% |
| here-doc | 19.860 | 23.975 | 19.432 | -2.2% | -18.9% |
| here-string | 27.617 | 26.482 | 26.606 | -3.7% | +0.5% |
| null | 31.460 | 29.998 | 41.631 | +32.3% | +38.8% |
| input | 86.804 | 85.323 | 74.280 | -14.4% | -12.9% |
| move-out | 58.018 | 54.625 | 43.115 | -25.7% | -21.1% |
| move-in | 44.759 | 43.840 | 38.272 | -14.5% | -12.7% |
| dup | 25.722 | 29.174 | 24.033 | -6.6% | -17.6% |
| word | 26.888 | 31.072 | 28.504 | +6.0% | -8.3% |

### Startup, per launch

| Shape | Main ms | Base ms | Head ms | vs main | vs base |
|---|---:|---:|---:|---:|---:|
| Empty script | 4.592 | 4.271 | 4.961 | +8.0% | +16.2% |
| `-c true` | 4.595 | 4.779 | 4.346 | -5.4% | -9.1% |
| 100 colon functions, f0 through f99 | 9.418 | 9.029 | 7.651 | -18.8% | -15.3% |

### Control follow-up

The VM showed substantial timing variation. For example, the 20,000-iteration persistent loop on main ranged from 589.5 to 1,039.5 ms, and head ranged from 473.7 to 928.8 ms. The paired wins on both four-operation workloads and the allocation counts support the direction of the effect. For a single duplicate, head beat the parent in just four of nine 20,000-iteration rounds and had a 2.2% higher median. There is no convincing time saving for that shape.

The `/dev/null` control rose 32.3% versus main at 2,000 iterations but fell 7.3% at 20,000. I repeated three controls in a separate [21-round run](verify-pr5429/controls.csv) with the same CPU and rotation. I kept the original results separate.

| Shape | Main ms | Base ms | Head ms | vs main | vs base |
|---|---:|---:|---:|---:|---:|
| colon × 2,000 | 11.931 | 12.668 | 12.518 | +4.9% | -1.2% |
| null × 2,000 | 46.827 | 49.115 | 40.207 | -14.1% | -18.1% |
| word × 2,000 | 39.946 | 43.498 | 48.644 | +21.8% | +11.8% |
| colon × 20,000 | 5.176 | 5.614 | 5.406 | +4.4% | -3.7% |
| null × 20,000 | 225.817 | 228.082 | 229.609 | +1.7% | +0.7% |
| word × 20,000 | 274.925 | 277.234 | 272.610 | -0.8% | -1.7% |

The short null result reversed direction. The short quoted-variable case was slower than main in both batches, but the longer repeat was within 2% of both baselines for both null and variable redirects. Together with unchanged allocation counts, the results do not establish a general speedup or a sustained slowdown for these controls. I draw no startup performance conclusion.

## Allocation evidence

[allocations.py](verify-pr5429/allocations.py) loads [calls.c](verify-pr5429/calls.c) only in separate, untimed processes. It intercepts glibc `malloc`, `calloc` and `realloc` calls. The table shows `(calls at 11,000 − calls at 1,000) / 10,000` rounded to the nearest whole call. The [raw counts](verify-pr5429/allocations.csv) include the tiny fixed difference between loop bounds. The counter measures calls. It does not measure bytes allocated or sample the expansion stack.

| Loop | Main | Base | Head | Fewer calls per iteration |
|---|---:|---:|---:|---:|
| exec | 340 | 340 | 256 | 84 |
| swap | 323 | 323 | 238 | 85 |
| input | 350 | 350 | 266 | 84 |
| move-out | 270 | 270 | 205 | 65 |
| move-in | 215 | 215 | 151 | 64 |
| dup | 123 | 123 | 102 | 21 |
| word | 160 | 160 | 160 | 0 |
| null | 122 | 122 | 122 | 0 |
| here-doc | 105 | 105 | 105 | 0 |
| here-string | 88 | 88 | 88 | 0 |
| colon | 0 | 0 | 0 | 0 |

One literal duplicate saves 21 calls. Four persistent literal operations save 84. A quoted variable referring to the same descriptor saves none. This pattern supports the proposed mechanism independently of wall-clock variation.

## Test counts

The only changed test file, `tests/compat_redir/redir_fast_lanes.rs`, is a module of `compat_redir`. Each cell is **passed / failed**. The first completed run and a second run after all builds finished are shown separately. Module rows are included in the target totals. No tests were ignored, and neither the strace guards nor the C compiler guard reported a skip.

| Scope | Main first | Base first | Head first | Main repeat | Base repeat | Head repeat |
|---|---:|---:|---:|---:|---:|---:|
| Changed file alone | 31 / 1 | 32 / 0 | 33 / 0 | 32 / 0 | 32 / 0 | 33 / 0 |
| Child `procsub_child_wait` | 8 / 0 | 8 / 0 | 8 / 0 | 8 / 0 | 8 / 0 | 8 / 0 |
| **`redir_fast_lanes` including child** | **39 / 1** | **40 / 0** | **41 / 0** | **40 / 0** | **40 / 0** | **41 / 0** |
| `redir_clobber_readwrite` | 9 / 0 | 9 / 0 | 9 / 0 | 9 / 0 | 9 / 0 | 9 / 0 |
| `redir_exec_parked_fd` | 3 / 0 | absent | absent | 3 / 0 | absent | absent |
| **`compat_redir` target** | **51 / 1** | **49 / 0** | **50 / 0** | **52 / 0** | **49 / 0** | **50 / 0** |
| `fd_probe_cost` target | 1 / 0 | 1 / 0 | 1 / 0 | 1 / 0 | 1 / 0 | 1 / 0 |
| **Both targets** | **52 / 1** | **50 / 0** | **51 / 0** | **53 / 0** | **50 / 0** | **51 / 0** |

The only native test failure was `redir_fast_lanes::subshell_cost_does_not_multiply_descriptors_by_table_slots` on main. For 20 subshells the test requires the 240-descriptor case to take less than ten times the 24-descriptor case. It saw 9,267 µs versus 712 µs. Five isolated reruns gave main 4 / 1 (the other miss was 9,113 µs versus 768 µs), base 5 / 0 and head 5 / 0. Builds were active during the first main and base tests. The failure is intermittent on main. Two earlier Cargo invocations on main and base timed out waiting for the build lock before running tests and contributed no counts.

The test `external_child_keeps_descriptor_numbers_under_a_low_limit` invokes the local `/bin/bash` as a child (GNU Bash **5.2.37(1)-release (x86_64-pc-linux-gnu), UNCALIBRATED**). All performance and probe comparisons here use Rubash builds only. I ran focused tests with default features. This report makes no full-suite or GNU compatibility certification.

### Same test sources on each binary

[cross-tests.sh](verify-pr5429/cross-tests.sh) compiled each specified file with `rustc --test`, pointing `CARGO_BIN_EXE_rubash` at each release binary. These are additional runs, excluded from the native counts.

| Fixed source | Main pass / fail | Base pass / fail | Head pass / fail |
|---|---:|---:|---:|
| Head's `redir_fast_lanes.rs` including child | 40 / 1 | 41 / 0 | 41 / 0 |
| Main's `redir_exec_parked_fd.rs` | 3 / 0 | 1 / 2 | 1 / 2 |

The main miss was again the subshell ratio (5,623 µs versus 532 µs). The PR's added test passed on all three. The two newer tests failing on both base and head were `input_before_read_write_stays_open` and `output_before_read_write_stays_open`, both with bad-descriptor errors. `two_read_write_entries_both_stay_open` passed everywhere. The cross-check script returns nonzero if any of these tests fail.

## Observable behavior

[probes.py](verify-pr5429/probes.py) ran LF script files in fresh directories. [probes.json](verify-pr5429/probes.json) preserves stdout, stderr, status and surviving regular files separately per revision, mapping bytes one-to-one through Latin-1. **Head matched its parent on 18/18 cases and current main on 17/18.** The table uses byte escapes. Each row below gives the result observed on **all three** revisions. `""` is empty.

| Probe | stdout | stderr | Exit | Significant observation |
|---|---|---|---:|---|
| PR regression | `moved\nexpanded\nn=1\ninput\n` | `swap\nvariable\n` | 0 | Arithmetic runs once and the new assertion holds on main too |
| Zero-padded `1>&002` | `back\n` | `zero\n` | 0 | The following command regains stdout |
| Quoted `>&'2'` | `""` | `quoted\n` | 0 | Quoted digit routes to stderr |
| Escaped `>&\2` | `""` | `""` | 0 | A file named `\2` contains `escaped\n` |
| Filename `>'&2'` | `""` | `file\n` | 0 | No `&2` file is created |
| Digit prefix `>&2log` | `O\nE\n` | `""` | 0 | `2log` contains both streams in order |
| Dynamic `exec {sink}>&2` | `restored\n` | `dynamic\n` | 0 | Assignment, quoted reuse and close |
| Nested function swap | `B\nC\nD\n` | `A\n` | 0 | Outer routing survives inner dup and restores on return |
| Shared input offset | `first/second\n` | `""` | 0 | `7<&6 0<&7-` consumes one line and fd 6 reads the next |
| Command substitution | `X` | `sub\n` | 0 | `marks` contains exactly one `X` |
| Failure before arithmetic | `rc=1 n=0\n` | `case.sh: line 2: 9: Bad file descriptor\n` | 0 | First failure prevents a later increment |
| Use after `8>&7-` | `kept\n` | `case.sh: line 3: 7: Bad file descriptor\n` | 1 | Destination works and source is closed |
| Binary through scoped move | `end\n` | `A\x00B\xff\n` | 0 | Embedded NUL and high byte survive |

The zero-padded operand, numeric-prefix filename, dynamic descriptor, nested function and shared input offset exercise neighboring cases beyond the PR examples. The two unusual backslash and ampersand filename outcomes are existing behavior. Matching them demonstrates preservation only.

I also ran four scripts from `third_party/bash/tests` at `9c465866b7d849378369ef700cbe2965aa9691e3`, using the respective Rubash binary for `THIS_SH`, a private `TMPDIR` and `redir4.in1` as stdin for `redir4.sub`. All had status 0 and byte-identical output on all three builds. The respective stdout/stderr lengths in bytes were `redir4.sub` 91/90, `redir8.sub` 52/0, `redir9.sub` 203/20 and `redir11.sub` 32/123. The JSON retains the diagnostics.

### The one main-to-head difference

The `parked-fd` probe writes `OLDCONTENT\n` to `old`, runs `exec 3>c3 5<>old`, writes through fd 3, displays `c3` and reads through fd 5. Checking only the exit code would miss the loss of fd 3.

| Build | stdout | stderr | `c3` bytes | Exit |
|---|---|---|---|---:|
| main | `z\nOLDCONTENT\n` | `""` | `z\n` | 0 |
| base | `OLDCONTENT\n` | `case.sh: line 3: echo: write error: Bad file descriptor\n` | `""` | 0 |
| head | `OLDCONTENT\n` | `case.sh: line 3: echo: write error: Bad file descriptor\n` | `""` | 0 |

Main contains `9b8284315` from [#5507](https://github.com/unixwin/rubash/pull/5507), which releases temporary handles before the first bind in a multi-entry `exec` list. That fix is absent from both base and head. The identical parent failure separates this issue from the literal-operand optimization.

## Appendix — initial debug check

Before checking out the head I ran the 2,000-iteration shapes on a freshly rebuilt main debug binary. I repeated them on a freshly built debug head. Both used `cargo build --locked --bin rubash` and `bench.py --short --rounds 5` separately. The release compilers were active and the runs were not interleaved. The debug medians below are included for completeness only. The verdict uses the interleaved release measurements.

| Shape | Main ms | Head ms |
|---|---:|---:|
| exec | 3071.607 | 2479.331 |
| swap | 2582.832 | 2257.374 |
| colon | 19.152 | 10.881 |
| here-doc | 703.579 | 2331.724 |
| here-string | 1711.572 | 1482.976 |
| null | 2124.421 | 1598.114 |
| input | 2469.790 | 2414.308 |
| move-out | 3868.223 | 1769.645 |
| move-in | 1693.324 | 1141.623 |
| dup | 1589.871 | 2033.202 |
| word | 1485.305 | 1492.112 |

## Reproduction

Run from the checkout containing this report with Cargo, Python 3, a C compiler, strace, glibc and the repository's `third_party/bash` submodule available. Use an allowed CPU in place of 2 where needed. The benchmark and probe scripts create their own temporary script files. The cross-check returns 1 for the failures described above. Continue to the measurement commands after reviewing its output.

```sh
v=cloud-reports/verify-pr5429
out="$PWD/target/issue-suites/results/verify-pr5429"
mkdir -p "$out"
w=$(mktemp -d)
git fetch origin pull/5429/head
git fetch origin main
git worktree add --detach "$w/main" 305f14c0d43e6380fdd6825da6b3515f0367f0a2
git worktree add --detach "$w/base" ae6bab4bb7b390ee767cba1c9457f844d78c3b97
git worktree add --detach "$w/head" f989d07af86244955c9b4294974f8797a6f8b92c
for rev in main base head; do
    (
        cd "$w/$rev" &&
        cargo build --release --locked --bin rubash &&
        target/release/rubash --version &&
        timeout 600s cargo test --locked --release --no-fail-fast \
            --test compat_redir --test fd_probe_cost -- --test-threads=1 --nocapture
    )
done
sh "$v/cross-tests.sh" "$w/main" "$w/base" "$w/head"
set -- "main=$w/main/target/release/rubash" "base=$w/base/target/release/rubash" \
       "head=$w/head/target/release/rubash"
python3 -B "$v/probes.py" --tests third_party/bash/tests "$@" >"$out/probes.json"
python3 -B "$v/allocations.py" "$@" >"$out/allocations.csv"
python3 -B "$v/bench.py" --cpu 2 --rounds 9 "$@" >"$out/samples.csv"
python3 -B "$v/bench.py" --rounds 21 --only colon --only null --only word "$@" >"$out/controls.csv"
```

To repeat the native tests, rerun the Cargo test command in each worktree after all builds are complete. For the five isolated checks, use the following in each worktree.

```sh
for i in 1 2 3 4 5; do
    timeout 60s cargo test --release --locked --test compat_redir -- --exact \
        redir_fast_lanes::subshell_cost_does_not_multiply_descriptors_by_table_slots --nocapture
done
```
