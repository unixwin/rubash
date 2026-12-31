x=ok
trap 'printf "<%s>\n" "$BASH_COMMAND"' DEBUG
[[ ( $x && ! y ) || z ]]
