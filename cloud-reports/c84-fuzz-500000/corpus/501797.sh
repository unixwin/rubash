x='abBA'
r=x
a=(ba aaa 'x y')
cat <(printf '%s:' "${u-${u:-${!r}}}" ${x: 1:1} $((${#a[@]} + (${#a[*]}?3:${u:-1}))))
