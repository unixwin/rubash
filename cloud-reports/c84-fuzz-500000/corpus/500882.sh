a=(A 'b c' a)
x='aba'
r=x
cat <(printf '%s\n' $(cat <(printf '[%s]' $((${#a[1]} & 3)) "${x/#?/X}" ${!r})) "${a[$(((1 > ${u:-3}) % 3))%3]}")
