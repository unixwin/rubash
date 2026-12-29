# ecosuite fixtures (lane wt4/ecosuite, 2026-09-27)

Pinned reproducer fixtures harvested from dedicated mixed evaluation suites.
Oracle: WSL GNU Bash 5.3.0 (`/usr/local/bin/bash`), always run from a script
file (`MSYS_NO_PATHCONV=1 wsl bash /mnt/d/<path>`), never `wsl bash -c`.

## Provenance

| Suite | Source | Commit |
| --- | --- | --- |
| modernish | https://github.com/modernish/modernish | 63bdae02eeda8ae2ffb9b517cf26a6f4fd52e180 |
| mvdan/sh corpus (syntax/filetests_test.go `in` strings, extracted) | https://github.com/mvdan/sh | aebdf2b86f56f96eb885260bb03827aa5fc94ec4 |
| nvm fast tests (not pinned here; needs nvm checkout) | https://github.com/nvm-sh/nvm | a885b885fef16fac4bc544188fb25e9e37ae83e8 (v0.40.8) |
| bats-core | https://github.com/bats-core/bats-core | 52439ebfac39987dd43e26502aa4aa19f2753d4 (release tarball sha256 62634c66224dceb3dcab88658760b71be3bb37d6c2bcd09b2805eb4300d77bb2) |
| bash-completion | https://github.com/scop/bash-completion | tag `2.14.0` (commit 0543d1a28ce3d36741675c7ef6da7c2286288f3e) |
| bash-completion (behaviour-suite pin, rubash#2905) | https://github.com/scop/bash-completion | tag `2.18.0` (commit b80d38cce5645fb98acd4eba857843fdf66be570; release tarball `bash-completion-2.18.0.tar.xz` sha256 88bcf85124f77f74f2f2f8bcd16ac4382d807a827ede742a64940c7116aea33f) |
| oil (oils-for-unix spec corpus) | https://github.com/oils-for-unix/oils | d114978ca467143f171a835cbcbe8ab6ccc009a7 (no upstream release tags; codeload tarball sha256 08ee1e0f8160288f9e9e8ee7816128ab6b3498276775baa9d3ba9cca2f002022) |
| mksh spec suite (check.t + check.pl) | https://github.com/MirBSD/mksh | tag `mksh-R59c` (commit 8b6f1b53521283f667b0b7644899feaddaf08d71; release tarball sha256 696d9f8ddd13015a139ab7c2df9001f20a7dd834dde9c0e93b91cd2244d636d3) |

## modernish/

- `assign_rhs_unquoted_param_collapses_backslashes.sh` — issue rubash#218.
  Expected GNU output: `assign=[a\\b,x\\y]`, `arg=[a\\b,x\\y]`,
  `literal-assign=[\z]`, `quoted-assign=[a\\b]`, `after-setfCu=[a\\b]`.
  rubash at filing: `assign=[a\b,x\y]` (backslash pair collapsed).
- `brace_group_case_trailing_comment_parse.sh` — issue rubash#219.
  `bash -n` rc=0; rubash at filing: rc=2
  `line 2: syntax error: unexpected end of file from '{' command on line 1`.

- `upstream/` + `own-suite/` (rubash#2902) — the full modernish tree at
  the ecosuite pin `63bdae02` (2026-08-06; not the master tip — master is
  2 `install.sh`-only commits ahead, 2026-11-18) vendored verbatim (291
  files, byte-pinned by `upstream.sha256`; codeload tarball
  sha256 `cf61473d388d04c9ad0495a910e42a2ea1bcb467111ad3ef6c9b6b3f3702e5a8`,
  downloaded twice back-to-back; 37 ignore-matched files are force-added,
  and lib test `ecosuite_pin_tests` verifies the pin on every CI OS —
  `modernish/README.md`). `own-suite/run-own-suite.sh` drives the
  verbatim `bin/modernish --test` battery (389 cases) under any
  shell-under-test, which MUST be the interpreter of `bin/modernish` —
  the `#!/bin/sh` shebang is a trap: run directly, the whole suite
  measures /bin/sh (dash) instead (recorded in `modernish/README.md`).
  The driver exports `MSH_SHELL` as that shell, so modernish's helper
  shell is the shell under test and not whatever `goodsh.sh` finds first.
  `own-suite/gnu-verdicts.tsv` pins the GNU control leg per case and
  `own-suite/known-divergences.tsv` the rubash divergences with tracking
  issues. First full ledger run (2026-12-16, WSL2, GNU bash 5.3.20
  oracle, rubash master `36f041b16`): GNU completes 389/389 (386 ok / 3
  skipped / 0 fail, rc=0); rubash dies during suite bootstrap at
  `use sys` → `mdl/sys/base/mktemp.mm` line 2 — rubash#4684 (unquoted
  parse-time escape `\command`/`\exit` not resolved as the builtin) —
  0/389 executed, no continuation lever, so the per-case differential
  waits for a master carrying the #4684 fix. All prior #2902 death
  points (#2830/#3000 init eval, #2511, #2493, #4405) stay healed at
  this pin.

## mvdan-sh/ (full corpus, execution differential — rubash#2906)

All 560 snippets (559 numbered + tSKIP appendix) extracted from the
pinned mvdan/sh commit above, with the GNU oracle ledger and the
tracked-divergence ledger, exercised at execution depth by
`tests/issues_2800_2999/issue2906_mvdan_sh_execution_differential.rs`. See
`mvdan-sh/README.md` for the isolation rules, the pinning state and
the CI boundary (#3033 decides CI wiring; nothing is wired here).

## mvdan-n/ (16 of 559 snippets diverged on `-n` exit code)

Run: `<shell> -n <file>`; GNU rc vs rubash rc at filing, issue:

| file | GNU rc | rubash rc | issue |
| --- | --- | --- | --- |
| t0026.sh | 0 | 2 | rubash#222 |
| t0068.sh | 2 | 0 | rubash#220 |
| t0142.sh | 2 | 0 | rubash#220 |
| t0143.sh | 2 | 0 | rubash#220 |
| t0144.sh | 2 | 0 | rubash#220 |
| t0164.sh | 0 | 2 | rubash#222 |
| t0169.sh | 2 | 0 | rubash#221 |
| t0173.sh | 2 | 0 | rubash#221 |
| t0286.sh | 0 | 2 | rubash#222 |
| t0382.sh | 2 | 0 | rubash#220 |
| t0383.sh | 0 | 2 | rubash#222 |
| t0411.sh | 0 | 2 | rubash#222 |
| t0415.sh | 2 | 0 | rubash#221 |
| t0459.sh | 1 | 0 | rubash#221 |
| t0525.sh | 2 | 0 | rubash#220 |
| t0526.sh | 2 | 0 | rubash#220 |

## git-contrib/ (rubash#2907)

- `driver.sh` + `make-repos.sh` — chain harness for the REAL
  git-completion.bash / git-prompt.sh. Those two scripts are GPL and
  are **not vendored** (same partition discipline as
  `tests/regression/corpus/PROVENANCE.txt`); the harness discovers
  them on the host (`RUBASH_GIT_CONTRIB_DIR`, else the host git
  installation's shipped pair). `make-repos.sh` builds deterministic
  repositories in eight states (clean / dirty / staged / untracked /
  all+stash / detached / ahead, plus a seeded bare remote);
  `driver.sh` sources the real scripts and drives their live entry
  points (`__git_wrap__git_main` for completion, `__git_ps1` for the
  prompt), each case feeding the next.
- Pin: `tests/issue2907_git_contrib_chain.rs` runs the chain under
  rubash and under a GNU bash oracle over the same repositories and
  requires byte-identical stdout. First run as eco-2907 on master
  `6eb861b8` (git 2.43.0 contrib scripts, GNU bash 5.3.20): chain A
  (16 cases) all SAME; chain B differed on the detached cell only —
  the assignment-carrier leak filed as #3034 (root of closed #3005)
  and fixed by PR #3056; the A15 stderr filename divergence was
  filed as #3035 and fixed by PR #3047.

## mvdan-n re-check (rubash#2907)

The 16 parse fixtures above are re-checked in-repo by
`tests/issue2907_git_contrib_chain.rs` (`-n` exit code per file,
rubash vs GNU bash oracle). This is a re-check of the pinned
reproducers only: whether the full 559-snippet execution
differential is wired into CI or stays a periodic chain is the
decision recorded in rubash#3033, which this pin does not pre-empt.

## bats/

- `zero_pwd_form.sh` — issue rubash#224. Invoke by absolute /d/-style path;
  GNU keeps `$0`/`BASH_SOURCE` in the caller's form; rubash at filing
  rewrites them to `D:/` form while `$PWD` stays `/d/` (mixed path domains).

## bats-core/ (rubash#2212 own-suite pin)

The upstream bats-core tree at the issue's pin (`52439ebf`, release
tarball sha256 `62634c66224dceb3dcab88658760b71be3bb37d6c2bcd09b2805eb4300d77bb2`)
is vendored under `bats-core/upstream/` (behavior-bearing subtrees only;
see `bats-core/README.md`). The own-suite faces the issue lists (the
setup/teardown + file-evaluation machinery family: file_setup_teardown,
suite_setup_teardown, tagging, timeout, load, warnings, junit-formatter,
plus the two named bats.bats faces) are driven per file by
`bats-core/own-suite/run-own-suite.sh` — the shell under test is executed
AS `bash` through a PATH shim, each run under `env -i` with the TAP
formatter. `bats-core/own-suite/gnu-verdicts.tsv` pins the GNU oracle
verdict per face (WSL GNU bash 5.2.21, the reference baseline oracle);
`bats-core/own-suite/known-divergences.tsv` records the rubash faces that
diverge, with tracking issues, in the mvdan-sh ledger convention (a row
must stay byte-exact AND stay divergent). Exercised by
`tests/issues_2000_2299/issue2212_bats_own_suite_gnu_parity.rs`; CI wiring
follows the sibling pins (the #3430 census covers the stem by default).

## bash-completion/

- `bash_completion-2.14.0` — the real bash-completion **2.14.0**
  distribution file itself (3,349 lines, 122,328 bytes), pinned for
  rubash#2900 as the regression gate on rubash#2876.
  Source: `bash_completion` at tag `2.14.0` of
  https://github.com/scop/bash-completion (commit
  0543d1a28ce3d36741675c7ef6da7c2286288f3e).
  sha256 `859ddde49ce594914f4c4ea108aed73d834c51f12839f36135e319b5f86d0abc`
  (byte-identical to the upstream tag file; re-verified 2026-11-08).
  Key lines in the pinned file: line 45 `shopt -s extglob progcomp`;
  `_comp_expand_glob` defined at line 335, its `eval -- "$1=($2)"` at
  line 356 (the fallback `eval -- "$1=()"` at line 355; the distro copy
  in the original user report numbers the eval 358);
  `_comp_backup_glob` at line 1947; the caller
  `_comp__init_set_up_service_completions` is defined at line 2018 and
  invoked at line 2031 — it runs at source time against the host's real
  SysV init dirs and then unsets itself.
  Driven end-to-end by `tests/issue2900_bash_completion_chain.rs`:
  source the file, assert the post-source state, call the real
  `_comp_expand_glob` with the caller's exact argument shape against a
  fixture init dir, and feed the result through the caller's
  executability filter into `complete -F` registrations.

- `upstream/` + `own-suite/` (rubash#2905) — the full bash-completion
  **2.18.0** behaviour suite (the pytest+pexpect battery) vendored
  behavior-bearing-only (1515 files, byte-identical to the release
  tarball, sha256 above; see `bash-completion/README.md`), plus the
  #2905 pexpect bridge made reproducible: the driver
  (`own-suite/run-behaviour-suite.sh`) runs the battery end-to-end
  against a shell under test through the relay
  (`scripts/ecosuite-bash-completion-relay.py`, the #4412 repaint-frame
  normalizer — transport only, GNU bytes verbatim) and reduces the junit
  to per-test verdict rows; `gnu-verdicts.tsv` pins the GNU oracle
  (WSL GNU bash 5.2.21) per face and `known-divergences.tsv` records the
  rubash faces that diverge, tagged by mechanism group. Exercised by
  `tests/issues_2800_2999/issue2905_bash_completion_battery_gnu_parity.rs`
  (verdict-level GNU parity — pexpect bodies embed pty timing and
  host-tool state, so unlike the bats-core byte pin the failbody is
  recorded evidence, not a pinned shape). CI wiring follows the sibling
  pins: the stem runs in the pin-stem census lane, which provisions the
  pytest stack for it (informational lane).

## oil/ (rubash#2909 — retrieved + pinned, harness-gated)

The oils-for-unix spec corpus at the census tip (`d114978` — tip both at
the issue's 2026-11-06 census and at retrieval, 2026-12-16; upstream has
NO release tags, so the pin is the codeload tarball for the commit, the
bats-core #4648 convention) is vendored verbatim under `oil/upstream/`:
`spec/` (223 `.test.sh` files, 3,971 `#### ` case blocks, plus the
`bin/`, `stateful/`, `testdata/` helpers the cases reference), the
harness entry + import closure (`test/sh_spec.py`, `test/spec_lib.py`,
`test/__init__.py`, `doctools/html_head.py`), and `LICENSE.txt`
(Apache-2.0) — 327 files, byte-pinned by `oil/upstream.sha256`. Harness
runtime gate, recorded at retrieval: the pinned `sh_spec.py` is
Python-2-only (shebang `#!/usr/bin/env python2`; top-level `import cgi`
+ `import cStringIO` — `cgi` left CPython in 3.13, `cStringIO` never
existed on Python 3; probe: `ModuleNotFoundError: No module named
'cgi'`), and upstream's documented runner (`test/spec-py.sh run-file
<name>`) needs the full oils build tree (`REPO_ROOT`, `stdlib/osh`,
`--oils-bin-dir` built by `build/py.sh`). So the corpus pin is the
inventory truth; case execution waits for the first spec-suite run under
the eco chain wave, inside the oils build environment or a python2 lane.
Integrity smoke: `oil/smoke/run-smoke.sh` (pin manifest + corpus counts
+ harness-gate probe). This resolves the #22–#25 era "accounted never
retrieved" oil row; the unpinned `third_party/oil/` capture (#40 era)
stays as host/fixture evidence.

## mksh/ (rubash#2909 — retrieved + pinned, smoke-run)

The mksh spec suite — `check.t` (604 named tests) + `check.pl` — at the
stable release tag `mksh-R59c` (commit `8b6f1b53`) is vendored verbatim
under `mksh/upstream/`, byte-pinned by `mksh/upstream.sha256`. Smoke:
`mksh/smoke/run-smoke.sh` drives the fixed 5-face subset (alias-1/2/3
recursion faces + break-1/continue-1) through the verbatim check.pl
against any shell-under-test (absolute path). First legs (2026-12-16):
Git Bash bash 4/5 pass, WSL GNU bash 5.2.21 oracle 4/5 pass — alias-3
diverges on both (mksh alias-recursion semantics; per the #41 rule,
mksh-specific semantics are host/fixture evidence, not Bash-compatible
bugs). The full 604-test battery is scheduled under the eco chain wave.
This resolves the #22–#25 era "accounted never retrieved" mksh row; the
unpinned `third_party/mksh/check.pl` capture (#41 era) stays as-is.

Raw run artifacts: `target/issue-suites/results/ecosuite/` (modernish/,
mvdan-n/, nvm/, bats-core/, oil/, mksh/).

## Manual-run list (rubash#2910)

Some ecosuite faces cannot be chained in automation — live TUI interaction,
live-session rendering, network-heavy installs. Per the 2026-11-06 ruling
(manual local runs are acceptable coverage when recorded), those faces sit on
one recorded list with a named procedure per face and a run log: the list
lives in the ecosuite warehouse as `MANUAL-RUNS.md` (warehouse-local git,
`ecosuite` commit `483c2bb`), and covers:

- fzf: the real junegunn/fzf `shell/key-bindings.bash` /
  `shell/completion.bash` (never vendored or sourced by any harness) + live
  fzf TUI interaction (Ctrl-R / Ctrl-T / Alt-C / `**` completion).
- ble.sh (pin v0.4.0-devel3): multiline editing + completion rendering in a
  live session (`ble-attach` is unreliable in automation).
- oh-my-niu bundle: end-to-end exercise from an installed location + the
  theme-gallery visual pass.
- nvm (pin v0.40.8): `test/slow` + `test/installation_iojs` (real-network
  runs; never run on any shell so far).

A manual pass counts as coverage only when it is logged in that document
(date, operator, binary/version, result). As of the list's creation
(2026-11-08), no manual runs are recorded yet for any of the four faces.
