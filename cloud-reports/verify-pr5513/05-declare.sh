trap 'declare -p BASH_TRAPSIG' USR1
kill -USR1 "$$"
printf 'after=%s\n' "${BASH_TRAPSIG-unset}"
