a=('a b' '' aba)
g='a?'
x='abBA'
set -- "${a[@]: 1:1}" d/$g.* $((${#x} * 3))
printf '%s\n' "$#" "$@"
