# oil/ — vendored oils-for-unix spec-corpus pin + smoke driver

Pinned for rubash#2909 ("[docs] ecosuite inventory: oil/mksh spec suites —
retrieve + pin, or strike from the books"). The ecosuite books had carried
the oil (osh) spec suite as "accounted, never retrieved" in every census
since the rubash#22–#25 era; this pin retrieves and pins it. The corpus is
fully pin-able; the harness at that pin is Python-2-only, which is
recorded here as a runtime gate, not a shelf — the suite is retrieved,
pinned, byte-verified, and its first run is scheduled under the eco chain
wave.

## Provenance

- Source: https://github.com/oils-for-unix/oils (the repo renamed from
  `oilshell/oil`; API and codeload both redirect)
- Pin: commit `d114978ca467143f171a835cbcbe8ab6ccc009a7` — master tip at
  retrieval (2026-12-16) AND at the issue's 2026-11-06 census (the repo's
  last push is 2026-11-02). upstream carries NO release tags and NO
  GitHub releases, so per the bats-core convention (#4648) the pin is the
  release tarball GitHub serves for that commit.
- Tarball: `oils-d114978ca467143f171a835cbcbe8ab6ccc009a7.tar.gz`, sha256
  `08ee1e0f8160288f9e9e8ee7816128ab6b3498276775baa9d3ba9cca2f002022`
  (17,181,948 bytes; downloaded twice back-to-back, identical hashes)
- Vendored subtrees (verbatim from the tarball root, byte-verified by
  `diff -r`/`cmp` and pinned by `upstream.sha256`; 327 files):
  - `spec/` — the spec corpus: 223 `.test.sh` files (3,971 `#### ` case
    blocks), plus the helpers the cases reference: `bin/`, `stateful/`,
    `testdata/`, and `spec/README.md` (the corpus format doc)
  - `test/sh_spec.py`, `test/spec_lib.py`, `test/__init__.py` and
    `doctools/html_head.py`, `doctools/__init__.py` — the harness entry
    plus its import closure (`sh_spec.py` does `from test import
    spec_lib` and `from doctools import html_head`)
  - `LICENSE.txt` — Apache-2.0
  The rest of the oils tree (build machinery, `test/spec-*.sh` runners
  that source `stdlib/osh` task files, docs, opy/) is not vendored: it
  belongs to the upstream build environment, not to the corpus.
- Relationship to `third_party/oil/`: that directory is the UNPINNED
  spec/test capture from the #40 era (2026-09-07 shallow clone); it stays
  as host/fixture evidence. This directory is the pinned, inventoried
  suite.

## The harness runtime gate (recorded at retrieval, 2026-12-16)

`upstream/test/sh_spec.py` at this pin is Python-2-only, by construction:

- shebang `#!/usr/bin/env python2`
- top-level `import cgi` and `import cStringIO` — `cgi` was REMOVED from
  the CPython stdlib in 3.13 (deprecated since 3.11); `cStringIO` never
  existed on any Python 3. No Python 3 interpreter can import the module.
- upstream's documented runner, `spec/README.md` → `test/spec-py.sh
  run-file <name>` (and `spec-runner.sh`), needs the full oils build
  tree: `REPO_ROOT` layout, `stdlib/osh/bash-strict.sh` + `task-five.sh`,
  `--oils-bin-dir $PWD/bin` built by `build/py.sh` (which itself sets up
  a python2.7 — see `build/py2.sh`).

Probe evidence recorded by the smoke driver (host, 2026-12-16):
`python3 test/sh_spec.py --print-table spec/alias.test.sh` →
`ModuleNotFoundError: No module named 'cgi'`. No `python2` exists on this
host; upstream CI runs the suite inside its build environment.

Consequence, per the rubash#2909 plan: the corpus pin is the inventory
truth; CASE EXECUTION waits for the first spec-suite run under the eco
chain wave, which must run inside the oils build environment (or a
python2-capable lane). This pin does not pretend the harness is runnable
standalone on Python 3.

## Contents

- `upstream/` — the vendored subtrees above.
- `upstream.sha256` — sha256 manifest of all 327 vendored files
  (`sha256sum -c` format), generated from the tarball extraction.
- `smoke/run-smoke.sh` — the smoke driver. No cases are executed. It
  verifies (1) the byte-pin (`sha256sum -c upstream.sha256`), (2) the
  corpus shape (223 `.test.sh` files, total `#### ` case-block markers),
  (3) the harness runtime gate — a `--print-table` liveness probe under
  `python2` when one exists (reads metadata only, executes no cases),
  otherwise the recorded py3 ImportError as gate evidence.
  `OIL_SMOKE_PYTHON2` overrides the python2 path;
  `OIL_SMOKE_ARTIFACTS=<dir>` captures the probe output. Exit 1 only on
  pin-verification failure.

## State at pinning (2026-12-16)

Smoke leg recorded with the driver (host): pin ok (327 files),
corpus-files 223 (expected 223), corpus-cases 3,971, harness
`gated-python2` with the cgi ImportError probe above.

## Regeneration

Re-download the tarball for commit
`d114978ca467143f171a835cbcbe8ab6ccc009a7` (hash above), refresh
`upstream/`, regenerate `upstream.sha256` (`find upstream -type f |
sort | xargs sha256sum`), re-run the smoke driver. Re-check whether
upstream has grown a Python-3 harness (or a release tag): if the new
pin's harness runs standalone, update the gate section here and schedule
the corpus run directly.

## CI boundary

No CI wiring, no Rust test stem — same boundary as the mvdan-sh /
bats-core / git-contrib pins (#3033 decides any dedicated lane). The
`-text` rule in `.gitattributes` covers this tree (byte-pin, no autocrlf
smudge), matching the bats-core precedent.
