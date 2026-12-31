trap 'printf "exit=<%s> sub=<%s> status=%s\n" "$BASH_TRAPSIG" "$(printf %s "$BASH_TRAPSIG")" "$?"' EXIT
exit 23
