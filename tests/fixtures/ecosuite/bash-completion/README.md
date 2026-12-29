# bash-completion/ — vendored 2.18.0 suite + pexpect bridge + battery ledgers

Pinned for rubash#2905 ("[test] bash-completion: build the pexpect bridge
and run the pytest behaviour suite (452 cases) on rubash + niu"; the 2.18.0
pin collects 2249+ cases, see "State at pinning"). The upstream suite's
pytest+pexpect battery was never run against rubash — the pexpect bridge
was the missing chain. This directory vendors the pinned suite in-repo and
records the GNU oracle + rubash battery verdicts per test face. (The
`bash_completion-2.14.0` file beside this tree is the separate rubash#2900
distro-file pin; it stays untouched.)

## Same-host GNU Bash 5.3.20 comparison (#2905)

[Per-case matrix](own-suite/matrix.tsv) · [Run notes and triage](../../../../docs/bash-completion-2905.md)

On Linux, build the three binaries first. Use the pinned GNU source
(`git submodule update --init third_party/bash`, then configure and make
in that directory). Run from the rubash checkout with Python 3.9+,
pytest, pytest-xdist, pexpect, and GNU timeout available.

```sh
python3 scripts/bash_completion_matrix.py \
    --gnu third_party/bash/bash --rubash target/debug/rubash \
    --niu ../niubash/target/debug/niu --jobs 8
```

The script runs the three legs in order, each with a fresh HOME, and
writes `matrix.tsv` and per-leg versions, logs, JUnit, and verdicts to
`target/issue-suites/results/2905` (override with `--out`). Check its
exit status before using the results. Test failures are data. A failed
runner, wrong binary, empty leg, or changed case set is a harness error.
The historical 5.2 ledger below supplies only the expected test IDs.
The census gate and its historical tolerance list are unchanged.

## Provenance

- Source: https://github.com/scop/bash-completion
- Tag: `2.18.0` (commit
  `b80d38cce5645fb98acd4eba857843fdf66be570`; release date 2026-07-05)
- Tarball: `bash-completion-2.18.0.tar.xz`, the release asset served by the
  upstream release page,
  sha256 `88bcf85124f77f74f2f2f8bcd16ac4382d807a827ede742a64940c7116aea33f`
  (byte-verified against the digest GitHub publishes for the release asset
  and re-verified locally at download time)
- Vendored subtrees (verbatim from the tarball root, pruned to the
  behavior-bearing set — autotools/cmake packaging, `doc/`, editor/lint
  configs and the packaging-stub `completions/`, `helpers/`, `startup/`
  dirs are not part of any face; the suite looks its completions up in
  `completions-core`/`completions-fallback` relative to the vendored
  `bash_completion`, and `startup-core` is sourced eagerly at source
  time): `bash_completion`, `completions-core/` (450 files),
  `completions-fallback/` (79), `helpers-core/` (3), `startup-core/`
  (1), `test/` (979: the battery — `t/` per-command suites, `t/unit/`,
  `conftest.py`, `config/`, `fixtures/`, `setup.cfg`), plus `COPYING`
  (GPL-2.0-or-later) and `AUTHORS`. 1515 files. Every vendored file is
  byte-identical to the tarball (`diff -r` against the tarball extract is
  part of the regeneration procedure). No upstream file was edited.
- License: GPL-2.0-or-later (see `upstream/COPYING`); vendoring follows
  the ecosuite pinning convention (modernish, mvdan-sh, bats-core).

## Contents

- `upstream/` — the vendored suite tree above.
- `own-suite/run-behaviour-suite.sh` — the battery driver: probes for a
  python3 with pytest+pexpect+pytest-xdist (skips cleanly, exit 2, when
  absent — the `marker_leak_golden_pty` convention), runs the vendored
  battery end-to-end through
  `scripts/run-bash-completion-chain.py` (pytest-xdist `--jobs`, junit +
  mechanism-signature histogram) and reduces the junit to one TSV row per
  test: `file<TAB>test<TAB>verdict<TAB>failbody` (verdict `ok` /
  `not-ok` / `skipped` / `xfail`; failbody = the path-masked mechanism
  signature, newlines/tabs escaped so every row is one physical line).
  The battery must not dirty the vendored byte-pin: the driver exports
  `PYTHONDONTWRITEBYTECODE=1` and disables the pytest cache provider.
