readonly BASH_TRAPSIG=fixed
trap 'printf "inside=%s\n" "$BASH_TRAPSIG"' ERR
false
printf 'after=%s\n' "$BASH_TRAPSIG"
