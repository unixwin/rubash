set -- A 'ab c' a
a=(ba aaa 'x y')
x='a:b:c'
cat <(cat <(printf '%s\n' ${v:-$*} "${a[$(((${u:-1}?${u:-4}:${u:-5})))%3]}" ${x^^}))
