#!/usr/bin/env bash
# Exercise the actual census parser without compiling the workspace.
set -euo pipefail
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
mkdir "$root/scripts" "$root/tests"
cp "$(dirname "$0")/ci-run-pin-stems.sh" "$root/scripts/"
echo 'mod example;' > "$root/tests/group.rs"
touch "$root/tests/other.rs"

check_entry() {
  local status=0
  printf '%s\n' "$2" > "$root/scripts/ci-pin-exclusions.txt"
  bash "$root/scripts/ci-run-pin-stems.sh" --validate > "$root/log" 2>&1 || status=$?
  if [[ $status != "$1" ]]; then
    cat "$root/log" >&2
    echo "expected status $1 for $2, got $status" >&2
    exit 1
  fi
}

check_entry 0 'group::example PRODUCT: #123 repro'
check_entry 0 'group TIMING: (rubash#456)'
check_entry 0 'group ELSEWHERE: platform job'
check_entry 0 'group PRODUCT: unixwin/rubash#4203'
check_entry 0 'group PRODUCT: #123/#456'
check_entry 2 'group PRODUCT: owner/#123'
check_entry 2 'group PRODUCT: #0'
check_entry 2 'group PRODUCT: #123oops'
check_entry 2 'group PRODUCT: #[test]'
check_entry 2 'group ELSEWHERE: '
check_entry 2 'group'
check_entry 2 'group::missing PRODUCT: #123'
check_entry 2 'missing PRODUCT: #123'
