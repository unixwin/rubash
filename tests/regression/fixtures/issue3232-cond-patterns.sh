#!/usr/bin/env bash
# GNU Bash 5.3.20 (9c465866), from the repository root, status 0:
#   f=issue3232-cond-patterns
#   env -i PATH=/usr/bin:/bin third_party/bash/bash tests/regression/fixtures/$f.sh \
#     >tests/regression/golden/$f.gnu.out 2>tests/regression/golden/$f.gnu.err
export LC_ALL=C
set -f
shopt -u extglob nocasematch

# Reuse each condition as the pattern changes. The subject ends in a
# single non-UTF-8 byte, so one trailing '?' suffices in the C locale.
word=$'Ab42\377'
for mode in -u -s -u; do
    shopt "$mode" nocasematch
    for pat in 'Ab42?' 'ab[0-9][0-9]?' '@(ab|cd)+([0-9])?' \
               '?(Ab)42?' '*(ab)42?' '!(Ab)42?' '!(zz)42?' \
               'Ab42??' $'Ab42\377'; do
        [[ $word == $pat ]]
        match=$?
        [[ $word != $pat ]]
        inverse=$?
        [[ $word = "$pat" ]]
        printf '%s %q match=%d inverse=%d literal=%d\n' "$mode" "$pat" "$match" "$inverse" "$?"
    done
done
# Matching inside [[ ]] must leave the caller's extglob setting alone.
shopt -q extglob
printf 'extglob=%d\n' "$?"
