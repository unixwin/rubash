trap 'printf "<%s>\n" "$BASH_COMMAND"' DEBUG
for ((;;)); do break; done
