a=(ba aaa 'x y')
set -- A 'ab c' a
n=1
printf '%s\n' "$(printf '%s\n' "${a[*]/?/<&>}" "$@")" "$((n))" ${#@}
