x='aba'
a=(ba aaa 'x y')
cat <(cat <(printf '[%s]' L${x: 1:2}:$# "${a[$(((0 < 2) + 1))%3]}"))
