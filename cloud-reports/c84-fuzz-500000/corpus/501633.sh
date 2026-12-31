n=1
a=('a b' '' aba)
shopt -s nullglob
printf '%s\n' "$(((n + (${#a[*]}?${u:-1}:n)) * 2))" "${a[$(((5 - 0) % 3))%3]}" d/[ab]$(((${u:-3}?3:n) % 2 + 1)).?xt
