x='abBA'
a=(ba aaa 'x y')
p='a?'
n=2
set -- '' 'a*' 'x y'
printf '%s:' "${x:-${a[1]/%$p/${n:-Z}}}" $((((1 < 1) | (1?n:${#@})) % 3)) > >(cat)
