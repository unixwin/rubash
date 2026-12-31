trap 'printf "entry=%s\n" "$BASH_TRAPSIG"; BASH_TRAPSIG=changed; echo "write=$BASH_TRAPSIG"' USR2
kill -USR2 "$$"
kill -USR2 "$$"
printf 'after=%s\n' "${BASH_TRAPSIG-unset}"
