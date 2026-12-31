#!/usr/bin/env bash
n=$1
sum=0
for (( i=0; i<n; i++ )); do
    sum=$(( sum + (i & 1 ? (i & 2 ? i+3 : i+1) : (i & 2 ? i+2 : i)) ))
done
printf '%s %s\n' "$i" "$sum"
