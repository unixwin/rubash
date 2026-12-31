set -a
trap 'declare -p BASH_TRAPSIG; /usr/bin/printenv BASH_TRAPSIG || echo private' USR2
kill -USR2 "$$"
set +a
printf 'after=%s\n' "${BASH_TRAPSIG-unset}"
