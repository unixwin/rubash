a=(ba aaa 'x y')
p='[aB]'
n=5
set -- 'a b' '' ba
s=$(printf '%s:' ${a[$((5 & 3))%3]} "${a[*]/$p/X}" "$((((5 > n) == (n?5:${#@}))))")
printf '%s\n' "${s//a/_}"
