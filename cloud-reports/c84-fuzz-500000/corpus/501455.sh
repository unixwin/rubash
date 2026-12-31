a=(ba aaa 'x y')
n=2
cat < <(printf '%s:' $((${#a[0]})) $((n % 3)))
