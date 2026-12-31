trap 'printf "child=<%s>\n" "$BASH_TRAPSIG"' CHLD
/bin/true
trap - CHLD
printf 'after=%s\n' "${BASH_TRAPSIG-unset}"
