trap 'printf "<%s>\n" "$BASH_COMMAND"' DEBUG
for (( i=0 ; i<1 ; i++ )); do :; done
