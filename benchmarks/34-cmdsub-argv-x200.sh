#!/usr/bin/env bash
# Measure a function substitution with a large, shifted caller argument list.
# PERF: runs=9 timeout=30
set -- skip {1..10000}
shift
f() { printf '%s' "$1"; }
for ((i=0; i<200; i++)); do
  v=$(f "$i")
  printf '%s:%s\n' "$?" "$v"
done
printf '%s:%s:%s\n' "$#" "$1" "${!#}"
