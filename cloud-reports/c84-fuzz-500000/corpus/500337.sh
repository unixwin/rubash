a=(ba aaa 'x y')
x='a  B'
printf '[%s]' "${a[$(((${u:-2} - 1) * 2))%3]}" ${x/#[ab]/<&>} > >(cat)
