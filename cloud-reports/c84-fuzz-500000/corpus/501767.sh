x='a:b:c'
n=3
a=(ba aaa 'x y')
b=(a$(cat <(printf '[%s]' ${x} $(((${u:-3} + (1 | n)) % 3))))_ ${a[*]^^})
printf '%s\n' "${#b[@]}" "${b[@]}"
