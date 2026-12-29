#!/usr/bin/env bash
# Isolate builtin pipeline snapshots without an external process.
# PERF: runs=9 timeout=30
set -- skip {1..10000}
shift
for ((i=0; i<200; i++)); do
  printf '%s\n' "$i" | read -r v
  printf '%s:%s\n' "$?" "$i"
done
printf '%s:%s:%s\n' "$#" "$1" "${!#}"
