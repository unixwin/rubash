# Counter loops on GNU Bash 5.3.20 and Rubash

For #4931, the comparison below supersedes the original Bash 5.2.15 timings.
The baseline is Rubash main `7176e0308`. The candidate is the same tree
with #4931 at `2f96338b3` applied. Both use Rust 1.99.1 on Linux x86-64
and the same release build settings. Timed processes were pinned to one CPU.
These short runs include scheduling noise. Small differences, particularly
near 1.00×, should be treated as inconclusive.

```sh
CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 cargo build --locked --release --bin rubash
```

The GNU reference is Bash 5.3.20 from `third_party/bash` at `9c465866`,
configured with `--without-bash-malloc`. Each measurement runs a standalone
shell on a script file in `C.UTF-8` and includes startup. After one warmup,
five timed rounds rotate the order of the three binaries. Each invocation
must exit successfully with the expected stdout and empty stderr.
Times are medians in milliseconds. Speedup divides main time by candidate time.

| Case | GNU Bash | Main | Candidate | Speedup |
| --- | ---: | ---: | ---: | ---: |
| `until_arith_ge_5k` | 9.34 | 19.72 | 6.35 | 3.10× |
| `until_arith_gt_5k` | 9.86 | 19.64 | 6.89 | 2.85× |
| `until_dblb_ge_5k` | 11.01 | 26.58 | 6.39 | 4.16× |
| `until_bracket_ge_5k` | 20.06 | 23.47 | 8.80 | 2.67× |
| `until_var_bound_5k` | 9.58 | 26.40 | 6.80 | 3.88× |
| `while_arith_lt_5k` | 8.87 | 8.13 | 6.04 | 1.35× |

## Scripts

Each line is a separate file in table order.

```bash
i=0; n=5000; until (( i >= 5000 )); do ((i++)); done; echo "$i"
i=0; n=5000; until (( i > 5000 )); do ((i++)); done; echo "$i"
i=0; n=5000; until [[ $i -ge 5000 ]]; do ((i++)); done; echo "$i"
i=0; n=5000; until [ "$i" -ge 5000 ]; do ((i++)); done; echo "$i"
i=0; n=5000; until (( i >= n )); do ((i++)); done; echo "$i"
i=0; n=5000; while (( i < 5000 )); do ((i++)); done; echo "$i"
```
