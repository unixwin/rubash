# Measurements for #5011 — Hash and shopt builtins

Compared standalone rubash at `d36327edb` with its merge base `fc135e2ae` and GNU Bash 5.3.20 (source `9c465866`).
Both rubash binaries used Rust 1.99.1 on Linux x86-64 with the same Cargo release overrides (`opt-level=2`, `lto=false`, `codegen-units=64`, incremental compilation). These timings apply to that build configuration.

16 focused Rust tests passed. In 19 additional shell scripts, stdout, stderr and exit status matched across the PR, its base, main `7176e0308` and Bash 5.3.20.

Each cell shows run 1 / run 2. Ratios above 1 mean the PR was faster than its base. Small differences can reflect timing noise.

Median elapsed milliseconds per script, including startup, on one pinned CPU with `LC_ALL=C`. After verifying identical output and exit status, the Python parent rotated the shell order for two warmups and seven measured runs. Timed runs sent output to `/dev/null` and required exit code zero.

| Case | Bash 5.3.20 | Base | PR | Base / PR |
|---|---:|---:|---:|---:|
| control | 13.940 / 12.118 | 7.462 / 5.521 | 6.546 / 5.639 | 1.14× / 0.98× |
| empty | 17.748 / 31.113 | 74.324 / 94.419 | 40.734 / 48.158 | 1.82× / 1.96× |
| builtin | 19.282 / 32.423 | 77.192 / 83.375 | 37.788 / 43.091 | 2.04× / 1.93× |
| lookup | 22.557 / 25.899 | 97.041 / 123.917 | 52.944 / 79.220 | 1.83× / 1.56× |
| off | 16.609 / 16.084 | 58.861 / 29.944 | 48.522 / 26.223 | 1.21× / 1.14× |
| on | 15.999 / 14.945 | 38.734 / 28.694 | 32.246 / 33.035 | 1.20× / 0.87× |
| toggle | 28.638 / 24.070 | 79.486 / 63.072 | 72.544 / 58.497 | 1.10× / 1.08× |

## Workloads

Run each block as a separate script.

### control

```bash
for ((i=0;i<5000;i++)); do :; done
echo "$?"
```

### empty

```bash
hash -r
for ((i=0;i<5000;i++)); do hash; done
echo "$?"
```

### builtin

```bash
for ((i=0;i<5000;i++)); do hash echo; done
echo "$?"
```

### lookup

```bash
hash -p /bin/cat cat
for ((i=0;i<5000;i++)); do hash -t cat; done
echo "$?"
```

### off

```bash
shopt -u nullglob
for ((i=0;i<5000;i++)); do shopt -q nullglob; done
echo "$?"
```

### on

```bash
shopt -s nullglob
for ((i=0;i<5000;i++)); do shopt -q nullglob; done
echo "$?"
```

### toggle

```bash
for ((i=0;i<5000;i++)); do shopt -s nullglob; shopt -u nullglob; done
echo "$?"
```
