set -- a bb aba
a=(ba aaa 'x y')
shopt -s dotglob
g='a?'
printf '<%s>\n' "${w:=a"$((((${#@} | ${#a[1]}) < $(printf %s $((${u:-4} + 1)))) & 3))":$#}" d/$g.* >&2
