# Measurements for #5058 — Parameter pattern removal

Compared standalone rubash at `d82c41653` with its merge base `1179a6b51` and GNU Bash 5.3.20 (source `9c465866`).
Both rubash binaries used Rust 1.99.1 on Linux x86-64 with the same Cargo release overrides (`opt-level=2`, `lto=false`, `codegen-units=64`, incremental compilation). These timings apply to that build configuration.

5 focused Rust tests passed. In 53 additional shell scripts, stdout, stderr and exit status matched across the PR, its base, main `7176e0308` and Bash 5.3.20.

Each cell shows run 1 / run 2. Ratios above 1 mean the PR was faster than its base. Small differences can reflect timing noise.

Median elapsed milliseconds per script, including startup, on one pinned CPU with `LC_ALL=C`. After verifying identical output and exit status, the Python parent rotated the shell order for two warmups and seven measured runs. Timed runs sent output to `/dev/null` and required exit code zero.

| Case | Bash 5.3.20 | Base | PR | Base / PR |
|---|---:|---:|---:|---:|
| mid | 70.104 / 61.508 | 141.156 / 117.986 | 11.510 / 9.318 | 12.26× / 12.66× |
| path | 25.162 / 26.285 | 22.163 / 21.845 | 18.613 / 19.404 | 1.19× / 1.13× |
| prefix | 9.668 / 7.305 | 11.351 / 9.643 | 12.497 / 8.441 | 0.91× / 1.14× |
| suffix | 7.935 / 5.866 | 11.503 / 8.019 | 13.334 / 8.268 | 0.86× / 0.97× |
| upper | 28.327 / 16.383 | 45.779 / 21.000 | 31.495 / 20.909 | 1.45× / 1.00× |
| quote | 7.691 / 6.493 | 19.498 / 16.053 | 17.341 / 14.803 | 1.12× / 1.08× |

## Longer runs

For these cases, only the outer loop count changed (12×). The same seven-run method gave these medians in milliseconds.

| Case | Bash 5.3.20 | Base | PR |
|---|---:|---:|---:|
| suffix | 59.758 | 59.168 | 54.306 |

## Workloads

Run each block as a separate script.

### mid

```bash
s='prefix_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa_mid_end'
for ((i=0;i<1000;i++)); do x=${s#prefix_*_mid_}; done
printf "%s\n" "$x"
```

### path

```bash
s='/foo/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.bash'
for ((i=0;i<1000;i++)); do x=${s%%.*}:${s##*/}; done
printf "%s\n" "$x"
```

### prefix

```bash
s='/foo/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/test'
for ((i=0;i<1000;i++)); do x=${s##*/}; done
printf "%s\n" "$x"
```

### suffix

```bash
s='file.aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'
for ((i=0;i<1000;i++)); do x=${s%%.*}; done
printf "%s\n" "$x"
```

### upper

```bash
s='AnExample'
for ((i=0;i<5000;i++)); do x=${s^^}; done
printf "%s\n" "$x"
```

### quote

```bash
s='a b c'
for ((i=0;i<2000;i++)); do x=${s@Q}; done
printf "%s\n" "$x"
```
