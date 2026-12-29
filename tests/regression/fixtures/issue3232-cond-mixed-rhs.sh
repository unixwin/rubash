#!/usr/bin/env bash
# GNU Bash 5.3.20 (9c465866), from the repository root, status 0:
#   f=issue3232-cond-mixed-rhs
#   env -i PATH=/usr/bin:/bin third_party/bash/bash tests/regression/fixtures/$f.sh \
#     >tests/regression/golden/$f.gnu.out 2>tests/regression/golden/$f.gnu.err
export LC_ALL=C
shopt -u extglob nocasematch
prefix='id* '
for pat in 'r?d' '@(red|blue)'; do
    [[ red == $pat ]]
    bare=$?
    [[ 'id* red' == "$prefix"$pat ]]
    mixed=$?
    [[ 'id* red' != "$prefix"$pat ]]
    printf '%s bare=%d mixed=%d inverse=%d\n' "$pat" "$bare" "$mixed" "$?"
done
