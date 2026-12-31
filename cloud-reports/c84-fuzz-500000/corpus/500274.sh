n=5
a=(ba aaa 'x y')
cat <(cat <(printf '%s:' "${v:-$(($(printf %s $((${u:-1}))) * 2))}" $((n & 3)) "${a[@]/%[ab]/}"))
