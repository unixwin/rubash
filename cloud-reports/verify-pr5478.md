# Independent verification of Rubash PR #5478

**PASS for the Linux release optimization and stdin restoration.** On the fetched head, each eligible read opened its file once, the shell kept the original stdin at fd 0, and all three new regression tests passed. With read-only `/dev/null` as stdin, 2,000 plain `read x < data` iterations took **81.331 → 57.692 ms** of median child CPU (−29.1%) and **84.036 → 58.795 ms** of median wall time. With read/write `/dev/null` as stdin, CPU fell **74.677 → 51.123 ms** (−31.5%). All eight file-reopen shapes improved against both current main and the PR's common ancestor.

There are two qualifications. Main's extra stdin match was visible inside Rubash, while an external observer saw one kernel descriptor moved away from fd 0. The low-limit failure also depended on inherited stdin. Neither issue remained in the head probes. All 18 neighboring scripts matched byte for byte. The full test target had failures on both revisions. The sole failure in the 30-test release recheck on head reproduced on the common ancestor.

## Revisions and scope

I ran `git fetch origin main` and `git fetch origin pull/5478/head`, read the [PR description](https://github.com/unixwin/rubash/pull/5478), and reviewed the complete three-dot diff before testing. The fetched SHA matched GitHub's PR head. The diff spans nine production files and two test files (271 additions, 50 deletions).

| Label | Commit | Role |
| --- | --- | --- |
| Main | `305f14c0d43e6380fdd6825da6b3515f0367f0a2` | Current remote main at fetch, Rubash 1.5.10 |
| Base | `ed75a0057739228cd9daff0b05e2ec3e850d9726` | Actual merge base, Rubash 1.5.9 |
| Head | `ef7859dc22e10265d95ee92ec69d16c622cdbb98` | Fetched PR head, Rubash 1.5.9 |

`git rev-list --left-right --count origin/main...ef7859dc2` returned 41 and 2. Those 41 main-side commits changed none of the 11 PR paths but did change other code. I included the common ancestor to separate the patch's effect from that drift. I tested detached worktrees directly, without a merge. This is a performance change with observable descriptor behavior, so move purity does not apply.

At the head, `src/executor/builtin_redirects/mod.rs:227` restricts adoption to a single fd-0 input redirect on the enabled, unshadowed builtin. `redirection/validate.rs:1024` and `shell_options/capture_io/redirect_probes.rs:59` retain the regular file. `read_io/command_reader.rs:989–1001` takes it by position and expanded target, then moves the old fd-0 entry aside. `command_execute.rs:49` independently recognizes inert literal inputs for all commands. These are paths under `src/executor/`. The vendored `third_party/bash/redir.c` at `9c465866` expands the operand at line 932 and calls `redir_open` at 949 in `do_redirection_internal`. See also `add_undo_redirect` at 1296 for the saved descriptor.

## How I measured

- Linux 6.18.64, x86_64, AMD EPYC 9V74, four CPU equivalents of cgroup quota. Python 3.12.14, strace 6.13, rustc 1.101.0 (4fe83d837), Cargo 1.101.0. Each release binary was built from a clean checkout with the repository profile (optimization level 3, LTO enabled, one codegen unit). Rust integration suites used the default test profile, serial per target.
- [bench.py](verify-pr5478/bench.py) writes LF script files and fixtures outside the measured interval. Each shell runs a counted loop, exits immediately on read failure, and prints the count and final fields. The driver rejects any wrong output, nonempty stderr or nonzero status. Each invocation includes process startup, parsing, the loop and teardown. Fixtures are small and warm. This measures repeated opens of cached files.
- Child CPU is the change in user plus system time from `getrusage(RUSAGE_CHILDREN)`. Wall time uses `perf_counter_ns`. All samples are retained. Each round shuffles shapes and runs the three revisions consecutively for a shape, using all six revision orders equally. Each revision and shape gets one untimed warmup per batch and mode. No timing uses strace.
- The custom scripts invoke Rubash directly with `LC_ALL=C`, `PATH=/usr/bin:/bin` and a temporary HOME. They compare Rubash revisions. The existing `issue4332` sleep timing test includes a host control, **UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)** at `/bin/bash`. No system-shell result is used as a semantic reference.

