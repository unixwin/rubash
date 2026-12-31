a=('a b' '' aba)
x='aba'
set -- "${a[@]}" ${a[1]@Q} "${x: $((3 % 3)):2}"
printf '%s\n' "$#" "$@"
