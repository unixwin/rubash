set -- '' 'a*' 'x y'
g='z*'
a=(A 'b c' a)
cat < <(printf '<%s>\n' "${@:1:2}" d/$(printf %s "$g")* "${a[$((${#a[*]} + 1))%3]}")
