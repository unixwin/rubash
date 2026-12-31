trap 'printf "debug=<%s>\n" "$BASH_TRAPSIG"' DEBUG
:
trap - DEBUG
printf 'after=%s\n' "${BASH_TRAPSIG-unset}"
