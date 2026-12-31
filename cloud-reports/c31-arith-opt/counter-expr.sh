#!/usr/bin/env bash
n=$1
i=0
while (( i < n + 0 )); do
    (( i++ ))
done
printf '%s\n' "$i"
