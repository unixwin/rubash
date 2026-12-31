x='abBA'
set -- '' 'a*' 'x y'
a=('a b' '' aba)
shopt -s globstar
g='?'
for i in "${x:+$@}" "${a[1]##[aA]?}" d/**/$g* $((${#x} + ${#a[@]})); do printf '<%s>\n' "$i"; done
