i=0
trap 'printf "<%s>\n" "$BASH_COMMAND"' DEBUG
for ((; i<1; )); do i=1; continue; done
