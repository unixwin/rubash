x='a b a'
a=(ba aaa 'x y')
cat <(printf '%s:' "${v:-${x: 1:$((5 * 2))}}" "${a[$((${u:-1} * 2))%3]}")
