# Independent verification of rubash PR #5536

**PASS** for the history listing and bulk eviction optimizations. Listing the last 20 of 8,000 file-loaded entries 200 times fell from **124.626 ms to 11.128 ms**. Dropping 20,000 entries in one operation fell from **289.016 ms to 11.765 ms**. The merge-base comparison confirms both effects. All 171 selected tests passed on each revision and all 10 behavior probes matched byte for byte. I could not establish a consistent speedup for ordinary saves or the deletion control.

## Release benchmarks

I compared current main (`305f14c0d`) with PR head (`719f0153d`). Because main has advanced by 39 commits, I also measured their merge base (`ae6bab4bb`) to isolate the effect of the PR. Each time is a **median in milliseconds over 18 runs**. Speedups divide the indicated baseline median by the head median, using unrounded times. Wins count rounds in which head was faster than main. See the [individual times in nanoseconds and execution order](verify-pr5536/timings.csv).

| Workload | Main ms | Head ms | Main / head | Base ms | Base / head | Wins / 18 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `save_tail500` | 18.442 | 11.921 | 1.55× | 18.958 | 1.59× | 17 |
| `save_tail2000` | 57.534 | 33.797 | 1.70× | 56.480 | 1.67× | 16 |
| `save_full500` | 21.116 | 13.155 | 1.61× | 20.493 | 1.56× | 17 |
| `file_full500` | 12.423 | 7.900 | 1.57× | 11.585 | 1.47× | 16 |
| `file_tail500` | 15.530 | 8.061 | 1.93× | 17.583 | 2.18× | 18 |
| `file_tail2000` | 36.366 | 8.707 | 4.18× | 34.007 | 3.91× | 17 |
| `file_tail8000` | 124.626 | 11.128 | 11.20× | 133.102 | 11.96× | 18 |
| `stamped_tail2000` | 88.482 | 30.644 | 2.89× | 86.798 | 2.83× | 18 |
| `empty_tail8000` | 133.870 | 10.094 | 13.26× | 136.701 | 13.54× | 18 |
| `drop2500` | 10.814 | 6.770 | 1.60× | 10.909 | 1.61× | 16 |
| `drop5000` | 24.643 | 8.329 | 2.96× | 24.650 | 2.96× | 18 |
| `drop10000` | 79.765 | 8.040 | 9.92× | 76.376 | 9.50× | 18 |
| `drop20000` | 289.016 | 11.765 | 24.57× | 291.277 | 24.76× | 18 |
| `load20004` | 9.290 | 9.720 | 0.96× | 9.351 | 0.96× | 7 |
| `push500` | 23.197 | 20.020 | 1.16× | 22.054 | 1.10× | 11 |
| `push_unlimited` | 23.882 | 20.248 | 1.18× | 21.392 | 1.06× | 13 |
| `delete200` | 8.076 | 7.980 | 1.01× | 7.609 | 0.95× | 11 |

**Listing.** `save_` seeds with one `history -s` per item. `file_` loads the same numbered entries with one `history -r`. The suffix gives the number of entries. Tail workloads run `history 20` 200 times, except `empty_tail8000`, which calls `history 0` 200 times. `stamped_tail2000` reads fixed timestamps and displays their year. Full listings repeat 100 times after saves and 50 times after a file read.

With the output held at 20 lines per call, increasing file history from 500 to 8,000 entries multiplied main's time by 8.03 and head's by 1.38, including the larger initial read. The zero-output case still cost 133.870 ms on main. The allocation measurements below explain why. Even when every entry was printed, the PR was 1.57–1.61× faster than main.

**Bulk eviction.** Each `dropN` reads N + 4 records at unlimited size, sets `HISTSIZE=5`, saves a sentinel, then prints the five survivors. This evicts exactly N items in one call. Doubling from 10,000 to 20,000 evictions multiplied main time by 3.62 and head time by 1.46. Main's growth is consistent with repeated shifting of the whole suffix. On head, the largest drop took 11.765 ms including input and output, close to the 9.720 ms for reading and appending without trimming or listing. These are end-to-end measurements. The complexity argument comes from the source.

