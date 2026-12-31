x='a/a.b'
r=x
a=(ba aaa 'x y')
cat <(printf '%s\n' ${!r} "$((${#a[0]} + 1))" "${a[@]%a*}")
