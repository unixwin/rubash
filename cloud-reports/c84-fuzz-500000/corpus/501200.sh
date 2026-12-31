x='aba'
set -- 'a b' '' ba
a=('a b' '' aba)
n=3
printf '%s:' "${x/a/}" "$*" "${a[@]: 1:2}" $((${#x} + (n != 5)))