### Controls and repeatability

`load20004` is the no-trim control above. `push500` and `push_unlimited` save 2,000 entries under a 500-entry cap and with unlimited history respectively. `delete200` loads 500 entries and deletes position 1 repeatedly, 200 times. These scripts omit a final listing during timing.

The first run had a 0.430 ms slowdown on the load control. I ran a [separate 72-round repetition of all four controls](verify-pr5536/controls.csv) without replacing the original measurements. Times below are medians in ms. MAD is the median absolute deviation from each column's median, also in ms.

| Workload | Main ms | Head ms | Base ms | Main MAD | Head MAD | Head wins vs main / 72 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `load20004` | 9.907 | 9.716 | 9.977 | 1.349 | 1.297 | 37 |
| `push500` | 21.007 | 22.073 | 22.081 | 2.023 | 2.372 | 28 |
| `push_unlimited` | 20.670 | 20.768 | 21.516 | 1.847 | 1.807 | 35 |
| `delete200` | 7.379 | 7.668 | 7.467 | 1.106 | 1.177 | 38 |

All four main-versus-head differences changed direction in the repeat. The capped save was 1.066 ms slower than main in this run but nearly level with the merge base. Each difference was smaller than the corresponding MAD on both revisions. I found no consistent performance change in these controls.

### Timing method

I built standalone rubash 1.5.10 in separate clean Git worktrees using the locked release profile, optimization level 3, LTO, one codegen unit and `RUSTFLAGS="-D warnings"`. I verified the embedded revision and release profile in each executable's version banner. The machine ran Linux 6.18.64 x86-64 on an Intel Xeon Platinum 8573C. I used rustc 1.101.0 (4fe83d837), Cargo 1.101.0 and Python 3.12.14.

After compilation and tests ended, I pinned the driver and its children to CPU 2. Each workload had a separate output check, one excluded warm-up per binary, then all six execution orders repeated three times. The follow-up used each order twelve times. Each sample used a fresh rubash process. Python's `perf_counter_ns` measured launch through process exit, including script parsing, seeding, loop work and output to `/dev/null`. Fixture generation was outside the timer. No timed samples were discarded.

The child environment consisted of a temporary HOME, `PATH=/usr/bin:/bin`, `LC_ALL=C` and `TZ=UTC`. The driver rejected nonzero status or any stderr. Before timing each workload it captured and compared stdout against independently constructed bytes on all three builds. For mutations without visible output and the zero-count case, it appended a full listing only during that check. All 17 workload checks passed on all three builds. These scripts independently implement the described shapes, so the absolute timings are specific to this run.

## How much does one more listing allocate?

To separate the listing from startup and seeding, I used the repository's `alloc-counter` feature in separate debug builds. I loaded the same file, called `history 20` either 100 or 200 times and divided the counter difference by 100. These are process-wide increments per loop iteration, including shell dispatch. `alloc_count` counts allocations, while `alloc_bytes` includes reallocation requests. The byte counts measure cumulative requests. The [counter readings](verify-pr5536/allocations.csv) are independent of the release timings.

| History loaded | Main allocations | Head allocations | Main bytes | Head bytes |
| --- | ---: | ---: | ---: | ---: |
| 500 plain | 537 | 35 | 29,944 | 1,396 |
| 2,000 plain | 2,037 | 35 | 114,945 | 1,416 |
| 8,000 plain | 8,037 | 35 | 456,945 | 1,416 |
| 2,000 stamped, `%Y\|` | 4,397 | 395 | 151,705 | 16,756 |

At 2,000 entries the reduction is 2,002 allocations for plain records and 4,002 for stamped records. Those differences match two vector buffers, one copy per entry and, when populated, one copy per timestamp. The remaining 35 allocations in the plain case are constant across all three list lengths. The claim about removing full-list clones holds even though a listing still allocates.

