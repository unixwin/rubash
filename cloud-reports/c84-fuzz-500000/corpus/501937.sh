x='aba'
a=('a b' '' aba)
shopt -s nocaseglob
for i in "${x:+${u:-$(printf '[%s]' "${a[@]^^}" ${x#a*})}}" d/*/${u:-*}.?xt; do printf '<%s>\n' "$i"; done
