#!/bin/sh
# Supplement Cargo's full runs with the same shell-spawning tests pointed
# at each release binary. The generated driver contains only module imports.
set -eu
work=$(cd "$1" && pwd)
out=$(mktemp -d "$work/recheck.XXXXXX")
libc=$(find "$work/main-tests/target/debug" -name 'liblibc-*.rlib' -print -quit)
test -n "$libc"
for source in \
    issues_4300_4399/issue4332_foreground_wait_quantum_regressions \
    issues_4600_4799/issue4682_compound_indexed_subscript_ctlesc \
    issues_4800_4999/issue4894_read_t0_pipe_eof_ready \
    issues_5000_5199/issue5080_external_pipeline_stage_stream \
    issues_5000_5199/issue5558_compound_stage_builtin_dead_pipe \
    issues_5000_5199/read_input_redirect_single_open
do
    file="$work/head/tests/$source.rs"
    if test "$source" != issues_5000_5199/read_input_redirect_single_open; then
        cmp "$file" "$work/main/tests/$source.rs"
        cmp "$file" "$work/base/tests/$source.rs"
    fi
    printf '#[path = "%s"] mod %s;\n' "$file" "${source##*/}"
done > "$out/driver.rs"

echo "Logs in $out"
for rev in main base head; do
    bin="$work/$rev/target/release/rubash"
    test -x "$bin"
    CARGO_BIN_EXE_rubash="$bin" rustc --edition 2021 --test "$out/driver.rs" \
        --extern libc="$libc" -o "$out/$rev"
    rc=0
    (cd "$work/$rev" && env -i PATH=/usr/bin:/bin HOME="$out" LC_ALL=C \
        timeout 300 "$out/$rev" --test-threads=1) > "$out/$rev.log" 2>&1 || rc=$?
    echo "$rev (status $rc)"
    grep -E ' \.\.\. FAILED|^test result:' "$out/$rev.log"
    grep -q '^test result:' "$out/$rev.log" || exit 1
done
