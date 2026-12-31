BASH_TRAPSIG=zz
trap 'printf "inside=%s\n" "$BASH_TRAPSIG"' USR1
kill -USR1 "$$"
printf 'after=%s\n' "$BASH_TRAPSIG"
