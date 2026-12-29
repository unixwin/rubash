# Replacing and forwarding positional arguments

Run on Linux with Python 3 and GNU Bash 5.3.20 built from the pinned
submodule. Choose an available CPU for the driver and its children.

```sh
CARGO_PROFILE_RELEASE_DEBUG=1 cargo build --release --locked --bin rubash
taskset -c 2 python3 benchmarks/set-forward/run.py \
    --gnu /path/to/bash-5.3.20 --rubash target/release/rubash \
    --seed 3232 --runs 61 > target/set-forward.json
```

Each input line runs 128 pairs of jobs. The script replaces the caller's
positional parameters with 12 fields, then 24, and invokes `enqueue "$@"`
after each replacement. The receiver counts the slots needed for the
requested number of copies. A generated control passes the same words
directly to the function. The difference includes both `set --` and
expansion of `"$@"` as well as the extra command dispatch.

Before timing, the driver compares every argc and argument byte with a
digest-checked GNU trace. The trace contains NUL delimiters so empty
fields and embedded spaces remain distinguishable. Only this audit uses
`printf`. Each timed batch emits `7680\n`. Any different response, extra
output, nonempty stderr or nonzero exit invalidates the run.

Each round randomly orders the two scripts on both shells. Cold measures
one batch from process launch through exit with no OS cache flush. Warm
measures one request and reply over pipes after five untimed batches on
each persistent process. The driver checks stderr and exit on session
close. The JSON includes order, all measured nanoseconds, median and
nearest-rank p95 in milliseconds, CPU affinity and file digests.

To profile the same script separately, feed 200 requests without waiting
for replies. The built-in profiler records command and function frames.
Its timings include instrumentation overhead and stay out of the JSON.

```sh
python3 -c 'print("go\n" * 200, end="")' > target/set-requests
env -i PATH=/usr/bin:/bin LC_ALL=C HOME="$PWD/target" \
    taskset -c 2 target/release/rubash --profile --profile-output target/set-profile \
    benchmarks/set-forward/jobs.sh < target/set-requests > target/set-replies
```
