#!/usr/bin/env bash
# Capture a mixed builtin/external pipeline in a command substitution.
# PERF: runs=9 timeout=30
set -- skip {1..10000}
shift
for ((i=0; i<200; i++)); do
  v=$(printf '%s\n' "$i" | /bin/cat)
  printf '%s:%s\n' "$?" "$v"
done
printf '%s:%s:%s\n' "$#" "$1" "${!#}"
