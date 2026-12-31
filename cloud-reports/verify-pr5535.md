# Independent verification of rubash [#5535](https://github.com/unixwin/rubash/pull/5535)

**Verdict — FAIL.** The listings are faster, but the PR fails its promise of unchanged behavior. Head changes a script's exit status from 0 to 1 after a named `shopt -q` query with inherited `extdebug`. It also changes stderr on `/dev/full`. Both differences reproduce against the exact merge base as well as current main.

- **Performance.** Across 36 interleaved measurements per build, the six listing workloads in the PR were **1.24×–3.07× faster** than main by median. For 500 plain listings to `/dev/null`, the median fell from **32.811 ms to 15.181 ms**. Bare `-q` was effectively flat.
- **Correctness.** Of 48 differential probes, 39 matched and 9 differed. Six differences involve failed writes and three involve the same argument-capture change. All 952 listing checks per build matched the named queries and agreed across revisions.
- **Tests.** All 86 distinct selected Rust tests passed on both main and head. None caught the two differences below.

## Revisions and scope

| Label | Git commit | Role |
| --- | --- | --- |
| main | `305f14c0d43e6380fdd6825da6b3515f0367f0a2` | Current `origin/main` at fetch, also checked with `git ls-remote` |
| base | `ae6bab4bb7b390ee767cba1c9457f844d78c3b97` | Merge base and parent of the PR's first commit |
| head | `f7e2f733cecf712a62ffed775bdaa300edb99561` | Fetched with `git fetch origin pull/5535/head`, matched GitHub's PR head |

I read the description and the complete three-dot diff before building. Both PR commits are included. Main has 39 commits beyond the merge base. None changes the three files in the PR. The extra base comparison isolates the patch from those intervening changes. All comparisons here are between standalone rubash builds. This is a performance review with a behavior-preservation check. The move-purity check does not apply to this performance patch.

The diff changes `src/builtins/shopt/mod.rs`, `src/builtins/shopt/support.rs` and `src/executor/option_builtins.rs` (+129/−15). On main, a plain listing calls `option_enabled` per row. A filter checks each row and checks matching rows again when printing. Each nonempty write to `OrderedChunkWriter` copies bytes into a separate chunk. At head, the renderer reads the bitmap, applies live and aliased values, builds a string and calls `write_all` once per listing. The new executor branches return before construction of the ordered log. They still use a `Vec` for output. I did not instrument allocations or system calls.

## Behavior changes

### A read-only query can change a later exit status

Run a file named `case.sh` with no script arguments and `BASHOPTS=extdebug` in the child environment. The [probe runner](verify-pr5535/probes.py) sets this directly. For a standalone reproduction use `env -i PATH=/usr/bin:/bin LC_ALL=C TERM=dumb HOME="$PWD" BASHOPTS=extdebug "$binary" --noprofile --norc case.sh` with the absolute path to a tested rubash binary.

```sh
set -- left right
shopt -q cmdhist
set -- after
shopt -u extdebug
[[ ${BASH_ARGV[0]} == after ]]
```

In `debug_exit`, both streams are empty on all three revisions. Main and base exit **0**. Head exits **1**. Without the import, all three exit 0 (`exit_control`). The final test determines the script status. Replacing that line with `declare -p BASH_ARGC BASH_ARGV` gives `debug_named`. All three now exit 0 with empty stderr. Exact stdout follows, including a final LF in each case.

**Main and base**

```text
declare -a BASH_ARGC=([0]="1")
declare -a BASH_ARGV=([0]="after")
```

**Head**

```text
declare -a BASH_ARGC=([0]="2")
declare -a BASH_ARGV=([0]="right" [1]="left")
```

Querying disabled `dotglob` produces the same divergence (`debug_off`). Replacing the query with `:` leaves `after` on all revisions. Bare `-q`, a plain `-p` listing and the longer `-q -- cmdhist` form all retain `right left` on all revisions. The runtime `shopt -s extdebug` case also agrees. These controls isolate the change to a named fast query with an imported flag and an uninitialized argument frame.

