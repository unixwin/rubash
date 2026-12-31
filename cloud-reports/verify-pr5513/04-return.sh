set -T
trap 'printf "return=<%s>\n" "$BASH_TRAPSIG"' RETURN
f() { return 7; }
f
printf 'after=%s status=%s\n' "${BASH_TRAPSIG-unset}" "$?"
