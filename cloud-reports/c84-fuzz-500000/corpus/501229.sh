x='a:b:c'
r=x
g='[!x]*'
a=(ba aaa 'x y')
shopt -s nocaseglob
cat <(printf '%s\n' "${!r}" d/*/$g.* $((${#a[0]} * ${u:-5}))) <(printf '%s\n' d/$(printf %s "$g").* ${x//a/<&>} "${a[@]: 1:$((${u:-$((${#a[0]}))} & 3))}")