## Neighboring behavior

The [complete captures](verify-pr5536/probes.json) include both revisions' stdout, stderr, exit status and the saved file where applicable. JSON strings round-trip as UTF-8 with whitespace and final newlines intact. The table gives **stdout bytes / stderr bytes / status**. Both nonzero cases deliberately exercise diagnostics. The release captures also matched the separate counter builds.

| Probe | Main | Head | What both revisions did |
| --- | --- | --- | --- |
| `joined_words` | 54 / 0 / 0 | 54 / 0 / 0 | Joined Unicode, empty and option-like words, preserving internal spaces, an embedded newline and a final tab. |
| `zero_recover` | 25 / 0 / 0 | 25 / 0 / 0 | A zero cap removed everything. Restoring capacity produced entries 4 and 5. |
| `read_new` | 42 / 0 / 0 | 42 / 0 / 0 | Repeating `-n` under a smaller cap kept c, d and e once each, with the correct years. |
| `multiline_tail` | 90 / 0 / 0 | 90 / 0 / 0 | Tail listings preserved a blank continuation line as timestamp display switched from empty to year to unset. |
| `attached_range` | 36 / 120 / 1 | 36 / 120 / 1 | After trimming, `-d3-4` left E and F. Invalid attached offsets 2 and 1 produced the same two line-numbered errors. |
| `custom_expansion` | 21 / 59 / 1 | 21 / 59 / 1 | With custom `histchars`, `@9999` failed but subsequent operands still printed `end` and `apple`. |
| `combined_filters` | 26 / 0 / 0 | 26 / 0 / 0 | Combined space, duplicate and pattern filtering kept a tab-leading entry. Emptying both variables allowed a repeat. |
| `timestamp_drain` | 42 / 0 / 0 | 42 / 0 / 0 | A second file read trimmed the prefix. The three surviving entries had the right timestamps in the listing and identical 42-byte `-w` files. |
| `six_digit_boundary` | 39 / 0 / 0 | 39 / 0 / 0 | A three-line tail under a four-entry cap crossed 99999, 100000 and 100001 with two spaces before each entry. |
| `fc_after_shrink` | 45 / 0 / 0 | 45 / 0 / 0 | `fc -ln -3 -1` showed five through seven, then `history 2` showed entries 6 and 7. |

## Test results

The PR changes **no test files**, and neither changed source file contains inline tests. I ran the PR's `cargo test --lib history` selection plus history-related cases from nine integration targets on both checkouts. The [runner](verify-pr5536/tests.sh) selects integration tests whose names contain `history`, `histtimeformat`, `histsize`, `histignore` or `histcontrol`. Counts below cover those selections. The [per-test results](verify-pr5536/tests.csv) have identical names and outcomes on both revisions.

| Cargo target | Main passed | Main failed | Head passed | Head failed |
| --- | ---: | ---: | ---: | ---: |
| Library, `history` filter | 8 | 0 | 8 | 0 |
| `cli_tests` | 5 | 0 | 5 | 0 |
| `compat_builtins` | 15 | 0 | 15 | 0 |
| `issues_1000_1299` | 26 | 0 | 26 | 0 |
| `issues_1500_1699` | 24 | 0 | 24 | 0 |
| `issues_2000_2299` | 11 | 0 | 11 | 0 |
| `issues_2700_2799` | 49 | 0 | 49 | 0 |
| `issues_3000_3199` | 19 | 0 | 19 | 0 |
| `issues_4200_4299` | 7 | 0 | 7 | 0 |
| `regression` | 7 | 0 | 7 | 0 |
| **Total** | **171** | **0** | **171** | **0** |

No selected tests were ignored. Early attempts hit time limits that included compilation. The final script builds the test binaries first and bounds execution separately. A main run before submodule initialization had 169 passes and two missing-fixture failures in `tests/regression.rs` (`issue_1887_redir8_sub_verbatim` and `issue_1888_errors10_sub_verbatim`). Both failed reading inputs, before invoking rubash. I initialized `third_party/bash` from the local checkout at the gitlink shared by both revisions, `9c465866b7d849378369ef700cbe2965aa9691e3`, checked that both fixture files matched across checkouts and ran the complete selection with the fixtures present. The table uses those completed runs.

