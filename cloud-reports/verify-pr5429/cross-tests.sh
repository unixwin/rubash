#!/bin/sh
# Run the exact same Rust tests against each release binary without changing a checkout.
# Usage: sh cross-tests.sh MAIN_WORKTREE PARENT_WORKTREE PR_WORKTREE
set -eu
test "$#" = 3
main=$(realpath "$1")
head=$(realpath "$3")
failed=0
for tree in "$@"; do
    tree=$(realpath "$tree")
    export CARGO_BIN_EXE_rubash="$tree/target/release/rubash"
    test -x "$CARGO_BIN_EXE_rubash"
    out="$tree/target/issue-suites/results/verify-pr5429"
    mkdir -p "$out"
    for test in "$head/tests/compat_redir/redir_fast_lanes.rs" \
                "$main/tests/compat_redir/redir_exec_parked_fd.rs"; do
        name=$(basename "$test" .rs)
        printf '\n%s %s\n' "$(git -C "$tree" rev-parse HEAD)" "$test"
        rustc --edition=2021 --test "$test" -o "$out/$name"
        timeout 180s "$out/$name" --test-threads=1 --nocapture || failed=1
    done
done
exit "$failed"
