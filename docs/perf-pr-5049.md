# Measurements for #5049 — Parameter substitution

Compared standalone rubash at `c1a6df466` with its merge base `fc135e2ae` and GNU Bash 5.3.20 (source `9c465866`).
Both rubash binaries used Rust 1.99.1 on Linux x86-64 with the same Cargo release overrides (`opt-level=2`, `lto=false`, `codegen-units=64`, incremental compilation). These timings apply to that build configuration.

14 focused Rust tests passed. In 42 additional shell scripts, stdout, stderr and exit status matched across the PR, its base, main `7176e0308` and Bash 5.3.20.

Each cell shows run 1 / run 2. Ratios above 1 mean the PR was faster than its base. Small differences can reflect timing noise.

Median elapsed milliseconds per script, including startup, on one pinned CPU with `LC_ALL=C`. After verifying identical output and exit status, the Python parent rotated the shell order for two warmups and seven measured runs. Timed runs sent output to `/dev/null` and required exit code zero.

| Case | Bash 5.3.20 | Base | PR | Base / PR |
|---|---:|---:|---:|---:|
| literal | 22.259 / 27.591 | 34.892 / 24.885 | 25.155 / 24.145 | 1.39× / 1.03× |
| bracket | 11.524 / 13.538 | 24.012 / 30.105 | 20.972 / 26.783 | 1.14× / 1.12× |
| question | 12.048 / 12.579 | 12.682 / 13.789 | 10.696 / 10.684 | 1.19× / 1.29× |
| prefix | 9.575 / 12.044 | 28.315 / 32.040 | 21.647 / 46.686 | 1.31× / 0.69× |
| suffix | 12.501 / 8.998 | 28.343 / 23.500 | 28.161 / 22.432 | 1.01× / 1.05× |
| negative | 15.391 / 12.563 | 27.055 / 22.416 | 24.269 / 21.211 | 1.11× / 1.06× |
| multi | 12.125 / 11.322 | 15.664 / 13.077 | 14.870 / 14.176 | 1.05× / 0.92× |

With 12× the outer iterations, the multi-star case took 88.088 ms on GNU, 88.108 ms on the base and 87.253 ms on the PR. The suffix case took 85.406, 251.310 and 259.299 ms respectively. The negated class took 133.031, 242.566 and 234.014 ms.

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
