a=(A 'b c' a)
x='a  B'
n=1
cat <(cat <(printf '<%s>\n' ${u:-${a[$(((0 > 1) * 2))%3]}} ${x} "$((n))"))
