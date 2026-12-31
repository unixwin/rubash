x='abBA'
g='a*'
a=('a b' '' aba)
printf '%s\n' "${x^a}" d/$g ${a[*]##a*} $((${#x} + ${u:-4})) > >(cat)
