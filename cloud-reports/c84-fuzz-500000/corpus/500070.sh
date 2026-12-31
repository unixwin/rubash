set -- '' 'a*' 'x y'
a=(A 'b c' a)
set -- ${@: -2} "$((${#a[1]} + 1))"
printf '%s\n' "$#" "$@"
