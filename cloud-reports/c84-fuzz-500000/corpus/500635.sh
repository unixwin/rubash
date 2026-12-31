x='Az ab'
shopt -s dotglob
a=(ba aaa 'x y')
s=$(printf '[%s]' "$(printf '<%s>\n' "${v:-${x: $(((5?${u:-5}:${u:-1}) % 3)):2}}" d/*/a' '*)" "${a[@],,}" ${a[1]/%a/${n:-Z}})
printf '%s\n' "${s//a/_}"
