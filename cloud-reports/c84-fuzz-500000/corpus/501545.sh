a=(ba aaa 'x y')
x='aba'
r=x
for i in "${a[@]: -1:$(($(printf %s $((0 * 2))) & 3))}" "${a[1]@U}" ${!r}; do printf '<%s>\n' "$i"; done
