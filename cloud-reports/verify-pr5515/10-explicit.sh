x=abc
trap 'printf "<%s>\n" "$BASH_COMMAND"' DEBUG
[[ -n $x && $x == a* && $x =~ ^ab ]]
