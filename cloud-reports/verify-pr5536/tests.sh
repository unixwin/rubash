#!/usr/bin/env bash
# Run in each clean rubash checkout with Cargo on PATH. Use the same selectors on both.
set -eu
export TZ=UTC LC_ALL=C CARGO_TERM_COLOR=never
unset BASH_ENV WINUXSH_ROOT HISTFILE HISTTIMEFORMAT HISTCONTROL HISTIGNORE HISTSIZE
git rev-parse HEAD
targets=(--test cli_tests --test compat_builtins --test regression
         --test issues_1000_1299 --test issues_1500_1699 --test issues_2000_2299
         --test issues_2700_2799 --test issues_3000_3199 --test issues_4200_4299)
# Keep build time out of the execution limits on a cold checkout.
cargo test --locked --no-run --lib "${targets[@]}"
status=0
timeout 120s cargo test --locked --lib history || status=$?
timeout 180s cargo test --locked --no-fail-fast "${targets[@]}" \
    -- history histtimeformat histsize histignore histcontrol || status=$?
exit "$status"
