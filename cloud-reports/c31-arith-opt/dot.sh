#!/usr/bin/env bash
n=$1
a=(2 3 5 7 11 13 17 19)
b=(1 4 9 16 25 36 49 64)
sum=0
for (( i=0; i<n; i++ )); do
    (( sum += a[i & 7] * b[i & 7] ))
done
printf '%s %s\n' "$i" "$sum"
