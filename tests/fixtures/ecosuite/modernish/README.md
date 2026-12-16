# modernish/ — vendored modernish suite pin + own-suite driver + verdict ledgers

Pinned for rubash#2902 ("[test] modernish: re-run the full bin/modernish
--test chain on current master (blockers #2511/#2493 closed)"). The suite's
own regression battery (`bin/modernish --test`, 389 cases) is driven
end-to-end under the shell under test with a same-host GNU bash control leg;
per-case verdicts are recorded in-repo in the bats-core (#4648) ledger
convention.

## Provenance

- Source: https://github.com/modernish/modernish
- Pin: commit `63bdae02eeda8ae2ffb9b517cf26a6f4fd52e180` — the commit the
  ecosuite census and every prior #2902 lane ran (2026-11-06 through
  2026-12-10); upstream master tip at retrieval is that same commit
  (last push 2025-03-23; no newer commits, no release tags), so the pin is
  also the tip.
- Tarball: `modernish-63bdae02eeda8ae2ffb9b517cf26a6f4fd52e180.tar.gz` (the
  codeload tarball GitHub serves for the commit), sha256
  `cf61473d388d04c9ad0495a910e42a2ea1bcb467111ad3ef6c9b6b3f3702e5a8`
  (359,800 bytes; downloaded twice back-to-back, identical hashes —
  bats-core #4648 convention).
- Vendored tree (`upstream/`): the FULL extracted tree, verbatim — 291
  files: `bin/modernish` (the launcher), `lib/` (`lib/modernish/` — the
  library: `adj/`, `cap/`, `mdl/`, `bin/`, `tst/` (the regression suite);
  `lib/_install/` — the installer staging copies), `share/doc/`, the two
  install scripts, `LICENSE`, `README.md`, `EXAMPLES.md`, `.gitignore`.
  Byte-verified against the tarball extract (`diff -r`) and pinned by
  `upstream.sha256` (291 entries).
- License: 0BSD-style permissive ("Permission to use, copy, modify, and/or
  distribute this software for any purpose with or without fee..."), fully
  vendored as `upstream/LICENSE`.
- The two earlier-era reproducer scripts in this directory
  (`assign_rhs_unquoted_param_collapses_backslashes.sh` rubash#218,
  `brace_group_case_trailing_comment_parse.sh` rubash#219) stay as they
  are — separate pinned reproducers, not part of the suite pin.

## The interpreter protocol (recorded 2026-12-16, #2902 lane)

modernish runs in WHATEVER shell executes `bin/modernish` — the
`#!/bin/sh` shebang is a trap. Launching `upstream/bin/modernish --test`
directly (or via `wsl ... upstream/bin/modernish`) runs the entire suite
under `/bin/sh` (dash on Debian/Ubuntu): modernish init passes there, the
suite prints a dash-shaped bug/quirk census (`BUG_LOOPRET2`, no LINENO, no
select, no ARITHFOR) and 373 ok / 13 skipped / 2 xfail — measuring dash,
not the intended shell. (First lane run made exactly this mistake and
discarded two legs because of it.)

The shell under test must BE the interpreter:

```
MSH_SHELL=<shell-under-test> <shell-under-test> upstream/bin/modernish --test
```

`MSH_SHELL` must still be exported to the same binary: modernish's init
uses it for helper-shell spawns (subshell detection, SIGPIPESTATUS probe).
On Linux no PATH mangling is needed beyond the default; the Windows-host
blockers recorded on #2902 (ARG_MAX / DEFPATH shape) do not apply.

## Contents

- `upstream/` — the vendored tree above.
- `upstream.sha256` — the byte-pin manifest (291 files).
- `own-suite/run-own-suite.sh` — the driver: verifies the byte-pin, runs
  the init probe, then the full `--test` battery under the shell under
  test, emitting per-case TSV rows plus a `suite-summary` (or
  `suite-death`) row. `MODERNISH_OWN_SUITE_QUICK=1` limits it to pin +
  init; `MODERNISH_OWN_SUITE_ARTIFACTS=<dir>` captures the raw streams.
  Exit code 0 unless the byte-pin fails (verdicts are evidence, not
  gated — mksh smoke convention).
- `own-suite/gnu-verdicts.tsv` — the GNU oracle control leg, one row per
  case (`file`/`test`/`verdict`/`failbody`), recorded on the same host and
  day as the rubash leg.
- `own-suite/known-divergences.tsv` — the rubash divergences, tagged with
  the tracking issue, in the sibling ledger convention.

## Verdicts (recording run, 2026-12-16, WSL2, GNU bash 5.3.20 oracle at /usr/local/bin/bash, rubash release build of master `36f041b16`)

| arm | result |
| --- | --- |
| GNU bash 5.3.20 (control) | **chain completes**: rc=0, 389 cases — 386 ok / 3 skipped / 0 warnings / 0 xfail / 0 failed unexpectedly. The 3 skips are capability-shaped (`no LEPIPEMAIN`, `no dynamic "no-"`, `no --sig=ZERR`) and match the prior CI lanes' GNU shape (385 ok / 3 skip / 1 warning there; the lane's 1 warning, `match.t` 023 WRN_EREMBYTE, passes on this host — environment-shaped, same-host differential applies). |
| rubash `36f041b16` | **chain dies during suite bootstrap, 0/389 executed**: rc=128, zero suite output, deterministic across 4 runs. Death point: `run.sh` hashbang preload (`#! use safe -k` ok) → `use sys` → sourcing `lib/modernish/mdl/sys/base/mktemp.mm` → line 2 `\command unalias mktemp _Msh_mktemp_genSuffix 2>/dev/null` → silent exit. |

Root cause, isolated to one construction and filed as **rubash#4684**: an
unquoted parse-time backslash escape in a command word (`\exit`,
`\command`) is not resolved as the builtin — rubash searches the literal
backslash name (not-found 127) while GNU strips the escape during
tokenization and runs the builtin. modernish's alias-bypass idiom uses
exactly this form (47 `\command` uses across 44 files, 24 `\exit` uses at
the pin); under `#! use safe -k` modernish installs its intended
die-on-command-not-found (verified as modernish-intended: a REAL not-found
under `safe -k` dies identically under GNU), so the false not-found kills
the suite before case 001. The suite offers no honest continuation lever:
`MSH_NOT_FOUND_OK` is unset by `safe.mm` itself before the handler is
installed, and `-t` subsets still bootstrap through `run.sh`. There is
therefore no rubash per-case ledger yet — `gnu-verdicts.tsv` is the
complete reference control and `known-divergences.tsv` carries the
bootstrap death row plus the plain-shell repro matrix.

Prior death points from the #2902 history all stay healed at this pin:
init eval gate (#2830/#3000), readonly cascade (#2511), die-trap parse
(#2493), `\$`-in-backtick-assignment (#4405, fix #4406 merged),
`$$'bar'` lexer shape (#4414 open — not reached), nounset pre-scan raw
spelling (#4416/#4420 open — not reached), case bracket escaped-backslash
(#4509, draft #4510 open — not reached). The #4684 construction now
masks all of them; the next closing chain runs on a master containing
the #4684 fix and produces the full per-case differential.

Raw run artifacts: `target/issue-suites/results/ecosuite/modernish/`.
