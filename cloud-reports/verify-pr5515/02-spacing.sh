n=2
trap 'printf "<%s>\n" "$BASH_COMMAND"' DEBUG
((   $n  +  1 ))
