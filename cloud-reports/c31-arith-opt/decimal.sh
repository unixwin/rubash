#!/usr/bin/env bash
n=$1
sum=0
for (( i=0; i<n; i++ )); do
    (( sum += 45 + 175 + 4031 ))
done
printf '%s %s\n' "$i" "$sum"
