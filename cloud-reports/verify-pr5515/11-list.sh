trap 'printf "<%s>\n" "$BASH_COMMAND"' DEBUG
for x in a b; do echo "$x"; done