## What I compared

I fetched `main` and ran `git fetch origin pull/5536/head`. The fetched head matched the GitHub PR head. I read [the PR description](https://github.com/unixwin/rubash/pull/5536) and reviewed the complete three-dot diff before choosing workloads.

| Build | Commit | Role |
| --- | --- | --- |
| main | `305f14c0d43e6380fdd6825da6b3515f0367f0a2` | Current `origin/main` at fetch, parent of the verification branch |
| head | `719f0153db3440639387275ff9543964f1461398` | Fetched PR head as submitted |
| base | `ae6bab4bb7b390ee767cba1c9457f844d78c3b97` | Merge base, additional timing control |

`git rev-list --left-right --count main...719f0153d` returned 39 and 2. The two history files match exactly between main and base. Comparing base to head isolates the PR's 82 additions and 50 deletions. Main versus head also includes unrelated changes, so small differences there are harder to attribute.

On main, `src/executor/history_exec/session.rs` clones both vectors before computing where a listing starts. Consequently even a zero-length listing copies all the entries. Head lines 557–618 borrow both vectors, index timestamps using the original offset, reserve output space and emit plain numbers by hand. The save path also borrows a single operand. Expansion context is now built only for `-p`, size lookup occurs on saves and reads, and recording skips empty ignore and control filters. Main's `src/history/mod.rs` repeatedly removes element zero from both vectors, shifting the remaining elements for each eviction. Head lines 361–374 drain each prefix once and advance the base by the number dropped. Evicting one item at a time can still move the retained suffix on each call. This is a performance change, so move-purity checks do not apply.

## Reproduction

Run from the repository root on the verification branch with Cargo and Python 3 on PATH. Use fresh worktree paths. The pinned commits preserve this comparison if the remote refs advance.

```sh
set -eu
p="$PWD/cloud-reports/verify-pr5536"
w=$(mktemp -d)
git fetch origin main
git fetch origin pull/5536/head
git worktree add --detach "$w/main" 305f14c0d43e6380fdd6825da6b3515f0367f0a2
git worktree add --detach "$w/base" ae6bab4bb7b390ee767cba1c9457f844d78c3b97
git worktree add --detach "$w/head" 719f0153db3440639387275ff9543964f1461398
for r in main base head; do
    (cd "$w/$r" && RUSTFLAGS="-D warnings" cargo build --locked --release --bin rubash &&
     target/release/rubash --version)
done
for r in main head; do
    git -C "$w/$r" submodule update --init -- third_party/bash
    (cd "$w/$r" && "$p/tests.sh") > "$w/$r.log" 2>&1
    (cd "$w/$r" && CARGO_TARGET_DIR=target/counter cargo build --locked --features alloc-counter --bin rubash)
done
main="$w/main/target/release/rubash"
head="$w/head/target/release/rubash"
base="$w/base/target/release/rubash"
python3 -B "$p/probes.py" "$main" "$head" > "$w/probes.json"
python3 -B "$p/bench.py" --alloc "$w/main/target/counter/debug/rubash" \
    "$w/head/target/counter/debug/rubash" > "$w/allocations.csv"
taskset -c 2 python3 -B "$p/bench.py" --rounds 18 "$main" "$head" "$base" > "$w/timings.csv"
taskset -c 2 python3 -B "$p/bench.py" --rounds 72 --controls "$main" "$head" "$base" > "$w/controls.csv"
```

Use an available CPU if CPU 2 is unavailable. `bench.py --rounds 0` runs just the output checks. The [benchmark driver](verify-pr5536/bench.py) and [behavior probes](verify-pr5536/probes.py) generate LF-terminated script files and all inputs in temporary directories. No system Bash performance or compatibility comparison was made.
