start=0 stop=1 step=1
trap 'printf "<%s>\n" "$BASH_COMMAND"' DEBUG
for ((i=$start; i<$stop; i+=$step)); do :; done