| Shape | Loop body before the failure guard | Input or setup |
| --- | --- | --- |
| plain | `read x < data` | First of two records |
| explicit0 | `read x 0< data` | Explicit fd 0 |
| raw | `read -r x < raw` | Literal backslash |
| char | `read -n 1 x < data` | First byte is ASCII |
| csv | `IFS=, read -r a b c < csv` | Three fields |
| kv | `IFS== read -r k v < kv` | Key and value |
| quoted | `read x < "$p"` | `p='two words'` |
| nul | `read -r -d '' x < nul` | NUL-terminated record |
| stdin | `read -r x` | Control, `exec < stream` once |
| fd9 | `read -r -u 9 x` | Control, `exec 9< stream` once |
| heredoc | `read -r x <<'END'` | Control, one-line here-document |

## Release timings

Each revision column shows **median child CPU / median elapsed time in milliseconds for 2,000 reads**. Percentages use the ratio of CPU medians, `100 × (head / reference − 1)`. Wins count rounds in which head used less CPU than main for that shape. These are independent scripts built from the PR's workload descriptions. They do not assume the author's iteration counts or debug timings.

The pinned runner used logical CPU 2 after builds and other tests ended. I first ran 12 timed rounds per shape and revision per mode. The here-document control changed by +14.9% in one mode and −16.0% in the other, so I added 24 rounds in each mode in reverse batch order. The tables pool **all 36 rounds** per cell. The [read-only samples](verify-pr5478/ro.csv) and [read/write samples](verify-pr5478/rw.csv) give the run order, CPU microseconds and wall nanoseconds. [summarize.py](verify-pr5478/summarize.py) verifies complete, balanced blocks and computes the medians.

### Read-only /dev/null inherited on fd 0

| Shape | Main ms | Base ms | Head ms | CPU vs main | CPU vs base | Wins vs main |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| plain | 81.331 / 84.036 | 78.874 / 81.375 | 57.692 / 58.795 | -29.1% | -26.9% | 32/36 |
| explicit0 | 75.107 / 75.639 | 73.781 / 74.346 | 64.993 / 66.328 | -13.5% | -11.9% | 25/36 |
| raw | 76.882 / 78.335 | 74.723 / 76.014 | 55.754 / 57.074 | -27.5% | -25.4% | 32/36 |
| char | 83.005 / 84.473 | 84.137 / 84.911 | 54.348 / 54.918 | -34.5% | -35.4% | 35/36 |
| csv | 94.210 / 95.938 | 95.630 / 97.017 | 73.703 / 74.901 | -21.8% | -22.9% | 30/36 |
| kv | 99.170 / 99.664 | 91.710 / 92.417 | 70.155 / 71.009 | -29.3% | -23.5% | 34/36 |
| quoted | 89.376 / 89.963 | 79.772 / 81.004 | 70.460 / 71.033 | -21.2% | -11.7% | 29/36 |
| nul | 74.702 / 76.859 | 76.022 / 77.196 | 56.710 / 57.333 | -24.1% | -25.4% | 34/36 |
| stdin | 25.173 / 25.883 | 26.596 / 27.116 | 24.352 / 25.058 | -3.3% | -8.4% | 22/36 |
| fd9 | 27.997 / 28.908 | 26.096 / 27.783 | 28.186 / 29.403 | +0.7% | +8.0% | 20/36 |
| heredoc | 31.949 / 32.633 | 31.466 / 32.540 | 25.757 / 26.949 | -19.4% | -18.1% | 20/36 |

### Read/write /dev/null inherited on fd 0

| Shape | Main ms | Base ms | Head ms | CPU vs main | CPU vs base | Wins vs main |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| plain | 74.677 / 75.725 | 77.578 / 78.105 | 51.123 / 51.884 | -31.5% | -34.1% | 35/36 |
| explicit0 | 80.626 / 81.938 | 81.190 / 82.363 | 64.400 / 64.889 | -20.1% | -20.7% | 30/36 |
| raw | 79.222 / 80.539 | 73.791 / 74.246 | 46.986 / 48.600 | -40.7% | -36.3% | 32/36 |
| char | 80.677 / 83.951 | 82.887 / 83.529 | 58.886 / 60.674 | -27.0% | -29.0% | 32/36 |
| csv | 93.560 / 94.119 | 98.044 / 101.852 | 69.924 / 71.183 | -25.3% | -28.7% | 33/36 |
| kv | 98.450 / 99.112 | 95.608 / 96.141 | 66.085 / 68.184 | -32.9% | -30.9% | 36/36 |
| quoted | 80.623 / 82.527 | 85.472 / 86.937 | 64.595 / 65.220 | -19.9% | -24.4% | 33/36 |
| nul | 83.872 / 84.494 | 76.352 / 76.827 | 57.325 / 58.413 | -31.7% | -24.9% | 33/36 |
| stdin | 26.872 / 27.449 | 26.103 / 27.666 | 24.647 / 25.330 | -8.3% | -5.6% | 23/36 |
| fd9 | 25.849 / 26.397 | 25.280 / 25.917 | 22.808 / 23.521 | -11.8% | -9.8% | 19/36 |
| heredoc | 26.255 / 27.555 | 27.556 / 28.070 | 26.261 / 27.179 | +0.0% | -4.7% | 19/36 |

