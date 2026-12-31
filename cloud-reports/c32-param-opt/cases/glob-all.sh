#!/usr/bin/env bash
var='aBcd12-xY:foo34-zZ:Aa56-pQ:foo78-rS:foo90-tU:end02-vW'
n=${1:-20000}
for ((i=0; i<n; i++)); do
    out="${var//foo??/X}"
done
printf '%s\n%s\n' "$i" "$out"
