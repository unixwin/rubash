trap 'printf "<%s>\n" "$BASH_COMMAND"' DEBUG
[[ "&&" && "two words" ]]