For plain `read`, head also beat **base** in 32/36 read-only rounds and 35/36 read/write rounds. As a sensitivity check, taking the median of the 36 individual paired CPU changes against main gives −29.0% and −31.9% for plain. All eight reopen shapes improved in both modes, with at least 25/36 wins apiece against main and against base.

Control medians moved, too. The largest apparent control improvement (read-only heredoc, −19.4%) had only 20/36 wins and fell to −7.6% by the paired calculation. Its read/write median barely moved. Host variability makes the exact percentage less portable than the consistent direction and the independently observed reduction in opens.

## File operations and descriptor lifetime

`bench.py --trace -n 5` follows all threads with `strace -f -qq -yy`. It counts successful target opens by resolved path, successful closes of descriptors pointing at that path and successful stat-family calls with the target pathname. These counts exclude unrelated startup I/O and descriptor-only metadata queries. The two inherited stdin modes gave identical counts. Entries below are totals per five-read script in the order **opens / closes / pathname stats**.

| Shape | Main | Base | Head |
| --- | ---: | ---: | ---: |
| plain | 10 / 10 / 15 | 10 / 10 / 15 | 5 / 5 / 5 |
| explicit0 | 10 / 10 / 15 | 10 / 10 / 15 | 5 / 5 / 5 |
| raw | 10 / 10 / 15 | 10 / 10 / 15 | 5 / 5 / 5 |
| char | 10 / 10 / 15 | 10 / 10 / 15 | 5 / 5 / 5 |
| csv | 10 / 10 / 15 | 10 / 10 / 15 | 5 / 5 / 5 |
| kv | 10 / 10 / 15 | 10 / 10 / 15 | 5 / 5 / 5 |
| quoted | 10 / 10 / 15 | 10 / 10 / 15 | 5 / 5 / 5 |
| nul | 10 / 10 / 15 | 10 / 10 / 15 | 5 / 5 / 5 |
| stdin | 2 / 3 / 1 | 2 / 3 / 1 | 2 / 3 / 1 |
| fd9 | 2 / 3 / 1 | 2 / 3 / 1 | 2 / 3 / 1 |
| heredoc | No target file | No target file | No target file |

The controls with `exec` include setup and closing duplicated descriptors. The PR's libc-wide close and allocation totals have a different scope. I measured the target file and did not instrument the allocator.

[fd_watch.py](verify-pr5478/fd_watch.py) pauses a live child after `exec < in`, after `read x < data` and after `read y < data`. Rubash first lists the entries it judges `-ef in`. The parent then checks the same PID's kernel descriptors by inode. All three independent release runs per revision agreed.

| Observer and revision | Before | After x | After y |
| --- | --- | --- | --- |
| Rubash on main and base | 0 | 0, 255 | 0, 253 |
| Parent on main and base | 0 | 255 | 253 |
| Rubash on head | 0 | 0 | 0 |
| Parent on head | 0 | 0 | 0 |

Main and base report a second match to the script. The kernel actually has **one moved handle**, with fd 0 absent after each read. The trace records `dup2(0, 255)`, `close(0)`, then `dup2(255, 253)`. On head the handle stays at 0 and both observers agree. No snapshot showed a lingering descriptor for `data`. The final unredirected read returned `a` in all runs. This verifies the user-visible fix and qualifies the description of a kernel leak.

## Byte-exact behavior

[probes.py](verify-pr5478/probes.py) runs 24 separate `probe.sh` files. Each tuple is **stdout, stderr, exit status** with Python byte literals. Main and base matched throughout. For each revision the traced run matched the untraced run, and the two debug binaries gave the same observations as their respective release builds.

