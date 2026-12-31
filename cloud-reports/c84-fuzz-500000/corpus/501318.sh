n=5
a=(ba aaa 'x y')
cat <(printf '%s\n' ${v:-d/*/?$((n % 2 + 1)).txt} "${a[$((5 & 3))%3]}")
