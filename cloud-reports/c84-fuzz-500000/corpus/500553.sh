n=2
x='a/a.b'
a=(ba aaa 'x y')
set -- 'a b' '' ba
cat <(printf '<%s>\n' "$(((n?${#x}:${#a[0]}) * 2))" "$*")
