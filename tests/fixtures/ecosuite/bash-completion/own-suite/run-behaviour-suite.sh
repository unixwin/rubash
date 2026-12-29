#!/usr/bin/env bash
# ecosuite own-suite driver for the bash-completion behaviour-suite pin
# (rubash#2905).
#
# Runs the vendored bash-completion 2.18.0 pytest+pexpect behaviour suite
# (tests/fixtures/ecosuite/bash-completion/upstream/test, 2200+ cases)
# end-to-end against the given shell under test and emits per-test
# verdict evidence:
#
#   <out-dir>/bash-completion-junit.xml    raw pytest junit
#   <out-dir>/bash-completion-ledger.txt   mechanism-signature histogram
#                                          (scripts/run-bash-completion-chain.py)
#   <out-dir>/bash-completion-verdicts.tsv one TSV row per test:
#       <file>\t<test>\t<verdict>\t<failbody>
#     file = test module (test_2to3.py), test = Class::method[params],
#     verdict = ok | not-ok | skipped | xfail, failbody = the normalized
#     mechanism signature (see below) or `-` for ok faces.
#
# failbody normalization: paths are masked (suite root, out dir, pytest
# tmp dirs, the shell under test), tabs/newlines escaped so every row is
# one physical line, bodies capped. This is the eco chain's "path
# artifact" exclusion, so ledgers do not depend on the checkout or run
# location. Unlike the bats-core pin, the failbody is recorded EVIDENCE,
# not a byte-pinned shape: pexpect bodies embed pty timing, width and
# host-tool state, so the parity stem pins the verdict per face and the
# TSVs carry the recorded body for mechanism triage.
#
# Transport: the shell under test is spawned through the #2905 pexpect
# relay (scripts/ecosuite-bash-completion-relay.py) — the same transport
# for every leg. The relay normalizes only the rubash interactive
# repaint frames (#4412) to plain incremental echo and passes every
# other byte (GNU bash included) through verbatim; it never invents or
# suppresses completion results.
#
# usage: run-behaviour-suite.sh <shell-under-test> <out-dir>
#
# Environment:
#   BASH_COMPLETION_CHAIN_PYTHON  python interpreter with pytest+pexpect
#                                 (probed; falls back to `python3`)
#   BASH_COMPLETION_CHAIN_JOBS    pytest-xdist workers (default 4)
#   BASH_COMPLETION_SUITE         suite root (default ../upstream)
#
# Exit: 0 battery executed to completion (the pass/fail mix is data,
#       not a harness failure); 2 the host cannot run the harness (no
#       python3 with pytest+pexpect+xdist, or no usable suite) — callers
#       skip cleanly; 3 the harness itself failed.
set -u

if [ "$#" -ne 2 ]; then
  echo "usage: $0 <shell-under-test> <out-dir>" >&2
  exit 2
fi
SHELL_UNDER_TEST=$1
OUT=$2

OWN_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
SUITE_ROOT=$(cd -- "${BASH_COMPLETION_SUITE:-$OWN_DIR/../upstream}" && pwd)
# own-suite → bash-completion → ecosuite → fixtures → tests → repo root.
REPO_ROOT=$(cd -- "$OWN_DIR/../../../../../" && pwd)
CHAIN_RUNNER="$REPO_ROOT/scripts/run-bash-completion-chain.py"
RELAY="$REPO_ROOT/scripts/ecosuite-bash-completion-relay.py"

for f in "$CHAIN_RUNNER" "$RELAY" "$SUITE_ROOT/test/t/conftest.py" \
  "$SUITE_ROOT/bash_completion"; do
  if [ ! -e "$f" ]; then
    echo "SKIP: $f not found — the vendored suite or the bridge is missing" >&2
    exit 2
  fi
done

# Probe for a python with the pytest+pexpect(+xdist) stack the conftest
# needs (marker_leak_golden_pty convention: exit 2 + SKIP = skip cleanly).
PROBE_SNIPPET='import pytest, pexpect, xdist'
CHAIN_PYTHON=""
for cand in "${BASH_COMPLETION_CHAIN_PYTHON:-}" python3 python3.12 python3.13; do
  [ -n "$cand" ] || continue
  if command -v "$cand" >/dev/null 2>&1 &&
    "$cand" -c "$PROBE_SNIPPET" >/dev/null 2>&1; then
    CHAIN_PYTHON=$(command -v "$cand")
    break
  fi
done
if [ -z "$CHAIN_PYTHON" ]; then
  echo "SKIP: no python3 with pytest+pexpect+xdist found; set BASH_COMPLETION_CHAIN_PYTHON" >&2
  exit 2
fi

if ! command -v timeout >/dev/null 2>&1; then
  echo "SKIP: no timeout(1) for the whole-run watchdog" >&2
  exit 2
fi

mkdir -p "$OUT"
OUT=$(cd -- "$OUT" && pwd)

# Every leg rides the same relay transport; the relay is byte-transparent
# for shells that do not emit rubash repaint frames (verified against GNU
# bash and recorded in the fixture README).
export BASH_COMPLETION_TEST_BASH="$CHAIN_PYTHON $RELAY $SHELL_UNDER_TEST"

# The vendored suite tree is a byte-pin: never let the battery dirty it.
# (pytest would otherwise drop __pycache__/ next to the conftest and
# .pytest_cache/ under the suite rootdir; the cache provider is disabled
# through PYTEST_ADDOPTS because the chain runner hard-codes the pytest
# invocation.)
export PYTHONDONTWRITEBYTECODE=1
export PYTEST_ADDOPTS="${PYTEST_ADDOPTS:-} -p no:cacheprovider"

# Whole-run watchdog: the battery at --jobs 4 completes in well under an
# hour on the recording machine; 2 h bounds pathological load.
timeout 7200 "$CHAIN_PYTHON" "$CHAIN_RUNNER" \
  --shell "$SHELL_UNDER_TEST" \
  --suite "$SUITE_ROOT" \
  --jobs "${BASH_COMPLETION_CHAIN_JOBS:-4}" \
  --out "$OUT"
rc=$?
if [ "$rc" -eq 124 ]; then
  echo "harness watchdog: the battery exceeded 7200s" >&2
  exit 3
fi
if [ "$rc" -ne 0 ]; then
  echo "chain runner failed (rc=$rc); no junit collected" >&2
  exit 3
fi

"$CHAIN_PYTHON" "$OWN_DIR/junit-to-tsv.py" \
  "$OUT/bash-completion-junit.xml" \
  "$OUT/bash-completion-verdicts.tsv" \
  --mask-suite "$SUITE_ROOT" \
  --mask-out "$OUT" \
  --mask-shell "$SHELL_UNDER_TEST" \
  --mask-repo "$REPO_ROOT" || exit 3

exit 0
