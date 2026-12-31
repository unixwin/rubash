a=(A 'b c' a)
x='a b a'
r=x
printf '%s:' ${v:-${a[$((1 * 2))%3]}} "${!r}"
