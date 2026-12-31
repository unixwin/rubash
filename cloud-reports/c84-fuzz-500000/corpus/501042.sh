x='a:b:c'
r=x
a=('a b' '' aba)
cat <(printf '%s:' "${!r}" d/[ab]$(((${#a[0]} | 0) % 2 + 1)).?xt)
