BASH_TRAPSIG=(saved sibling)
trap 'printf "second=%s\n" "${BASH_TRAPSIG[1]-missing}"; BASH_TRAPSIG[1]=updated' ERR
false
printf 'after=%s,%s\n' "${BASH_TRAPSIG[0]}" "${BASH_TRAPSIG[1]}"
