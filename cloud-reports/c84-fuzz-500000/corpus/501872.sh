shopt -s nullglob
g='*'
x='abBA'
a=('a b' '' aba)
printf '%s:' d/$g.* "${x#a*}" ${a[*]##[aA]?} $((${#x} - ${#a[*]}))
