set -- 'a b' '' ba
a=(ba aaa 'x y')
n=2
printf '%s:' "${@//a/B}" ${a[$((n + 1))%3]}
