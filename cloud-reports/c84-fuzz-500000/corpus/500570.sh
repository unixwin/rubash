n=3
set -- '' 'a*' 'x y'
shopt -s globstar
a=('' 'a*' 'a:a')
shopt -s dotglob
g='a*'
printf '%s:' "$(printf '%s:' "$(($(printf %s $((n % 3))) * 2))" "${2:-x}" d/**/?$((3 % 2 + 1)))" "${a[1]/#a/<&>}" d/*/$(printf %s "$g")
