trap 'printf "inside=%s\n" "$BASH_TRAPSIG"; /usr/bin/printenv BASH_TRAPSIG || echo private' USR2
kill -USR2 "$$"
printf 'after=%s\n' "${BASH_TRAPSIG-unset}"
