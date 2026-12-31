# C29 · jobs2 job-control optimization dossier

**Prioritize the live-child poll in `Executor::refresh_background_jobs_impl`.** With 128 running jobs, asking for zero rows or just one PID triggered the same 384 nonblocking `wait4` calls per checked iteration. Every call returned zero. The refresh path accounted for 79.88% and 90.02% of sampled CPU time in those two profiles.

## Wall times

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)** · `/usr/bin/bash` on this machine. Both columns are medians in milliseconds for the entire timed block, with nine fresh-shell repetitions per side after warm-up. Ratio = rubash median ÷ reference median. The two highest ratios determine which workloads are profiled below. These microbenchmarks isolate job-control operations. They do not reproduce the corpus score or establish a compatibility baseline.

The main run covers 14 workloads and a loop control. All table cases start with 128 jobs. Listings, targeted lookups, marking and the control use 2,000 iterations with a failure check on each command. The terminal case uses one job. [Raw paired samples](c29-jobs2-opt/samples.tsv) include run order and integer microseconds.

| Case | Timed operation | rubash ms | UNCALIBRATED Bash 5.2.37(1)-release ms | Ratio |
|---|---|---:|---:|---:|
| `reject` | `jobs -s`, all running, no output | 208.435 | 7.981 | **26.12×** |
| `slot` | `jobs -p %1`, first slot only | 233.307 | 9.038 | **25.81×** |
| `cycle` | 64 `bg %1` and `fg %1` pairs on one PTY job | 218.090 | 8.858 | 24.62× |
| `mark` | `disown -h %1`, retain the job | 128.196 | 5.996 | 21.38× |
| `scan` | `jobs -p '%?needle'`, unique substring on oldest job | 217.180 | 14.529 | 14.95× |
| `disown` | 128 `disown "$pid"` calls, oldest first | 4.813 | 0.575 | 8.37× |
| `pid` | `jobs -p`, all PIDs | 256.813 | 60.332 | 4.26× |
| `jobs` | `jobs`, full table | 334.936 | 162.628 | 2.06× |
| `running` | `jobs -r`, all running | 299.970 | 151.303 | 1.98× |
| `stopped` | `jobs -s`, all stopped | 315.273 | 164.201 | 1.92× |
| `long` | `jobs -l`, full long listing | 335.877 | 175.379 | 1.92× |
| `wait-each` | Release, then 128 `wait "$pid"` calls | 11.980 | 6.260 | 1.91× |
| `wait-all` | Release, then one bare `wait` | 10.162 | 6.632 | 1.53× |
| `wait-list` | Release, then one `wait $pids` with 128 arguments | 6.958 | 7.226 | 0.96× |
| `control` | `:`, same 128 live jobs and loop guard | 128.487 | 5.203 | 24.69× |

The two leading ratios are close. The largest absolute median gap was `slot` at 224.269 ms. The cycle varied widely, with rubash times of 63.899–525.189 ms. The three wait modes include the cost of waking and reaping the workers. Their ranges overlap substantially, so the slight lead in `wait-list` is inconclusive.

### Sensitivity to table size and the failure check

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**. Each cell gives rubash ms / reference ms and the ratio for 2,000 iterations, nine samples per shell. The first three columns of results use the primary script. The final column repeats three cases with only the in-loop `|| exit 15` removed. [Samples without the guard](c29-jobs2-opt/plain.tsv) retain the preflight selection, postflight PID and loop-count checks.

| Case | 8 jobs | 32 jobs | 128 jobs | 128 jobs without guard |
|---|---:|---:|---:|---:|
| `reject` | 17.180 / 6.501 (2.64×) | 60.083 / 6.229 (9.65×) | 208.435 / 7.981 (26.12×) | 157.143 / 7.757 (20.26×) |
| `slot` | 27.753 / 7.389 (3.76×) | 53.862 / 6.787 (7.94×) | 233.307 / 9.038 (25.81×) | 128.324 / 6.010 (21.35×) |
| `control` | 17.554 / 4.813 (3.65×) | 40.306 / 4.608 (8.75×) | 128.487 / 5.203 (24.69×) | 54.848 / 4.406 (12.45×) |
| `mark` | 13.924 / 5.448 (2.56×) | 40.256 / 6.196 (6.50×) | 128.196 / 5.996 (21.38×) | — |
| `scan` | 27.118 / 8.464 (3.20×) | 69.880 / 8.189 (8.53×) | 217.180 / 14.529 (14.95×) | — |

