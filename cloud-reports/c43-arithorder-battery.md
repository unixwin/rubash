# C43 · Arithmetic side-effect ordering

**196 original probes · 190 MATCH · 6 DIFFERENCE**

**UNCALIBRATED** against `/usr/bin/bash GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)`. This label applies to every comparison in this report. These observations describe the local executables and do not establish compatibility with the project's WSL baseline.

The shells produced different stdout in **5** probes. In three of them, a slice used the same variable for its offset and length, and the shells passed different numbers of arguments to a function. In two others, an indexed default read a counter at different points in its update. One probe differed only in the error token printed to stderr after a failed division assignment. Exit status agreed in all **196** probes.

[Probe ledger](#probe-ledger) · [Difference dossiers](#difference-dossiers) · [All raw results](c43-arithorder-battery/results.tsv) · [Replay](#replay)

## Coverage

| Group | Focus | Probes | MATCH | DIFFERENCE | Dossiers |
| --- | --- | ---: | ---: | ---: | --- |
| T | Ternary selection, nested arms and tests that write state | 28 | 28 | 0 | — |
| C | Comma sequences, compound writes and fault boundaries | 28 | 27 | 1 | [C24](#c24) |
| A | Assignment inside conditions, loop tests and comparisons | 28 | 28 | 0 | — |
| S | Increment and decrement in array reads, writes and parameter expansion | 28 | 26 | 2 | [S23](#s23), [S26](#s26) |
| F | Increment and decrement in function arguments, slices and forwarded values | 28 | 25 | 3 | [F23](#f23), [F26](#f26), [F28](#f28) |
| L | Short-circuit `&&` and `\|\|` with writes, skipped errors and indirection | 28 | 28 | 0 | — |
| R | Recursive arithmetic through names, array elements and namerefs | 28 | 28 | 0 | — |
| **Total** | | **196** | **190** | **6** | |

I wrote these scripts for C43 without importing published test cases. Each script counts once under its primary group. The 6 reduced scripts and the reduction trials are excluded from the totals.

## Measurement

- **rubash** · `target/debug/rubash` built with `cargo build --locked --bin rubash` from `main` at `305f14c0d43e6380fdd6825da6b3515f0367f0a2`. The binary reported `build: 305f14c0d (debug)`.
- **System Bash** · `UNCALIBRATED /usr/bin/bash GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)`.
- **Execution** · The [runner](c43-arithorder-battery/run.py) launched a fresh process for each shell and file, with the script's directory as its working directory and the basename as its only argument. Stdin was `/dev/null`. The environment contained only `LC_ALL=C`, `PATH=/usr/bin:/bin` and `HOME=/nonexistent`. Each process had a five-second timeout. All runs returned normally.
- **Verdict** · MATCH requires equal raw stdout bytes, equal raw stderr bytes and equal numeric process exit status. Any inequality gives DIFFERENCE. The runner kept the streams separate and preserved every byte, including filenames, whitespace and newlines. It recorded each completed file in [results.tsv](c43-arithorder-battery/results.tsv) with lowercase hexadecimal streams and decimal statuses. An empty hex field means zero bytes.

## Difference dossiers

Each code sample is the full minimized file, including one terminating LF. Outputs use Python byte literals. `b''` is empty, `b'\n'` is one LF, and spaces inside the quotes are data. All status values are process exit codes.

I removed unnecessary setup, function wrappers and output while preserving each specific difference. I then tried every nonempty contiguous deletion from each minimized line, keeping its final LF. Across 1,010 trials no deletion retained the same pair of stdout results with clean exits and empty stderr, or for C24, the two error-token boundaries in a valid comma list. This checks deletion minimality for those symptoms. It cannot rule out a shorter rewrite in a different form.

### C24

**Compound division before a comma · stderr only**

[Original script](c43-arithorder-battery/probes/C24-list-fault-boundary.sh) · [Minimized repro](c43-arithorder-battery/min/C24.sh)

On the original script both shells print arithmetic status `1`, `x=3` and `y=9`. The first increment survives and the final increment does not run. Only the diagnostic differs. The rubash token starts at the divisor. The system Bash token starts at the comma. C25 uses plain division and C26 ends the list with `/=0`. Both match.

The reduction keeps the failed compound assignment and a following operand. Removing the final `printf` exposes the arithmetic command's status as the script's exit code.

```bash
((y/=0,0))
```

```text
system = UNCALIBRATED /usr/bin/bash GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)

Original
rubash  exit=0  stdout=b'1 3 9\n'  stderr=b'C24-list-fault-boundary.sh: line 2: ((: x++, y/=x-3, ++x : division by 0 (error token is "x-3, ++x ")\n'
system  exit=0  stdout=b'1 3 9\n'  stderr=b'C24-list-fault-boundary.sh: line 2: ((: x++, y/=x-3, ++x : division by 0 (error token is ", ++x ")\n'

Minimized
rubash  exit=1  stdout=b''  stderr=b'C24.sh: line 1: ((: y/=0,0: division by 0 (error token is "0,0")\n'
system  exit=1  stdout=b''  stderr=b'C24.sh: line 1: ((: y/=0,0: division by 0 (error token is ",0")\n'
```

### F23

**Post-increment in an array slice offset · stdout only**

[Original script](c43-arithorder-battery/probes/F23-array-slice.sh) · [Minimized repro](c43-arithorder-battery/min/F23.sh)

The offset expression `i++` starts at 1. With `i` also supplying the length, rubash passes just `8` from the slice and system Bash passes `8` and `13`. Both pass `2` as the next argument and finish at `i=1`. F25 fixes the length at 2 and F27 uses a scalar substring. Both match.

One value addressed with `[@]` is enough to distinguish a length of zero from a length of one. The reduction leaves `i` unset initially.

```bash
a=x;echo ${a[@]:i++:i}
```

```text
system = UNCALIBRATED /usr/bin/bash GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)

Original
rubash  exit=0  stdout=b'[8][2] i=1\n'  stderr=b''
system  exit=0  stdout=b'[8][13][2] i=1\n'  stderr=b''

Minimized
rubash  exit=0  stdout=b'\n'  stderr=b''
system  exit=0  stdout=b'x\n'  stderr=b''
```

### F26

**Post-decrement in an array slice offset · stdout only**

[Original script](c43-arithorder-battery/probes/F26-decrementing-slice.sh) · [Minimized repro](c43-arithorder-battery/min/F26.sh)

With `i=2`, the slice starts at `8`. Rubash also passes `4`. System Bash stops after `8`. Both pass `1` as the separate argument and finish at `i=1`.

The reduction starts at offset zero. Its length expression `!i` yields 1 before the decrement and 0 afterwards, keeping both candidate lengths nonnegative.

```bash
a=x;echo ${a[@]:i--:!i}
```

```text
system = UNCALIBRATED /usr/bin/bash GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)

Original
rubash  exit=0  stdout=b'<8><4><1> i=1\n'  stderr=b''
system  exit=0  stdout=b'<8><1> i=1\n'  stderr=b''

Minimized
rubash  exit=0  stdout=b'x\n'  stderr=b''
system  exit=0  stdout=b'\n'  stderr=b''
```

### F28

**Post-increment in a positional slice offset · stdout only**

[Original script](c43-arithorder-battery/probes/F28-positional-slice.sh) · [Minimized repro](c43-arithorder-battery/min/F28.sh)

Inside `dispatch` the first slice contributes `7` in rubash and `7 4` in system Bash. The second contributes `4` in both and both finish at `i=2`.

With no positional arguments, the reduced slice can still select `$0` at offset zero. The runner passes `F28.sh` by basename, which accounts for the exact bytes below.

```bash
echo ${@:i++:i}
```

```text
system = UNCALIBRATED /usr/bin/bash GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)

Original
rubash  exit=0  stdout=b'7 4 end=2\n'  stderr=b''
system  exit=0  stdout=b'7 4 4 end=2\n'  stderr=b''

Minimized
rubash  exit=0  stdout=b'\n'  stderr=b''
system  exit=0  stdout=b'F28.sh\n'  stderr=b''
```

### S23

**Default assignment with a post-incremented subscript · stdout only**

[Original script](c43-arithorder-battery/probes/S23-parameter-default-index.sh) · [Minimized repro](c43-arithorder-battery/min/S23.sh)

The original prints `i`, the expansion value, `a[2]` and `a[3]` in that order. Rubash finishes at `i=3` with `9` in slot 2. System Bash finishes at `i=4` with `10` in slot 3. The trailing space in the rubash line marks the empty final field. S25 starts with an occupied slot and matches.

The reduced case keeps the assignment operator and prints the counter immediately after the empty default. With the element unset, the null check in `:=` is unnecessary.

```bash
echo ${a[i++]=}$i
```

```text
system = UNCALIBRATED /usr/bin/bash GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)

Original
rubash  exit=0  stdout=b'3 9 9 \n'  stderr=b''
system  exit=0  stdout=b'4 10  10\n'  stderr=b''

Minimized
rubash  exit=0  stdout=b'1\n'  stderr=b''
system  exit=0  stdout=b'2\n'  stderr=b''
```

### S26

**Read-only default with a post-incremented subscript · stdout only**

[Original script](c43-arithorder-battery/probes/S26-missing-read-only-default.sh) · [Minimized repro](c43-arithorder-battery/min/S26.sh)

The original has the same four fields as S23. Both shells leave slots 2 and 3 empty and finish at `i=3`. The fallback `$((i+7))` yields `9` in rubash and `10` in system Bash, consistent with reading `i` on opposite sides of the increment.

The reduced fallback reads `$i` directly. Rubash prints a bare newline and system Bash prints `1` followed by LF.

```bash
echo ${a[i++]-$i}
```

```text
system = UNCALIBRATED /usr/bin/bash GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)

Original
rubash  exit=0  stdout=b'3 9  \n'  stderr=b''
system  exit=0  stdout=b'3 10  \n'  stderr=b''

Minimized
rubash  exit=0  stdout=b'\n'  stderr=b''
system  exit=0  stdout=b'1\n'  stderr=b''
```

## Replay

Run from the repository root with the same system Bash. A full replay reproduced the TSV byte for byte, including the results for the minimized scripts. The version label is part of every row.

```sh
cargo build --locked --bin rubash
d=cloud-reports/c43-arithorder-battery
python3 "$d/run.py" > target/c43-replay.tsv
cmp "$d/results.tsv" target/c43-replay.tsv
```

Recorded executable SHA-256 digests

| File | SHA-256 |
| --- | --- |
| `target/debug/rubash` | `41aa6cede8e5f1223aa1a0d9d9c79a5080039105efb7c1921d3c9622ea2a2cfe` |
| `/usr/bin/bash` | `223fe8564b60636bc738b6178d3ba9a50ef7d791266b0efae6363bb716e4c47f` |

## Probe ledger

**UNCALIBRATED /usr/bin/bash GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

Each ID links to the exact original file. The [TSV](c43-arithorder-battery/results.tsv) also includes separate `min/` rows for the reproductions.

| Ternary | Comma | Conditions | Subscripts | Arguments | Logical | Indirection |
| --- | --- | --- | --- | --- | --- | --- |
| [T01](c43-arithorder-battery/probes/T01-zero-post-selects-else.sh) MATCH | [C01](c43-arithorder-battery/probes/C01-preserve-old.sh) MATCH | [A01](c43-arithorder-battery/probes/A01-assign-postzero.sh) MATCH | [S01](c43-arithorder-battery/probes/S01-read-cross.sh) MATCH | [F01](c43-arithorder-battery/probes/F01-post-snapshots.sh) MATCH | [L01](c43-arithorder-battery/probes/L01-and-skip-post.sh) MATCH | [R01](c43-arithorder-battery/probes/R01-post-through-alias.sh) MATCH |
| [T02](c43-arithorder-battery/probes/T02-pre-cross-zero.sh) MATCH | [C02](c43-arithorder-battery/probes/C02-rotate-registers.sh) MATCH | [A02](c43-arithorder-battery/probes/A02-assign-prenegative.sh) MATCH | [S02](c43-arithorder-battery/probes/S02-read-next.sh) MATCH | [F02](c43-arithorder-battery/probes/F02-pre-then-post.sh) MATCH | [L02](c43-arithorder-battery/probes/L02-or-skip-pre.sh) MATCH | [R02](c43-arithorder-battery/probes/R02-long-pre-chain.sh) MATCH |
| [T03](c43-arithorder-battery/probes/T03-decrement-old-truth.sh) MATCH | [C03](c43-arithorder-battery/probes/C03-false-prefix.sh) MATCH | [A03](c43-arithorder-battery/probes/A03-nested-chain.sh) MATCH | [S03](c43-arithorder-battery/probes/S03-write-sees-cursor.sh) MATCH | [F03](c43-arithorder-battery/probes/F03-joined-expansions.sh) MATCH | [L03](c43-arithorder-battery/probes/L03-and-taken-zero.sh) MATCH | [R03](c43-arithorder-battery/probes/R03-same-ref-twice.sh) MATCH |
| [T04](c43-arithorder-battery/probes/T04-middle-comma.sh) MATCH | [C04](c43-arithorder-battery/probes/C04-last-zero.sh) MATCH | [A04](c43-arithorder-battery/probes/A04-assign-comparison.sh) MATCH | [S04](c43-arithorder-battery/probes/S04-write-from-next.sh) MATCH | [F04](c43-arithorder-battery/probes/F04-conditional-arguments.sh) MATCH | [L04](c43-arithorder-battery/probes/L04-or-taken-old-zero.sh) MATCH | [R04](c43-arithorder-battery/probes/R04-comma-through-alias.sh) MATCH |
| [T05](c43-arithorder-battery/probes/T05-nested-middle.sh) MATCH | [C05](c43-arithorder-battery/probes/C05-nested-rhs.sh) MATCH | [A05](c43-arithorder-battery/probes/A05-compare-assignment.sh) MATCH | [S05](c43-arithorder-battery/probes/S05-compound-same-cursor.sh) MATCH | [F05](c43-arithorder-battery/probes/F05-comma-arguments.sh) MATCH | [L05](c43-arithorder-battery/probes/L05-and-cut-middle.sh) MATCH | [R05](c43-arithorder-battery/probes/R05-branch-selects-name.sh) MATCH |
| [T06](c43-arithorder-battery/probes/T06-nested-right.sh) MATCH | [C06](c43-arithorder-battery/probes/C06-paired-operands.sh) MATCH | [A06](c43-arithorder-battery/probes/A06-assign-after-short-or.sh) MATCH | [S06](c43-arithorder-battery/probes/S06-compound-two-indexes.sh) MATCH | [F06](c43-arithorder-battery/probes/F06-short-and-or.sh) MATCH | [L06](c43-arithorder-battery/probes/L06-or-cut-middle.sh) MATCH | [R06](c43-arithorder-battery/probes/R06-indirect-guard.sh) MATCH |
| [T07](c43-arithorder-battery/probes/T07-test-is-choice.sh) MATCH | [C07](c43-arithorder-battery/probes/C07-repeated-lvalue.sh) MATCH | [A07](c43-arithorder-battery/probes/A07-assign-and-consume.sh) MATCH | [S07](c43-arithorder-battery/probes/S07-nested-postincrement.sh) MATCH | [F07](c43-arithorder-battery/probes/F07-subscript-arguments.sh) MATCH | [L07](c43-arithorder-battery/probes/L07-and-binds-right.sh) MATCH | [R07](c43-arithorder-battery/probes/R07-inner-assignment.sh) MATCH |
| [T08](c43-arithorder-battery/probes/T08-choice-then-comma.sh) MATCH | [C08](c43-arithorder-battery/probes/C08-split-digit.sh) MATCH | [A08](c43-arithorder-battery/probes/A08-self-overwrite.sh) MATCH | [S08](c43-arithorder-battery/probes/S08-nested-predecrement.sh) MATCH | [F08](c43-arithorder-battery/probes/F08-substring-arguments.sh) MATCH | [L08](c43-arithorder-battery/probes/L08-and-binds-left.sh) MATCH | [R08](c43-arithorder-battery/probes/R08-consume-then-replace.sh) MATCH |
| [T09](c43-arithorder-battery/probes/T09-test-sequence.sh) MATCH | [C09](c43-arithorder-battery/probes/C09-comma-before-or.sh) MATCH | [A09](c43-arithorder-battery/probes/A09-remainder-in-test.sh) MATCH | [S09](c43-arithorder-battery/probes/S09-pre-on-post.sh) MATCH | [F09](c43-arithorder-battery/probes/F09-recursive-arguments.sh) MATCH | [L09](c43-arithorder-battery/probes/L09-alternating.sh) MATCH | [R09](c43-arithorder-battery/probes/R09-compound-replaces-ref.sh) MATCH |
| [T10](c43-arithorder-battery/probes/T10-two-choices-one-cursor.sh) MATCH | [C10](c43-arithorder-battery/probes/C10-truth-in-list.sh) MATCH | [A10](c43-arithorder-battery/probes/A10-shift-in-test.sh) MATCH | [S10](c43-arithorder-battery/probes/S10-post-on-pre.sh) MATCH | [F10](c43-arithorder-battery/probes/F10-arithmetic-then-subshell.sh) MATCH | [L10](c43-arithorder-battery/probes/L10-or-inside-and.sh) MATCH | [R10](c43-arithorder-battery/probes/R10-dont-read-lhs.sh) MATCH |
| [T11](c43-arithorder-battery/probes/T11-skip-zero-divisor.sh) MATCH | [C11](c43-arithorder-battery/probes/C11-comma-subscript.sh) MATCH | [A11](c43-arithorder-battery/probes/A11-indexed-post-test.sh) MATCH | [S11](c43-arithorder-battery/probes/S11-indirect-permutation.sh) MATCH | [F11](c43-arithorder-battery/probes/F11-default-argument.sh) MATCH | [L11](c43-arithorder-battery/probes/L11-skip-assignment-list.sh) MATCH | [R11](c43-arithorder-battery/probes/R11-indexed-value.sh) MATCH |
| [T12](c43-arithorder-battery/probes/T12-skip-array-read.sh) MATCH | [C12](c43-arithorder-battery/probes/C12-write-then-consume.sh) MATCH | [A12](c43-arithorder-battery/probes/A12-comma-last-assignment.sh) MATCH | [S12](c43-arithorder-battery/probes/S12-index-reads-index.sh) MATCH | [F12](c43-arithorder-battery/probes/F12-unquoted-range.sh) MATCH | [L12](c43-arithorder-battery/probes/L12-list-after-or.sh) MATCH | [R12](c43-arithorder-battery/probes/R12-indexed-recipe.sh) MATCH |
| [T13](c43-arithorder-battery/probes/T13-skip-array-write.sh) MATCH | [C13](c43-arithorder-battery/probes/C13-saved-branch.sh) MATCH | [A13](c43-arithorder-battery/probes/A13-negate-captured.sh) MATCH | [S13](c43-arithorder-battery/probes/S13-relative-index.sh) MATCH | [F13](c43-arithorder-battery/probes/F13-local-shadow.sh) MATCH | [L13](c43-arithorder-battery/probes/L13-skip-fault.sh) MATCH | [R13](c43-arithorder-battery/probes/R13-subscript-recipe.sh) MATCH |
| [T14](c43-arithorder-battery/probes/T14-choice-index.sh) MATCH | [C14](c43-arithorder-battery/probes/C14-swap-xor.sh) MATCH | [A14](c43-arithorder-battery/probes/A14-bit-clear.sh) MATCH | [S14](c43-arithorder-battery/probes/S14-index-command.sh) MATCH | [F14](c43-arithorder-battery/probes/F14-caller-assignment.sh) MATCH | [L14](c43-arithorder-battery/probes/L14-skip-indirect.sh) MATCH | [R14](c43-arithorder-battery/probes/R14-alias-of-lazy-error.sh) MATCH |
| [T15](c43-arithorder-battery/probes/T15-condition-writes-target.sh) MATCH | [C15](c43-arithorder-battery/probes/C15-sequenced-bits.sh) MATCH | [A15](c43-arithorder-battery/probes/A15-double-test.sh) MATCH | [S15](c43-arithorder-battery/probes/S15-indexed-chain.sh) MATCH | [F15](c43-arithorder-battery/probes/F15-forward-swapped.sh) MATCH | [L15](c43-arithorder-battery/probes/L15-skip-nested-array.sh) MATCH | [R15](c43-arithorder-battery/probes/R15-deferred-shift.sh) MATCH |
| [T16](c43-arithorder-battery/probes/T16-false-arm-sequence.sh) MATCH | [C16](c43-arithorder-battery/probes/C16-chain-inner-comma.sh) MATCH | [A16](c43-arithorder-battery/probes/A16-index-through-assignment.sh) MATCH | [S16](c43-arithorder-battery/probes/S16-index-assign-cursor.sh) MATCH | [F16](c43-arithorder-battery/probes/F16-return-vector.sh) MATCH | [L16](c43-arithorder-battery/probes/L16-second-array.sh) MATCH | [R16](c43-arithorder-battery/probes/R16-post-bound-early.sh) MATCH |
| [T17](c43-arithorder-battery/probes/T17-skipped-recursive-value.sh) MATCH | [C17](c43-arithorder-battery/probes/C17-restore-temp.sh) MATCH | [A17](c43-arithorder-battery/probes/A17-ref-in-condition.sh) MATCH | [S17](c43-arithorder-battery/probes/S17-index-ref-value.sh) MATCH | [F17](c43-arithorder-battery/probes/F17-dynamic-local.sh) MATCH | [L17](c43-arithorder-battery/probes/L17-and-choice.sh) MATCH | [R17](c43-arithorder-battery/probes/R17-local-resolution.sh) MATCH |
| [T18](c43-arithorder-battery/probes/T18-expansion-before-choice.sh) MATCH | [C18](c43-arithorder-battery/probes/C18-index-rhs-sequence.sh) MATCH | [A18](c43-arithorder-battery/probes/A18-assign-prefix-then-check.sh) MATCH | [S18](c43-arithorder-battery/probes/S18-index-choice.sh) MATCH | [F18](c43-arithorder-battery/probes/F18-index-writing-arguments.sh) MATCH | [L18](c43-arithorder-battery/probes/L18-eager-embedded-expansion.sh) MATCH | [R18](c43-arithorder-battery/probes/R18-integer-materialization.sh) MATCH |
| [T19](c43-arithorder-battery/probes/T19-false-test-postfix-status.sh) MATCH | [C19](c43-arithorder-battery/probes/C19-sequence-through-name.sh) MATCH | [A19](c43-arithorder-battery/probes/A19-while-captures-final-zero.sh) MATCH | [S19](c43-arithorder-battery/probes/S19-expansion-pair.sh) MATCH | [F19](c43-arithorder-battery/probes/F19-arguments-vs-body.sh) MATCH | [L19](c43-arithorder-battery/probes/L19-guard-assign-again.sh) MATCH | [R19](c43-arithorder-battery/probes/R19-positional-recursion.sh) MATCH |
| [T20](c43-arithorder-battery/probes/T20-assigned-arm-result.sh) MATCH | [C20](c43-arithorder-battery/probes/C20-let-multiple-lists.sh) MATCH | [A20](c43-arithorder-battery/probes/A20-until-postfix.sh) MATCH | [S20](c43-arithorder-battery/probes/S20-assignment-word.sh) MATCH | [F20](c43-arithorder-battery/probes/F20-repeated-call.sh) MATCH | [L20](c43-arithorder-battery/probes/L20-compare-before-or.sh) MATCH | [R20](c43-arithorder-battery/probes/R20-nameref-through-expression.sh) MATCH |
| [T21](c43-arithorder-battery/probes/T21-conditional-shift.sh) MATCH | [C21](c43-arithorder-battery/probes/C21-for-update-order.sh) MATCH | [A21](c43-arithorder-battery/probes/A21-for-lookahead.sh) MATCH | [S21](c43-arithorder-battery/probes/S21-append-word.sh) MATCH | [F21](c43-arithorder-battery/probes/F21-lazy-positional.sh) MATCH | [L21](c43-arithorder-battery/probes/L21-and-loop-zero-sentinel.sh) MATCH | [R21](c43-arithorder-battery/probes/R21-terminating-self-reference.sh) MATCH |
| [T22](c43-arithorder-battery/probes/T22-choice-as-exponent.sh) MATCH | [C22](c43-arithorder-battery/probes/C22-loop-final-test.sh) MATCH | [A22](c43-arithorder-battery/probes/A22-elif-reuses-first-write.sh) MATCH | [S22](c43-arithorder-battery/probes/S22-indexed-integer-array.sh) MATCH | [F22](c43-arithorder-battery/probes/F22-assign-parameter.sh) MATCH | [L22](c43-arithorder-battery/probes/L22-skipped-rhs-status.sh) MATCH | [R22](c43-arithorder-battery/probes/R22-mutual-termination.sh) MATCH |
| [T23](c43-arithorder-battery/probes/T23-self-modified-test.sh) MATCH | [C23](c43-arithorder-battery/probes/C23-integer-declaration.sh) MATCH | [A23](c43-arithorder-battery/probes/A23-integer-test-lhs.sh) MATCH | [S23](c43-arithorder-battery/probes/S23-parameter-default-index.sh) **DIFFERENCE** | [F23](c43-arithorder-battery/probes/F23-array-slice.sh) **DIFFERENCE** | [L23](c43-arithorder-battery/probes/L23-skipped-recursion.sh) MATCH | [R23](c43-arithorder-battery/probes/R23-rebind-between-reads.sh) MATCH |
| [T24](c43-arithorder-battery/probes/T24-choice-loop.sh) MATCH | [C24](c43-arithorder-battery/probes/C24-list-fault-boundary.sh) **DIFFERENCE** | [A24](c43-arithorder-battery/probes/A24-let-assignment-status.sh) MATCH | [S24](c43-arithorder-battery/probes/S24-unset-index.sh) MATCH | [F24](c43-arithorder-battery/probes/F24-stderr-and-return.sh) MATCH | [L24](c43-arithorder-battery/probes/L24-boolean-result-versus-state.sh) MATCH | [R24](c43-arithorder-battery/probes/R24-deferred-index-of-self.sh) MATCH |
| [T25](c43-arithorder-battery/probes/T25-condition-saves-old-index.sh) MATCH | [C25](c43-arithorder-battery/probes/C25-plain-division-boundary.sh) MATCH | [A25](c43-arithorder-battery/probes/A25-rewrite-test-in-index.sh) MATCH | [S25](c43-arithorder-battery/probes/S25-existing-default-index.sh) MATCH | [F25](c43-arithorder-battery/probes/F25-fixed-length-slice.sh) MATCH | [L25](c43-arithorder-battery/probes/L25-guarded-nameref.sh) MATCH | [R25](c43-arithorder-battery/probes/R25-increment-nameref.sh) MATCH |
| [T26](c43-arithorder-battery/probes/T26-active-then-skipped-ref.sh) MATCH | [C26](c43-arithorder-battery/probes/C26-last-compound-fault.sh) MATCH | [A26](c43-arithorder-battery/probes/A26-named-target.sh) MATCH | [S26](c43-arithorder-battery/probes/S26-missing-read-only-default.sh) **DIFFERENCE** | [F26](c43-arithorder-battery/probes/F26-decrementing-slice.sh) **DIFFERENCE** | [L26](c43-arithorder-battery/probes/L26-lazy-rhs-in-value.sh) MATCH | [R26](c43-arithorder-battery/probes/R26-chain-named-subscript.sh) MATCH |
| [T27](c43-arithorder-battery/probes/T27-skipped-middle-comma.sh) MATCH | [C27](c43-arithorder-battery/probes/C27-completed-division.sh) MATCH | [A27](c43-arithorder-battery/probes/A27-same-target-chain.sh) MATCH | [S27](c43-arithorder-battery/probes/S27-adjacent-index-and-count.sh) MATCH | [F27](c43-arithorder-battery/probes/F27-scalar-slice.sh) MATCH | [L27](c43-arithorder-battery/probes/L27-fault-guarded-by-index.sh) MATCH | [R27](c43-arithorder-battery/probes/R27-plain-assignment-nameref.sh) MATCH |
| [T28](c43-arithorder-battery/probes/T28-branch-return-code.sh) MATCH | [C28](c43-arithorder-battery/probes/C28-reverse-cursor-loop.sh) MATCH | [A28](c43-arithorder-battery/probes/A28-indirect-write-test.sh) MATCH | [S28](c43-arithorder-battery/probes/S28-indexed-length.sh) MATCH | [F28](c43-arithorder-battery/probes/F28-positional-slice.sh) **DIFFERENCE** | [L28](c43-arithorder-battery/probes/L28-nested-boolean-write.sh) MATCH | [R28](c43-arithorder-battery/probes/R28-recursion-into-local-index.sh) MATCH |
