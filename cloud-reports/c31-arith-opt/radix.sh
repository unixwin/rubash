#!/usr/bin/env bash
n=$1
sum=0
for (( i=0; i<n; i++ )); do
    (( sum += 2#101101 + 16#af + 64#@_ ))
done
printf '%s %s\n' "$i" "$sum"
