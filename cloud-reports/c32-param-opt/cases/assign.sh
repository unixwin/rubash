#!/usr/bin/env bash
var="we're testing * and ? with spaces"
n=${1:-20000}
for ((i=0; i<n; i++)); do
    out="${var@A}"
done
printf '%s\n%s\n' "$i" "$out"
