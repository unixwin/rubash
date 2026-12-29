# Measurements for #5049 — Parameter substitution

Compared standalone rubash at `d7f20770d` with its merge base `fc135e2ae` and GNU Bash 5.3.20 (source `9c465866`).
Both rubash binaries used Rust 1.99.1 on Linux x86-64 with the same Cargo release overrides (`opt-level=2`, `lto=false`, `codegen-units=64`, incremental compilation). These timings apply to that build configuration.

14 focused Rust tests passed. In 42 additional shell scripts, stdout, stderr and exit status matched across the PR, its base, main `7176e0308` and Bash 5.3.20.

Each cell shows run 1 / run 2. Ratios above 1 mean the PR was faster than its base. Small differences can reflect timing noise.

Median elapsed milliseconds per script, including startup, on one pinned CPU with `LC_ALL=C`. After verifying identical output and exit status, the Python parent rotated the shell order for two warmups and seven measured runs. Timed runs sent output to `/dev/null` and required exit code zero.

| Case | Bash 5.3.20 | Base | PR | Base / PR |
|---|---:|---:|---:|---:|
| literal | 24.446 / 20.917 | 23.503 / 24.326 | 23.134 / 22.273 | 1.02× / 1.09× |
| bracket | 15.078 / 12.690 | 32.288 / 23.727 | 28.130 / 23.218 | 1.15× / 1.02× |
| question | 11.471 / 11.368 | 13.079 / 11.753 | 10.413 / 9.479 | 1.26× / 1.24× |
| prefix | 12.279 / 8.992 | 27.299 / 23.372 | 24.003 / 23.491 | 1.14× / 0.99× |
| suffix | 11.826 / 9.949 | 35.779 / 25.995 | 27.612 / 27.019 | 1.30× / 0.96× |
| negative | 11.617 / 16.606 | 23.253 / 28.050 | 20.429 / 23.296 | 1.14× / 1.20× |
| multi | 8.582 / 11.514 | 10.829 / 12.870 | 12.412 / 15.398 | 0.87× / 0.84× |

## Workloads

Run each block as a separate script.

### literal

```bash
s='abc123xyzABCabc456xyz'
for ((i=0;i<5000;i++)); do x=${s//abc/X}; done
printf "%s\n" "$x"
```

### bracket

```bash
s='abc123xyzABCabc456xyz'
for ((i=0;i<2000;i++)); do x=${s//[a-z]/X}; done
printf "%s\n" "$x"
```

### question

```bash
s='abc123xyzABCabc456xyz'
for ((i=0;i<2000;i++)); do x=${s//?/X}; done
printf "%s\n" "$x"
```

### prefix

```bash
s='abc123xyzABCabc456xyz'
for ((i=0;i<2000;i++)); do x=${s/#abc*xyz/Z}; done
printf "%s\n" "$x"
```

### suffix

```bash
s='abc123xyzABCabc456xyz'
for ((i=0;i<2000;i++)); do x=${s/%abc*xyz/Z}; done
printf "%s\n" "$x"
```

### negative

```bash
s='abc123xyzABCabc456xyz'
for ((i=0;i<2000;i++)); do x=${s//[!0-9]/}; done
printf "%s\n" "$x"
```

### multi

```bash
s='abc123xyzABCabc456xyz'
for ((i=0;i<2000;i++)); do x=${s//a*c*x*z/Y}; done
printf "%s\n" "$x"
```
