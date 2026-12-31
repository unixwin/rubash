a=('a b' '' aba)
shopt -s nocaseglob
g='z*'
shopt -s nullglob
x='a/a.b'
cat <(printf '<%s>\n' "${v:-$(((${#a[0]}?5:${#a[@]}) & 3))}" d/*/$g) <(printf '%s:' d/$(printf %s "$g").txt d/*/${u:-*} ${x: 1:1})
