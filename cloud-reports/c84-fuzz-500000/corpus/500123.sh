x='a:b:c'
a=(A 'b c' a)
cat < <(printf '[%s]' "${v:-$((${#x}))}" "${#a[0]}")
