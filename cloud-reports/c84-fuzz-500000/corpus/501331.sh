x='Az ab'
n=2
a=(ba aaa 'x y')
cat <(printf '%s:' "${x#a*}" ${x} $((${#x} + (n > ${#a[0]})))) <(printf '%s:' "$((${u:-2} + 1))" "$((${#a[1]}))")
