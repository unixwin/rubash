# bats-core/ — vendored bats-core pin + own-suite GNU-parity ledgers

Pinned for rubash#2212 ("[ecosuite] bats-core own suite: setup/teardown +
file-evaluation machinery divergences"). The upstream suite's own files
were triaged against rubash at bats-core `52439ebf` (the commit the issue
records); this directory vendors that pin in-repo and pins the GNU-parity
verdict of every face the issue lists.

## Provenance

- Source: https://github.com/bats-core/bats-core
- Commit: `52439ebfac39987dd43e26502aa4aa19f2753d4` (master tip at the
  triage, 2026-09-23; the issue's pin — not a release tag, so the pin is
  the release tarball GitHub serves for that commit)
- Tarball: `bats-core-52439ebfac39987dd43e26502aa4aa19f2753d4.tar.gz`
  sha256 `62634c66224dceb3dcab88658760b71be3bb37d6c2bcd09b2805eb4300d77bb2`
- Vendored subtrees (verbatim from the tarball root, pruned to the
  behavior-bearing set — `.github/`, `docs/`, `man/`, CI and packaging
  files are not part of any face): `bin/`, `lib/`, `libexec/`, `test/`,
  plus `LICENSE.md` (MIT) and `AUTHORS`. 302 files. The upstream `test/`
  suite IS the own suite driven here; no upstream file was edited.
- License: MIT (see `upstream/LICENSE.md`); vendoring follows the
  ecosuite pinning convention (modernish, mvdan-sh, bash-completion).

## Contents

- `upstream/` — the vendored bats-core tree above.
- `own-suite/run-own-suite.sh` — the own-suite driver. Runs the scoped
  faces of rubash#2212 (file_setup_teardown, suite_setup_teardown,
  tagging, timeout, load, warnings, junit-formatter, plus the two named
  bats.bats faces via `--filter`) per file, TAP formatter, and emits one
  TSV row per face: `file<TAB>test<TAB>verdict<TAB>failbody`. One face is
  harness-excluded from the byte-exact pin: file_setup_teardown's
  `teardown_file should run even after user abort via CTRL-C` is
  load-flaky on BOTH shells — GNU failed it at the 2026-11-13 recheck on
  the issue (`SECONDS>=10`, SIGINT not cutting the nested run short) and
  passes on an idle box, while rubash flipped across two back-to-back
  legs on the same tree (not-ok SECONDS face, then ok). A
  race-dependent verdict cannot be pinned byte-exactly against any
  shell; the face stays with the #2241 CTRL-C/signal family and the
  issue's adjudication list. verdict is
  `ok` / `not-ok` / `timeout` (whole-run watchdog kill), failbody is the
  normalized failure body (the `# ` lines after a not-ok; newlines and
  tabs escaped so every row is one physical line) with the run scratch
  dir, the bats root, `bats-run-*` tmpdir tokens and wall-clock timings
  masked — the eco chain's "path artifact" exclusion, so ledgers are
  checkout/run-location independent. Set `BATS_OWN_SUITE_ARTIFACTS=<dir>`
  to also capture each run's raw TAP stream, stderr and exit code (the
  repo keeps raw suite artifacts under `target/issue-suites/results/`).
