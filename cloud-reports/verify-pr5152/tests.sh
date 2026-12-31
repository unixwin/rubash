#!/bin/sh
# Run these self-contained integration modules, including their #[path] children.
# $1 contains worktrees and release builds. $2 holds disposable logs and binaries.
set -eu
root=$(realpath "$1")
mkdir -p "$2"
logs=$(realpath "$2")
export LC_ALL=C
unset BASH_ENV ENV WINUXSH_ROOT
failed=0
run_file() {
    src=$1
    file=$2
    shift 2
    for variant in "$@"; do
        label="$src-on-$variant-$(basename "$file" .rs)"
        export CARGO_BIN_EXE_rubash="$root/$variant/target/release/rubash"
        test -x "$CARGO_BIN_EXE_rubash"
        rustc --edition=2021 --test "$root/$src/tests/$file" -o "$logs/$label"
        rc=0
        timeout -k 5s 120s "$logs/$label" --test-threads=1 --nocapture \
            >"$logs/$label.log" 2>&1 || rc=$?
        printf '%s (exit %s) ' "$label" "$rc"
        grep 'test result:' "$logs/$label.log" || tail -n 10 "$logs/$label.log"
        if [ "$rc" != 0 ] || grep -q 'skipped:' "$logs/$label.log"; then
            failed=1
        fi
    done
}

for file in compat_redir/redir_fast_lanes.rs \
            issues_4400_4599/issue4620_inline_external_sigpipe_write_error.rs \
            issues_5000_5199/issue5189_clean_native_env.rs; do
    run_file main "$file" main head
    run_file head "$file" main head base control
done
# Newer main has related fixes in both areas. Compare the same tests on all builds.
for file in compat_redir/redir_exec_parked_fd.rs \
            compat_expand/fuzz_declare_quoted_compound_status.rs \
            issues_4600_4799/issue4682_compound_indexed_subscript_ctlesc.rs; do
    run_file main "$file" main head base control
done
exit "$failed"
