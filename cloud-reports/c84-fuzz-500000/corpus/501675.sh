shopt -s nullglob
n=2
a=(ba aaa 'x y')
set -- A 'ab c' a
set -- d/[ab]$(((n?3:${#a[0]}) % 2 + 1)).txt $(((5 - 0) * 2)) "${@: -2}"
printf '%s\n' "$#" "$@"
