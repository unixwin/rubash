# Declare, typeset and eval measurements for #5020

Compared standalone rubash at `8fa308522` with its merge base `fc135e2ae` and GNU Bash 5.3.20 (source `9c465866`).
Both rubash binaries used Rust 1.99.1 on Linux x86-64 with the same Cargo release overrides (`opt-level=2`, `lto=false`, `codegen-units=64`, incremental compilation). These timings apply to that build configuration.

22 focused Rust tests passed. In 9 additional shell scripts, stdout, stderr and exit status matched across the PR, its base, main `7176e0308` and Bash 5.3.20.
The two startup descriptor tests and two redirected builtin tests also passed.

Ran `scripts/bench-cluster.py` twice with shellbench `d9b640bba`, the default filter, `--reps 7 --ms 12 --cpus 1,2,3`, and GNU as the reference. Each timed launch had to return the expected exit code. The three-iteration verification compared both output streams and status.

Run 1

```text
cases=113 errors=0 wall=37s load=2.82
shell       cold p50 ms  cold p95 ms  warm p50 us  warm p95 us  med x/ref  geo x/ref ahead valid same
GNU                1.88         2.39         8.54        11.69       1.00       1.00     0 113/113 113/113
base               3.73         4.44        28.94        41.07       3.81       3.63     2 113/113 113/113
PR                 3.89         4.73         8.75        14.77       1.00       1.11    56 113/113 113/113
```

Run 2

```text
cases=113 errors=0 wall=48s load=3.12
shell       cold p50 ms  cold p95 ms  warm p50 us  warm p95 us  med x/ref  geo x/ref ahead valid same
GNU                2.05         2.67         8.49        12.91       1.00       1.00     0 113/113 113/113
base               3.99         5.11        31.91        49.11       4.04       3.87     2 113/113 113/113
PR                 4.14         5.91         9.07        13.71       1.05       1.14    49 113/113 113/113
```