| Probe | Main and base | Head |
| --- | --- | --- |
| stdin, three counts then values | `b'1\n2\n2\none one a\n', b'', 0` | `b'1\n1\n1\none one a\n', b'', 0` |
| limit8, read/write null stdin | `b'\n', b'', 1` | `b'one\n', b'', 0` |
| limit8_in, `exec < in` before limit | `b'/a\n', b'', 1` | `b'one/a\n', b'', 0` |
| limit8_ro, read-only null stdin | `b'one\n', b'', 0` | `b'one\n', b'', 0` |
| limit8_file, inherited regular file | `b'one\n', b'', 0` | `b'one\n', b'', 0` |
| limit8_pipe, inherited empty pipe | `b'one\n', b'', 0` | `b'one\n', b'', 0` |

The `ulimit -n 8` cases save the read status, print the values, then exit with that status. In both failures, main and base attempted `F_DUPFD_CLOEXEC` with a minimum fd of 10 twice and got `EINVAL` twice. Head had no such failures. Python's `subprocess.DEVNULL` opens read/write here. Redirecting the parent with a read-only handle hides that particular main failure.

### Neighboring cases

All 18 remaining cases gave the following identical triples on main, base and head. Nonzero statuses below are deliberately exercised EOF or error paths. The checks include shared offsets, a function shadowing the builtin, a subscript side effect and invalid UTF-8, plus a single-writer FIFO and a successful loopback socket read.

| Probe and observation | Main = base = head |
| --- | --- |
| partial, no LF between two reads of original stdin | `b'a/no LF/b\n', b'', 1` |
| exact, `-N 5` crosses a newline | `b'<one\nt>\n', b'', 0` |
| binary, invalid byte before NUL | `b'hi\xff', b'', 0` |
| symlink, regular-file link | `b'one\n', b'', 0` |
| alias, fd 7 shares the original offset | `b'a/one/b/c\n', b'', 0` |
| shadow, function then `command read` | `b'fn/one\ncmd/other\n', b'', 0` |
| subscript, filename array with post-increment | `b'1/one\n', b'', 0` |
| tilde, `~/data` expansion | `b'one\n', b'', 0` |
| ambiguous, two glob matches | `b'kept\n', b'probe.sh: line 2: glob.*: ambiguous redirect\n', 1` |
| nounset, unbound filename under `set -u` | `b'', b'probe.sh: line 2: missing: unbound variable\n', 1` |
| missing, failed open preserves value | `b'kept\n', b'probe.sh: line 2: missing: No such file or directory\n', 1` |
| directory, read error | `b'', b'probe.sh: line 1: read: 0: read error: Is a directory\n', 1` |
| closed, restore previously closed fd 0 | `b'one\n', b'probe.sh: line 3: read: 0: read error: Bad file descriptor\n', 1` |
| multi, last input redirect wins | `b'other/a\n', b'', 0` |
| nonread, `exec 6< data` and `/bin/cat < alt` | `b'other\none/two\n', b'', 0` |
| null, EOF and restored stdin | `b'/a\n', b'', 1` |
| fifo, timed read and restored stdin | `b'pipe/a\n', b'', 0` |
| loopback, local `/dev/tcp` and restored stdin | `b'local/a\n', b'', 0` |

## Test evidence

These are **passed / failed** counts. No tests were ignored. The PR adds `tests/issues_5000_5199/read_input_redirect_single_open.rs` as a nested module and registers it in `tests/issues_4200_4299.rs`. I ran the native targets. For the direct comparison, I copied exactly those two PR files into a separate main test checkout. Both files compared byte-for-byte with head, and `src/` had an empty diff. I checked the 723 test names matched before comparing results.

| Run | Current main | PR head |
| --- | ---: | ---: |
| Native `issues_4200_4299` | 716 / 4 of 720 | 715 / 8 of 723 |
| `issues_4200_4299` with identical PR test files | 715 / 8 of 723 | 715 / 8 of 723 |
| New module only, separate filtered runs | 1 / 2 | 3 / 0 |
| Additional `compat_redir` target | 52 / 0 | 49 / 0 |

The first two head counts refer to the same run. The focused tests are included in it. Main's extra three `compat_redir` tests come from `redir_exec_parked_fd.rs` added after the branch point. The installed strace worked for the open-count tests.

The first unmodified main job hit its 600-second build-plus-test limit with 705 of 720 tests completed. I used the test binary's `--list`, reran the entire 11-test `issue5558` module and selected the other seven unfinished tests by exact name. I deduplicated by name using the completed module run, checked all 720 names and counted no interrupted case as a pass. Both 723-test runs finished in one invocation each.

