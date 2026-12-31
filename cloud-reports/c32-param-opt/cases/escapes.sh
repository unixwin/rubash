#!/usr/bin/env bash
var='left\tcenter\nright\x21'
n=${1:-20000}
for ((i=0; i<n; i++)); do
    out="${var@E}"
done
printf '%s\n%s\n' "$i" "$out"
