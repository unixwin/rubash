x='a*b?'
a=('a b' '' aba)
s=$(printf '<%s>\n' "${x:-$(($(printf %s $(($(printf %s $((${u:-5})))))) & 3))}" d/*/a' '* "${a[*]^^[ab]}")
printf '%s\n' "${s//a/_}"
