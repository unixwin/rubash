#!/usr/bin/env bash
tag=dev
var='[\n${tag}]> '
n=${1:-20000}
for ((i=0; i<n; i++)); do
    out="${var@P}"
done
printf '%s\n%s\n' "$i" "$out"
