# Indirect expansion on GNU Bash 5.3.20 and Rubash

For #4940, the comparison below supersedes the original Bash 5.2.15 timings.
The baseline is Rubash main `7176e0308`. The candidate is the same tree
with #4940 at `a1048f468` applied. Both use Rust 1.99.1 on Linux x86-64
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
| `indir_arr_elem_5k` | 17.72 | 58.65 | 23.85 | 2.46× |
| `indir_arr_elem_q_5k` | 15.48 | 51.85 | 19.10 | 2.71× |
| `unroll10_indir_arr_500` | 12.42 | 51.31 | 15.39 | 3.33× |
| `indir_scalar_5k` | 14.22 | 25.49 | 20.50 | 1.24× |
| `indir_scalar_q_5k` | 18.55 | 22.48 | 22.52 | 1.00× |
| `unroll10_indir_sc_500` | 11.35 | 16.78 | 16.37 | 1.03× |
| `indir_arr_src_5k` | 16.44 | 53.98 | 18.83 | 2.87× |
| `indir_arr_src_q_5k` | 19.60 | 51.89 | 20.11 | 2.58× |
| `unroll10_indir_src_500` | 12.67 | 55.75 | 16.77 | 3.32× |
| `indir_assoc_elem_5k` | 17.73 | 53.90 | 18.17 | 2.97× |

## Scripts

Each line is a separate file in table order.

```bash
a=(zero one ok); ref="a[2]"; for ((i=0;i<5000;i++)); do x=${!ref}; done; echo "$x"
a=(zero one ok); ref="a[2]"; for ((i=0;i<5000;i++)); do x="${!ref}"; done; echo "$x"
a=(zero one ok); ref="a[2]"; for ((i=0;i<500;i++)); do x=${!ref}; x=${!ref}; x=${!ref}; x=${!ref}; x=${!ref}; x=${!ref}; x=${!ref}; x=${!ref}; x=${!ref}; x=${!ref}; done; echo "$x"
target=ok; ref=target; for ((i=0;i<5000;i++)); do x=${!ref}; done; echo "$x"
target=ok; ref=target; for ((i=0;i<5000;i++)); do x="${!ref}"; done; echo "$x"
target=ok; ref=target; for ((i=0;i<500;i++)); do x=${!ref}; x=${!ref}; x=${!ref}; x=${!ref}; x=${!ref}; x=${!ref}; x=${!ref}; x=${!ref}; x=${!ref}; x=${!ref}; done; echo "$x"
target=ok; refs=(target); for ((i=0;i<5000;i++)); do x=${!refs[0]}; done; echo "$x"
target=ok; refs=(target); for ((i=0;i<5000;i++)); do x="${!refs[0]}"; done; echo "$x"
target=ok; refs=(target); for ((i=0;i<500;i++)); do x=${!refs[0]}; x=${!refs[0]}; x=${!refs[0]}; x=${!refs[0]}; x=${!refs[0]}; x=${!refs[0]}; x=${!refs[0]}; x=${!refs[0]}; x=${!refs[0]}; x=${!refs[0]}; done; echo "$x"
declare -A m=([k2]=ok); ref="m[k2]"; for ((i=0;i<5000;i++)); do x=${!ref}; done; echo "$x"
```

## Nounset checks

In both `C` and `C.UTF-8`, the candidate and GNU Bash produced identical
stdout, stderr and exit status for each script file below. The first two
produced no stdout. The last produced `ok` and a newline with empty stderr.

| Script | Exit | Diagnostic after the file and line number |
| --- | ---: | --- |
| `set -u; unset ref; echo "${!ref}"` | 1 | `ref: invalid indirect expansion` |
| `set -u; ref=missing; unset missing; echo "${!ref}"` | 1 | `!ref: unbound variable` |
| `set -u; ref=target; target=ok; echo "${!ref}"` | 0 | None |
