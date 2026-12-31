# Independent verification of rubash [PR #5152](https://github.com/unixwin/rubash/pull/5152)

**PARTIAL** for the exact PR head. The optimization eliminated the targeted command copies in all ten literal redirect workloads. All three named workloads had lower median wall times than current main in both runs. The precise gains varied, and the fallback `: 3>&1` was slower in both runs. I would verify that case again on an updated branch before relying on a general speedup.

All **49 tests** in the three PR files passed on head. The same files on main had one failure in a new `exec -c` assertion. Seven additional tests from current main failed on head, covering mixed read/write redirects and quoted declarations. Those seven also failed at the common ancestor. Main has newer fixes for both. Removing just the redirect optimization from head left all 19 probe results and the observed test outcomes unchanged.

| Named workload | First run, main → head (ms) | Repeat, main → head (ms) | Copies avoided per batch |
| --- | ---: | ---: | ---: |
| B1 · echo and FD 3 close | 148.498 → 124.115 | 128.530 → 122.911 | 4,096 |
| B2 · FD 3 open/close | 67.711 → 61.480 | 68.227 → 64.038 | 4,096 |
| B3 · reopen and read FD 9 | 134.881 → 110.014 | 123.099 → 117.859 | 4,000 |

## Revisions and scope

On 2026-12-31 UTC I read the [PR description](https://github.com/unixwin/rubash/pull/5152) and [full diff](https://github.com/unixwin/rubash/pull/5152/files), fetched `origin/main` and `pull/5152/head`, and used separate worktrees. The three-dot diff spans nine files, including changes to Unix `exec -c`, quoted array errors, the SIGPIPE fixture and marker lint. This is a performance change. No code move required a line-multiset check.

| Build | Source | Purpose |
| --- | --- | --- |
| Main | `305f14c0d43e6380fdd6825da6b3515f0367f0a2` | Current remote main when fetched |
| Head | `adb7f6ca091ae353b615f53a2c2ccf48bdf40a87` | Exact PR head |
| Base | `ae6bab4bb7b390ee767cba1c9457f844d78c3b97` | Common ancestor, used to check for pre-existing differences |
| Control | Head with only `src/executor/external_setup.rs` restored from base | Isolate the performance change from the rest of the PR |

There are 39 commits unique to main and five unique to the PR. The control binary reported `adb7f6ca0-dirty-a23954c2`. Its one changed file has the same Git blob (`5694e987e`) as main and base. The head uses `25204e3dc`. No merged tree was tested.

On main, [dispatch](../src/executor/command_execute/dispatch.rs#L956) sends ordinary literal numbered redirects through [process-substitution preparation](../src/executor/external_setup/procsub_materialize.rs#L10), which clones the command before looking for substitutions. [The PR predicate](https://github.com/unixwin/rubash/blob/adb7f6ca091ae353b615f53a2c2ccf48bdf40a87/src/executor/external_setup.rs#L356) admits literal numbered files and closes on explicit descriptors from 2 up, subject to word, metadata and mirror checks. The original redirection list still runs. The `read` shortcut already existed, so B3 tests savings around the read.

## Measurement method

- Linux 6.18.64 x86_64, AMD EPYC 9V74 VM, Rust 1.101.0 (`4fe83d837`), Cargo 1.101.0, Python 3.12.14. All timed CLIs use the repository release profile with LTO, one codegen unit and default features.
- The [benchmark script](verify-pr5152/bench.py) uses the named loop bodies from [shellbench hotloop](https://github.com/unixwin/shellbench/blob/38cf094a8ababe2f9e1c2aaaba3bf060cdd97ad8/generators/hotloop_gen.py) and [hotloop_bi](https://github.com/unixwin/shellbench/blob/38cf094a8ababe2f9e1c2aaaba3bf060cdd97ad8/generators/hotloop_bi_gen.py). I used the [50-line fixture formula](https://github.com/unixwin/shellbench/blob/38cf094a8ababe2f9e1c2aaaba3bf060cdd97ad8/benchsuite/fixtures.py) and an independent harness with `set -e`, a final iteration check and a last-read value check for B3.
- Each sample runs one fresh CLI on an LF file, with CPU affinity 3, `LC_ALL=C`, no profile or rc file, and an explicit minimal environment. The timer covers process launch through collecting both output streams and exit. Fixture resets and file checks are outside it. No startup subtraction or trimming.
- Two warmups per case and build precede 24 timed blocks. Each block shuffles workloads, then runs all three builds consecutively per workload. All six build orders occur four times per workload. The first run used seed 5152. [Raw timings](verify-pr5152/timings.tsv) are in nanoseconds. The order column uses m for main, h for head and c for control.

## Elapsed time per batch

B1, B2 and B3 correspond to `redir_325_787`, `bi_exec_870_666` and `read_u_fd`. B4 and B5 isolate opening and closing. B6 through B10 exercise regular files, stderr, append, multiple descriptors and repeated opens. C1 through C3 check duplication, no redirect and an expanded filename (`path=sink`).

Each timing cell gives **median / descriptive p95 in milliseconds** over 24 runs. The p95 is the 23rd sorted value. Changes compare the head median to the indicated median. Negative means faster. Wins count blocks in which head took less time. The control is the PR head with the redirect optimization removed.

| Case | Iterations | Loop body | Main ms | Head ms | Control ms | vs main, wins | vs control, wins |
| --- | ---: | --- | ---: | ---: | ---: | ---: | ---: |
| B1 | 2048 | `echo x 3>/dev/null; exec 3>&- 2>/dev/null` | 148.498 / 179.352 | 124.115 / 196.834 | 138.215 / 287.072 | -16.42%, 17/24 | -10.20%, 17/24 |
| B2 | 2048 | `exec 3>/dev/null; exec 3>&-` | 67.711 / 82.965 | 61.480 / 90.515 | 67.444 / 108.219 | -9.20%, 16/24 | -8.84%, 15/24 |
| B3 | 2000 | `exec 9<small.txt; read -u 9 -r x; exec 9<&-` | 134.881 / 207.588 | 110.014 / 154.051 | 124.233 / 207.109 | -18.44%, 19/24 | -11.45%, 19/24 |
| B4 | 2000 | `exec 9<small.txt; exec 9<&-` | 86.334 / 124.593 | 86.366 / 120.087 | 91.995 / 131.930 | +0.04%, 14/24 | -6.12%, 17/24 |
| B5 | 2048 | `exec 3>&-` | 27.418 / 45.903 | 28.678 / 37.380 | 28.825 / 39.971 | +4.60%, 15/24 | -0.51%, 10/24 |
| B6 | 2048 | `: 2>>log` | 56.206 / 113.120 | 53.051 / 70.684 | 55.225 / 81.087 | -5.61%, 14/24 | -3.94%, 17/24 |
| B7 | 2048 | `printf x 7>sink` | 96.392 / 150.186 | 98.088 / 159.209 | 98.779 / 187.212 | +1.76%, 12/24 | -0.70%, 13/24 |
| B8 | 2048 | `: 6<small.txt 7>>log 8>&-` | 83.246 / 129.171 | 77.587 / 126.636 | 84.900 / 115.835 | -6.80%, 16/24 | -8.61%, 16/24 |
| B9 | 2048 | `exec 4>sink 4>>log; exec 4>&-` | 173.641 / 336.814 | 165.163 / 258.781 | 171.771 / 223.877 | -4.88%, 15/24 | -3.85%, 14/24 |
| B10 | 2048 | `: 2>log` | 59.656 / 106.359 | 57.331 / 100.227 | 60.187 / 93.403 | -3.90%, 14/24 | -4.75%, 15/24 |
| C1 | 2048 | `: 3>&1` | 25.867 / 45.825 | 28.883 / 59.734 | 26.119 / 55.516 | +11.66%, 7/24 | +10.58%, 7/24 |
| C2 | 2048 | `:` | 6.048 / 9.687 | 6.580 / 10.942 | 5.277 / 9.661 | +8.80%, 10/24 | +24.68%, 10/24 |
| C3 | 2048 | `: 6>"$path"` | 62.670 / 102.994 | 63.807 / 89.920 | 66.370 / 86.025 | +1.81%, 12/24 | -3.86%, 12/24 |

B1 emitted `b'x\n' × 2048` (4,096 bytes). B7 emitted `b'x' × 2048`. All others had empty stdout. Every run returned 0 and had empty captured stderr. The harness also verified the script, the input fixture, and the two files seeded with `b'seed'`. B7, B9 and C3 truncated `sink`, B10 truncated `log`, and all other seeded content was preserved. B3 reopened the input on each iteration and checked the last value against its first line.

### Repeat with CPU measurements

The first run showed a slower C1 median despite unchanged allocation counts. I repeated **every** workload in 24 more balanced blocks, seed 5153. The table below reports that run separately. [Repeat samples](verify-pr5152/repeat.tsv) include child user plus system CPU time from `getrusage(RUSAGE_CHILDREN)` in microseconds, measured around each invocation. The table gives absolute medians in milliseconds. The two percentage columns compare wall times.

| Case | Main wall | Head wall | Control wall | vs main | vs control | Main CPU | Head CPU | Control CPU |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| B1 | 128.530 | 122.911 | 132.907 | -4.37% | -7.52% | 112.602 | 104.325 | 113.993 |
| B2 | 68.227 | 64.038 | 80.119 | -6.14% | -20.07% | 66.606 | 63.538 | 77.612 |
| B3 | 123.099 | 117.859 | 121.768 | -4.26% | -3.21% | 121.730 | 117.116 | 120.526 |
| B4 | 78.605 | 77.795 | 82.860 | -1.03% | -6.11% | 78.099 | 75.182 | 81.755 |
| B5 | 32.357 | 26.033 | 28.553 | -19.54% | -8.83% | 31.125 | 24.290 | 27.520 |
| B6 | 51.617 | 52.480 | 51.698 | +1.67% | +1.51% | 50.908 | 51.654 | 51.096 |
| B7 | 105.928 | 102.071 | 104.307 | -3.64% | -2.14% | 84.648 | 85.621 | 86.912 |
| B8 | 79.750 | 78.045 | 93.273 | -2.14% | -16.33% | 78.645 | 77.419 | 87.254 |
| B9 | 172.378 | 172.635 | 167.571 | +0.15% | +3.02% | 171.508 | 171.114 | 165.019 |
| B10 | 61.349 | 61.467 | 65.059 | +0.19% | -5.52% | 59.657 | 59.547 | 63.212 |
| C1 | 23.252 | 26.238 | 26.144 | +12.84% | +0.36% | 21.524 | 25.464 | 25.002 |
| C2 | 6.978 | 6.439 | 7.028 | -7.74% | -8.38% | 5.197 | 5.381 | 5.237 |
| C3 | 62.253 | 67.217 | 70.780 | +7.97% | -5.03% | 59.879 | 65.506 | 70.279 |

### How much of the difference is repeatable?

B1–B3 improved against both main and the control in each run. The first run's 9.20–18.44% median reductions versus main narrowed to 4.26–6.14% in the repeat. B3's p95 fell on both runs (207.588 → 154.051 ms and 154.896 → 150.240 ms). B1 and B2 had higher p95s on head in the first run. The close-only B5 changed direction, from 4.60% slower to 19.54% faster versus main. The timing evidence varies by workload. Even for B2, the paired interval against main includes 1, while the comparison with the control more clearly favors the optimization.

The table below pairs wall times within each block across both runs. It shows median head/comparator ratios, exploratory 95% bootstrap intervals and head wins. Below 1 favors head. [The calculation](verify-pr5152/summarize.py) resamples 24 ratios from each run with replacement, takes the combined median and repeats 10,000 times (seed 5152, nearest-rank percentiles). These are per-workload intervals with no multiple-comparison adjustment. The median of paired ratios can differ from a ratio of medians.

| Case | Head / main [interval] | Wins | Head / control [interval] | Wins |
| --- | ---: | ---: | ---: | ---: |
| B1 | 0.924 [0.832, 0.986] | 32/48 | 0.928 [0.867, 0.987] | 33/48 |
| B2 | 0.951 [0.853, 1.048] | 28/48 | 0.886 [0.801, 0.938] | 32/48 |
| B3 | 0.909 [0.840, 0.969] | 33/48 | 0.885 [0.813, 0.978] | 33/48 |
| B4 | 0.974 [0.889, 1.020] | 29/48 | 0.929 [0.887, 0.965] | 36/48 |
| B5 | 0.866 [0.818, 0.987] | 33/48 | 0.978 [0.871, 1.028] | 26/48 |
| B6 | 0.951 [0.882, 1.018] | 29/48 | 0.953 [0.898, 0.995] | 32/48 |
| B7 | 0.970 [0.885, 1.045] | 28/48 | 0.937 [0.871, 1.033] | 28/48 |
| B8 | 0.916 [0.869, 1.022] | 30/48 | 0.890 [0.826, 0.950] | 35/48 |
| B9 | 0.929 [0.827, 0.993] | 32/48 | 0.942 [0.873, 1.019] | 29/48 |
| B10 | 0.947 [0.889, 1.034] | 30/48 | 0.952 [0.896, 1.025] | 28/48 |
| C1 | 1.084 [1.002, 1.191] | 16/48 | 1.126 [0.983, 1.190] | 19/48 |
| C2 | 0.971 [0.840, 1.162] | 24/48 | 1.061 [0.876, 1.173] | 22/48 |
| C3 | 1.062 [0.984, 1.147] | 19/48 | 1.024 [0.948, 1.097] | 23/48 |

**Duplication warrants follow-up.** C1's median was 11.66% and 12.84% higher than main. It kept the same clone and allocation counts. Against the control, C1 was 10.58% slower in the first run and 0.36% slower in the repeat. The paired control interval crosses 1, so attribution to the predicate is uncertain. C3's median was also higher than main in both runs but lower than the control. Both fallback cases preserved all checked outputs.

## Command copies and allocations

[The copy probe](verify-pr5152/copies.py) built separate disposable debug copies of main and head. It appended one byte to a private marker file immediately before `let mut rewritten = cmd.clone()` in `command_with_process_substitution_files`. [Visit counts](verify-pr5152/copies.tsv) cover one full batch per build. They count only this clone site. These instrumented builds supplied no timing results.

I also ran each workload three times on the main, head and control release builds with a [glibc 2.41 counter](verify-pr5152/count.c) loaded only for these untimed runs. Allocations are calls to public `malloc` plus `calloc` for the entire CLI. The three readings were identical for each combination. Control matched main on every count, and `realloc` was identical across builds. [Individual readings](verify-pr5152/allocations.tsv) separate the three functions.

| Case | Copies main | Copies head | Allocations main & control | Allocations head | Saved per iteration | Reallocations per build |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| B1 | 4,096 | 0 | 728,710 | 581,254 | 72 | 53,415 |
| B2 | 4,096 | 0 | 480,830 | 390,718 | 44 | 43,169 |
| B3 | 4,000 | 0 | 573,908 | 485,908 | 44 | 46,198 |
| B4 | 4,000 | 0 | 497,607 | 409,607 | 44 | 46,163 |
| B5 | 2,048 | 0 | 214,478 | 169,422 | 22 | 20,634 |
| B6 | 2,048 | 0 | 333,297 | 269,809 | 31 | 16,537 |
| B7 | 2,048 | 0 | 386,542 | 316,910 | 34 | 20,635 |
| B8 | 2,048 | 0 | 591,433 | 480,841 | 54 | 34,978 |
| B9 | 4,096 | 0 | 962,164 | 839,284 | 60 | 82,078 |
| B10 | 2,048 | 0 | 333,301 | 269,813 | 31 | 16,537 |
| C1 | 2,048 | 2,048 | 189,899 | 189,899 | 0 | 6,297 |
| C2 | 0 | 0 | 1,409 | 1,409 | 0 | 153 |
| C3 | 2,048 | 2,048 | 329,173 | 329,173 | 0 | 26,785 |

## Test files

[The runner](verify-pr5152/tests.sh) compiled each self-contained Rust test file with `rustc --edition=2021 --test` and `CARGO_BIN_EXE_rubash` set to the indicated release binary. Each test process ran serially with a 120-second timeout. The counts below are **passed / failed**. No tests were ignored, filtered or timed out. The nested `procsub_child_wait` module is included. The five strace checks ran with strace 6.13 and reported no skips. [Counts, exits and failed test names](verify-pr5152/tests.tsv) cover all combinations.

| Touched file under `tests/` | Main file on main | Main file on head | PR file on main | PR file on head | PR file on base | PR file on control |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `compat_redir/redir_fast_lanes.rs` | 40 / 0 | 40 / 0 | 41 / 0 | 41 / 0 | 41 / 0 | 41 / 0 |
| `issues_4400_4599/issue4620_inline_external_sigpipe_write_error.rs` | 4 / 0 | 4 / 0 | 4 / 0 | 4 / 0 | 4 / 0 | 4 / 0 |
| `issues_5000_5199/issue5189_clean_native_env.rs` | 4 / 0 | 4 / 0 | 3 / 1 | 4 / 0 | 3 / 1 | 4 / 0 |
| **Total** | **48 / 0** | **48 / 0** | **48 / 1** | **49 / 0** | **48 / 1** | **49 / 0** |

The new persistent/temporary binding test passed even on main. It checks preservation of behavior. The only failing test in the touched files was `clean_unix_children_receive_no_exports` at the PR's new line 48. The process printed the two transport variables recorded under `clean-env` below. Both versions of the SIGPIPE fixture passed. One run per combination cannot measure rare failures.

### Additional tests from current main

| File under `tests/` | Main | Head | Base | Control |
| --- | ---: | ---: | ---: | ---: |
| `compat_redir/redir_exec_parked_fd.rs` | 3 / 0 | 1 / 2 | 1 / 2 | 1 / 2 |
| `compat_expand/fuzz_declare_quoted_compound_status.rs` | 5 / 0 | 0 / 5 | 0 / 5 | 0 / 5 |
| `issues_4600_4799/issue4682_compound_indexed_subscript_ctlesc.rs` | 3 / 0 | 3 / 0 | 2 / 1 | 3 / 0 |

Head, control and base failed both cases where an input or output redirect precedes `<>`, plus all five quoted compound tests. Main carries newer fixes in both areas. Only base failed `issue4682_exp8_compound_indexed_subscript_strips_gnu_ctlesc`. The PR's [separate declaration change](https://github.com/unixwin/rubash/commit/1b43752fb) fixes that narrower check.

The PR also changes the lint allowlist. `python3 scripts/check-marker-literals.py` exited 1 with 33 violations on both main and base. It exited 0 on head, reporting 118 registry constants and 305 allowlisted sites.

This is a Linux comparison between rubash builds. The existing low-descriptor-limit test invokes `/bin/bash` as a child (**UNCALIBRATED** GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)). No benchmark or reference result comes from that shell. I did not run WSL, Windows or the full compatibility suite. After testing, no active rubash processes remained. The environment still listed 66 exited rubash children awaiting reaping by PID 1. I did not attribute those entries to a particular revision.

## Neighboring behavior

I ran [19 file-based scripts](verify-pr5152/probes.py) in fresh directories, comparing exit code, stdout, stderr and every resulting file. [All four builds' byte records](verify-pr5152/probes.tsv) use Python byte literals in tab-separated fields. Head and the control agreed on every script. Main and head agreed on the following 16, including noclobber, a subshell rebinding, a moved descriptor and a high-numbered descriptor. The table shows their shared results. A missing file entry means the file was absent.

| Probe | Exit | Stdout | Stderr | Files |
| --- | ---: | --- | --- | --- |
| `stderr-append` | 0 | `b'0 rc=1\n'` | `b'restored'` | `{'log': b'seedcase.sh: line 2: printf: oops: invalid number\n'}` |
| `noclobber` | 1 | `b''` | `b'case.sh: line 3: taken: cannot overwrite existing file\n'` | `{'taken': b'keep'}` |
| `ordered-failure` | 0 | `b'rc=1\n'` | `b'back\n'` | `{'diag': b'case.sh: line 2: absent: No such file or directory\n', 'first': b''}` |
| `same-fd` | 0 | `b''` | `b''` | `{'a': b'A', 'b': b''}` |
| `subshell` | 0 | `b''` | `b''` | `{'inner': b'child', 'outer': b'parent'}` |
| `restore-input` | 0 | `b'first/second\n'` | `b''` | `{'data': b'first\nsecond\n'}` |
| `high-fd` | 0 | `b'visible\n'` | `b''` | `{'inner': b'', 'outer': b'kept'}` |
| `move` | 1 | `b''` | `b'case.sh: line 5: 4: Bad file descriptor\n'` | `{'out': b'moved'}` |
| `dynamic` | 0 | `b''` | `b''` | `{'auto': b'A', 'log': b'B'}` |
| `arithmetic-target` | 0 | `b'1\n'` | `b''` | `{'f1': b'', 'plain': b''}` |
| `quoted-target` | 0 | `b''` | `b''` | `{'<(echo fake)': b'literal'}` |
| `procsub-word` | 0 | `b'payload'` | `b''` | `{'empty': b''}` |
| `heredoc` | 0 | `b''` | `b''` | `{'sink': b'$literal'}` |
| `alias-cursor` | 0 | `b'a/b\n'` | `b''` | `{'in': b'a\nb\n'}` |
| `clean-write` | 0 | `b''` | `b''` | `{'out': b'inherited'}` |
| `ordinary-env` | 0 | `b'kept\n'` | `b''` | `{}` |

### Three differences from current main

- **Mixed output and read/write (`mixed-rw`).** With `exec 3>c3 5<>old` followed by `echo z >&3`, main wrote `b'z\n'` to `c3` and had empty stderr. Head, base and control left `c3` empty and emitted `b'case.sh: line 3: echo: write error: Bad file descriptor\n'`. All returned 0 with stdout and `old` both `b'original\n'`. The final successful echo masks the write error. Main's [#5507](https://github.com/unixwin/rubash/commit/f553157c5) releases the handles held during redirect checks before binding an ordered list. The PR lacks that fix and its predicate excludes `<>`.
- **Unix environment (`clean-env`).** After `exec 9>/dev/null`, `exec -c /usr/bin/env` printed `b'__RUBASH_FD_WHANDLE_9=0xa\n__RUBASH_FD_WPATH_9=/dev/null\n'` on main and base, and `b''` on head and control. All returned 0, with empty stderr and no files. This improvement comes from [the separate exec change](https://github.com/unixwin/rubash/commit/a41a82aa6). The clean-write probe also shows the child still writes through the inherited descriptor.
- **Quoted array error (`index-error`).** The script assigns `later=2` after an invalid index in the same declaration. Main printed `b'next 1 unset\ndeclare -a a=([0]="ok")\n'`. Head, base and control printed `b'next 1 2\ndeclare -a a=([0]="ok")\n'`. All emitted `b'case.sh: line 1: 1/0: division by 0 (error token is "0")\n'`, returned 0 after `declare -p`, and left no files. Main's [later declaration work](https://github.com/unixwin/rubash/commit/5ee01847c) discards remaining operands. The PR's status check alone leaves that assignment in place.

## Reproduce

Run from the report branch in a Linux checkout with the locked dependencies cached, CPU 3 available, glibc, a C compiler, strace and Rust on PATH. Use a fresh directory for the four worktrees. The example builds them sequentially. Keep other builds and tests idle during timing.

```sh
set -eu
p=cloud-reports/verify-pr5152
out="$PWD/target/issue-suites/results/verify-pr5152"
mkdir -p "$out"
root=$(mktemp -d)
git fetch origin main
git fetch origin pull/5152/head
m=305f14c0d43e6380fdd6825da6b3515f0367f0a2
h=adb7f6ca091ae353b615f53a2c2ccf48bdf40a87
b=ae6bab4bb7b390ee767cba1c9457f844d78c3b97
git worktree add --detach "$root/main" "$m"
git worktree add --detach "$root/head" "$h"
git worktree add --detach "$root/base" "$b"
git worktree add --detach "$root/control" "$h"
git -C "$root/control" restore --source="$b" -- src/executor/external_setup.rs
for build in main head base control; do
    (cd "$root/$build" && cargo build --release --locked --offline --bin rubash -j1)
done
export TMPDIR="$root"
python3 -B "$p/probes.py" "$root" > "$out/probes.tsv"
"$p/tests.sh" "$root" "$out/tests" || echo "Check the per-file failures above"
for build in main head base; do
    (cd "$root/$build" && timeout 90s python3 scripts/check-marker-literals.py) ||
        echo "Check marker lint for $build"
done
python3 -B "$p/copies.py" "$root" > "$out/copies.tsv"
cc -Wall -Wextra -Werror -std=c11 -O2 -fPIC -shared "$p/count.c" -o "$root/count.so"
python3 -B "$p/bench.py" "$root" --counter "$root/count.so" > "$out/allocations.tsv"
python3 -B "$p/bench.py" "$root" > "$out/timings.tsv"
python3 -B "$p/bench.py" "$root" --repeat-with-cpu > "$out/repeat.tsv"
python3 -B "$p/summarize.py" "$out"
```

To check the reported arithmetic without rebuilding, run `python3 -B cloud-reports/verify-pr5152/summarize.py cloud-reports/verify-pr5152`.
