trap 'printf "err=<%s> status=%s\n" "$BASH_TRAPSIG" "$?" >&2' ERR
false
printf 'after=%s status=%s\n' "${BASH_TRAPSIG-unset}" "$?"
