x='a:b:c'
a=('a b' '' aba)
set -- 'a b' '' ba
r=x
n=2
cat <(printf '[%s]' ${x^a} "${a[*]%a*}" $((${#@} * (${u:-1} | 4)))) <(printf '[%s]' "${!r}" ${2:-x} "${a[$((n & 3))%3]}")
