shopt -s nocaseglob
g='[ab]?'
x='a*b?'
r=x
a=('a b' '' aba)
set -- d/*/$g "${!r}" $((${#a[*]} + (${u:-3} & ${u:-3})))
printf '%s\n' "$#" "$@"
