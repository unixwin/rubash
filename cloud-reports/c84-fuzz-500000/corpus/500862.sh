set -- A 'ab c' a
a=(A 'b c' a)
printf '[%s]' "$(cat <(printf '%s:' "$@" "${a[@]/?/<&>}"))" "${a[@]^a}"
