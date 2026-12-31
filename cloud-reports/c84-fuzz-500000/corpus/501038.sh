set -- '' 'a*' 'x y'
a=(A 'b c' a)
n=1
shopt -s globstar
g='a*'
printf '%s\n' "${2:-x}" "${a[@]: -1:$(($(printf %s $((n))) * 2))}" d/**/$g
