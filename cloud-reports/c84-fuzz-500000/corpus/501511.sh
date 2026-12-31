shopt -s nocaseglob
shopt -s globstar
g='?'
a=('a b' '' aba)
x='a  B'
s=$(printf '%s:' $(printf '<%s>\n' d/${u:-*}.txt d/**/$g*) "$((${u:-$(((${#a[*]} | 0) * 2))} + 1))" $(($(printf %s $(((${#x}?${u:-3}:${u:-3})))) * 2)))
printf '%s\n' "${s//a/_}"
