set -o pipefail
cat <(exit 12) | tr s S
printf 'pipe=%s list=%s\n' "$?" "${PIPESTATUS[*]}"
