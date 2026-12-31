# PR #5538 verification · Empty job-table listings

**Verdict — PARTIAL.** The [PR head](https://github.com/unixwin/rubash/pull/5538) sped up sustained empty listings and preserved behavior in every case I checked. I could not consistently reproduce the reported short-loop gains against current main.

- **2,000 calls.** Bare `jobs` went from 9.151 to 9.336 ms, `jobs -lr` from 9.300 to 9.234 ms and `jobs -p` from 9.360 to 9.153 ms. Against the PR's own merge base all three medians improved, by 3.7% to 4.4%.
- **20,000 calls.** All eight direct forms had lower wall and CPU medians on the head than on both comparison builds. Wall time fell by 0.55% to 4.82% versus main. The improvement did not extend consistently to redirection, command substitution or the controls.
- **Correctness.** All 33 shell probes matched byte for byte. Both revisions passed the same 43 repository tests and two supplemental probes. A queued-notice regression in the first PR commit is fixed on the fetched head.

## What changed

I read the [PR description](https://github.com/unixwin/rubash/pull/5538) and [diff](https://github.com/unixwin/rubash/pull/5538/files) and checked the full three-dot diff locally after fetching `origin/main` and `pull/5538/head`. The fetched head matched GitHub. The diff adds 36 lines to [`execute_jobs`](https://github.com/unixwin/rubash/blob/15014be0eadcf1f38400f40ca0b140de8f14b909/src/executor/job_builtins/mod.rs#L128-L168). This performance change moves no code and changes no test file or test body. The refactor checks do not apply. There is one existing inline unit test in that source file. I ran it separately because the `jobs` filter misses it.

| Build | Commit | Purpose |
|---|---|---|
| Main | `305f14c0d43e6380fdd6825da6b3515f0367f0a2` | Current remote main at verification |
| Head | `15014be0eadcf1f38400f40ca0b140de8f14b909` | Exact PR head, including the signal-notice guard |
| Base | `ae6bab4bb7b390ee767cba1c9457f844d78c3b97` | Common ancestor, used to isolate this PR in the timings |

Main has 39 commits beyond the base and the PR has two. The job builtin module is identical on main and base, but the complete main and head trees differ in 45 files. I built both comparison points to distinguish the current-main result from the effect of the PR alone.

On main, even an empty listing returns from the idle refresh to check coprocess completions and retirements, look up the builtin, parse options and render an empty list. The new branch accepts zero arguments or only nonempty clusters of `lpnrs` prefixed with `-`. It requires empty child, completion, coprocess, deferred state, retained PID and job collections. It also checks the signal-notice queue, an additional condition beyond the idle refresh. It clears the EOF flag, updates the reap and disposal marks and calls the existing output writer with empty buffers. This last call still has work to do for redirections.

## Release measurements

The PR describes workload shapes without supplying the original scripts. [benchmark.py](verify-pr5538/benchmark.py) generates LF-terminated files using `for i in {1..N}` and checks the last index, exit status, stdout and stderr. The live control launches one sleeper, checks every PID against `$!`, then kills and waits for it. Other workloads require empty streams. The substitution case also checks the final captured string. The first eight rows are the direct idle listings. The last three are controls with a live job, an option terminator and a loop containing only `:`.

- Debian 13, Linux 6.18.64 x86-64, AMD EPYC 9V74 virtual CPU, Rust 1.101.0 and Cargo 1.101.0. Separate clean worktrees built standalone rubash 1.5.10 with locked dependencies, release opt-level 3, LTO and one codegen unit. I checked the build stamps. No system shell was used as a comparison baseline.
- I ran [six preliminary repetitions on main](verify-pr5538/preflight.csv) and the behavior probes before checking out the head. Compilation was still active during the preliminary measurements, so I excluded them from the paired results. I repeated main alongside the other builds once compilation and tests had finished.
- Python 3.12.14 timed fresh processes with `perf_counter_ns` from launch through captured output and exit, including startup, parsing, loop overhead and any child cleanup. Script creation and output checks are outside the timer. The driver and children used logical CPU 2, standard input from `/dev/null`, a temporary HOME, `LC_ALL=C` and `PATH=/usr/bin:/bin`.
- Each build had two warmups per shape, then 60 timed runs per shape. Each round shuffled the shapes with a seeded generator and ran the three binaries back to back for each shape. Each of the six possible build orders occurred ten times per shape. No samples were discarded. The [raw samples](verify-pr5538/timings.csv) are in nanoseconds.

Each time below is the median **wall time in milliseconds for the entire script**. Ratios divide unrounded medians, so values above 1 favor the head. Wins count the rounds where the head finished sooner than the indicated comparison build.

| Loop body | Trips | Main ms | Head ms | Base ms | Main / head | Base / head | Wins vs main | Wins vs base |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `jobs` | 2000 | 9.151 | 9.336 | 9.692 | 0.980× | 1.038× | 32/60 | 38/60 |
| `jobs -lr` | 2000 | 9.300 | 9.234 | 9.643 | 1.007× | 1.044× | 25/60 | 35/60 |
| `jobs -p` | 2000 | 9.360 | 9.153 | 9.572 | 1.023× | 1.046× | 33/60 | 35/60 |
| `jobs -l` | 2000 | 9.796 | 9.384 | 9.686 | 1.044× | 1.032× | 33/60 | 32/60 |
| `jobs -r` | 2000 | 9.538 | 9.412 | 9.638 | 1.013× | 1.024× | 33/60 | 34/60 |
| `jobs -s` | 2000 | 9.175 | 9.138 | 9.280 | 1.004× | 1.016× | 27/60 | 28/60 |
| `jobs -n` | 2000 | 9.476 | 9.342 | 9.780 | 1.014× | 1.047× | 33/60 | 31/60 |
| `jobs -ln -pr -s` | 2000 | 9.971 | 10.079 | 9.978 | 0.989× | 0.990× | 28/60 | 38/60 |
| `jobs >/dev/null` | 2000 | 20.799 | 20.122 | 20.804 | 1.034× | 1.034× | 38/60 | 33/60 |
| `x=$(jobs)` | 500 | 20.320 | 20.395 | 21.009 | 0.996× | 1.030× | 30/60 | 37/60 |
| `jobs -rp` | 200 | 6.641 | 6.927 | 6.625 | 0.959× | 0.956× | 22/60 | 29/60 |
| `jobs --` | 2000 | 9.310 | 9.284 | 9.248 | 1.003× | 0.996× | 29/60 | 23/60 |
| `:` | 2000 | 5.461 | 5.541 | 5.559 | 0.986× | 1.003× | 29/60 | 32/60 |

In the first eight rows the head had lower medians on six shapes versus main and seven versus the base. Across those rows it won 244 of 480 paired runs against main and 271 against the base. For bare `jobs`, the head was 2.0% slower by median versus main even though it won 32 individual pairs. Those statistics can disagree when run times vary. The middle half of bare-listing times spanned 8.628–10.228 ms on main and 8.411–10.274 ms on the head (inclusive quartiles). The live control was 4.3% slower by median versus main, with an intact PID check in every run.

### Longer loops

Because the short runs varied substantially, I increased each loop count tenfold and repeated all 13 shapes. This second run used the same builds, affinity and checks, two warmups and 24 measured rounds per build with each order appearing four times. I also measured child CPU time as the per-launch increase in user plus system time from `getrusage(RUSAGE_CHILDREN)`. This includes CPU charged to reaped children and excludes time spent waiting for a CPU. It does not isolate the builtin from other shell work. All columns below are absolute medians in **milliseconds** except trips and paired win counts. Here the wins compare CPU time. [Long-run data](verify-pr5538/long.csv) includes both clocks.

| Loop body | Trips | Main wall | Head wall | Base wall | Main CPU | Head CPU | Base CPU | CPU wins vs main | CPU wins vs base |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `jobs` | 20000 | 63.885 | 62.398 | 64.467 | 63.441 | 61.154 | 63.978 | 18/24 | 20/24 |
| `jobs -lr` | 20000 | 66.560 | 64.918 | 67.533 | 65.871 | 64.475 | 66.677 | 14/24 | 17/24 |
| `jobs -p` | 20000 | 67.821 | 64.553 | 68.476 | 67.449 | 64.116 | 67.928 | 17/24 | 20/24 |
| `jobs -l` | 20000 | 65.768 | 62.759 | 67.020 | 64.514 | 62.320 | 66.618 | 17/24 | 22/24 |
| `jobs -r` | 20000 | 65.348 | 63.954 | 65.418 | 64.883 | 63.040 | 64.995 | 15/24 | 18/24 |
| `jobs -s` | 20000 | 63.727 | 62.636 | 65.985 | 63.281 | 62.192 | 65.555 | 14/24 | 17/24 |
| `jobs -n` | 20000 | 64.990 | 63.843 | 66.538 | 64.538 | 63.411 | 66.007 | 19/24 | 17/24 |
| `jobs -ln -pr -s` | 20000 | 68.683 | 68.307 | 69.539 | 68.276 | 67.879 | 69.107 | 16/24 | 17/24 |
| `jobs >/dev/null` | 20000 | 164.361 | 170.434 | 174.027 | 163.263 | 169.015 | 172.993 | 12/24 | 15/24 |
| `x=$(jobs)` | 5000 | 174.551 | 173.280 | 170.245 | 174.165 | 171.552 | 169.429 | 16/24 | 14/24 |
| `jobs -rp` | 2000 | 20.886 | 21.170 | 21.476 | 15.979 | 16.348 | 16.377 | 7/24 | 16/24 |
| `jobs --` | 20000 | 64.880 | 67.638 | 65.839 | 64.181 | 67.246 | 65.413 | 6/24 | 9/24 |
| `:` | 20000 | 28.007 | 28.524 | 28.038 | 27.195 | 28.151 | 27.657 | 8/24 | 11/24 |

The longer direct listings favored the head in 131 of 192 paired wall measurements against main and 147 of 192 against the base. CPU wins were 130 and 148 respectively. For bare `jobs` the main-to-head wall median fell from 63.885 to 62.398 ms, and CPU from 63.441 to 61.154 ms. This supports a small reduction in work per call.

There are limits to the result. With `>/dev/null`, wall time rose 3.7% versus main but fell 2.1% versus the base. The long `jobs --` control, which fails the flag check and uses the original path, was 4.3% slower versus main and 2.7% slower versus the base. The `:` control also slowed by 1.8% against main. These runs cannot separate a small extra check on the fallback path from build and machine variability. The fallback warrants separate tracking.

## What the shortcut skips

I used [internal.sh](verify-pr5538/internal.sh) to append [two private unit probes](verify-pr5538/internal.rs) to exported snapshots, leaving all benchmark and repository test trees clean. These are separate, unoptimized, single-threaded test builds with rubash's `alloc-counter` feature. [Internal probe output](verify-pr5538/internal.txt) includes the negative control.

| Check | Main | Head |
|---|---|---|
| Eight direct listing forms and `jobs --`, each over 2,000 warmed calls | 0 allocations, 0 reallocations, 0 bytes each | Same |
| Counter control, 2,000 calls to `jobs -x :` | 28,000 allocations, 0 reallocations, 632,000 bytes | Same |
| Seed EOF and change generation, line, wait and disposal counts | EOF cleared, reap mark (41, 7, 13), disposal mark 17 | Same |
| One pending notice, empty job table, bare `jobs`, `-p` or `-n` | 1 → 0 | 1 → 0 |
| Same setup with `-r` or `-s` | 1 → 1 | 1 → 1 |
| Supplemental tests passed / failed | 2 / 0 | 2 / 0 |

The counter brackets direct `execute_jobs` calls with a prebuilt command, an initialized executor and no redirections. It supports the zero-allocation claim for this scope. **Main already recorded zero**, so the experiment shows no allocation reduction. It does not measure allocations for full script execution or redirected writes.

The notice probe queues a silent background SIGTERM record without sending an OS signal. On the PR's [first commit](https://github.com/unixwin/rubash/commit/825805fc66aa0f9ae68688267b37c805bf1dbcc7) the same test failed at bare `jobs` with one notice still queued (1 test passed, 1 failed). The [last commit](https://github.com/unixwin/rubash/commit/15014be0eadcf1f38400f40ca0b140de8f14b909) adds just the queue check. It restores the distinction between ordinary listings that drain notices and state filters that leave them pending. This would be a useful permanent regression test.

## Observable behavior

[probes.py](verify-pr5538/probes.py) ran 33 shell files three times per revision in fresh directories. All three runs on both release builds agreed on the exit code, stdout bytes, stderr bytes and the presence and bytes of the file named `out`. The paired debug runs also agreed. [observations.csv](verify-pr5538/observations.csv) records every release result as Python byte literals without trimming or normalizing either stream. `None` means the file did not exist.

The table uses **exit / stdout bytes / stderr bytes**. The last column describes both builds. The live probe compares the PID inside the shell before printing `found`, so no PID replacement is needed. The first row covers eight individual files, one per form.

| Case | Main | Head | Observation |
|---|---|---|---|
| Bare, `-l`, `-p`, `-r`, `-s`, `-n`, `-lr`, `-ln -pr -s` | 0 / 0 / 0 | 0 / 0 / 0 | All eight returned silently |
| `jobs -lz` | 2 / 0 / 109 | 2 / 0 / 109 | Invalid option and usage |
| `jobs %99` | 1 / 0 / 40 | 1 / 0 / 40 | No such job |
| `jobs -x echo ok` | 0 / 3 / 0 | 0 / 3 / 0 | `ok\n` |
| `jobs --` | 0 / 0 / 0 | 0 / 0 / 0 | Empty listing |
| `jobs >/dev/null` | 0 / 0 / 0 | 0 / 0 / 0 | Silent discard |
| `jobs -rp` with a live job | 0 / 6 / 0 | 0 / 6 / 0 | `found\n` |
| `jobs -lp` after waiting for `true &` | 0 / 0 / 0 | 0 / 0 / 0 | No stale row |

### Additional cases beyond the PR description

| Case | Main | Head | Observation |
|---|---|---|---|
| Repeated flags via `builtin jobs "$@"` | 0 / 0 / 0 | 0 / 0 / 0 | Expanded `-nn -pl -sr` |
| Function named `jobs`, then `command` and `builtin` | 0 / 7 / 0 | 0 / 7 / 0 | `shadow\n` once |
| `set -e` and `false \|\| jobs -ns` | 0 / 10 / 0 | 0 / 10 / 0 | `continued\n` |
| `jobs -n` piped to `read` under pipefail | 0 / 4 / 0 | 0 / 4 / 0 | `PIPESTATUS` printed `0 1\n` |
| Parent sleeper, child subshell listing | 0 / 6 / 0 | 0 / 6 / 0 | Only `child\n` |
| Truncate seeded file with `jobs -ln >out` | 0 / 0 / 0 | 0 / 0 / 0 | File exists and is empty |
| Append via `jobs -rp >>out` | 0 / 0 / 0 | 0 / 0 / 0 | File still contains `seed` |
| Noclobber and `jobs -p >out` | 1 / 0 / 53 | 1 / 0 / 53 | Refused overwrite, preserved `seed` |
| `jobs -nl >missing/out` | 1 / 0 / 56 | 1 / 0 / 56 | Missing directory diagnostic |
| `jobs -rs >&-` | 0 / 0 / 0 | 0 / 0 / 0 | Silent with stdout closed |
| `jobs -lx echo unreachable` | 1 / 0 / 58 | 1 / 0 / 58 | Invalid form, no echo |
| `jobs -xl printf …` | 0 / 3 / 0 | 0 / 3 / 0 | `ok\n` |
| `jobs -p -- -r` | 1 / 0 / 114 | 1 / 0 / 114 | Treated `-r` as an operand |
| `jobs -` | 1 / 0 / 112 | 1 / 0 / 112 | Warning and no such job |
| `jobs -l ''` | 1 / 0 / 110 | 1 / 0 / 110 | Empty argument treated as an operand |
| `jobs --help` | 2 / 836 / 0 | 2 / 836 / 0 | Full help on stdout |
| Completed job, `jobs`, `jobs -ln`, `wait %1` | 127 / 44 / 39 | 127 / 44 / 39 | One Done row, then no such job |
| Named coprocess read, wait, `jobs -n` | 0 / 19 / 0 | 0 / 19 / 0 | `read=0:data\nwait=0\n` |

## Repository checks

[tests.sh](verify-pr5538/tests.sh) ran the following focused Cargo checks with locked dependencies and a five-minute timeout per command. [Test output](verify-pr5538/tests.txt) lists each selected test. The names match across the two revisions. No selected tests were ignored. Counts are **passed / failed** and exclude the two supplemental probes above.

| Target and selection | Main | Head |
|---|---|---|
| `--lib executor::job_builtins::` — inline test in the changed file | 1 / 0 | 1 / 0 |
| `--lib jobs` — PR's filter | 7 / 0 | 7 / 0 |
| `-p rubash-jobs --lib` — table lifecycle | 10 / 0 | 10 / 0 |
| `issues_2700_2799` · `issue2529_job_lifetime` | 4 / 0 | 4 / 0 |
| `issues_2700_2799` · `issue2768_subshell_job_table_regressions` | 3 / 0 | 3 / 0 |
| `issues_2700_2799` · `issue2892_coproc_read_eof_regressions` | 1 / 0 | 1 / 0 |
| `issues_2700_2799` · `issue2928_job_death_notice_c_mode_regressions` | 6 / 0 | 6 / 0 |
| `issues_2700_2799` · `issue2931_jobs_x_form_check_regressions` | 9 / 0 | 9 / 0 |
| `issues_4200_4299` · `issue4572_4594_rework_pins::issue4594_` — retained job links | 2 / 0 | 2 / 0 |
| **Total** | **43 / 0** | **43 / 0** |

Both revisions passed `cargo fmt -- --check` and the warnings-as-errors release build. Cargo separately warned about redundant homepage metadata in the manifests. In an initial main run before the shell binary existed, one passing library test emitted `Unrecognized option: 'c'` from a child. The [test binary lookup](https://github.com/unixwin/rubash/blob/305f14c0d43e6380fdd6825da6b3515f0367f0a2/src/executor/compound_exec/transport/span_and_binary.rs#L210-L226) documents that fallback to the test harness. I built the debug binary first for the reported runs on both revisions. Neither reported run emitted that diagnostic.

## Reproduce

From the report branch at the rubash root, use a fresh scratch directory. The commands pin the tested commits even if the remote branches advance. Use an allowed logical CPU if CPU 2 is unavailable. [summarize.py](verify-pr5538/summarize.py) checks the build order balance and recomputes the timing tables.

```sh
set -eu
export PATH="$HOME/.cargo/bin:$PATH"
unset BASH_ENV WINUXSH_ROOT
D="$PWD/cloud-reports/verify-pr5538"
W=$(mktemp -d)
git fetch origin main
git fetch origin pull/5538/head
git worktree add --detach "$W/main" 305f14c0d43e6380fdd6825da6b3515f0367f0a2
git worktree add --detach "$W/base" ae6bab4bb7b390ee767cba1c9457f844d78c3b97
build_release() (
    cd "$W/$1"
    RUSTFLAGS="-D warnings" cargo build --locked --release --bin rubash
    target/release/rubash --version
)
build_release main
build_release base
M="$W/main/target/release/rubash"
B="$W/base/target/release/rubash"
(cd "$W/main" && "$D/tests.sh" && "$D/internal.sh")
taskset -c 2 python3 "$D/benchmark.py" "$M" --rounds 6 > "$W/preflight.csv"
python3 "$D/probes.py" "$M" > "$W/preflight-probes.csv"

git worktree add --detach "$W/head" 15014be0eadcf1f38400f40ca0b140de8f14b909
build_release head
H="$W/head/target/release/rubash"
(cd "$W/head" && "$D/tests.sh" && "$D/internal.sh")
python3 "$D/probes.py" "$M" --head "$H" > "$W/observations.csv"
taskset -c 2 python3 "$D/benchmark.py" "$M" --head "$H" --base "$B" --rounds 60 > "$W/timings.csv"
python3 -B "$D/summarize.py" < "$W/timings.csv"
taskset -c 2 python3 "$D/benchmark.py" "$M" --head "$H" --base "$B" --rounds 24 --scale 10 > "$W/long.csv"
python3 -B "$D/summarize.py" < "$W/long.csv"
```

For the optional negative control, run the following separately. Expect the notice assertion to fail on this intermediate revision.

```sh
git worktree add --detach "$W/first" 825805fc66aa0f9ae68688267b37c805bf1dbcc7
(cd "$W/first" && "$D/internal.sh")
```