| New test | Main with PR tests | Head |
| --- | --- | --- |
| `read_opens_its_input_file_once` | Fail, inotify saw 2 opens on the first literal case | Pass, all four cases |
| `read_leaves_one_descriptor_on_the_shells_stdin` | Fail, counts 1 → 2 → 2 | Pass, counts 1 → 1 → 1 |
| `unread_input_file_is_closed_with_the_command` | Pass | Pass |

### Why the equal failure totals differ

The following table accounts for all failures outside the new module. A dash means the test passed in that column. The diagnostic sleep comparison in #4332 uses **UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**.

| Failing case | Native main | Main with PR tests | Head |
| --- | --- | --- | --- |
| #4332 `spawn_loop_pays_no_wait_quantum` | Fail | Fail | Fail |
| #4332 `sequential_short_sleeps_pay_no_wait_quantum` | — | Fail | — |
| #5558 `brace_group_loop_printf_dies_141` | Timeout | Timeout | Timeout |
| #5558 `nested_subshell_broken_pipe_does_not_abort_enclosing_group` | Timeout | Timeout | Timeout |
| #5558 `stage_exit_trap_broken_pipe_does_not_abort_parent_script` | Timeout | Timeout | Timeout |
| #5558 `nested_subshell_runs_exit_trap_on_broken_pipe` | — | Timeout | Timeout |
| #4682 `issue4682_exp8_compound_indexed_subscript_strips_gnu_ctlesc` | — | — | Fail |
| #4894 `issue4894_read_t0_closed_empty_and_consumed_pipes_return_zero` | — | — | Fail |
| #5080 `issue5080_external_stage_streams_before_exit` | — | — | Timeout |

### Follow-up runs

The initial debug suites overlapped with compilation. I retained their failure counts and checked the differences separately.

- **#4682** passed on current main. On both head and the untouched common ancestor it returned status 0 where the test expects 1 for `var=$'x\001y\177z'; declare -a array='([$var]=1)'`. The base's focused Cargo run was 0 passed / 1 failed. A separate run of the whole three-test source against each release shell returned 3/0 on main, 2/1 on base and 2/1 on head. The mismatch predates the PR.
- **#4894** printed `empty_eof=1:unset` instead of `empty_eof=0:unset` once on head. The consumed and nonempty pipe results matched. Isolated debug reruns passed 10/10 on each revision. This case has a 50 ms sleep and no file redirect.
- **#5080** checks whether an external pipeline stage delivers output before exit. It hit its 10-second timeout on head. During compilation the exact test passed 9/10 retries on main and 5/10 on head. Each retry failure was a timeout. These ordered batches alone cannot isolate a revision effect.

After compilation and all other suites had ended, I replayed the union of the 11 failing test names on the same debug test executables, one test per process with `--exact`. I alternated revision order and ran #5080 six times per revision. It passed **6/6 on each**. #4894, the four #5558 cases and the #4332 sleep test passed on both. The #4332 spawn threshold still failed on main. Main also failed the two new regression tests again. Head failed only #4682. The retries explain why I did not treat the under-load pipe results as proof of a regression. They cannot exclude an intermittent issue.

[recheck.sh](verify-pr5478/recheck.sh) builds a small `rustc --test` driver importing the PR's three tests and the complete five modules containing other failures. It checks that those five source files are identical on all three revisions, then points `CARGO_BIN_EXE_rubash` at each clean release executable. This supplementary run has a minimal environment and runs the same 30 tests serially. It is separate from the full Cargo counts above.

| Shell | Passed | Failed | Failures |
| --- | ---: | ---: | --- |
| Main | 28 | 2 | New open-count and stdin tests |
| Base | 27 | 3 | Same two and #4682 |
| Head | 29 | 1 | #4682 |

The #4332 and #5558 timing checks and both #4894 and #5080 pipe checks passed on all three release binaries. I found no repeatable regression attributable to this patch in these checks. This verdict covers Linux with default features. Windows FIFO markers, macOS, physical terminals, allocator counts and the full repository suite were outside this verification.

## Diagnostic debug runs

I exercised the harness on unoptimized binaries before the release runs. Main ran first, then head, while other builds and tests were running. These were five timed repetitions of 150 reads per cell with one warmup, in separate batches using read/write null stdin. Even the unrelated controls shifted substantially. I based the performance verdict on the interleaved release runs after compilation. The debug pilot used the version of `bench.py` in `a7bba5d79`, with `-n 150 -r 5` and one binary at a time.

