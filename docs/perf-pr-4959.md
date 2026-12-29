# Measurements for #4959 — C-style arithmetic loops

Compared standalone rubash at `3baaca35e` with its merge base `fc135e2ae` and GNU Bash 5.3.20 (source `9c465866`).
Both rubash binaries used Rust 1.99.1 on Linux x86-64 with the same Cargo release overrides (`opt-level=2`, `lto=false`, `codegen-units=64`, incremental compilation). These timings apply to that build configuration.

16 focused Rust tests passed. In 27 additional shell scripts, stdout, stderr and exit status matched across the PR, its base, main `7176e0308` and Bash 5.3.20.

Each cell shows run 1 / run 2. Ratios above 1 mean the PR was faster than its base. Small differences can reflect timing noise.

Median elapsed milliseconds per script, including startup, on one pinned CPU with `LC_ALL=C`. After verifying identical output and exit status, the Python parent rotated the shell order for two warmups and seven measured runs. Timed runs sent output to `/dev/null` and required exit code zero.

| Case | Bash 5.3.20 | Base | PR | Base / PR |
|---|---:|---:|---:|---:|
| dec | 14.704 / 14.634 | 17.233 / 15.967 | 4.234 / 4.947 | 4.07× / 3.23× |
| large | 137.754 / 128.164 | 116.539 / 139.914 | 4.245 / 6.054 | 27.45× / 23.11× |
| ge | 11.960 / 14.876 | 15.104 / 17.260 | 4.719 / 5.398 | 3.20× / 3.20× |
| pre | 16.211 / 13.480 | 16.077 / 15.782 | 4.386 / 4.187 | 3.67× / 3.77× |
| step | 15.193 / 12.795 | 14.852 / 15.122 | 3.979 / 3.964 | 3.73× / 3.81× |
| le | 14.294 / 12.265 | 17.300 / 12.655 | 3.903 / 3.497 | 4.43× / 3.62× |
| preinc | 19.004 / 12.325 | 19.804 / 12.366 | 6.726 / 2.976 | 2.94× / 4.16× |
| upstep | 17.990 / 13.609 | 19.304 / 12.910 | 4.831 / 3.500 | 4.00× / 3.69× |
| sum | 15.518 / 15.937 | 20.333 / 20.186 | 23.549 / 20.205 | 0.86× / 1.00× |
| control | 13.481 / 15.475 | 5.946 / 6.243 | 4.088 / 5.075 | 1.45× / 1.23× |

## Workloads

Run each block as a separate script.

### dec

```bash
s=0
for ((i=5000;i>0;i--)); do :; done
echo "$i $s"
```

### large

```bash
s=0
for ((i=50000;i>0;i--)); do :; done
echo "$i $s"
```

### ge

```bash
s=0
for ((i=5000;i>=1;i--)); do :; done
echo "$i $s"
```

### pre

```bash
s=0
for ((i=5000;i>0;--i)); do :; done
echo "$i $s"
```

### step

```bash
s=0
for ((i=10000;i>0;i-=2)); do :; done
echo "$i $s"
```

### le

```bash
s=0
for ((i=1;i<=5000;i++)); do :; done
echo "$i $s"
```

### preinc

```bash
s=0
for ((i=0;i<5000;++i)); do :; done
echo "$i $s"
```

### upstep

```bash
s=0
for ((i=0;i<10000;i+=2)); do :; done
echo "$i $s"
```

### sum

```bash
s=0
for ((i=5000;i>0;i--)); do ((s+=i)); done
echo "$i $s"
```

### control

```bash
s=0
for ((i=0;i<5000;i++)); do :; done
echo "$i $s"
```
