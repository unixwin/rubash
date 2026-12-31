# Linux jobs2 panel

Measure 23 named loop fixtures from the [Shellbench jobs2 generator](https://github.com/unixwin/shellbench/blob/38cf094a8ababe2f9e1c2aaaba3bf060cdd97ad8/generators/hotloop_jobs_gen.py).
This is a mechanism panel, **not** a median for the 269-case cluster. It includes
both the in-process group/comsub controls and subshell, pipe, lastpipe,
background, external wait, signal builtin, process substitution, coprocess,
and command-lookup paths. The iteration count is fixed per case in `PANEL`;
it never changes between binaries.

Use a clean pinned Shellbench checkout and release builds, with the unchanged
base binary saved before building the candidate. Pin the driver to one quiet
Linux CPU; do not run builds concurrently. Example:

```sh
taskset -c 2 python3 benchmarks/jobs2/run.py /src/shellbench \
  /opt/bash-5.3.20/bin/bash /tmp/rubash-base /tmp/rubash-candidate > jobs2.json
```

Omit the candidate to profile the unmodified program; select a focused family
with repeated `--case NAME`. The default is 31 samples per arm and mode.
Cold is a fresh process executing the upstream generated script for one batch
through exit. Warm is the same batch in a running shell: from writing a request
through reading its acknowledgement, after three warmup batches. Both are
wall times in milliseconds **per batch** (raw samples are nanoseconds); cold
includes startup. Timed order reverses each round. Binary and script digests,
affinity and nearest-rank p50/p95 are recorded.

The panel requires empty corpus stdout/stderr and status 0 in each fresh run.
Resident runs also check the exact ack, trailing output, stderr and final
status. A failure is retained and returns a nonzero driver status. The corpus
itself ends loops with `unset __bs_i`, so the measurements alone **cannot**
certify intermediate commands, PID identity or job status. Add a separate
observable differential probe specific to any proposed optimization.

## Recorded Linux run

- [Timings](linux-jobs2.csv): baseline is a preliminary GNU/base run.
  For comparisons use the three-arm paired series, not baseline versus
  candidate across separate time windows. Repeat is a second independent
  series for two of the cases. The sample column contains nanoseconds
  in observation order, with one space between observations.
- [Behavior](linux-jobs2-parity.csv): separate short runs (loop count 3;
  script iteration argument 200). Each matched row records the shared
  stdout/stderr digests and exit status. The 40 omitted signal, long-sleep,
  disown and monitor cases are explicitly marked, not counted as passes.

The base is 305f14c0d43e6380fdd6825da6b3515f0367f0a2; the candidate code
is b860b3757ac18a9a81d14692364b57f1e6237e94. The reference is a Linux build
of GNU Bash 5.3 with patches 001 through 020. This experiment does not
certify all of Bash or establish a cluster-wide speedup.
