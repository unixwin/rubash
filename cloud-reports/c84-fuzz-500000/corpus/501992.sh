x='abBA'
shopt -s nullglob
g='a*'
a=('a b' '' aba)
printf '<%s>\n' "${v:-$(printf '%s:' ${x@U} d/$g.?xt)}" d/z?.* "${a[@]^^}"
