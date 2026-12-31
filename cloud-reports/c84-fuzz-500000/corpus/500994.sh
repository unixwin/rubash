x='a:b:c'
a=(ba aaa 'x y')
s=$(printf '[%s]' "${x: 1:2}" ${#a[1]} "${a[$((${u:-3}))%3]}")
printf '%s\n' "${s//a/_}"
