set -- '' 'a*' 'x y'
a=(ba aaa 'x y')
n=5
cat <(printf '%s:' ${v:-$@} ${a[$((n & 3))%3]})
