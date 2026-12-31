x='a/a.b'
a=(ba aaa 'x y')
n=5
cat <(printf '[%s]' ${v:-${x//a/$((3 & 3))}} ${a[1]/a/X} $(($(($((n & 3)) * 2)) & 3)))
