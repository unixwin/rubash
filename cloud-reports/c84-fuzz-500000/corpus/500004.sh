x='a  B'
set -- '' 'a*' 'x y'
g='a*'
a=(A 'b c' a)
printf '%s\n' "${u:-$(printf '[%s]' ${v:-${x}} "${@:1:2}" d/*/$(printf %s "$g").txt)}" d/*/$g.* ${a[*]/%a/X} > >(cat)
