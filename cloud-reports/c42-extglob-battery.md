# C42 · Extended globbing in rubash

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)** · system reference at `/usr/bin/bash`

**221 probes · 197 MATCH · 24 DIFFERENCE** against the rubash debug build from `305f14c0d`. Each probe counts once. The counts exclude reruns and reductions. These results describe the two executables on this Linux host and do not certify compatibility with the project's WSL baseline.

[Probe ledger](#probe-ledger) · [Difference dossiers](#difference-dossiers) · [Replay](#replay) · [Full byte records](c42-extglob-battery/results.json)

| Family | Probes | MATCH | DIFFERENCE |
| --- | ---: | ---: | ---: |
| A · `[[ ]]` with literals, computed patterns, nesting and option changes | 43 | 34 | 9 |
| B · `case` with alternatives, fallthrough, functions and substitutions | 27 | 24 | 3 |
| C · Parameter expansion, removal, replacement, case conversion and arrays | 38 | 35 | 3 |
| D · Pathname expansion, dotfiles, slash boundaries, redirection and `globstar` | 44 | 40 | 4 |
| E · FNM-style string edges, brackets, escaping, control bytes and locales | 36 | 35 | 1 |
| F · Disabled extglob, parse timing and option scope | 33 | 29 | 4 |
| **Total** | **221** | **197** | **24** |

Of the original differences, **18** changed only stdout, **3** changed only stderr, and **3** changed both streams and exit status. In **21** matches both shells wrote identical nonempty stderr. A shared failure can therefore be a MATCH.

## What distinguished the runs

- **Empty matches.** In each family A difference, only the first input changes the `[[ ]]` result. [A16](#a16) and [A22](#a22) leave a literal suffix for the rest of the pattern. [A39](#a39) and [A40](#a40) isolate empty `@()` and `+()`. Both shells agree on A43, which places an empty arm under `*(...)`.
- **Case patterns.** In [B06](#b06) and [B25](#b25), rubash selects the fallback when entering the first arm would require a zero-length match. The remaining inputs in both loops agree.
- **Substitution.** [C18](#c18) and [C38](#c38) differ with the empty arm in opposite positions. The prefix-anchored [C36](#c36) differs while the suffix-anchored C37 agrees.
- **Pathnames.** Rubash passed each differing `globstar` pattern through literally. [D42](#d42) reproduces this without any subdirectories. D44 uses the same `**/` shape with `globstar` off and agrees.
- **With extglob off.** Both shells evaluate all five operators inside `[[ ]]` in A30–A34. Both reject the unquoted argument forms in F01–F05 and the literal `case` patterns in F06–F07 at `(`, exiting with status 2. Both also diagnose the array literal in F09, then print a newline and exit with status 0.
- **Parsing.** [B23](#b23), [F26](#f26) and [F31](#f31) split between a syntax error and execution. [E05](#e05), [F18](#f18) and [F20](#f20) differ only in diagnostics. Passing E05's pattern through a variable in E33 results in a MATCH.

## Replay

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

The corpus consists of original scripts written for this run. It exercises `?(...)`, `*(...)`, `+(...)`, `@(...)` and `!(...)`, separately and together. No published test corpus was imported.

| Executable | Observed identity | SHA-256 of executable |
| --- | --- | --- |
| `target/c42-build/debug/rubash` | `GNU bash, version 5.3.20(1)-release (x86_64-pc-linux-gnu)`, `build: 305f14c0d (debug)` | `41aa6cede8e5f1223aa1a0d9d9c79a5080039105efb7c1921d3c9622ea2a2cfe` |
| `/usr/bin/bash` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | `223fe8564b60636bc738b6178d3ba9a50ef7d791266b0efae6363bb716e4c47f` |

The source revision was `305f14c0d43e6380fdd6825da6b3515f0367f0a2` on `origin/main` when the branch was created. The recorded rubash banner identifies itself as GNU bash. The executable was built from that checkout with Cargo. Run from the repository root with Cargo on `PATH`.

```sh
cargo build --locked --bin rubash --target-dir target/c42-build
python3 cloud-reports/c42-extglob-battery/replay.py target/c42-build/debug/rubash
```

The [replay tool](c42-extglob-battery/replay.py) reads each file as bytes and checks its SHA-256, both shells’ observations, all reduced scripts and the system version against [results.json](c42-extglob-battery/results.json). A rebuild on this report branch may show a later Git stamp. Replay prints the banner and compares the observations independently of that stamp.

- Each invocation has a new empty `work/` directory, with the identical LF-terminated source saved one level above as `p.sh`. Both executables receive `../p.sh` as their only argument. This fixes the filename in diagnostics and keeps the script out of pathname matches. Run an individual reproduction with this same layout and fresh fixtures for each shell.
- The complete supplied environment is `PATH=/usr/bin:/bin`, `LC_ALL=C`, `HOME=.` and `TZ=UTC`. E29 and E30 set `LC_ALL=C.UTF-8` inside the script. Standard input comes from `/dev/null`. Each process has a five-second timeout. All corpus scripts and reported reductions completed with ordinary exit statuses.
- MATCH requires equal raw stdout, equal raw stderr and equal numeric exit status. There is no decoding, merging, trimming, reordering or diagnostic normalization before comparison. In JSON the stream strings use a one-to-one Latin-1 byte mapping. Recover a stream with `value.encode("latin1")`. For example, C33 emits embedded NUL bytes.
- For A and E loops, each output digit is the immediately preceding conditional status in input order. A zero means true. In B loops `Y` means the pattern arm ran and `n` means fallback. In the D probes using `set --`, the positional parameter list records the expansion and the argument count disambiguates an empty list. The ledger lists the final process status, which can differ from the per-input statuses.

## Probe ledger

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)** · The exit column lists rubash first and system Bash second. Select a script to inspect the source or a DIFFERENCE to open its dossier.

| Probe | Verdict | Exit R / B | Differing fields |
| --- | --- | ---: | --- |
| [`A01-optional-infix.sh`](c42-extglob-battery/A01-optional-infix.sh) | MATCH | 0 / 0 | — |
| [`A02-star-two-widths.sh`](c42-extglob-battery/A02-star-two-widths.sh) | MATCH | 0 / 0 | — |
| [`A03-plus-segments.sh`](c42-extglob-battery/A03-plus-segments.sh) | MATCH | 0 / 0 | — |
| [`A04-exactly-one.sh`](c42-extglob-battery/A04-exactly-one.sh) | MATCH | 0 / 0 | — |
| [`A05-exclude-token.sh`](c42-extglob-battery/A05-exclude-token.sh) | MATCH | 0 / 0 | — |
| [`A06-negative-vs-inequality.sh`](c42-extglob-battery/A06-negative-vs-inequality.sh) | MATCH | 0 / 0 | — |
| [`A07-two-optionals.sh`](c42-extglob-battery/A07-two-optionals.sh) | MATCH | 0 / 0 | — |
| [`A08-overlap-needs-retry.sh`](c42-extglob-battery/A08-overlap-needs-retry.sh) | MATCH | 0 / 0 | — |
| [`A09-adjacent-runs.sh`](c42-extglob-battery/A09-adjacent-runs.sh) | MATCH | 0 / 0 | — |
| [`A10-negation-gives-back-suffix.sh`](c42-extglob-battery/A10-negation-gives-back-suffix.sh) | MATCH | 0 / 0 | — |
| [`A11-negation-between-stars.sh`](c42-extglob-battery/A11-negation-between-stars.sh) | MATCH | 0 / 0 | — |
| [`A12-two-negations.sh`](c42-extglob-battery/A12-two-negations.sh) | MATCH | 0 / 0 | — |
| [`A13-nested-literal-choice.sh`](c42-extglob-battery/A13-nested-literal-choice.sh) | MATCH | 0 / 0 | — |
| [`A14-negated-run.sh`](c42-extglob-battery/A14-negated-run.sh) | MATCH | 0 / 0 | — |
| [`A15-double-complement.sh`](c42-extglob-battery/A15-double-complement.sh) | MATCH | 0 / 0 | — |
| [`A16-positive-around-negative.sh`](c42-extglob-battery/A16-positive-around-negative.sh) | [DIFFERENCE](#a16) | 0 / 0 | stdout |
| [`A17-repeat-nullable.sh`](c42-extglob-battery/A17-repeat-nullable.sh) | MATCH | 0 / 0 | — |
| [`A18-plus-empty-alternative.sh`](c42-extglob-battery/A18-plus-empty-alternative.sh) | [DIFFERENCE](#a18) | 0 / 0 | stdout |
| [`A19-trailing-empty-branch.sh`](c42-extglob-battery/A19-trailing-empty-branch.sh) | [DIFFERENCE](#a19) | 0 / 0 | stdout |
| [`A20-star-empty-group.sh`](c42-extglob-battery/A20-star-empty-group.sh) | MATCH | 0 / 0 | — |
| [`A21-negate-empty-group.sh`](c42-extglob-battery/A21-negate-empty-group.sh) | MATCH | 0 / 0 | — |
| [`A22-deep-stack.sh`](c42-extglob-battery/A22-deep-stack.sh) | [DIFFERENCE](#a22) | 0 / 0 | stdout |
| [`A23-five-operators.sh`](c42-extglob-battery/A23-five-operators.sh) | MATCH | 0 / 0 | — |
| [`A24-dynamic-rhs.sh`](c42-extglob-battery/A24-dynamic-rhs.sh) | MATCH | 0 / 0 | — |
| [`A25-quoted-rhs.sh`](c42-extglob-battery/A25-quoted-rhs.sh) | MATCH | 0 / 0 | — |
| [`A26-partly-quoted-arm.sh`](c42-extglob-battery/A26-partly-quoted-arm.sh) | MATCH | 0 / 0 | — |
| [`A27-injected-pipe.sh`](c42-extglob-battery/A27-injected-pipe.sh) | MATCH | 0 / 0 | — |
| [`A28-command-in-alternative.sh`](c42-extglob-battery/A28-command-in-alternative.sh) | MATCH | 0 / 0 | — |
| [`A29-nocasematch-nested.sh`](c42-extglob-battery/A29-nocasematch-nested.sh) | MATCH | 0 / 0 | — |
| [`A30-off-optional.sh`](c42-extglob-battery/A30-off-optional.sh) | MATCH | 0 / 0 | — |
| [`A31-off-star.sh`](c42-extglob-battery/A31-off-star.sh) | MATCH | 0 / 0 | — |
| [`A32-off-plus.sh`](c42-extglob-battery/A32-off-plus.sh) | MATCH | 0 / 0 | — |
| [`A33-off-exact.sh`](c42-extglob-battery/A33-off-exact.sh) | MATCH | 0 / 0 | — |
| [`A34-off-negative.sh`](c42-extglob-battery/A34-off-negative.sh) | MATCH | 0 / 0 | — |
| [`A35-off-nested.sh`](c42-extglob-battery/A35-off-nested.sh) | [DIFFERENCE](#a35) | 0 / 0 | stdout |
| [`A36-compound-short-circuit.sh`](c42-extglob-battery/A36-compound-short-circuit.sh) | MATCH | 0 / 0 | — |
| [`A37-status-only.sh`](c42-extglob-battery/A37-status-only.sh) | MATCH | 1 / 1 | — |
| [`A38-single-equals.sh`](c42-extglob-battery/A38-single-equals.sh) | MATCH | 0 / 0 | — |
| [`A39-empty-one.sh`](c42-extglob-battery/A39-empty-one.sh) | [DIFFERENCE](#a39) | 0 / 0 | stdout |
| [`A40-empty-plus.sh`](c42-extglob-battery/A40-empty-plus.sh) | [DIFFERENCE](#a40) | 0 / 0 | stdout |
| [`A41-nullable-last-arm.sh`](c42-extglob-battery/A41-nullable-last-arm.sh) | [DIFFERENCE](#a41) | 0 / 0 | stdout |
| [`A42-empty-follows-literal.sh`](c42-extglob-battery/A42-empty-follows-literal.sh) | [DIFFERENCE](#a42) | 0 / 0 | stdout |
| [`A43-empty-under-star.sh`](c42-extglob-battery/A43-empty-under-star.sh) | MATCH | 0 / 0 | — |
| [`B01-optional-unit.sh`](c42-extglob-battery/B01-optional-unit.sh) | MATCH | 0 / 0 | — |
| [`B02-repeat-with-delimiter.sh`](c42-extglob-battery/B02-repeat-with-delimiter.sh) | MATCH | 0 / 0 | — |
| [`B03-plus-ambiguous.sh`](c42-extglob-battery/B03-plus-ambiguous.sh) | MATCH | 0 / 0 | — |
| [`B04-exact-or-outer.sh`](c42-extglob-battery/B04-exact-or-outer.sh) | MATCH | 0 / 0 | — |
| [`B05-negative-extension.sh`](c42-extglob-battery/B05-negative-extension.sh) | MATCH | 0 / 0 | — |
| [`B06-empty-first.sh`](c42-extglob-battery/B06-empty-first.sh) | [DIFFERENCE](#b06) | 0 / 0 | stdout |
| [`B07-three-level.sh`](c42-extglob-battery/B07-three-level.sh) | MATCH | 0 / 0 | — |
| [`B08-negate-nested-union.sh`](c42-extglob-battery/B08-negate-nested-union.sh) | MATCH | 0 / 0 | — |
| [`B09-optional-after-negative.sh`](c42-extglob-battery/B09-optional-after-negative.sh) | MATCH | 0 / 0 | — |
| [`B10-star-around-negative.sh`](c42-extglob-battery/B10-star-around-negative.sh) | MATCH | 0 / 0 | — |
| [`B11-explicit-left-paren.sh`](c42-extglob-battery/B11-explicit-left-paren.sh) | MATCH | 0 / 0 | — |
| [`B12-quoted-or.sh`](c42-extglob-battery/B12-quoted-or.sh) | MATCH | 0 / 0 | — |
| [`B13-quoted-close.sh`](c42-extglob-battery/B13-quoted-close.sh) | MATCH | 0 / 0 | — |
| [`B14-escaped-open.sh`](c42-extglob-battery/B14-escaped-open.sh) | MATCH | 0 / 0 | — |
| [`B15-quoted-group.sh`](c42-extglob-battery/B15-quoted-group.sh) | MATCH | 0 / 0 | — |
| [`B16-variable-branch.sh`](c42-extglob-battery/B16-variable-branch.sh) | MATCH | 0 / 0 | — |
| [`B17-pattern-from-array.sh`](c42-extglob-battery/B17-pattern-from-array.sh) | MATCH | 0 / 0 | — |
| [`B18-casefold-exclusion.sh`](c42-extglob-battery/B18-casefold-exclusion.sh) | MATCH | 0 / 0 | — |
| [`B19-slash-as-character.sh`](c42-extglob-battery/B19-slash-as-character.sh) | MATCH | 0 / 0 | — |
| [`B20-retest-next.sh`](c42-extglob-battery/B20-retest-next.sh) | MATCH | 0 / 0 | — |
| [`B21-fallthrough.sh`](c42-extglob-battery/B21-fallthrough.sh) | MATCH | 0 / 0 | — |
| [`B22-function-toggle.sh`](c42-extglob-battery/B22-function-toggle.sh) | MATCH | 0 / 0 | — |
| [`B23-inside-command-substitution.sh`](c42-extglob-battery/B23-inside-command-substitution.sh) | [DIFFERENCE](#b23) | 2 / 0 | stdout, stderr, status |
| [`B24-case-in-substitution-arm.sh`](c42-extglob-battery/B24-case-in-substitution-arm.sh) | MATCH | 0 / 0 | — |
| [`B25-nullable-middle.sh`](c42-extglob-battery/B25-nullable-middle.sh) | [DIFFERENCE](#b25) | 0 / 0 | stdout |
| [`B26-optional-empty.sh`](c42-extglob-battery/B26-optional-empty.sh) | MATCH | 0 / 0 | — |
| [`B27-nested-in-comsub-data.sh`](c42-extglob-battery/B27-nested-in-comsub-data.sh) | MATCH | 0 / 0 | — |
| [`C01-short-optional-prefix.sh`](c42-extglob-battery/C01-short-optional-prefix.sh) | MATCH | 0 / 0 | — |
| [`C02-long-optional-prefix.sh`](c42-extglob-battery/C02-long-optional-prefix.sh) | MATCH | 0 / 0 | — |
| [`C03-short-repeated-prefix.sh`](c42-extglob-battery/C03-short-repeated-prefix.sh) | MATCH | 0 / 0 | — |
| [`C04-long-repeated-prefix.sh`](c42-extglob-battery/C04-long-repeated-prefix.sh) | MATCH | 0 / 0 | — |
| [`C05-short-plus-overlap.sh`](c42-extglob-battery/C05-short-plus-overlap.sh) | MATCH | 0 / 0 | — |
| [`C06-long-plus-digits.sh`](c42-extglob-battery/C06-long-plus-digits.sh) | MATCH | 0 / 0 | — |
| [`C07-exact-short-suffix.sh`](c42-extglob-battery/C07-exact-short-suffix.sh) | MATCH | 0 / 0 | — |
| [`C08-exact-long-suffix.sh`](c42-extglob-battery/C08-exact-long-suffix.sh) | MATCH | 0 / 0 | — |
| [`C09-short-plus-suffix.sh`](c42-extglob-battery/C09-short-plus-suffix.sh) | MATCH | 0 / 0 | — |
| [`C10-long-plus-suffix.sh`](c42-extglob-battery/C10-long-plus-suffix.sh) | MATCH | 0 / 0 | — |
| [`C11-exclude-prefix-until-dot.sh`](c42-extglob-battery/C11-exclude-prefix-until-dot.sh) | MATCH | 0 / 0 | — |
| [`C12-exclude-suffix-after-dot.sh`](c42-extglob-battery/C12-exclude-suffix-after-dot.sh) | MATCH | 0 / 0 | — |
| [`C13-nested-anchored-trim.sh`](c42-extglob-battery/C13-nested-anchored-trim.sh) | MATCH | 0 / 0 | — |
| [`C14-replace-once.sh`](c42-extglob-battery/C14-replace-once.sh) | MATCH | 0 / 0 | — |
| [`C15-global-longest.sh`](c42-extglob-battery/C15-global-longest.sh) | MATCH | 0 / 0 | — |
| [`C16-global-elide-runs.sh`](c42-extglob-battery/C16-global-elide-runs.sh) | MATCH | 0 / 0 | — |
| [`C17-global-nullable.sh`](c42-extglob-battery/C17-global-nullable.sh) | MATCH | 0 / 0 | — |
| [`C18-global-empty-alternative.sh`](c42-extglob-battery/C18-global-empty-alternative.sh) | [DIFFERENCE](#c18) | 0 / 0 | stdout |
| [`C19-global-star.sh`](c42-extglob-battery/C19-global-star.sh) | MATCH | 0 / 0 | — |
| [`C20-global-negated.sh`](c42-extglob-battery/C20-global-negated.sh) | MATCH | 0 / 0 | — |
| [`C21-replace-prefix.sh`](c42-extglob-battery/C21-replace-prefix.sh) | MATCH | 0 / 0 | — |
| [`C22-replace-suffix.sh`](c42-extglob-battery/C22-replace-suffix.sh) | MATCH | 0 / 0 | — |
| [`C23-replace-quoted-arm.sh`](c42-extglob-battery/C23-replace-quoted-arm.sh) | MATCH | 0 / 0 | — |
| [`C24-patsub-ampersand.sh`](c42-extglob-battery/C24-patsub-ampersand.sh) | MATCH | 0 / 0 | — |
| [`C25-pattern-variable.sh`](c42-extglob-battery/C25-pattern-variable.sh) | MATCH | 0 / 0 | — |
| [`C26-quoted-pattern-variable.sh`](c42-extglob-battery/C26-quoted-pattern-variable.sh) | MATCH | 0 / 0 | — |
| [`C27-escaped-path-separator.sh`](c42-extglob-battery/C27-escaped-path-separator.sh) | MATCH | 0 / 0 | — |
| [`C28-command-built-pattern.sh`](c42-extglob-battery/C28-command-built-pattern.sh) | MATCH | 0 / 0 | — |
| [`C29-upper-select.sh`](c42-extglob-battery/C29-upper-select.sh) | MATCH | 0 / 0 | — |
| [`C30-lower-except.sh`](c42-extglob-battery/C30-lower-except.sh) | MATCH | 0 / 0 | — |
| [`C31-folded-replacement.sh`](c42-extglob-battery/C31-folded-replacement.sh) | MATCH | 0 / 0 | — |
| [`C32-array-trim.sh`](c42-extglob-battery/C32-array-trim.sh) | MATCH | 0 / 0 | — |
| [`C33-positional-global.sh`](c42-extglob-battery/C33-positional-global.sh) | MATCH | 0 / 0 | — |
| [`C34-array-replace-suffix.sh`](c42-extglob-battery/C34-array-replace-suffix.sh) | MATCH | 0 / 0 | — |
| [`C35-nested-default.sh`](c42-extglob-battery/C35-nested-default.sh) | MATCH | 0 / 0 | — |
| [`C36-nullable-at-start.sh`](c42-extglob-battery/C36-nullable-at-start.sh) | [DIFFERENCE](#c36) | 0 / 0 | stdout |
| [`C37-nullable-at-end.sh`](c42-extglob-battery/C37-nullable-at-end.sh) | MATCH | 0 / 0 | — |
| [`C38-leading-empty-global.sh`](c42-extglob-battery/C38-leading-empty-global.sh) | [DIFFERENCE](#c38) | 0 / 0 | stdout |
| [`D01-optional.sh`](c42-extglob-battery/D01-optional.sh) | MATCH | 0 / 0 | — |
| [`D02-star.sh`](c42-extglob-battery/D02-star.sh) | MATCH | 0 / 0 | — |
| [`D03-plus.sh`](c42-extglob-battery/D03-plus.sh) | MATCH | 0 / 0 | — |
| [`D04-one-of.sh`](c42-extglob-battery/D04-one-of.sh) | MATCH | 0 / 0 | — |
| [`D05-negative.sh`](c42-extglob-battery/D05-negative.sh) | MATCH | 0 / 0 | — |
| [`D06-compound.sh`](c42-extglob-battery/D06-compound.sh) | MATCH | 0 / 0 | — |
| [`D07-negative-in-stem.sh`](c42-extglob-battery/D07-negative-in-stem.sh) | MATCH | 0 / 0 | — |
| [`D08-negated-union.sh`](c42-extglob-battery/D08-negated-union.sh) | MATCH | 0 / 0 | — |
| [`D09-hidden-implicit.sh`](c42-extglob-battery/D09-hidden-implicit.sh) | MATCH | 0 / 0 | — |
| [`D10-hidden-explicit.sh`](c42-extglob-battery/D10-hidden-explicit.sh) | MATCH | 0 / 0 | — |
| [`D11-hidden-dotglob.sh`](c42-extglob-battery/D11-hidden-dotglob.sh) | MATCH | 0 / 0 | — |
| [`D12-nullable-before-dot.sh`](c42-extglob-battery/D12-nullable-before-dot.sh) | MATCH | 0 / 0 | — |
| [`D13-literal-dot-branch.sh`](c42-extglob-battery/D13-literal-dot-branch.sh) | MATCH | 0 / 0 | — |
| [`D14-dot-and-dotdot.sh`](c42-extglob-battery/D14-dot-and-dotdot.sh) | MATCH | 0 / 0 | — |
| [`D15-nullglob.sh`](c42-extglob-battery/D15-nullglob.sh) | MATCH | 0 / 0 | — |
| [`D16-failglob.sh`](c42-extglob-battery/D16-failglob.sh) | MATCH | 0 / 0 | — |
| [`D17-noglob.sh`](c42-extglob-battery/D17-noglob.sh) | MATCH | 0 / 0 | — |
| [`D18-casefold.sh`](c42-extglob-battery/D18-casefold.sh) | MATCH | 0 / 0 | — |
| [`D19-globignore.sh`](c42-extglob-battery/D19-globignore.sh) | MATCH | 0 / 0 | — |
| [`D20-two-components.sh`](c42-extglob-battery/D20-two-components.sh) | MATCH | 0 / 0 | — |
| [`D21-dir-only.sh`](c42-extglob-battery/D21-dir-only.sh) | MATCH | 0 / 0 | — |
| [`D22-nested-dot.sh`](c42-extglob-battery/D22-nested-dot.sh) | MATCH | 0 / 0 | — |
| [`D23-slash-in-branch.sh`](c42-extglob-battery/D23-slash-in-branch.sh) | MATCH | 0 / 0 | — |
| [`D24-globstar.sh`](c42-extglob-battery/D24-globstar.sh) | [DIFFERENCE](#d24) | 0 / 0 | stdout |
| [`D25-space-quoted.sh`](c42-extglob-battery/D25-space-quoted.sh) | MATCH | 0 / 0 | — |
| [`D26-escaped-pipe.sh`](c42-extglob-battery/D26-escaped-pipe.sh) | MATCH | 0 / 0 | — |
| [`D27-escaped-close.sh`](c42-extglob-battery/D27-escaped-close.sh) | MATCH | 0 / 0 | — |
| [`D28-wildcard-quoted.sh`](c42-extglob-battery/D28-wildcard-quoted.sh) | MATCH | 0 / 0 | — |
| [`D29-range-and-minus.sh`](c42-extglob-battery/D29-range-and-minus.sh) | MATCH | 0 / 0 | — |
| [`D30-bracket-close.sh`](c42-extglob-battery/D30-bracket-close.sh) | MATCH | 0 / 0 | — |
| [`D31-via-variable.sh`](c42-extglob-battery/D31-via-variable.sh) | MATCH | 0 / 0 | — |
| [`D32-quoted-variable.sh`](c42-extglob-battery/D32-quoted-variable.sh) | MATCH | 0 / 0 | — |
| [`D33-brace-first.sh`](c42-extglob-battery/D33-brace-first.sh) | MATCH | 0 / 0 | — |
| [`D34-array-assignment.sh`](c42-extglob-battery/D34-array-assignment.sh) | MATCH | 0 / 0 | — |
| [`D35-escaped-backslash.sh`](c42-extglob-battery/D35-escaped-backslash.sh) | MATCH | 0 / 0 | — |
| [`D36-whitespace-class.sh`](c42-extglob-battery/D36-whitespace-class.sh) | MATCH | 0 / 0 | — |
| [`D37-ignored-leading-dot.sh`](c42-extglob-battery/D37-ignored-leading-dot.sh) | MATCH | 0 / 0 | — |
| [`D38-split-pattern.sh`](c42-extglob-battery/D38-split-pattern.sh) | MATCH | 0 / 0 | — |
| [`D39-redirection.sh`](c42-extglob-battery/D39-redirection.sh) | MATCH | 0 / 0 | — |
| [`D40-ambiguous-redirection.sh`](c42-extglob-battery/D40-ambiguous-redirection.sh) | MATCH | 0 / 0 | — |
| [`D41-globstar-after-group.sh`](c42-extglob-battery/D41-globstar-after-group.sh) | [DIFFERENCE](#d41) | 0 / 0 | stdout |
| [`D42-globstar-no-subdir.sh`](c42-extglob-battery/D42-globstar-no-subdir.sh) | [DIFFERENCE](#d42) | 0 / 0 | stdout |
| [`D43-globstar-except.sh`](c42-extglob-battery/D43-globstar-except.sh) | [DIFFERENCE](#d43) | 0 / 0 | stdout |
| [`D44-globstar-off.sh`](c42-extglob-battery/D44-globstar-off.sh) | MATCH | 0 / 0 | — |
| [`E01-literal-period.sh`](c42-extglob-battery/E01-literal-period.sh) | MATCH | 0 / 0 | — |
| [`E02-slash-wildcard.sh`](c42-extglob-battery/E02-slash-wildcard.sh) | MATCH | 0 / 0 | — |
| [`E03-leading-period.sh`](c42-extglob-battery/E03-leading-period.sh) | MATCH | 0 / 0 | — |
| [`E04-period-after-slash.sh`](c42-extglob-battery/E04-period-after-slash.sh) | MATCH | 0 / 0 | — |
| [`E05-bracket-rparen.sh`](c42-extglob-battery/E05-bracket-rparen.sh) | [DIFFERENCE](#e05) | 2 / 2 | stderr |
| [`E06-bracket-lparen.sh`](c42-extglob-battery/E06-bracket-lparen.sh) | MATCH | 2 / 2 | — |
| [`E07-bracket-pipe.sh`](c42-extglob-battery/E07-bracket-pipe.sh) | MATCH | 0 / 0 | — |
| [`E08-bracket-rbracket.sh`](c42-extglob-battery/E08-bracket-rbracket.sh) | MATCH | 0 / 0 | — |
| [`E09-bracket-lbracket.sh`](c42-extglob-battery/E09-bracket-lbracket.sh) | MATCH | 0 / 0 | — |
| [`E10-bracket-invert.sh`](c42-extglob-battery/E10-bracket-invert.sh) | MATCH | 0 / 0 | — |
| [`E11-bracket-caret.sh`](c42-extglob-battery/E11-bracket-caret.sh) | MATCH | 0 / 0 | — |
| [`E12-bracket-dash.sh`](c42-extglob-battery/E12-bracket-dash.sh) | MATCH | 0 / 0 | — |
| [`E13-range-mixed.sh`](c42-extglob-battery/E13-range-mixed.sh) | MATCH | 0 / 0 | — |
| [`E14-class-blank.sh`](c42-extglob-battery/E14-class-blank.sh) | MATCH | 0 / 0 | — |
| [`E15-class-punctuation.sh`](c42-extglob-battery/E15-class-punctuation.sh) | MATCH | 0 / 0 | — |
| [`E16-class-controls.sh`](c42-extglob-battery/E16-class-controls.sh) | MATCH | 0 / 0 | — |
| [`E17-class-hex.sh`](c42-extglob-battery/E17-class-hex.sh) | MATCH | 0 / 0 | — |
| [`E18-collating-symbol.sh`](c42-extglob-battery/E18-collating-symbol.sh) | MATCH | 0 / 0 | — |
| [`E19-equivalence-class.sh`](c42-extglob-battery/E19-equivalence-class.sh) | MATCH | 0 / 0 | — |
| [`E20-literal-star.sh`](c42-extglob-battery/E20-literal-star.sh) | MATCH | 0 / 0 | — |
| [`E21-literal-question.sh`](c42-extglob-battery/E21-literal-question.sh) | MATCH | 0 / 0 | — |
| [`E22-literal-backslash.sh`](c42-extglob-battery/E22-literal-backslash.sh) | MATCH | 0 / 0 | — |
| [`E23-escaped-pipe.sh`](c42-extglob-battery/E23-escaped-pipe.sh) | MATCH | 0 / 0 | — |
| [`E24-escaped-rparen.sh`](c42-extglob-battery/E24-escaped-rparen.sh) | MATCH | 0 / 0 | — |
| [`E25-escape-injected.sh`](c42-extglob-battery/E25-escape-injected.sh) | MATCH | 0 / 0 | — |
| [`E26-trailing-escape.sh`](c42-extglob-battery/E26-trailing-escape.sh) | MATCH | 0 / 0 | — |
| [`E27-newline-wild.sh`](c42-extglob-battery/E27-newline-wild.sh) | MATCH | 0 / 0 | — |
| [`E28-ascii-byte-width.sh`](c42-extglob-battery/E28-ascii-byte-width.sh) | MATCH | 0 / 0 | — |
| [`E29-utf8-width.sh`](c42-extglob-battery/E29-utf8-width.sh) | MATCH | 0 / 0 | — |
| [`E30-utf8-alpha.sh`](c42-extglob-battery/E30-utf8-alpha.sh) | MATCH | 0 / 0 | — |
| [`E31-literal-operators.sh`](c42-extglob-battery/E31-literal-operators.sh) | MATCH | 0 / 0 | — |
| [`E32-invalid-byte.sh`](c42-extglob-battery/E32-invalid-byte.sh) | MATCH | 0 / 0 | — |
| [`E33-indirect-rparen.sh`](c42-extglob-battery/E33-indirect-rparen.sh) | MATCH | 0 / 0 | — |
| [`E34-indirect-lparen.sh`](c42-extglob-battery/E34-indirect-lparen.sh) | MATCH | 0 / 0 | — |
| [`E35-escaped-bracket-close.sh`](c42-extglob-battery/E35-escaped-bracket-close.sh) | MATCH | 0 / 0 | — |
| [`E36-bracket-first-dash.sh`](c42-extglob-battery/E36-bracket-first-dash.sh) | MATCH | 0 / 0 | — |
| [`F01-word-optional.sh`](c42-extglob-battery/F01-word-optional.sh) | MATCH | 2 / 2 | — |
| [`F02-word-star.sh`](c42-extglob-battery/F02-word-star.sh) | MATCH | 2 / 2 | — |
| [`F03-word-plus.sh`](c42-extglob-battery/F03-word-plus.sh) | MATCH | 2 / 2 | — |
| [`F04-word-one.sh`](c42-extglob-battery/F04-word-one.sh) | MATCH | 2 / 2 | — |
| [`F05-word-negative.sh`](c42-extglob-battery/F05-word-negative.sh) | MATCH | 2 / 2 | — |
| [`F06-case-pattern.sh`](c42-extglob-battery/F06-case-pattern.sh) | MATCH | 2 / 2 | — |
| [`F07-case-negated.sh`](c42-extglob-battery/F07-case-negated.sh) | MATCH | 2 / 2 | — |
| [`F08-case-via-variable.sh`](c42-extglob-battery/F08-case-via-variable.sh) | MATCH | 0 / 0 | — |
| [`F09-array-literal.sh`](c42-extglob-battery/F09-array-literal.sh) | MATCH | 0 / 0 | — |
| [`F10-assignment.sh`](c42-extglob-battery/F10-assignment.sh) | MATCH | 2 / 2 | — |
| [`F11-pathname-variable.sh`](c42-extglob-battery/F11-pathname-variable.sh) | MATCH | 0 / 0 | — |
| [`F12-trim.sh`](c42-extglob-battery/F12-trim.sh) | MATCH | 0 / 0 | — |
| [`F13-substitute.sh`](c42-extglob-battery/F13-substitute.sh) | MATCH | 0 / 0 | — |
| [`F14-pattern-literal-trim.sh`](c42-extglob-battery/F14-pattern-literal-trim.sh) | MATCH | 0 / 0 | — |
| [`F15-quoted-argument.sh`](c42-extglob-battery/F15-quoted-argument.sh) | MATCH | 0 / 0 | — |
| [`F16-escaped-group.sh`](c42-extglob-battery/F16-escaped-group.sh) | MATCH | 0 / 0 | — |
| [`F17-eval-disabled.sh`](c42-extglob-battery/F17-eval-disabled.sh) | MATCH | 0 / 0 | — |
| [`F18-substitution.sh`](c42-extglob-battery/F18-substitution.sh) | [DIFFERENCE](#f18) | 2 / 2 | stderr |
| [`F19-group-late-enable.sh`](c42-extglob-battery/F19-group-late-enable.sh) | MATCH | 2 / 2 | — |
| [`F20-function-late-enable.sh`](c42-extglob-battery/F20-function-late-enable.sh) | [DIFFERENCE](#f20) | 2 / 2 | stderr |
| [`F21-if-late-enable.sh`](c42-extglob-battery/F21-if-late-enable.sh) | MATCH | 2 / 2 | — |
| [`F22-same-line-enable.sh`](c42-extglob-battery/F22-same-line-enable.sh) | MATCH | 2 / 2 | — |
| [`F23-eval-after-enable.sh`](c42-extglob-battery/F23-eval-after-enable.sh) | MATCH | 0 / 0 | — |
| [`F24-same-line-disable.sh`](c42-extglob-battery/F24-same-line-disable.sh) | MATCH | 0 / 0 | — |
| [`F25-disable-before-case.sh`](c42-extglob-battery/F25-disable-before-case.sh) | MATCH | 2 / 2 | — |
| [`F26-subshell-option-leak.sh`](c42-extglob-battery/F26-subshell-option-leak.sh) | [DIFFERENCE](#f26) | 2 / 0 | stdout, stderr, status |
| [`F27-off-after-test.sh`](c42-extglob-battery/F27-off-after-test.sh) | MATCH | 2 / 2 | — |
| [`F28-off-after-command.sh`](c42-extglob-battery/F28-off-after-command.sh) | MATCH | 2 / 2 | — |
| [`F29-disabled-dynamic-star.sh`](c42-extglob-battery/F29-disabled-dynamic-star.sh) | MATCH | 0 / 0 | — |
| [`F30-indirect-substitution.sh`](c42-extglob-battery/F30-indirect-substitution.sh) | MATCH | 0 / 0 | — |
| [`F31-subshell-enable.sh`](c42-extglob-battery/F31-subshell-enable.sh) | [DIFFERENCE](#f31) | 0 / 2 | stdout, stderr, status |
| [`F32-off-inside-function.sh`](c42-extglob-battery/F32-off-inside-function.sh) | MATCH | 2 / 2 | — |
| [`F33-off-inside-braces.sh`](c42-extglob-battery/F33-off-inside-braces.sh) | MATCH | 2 / 2 | — |

## Difference dossiers

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)** · 24 original differences, 17 distinct minimized scripts.

I isolated the failing input, removed unrelated commands and alternatives, shortened literals and fixtures, and reran both shells after reducing. The scripts below are the shortest witnesses found for the observed behavior. I checked single-byte deletions before the final LF and tried larger deletions, retaining the relevant operator, surrounding syntax and failure shape. This is local minimization. Different originals can converge on the same witness.

A reduced conditional can expose its result directly through exit status. In the substitution minima, `${#/@()/x}` uses the argument count `0` as a one-character subject. For 22 probes a collapsible intermediate run preserves more of the original pattern or context. Every code block marked as a script has one final LF.

Outputs use Python byte literals. `b''` denotes zero bytes, `\n` denotes one LF and `\\` denotes one literal backslash. Each line gives the process status, stdout and stderr for one shell. The original and minimized observations come from separate executions.

### A16

[`A16-positive-around-negative.sh`](c42-extglob-battery/A16-positive-around-negative.sh) · **DIFFERENCE** · stdout

The shells disagree only on the input `x`. The trailing `x` consumes the whole input. The `+` group would need a zero-length match from its negated arm.

**Minimized script** · 15 bytes including LF

```bash
[[ x = +()x ]]
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=0  stdout=b'1110000\n'  stderr=b''
bash    status=0  stdout=b'0110000\n'  stderr=b''

Minimized
rubash  status=1  stdout=b''  stderr=b''
bash    status=0  stdout=b''  stderr=b''
```

<details>
<summary>Intermediate script and both outputs</summary>

```bash
[[ x = +(!(a))x ]]
```

```text
rubash  status=1  stdout=b''  stderr=b''
bash    status=0  stdout=b''  stderr=b''
```

</details>

### A18

[`A18-plus-empty-alternative.sh`](c42-extglob-battery/A18-plus-empty-alternative.sh) · **DIFFERENCE** · stdout

The empty input selects the leading empty arm of `+(|yo)` in Bash. Both shells accept `yo` and `yoyo`.

**Minimized script** · 15 bytes including LF

```bash
[[ '' = +() ]]
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=0  stdout=b'11001\n'  stderr=b''
bash    status=0  stdout=b'01001\n'  stderr=b''

Minimized
rubash  status=1  stdout=b''  stderr=b''
bash    status=0  stdout=b''  stderr=b''
```

<details>
<summary>Intermediate script and both outputs</summary>

```bash
[[ '' = +(|y) ]]
```

```text
rubash  status=1  stdout=b''  stderr=b''
bash    status=0  stdout=b''  stderr=b''
```

</details>

### A19

[`A19-trailing-empty-branch.sh`](c42-extglob-battery/A19-trailing-empty-branch.sh) · **DIFFERENCE** · stdout

The input `prepost` leaves no characters for `@(sun|)` between its two literals. The nonempty arm matches `presunpost` in both shells.

**Minimized script** · 15 bytes including LF

```bash
[[ x = @()x ]]
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=0  stdout=b'1011\n'  stderr=b''
bash    status=0  stdout=b'0011\n'  stderr=b''

Minimized
rubash  status=1  stdout=b''  stderr=b''
bash    status=0  stdout=b''  stderr=b''
```

<details>
<summary>Intermediate script and both outputs</summary>

```bash
[[ ab = a@(y|)b ]]
```

```text
rubash  status=1  stdout=b''  stderr=b''
bash    status=0  stdout=b''  stderr=b''
```

</details>

### A22

[`A22-deep-stack.sh`](c42-extglob-battery/A22-deep-stack.sh) · **DIFFERENCE** · stdout

The shells disagree only on the input `end`. The outer `@` can use the complement of a nonempty repetition before the suffix. The focused form keeps all three operators.

**Minimized script** · 15 bytes including LF

```bash
[[ x = @()x ]]
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=0  stdout=b'1110010\n'  stderr=b''
bash    status=0  stdout=b'0110010\n'  stderr=b''

Minimized
rubash  status=1  stdout=b''  stderr=b''
bash    status=0  stdout=b''  stderr=b''
```

<details>
<summary>Intermediate script and both outputs</summary>

```bash
[[ x = @(!(+(a)))x ]]
```

```text
rubash  status=1  stdout=b''  stderr=b''
bash    status=0  stdout=b''  stderr=b''
```

</details>

### A35

[`A35-off-nested.sh`](c42-extglob-battery/A35-off-nested.sh) · **DIFFERENCE** · stdout

With extglob explicitly off, only the empty input differs. In `@(*(ab)|+(ca))?(!)`, both the first arm and the final optional group can consume nothing.

**Minimized script** · 15 bytes including LF

```bash
[[ '' = @() ]]
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=0  stdout=b'100001\n'  stderr=b''
bash    status=0  stdout=b'000001\n'  stderr=b''

Minimized
rubash  status=1  stdout=b''  stderr=b''
bash    status=0  stdout=b''  stderr=b''
```

<details>
<summary>Intermediate script and both outputs</summary>

```bash
[[ '' = @(*(a)|+(b))?(!) ]]
```

```text
rubash  status=1  stdout=b''  stderr=b''
bash    status=0  stdout=b''  stderr=b''
```

</details>

### A39

[`A39-empty-one.sh`](c42-extglob-battery/A39-empty-one.sh) · **DIFFERENCE** · stdout

Only the empty input differs for `@()`. The literal spelling `@()` and the letter `z` both give false in both shells.

**Minimized script** · 15 bytes including LF

```bash
[[ '' = @() ]]
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=0  stdout=b'111\n'  stderr=b''
bash    status=0  stdout=b'011\n'  stderr=b''

Minimized
rubash  status=1  stdout=b''  stderr=b''
bash    status=0  stdout=b''  stderr=b''
```

### A40

[`A40-empty-plus.sh`](c42-extglob-battery/A40-empty-plus.sh) · **DIFFERENCE** · stdout

Only the empty input differs for `+()`. The literal spelling `+()` and the letter `a` both give false in both shells.

**Minimized script** · 15 bytes including LF

```bash
[[ '' = +() ]]
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=0  stdout=b'111\n'  stderr=b''
bash    status=0  stdout=b'011\n'  stderr=b''

Minimized
rubash  status=1  stdout=b''  stderr=b''
bash    status=0  stdout=b''  stderr=b''
```

### A41

[`A41-nullable-last-arm.sh`](c42-extglob-battery/A41-nullable-last-arm.sh) · **DIFFERENCE** · stdout

The optional `t` in the second arm of `@(s|?(t))` can leave the subject empty. Both shells agree on `s`, `t` and `st`.

**Minimized script** · 15 bytes including LF

```bash
[[ '' = @() ]]
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=0  stdout=b'1001\n'  stderr=b''
bash    status=0  stdout=b'0001\n'  stderr=b''

Minimized
rubash  status=1  stdout=b''  stderr=b''
bash    status=0  stdout=b''  stderr=b''
```

<details>
<summary>Intermediate script and both outputs</summary>

```bash
[[ '' = @(s|?(t)) ]]
```

```text
rubash  status=1  stdout=b''  stderr=b''
bash    status=0  stdout=b''  stderr=b''
```

</details>

### A42

[`A42-empty-follows-literal.sh`](c42-extglob-battery/A42-empty-follows-literal.sh) · **DIFFERENCE** · stdout

After consuming `q`, the input `q` has no characters left for `@(|x)`. Both shells agree on the nonempty alternative in `qx`.

**Minimized script** · 15 bytes including LF

```bash
[[ x = x@() ]]
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=0  stdout=b'1011\n'  stderr=b''
bash    status=0  stdout=b'0011\n'  stderr=b''

Minimized
rubash  status=1  stdout=b''  stderr=b''
bash    status=0  stdout=b''  stderr=b''
```

<details>
<summary>Intermediate script and both outputs</summary>

```bash
[[ q = q@(|x) ]]
```

```text
rubash  status=1  stdout=b''  stderr=b''
bash    status=0  stdout=b''  stderr=b''
```

</details>

### B06

[`B06-empty-first.sh`](c42-extglob-battery/B06-empty-first.sh) · **DIFFERENCE** · stdout

For the empty input, rubash selects the fallback and Bash selects `@(|fern)`. The other three subjects agree. In the minimum, entering the arm executes `!` and returns status 1.

**Minimized script** · 39 bytes including LF

```bash
shopt -s extglob
case '' in @())!;esac
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=0  stdout=b'nYnn\n'  stderr=b''
bash    status=0  stdout=b'YYnn\n'  stderr=b''

Minimized
rubash  status=0  stdout=b''  stderr=b''
bash    status=1  stdout=b''  stderr=b''
```

<details>
<summary>Intermediate script and both outputs</summary>

```bash
shopt -s extglob
case '' in @(|f))echo Y;esac
```

```text
rubash  status=0  stdout=b''  stderr=b''
bash    status=0  stdout=b'Y\n'  stderr=b''
```

</details>

### B23

[`B23-inside-command-substitution.sh`](c42-extglob-battery/B23-inside-command-substitution.sh) · **DIFFERENCE** · stdout, stderr, status

Rubash reports an unexpected newline while parsing the closing parenthesis of a command substitution. Bash executes the numeric arm. An empty arm body still triggers the parse difference.

**Minimized script** · 39 bytes including LF

```bash
shopt -s extglob
$(case x in +())esac)
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=2  stdout=b''  stderr=b"../p.sh: line 2: syntax error near unexpected token `newline' while looking for matching `)'\n../p.sh: line 2: `v=$(case 709 in +([0-9])) printf num ;; *) printf sym ;; esac)'\n"
bash    status=0  stdout=b'<num>\n'  stderr=b''

Minimized
rubash  status=2  stdout=b''  stderr=b"../p.sh: line 2: syntax error near unexpected token `newline' while looking for matching `)'\n../p.sh: line 2: `$(case x in +())esac)'\n"
bash    status=0  stdout=b''  stderr=b''
```

<details>
<summary>Intermediate script and both outputs</summary>

```bash
shopt -s extglob
v=$(case 7 in +([0-9]))echo y;;esac)
echo "$v"
```

```text
rubash  status=2  stdout=b''  stderr=b"../p.sh: line 2: syntax error near unexpected token `newline' while looking for matching `)'\n../p.sh: line 2: `v=$(case 7 in +([0-9]))echo y;;esac)'\n"
bash    status=0  stdout=b'y\n'  stderr=b''
```

</details>

### B25

[`B25-nullable-middle.sh`](c42-extglob-battery/B25-nullable-middle.sh) · **DIFFERENCE** · stdout

For `xs`, the repeated optional `r` lies between two adjacent literals. Bash enters the first arm and rubash falls through. The short arm uses `!` to expose entry through status 1.

**Minimized script** · 39 bytes including LF

```bash
shopt -s extglob
case x in +()x)!;esac
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=0  stdout=b'nYYn\n'  stderr=b''
bash    status=0  stdout=b'YYYn\n'  stderr=b''

Minimized
rubash  status=0  stdout=b''  stderr=b''
bash    status=1  stdout=b''  stderr=b''
```

<details>
<summary>Intermediate script and both outputs</summary>

```bash
shopt -s extglob
case xs in x+(?(r))s)echo Y;esac
```

```text
rubash  status=0  stdout=b''  stderr=b''
bash    status=0  stdout=b'Y\n'  stderr=b''
```

</details>

### C18

[`C18-global-empty-alternative.sh`](c42-extglob-battery/C18-global-empty-alternative.sh) · **DIFFERENCE** · stdout

Both replace the two occurrences of `p` in `pep`. Only Bash inserts an additional underscore before `e` when the trailing empty alternative is available.

**Minimized script** · 33 bytes including LF

```bash
shopt -s extglob
echo ${#/@()/x}
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=0  stdout=b'<_e_>\n'  stderr=b''
bash    status=0  stdout=b'<__e_>\n'  stderr=b''

Minimized
rubash  status=0  stdout=b'0\n'  stderr=b''
bash    status=0  stdout=b'x0\n'  stderr=b''
```

<details>
<summary>Intermediate script and both outputs</summary>

```bash
shopt -s extglob
v=pe;echo ${v//@(p|)/_}
```

```text
rubash  status=0  stdout=b'_e\n'  stderr=b''
bash    status=0  stdout=b'__e\n'  stderr=b''
```

</details>

### C36

[`C36-nullable-at-start.sh`](c42-extglob-battery/C36-nullable-at-start.sh) · **DIFFERENCE** · stdout

The anchored pattern `@(n|)` has an empty alternative at the start of `mn`. Bash inserts the underscore before the first character. Rubash leaves the value intact.

**Minimized script** · 33 bytes including LF

```bash
shopt -s extglob
echo ${#/@()/x}
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=0  stdout=b'<mn>\n'  stderr=b''
bash    status=0  stdout=b'<_mn>\n'  stderr=b''

Minimized
rubash  status=0  stdout=b'0\n'  stderr=b''
bash    status=0  stdout=b'x0\n'  stderr=b''
```

<details>
<summary>Intermediate script and both outputs</summary>

```bash
shopt -s extglob
v=m;echo ${v/#@(n|)/_}
```

```text
rubash  status=0  stdout=b'm\n'  stderr=b''
bash    status=0  stdout=b'_m\n'  stderr=b''
```

</details>

### C38

[`C38-leading-empty-global.sh`](c42-extglob-battery/C38-leading-empty-global.sh) · **DIFFERENCE** · stdout

The leading empty alternative in `@(|d)` produces an extra replacement before `o` in Bash. Both shells replace all three occurrences of `d`.

**Minimized script** · 33 bytes including LF

```bash
shopt -s extglob
echo ${#/@()/x}
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=0  stdout=b'<_o__>\n'  stderr=b''
bash    status=0  stdout=b'<__o__>\n'  stderr=b''

Minimized
rubash  status=0  stdout=b'0\n'  stderr=b''
bash    status=0  stdout=b'x0\n'  stderr=b''
```

<details>
<summary>Intermediate script and both outputs</summary>

```bash
shopt -s extglob
v=do;echo ${v//@(|d)/_}
```

```text
rubash  status=0  stdout=b'_o\n'  stderr=b''
bash    status=0  stdout=b'__o\n'  stderr=b''
```

</details>

### D24

[`D24-globstar.sh`](c42-extglob-battery/D24-globstar.sh) · **DIFFERENCE** · stdout

With `globstar` enabled, rubash passes the literal pattern as one argument. Bash returns the matching audio filenames at the top level and in both nested directories.

**Minimized script** · 42 bytes including LF

```bash
shopt -s extglob globstar
>x;echo **/@(x)
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=0  stdout=b'1\n<**/*.@(flac|ogg)>\n'  stderr=b''
bash    status=0  stdout=b'3\n<a.flac>\n<x/b.ogg>\n<x/z/d.ogg>\n'  stderr=b''

Minimized
rubash  status=0  stdout=b'**/@(x)\n'  stderr=b''
bash    status=0  stdout=b'x\n'  stderr=b''
```

<details>
<summary>Intermediate script and both outputs</summary>

```bash
shopt -s extglob globstar
mkdir a;>a/x.f;echo **/*.@(f|g)
```

```text
rubash  status=0  stdout=b'**/*.@(f|g)\n'  stderr=b''
bash    status=0  stdout=b'a/x.f\n'  stderr=b''
```

</details>

### D41

[`D41-globstar-after-group.sh`](c42-extglob-battery/D41-globstar-after-group.sh) · **DIFFERENCE** · stdout

The choice of directory precedes `**`. Bash expands the pattern to files and directories. Rubash preserves it literally. The minimum needs only an empty directory.

**Minimized script** · 47 bytes including LF

```bash
shopt -s extglob globstar
mkdir x;echo @(x)/**
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=0  stdout=b'1\n<@(j|k)/**/?>\n'  stderr=b''
bash    status=0  stdout=b'5\n<j/f>\n<j/s>\n<j/s/g>\n<k/a>\n<k/a/b>\n'  stderr=b''

Minimized
rubash  status=0  stdout=b'@(x)/**\n'  stderr=b''
bash    status=0  stdout=b'x\n'  stderr=b''
```

<details>
<summary>Intermediate script and both outputs</summary>

```bash
shopt -s extglob globstar
mkdir j;>j/f;echo @(j|k)/**/?
```

```text
rubash  status=0  stdout=b'@(j|k)/**/?\n'  stderr=b''
bash    status=0  stdout=b'j/f\n'  stderr=b''
```

</details>

### D42

[`D42-globstar-no-subdir.sh`](c42-extglob-battery/D42-globstar-no-subdir.sh) · **DIFFERENCE** · stdout

There are no subdirectories. Bash matches both local names via `**/` and rubash passes the pattern unchanged. The reduced fixture contains just `x`.

**Minimized script** · 42 bytes including LF

```bash
shopt -s extglob globstar
>x;echo **/@(x)
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=0  stdout=b'1\n<**/@(wax|watt)>\n'  stderr=b''
bash    status=0  stdout=b'2\n<watt>\n<wax>\n'  stderr=b''

Minimized
rubash  status=0  stdout=b'**/@(x)\n'  stderr=b''
bash    status=0  stdout=b'x\n'  stderr=b''
```

<details>
<summary>Intermediate script and both outputs</summary>

```bash
shopt -s extglob globstar
>x;echo **/@(x|y)
```

```text
rubash  status=0  stdout=b'**/@(x|y)\n'  stderr=b''
bash    status=0  stdout=b'x\n'  stderr=b''
```

</details>

### D43

[`D43-globstar-except.sh`](c42-extglob-battery/D43-globstar-except.sh) · **DIFFERENCE** · stdout

Bash excludes `red` at both depths and returns the other paths, including directories. Rubash leaves the negative pattern unexpanded.

**Minimized script** · 41 bytes including LF

```bash
shopt -s extglob globstar
>x;echo **/!()
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=0  stdout=b'1\n<**/!(red)>\n'  stderr=b''
bash    status=0  stdout=b'4\n<x>\n<x/tan>\n<x/y>\n<x/y/blue>\n'  stderr=b''

Minimized
rubash  status=0  stdout=b'**/!()\n'  stderr=b''
bash    status=0  stdout=b'x\n'  stderr=b''
```

<details>
<summary>Intermediate script and both outputs</summary>

```bash
shopt -s extglob globstar
>x;echo **/!(y)
```

```text
rubash  status=0  stdout=b'**/!(y)\n'  stderr=b''
bash    status=0  stdout=b'x\n'  stderr=b''
```

</details>

### E05

[`E05-bracket-rparen.sh`](c42-extglob-battery/E05-bracket-rparen.sh) · **DIFFERENCE** · stderr

Both shells reject the literal bracket expression containing `)`. Rubash points at `)` and Bash first points at `|`. The intermediate script retains the loop and explicit enable. The minimum needs only an option query within the group.

**Minimized script** · 36 bytes including LF

```bash
{
shopt extglob
[[ x = @([)]|) ]]
}
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=2  stdout=b''  stderr=b"../p.sh: line 4: syntax error near unexpected token `)'\n../p.sh: line 4: `    [[ $v == @([)]|[x]) ]]'\n"
bash    status=2  stdout=b''  stderr=b"../p.sh: line 4: syntax error in conditional expression: unexpected token `|'\n../p.sh: line 4: syntax error near `|['\n../p.sh: line 4: `    [[ $v == @([)]|[x]) ]]'\n"

Minimized
rubash  status=2  stdout=b''  stderr=b"../p.sh: line 3: syntax error near unexpected token `)'\n../p.sh: line 3: `[[ x = @([)]|) ]]'\n"
bash    status=2  stdout=b''  stderr=b"../p.sh: line 3: syntax error in conditional expression: unexpected token `|'\n../p.sh: line 3: syntax error near `|)'\n../p.sh: line 3: `[[ x = @([)]|) ]]'\n"
```

<details>
<summary>Intermediate script and both outputs</summary>

```bash
shopt -s extglob
for x;do
[[ x = @([)]|y) ]]
done
```

```text
rubash  status=2  stdout=b''  stderr=b"../p.sh: line 3: syntax error near unexpected token `)'\n../p.sh: line 3: `[[ x = @([)]|y) ]]'\n"
bash    status=2  stdout=b''  stderr=b"../p.sh: line 3: syntax error in conditional expression: unexpected token `|'\n../p.sh: line 3: syntax error near `|y'\n../p.sh: line 3: `[[ x = @([)]|y) ]]'\n"
```

</details>

### F18

[`F18-substitution.sh`](c42-extglob-battery/F18-substitution.sh) · **DIFFERENCE** · stderr

Both reject the opening parenthesis with extglob off. Rubash adds `while looking for matching` to the first diagnostic. An empty group in a redirection word inside the substitution suffices.

**Minimized script** · 8 bytes including LF

```bash
$(>@())
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=2  stdout=b''  stderr=b"../p.sh: line 2: syntax error near unexpected token `(' while looking for matching `)'\n../p.sh: line 2: `v=$(printf '%s' @(x|y))'\n"
bash    status=2  stdout=b''  stderr=b"../p.sh: line 2: syntax error near unexpected token `('\n../p.sh: line 2: `v=$(printf '%s' @(x|y))'\n"

Minimized
rubash  status=2  stdout=b''  stderr=b"../p.sh: line 1: syntax error near unexpected token `(' while looking for matching `)'\n../p.sh: line 1: `$(>@())'\n"
bash    status=2  stdout=b''  stderr=b"../p.sh: line 1: syntax error near unexpected token `('\n../p.sh: line 1: `$(>@())'\n"
```

<details>
<summary>Intermediate script and both outputs</summary>

```bash
$(: @())
```

```text
rubash  status=2  stdout=b''  stderr=b"../p.sh: line 1: syntax error near unexpected token `(' while looking for matching `)'\n../p.sh: line 1: `$(: @())'\n"
bash    status=2  stdout=b''  stderr=b"../p.sh: line 1: syntax error near unexpected token `('\n../p.sh: line 1: `$(: @())'\n"
```

</details>

### F20

[`F20-function-late-enable.sh`](c42-extglob-battery/F20-function-late-enable.sh) · **DIFFERENCE** · stderr

The function attempts to enable extglob inside its body before a `case`. With both shells exiting 2, rubash points to `)` and Bash to `(`. A brace group containing a query also exhibits this split.

**Minimized script** · 37 bytes including LF

```bash
{
shopt extglob
case x in +())esac
}
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=2  stdout=b''  stderr=b"../p.sh: line 4: syntax error near unexpected token `)'\n../p.sh: line 4: `    case $1 in +(pep)) printf hit ;; esac'\n"
bash    status=2  stdout=b''  stderr=b"../p.sh: line 4: syntax error near unexpected token `('\n../p.sh: line 4: `    case $1 in +(pep)) printf hit ;; esac'\n"

Minimized
rubash  status=2  stdout=b''  stderr=b"../p.sh: line 3: syntax error near unexpected token `)'\n../p.sh: line 3: `case x in +())esac'\n"
bash    status=2  stdout=b''  stderr=b"../p.sh: line 3: syntax error near unexpected token `('\n../p.sh: line 3: `case x in +())esac'\n"
```

<details>
<summary>Intermediate script and both outputs</summary>

```bash
f(){
shopt -s extglob
case x in +(x))esac
}
```

```text
rubash  status=2  stdout=b''  stderr=b"../p.sh: line 3: syntax error near unexpected token `)'\n../p.sh: line 3: `case x in +(x))esac'\n"
bash    status=2  stdout=b''  stderr=b"../p.sh: line 3: syntax error near unexpected token `('\n../p.sh: line 3: `case x in +(x))esac'\n"
```

</details>

### F26

[`F26-subshell-option-leak.sh`](c42-extglob-battery/F26-subshell-option-leak.sh) · **DIFFERENCE** · stdout, stderr, status

After the subshell disables extglob, rubash rejects the following pattern at `(`. Bash runs the parent’s `case` arm. The short form uses a redirection to expose the same parse decision.

**Minimized script** · 41 bytes including LF

```bash
shopt -s extglob
(shopt -u extglob)
>@()
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=2  stdout=b''  stderr=b"../p.sh: line 3: syntax error near unexpected token `('\n../p.sh: line 3: `case sea in @(sea|sky)) printf yes ;; esac'\n"
bash    status=0  stdout=b'yes'  stderr=b''

Minimized
rubash  status=2  stdout=b''  stderr=b"../p.sh: line 3: syntax error near unexpected token `('\n../p.sh: line 3: `>@()'\n"
bash    status=0  stdout=b''  stderr=b''
```

<details>
<summary>Intermediate script and both outputs</summary>

```bash
shopt -s extglob
(shopt -u extglob)
case x in @(x))echo y;esac
```

```text
rubash  status=2  stdout=b''  stderr=b"../p.sh: line 3: syntax error near unexpected token `('\n../p.sh: line 3: `case x in @(x))echo y;esac'\n"
bash    status=0  stdout=b'y\n'  stderr=b''
```

</details>

### F31

[`F31-subshell-enable.sh`](c42-extglob-battery/F31-subshell-enable.sh) · **DIFFERENCE** · stdout, stderr, status

After the subshell enables extglob, rubash accepts the following pattern and prints its unmatched spelling. Bash rejects it at `(`. The redirection in the minimum removes the need for a print command.

**Minimized script** · 24 bytes including LF

```bash
(shopt -s extglob)
>+()
```

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

```text
Original
rubash  status=0  stdout=b'+(t)\n'  stderr=b''
bash    status=2  stdout=b''  stderr=b"../p.sh: line 3: syntax error near unexpected token `('\n../p.sh: line 3: `printf '%s\\n' +(t)'\n"

Minimized
rubash  status=0  stdout=b''  stderr=b''
bash    status=2  stdout=b''  stderr=b"../p.sh: line 2: syntax error near unexpected token `('\n../p.sh: line 2: `>+()'\n"
```

<details>
<summary>Intermediate script and both outputs</summary>

```bash
(shopt -s extglob)
echo +(x)
```

```text
rubash  status=0  stdout=b'+(x)\n'  stderr=b''
bash    status=2  stdout=b''  stderr=b"../p.sh: line 2: syntax error near unexpected token `('\n../p.sh: line 2: `echo +(x)'\n"
```

</details>
