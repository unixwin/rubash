x='a:b:c'
a=(ba aaa 'x y')
p='a'
set -- a bb aba
cat <(cat <(printf '%s:' "${v:-pre"${x,,}":$#}" ${#a[0]} "${a[1]/$p/${n:-Z}}" $((${#a[1]} - (5 > ${#@})))))