- `own-suite/junit-to-tsv.py` — the junit reducer used by the driver.
- `own-suite/build-ledgers.py` — derives the committed ledgers from two
  leg runs (GNU + shell-under-test), including the mechanism tagging.
- `own-suite/gnu-verdicts.tsv` — the pinned GNU oracle ledger, recorded
  with WSL GNU bash 5.2.21 (the repo's reference baseline oracle) under
  the driver, on an idle machine.
- `own-suite/known-divergences.tsv` — every face where the rubash verdict
  differs from the GNU ledger, tagged with its mechanism group
  (`file<TAB>test<TAB>issue<TAB>verdict<TAB>failbody`, verdict = the
  rubash verdict). `env:`-tagged rows are host-tool/timing shaped (the
  suite probes the test command inside the shell under test, so tool
  availability moves verdicts across hosts); every other row must stay
  byte-exact AND stay divergent — when the tracked fix lands, delete the
  row in the same change (the pin then requires GNU parity for that face).

## Transport and bridge (the #2905 pexpect chain)

The suite's conftest spawns `$BASH_COMPLETION_TEST_BASH --norc` under a
24x240 pexpect pty and syncs on GNU readline byte shapes. Every leg —
GNU oracle included — rides the same transport,
`scripts/ecosuite-bash-completion-relay.py`: it spawns the shell under
test on its own pty and normalizes only rubash's interactive repaint
frames (#4412's duplicate prompt / `ESC[K` redraw) to plain incremental
echo; every other byte (command output, completion listings, prompts,
GNU bash's whole stream) passes through verbatim. The relay is transport
only — it does not invent, suppress, or reorder completion results, and
the GNU leg's verdict ledger doubles as its neutrality check. The
mechanism histogram comes from `scripts/run-bash-completion-chain.py`
(junit + signature ledger, the "failures filed by mechanism, not a suite
tally" acceptance).

## Verdict-level pin (adaptation from the bats-core byte pin)

The bats-core pin (rubash#2212) pins each face's verdict AND normalized
failure body byte-exactly, because bats faces are hermetic bash. The
bash-completion battery is not: pexpect bodies embed pty timing, line
width, and host-tool state, and the suite's own harness kills/reruns
sessions on marginal timeouts — the bats pin itself had to harness-exclude
one race-dependent CTRL-C face for exactly this reason. So this pin pins
the VERDICT per face (verdict-level GNU parity) while the TSVs carry the
recorded failbody as evidence for mechanism triage. Red conditions are:
a GNU-ok face turning not-ok under rubash without a known-divergences row
(new divergence), a tracked non-`env:` row healing (delete the row),
missing or extra faces (harness drift).

## State at pinning (rubash at master `c241bdf3f`, 2026-12-16)

Recording run: WSL host (32 cores, idle), pytest 9.2.0 / pexpect 4.9.0 /
pytest-xdist 3.9.0, `--jobs 4`, both legs through the relay, rubash debug
build at `c241bdf3f`. The battery executed to completion on both shells
(junit collected on every face).

- GNU oracle leg (WSL GNU bash 5.2.21): 2248 faces — **1765 ok / 27
  not-ok / 443 skipped / 13 xfail**. All 27 non-passes are
  host-tool/environment faces (`scp`, `rsync`, `sshfs`, `xhost`,
  `bsdtar`, `2to3`, `pkg-config`, `javadoc` availability; pre-command
  session timeouts; one `TestUnitGetCword::test_25` teardown
  "Environment should not be modified" assertion) — consistent with the
  Uarz CI arms recorded on the issue; no GNU-shell defects.
- rubash leg: 2248 faces — **1426 ok / 365 not-ok / 441 skipped / 16
  xfail**. 386 faces diverge from the GNU ledger verdict-wise
  (`known-divergences.tsv`), by mechanism group:

  | group | faces | shape |
  | --- | --- | --- |
  | `m:assert-completion` | 200 | completion returns empty or wrong candidates (`assert completion ...` / `<CompletionResult ...>` deltas; the largest cluster, dominated by `<CompletionResult []>`) |
  | `m:assert-complete` | 82 | same family via the `assert_complete(...)` helper |
  | `env:flaky-session` | 45 | every face of the three session-flaky families plus one single flaky face (see below), tolerated and reported in either direction |
  | `m:exec-timeout` | 24 | the session did not answer the harness's status/probe echo in time (pre_cmds and helper probes; pexpect `Timeout exceeded`) |
  | `m:misc` | 18 | enumerated residue: 9 multi-line candidate asserts whose E-repr pytest itself truncates, 4 `TestUtilSplit` echo-shape faces (the captured output carries the typed command, `<12><34><56>` markers), 2 `TestUnitExpand` `~root` vs `/root` tilde faces, 2 `TestUnitCompgenKnownHosts` list deltas, 1 `TestUnitCompgenXinetdServices` empty list |
  | `m:exec-error` | 8 | `_get_cword`/`_comp_get_words`/`_comp_compgen_ip_addresses` probes exit 1 under rubash (exit status=1, empty output) |
  | `m:unexpected-output` | 3 | stray bytes in the captured stream around multi-line function definitions (`Unexpected output: [() {`) |
  | `env:gnu-env-face` | 3 | GNU-env faces rubash passed |
  | `env:rubash-skip` | 3 | rubash-side skips on GNU-ok/non-ok faces |
  | `m:env-teardown` | 1 | `TestUnitGetCword::test_25` teardown environment assertion |

  The filing-time printf -v `words[idx]` length-visibility family
  (`TestUnitGetCword`, 24 unit faces at the Uarz CI arms) is healed at
  this pin — the tag `m:get-cword-unbound` is kept in
  `build-ledgers.py` as a named guard and currently matches zero rows.

  Session-flaky families: three families flip param-by-param between
  runs on the recording host — the `TestUnitInitialize::test_redirect*`
  redirect-completion family, the
  `TestUtilCompgenCommands::test_empty*`/`test_spaces*` helper-probe
  family and the `TestRsync::test_vercomp*` family — observed across
  the recording leg, four stem validation runs and three focused
  re-probes. Each full run flipped a different param of the same
  family: `test_redirect[&>]`, `test_redirect_2[&>]`,
  `test_redirect_2[&>>]`, `test_redirect_3[&>]`, `test_redirect_3[<]`,
  `test_empty[True-True]`, `TestRsync::test_vercomp[1..0-1.0-=]` to a
  teardown environment-leak shape — and the fourth validation run
  flipped ALL 19 vercomp params at once while the other families sat
  still — plus one single face
  (`TestAptGet::test_build_dep_dirs`, failed the recording leg and
  passed every later run). A race-dependent verdict cannot be pinned —
  the same reason the bats-core pin harness-excluded its CTRL-C face —
  so `build-ledgers.py` carries a `FLAKY_FAMILIES` prefix list that
  forces a tolerated `env:flaky-session` ledger row for every family
  face; the stem reports their drift instead of going red. The stable
  members observed so far (`test_redirect[>]`, `[>>]`, `[2>]`, `[<]`
  failed in every run to date) stay enumerated here as evidence for the
  per-mechanism filing the issue owes.

  CI census findings: the same-host differential's first census run
  (run 49679523704, ubuntu-latest, all three nextest tries agreeing)
  surfaced 10 faces that diverge on the CI host class but pass on the
  recording host — `bsdtar` readable/writable archives (rubash prepends
  the directory prefix to the candidates), `finger` (user-list filter
  delta: rubash's candidate set misses `root@` on the runner's user
  database), `mysql`/`pinfo`/`shellcheck`/`tree`
  `test_equals_sign_split`/`TestUnitCompgenIpAddresses::test_4` (empty
  candidates where GNU completes), `scp`
  `test_remote_path_with_backslash` (backslash/quote candidate shapes)
  and `scp` `test_remote_path_with_failglob` (rubash leaks a
  pattern-error line `no match: s/[*@|=]#x1F//g` into the session).
  They are recorded as `env:ci-host-conditional` rows (forced by the
  `CI_CENSUS_FINDINGS` list in `build-ledgers.py`, with the recorded
  CI failbodies) and are owed per-mechanism filing on the issue; delete
  the entry and its rows in the same change as the fix that makes the
  face converge on the CI host class. The battery stem also runs with
  `threads-required = "num-test-threads"` in the census profile so its
  xdist load does not perturb timing-sensitive stems (measured:
  `issue4332_foreground_wait_quantum_regressions` went 3/3 red under
  the battery's inline 4-worker pty load).
- Pin form: the parity stem runs a SAME-HOST differential — both legs
  fresh on the census host (GNU oracle via `/usr/bin/bash`, then the
  shell under test, both through the relay) and compares the two fresh
  verdict maps verdict-by-verdict. This is deliberate: the suite
  completes against the host's own state (users, groups, host files,
  installed tools), so a verdict ledger recorded on one host does not
  port to another — measured on the first cross-host census run, ~11 of
  2248 faces flipped on the runner's user list and tool set while the
  same comparison is stable on the recording host. The committed
  ledgers remain the recording-host evidence table (the issue's
  deliverable); the stem's red conditions are new same-host divergences
  (rubash not-ok where GNU ok, outside the session-flaky families and
  the environment-shaped bodies: exit 126/127, pexpect timeout/EOF,
  teardown environment-leak assertion) and face-set drift. See the stem
  header for the exact rules.

## Regeneration

Re-download the pinned tarball (hash above), refresh `upstream/` from it,
re-run the driver under the GNU oracle and under the rubash binary under
test (`BASH_COMPLETION_CHAIN_PYTHON=<python with pytest+pexpect+xdist>`
or rely on the probe), and re-derive both TSVs with
`own-suite/build-ledgers.py`. Do not hand-edit ledger rows. The vendored
tree must stay byte-identical to the tarball: after a battery run, check
`git status` on `upstream/` is clean (the driver suppresses bytecode and
pytest caches; anything else is a leak to investigate).

## CI boundary

Same boundary as the bats-core pin (#3033 decides any dedicated lane): no
dedicated workflow; the stem
(`tests/issues_2800_2999/issue2905_bash_completion_battery_gnu_parity.rs`)
runs in the pin-stem census lane (`scripts/ci-run-pin-stems.sh`), which
provisions the pytest stack for it (census job step, rubash#2905). The
census lane is informational (deliberately not a required gate — it is
red on master against the known-red baseline in
`scripts/ci-pin-exclusions.txt`), so a red battery lane with real
divergence findings does not gate merges; the pin still turns red loudly
on NEW divergences or healed-but-listed rows whenever the lane runs. The
battery needs a POSIX pty, so the stem is `#![cfg(unix)]` and skips
cleanly on hosts without the python stack.

## niu behaviour run (#2905)

Run the driver from the repository root with niu's GNU completion style.
The relay selects the 24-row niu repaint decoder for an executable named
"niu". Other executables continue through the existing relay.

    NIU_COMPLETION_STYLE=gnu BASH_COMPLETION_CHAIN_JOBS=12 \
      bash tests/fixtures/ecosuite/bash-completion/own-suite/run-behaviour-suite.sh \
      /absolute/path/to/niu /tmp/niu-results

The Linux run used niu 1.5.5 (rubash 5bf71141cd8a) and the vendored
2.18.0 suite. The reduced own-suite/niu-verdicts.tsv has 2,248 distinct
cases, with 758 passing, 871 failing or erroring, 600 skipped and 19
expected failures. The local home and user are masked. The raw JUnit
file had 2,250 entries including teardown reports.

The largest signature was 478 empty completion assertions. Another 27
setup commands and 25 assert_complete calls timed out with the same
signature within each group. Terminal timing and installed utilities
affect these results. This run supplies evidence for triage and does
not change the GNU parity gate or classify every failure as a shell bug.
