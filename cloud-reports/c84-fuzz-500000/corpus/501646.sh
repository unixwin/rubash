a=(A 'b c' a)
set -- A 'ab c' a
set -- $((${#a[@]} % 3)) "$@"
printf '%s\n' "$#" "$@"
