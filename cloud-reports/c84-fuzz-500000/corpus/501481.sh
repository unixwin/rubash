a=(ba aaa 'x y')
n=2
set -- 'a b' '' ba
x='a  B'
cat <(cat <(printf '%s:' a"$(printf '[%s]' "${a[@]: 1:$(((${u:-3}?n:n) % 3))}" "${@:1:2}" $((n * 2)))"R ${x//?/X}))
