a=(ba aaa 'x y')
x='a  B'
r=x
set -- "${v:-${a[@]##a*}}" "${!r}" ${#a[@]} $((${#a[1]} + 4))
printf '%s\n' "$#" "$@"
