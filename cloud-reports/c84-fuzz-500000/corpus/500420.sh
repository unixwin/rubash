a=('a b' '' aba)
shopt -s nocaseglob
n=5
cat <(cat <(printf '%s:' "${a[$(($((4 + 1)) % 3))%3]}" d/*/?$(((${#a[*]} > n) % 2 + 1)).?xt d/a*$(((0 & n) % 2 + 1))))