Without the guard, both `reject` and `slot` still took over 20× as long as the local reference. Even the `:` control gets much more expensive as the table grows. The substring scan did not consistently cost more than the numeric lookup on rubash. These data give little reason to start with a jobspec index.

## Where rubash spends time

### CPU profiles of the two highest-ratio cases

I sampled the same release binary with [GNU gprofng 2.44](c29-jobs2-opt/cpu-profile.txt). Each diagnostic run uses 30,000 iterations at 128 jobs to make the loop dominate setup. Sampling covers the whole shell process, including setup and cleanup, with descendant collection off. The percentages are inclusive shares of sampled CPU time. Rows overlap, especially `wait4` inside refresh and rendering inside output. These are separate runs from the wall-time table.

| Function or path | `reject` · no matches | `slot` · one PID |
|---|---:|---:|
| `Executor::refresh_background_jobs_impl` | 79.88% | 90.02% |
| libc `wait4` | 77.06% | 84.98% |
| `Executor::background_jobs_output` | 13.06% | 0.59% |
| `Executor::render_background_jobs` | 7.76% | 0.23% |
| `Executor::reap_dead_jobs_after_loop_body` | 0.24% | 0.94% |

**Shared polling path.** [`execute_ast_inner_body`](../src/executor/ast_exec/body.rs#L838) refreshes at a command boundary. [`execute_jobs`](../src/executor/job_builtins/mod.rs#L128) refreshes again on builtin entry, before resolving operands or filters. In [`refresh_background_jobs_impl`](../src/executor/job_builtins/mod.rs#L1653), lines 1734–1735 visit every live handle and call [`SpawnedChild::try_wait`](../src/fd/unix.rs#L1378). The Unix implementation delegates to the standard child handle or calls `waitpid` with `WNOHANG` for a raw fork. The Linux trace sees `wait4`. In the caller attribution for refresh, the command walker contributed 69.66% for `reject` and 66.10% for `slot`. The builtin contributed another 30.19% and 33.77%, respectively.

**No matches.** [`background_jobs_output`](../src/executor/job_builtins/mod.rs#L3036) calls [`ordered_background_jobs`](../src/executor/job_builtins/mod.rs#L3141), which collects owned tuples and clones command text. [`render_background_jobs`](../src/executor/job_builtins/mod.rs#L3160) looks up the job again and constructs a state string before filtering at line 3192. The profile attributes 25.23% of the output function's cost directly to `malloc` and 46.97% of the renderer's cost to `free`. Those percentages have different denominators. No listing rows reach stdout in this case.

**One PID.** [`JobTable::resolve_jobspec`](../crates/jobs/src/table/mod.rs#L315) handles a numeric slot by key. The [explicit selection](../src/executor/job_builtins/mod.rs#L3050) still clones the selected command, renders the PID and runs notification and cleanup. All output work inside `background_jobs_output` occupied just 0.59% of sampled CPU, compared with 90.02% in refresh. The expensive part precedes selection.

### Syscall counts and controls

The [strace 6.13 counts](c29-jobs2-opt/syscalls.tsv) cover only calls between `BEGIN` and `END` on the thread that wrote both markers. Subtracting a one-iteration trace from a 33-iteration trace and dividing by 32 removes fixed work inside the markers. All `wait4` calls in the following table returned zero.

| 128 live jobs | Calls at 1 iteration | Calls at 33 | Added calls per iteration | Full passes |
|---|---:|---:|---:|---:|
| `reject`, `slot`, `scan`, `long`, each | 768 | 13,056 | 384 | 3 |
| `control`, `mark`, each | 640 | 8,832 | 256 | 2 |

At eight jobs, removing the guard cut `reject` and `slot` from 24 to 16 calls per iteration and `control` from 16 to 8. [`execute_and_or_list_command`](../src/executor/pipeline_exec/mod.rs#L81) re-enters the command walker for the left side of `||`. The two remaining passes in an unguarded listing are consistent with the walker and builtin entry. A supplementary `control` CPU profile put 91.53% in refresh.

The separate `disown` trace recorded 16,768 zero-result waits while the table shrank. The three traces covering worker release and wait recorded 522–524 total `wait4` calls, with 128 nonzero returns each. Exit ordering can change these counts. Traced durations are excluded from the benchmark medians.

## Ranked optimization targets

The ranking weighs observed cost, how many cases share the path, and the risk of changing job visibility. The mechanisms below are proposals. No speedup was measured.

1. **Avoid full polling when no child changed.** Both leading profiles, the control and `disown` implicate repeated checks of live children. Investigate whether a race-safe Unix child-state notification (for example, a pending flag set by `SIGCHLD`) can skip the poll when nothing changed. Reuse a refresh only while its observation conditions still hold. This could eliminate per-PID syscalls on quiet commands and duplicate checks on builtin entry. Keep [deferred state publication](../src/executor/job_builtins/mod.rs#L1704), trap dispatch, coprocess retirement and explicit wait/fg observation points independent of any polling shortcut. A missed wakeup could leave a status invisible. Test child exits between checks, stops, resumes and interrupted waits before trusting a faster result.
2. **Wake foreground waits on a stop or exit.** The 64-turn rubash cycle took a median 218.090 ms. [`execute_bg_jobs`](../src/executor/job_builtins/fg_bg_suspend.rs#L306) resumes the group. [`execute_fg_jobs`](../src/executor/job_builtins/fg_bg_suspend.rs#L74) gives it the terminal and calls [`wait_for_fg_job_control`](../src/executor/job_builtins/mod.rs#L2721). After an incomplete nonblocking `WUNTRACED` poll, line 2873 calls [`sleep_wait_slice`](../src/fd/unix.rs#L1675) for 10 ms. A dedicated trace saw 64 such requests and 64 restart calls totaling 651.657 ms together. The traced sleep time alone exceeded the slowest untraced sample. Tracing can perturb the race between the poll and the stop, so the normal frequency of this delay remains uncertain. Investigate an interruptible wait for process-group state changes, preserving terminal reclaim, trapped signals and multi-process jobs. An exit-only wakeup would miss a re-stop.
3. **Filter jobs before copying or formatting.** The `reject` CPU profile shows allocation and deallocation work for rows that will be discarded. Filter on `ProcessState` directly, carry stable IDs or borrow records, and skip command and status construction for PID-only output. Preserve slot order, notification side effects and the pre/post-listing cleanup distinction. In a supplementary `long` profile, rendering occupied 34.01% of sampled CPU and `alloc::fmt::format::format_inner` 20.95%. Writing into the existing output buffer could also remove per-row temporary strings on that path.

**Lower priority for this workload.** [`get_job_by_name`](../crates/jobs/src/table/mod.rs#L367) folds each stage's text for a substring match, but `scan` and `slot` shared the same syscall count. [`cleanup_dead_jobs_impl`](../crates/jobs/src/table/lifecycle.rs#L289) used only 0.24% and 0.35% in the two leading CPU profiles. Revisit these scans and [`execute_wait_inner`](../src/executor/job_builtins/mod.rs#L441) after remeasuring the shared refresh path. The gated wait fixture tests one burst of exits and does not cover staggered or signal-heavy waits.

## Measurement boundaries

- Tested `unixwin/rubash` at [`305f14c0d`](https://github.com/unixwin/rubash/commit/305f14c0d43e6380fdd6825da6b3515f0367f0a2) from `main`. The release build used unchanged product code and reported `build: 305f14c0d (release)`. The project's release settings are optimization level 3, LTO and one codegen unit. Rustc 1.101.0, GCC 14.2.0 for the fixture, Python 3.12.14 for the driver.
- Same Debian 13.7 x86-64 guest, Linux 6.18.64, Xeon Platinum 8573C, CPUs 0–4 allowed and a four-CPU cgroup quota. No affinity pinning. The timing reference was **UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)** at `/usr/bin/bash`. The results cover performance only.
- Each sample starts a fresh shell on the same script file with `--noprofile --norc`, a temporary home, `PATH=/usr/bin:/bin`, `LC_ALL=C` and `TERM=dumb`. One full warm-up round precedes nine recorded rounds. A seeded shuffle changes workload order each round. Shell order alternates within each pair, rubash first in odd rounds. Each row uses the ratio of the two medians. No outliers were removed. An earlier attempt failed a terminal setup check before timing a cycle. The fixture now waits for terminal ownership. All reported pairs come from complete runs after that change.
- The shell expands `EPOCHREALTIME` at the two markers. The driver subtracts decimal timestamps at microsecond resolution. This measures elapsed wall time including dispatch, loops, status guards, redirection and marker overhead. It excludes shell startup, job creation and final cleanup. Wall-clock adjustments and shared-host scheduling can affect short intervals. Table loops redirect the whole case to `/dev/null` once. No control time is subtracted.
- [table.sh](c29-jobs2-opt/table.sh) starts real [workers](c29-jobs2-opt/worker.c) and waits for one readiness byte from each. A FIFO keeps them live. The runner validates the initial PID set and an untimed example selection, including the oldest PID for both targeted lookups. It also checks the final PID list or empty running set and verifies iteration counts for arithmetic loops. The populated stopped fixture uses `set -m`, `SIGSTOP` and a settling delay outside the timer. Other table cases use `set +m`. Disowned workers are released after timing and the runner acts as a subreaper.
- All three wait cases include a single write releasing the same number of blocked children. One byte lets one worker exit. The elapsed time includes scheduling, exit and reap, so it cannot isolate pure wait dispatch. A final `jobs -r` must be empty.
- [cycle.sh](c29-jobs2-opt/cycle.sh) uses `-i`, monitor mode and a private controlling PTY. One foreground worker stops itself before timing. Each `bg %1` resumes it and a FIFO acknowledgement confirms the terminal still belongs to the shell. After `fg %1` gives it the terminal, it stops again or exits on the final turn. The runner checks the stop statuses (147), final success and output pairs. The cycle includes that handshake, terminal handoffs and captured notices.

## Reproduction

Run from the checkout root on Linux with Cargo, Python 3, a C compiler, a usable PTY and FIFO support. [run.py](c29-jobs2-opt/run.py) builds the worker in a temporary directory under `target/`. The optional [trace.py](c29-jobs2-opt/trace.py) and CPU profiles require strace and GNU gprofng respectively. Run measurements serially. Keep the profiling commands separate from timing.

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo build --release --locked --bin rubash
target/release/rubash --version
/usr/bin/bash --version

d=cloud-reports/c29-jobs2-opt
out=$(mktemp -d "$PWD/target/jobs2.XXXXXX")
python3 "$d/run.py" >"$out/main.tsv"
for n in 8 32; do
    python3 "$d/run.py" slot reject mark control scan --jobs "$n" >"$out/size-$n.tsv"
done

for s in reject slot control long; do
    python3 "$d/run.py" "$s" --loops 30000 \
        --profile "gprofng collect app -F off -p hi -o $out/$s.er"
    gprofng display text -functions "$out/$s.er" >"$out/$s.functions"
    gprofng display text -callers-callees "$out/$s.er" >"$out/$s.cc"
done
python3 "$d/trace.py" reject slot control mark scan long disown wait-all wait-list wait-each
python3 "$d/trace.py" cycle --loops 64
python3 "$d/trace.py" reject slot control --jobs 8

# Repeat without the in-loop guard, keeping both runners at the same directory depth.
cp "$d/run.py" "$d/trace.py" "$d/worker.c" "$out/"
sed 's/ || exit 15//g' "$d/table.sh" >"$out/table.sh"
python3 "$out/run.py" reject slot control >"$out/plain.tsv"
python3 "$out/trace.py" reject slot control --jobs 8
```

The stored `samples.tsv` combines the main run and the two smaller tables with one header. In `syscalls.tsv` a dash means that syscall family was outside the trace filter. The measured release binary's SHA-256 was `704c7bb05e00ef447075c8f8b524cdda85f6eecd037aa58a910e1b741a6c367c`. Rebuilding on a later report commit can change the embedded revision.
