# C166 — UNVERIFIED-BY-CAPTAIN

Base `unixwin/rubash` at `305f14c0d43e6380fdd6825da6b3515f0367f0a2`. GNU Bash 5.3.20 from `third_party/bash` at `9c465866b7d849378369ef700cbe2965aa9691e3`. Linux x86-64, AMD EPYC 9V74, Rust 1.101.0.

## Measurement

Each job is one live `/bin/sleep 60 &` tracked by the shell. Timing excludes creation, warmup and teardown. Both worktrees used separate target directories with `cargo build --locked --offline --release --bin rubash --lib` (opt-level 3, LTO, one codegen unit). No tracer or instrumentation on the timed CLI. Twelve pairs per size, alternating AB and BA. Wall improvement is 100 × (1 − branch median / main median).

| Jobs | main wait4 | Branch wait4 | Branch waitid | CPU µs main | CPU µs branch | Wall µs/cycle main | Wall µs/cycle branch | Wall reduction |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 0 | 0 | 0 | 0 | 0.0069 | 0.0070 | 60.64 | 59.10 | 2.53% |
| 8 | 8 | 0 | 1 | 1.055 | 0.158 | 86.78 | 85.13 | 1.90% |
| 32 | 32 | 0 | 1 | 4.945 | 0.265 | 115.39 | 91.57 | 20.65% |
| 128 | 128 | 0 | 1 | 16.633 | 1.200 | 251.15 | 171.98 | 31.52% |

Counts and CPU are per unchanged refresh. The pre-edit five-sample CPU medians were 0.0047, 1.006, 3.802 and 15.016 µs. The table uses the interleaved measurements. CPU and CLI ran on core 3, the CLI driver on core 4. At 128 jobs the branch won 11 of 12 pairs. A second 12-pair run at that size won all 12 (219.44 → 127.00 µs, 42.13%). Host variation is substantial. The 0 and 8 job differences are too small to call.

* **CPU** uses a separate release driver in throwaway copies. Keep the source of the private function unchanged. Build `src/lib.rs` as a binary (disable autolib in the temporary manifest) with a main function calling a probe appended to `src/executor/mod.rs`. Construct `Executor::new()`, parse and execute the sleep AST N times, check both `background_job_count()` and `background_children.len()` equal N. Warm up with 16 ordinary refreshes. Read `clock_gettime(CLOCK_THREAD_CPUTIME_ID)` around a loop of `ex.refresh_background_jobs().unwrap()` and divide by the count. Use 2,000,000 / 20,000 / 5,000 / 1,500 calls respectively, a fresh process per sample, and verify the live count again. This isolates refresh CPU from the builtin, formatting and child CPU.
* **Wall** uses the stock CLI with `--norc --noprofile -i`, piped stdin/stderr, stdout to /dev/null, `LC_ALL=C`, `HISTFILE=/dev/null`, `PS1='C166> '` and `__RUBASH_NO_UPSTREAM_SCRIPTS=1`. Verify the N launch PIDs, warm up with 10 jobs submissions and consume the last prompt. Time one write of 1,200 lines of `jobs` through receipt of the last prompt. Check all 1,200 command echoes and prompts. Kill the sleepers, run bare wait and exit outside the measurement. This includes actual listing and prompt output, without a terminal emulator, user think time or process startup.
* **Counts** use separate `strace -f -e trace=wait4,waitid,write` runs. Count a single call between markers in the driver, and count CLI operations from the echo of an input line through the next PS1. The shell runs its executor on a separate thread. Tracing only the initial thread misses the waits.

| Interactive line | main wait4 at 0 / 8 / 32 / 128 | Branch wait4 at 0 / 8 / 32 / 128 | Branch waitid at 0 / 8 / 32 / 128 |
|---|---|---|---|
| `jobs` | 0 / 32 / 128 / 512 | 0 / 0 / 0 / 0 | 0 / 4 / 4 / 4 |
| `wait "$q"` | 0 / 32 / 128 / 512 | 0 / 0 / 0 / 0 | 0 / 4 / 4 / 4 |
| blank submission and redraw | 0 / 16 / 64 / 256 | 0 / 0 / 0 / 0 | 0 / 2 / 2 / 2 |
| `p=$!` or `:` | 0 / 24 / 96 / 384 | 0 / 0 / 0 / 0 | 0 / 3 / 3 / 3 |
| bare `wait`, controlled exits | 0 / 41 / 162 / 642 | 0 / 9 / 33 / 129 | 0 / 6 / 6 / 6 |

The operand wait uses the saved status of a separately launched and already waited `/bin/true`, leaving N sleepers unchanged. For bare wait the driver waited for the first pidfd_open in the operand poll, killed the other sleepers, then killed the first after 1 ms. Counts include real reaps and depend on scheduling (one or two polls here). With exactly one confirmed zombie in a 128-job table, the next `jobs` cycle took 509 wait4 on main and one wait4 plus five waitid on the branch.

## Call sites and ownership

Line numbers refer to the base under `src/`.

