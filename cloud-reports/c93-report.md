# C93 · Group B · Numbered arguments to `printf`

The clean checkout matched `origin/main` at `305f14c0d43e6380fdd6825da6b3515f0367f0a2`. All three probes diverged from the T73 GNU Bash 5.4.0(1)-devel reference (`fbf370326d`). None were already aligned.

On `codex/c93-b54-numbered-printf` the implementation at `4c51c091c` matches the supplied devel results byte for byte on all three probes. The existing test failure set did not grow. GNU Bash 5.3.20 remains the compatibility target outside this group.

| Item | Verdict | Branch result |
| --- | --- | --- |
| F02 | implemented | Both groups print in reverse order. |
| F03 | implemented | Width and precision come from their selected operands on each pass. |
| B20 | implemented | POSIX mode warns on mixed indexing, then the second call rejects argument 4 and exits 1. |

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

Branch

```json
["badc","",0]
```

### F03 · Numbered width and precision

```sh
printf '<%3$*2$.*1$s>' 1 2 xy 2 3 abc
```

Main

```json
["<","p: line 1: printf: `$': invalid format character\n",1]
```

Branch

```json
["< x>< ab>","",0]
```

### B20 · POSIX diagnostics

```sh
set -o posix; printf '%s%2$s' a b; printf '%4$s' z
```

Main

```json
["a","p: line 1: printf: `$': invalid format character\np: line 1: printf: `$': invalid format character\n",1]
```

Branch

```json
["ab","p: line 1: printf: warning: should not mix numbered and unnumbered conversions\np: line 1: printf: 4: numbered conversion out of range\n",1]
```

## Source and scope

The 5.3.20 baseline is `third_party/bash/builtins/printf.def:280 printf_builtin()`. It parses widths and precisions at lines 411–451, rejects an unexpected conversion character at line 811 and decides whether to repeat at line 825. Lines 1368 and 1401 define `getstr()` and `getint()`.

For Group B, [GNU Bash change f27bf94a](https://github.com/bash-collection/bash/blob/f27bf94a7927219f96e97e1a21f2ade9dd439a3e/builtins/printf.def) defines the new behavior in `builtins/printf.def:271 init_numarg()`, `:317 printf_builtin()` (lines 412–414, 472–545 and 964–998) and `:1625 getstar()`. Numbering is relative to the current pass. The next pass starts after the highest argument used, including either star. The mixing warning is limited to once per POSIX invocation.

In Rubash, `src/builtins/printf/spec.rs` parses the selectors and `src/builtins/printf.rs` resolves them against the argument list for each pass. Only the selectors are cached with the format. The positions, resolved values and warning state are local to the invocation.

## Regression results

| Check | Main | Branch | Main failures | Branch failures |
| --- | --- | --- | --- | --- |
| `cargo test --locked --no-fail-fast printf` | 326 passed | 328 passed | None | None |
| `scripts/true-baseline.sh printf` | 0 diff lines | 0 diff lines | None | None |
| `tests/gnu-compat/run-83.sh check printf` | PASS, 0 diff lines | PASS, 0 diff lines | None reported | None reported |
| `tests/difftest/difftest.sh 'case-*-printf-*.sh'` | 1 of 2 passed | 1 of 2 passed | `case-28-printf-v-c0` | `case-28-printf-v-c0` |

The full failure set on each revision was `{case-28-printf-v-c0}`. Rubash printed an extra `73 74 6f 72 65 64` line for the associative element. Both shells exited 0. The output was identical before and after the patch. `case-27-printf-percent-b` passed both times.

All 326 existing Rust tests ran on both revisions. The two new tests in `tests/cli_tests.rs` cover the three probes and a format whose width selects the highest argument. A separate comparison of 192 unnumbered controls found identical stdout, stderr and status on main and the branch. It covered 32 formats with three operand lists in default and POSIX modes. `python3 scripts/check-rustfmt.py` passed for all 39 targets.

### GNU suite verification

The live `printf.tests` run and its subtests produced 3,010 stdout bytes, 2,079 stderr bytes and exit status 1 for GNU Bash and Rubash on both revisions. Direct comparisons of both streams and status matched. The older `run-83.sh` check reported `PASS  printf`, but GNU grep treated the output as binary and left both normalized files empty. The live comparison verifies the actual output.

The Cloud host runs Linux. I used a scratch copy of the live runner with local checkout, shell and helper paths. The Unix branch of the scratch `zecho.rs` needed `let mut bytes` for `truncate` to compile. The helper parity gate passed all 26 comparisons on both runs. For `run-83.sh` I linked `target/debug/rubash.exe` to the Linux binary. No tracked harness or reference file changed.
