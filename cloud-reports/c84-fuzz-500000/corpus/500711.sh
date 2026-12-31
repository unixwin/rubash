a=(ba aaa 'x y')
x='a*b?'
r=x
n=3
cat <(printf '%s:' ${#a[0]} "${a[*]^^[ab]}" "${!r}" $((${#a[*]} - ${u:-$((n))})))
