trap 'printf "<%s>\n" "$BASH_COMMAND"' DEBUG
((2)) >/dev/null
[[ ok ]] >/dev/null
