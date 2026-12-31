shopt -s nocaseglob
g='a*'
a=(ba aaa 'x y')
s=$(printf '<%s>\n' d/*/$g "${a[*]##a*}" d/[!b]*)
printf '%s\n' "${s//a/_}"
