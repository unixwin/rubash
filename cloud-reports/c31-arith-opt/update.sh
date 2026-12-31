#!/usr/bin/env bash
n=$1
a=(2 3 5 7 11 13 17 19)
for (( i=0; i<n; i++ )); do
    (( a[i & 7] += i + 1 ))
done
printf '%s %s\n' "$i" "${a[*]}"
