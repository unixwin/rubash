# Streaming producer handoff

A consumer takes the first records of a build feed and acknowledges them
while the producer is still alive. A request repeats the operation 32 times.
Each process substitution has its own producer. The driver creates two
private FIFOs per shell before timing.

- `map` runs `mapfile -n 2 -C mark -c 1 -t`. The producer offers the first
  record and waits for callback 0 before sending the second. Both callbacks
  report the index, value and size of the array before assignment. The driver
  checks the two resulting array elements too.
- `fd` opens a dynamic descriptor, reads the first record and closes the
  descriptor. Only then does the consumer acknowledge the producer.
- In both cases the producer keeps its output pipe open until the consumer
  returns and acknowledges the batch. Waiting for EOF first would deadlock.
  A 15-second deadline bounds each request. The caller waits on the captured
  `$!` and reports alternating producer statuses 17 and 18. The shell exits 0.

The gate proves progress before EOF. It does not measure throughput on a
large backlog or the status of a producer killed by a broken pipe.

## Reproduce on Linux

Use Python 3, a filesystem supporting FIFOs, an available CPU, and a clean
Rubash build at `83db5d8587549a0a6efec1c15e0ab5c5b300298b`. Build GNU Bash
5.3.20 from the pinned submodule `9c465866b7d849378369ef700cbe2965aa9691e3`
with `--without-bash-malloc --disable-nls`. The sampled Rubash binary used
`CARGO_PROFILE_RELEASE_DEBUG=1 cargo build --release --locked --bin rubash`.
Point the commands at the built executables. For another revision, pass
`--revision` with its full commit ID and check the reported binary hashes.
The driver checks the abbreviated release stamp.

```sh
bench=benchmarks/producer-handoff
taskset -c 2 python3 "$bench/measure.py" "$GNU_BASH_5320" "$RUBASH_RELEASE" --seed 7321
taskset -c 2 python3 -B "$bench/diagnose.py" "$GNU_BASH_5320" "$RUBASH_RELEASE"
```

For the optional controls, make the two original PR objects available
locally. The driver reads the scripts directly from the pinned objects.

```sh
git fetch --no-tags origin refs/pull/5263/head refs/pull/5266/head
taskset -c 2 python3 "$bench/measure.py" "$GNU_BASH_5320" "$RUBASH_RELEASE" --controls
```

PR 5263 supplies the unbounded callback loop. Its cold script is silent.
Its warm wrapper emits an acknowledgement. PR 5266 supplies the dynamic
descriptor `stream` request. These controls do not check producer status.
The gated cases add acknowledgements, output checks and explicit waits.
Subtracting the control times would combine all of those costs.

## Reading the measurements

Use one CPU for both shells and their children. The driver randomizes
shell order within each pair using the recorded seed. Cold samples time a
fresh process through exit after one untimed preflight. Warm samples time
a complete pipe request and reply after three requests on the live shell.
The driver checks every stdout byte, empty stderr, final exit status and
absence of trailing output. One map response is 3,096 bytes. One fd
response is 918 bytes. The 31 observations use nearest-rank p50 and p95
(sorted positions 16 and 30). There is no page-cache flush.

`samples.csv` records all elapsed nanoseconds on Linux x86-64, CPU 2,
C locale. Round 1 includes controls. Round 2 changes the seed. Round 3
rechecks the two gated requests after sharing build validation with the
diagnostic driver. The release inputs remained fixed throughout.

| Binary | SHA-256 |
| --- | --- |
| GNU Bash | `0010b15251a507333b1ff9545dc9f616db86f5087088d39322af6305b4989128` |
| Rubash | `d02c3a493ac340f2299f7332c210a6126203a4319bded8360f7d0f9503a0ad5a` |

`diagnose.py` uses separate `strace` and Rubash `--profile` runs. It reports
exec attempts, waits, 100 µs sleeps and time from the first such sleep to
the parent's record report. That interval includes other work and tracing
overhead. A missing trace pattern does not prove absence of waiting.
The sampled Linux implementation uses a 5 ms grace period in
`src/executor/job_builtins/mod.rs` at lines 2138–2172 to handle the race
between producer EOF and reaping. Any future change must retain EOF
liveness, callback behavior and wait status. These are baseline data only.
