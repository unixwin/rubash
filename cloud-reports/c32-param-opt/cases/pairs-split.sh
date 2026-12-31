#!/usr/bin/env bash
name=([0]=red [2]='dark blue' [3]=gold [5]=white [9]=green [12]=tan [17]=gray [21]=rust)
n=${1:-20000}
for ((i=0; i<n; i++)); do
    out="${name[@]@k}"
done
printf '%s\n%s\n' "$i" "$out"
