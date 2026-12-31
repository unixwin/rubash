#!/bin/sh
# Run in the checkout to inspect. Use a separate snapshot for private tests.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
snapshot=$(mktemp -d "${TMPDIR:-/tmp}/jobs5538.XXXXXXXX")
printf 'Measuring %s in %s\n' "$(git rev-parse HEAD)" "$snapshot"
git archive HEAD | tar -xf - -C "$snapshot"
cd "$snapshot"
cat "$here/internal.rs" >> src/executor/job_builtins/mod.rs
CARGO_PROFILE_TEST_DEBUG=0 timeout -k 10s 300s cargo test --locked --lib \
    --features alloc-counter verify5538:: -- --nocapture --test-threads=1
