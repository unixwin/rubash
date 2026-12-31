a=(ba aaa 'x y')
set -- 'a b' '' ba
x='Az ab'
printf '<%s>\n' ${a[$((${#@} & 3))%3]} ${x: 1:2} ${x: 1:$((${u:-$((${#a[*]} % 3))} & 3))} > >(cat)
