a=('a b' '' aba)
n=1
printf '%s:' "${a[1]}" "$((n * 2))" > >(cat)
