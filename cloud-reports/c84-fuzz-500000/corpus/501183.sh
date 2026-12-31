x='a b a'
a=(A 'b c' a)
p='?b*'
cat <(printf '%s\n' L"${u-$(printf '%s\n' "${x##[aA]?}" ${a[$((${u:-1} * 2))%3]} "$((${u:-2} * 2))")}"R d/*/[ab]?.?xt) <(printf '<%s>\n' "${#a[1]}" ${x/$p/${n:-Z}})
