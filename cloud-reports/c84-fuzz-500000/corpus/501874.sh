x='abBA'
r=x
set -- 'a b' '' ba
a=(ba aaa 'x y')
cat <(printf '%s\n' ${!r} "${@//a/B}" ${!r} $((${#a[@]} * $((${u:-5} + 1)))))
