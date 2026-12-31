x='Az ab'
r=x
a=(ba aaa 'x y')
printf '<%s>\n' ${!r} "${a[*]^^}" $((${#a[0]} * ${#a[@]}))
