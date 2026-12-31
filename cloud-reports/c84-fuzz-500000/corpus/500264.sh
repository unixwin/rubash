x='Az ab'
r=x
a=(A 'b c' a)
n=3
cat <(cat <(printf '%s:' "${x}" "${!r}" "${a[$(((${#x} ^ n) & 3))%3]}"))
