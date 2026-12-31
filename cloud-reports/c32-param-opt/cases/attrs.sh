#!/usr/bin/env bash
declare -i var=42
n=${1:-20000}
for ((i=0; i<n; i++)); do
    out="${var@a}"
done
printf '%s\n%s\n' "$i" "$out"
