#!/usr/bin/env bash
n=$1
left=0
right=0
sum=0
for (( i=0; i<n; i++ )); do
    (( sum += 3 * ++left + right++ ))
done
printf '%s %s %s %s\n' "$i" "$left" "$right" "$sum"
