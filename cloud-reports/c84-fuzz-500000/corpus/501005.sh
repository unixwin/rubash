x='a b a'
a=(ba aaa 'x y')
s=$(printf '%s:' "${x:-${a[*]/#a/X}}" $(($((${u:-$((${#a[*]} & 3))})) * 2)) "${a[*]//a/X}")
printf '%s\n' "${s//a/_}"
