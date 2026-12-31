n=3
trap 'printf "<%s>\n" "$BASH_COMMAND"' DEBUG
echo "$((n+2))"
