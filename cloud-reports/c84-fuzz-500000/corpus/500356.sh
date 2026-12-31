shopt -s nocaseglob
g='a?'
a=(ba aaa 'x y')
x='abBA'
cat <(printf '<%s>\n' d/*/$g* "${a[*]: $((${u:-$((${u:-3} & 3))} * 2)):$(((${u:-3} * ${u:-5})))}" d/${u:-?[12]}*) <(printf '[%s]' ${#x} "$((${u:-5} & 3))")
