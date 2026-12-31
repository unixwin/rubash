a=(ba aaa 'x y')
n=2
x='a/a.b'
cat < <(printf '%s\n' "${v:-${a[$((n))%3]}}" ${a[1],,} ${x//a/<&>})
