shopt -s nocaseglob
g='[ab]?'
x='a*b?'
a=('a b' '' aba)
printf '<%s>\n' d/$g* "${x: -1:1}" $((${#a[0]} * ${u:-4}))
