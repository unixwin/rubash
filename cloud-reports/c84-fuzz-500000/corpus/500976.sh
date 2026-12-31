set -- A 'ab c' a
cat <(printf '%s\n' $((2 % 3)) "$@")