- `own-suite/gnu-verdicts.tsv` — the pinned GNU oracle ledger, recorded
  with the driver under WSL GNU bash 5.2.21 (the repo's reference
  baseline oracle, `scripts/true-baseline-521.sh` baseline; the filing
  triage's GNU 5.3.20 counts match it face for face). Idle machine.
  98 faces, all `ok` at recording (2026-12-15; the 99th scoped face is
  the harness-excluded CTRL-C face above).
- `own-suite/known-divergences.tsv` — faces where rubash diverges from
  the GNU ledger: `file<TAB>test<TAB>issue<TAB>verdict<TAB>failbody`.
  A row must stay byte-exact AND stay divergent; when the tracked fix
  lands, delete the row in the same change (the pin then requires GNU
  parity for that face).

## Chain isolation (how the ledgers were recorded; how the pin runs)

The shell under test is executed AS `bash`: the driver builds a PATH
shim dir holding a `bash` symlink to the shell, so `bin/bats`'s
`#!/usr/bin/env bash` shebang and every nested `env bash` resolve to the
shell under test. Every bats invocation runs under `env -i` with
`PATH=<shim>:<bats>/bin:/usr/bin:/bin`, `HOME` and `BATS_TMPDIR` inside
a fresh scratch dir, TAP formatter, per-file runs (`--filter` runs for
the two named bats.bats faces), a 240 s watchdog per run. GNU records
`gnu-verdicts.tsv`; the rubash binary under test produces the run the
pin judges (`tests/issues_2000_2299/issue2212_bats_own_suite_gnu_parity.rs`).

## State at pinning (worktree of master `b642073f5`, 2026-12-15)

Per-face verdicts (rubash vs GNU ledger) are reported in the PR that
carries this pin. Family state relative to the issue's triage: the
whole-file abort family (`bats-gather-tests` trace ENOENT; the
`bats_run_setup_file`/`source` aborts) is gone, confirming the
2026-11-13 re-check on the issue; the remaining divergent faces are
recorded in `known-divergences.tsv` with their tracking issues.

## Regeneration

Re-download the pinned tarball (hash above), refresh `upstream/`, re-run
the driver under the GNU oracle and under the rubash binary under test,
and re-derive both TSVs. Do not hand-edit ledger rows; a divergent row
must always reproduce byte-exactly under the current tree.

## CI boundary

Same boundary as the mvdan-sh pin (#3033 decides any dedicated lane):
this pin deliberately adds no CI job; it runs wherever the full
integration-test set runs — the #3430 pin-stem census enumerates new
test stems by default, so the module is covered without workflow edits.

## Full issue #2212 differential run

Run the driver once per interpreter from the repository root. Use absolute
paths to the executables. Each file gets a separate one-hour watchdog.

```sh
driver=tests/fixtures/ecosuite/bats-core/own-suite/run-own-suite.sh
bash "$driver" --full "$PWD/third_party/bash/bash" gnu.tsv
bash "$driver" --full "$PWD/target/release/rubash" rubash.tsv
diff -u gnu.tsv rubash.tsv
```

The full run includes all of bats.bats, suite.bats and bats_pipe.bats and
keeps the signal-sensitive Ctrl-C case. The pinned revision has 422 cases
in ten files. The driver sets TERM=dumb for the pretty formatter and
LC_ALL=C.UTF-8. A partial TAP plan leaves its completed cases in the
ledger and adds an incomplete row with the exit code and counts. Check
the ledger for failures and incomplete rows even when the driver exits
successfully. The default CI selection is unchanged.

Run `bash tests/fixtures/ecosuite/bats-core/own-suite/test-driver.sh` to
check full and filtered selection, timeouts and incomplete TAP output.

### Linux case 107 and descriptor inheritance

The original `--full` run uses the pinned suite verbatim. Keep its TAP
when comparing shells. The case 107 fixture runs two background jobs
and records the numbers in `/proc/$BASHPID/fd` from an external `ls`.
That directory belongs to the shell waiting for `ls`. On rubash it
includes private close-on-exec sockets, a directory handle, the output
file opened for the listing and a pidfd used to wait for the observer.
These can make the exact parent list differ even when both jobs close
the Bats output pipes and the suite returns before the sleepers exit.

For independent evidence, run the following on Linux with Python 3 and
access to procfs for child processes.

```sh
own=tests/fixtures/ecosuite/bats-core/own-suite
python3 "$own/test-inherited-fds.py" "$PWD/third_party/bash/bash"
python3 "$own/test-inherited-fds.py" "$PWD/target/release/rubash"
```

The probe runs the **original** issue-205 fixture in a new session. It
checks that the two real `sleep 10` processes have only fds 0, 1 and 2,
that neither parent keeps an extra pipe or inheritable descriptor, and
that the fixture completes within ten seconds. It prints the observed
fd targets and close-on-exec flags as JSON. An independent control sends
an open pipe through exec and requires the observer to report it.

For a second full ledger measuring inheritance, run both shells with
the same alternative observation point.

```sh
bash "$own/run-own-suite.sh" --full-inherited-fds "$PWD/third_party/bash/bash" gnu-inherited.tsv
bash "$own/run-own-suite.sh" --full-inherited-fds "$PWD/target/release/rubash" rubash-inherited.tsv
diff -u gnu-inherited.tsv rubash-inherited.tsv
```

This opt-in mode verifies the fixture hash and works on a temporary
copy. It changes only the post-close measurement in issue-205. An
external Python process enumerates its own descriptors after exec,
checking each with fstat after the directory scan has closed. The
original pre-close listings, close loop, disown, liveness and time
checks, and both exact descriptor assertions remain in place. It never
filters failed TAP rows. Report this result separately from the original
parent-list test. Neither the vendored files nor the default CI ledger
change.
