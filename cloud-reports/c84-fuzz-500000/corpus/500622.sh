set -- '' 'a*' 'x y'
a=('a b' '' aba)
x='a  B'
p='?'
printf '%s:' "$((${#@}))" "${#a[1]}" ${x/#$p/}
