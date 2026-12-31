target=before
declare -n BASH_TRAPSIG=target
trap 'printf "inside=%s target=%s\n" "$BASH_TRAPSIG" "$target"' ERR
false
printf 'after=%s target=%s\n' "$BASH_TRAPSIG" "$target"
