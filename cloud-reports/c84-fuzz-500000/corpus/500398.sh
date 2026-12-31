shopt -s nocaseglob
x='a/a.b'
g='?'
cat < <(printf '<%s>\n' d/?$(((${u:-4} + ${u:-4}) % 2 + 1)).* "${x/%[ab]/}" d/$g.txt)
