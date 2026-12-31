#!/bin/sh
# Run from a clean worktree of either revision, with cargo on PATH.
set -eu
export CARGO_TARGET_DIR="$PWD/target/test-build" CARGO_BUILD_JOBS=2
logs=target/issue-suites/results
mkdir -p "$logs"
rc=0
run_suite() {
    name="$1"
    shift
    if timeout 1500 cargo test --frozen --no-fail-fast "$@" >"$logs/$name.log" 2>&1; then
        grep -E 'Running |test result:' "$logs/$name.log"
    else
        rc=1
        tail -n 60 "$logs/$name.log"
    fi
}
run_suite lib --lib shopt
run_suite inline --lib builtins::shopt::support::tests::
run_suite integration --test compat_builtins --test audit_regressions \
    --test issues_1000_1299 --test issues_2700_2799 --test issues_3000_3199 \
    -- set_shopt_option_state_regressions:: audit_b4_shopt_regressions:: \
    issue1487_shopt_o_list_regressions:: issue2634_extdebug_bash_argc_sticky:: \
    issue3909_startup_extdebug_bash_argc::
exit "$rc"
