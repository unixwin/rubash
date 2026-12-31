#!/usr/bin/env bash
# Compile just the existing standalone Rust parity test against this build.
set -euo pipefail
out=${1:?usage: pin.sh OUT}
mkdir -p "$out/raw"
out=$(cd "$out" && pwd)
export CARGO_MANIFEST_DIR=$PWD CARGO_BIN_EXE_rubash=$PWD/target/release/rubash
export BATS_OWN_SUITE_ARTIFACTS=$out/raw
rustc --edition=2021 --test tests/issues_2000_2299/issue2212_bats_own_suite_gnu_parity.rs -o "$out/pin"
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
status=0
TMPDIR=$scratch timeout -k 15 1850 "$out/pin" --nocapture >"$out/test.log" 2>&1 || status=$?
cat "$out/test.log"
cp "$scratch"/rubash-issue2212-bats-own-suite-*.tsv "$out/ledger.tsv"
python3 "$(dirname "$0")/ledger.py" "$out"
exit "$status"
