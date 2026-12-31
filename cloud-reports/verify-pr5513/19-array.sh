BASH_TRAPSIG=(saved other)
trap 'printf "inside=%s,%s\n" "${BASH_TRAPSIG[0]}" "${BASH_TRAPSIG[1]}"' USR2
kill -USR2 "$$"
printf 'after=%s,%s\n' "${BASH_TRAPSIG[0]}" "${BASH_TRAPSIG[1]}"
