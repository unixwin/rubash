a=(ba aaa 'x y')
x='a*b?'
r=x
set -- '' 'a*' 'x y'
cat <(printf '[%s]' "$(cat <(cat <(printf '%s\n' $(($(($((${#a[*]} & 3)) * 2)) + 1)) "${!r}")))" "${x^a}" ${#@})