At [head, option_builtins.rs lines 125–134](https://github.com/unixwin/rubash/blob/f7e2f733cecf712a62ffed775bdaa300edb99561/src/executor/option_builtins.rs#L125-L134) the existing named query gained `latch_extdebug_bash_argv()`. It can capture the positional arguments before the second `set --`. The main branch returns without doing this. The duplicate helper calls on bare `-q` at lines 93–94 are redundant. [The initialization guard](https://github.com/unixwin/rubash/blob/f7e2f733cecf712a62ffed775bdaa300edb99561/src/executor/dynamic_arrays/views_and_stack/frame_stack.rs#L109-L133) makes the second initialization a no-op. No difference was observed for bare `-q`.

### Failed writes produce different stderr

For a one-line `case.sh` containing `shopt >/dev/full`, stdout is empty and status is 1 on every revision. The entire stderr is the following 61-byte sequence repeated **762 times** on main and base, **once** on head. The escaped newline represents one LF.

```text
case.sh: line 1: shopt: write error: No space left on device\n
```

| Command before `>/dev/full` | Main and base copies | Head copies |
| --- | ---: | ---: |
| `shopt` | 762 | 1 |
| `shopt -p` | 295 | 1 |
| `shopt -s` | 149 | 1 |
| `shopt -u` | 613 | 1 |
| `shopt cmdhist` | 17 | 1 |
| `shopt -s -p --` | 65 | 1 |
| `shopt -o` (control) | 311 | 311 |
| `shopt -q` (silent, status 0) | 0 | 0 |

All non-silent rows had status 1. Main's [ordered writer](https://github.com/unixwin/rubash/blob/305f14c0d43e6380fdd6825da6b3515f0367f0a2/src/executor/trap_stack_builtins.rs#L148-L154) records each nonempty fragment separately. The [output loop](https://github.com/unixwin/rubash/blob/305f14c0d43e6380fdd6825da6b3515f0367f0a2/src/executor/redirection/buffered_output/mod.rs#L354-L476) can report an error for each chunk. Head writes one buffer. Even the named and split-flag cases, which still use the log, now have one chunk for the output they produce. Reducing the error flood may be desirable, but it contradicts the claimed byte parity on this sink.

**Recommendation.** Preserve the old named-query behavior or explicitly review that change separately. Add regression coverage for inherited `extdebug` and specify the intended error count on a failing sink. The vendored `third_party/bash/builtins/shopt.def` separates `list_shopts` (lines 501–534) from `shopt_set_debug_mode` (lines 618–626). The verdict here tests preservation against main and makes no GNU compatibility certification.

## Release performance

I built each revision in its own clean, detached worktree with `RUSTFLAGS="-D warnings" cargo build --frozen --release --bin rubash`. Each build completed and reported its expected release commit. Cargo warned about redundant homepage fields in the manifests. All three used rubash 1.5.10, the same lockfile, the repository release profile (optimization 3, LTO, one codegen unit), rustc 1.101.0 (`4fe83d837`), Cargo 1.101.0 and Linux 6.18.64 x86_64 on an AMD EPYC 9V74. The [benchmark runner](verify-pr5535/benchmark.py) used Python 3.12.14 and CPU 2 after compilation and Rust tests had finished.

| Revision | Release executable SHA-256 |
| --- | --- |
| main | `704c7bb05e00ef447075c8f8b524cdda85f6eecd037aa58a910e1b741a6c367c` |
| base | `b9ed44c0e6de10a1261c82badc206ebe4cc57fec6522b9419d6de3750bb38dfd` |
| head | `2ef8d5ca1bf85399831c8baf7bc6f25d2dbc05fda7e7bf2261db25f531e73c72` |

I reconstructed the first seven shapes from the PR's workload descriptions. The exact loop scripts are in the runner. Each sample times one fresh rubash process running a counted arithmetic loop, using `perf_counter_ns` around the process call. It includes startup, parsing, redirects, the loop, an error guard on each call and printing the final counter. Capture also prints the final captured value. The populated case first enables `dotglob nullglob extglob globstar assoc_expand_once checkhash xpg_echo`. File checks run outside the timer. Every invocation returned 0, had empty stderr and reported the expected iteration count. Capture and truncation matched the plain listing. FD 3 held exactly 500 concatenated copies (732,500 bytes).

**All times are absolute medians in milliseconds per process.** Main solo is the [initial five-run baseline](verify-pr5535/baseline.csv). The other three columns use the [36 interleaved rounds](verify-pr5535/times.csv) per revision and shape. I ran 12 rounds, then 24 more after observing substantial variation. Within each batch there was one uncounted warm-up per shape and revision, then a seeded shuffle of all six possible revision orders per six rounds. Each order occurred six times overall. Both ratios divide the corresponding interleaved median by head's median, using unrounded times. No samples were dropped.

| Loop body | Calls | Main solo ms | Main ms | Base ms | Head ms | Main / head | Base / head |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `shopt >/dev/null` | 500 | 28.275 | 32.811 | 34.451 | 15.181 | 2.16× | 2.27× |
| `shopt -u >/dev/null` | 500 | 33.759 | 29.136 | 27.173 | 14.888 | 1.96× | 1.83× |
| `shopt >listing` (truncate each time) | 500 | 1269.787 | 756.847 | 681.642 | 246.859 | 3.07× | 2.76× |
| `shopt -p >/dev/null` | 500 | 35.075 | 20.388 | 20.624 | 13.766 | 1.48× | 1.50× |
| `shopt -s >/dev/null` | 500 | 19.026 | 20.918 | 19.002 | 16.897 | 1.24× | 1.12× |
| `value=$(shopt)` | 200 | 51.984 | 69.434 | 64.940 | 25.739 | 2.70× | 2.52× |
| `shopt -o >/dev/null` (control) | 500 | 23.900 | 26.379 | 21.999 | 24.425 | 1.08× | 0.90× |
| `shopt -sp >/dev/null` | 500 | 13.972 | 17.887 | 18.701 | 14.614 | 1.22× | 1.28× |
| `shopt -ps >/dev/null` | 500 | 13.628 | 16.117 | 14.345 | 13.295 | 1.21× | 1.08× |
| `shopt -up >/dev/null` | 500 | 17.530 | 19.532 | 20.946 | 13.095 | 1.49× | 1.60× |
| `shopt -pu >/dev/null` | 500 | 16.794 | 20.625 | 19.754 | 14.191 | 1.45× | 1.39× |
| `shopt -q` | 500 | 8.075 | 8.437 | 8.338 | 8.465 | 1.00× | 0.99× |
| `shopt >/dev/null` after seven enables | 500 | 31.934 | 38.349 | 39.072 | 15.179 | 2.53× | 2.57× |
| `shopt >&3` (open once) | 500 | 416.014 | 333.238 | 322.264 | 14.552 | 22.90× | 22.15× |
| `shopt -q cmdhist` | 500 | 9.329 | 10.057 | 9.290 | 9.770 | 1.03× | 0.95× |
| `:` (loop control) | 500 | 9.787 | 8.509 | 8.554 | 8.573 | 0.99× | 1.00× |

There is visible host noise. Plain main ranged from 22.71 to 186.78 ms, and plain head from 9.36 to 149.74 ms. Head still beat main in 35 of 36 paired rounds for plain listings, 36 for `-u`, 35 for repeated truncation, 32 for `-p`, 28 for `-s` and 35 for capture. For the `-o` and empty-loop controls, head was faster in only 16 and 17 rounds respectively. I would not interpret small differences on the quiet paths or controls as reliable gains. The large FD 3 change is specific to an already-open file. The single buffer lets the executor use its direct file-descriptor write path. The timings include all of these changes together and cannot assign separate speedups to the bitmap, formatting and dispatch changes.

## Differential evidence

I compared the original stdout bytes, stderr bytes, exit status and any `sink` file. The table uses **status / stdout bytes / stderr bytes**. “Equal” means a byte comparison passed. Main and base agreed for every case. [Per-revision lengths and SHA-256 digests](verify-pr5535/probes.csv) identify the captured bytes. The [scripts and invocation flags](verify-pr5535/probes.py) define each case. On both main and head, the debug build reproduced its corresponding release results byte for byte.

| Case in the runner | Main and base | Head | Comparison |
| --- | ---: | ---: | --- |
| `plain` | 0/1465/0 | 0/1465/0 | equal |
| `portable` | 0/1247/0 | 0/1247/0 | equal |
| `set` | 0/312/0 | 0/312/0 | equal |
| `unset` | 0/1153/0 | 0/1153/0 | equal |
| `sp` | 0/293/0 | 0/293/0 | equal |
| `ps` | 0/293/0 | 0/293/0 | equal |
| `up` | 0/954/0 | 0/954/0 | equal |
| `pu` | 0/954/0 | 0/954/0 | equal |
| `quiet` | 0/0/0 | 0/0/0 | equal |
| `minus_o` | 0/542/0 | 0/542/0 | equal |
| `capture` | 0/1465/0 | 0/1465/0 | equal |
| `views` | 0/3955/0 | 0/3955/0 | equal |
| `compat` | 0/1586/0 | 0/1586/0 | equal |
| `bad_name` | 1/34/66 | 1/34/66 | equal |
| `conflict` | 1/0/74 | 1/0/74 | equal |
| `full` | 1/0/46482 | 1/0/61 | **stderr differs** |
| `full_portable` | 1/0/17995 | 1/0/61 | **stderr differs** |
| `full_set` | 1/0/9089 | 1/0/61 | **stderr differs** |
| `full_unset` | 1/0/37393 | 1/0/61 | **stderr differs** |
| `full_named` | 1/0/1037 | 1/0/61 | **stderr differs** |
| `full_split` | 1/0/3965 | 1/0/61 | **stderr differs** |
| `full_quiet` | 0/0/0 | 0/0/0 | equal |
| `full_control` | 1/0/18971 | 1/0/18971 | equal |
| `startup_minus` | 0/1465/0 | 0/1465/0 | equal |
| `startup_plus` | 0/1247/0 | 0/1247/0 | equal |
| `restricted` | 0/319/0 | 0/319/0 | equal |
| `split_flags` | 0/293/0 | 0/293/0 | equal |
| `repeat_flags` | 0/954/0 | 0/954/0 | equal |
| `width` | 1/77/0 | 1/77/0 | equal |
| `merge_streams` | 1/115/0 | 1/115/0 | equal |
| `redirect_fd` | 0/0/0 | 0/0/0 | equal (sink 1247 B) |
| `quiet_truncate` | 0/0/0 | 0/0/0 | equal (sink 0 B) |
| `closed` | 1/0/57 | 1/0/57 | equal |
| `missing_input` | 1/0/59 | 1/0/59 | equal |
| `pipe` | 0/319/0 | 0/319/0 | equal |
| `subshell` | 1/603/0 | 1/603/0 | equal |
| `import` | 0/1247/0 | 0/1247/0 | equal |
| `posix` | 0/683/0 | 0/683/0 | equal |
| `compat_array` | 0/53/85 | 0/53/85 | equal |
| `runtime_debug` | 0/74/0 | 0/74/0 | equal |
| `debug_list` | 0/77/0 | 0/77/0 | equal |
| `debug_quiet` | 0/77/0 | 0/77/0 | equal |
| `debug_named` | 0/66/0 | 0/77/0 | **stdout differs** |
| `debug_off` | 0/66/0 | 0/77/0 | **stdout differs** |
| `debug_slow` | 0/77/0 | 0/77/0 | equal |
| `debug_control` | 0/66/0 | 0/66/0 | equal |
| `debug_exit` | 0/0/0 | 1/0/0 | **status differs** |
| `exit_control` | 0/0/0 | 0/0/0 | equal |

### Neighboring cases with unchanged results

- **Startup and restriction.** Argumentless startup `-O` reproduced the plain listing and `+O` reproduced `shopt -p`. With `-r`, the enabled reusable list gained exactly `shopt -s restricted_shell`.
- **Alternate parsing.** Split `-s -p --` matched `-sp`, and repeated `-ppu --` matched `-pu`. With `2>&1`, the unknown-name diagnostic stayed between the valid `cmdhist` and `dotglob` rows. Names at and beyond the padding width kept the tab boundary.
- **Redirection and process state.** A quiet redirect truncated an existing file to zero bytes. Two filtered writes via FD 3 produced the enabled rows followed by the disabled rows. A closed stdout and a missing input each returned 1 with the same diagnostic on both revisions. Pipeline capture, subshell option isolation and POSIX mode transitions also matched.

### Full option table

The [matrix runner](verify-pr5535/matrix.py) discovered 59 names from main and checked 119 setups per revision in fresh processes. These comprised the default state plus an individual `-s` and `-u` attempt for each name. It queried all names as explicit operands, rebuilt the plain and reusable lines with independent padding and filtering, and compared the entire output of `shopt`, `-p`, `-s`, `-u`, `-sp`, `-ps`, `-up` and `-pu`. All 952 form checks per revision matched. Each setup also matched across all three builds. The [setup ledger](verify-pr5535/matrix.csv) records enabled and disabled counts and a digest of the concatenated named and listing output. This checks listing consistency even when a write request is ignored or two names share one option.

## Tests on both revisions

The PR edits no standalone test file and changes no test body. Of the three edited files, only `src/builtins/shopt/support.rs` defines tests inline. I ran those two tests explicitly. The `mod.rs` file includes an unchanged sibling `tests.rs` and has no inline tests of its own. The library filter exercises that sibling too. The five integration rows below are additional focused modules, each run through its containing Cargo test target.

| Scope | Main pass / fail | Head pass / fail |
| --- | ---: | ---: |
| `support.rs` inline tests, also included in the next row | 2 / 0 | 2 / 0 |
| `cargo test --lib shopt` | 22 / 0 | 22 / 0 |
| `tests/audit_regressions/audit_b4_shopt_regressions.rs` | 9 / 0 | 9 / 0 |
| `tests/compat_builtins/set_shopt_option_state_regressions.rs` | 20 / 0 | 20 / 0 |
| `tests/issues_1300_1499/issue1487_shopt_o_list_regressions.rs` | 1 / 0 | 1 / 0 |
| `tests/issues_2500_2699/issue2634_extdebug_bash_argc_sticky.rs` | 15 / 0 | 15 / 0 |
| `tests/issues_3900_4199/issue3909_startup_extdebug_bash_argc.rs` | 19 / 0 | 19 / 0 |
| **Distinct tests** | **86 / 0** | **86 / 0** |

The [test names and results](verify-pr5535/tests.csv) matched exactly, with zero ignored in the selected groups. The first main integration build hit a 480-second timeout before running tests. I reran it with more time and used the completed results. The [test runner](verify-pr5535/tests.sh) allows 1,500 seconds per Cargo invocation. Head also passed `cargo fmt -- --check`. The full repository suite was outside this focused run.

## Reproduction

Use a Linux checkout with the locked dependencies cached, Cargo on PATH and Python 3.10 or later. Run from the reporting branch. Each worktree and results path should be new. Pin to an allowed CPU on the machine running the timings.

```sh
set -eu
d="$PWD/cloud-reports/verify-pr5535"
w=$(mktemp -d)
mkdir -p "$PWD/target/issue-suites/results"
r=$(mktemp -d "$PWD/target/issue-suites/results/5535.XXXXXX")
git cat-file -e f7e2f733cecf712a62ffed775bdaa300edb99561^{commit} 2>/dev/null || git fetch origin pull/5535/head
git worktree add --detach "$w/main" 305f14c0d43e6380fdd6825da6b3515f0367f0a2
git worktree add --detach "$w/base" ae6bab4bb7b390ee767cba1c9457f844d78c3b97
git worktree add --detach "$w/head" f7e2f733cecf712a62ffed775bdaa300edb99561
for rev in main base head
do
    (
        cd "$w/$rev"
        RUSTFLAGS="-D warnings" cargo build --frozen --release --bin rubash
        sha256sum target/release/rubash
        if [ "$rev" != base ]; then sh "$d/tests.sh"; fi
    )
done
(cd "$w/head" && cargo fmt -- --check)
set -- "main=$w/main/target/release/rubash" "base=$w/base/target/release/rubash" "head=$w/head/target/release/rubash"
python3 "$d/benchmark.py" --cpu 2 --repeats 5 "$r/baseline.csv" "main=$w/main/target/release/rubash"
python3 "$d/benchmark.py" --cpu 2 --repeats 12 "$r/batch1.csv" "$@"
python3 "$d/benchmark.py" --cpu 2 --repeats 24 "$r/batch2.csv" "$@"
awk -F, 'BEGIN {OFS=","} NR==FNR {print; next} FNR>1 {$3+=12; print}' "$r/batch1.csv" "$r/batch2.csv" > "$r/times.csv"
python3 "$d/matrix.py" "$r/matrix.csv" "$@"
python3 "$d/probes.py" --raw "$r/raw" "$r/probes.csv" "$@"
```

The Python runners create LF script files, use `--noprofile --norc`, provide an empty stdin and set only `PATH=/usr/bin:/bin`, `TERM=dumb`, `LC_ALL=C` and a temporary `HOME`, plus explicit imports in the named probes. The startup listing cases take command-line flags alone. The probe runner exits nonzero on any difference. Exit 1 with nine reported differences is the observed result at these revisions. Its raw directory retains the scripts and each revision's original streams, statuses and redirected files.