| Shape | Main CPU / wall (ms) | Head CPU / wall (ms) |
| --- | ---: | ---: |
| plain | 315.961 / 330.713 | 382.068 / 610.155 |
| explicit0 | 116.770 / 124.575 | 492.127 / 830.316 |
| raw | 151.949 / 153.727 | 281.866 / 459.397 |
| char | 225.550 / 226.495 | 359.202 / 639.427 |
| csv | 259.806 / 263.479 | 469.255 / 868.401 |
| kv | 150.818 / 152.283 | 500.336 / 619.444 |
| quoted | 152.027 / 157.634 | 351.894 / 537.218 |
| nul | 162.314 / 162.465 | 387.642 / 514.476 |
| stdin | 123.410 / 131.200 | 184.656 / 276.146 |
| fd9 | 70.656 / 73.238 | 81.018 / 116.109 |
| heredoc | 151.734 / 164.362 | 283.274 / 456.274 |

## Reproduction

Run from the report branch on Linux with Cargo, the locked dependencies, Python 3, procfs and strace available. Use an allowed CPU in place of 2 if necessary. The paths below create disposable worktrees and keep the report checkout clean. The exact head and main are pinned in case the remote advances.

```sh
export PATH="$HOME/.cargo/bin:$PATH"
git fetch origin main
git fetch origin pull/5478/head
D="$PWD/cloud-reports/verify-pr5478"
W=$(mktemp -d)
git worktree add --detach "$W/main" 305f14c0d43e6380fdd6825da6b3515f0367f0a2
git worktree add --detach "$W/base" ed75a0057739228cd9daff0b05e2ec3e850d9726
git worktree add --detach "$W/head" ef7859dc22e10265d95ee92ec69d16c622cdbb98
unset BASH_ENV WINUXSH_ROOT
for rev in main base head; do
    (cd "$W/$rev" && cargo build --locked --offline --release --bin rubash) || exit 1
    bin="$W/$rev/target/release/rubash"
    "$bin" --version
    python3 "$D/probes.py" "$bin" > "$W/$rev.json"
    python3 "$D/probes.py" "$bin" --trace-dir "$W/$rev-traces" > "$W/$rev-traced.json"
    cmp "$W/$rev.json" "$W/$rev-traced.json"
    python3 "$D/fd_watch.py" "$bin"
done
set -- main="$W/main/target/release/rubash" base="$W/base/target/release/rubash" head="$W/head/target/release/rubash"
python3 "$D/bench.py" --trace -n 5 "$@"
python3 "$D/bench.py" --trace --read-only -n 5 "$@"
taskset -c 2 python3 "$D/bench.py" --read-only -n 2000 -r 12 "$@" > "$W/ro-first.csv"
taskset -c 2 python3 "$D/bench.py" -n 2000 -r 12 "$@" > "$W/rw-first.csv"
taskset -c 2 python3 "$D/bench.py" -n 2000 -r 24 "$@" > "$W/rw-more.csv"
taskset -c 2 python3 "$D/bench.py" --read-only -n 2000 -r 24 "$@" > "$W/ro-more.csv"
for mode in ro rw; do
    { cat "$W/$mode-first.csv"; awk -F, 'BEGIN{OFS=","} NR>1{$2+=12;print}' "$W/$mode-more.csv"; } > "$W/$mode.csv"
    python3 "$D/summarize.py" < "$W/$mode.csv"
done

git worktree add --detach "$W/main-tests" 305f14c0d43e6380fdd6825da6b3515f0367f0a2
for rev in main-tests head; do
    (cd "$W/$rev" && timeout 1500 cargo test --locked --offline --test issues_4200_4299 -- --test-threads=1)
    (cd "$W/$rev" && timeout 300 cargo test --locked --offline --test compat_redir -- --test-threads=1)
done
git -C "$W/main-tests" restore --source=ef7859dc2 --worktree -- \
    tests/issues_4200_4299.rs tests/issues_5000_5199/read_input_redirect_single_open.rs
(cd "$W/main-tests" && timeout 1500 cargo test --locked --offline --test issues_4200_4299 -- --test-threads=1)
for rev in main-tests head; do
    (cd "$W/$rev" && timeout 300 cargo test --locked --offline --test issues_4200_4299 read_input_redirect_single_open:: -- --test-threads=1)
done
sh "$D/recheck.sh" "$W"
```

The two tests that expose the bug deliberately fail against main. The module is nested in the integration target, so running it requires the registration in `tests/issues_4200_4299.rs`.
