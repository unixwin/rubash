# mksh/ — vendored mksh spec-suite pin + smoke driver

Pinned for rubash#2909 ("[docs] ecosuite inventory: oil/mksh spec suites —
retrieve + pin, or strike from the books"). The ecosuite books had carried
the mksh spec suite as "accounted, never retrieved" in every census since
the rubash#22–#25 era; this pin retrieves and pins it, ending the paper
asset. The suite IS pin-able: upstream carries stable release tags, so the
pin is a release artifact, not a floating tip.

## Provenance

- Source: https://github.com/MirBSD/mksh (redirects to
  `mirabilos/mksh-cvs2git`, the CVS export)
- Pin: tag `mksh-R59c` — commit
  `8b6f1b53521283f667b0b7644899feaddaf08d71` — the newest stable release
  tag upstream carries (tag list verified 2026-12-16; master tip
  `34175282` is post-release CVS development, not a release artifact)
- Tarball: `mksh-R59c-8b6f1b53521283f667b0b7644899feaddaf08d71.tar.gz`
  (the codeload tarball GitHub serves for the tag commit), sha256
  `696d9f8ddd13015a139ab7c2df9001f20a7dd834dde9c0e93b91cd2244d636d3`
  (443,602 bytes; downloaded twice back-to-back, identical hashes)
- Vendored files (verbatim from the tarball root, byte-verified by
  `diff -r`/`cmp` and pinned by `upstream.sha256`):
  - `check.pl` — the regression harness (36,671 bytes)
  - `check.t` — the test corpus (295,236 bytes, 604 named tests)
  Nothing else in the mksh tree (`Build.sh`, the C sources, man pages) is
  behavior-bearing for the spec suite.
- License: mirabilos' terms are embedded in both files' headers ("Provided
  that these terms and disclaimer and all copyright notices are retained
  or reproduced in an accompanying document, permission is granted to deal
  in this work without restriction..."); the headers are retained verbatim
  in the vendored files.
- Relationship to `third_party/mksh/`: that directory is the UNPINNED
  `check.pl` capture from the #41 era (2026-09-07 shallow clone); it stays
  as host/fixture evidence. This directory is the pinned, inventoried
  suite.

## Contents

- `upstream/` — the vendored files above.
- `upstream.sha256` — sha256 manifest of the vendored files (one line per
  file, `sha256sum -c` format), generated from the tarball extraction.
- `smoke/run-smoke.sh` — the smoke driver. Verifies the byte-pin
  (`sha256sum -c upstream.sha256`), then runs a FIXED 5-face subset through
  the verbatim harness:

      smoke/run-smoke.sh [<shell-under-test>]

  Faces: `alias-1 alias-2 alias-3 break-1 continue-1` — the alias
  recursion faces (the mksh-specific alias domain the #22–#24 eras kept
  citing) plus POSIX loop-control basics. The shell under test must be
  given as an absolute path or a PATH-resolvable name (check.pl prefixes
  relative programs with its cwd). `MKSH_SMOKE_PERL` overrides perl;
  `MKSH_SMOKE_ARTIFACTS=<dir>` captures the raw check.pl stream. Output is
  TSV rows (`pin-sha256`, one `face` row per test, `totals`); exit 1 only
  on pin-verification failure. Face pass/fail is recorded as pin-liveness
  evidence, NOT gated: mksh-specific faces legitimately diverge on
  non-mksh shells.

## What this pin deliberately does not do

- No full battery: the 604-test check.t run is scheduled under the eco
  chain wave (the rubash#2909 disposition). This pin adds no Rust test
  stem and no CI wiring — same boundary as the mvdan-sh/bats-core pins
  (#3033 decides any dedicated lane).
- No verdict ledgers: verdicts belong to the battery run; the smoke rows
  above are liveness evidence only.

## State at pinning (2026-12-16)

Smoke legs recorded with the driver, 5 faces each:

| leg | pin | pass | fail | diverging face |
| --- | --- | --- | --- | --- |
| Git Bash `bash` (host) | ok | 4 | 1 | alias-3: stdout mismatch (wanted `fooBar`/`barFoo`, got `fooBar`/`fooBar`) |
| WSL GNU bash 5.2.21 (reference baseline oracle) | ok | 4 | 1 | alias-3: unexpected exit 127 on the recursion probe |

The divergence is upstream-real, not a pin defect: check.t's alias
recursion faces encode mksh semantics that POSIX/bash do not define; per
the #41 rule (and `third_party/mksh/README.md`), mksh-specific semantics
are host/fixture evidence, not Bash-compatible bugs. The battery leg will
record them per face.

## Regeneration

Re-download the tarball for commit
`8b6f1b53521283f667b0b7644899feaddaf08d71` (hash above), refresh
`upstream/`, regenerate `upstream.sha256` (`find upstream -type f |
sort | xargs sha256sum`), re-run the smoke driver under the GNU oracle and
under the shell under test. Never hand-edit `upstream.sha256` rows.
