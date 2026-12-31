f() { printf 'fn=%s\n' "$BASH_TRAPSIG"; }
trap 'printf "name=%s %s\n" "$(kill -l "$BASH_TRAPSIG")" "$(f)"; f | /bin/cat' USR1
kill -USR1 "$$"
printf 'after=%s\n' "${BASH_TRAPSIG-unset}"
