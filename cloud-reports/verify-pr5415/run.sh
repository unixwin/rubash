#!/usr/bin/env bash
# Run from the tested revision's root. OUT must be a fresh directory per leg.
set -euo pipefail
unset BASH_ENV WINUXSH_ROOT
unset -f rm rmdir unlink || :
out=${1:?usage: run.sh OUT checks|default|full|inherited [absolute-shell]}
action=${2:?}
shell=${3:-"$PWD/target/release/rubash"}
pr=8e1f68194ff0cfe4323e583d80bc65310e4e190f
rel=tests/fixtures/ecosuite/bats-core/own-suite
native=$PWD/$rel
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$out"
out=$(cd "$out" && pwd)
test -x "$shell"
git rev-parse HEAD > "$out/revision"
sha256sum "$shell" > "$out/binary"
own=$native
if [[ ! -f $native/test-driver.sh ]]; then
    # Lend main just the PR tools. Its tests, driver and binary stay intact.
    own=$out/overlay/own-suite
    mkdir -p "$own"
    git archive "HEAD:tests/fixtures/ecosuite/bats-core" upstream | tar -x -C "$out/overlay"
    for f in test-driver.sh test-inherited-fds.py prepare-inherited-fds.py inherited-fds.py run-own-suite.sh; do
        git show "$pr:$rel/$f" > "$own/$f"
    done
fi
record() {
    local stem=$out/$1 rc=0
    shift
    "$@" > "$stem.stdout" 2> "$stem.stderr" || rc=$?
    printf '%s\n' "$rc" > "$stem.rc"
    printf '%s rc=%d\n' "${stem##*/}" "$rc"
}
case $action in
    checks)
        if [[ $native != "$own" ]]; then
            # Run the proposed test against the actual main driver as well.
            mkdir -p "$out/baseline"
            cp "$own/test-driver.sh" "$native/run-own-suite.sh" "$out/baseline/"
            for mode in --full --full-inherited-fds; do
                record "$mode" timeout 30 bash "$native/run-own-suite.sh" "$mode" "$shell" "$out/$mode.tsv"
            done
            record test-driver timeout 60 bash "$out/baseline/test-driver.sh"
            record paired-driver timeout 60 bash "$own/test-driver.sh"
        else
            record test-driver timeout 60 bash "$own/test-driver.sh"
        fi
        record test-inherited-fds timeout 40 python3 "$own/test-inherited-fds.py" "$shell"
        python3 "$here/fds.py" "$shell" "$own" > "$out/fds.jsonl"
        ;;
    default|full|inherited)
        driver=$own/run-own-suite.sh
        flags=()
        case $action in
            default) driver=$native/run-own-suite.sh ;;
            full) flags=(--full) ;;
            inherited) flags=(--full-inherited-fds) ;;
        esac
        export BATS_OWN_SUITE_ARTIFACTS=$out/raw
        record driver timeout -k 15 37000 bash "$driver" "${flags[@]}" "$shell" "$out/ledger.tsv"
        python3 "$here/ledger.py" "$out"
        ;;
    *) exit 2 ;;
esac
