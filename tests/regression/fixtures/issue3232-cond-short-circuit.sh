#!/usr/bin/env bash
# GNU Bash 5.3.20 (9c465866), from the repository root, status 1:
#   f=issue3232-cond-short-circuit
#   env -i PATH=/usr/bin:/bin third_party/bash/bash tests/regression/fixtures/$f.sh \
#     >tests/regression/golden/$f.gnu.out 2>tests/regression/golden/$f.gnu.err
export LC_ALL=C
shopt -u extglob
# Stderr records which pattern expansions actually ran, even when a
# redundant evaluation would leave the boolean result unchanged.
pattern() {
    printf '%s %s\n' "$word" "$1" >&2
    printf '%s' "$2"
}
for word in red7 redX blue7 green; do
    [[ $word == red* && $word == $(pattern digits 'red+([0-9])') ||
       $word == $(pattern fallback '@(blue|cyan)?([0-9])') ]]
    printf '%s=%d\n' "$word" "$?"
done
# Force the grouping opposite to the usual && / || precedence and expose
# the failed conditional as the script status.
[[ ( $word == green || $word == $(pattern skipped '*') ) && ! $word == @(green|blue) ]]
