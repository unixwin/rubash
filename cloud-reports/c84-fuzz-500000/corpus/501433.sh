a=(ba aaa 'x y')
shopt -s dotglob
g='a?'
x='Az ab'
n=3
b=("$(printf '[%s]' "${a[1]^^}" d/$(printf %s "$g").?xt ${x%a*})" "${a[@]/#?/<&>}" "${a[$((n))%3]}")
(( ${#b[@]} > $(((n - n) & 3)) ))
