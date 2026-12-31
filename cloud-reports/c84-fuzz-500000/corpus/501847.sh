x='a/a.b'
a=(ba aaa 'x y')
set -- 'a b' '' ba
cat <(printf '%s:' ${#x} "${a[@]%%*a}" $((${#a[*]} * (${#@} == ${u:-3}))))
