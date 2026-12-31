#!/usr/bin/env bash
# Run in a clean, detached rubash worktree. Fetch pull/5484/head first.
set -euo pipefail
unset BASH_ENV WINUXSH_ROOT TMPDIR
export CARGO_TERM_COLOR=never
pr=b5606b0c8cbf4c0f5342e6170fb4b82fef5faef7
base=305f14c0d43e6380fdd6825da6b3515f0367f0a2
revision=$(git rev-parse HEAD)
[[ $revision == "$base" || $revision == "$pr" ]] || exit 2
out=target/issue-suites/results/5484
mkdir -p "$out"
echo "$revision" > "$out/revision"
targets=()
for bin in issues_0001_0399 issues_1000_1299 issues_1500_1699 issues_2000_2299 issues_2700_2799 compat_expand; do
    targets+=(--test "$bin")
done

pins() {
    git show "$1:scripts/ci-pin-exclusions.txt" | awk 'NF && !/^#/ {print $1}' | LC_ALL=C sort
}
export LC_ALL=C.UTF-8
pins "$base" > "$out/base.pins"
pins "$pr" > "$out/pr.pins"
LC_ALL=C comm -23 "$out/base.pins" "$out/pr.pins" > "$out/restored"
grep -E '::issue(1639_|1825_|2624_)' "$out/restored" > "$out/pty"
cat > "$out/neighbors" <<'END'
issues_0001_0399::issue385_case_pipeline_stage_regressions
issues_1000_1299::issue705_dashdash_separator
issues_2000_2299::issue2240_function_input_redirect_cwd_regressions
issues_2700_2799::issue2749_arith_for_attribution_regressions
END
run_tests() {
    local name=$1 modules=${2-} filter='' bin module rc=0
    local args=()
    if [[ -n $modules ]]; then
        while IFS= read -r key; do
            bin=${key%%::*}
            module=${key#*::}
            filter+="${filter:+ | }(binary_id(=rubash::${bin}) & test(/^${module}::/))"
        done < "$out/$modules"
        args=(-E "$filter")
    fi
    cargo nextest run --locked --profile ci --no-fail-fast --test-threads 8 --retries 0 \
        --status-level pass --final-status-level none --failure-output immediate \
        "${targets[@]}" "${args[@]}" >"$out/$name.log" 2>&1 || rc=$?
    echo "$rc" > "$out/$name.rc"
    echo "$name (exit $rc)"
    tail -2 "$out/$name.log"
    # Failed tests are data. A build/runner error is not a completed sample.
    [[ $rc == 0 || $rc == 100 ]] && grep -q 'Summary ' "$out/$name.log" || exit 1
}

cargo build --locked
bash scripts/test-pin-exclusions.sh
bash scripts/ci-run-pin-stems.sh --validate > "$out/validate"
tail -1 "$out/validate"
cargo nextest list --locked --profile ci --message-format json "${targets[@]}" > "$out/six.json"
run_tests scoped restored
run_tests adjacent neighbors
run_tests full
for i in 1 2 3 4 5; do run_tests "pty-$i" pty; done
bash scripts/ci-run-pin-stems.sh --list --locked --message-format json > "$out/census.txt"
