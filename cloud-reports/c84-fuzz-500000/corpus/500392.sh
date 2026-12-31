x='abBA'
set -- 'a b' '' ba
a=(A 'b c' a)
printf '%s:' ${x: -1:1} ${#@} $((${#a[0]} - ${u:-$((${#a[1]} & 3))}))
