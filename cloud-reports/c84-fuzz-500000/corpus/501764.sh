a=(ba aaa 'x y')
x='a/a.b'
cat <(cat <(printf '[%s]' $(printf '%s\n' "${v:-${a[*]}}" ${a[@]#*a}) ${x: -1:1} "${#a[@]}"))
