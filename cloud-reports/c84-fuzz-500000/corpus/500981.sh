x='Az ab'
a=(ba aaa 'x y')
r=x
cat <(cat <(printf '%s\n' "$(printf '%s\n' $(printf '<%s>\n' ${v:-${x/#[ab]/}} "${a[*]#*a}") ${a[1]//?/} ${!r})" ${x/%a/} ${#a[0]}))
