set -u
trap 'printf "err=%s\n" "$BASH_TRAPSIG"' ERR
false
printf 'after=%s\n' "${BASH_TRAPSIG-unset}"
