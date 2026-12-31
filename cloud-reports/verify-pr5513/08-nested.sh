trap 'printf "err=%s\n" "${BASH_TRAPSIG-unset}"' ERR
trap 'echo "outer=$BASH_TRAPSIG"; false; echo "resumed=$BASH_TRAPSIG"' USR1
kill -USR1 "$$"
printf 'after=%s\n' "${BASH_TRAPSIG-unset}"