* `script_driver/mod.rs:4223,4321 run_interactive_stdin` observes after the read accepts a group and at the next loop top before the prompt. Both use `executor/public_accessors/mod.rs:809 observe_jobs_at_reader_boundary`. Grouped interactive submissions also have their own reader path at `script_driver/mod.rs:498`. The blank-line count includes both reader checks. Prompt text rendering by itself does not reap.
* `executor/ast_exec/body.rs:838 execute_ast_inner_body` refreshes per executed command. `executor/loop_plan.rs:573 run_planned_list` maintains that boundary on its planned path. `p=$!` has no dedicated wait. `executor/dynamic_arrays/mod.rs:571 last_background_pid_value` reads the saved PID set on launch in `executor/compound_exec/background/mod.rs:455,568,1401`.
* `executor/job_builtins/mod.rs:132 execute_jobs` refreshes before selecting rows. `:446 execute_wait_inner` refreshes before processing operands. Its `wait -n` loop observes again at `:769`, bare wait at `:866` before each PID, and `:2488 wait_for_background_pid_inner` probes the actual operand separately.
* Other callers are `jobs_exit_block` at `:226`, coproc loop cleanup at `:1457`, `fg_bg_suspend.rs:82 execute_fg_jobs` and `signal_notices.rs:376 flush_job_notifications_at_stream_end`.
* Ordinary, observed and operand-wait wrappers join at `executor/job_builtins/mod.rs:1653 refresh_background_jobs_impl`. They change when a completion can be published. They supply no PID filter. After the empty-state shortcut, `:1734–1735` visits every background handle. `fd/unix.rs:1378 SpawnedChild::try_wait` uses Rust Child or raw waitpid with WNOHANG, which reaches wait4 on this host.

## Scope and safeguards

GNU `jobs.c:4035 sigchld_handler` and `:4057 waitchld` collect changes for any child. `:3064 wait_for`, `:3456 wait_for_any_job`, `:2254 list_all_jobs` and `:3642 notify_and_cleanup` consume recorded state at distinct points. A process-wide consuming wait could steal another executor's or the host's child. Linux `waitid(P_ALL, WEXITED | WNOHANG | WNOWAIT)` only peeks. An empty result avoids walking the handle map. One owned exit goes through the same handle's try_wait and a second peek. Multiple exits fall through to the original traversal order using the handle's cached status. Unrelated exits, probe failures, incomplete sweeps, timed coprocs and potential pipe grace waits retain the old sweep. Deferred marks, publication, retirement, cleanup and wait gating still run. No signal handler or retained descriptor is added.

Linux can still walk children inside waitid. Repeated foreign zombies can keep forcing the fallback. Zero and one child keep their original paths, as do non-Linux systems. Reader cleanup still scans the job table, and jobs still orders and formats rows. These results apply to live tables with few changes.

## Checks

* Twelve script files ran on GNU, main and branch. Separate stdout, stderr and exit status matched, as did three runs with streams combined for ordering. Only variable PIDs in listing and notice fields were normalized. Cases covered live and mixed `jobs -l`, repeated wait (37), bare wait (0), `wait -n -p` (9, correct PID), disown, Done retirement, monitor-mode Done, Killed with and without a live peer (137), simultaneous exits (11 and 22) and an exited disowned child with two tracked jobs. Example GNU output from two successive `jobs` calls around a marker followed by a PID wait is below.

```text
before
[1]+  Done                       /bin/sleep .02
between
wait=0
```

* Linux copy of `scripts/true-baseline.sh jobs` with the repo and GNU paths set explicitly, RUB_OVERRIDE and Linux RUBSIDE_PATH. The Linux zecho helper needed a scratch-only `let mut bytes` for truncate. Both helper parity checks were 26/26. Each GNU and rubash run produced 99 stdout lines, zero diff and rc 1 (the suite ends in deliberate errors). This ledger compares stdout only.
* `cargo test -p rubash-jobs` 10/10 both. `cargo test --test executor_tests` 1,506 passed, 55 failed, 36 ignored both, identical failing names. Filtered library executor and jobs/wait runs were 619 → 622 passed, one ignored each. The overlapping library name filter `job wait` passed 15 → 18. Three new tests check ownership, delayed publication and reentrant sweeps.
* Additional integration modules selected by `_job|_wait|_disown|_coproc|_bg_|_fg_` in the seven issues test roots (excluding out-of-scope modules) gave 540 passed, seven failed and two ignored per build. Six failures shared names. The initial branch-only #2777 retired-link test failed on 8/12 interleaved reruns on **each** build and 5/5 pinned on each. A trace of each reproduced W1=127 and W2=127 with zero waitid calls (one job). The initial main-only #1991 TERM/STOP test failed 3/3 reruns on both. No new reproducible failure was identified. These suites remain red.

## Large-table wall samples

Each line gives 12 cycle times in µs, rounded to two decimals. Within a pair the order alternated starting with main.

```text
main   334.86 257.03 236.90 242.96 251.28 250.70 249.82 335.38 251.03 257.63 207.21 259.29
branch 192.25 152.37 152.19 171.79 180.77 258.49 177.80 180.28 169.17 172.16 141.59 129.52
main   219.03 207.94 219.85 186.75 223.60 224.21 285.04 225.02 223.10 216.80 214.11 169.09
branch 107.54 184.89 131.72 95.18 121.03 136.80 139.86 122.27 139.22 209.00 104.48 88.24
```
