g='a?'
a=(ba aaa 'x y')
n=4
shopt -s nocaseglob
for i in "$(printf '%s\n' d/$g.* ${#a[0]})" ${a[$(((n != ${u:-2}) & 3))%3]} d/[ab]?; do printf '<%s>\n' "$i"; done
