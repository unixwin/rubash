a=(ba aaa 'x y')
shopt -s nullglob
g='a*'
s=$(printf '[%s]' "${v:-$(printf '<%s>\n' "${v:-${a[*]: -1:2}}" ${a[@]##*a})}" d/$(printf %s "$g"))
printf '%s\n' "${s//a/_}"
