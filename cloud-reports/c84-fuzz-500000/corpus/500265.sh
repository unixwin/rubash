a=(ba aaa 'x y')
shopt -s nullglob
printf '%s:' "${w:=$((2 * 2))}" "${a[$(((4 < ${u:-4}) % 3))%3]}" d/z? >&2
