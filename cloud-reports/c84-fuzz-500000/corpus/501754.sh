a=(ba aaa 'x y')
n=3
x='aba'
printf '%s:' "$(cat <(printf '%s:' "${a[*]/%[ab]/}" "$((${u:-$(($(printf %s $((n * 2))) + 1))} % 3))"))" $((((n?${#x}:n) > ${#a[*]}) + 1))
