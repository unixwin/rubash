# C93 · Group B · Numbered arguments to `printf`

The clean checkout matched `origin/main` at `305f14c0d43e6380fdd6825da6b3515f0367f0a2`. All three probes diverged from the T73 GNU Bash 5.4.0(1)-devel reference (`fbf370326d`). None were already aligned.

## Probe protocol

I built `target/debug/rubash` with `cargo build --locked --bin rubash`. Each probe ran in a fresh process as `"$SH" --noprofile --norc -c "$script" p` with empty stdin and a separate empty working directory as `HOME`. The only other environment entries were `PATH=/usr/bin:/bin`, `LC_ALL=C`, `TZ=UTC` and `TERM=dumb`. I compared stdout and stderr as separate byte strings and checked the process status. Each JSON array below gives `[stdout, stderr, exit]`.

The main results also matched GNU Bash 5.3.20 built on Linux from the vendored tree at `9c465866`, both with the campaign invocation and when reading the same scripts from files named `p`.

### F02 · Numbered conversions and format reuse

```sh
printf '%2$s%1$s' a b c d
```

Main

```json
["","p: line 1: printf: `$': invalid format character\n",1]
```

### F03 · Numbered width and precision

```sh
printf '<%3$*2$.*1$s>' 1 2 xy 2 3 abc
```

Main

```json
["<","p: line 1: printf: `$': invalid format character\n",1]
```

### B20 · POSIX diagnostics

```sh
set -o posix; printf '%s%2$s' a b; printf '%4$s' z
```

Main

```json
["a","p: line 1: printf: `$': invalid format character\np: line 1: printf: `$': invalid format character\n",1]
```

## Source and scope

The 5.3.20 baseline is `third_party/bash/builtins/printf.def:280 printf_builtin()`. It parses widths and precisions at lines 411–451, rejects an unexpected conversion character at line 811 and decides whether to repeat at line 825. Lines 1368 and 1401 define `getstr()` and `getint()`.

For Group B, [GNU Bash change f27bf94a](https://github.com/bash-collection/bash/blob/f27bf94a7927219f96e97e1a21f2ade9dd439a3e/builtins/printf.def) defines the new behavior in `builtins/printf.def:271 init_numarg()`, `:317 printf_builtin()` (lines 412–414, 472–545 and 964–998) and `:1625 getstar()`. Numbering is relative to the current pass. The next pass starts after the highest argument used, including either star. The mixing warning is limited to once per POSIX invocation.

## Existing tests on main

- `cargo test --locked --no-fail-fast printf` ran 326 tests with an empty failure set.
- `scripts/true-baseline.sh printf` found no differences. GNU Bash and Rubash both wrote 3,010 stdout bytes and 2,079 stderr bytes and exited 1. Both streams matched byte for byte.
- `tests/gnu-compat/run-83.sh check printf` reported `PASS  printf` with zero diff lines. GNU grep treated the output as binary and left both normalized files empty, so this check alone provides no evidence.
- `tests/difftest/difftest.sh 'case-*-printf-*.sh'` had one failure, `case-28-printf-v-c0`. Rubash printed an additional `73 74 6f 72 65 64` line for the associative element. Both shells exited 0. `case-27-printf-percent-b` passed.

The Cloud host runs Linux. For the live baseline I used a scratch copy of the runner with local checkout, shell and helper paths. The Unix branch of the scratch `zecho.rs` needed `let mut bytes` for `truncate` to compile. The helper parity gate passed all 26 comparisons. For `run-83.sh` I linked `target/debug/rubash.exe` to the Linux binary. No tracked test harness or reference file changed.
