x='a  B'
shopt -s dotglob
a=(ba aaa 'x y')
s=$(printf '[%s]' "${v:-$(printf '<%s>\n' d/a*$(($((1 & 3)) % 2 + 1)).txt "${x: 1:$((4 * 2))}" d/{a,b}**)}" "${a[1]: 1:$((${u:-2} * 2))}")
printf '%s\n' "${s//a/_}"
